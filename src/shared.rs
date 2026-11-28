//! State shared between the camera/vision/input threads and the GTK thread.
//!
//! The engine writes a compact [`UiSnapshot`]; the GTK side polls it on a
//! timer and redraws only when `seq` changes, so the UI is never flooded.

use crate::config::{Config, Side};
use parking_lot::{Condvar, Mutex, RwLock};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug, Clone, PartialEq)]
pub enum CameraStatus {
    Starting,
    Running { fps: f32, brightness: f32 },
    Released,
    Unavailable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GestureState {
    Idle,
    Clicking,
    Dragging,
    Scrolling,
}

#[derive(Debug, Clone)]
pub struct HandView {
    pub side: Side,
    /// 21 landmarks in normalized (mirrored) image coordinates.
    pub landmarks: [[f32; 2]; 21],
    pub confidence: f32,
    pub low_confidence: bool,
    /// Bitmask of highlighted fingers (bit 0 = thumb .. bit 4 = little).
    pub active_fingers: u8,
    pub is_owner: bool,
    pub state: GestureState,
    /// Pinch ratios (index, middle, ring, little) and thumb-press ratio, for live tuning.
    pub ratios: [f32; 5],
    /// Fingers that are up (bit 0 = thumb .. bit 4 = little).
    pub fingers: u8,
    pub gesture_label: String,
}

#[derive(Debug, Clone, Default)]
pub struct Timings {
    pub capture_fps: f32,
    pub process_fps: f32,
    pub detect_ms: f32,
    pub landmark_ms: f32,
    pub frame_ms: f32,
    /// Capture timestamp -> pointer command sent.
    pub latency_ms: f32,
}

#[derive(Debug, Clone)]
pub struct UiSnapshot {
    pub seq: u64,
    pub hands: Vec<HandView>,
    pub paused: bool,
    pub camera: CameraStatus,
    pub timings: Timings,
    pub last_hand_seen: Option<Instant>,
    /// Raw (unmapped) index fingertip of the owning hand, for calibration.
    pub raw_pointer: Option<[f32; 2]>,
    pub error: Option<String>,
}

impl Default for UiSnapshot {
    fn default() -> Self {
        UiSnapshot {
            seq: 0,
            hands: Vec::new(),
            paused: false,
            camera: CameraStatus::Starting,
            timings: Timings::default(),
            last_hand_seen: None,
            raw_pointer: None,
            error: None,
        }
    }
}

/// A single RGB frame. Buffers are swapped, never reallocated, in the hot path.
#[derive(Default)]
pub struct Frame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
    pub captured_at: Option<Instant>,
}

/// Latest-frame slot: the producer overwrites, the consumer always gets the newest.
#[derive(Default)]
pub struct FrameSlot {
    pub frame: Mutex<Frame>,
    pub cond: Condvar,
}

impl FrameSlot {
    /// Swap `buf` into the slot (producer side).
    pub fn publish(&self, buf: &mut Frame) {
        let mut f = self.frame.lock();
        let seq = f.seq + 1;
        std::mem::swap(&mut *f, buf);
        f.seq = seq;
        drop(f);
        self.cond.notify_all();
    }

    /// Swap the newest frame into `buf` if it is newer than `buf.seq` (consumer side).
    pub fn take_newer(&self, buf: &mut Frame, timeout: std::time::Duration) -> bool {
        let mut f = self.frame.lock();
        if f.seq <= buf.seq {
            let _ = self.cond.wait_for(&mut f, timeout);
            if f.seq <= buf.seq {
                return false;
            }
        }
        std::mem::swap(&mut *f, buf);
        // Leave the old seq in the slot so the consumer does not re-take its own buffer.
        f.seq = buf.seq;
        true
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    TogglePause,
    Pause,
    Resume,
    ShowSettings,
    Calibrate,
    RestartCamera,
    /// Mute / unmute click sounds.
    ToggleSound,
    SetSound(bool),
    /// Play the click sound once (Settings "Test" button).
    TestSound,
    Quit,
}

pub struct Shared {
    pub config: RwLock<Arc<Config>>,
    pub config_version: AtomicU64,
    pub paused: AtomicBool,
    pub quit: AtomicBool,
    /// While calibrating, hands are tracked but no pointer/click output is sent.
    pub calibrating: AtomicBool,
    pub restart_camera: AtomicBool,
    /// "Stop camera now": release the device while paused even if keep-warm is configured.
    pub force_release: AtomicBool,
    pub snapshot: Mutex<UiSnapshot>,
    pub snapshot_seq: AtomicU64,
    pub frames: FrameSlot,
    /// When true the vision thread copies frames into `preview` for the settings window.
    pub want_preview: AtomicBool,
    pub preview: Mutex<Frame>,
    pub screen_w: AtomicI32,
    pub screen_h: AtomicI32,
    pub commands: Mutex<Vec<Command>>,
}

impl Shared {
    pub fn new(config: Config) -> Arc<Shared> {
        let paused = config.general.start_paused;
        Arc::new(Shared {
            config: RwLock::new(Arc::new(config)),
            config_version: AtomicU64::new(1),
            paused: AtomicBool::new(paused),
            quit: AtomicBool::new(false),
            calibrating: AtomicBool::new(false),
            restart_camera: AtomicBool::new(false),
            force_release: AtomicBool::new(false),
            snapshot: Mutex::new(UiSnapshot {
                paused,
                ..Default::default()
            }),
            snapshot_seq: AtomicU64::new(0),
            frames: FrameSlot::default(),
            want_preview: AtomicBool::new(false),
            preview: Mutex::new(Frame::default()),
            screen_w: AtomicI32::new(1920),
            screen_h: AtomicI32::new(1080),
            commands: Mutex::new(Vec::new()),
        })
    }

    pub fn config(&self) -> Arc<Config> {
        self.config.read().clone()
    }

    pub fn set_config(&self, c: Config) {
        *self.config.write() = Arc::new(c);
        self.config_version.fetch_add(1, Ordering::SeqCst);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn set_paused(&self, p: bool) {
        if !p {
            self.force_release.store(false, Ordering::SeqCst);
        }
        self.paused.store(p, Ordering::SeqCst);
        let mut s = self.snapshot.lock();
        s.paused = p;
        s.seq += 1;
        self.snapshot_seq.store(s.seq, Ordering::SeqCst);
        tracing::info!("{}", if p { "paused" } else { "resumed" });
    }

    /// Whether the camera should be closed right now.
    pub fn camera_should_release(&self) -> bool {
        self.is_paused() && (self.config().camera.release_on_pause || self.force_release.load(Ordering::SeqCst))
    }

    pub fn push_command(&self, c: Command) {
        self.commands.lock().push(c);
    }

    pub fn take_commands(&self) -> Vec<Command> {
        std::mem::take(&mut *self.commands.lock())
    }

    pub fn update_snapshot(&self, f: impl FnOnce(&mut UiSnapshot)) {
        let mut s = self.snapshot.lock();
        f(&mut s);
        s.seq += 1;
        self.snapshot_seq.store(s.seq, Ordering::SeqCst);
    }
}
