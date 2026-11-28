//! The processing thread: newest frame -> hand tracking -> controller -> UI snapshot.

use crate::config::PowerMode;
use crate::controller::Controller;
use crate::input::InputHandle;
use crate::shared::{Frame, Shared};
use crate::vision::{Models, TrackParams, Tracker};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Paths {
    pub model_dir: PathBuf,
    pub ort_lib: PathBuf,
}

pub fn spawn(shared: Arc<Shared>, input: InputHandle, paths: Paths) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("vision".into())
        .spawn(move || run(shared, input, paths))
        .expect("spawn vision thread")
}

fn ema(old: f32, new: f32) -> f32 {
    if old == 0.0 {
        new
    } else {
        old * 0.9 + new * 0.1
    }
}

fn run(shared: Arc<Shared>, input: InputHandle, paths: Paths) {
    let threads = match shared.config().camera.power_mode {
        PowerMode::LowPower => 1,
        PowerMode::Balanced => 2,
        PowerMode::Performance => 4,
    };
    let models = crate::vision::init_ort(&paths.ort_lib).and_then(|env| Models::load(env, &paths.model_dir, threads));
    let mut models = match models {
        Ok(m) => m,
        Err(e) => {
            let msg = format!("Hand-tracking model failed to load: {e:#}");
            tracing::error!("{msg}");
            shared.update_snapshot(|s| s.error = Some(msg));
            while !shared.quit.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(200));
            }
            return;
        }
    };
    tracing::info!("models loaded from {}", paths.model_dir.display());

    let mut tracker = Tracker::default();
    let mut enhancer = crate::enhance::Enhancer::default();
    let mut ctl = Controller::new(input.clone(), &shared.config());
    let mut frame = Frame::default();
    let mut was_paused = true;
    let mut last_hand_seen: Option<Instant> = None;
    let mut counter: u64 = 0;
    let mut proc_t0 = Instant::now();
    let mut proc_n = 0u32;
    let mut last_error: Option<String> = None;
    let mut facing_saved_at = Instant::now();

    while !shared.quit.load(Ordering::SeqCst) {
        if shared.is_paused() {
            if !was_paused {
                ctl.reset();
                tracker.clear();
                shared.update_snapshot(|s| {
                    s.hands.clear();
                    s.raw_pointer = None;
                });
            }
            was_paused = true;
            std::thread::sleep(Duration::from_millis(30));
            continue;
        }
        was_paused = false;

        if !shared.frames.take_newer(&mut frame, Duration::from_millis(500)) {
            // Camera stalled or failed: never leave buttons held.
            if !tracker.tracks.is_empty() {
                tracing::warn!("no camera frames; releasing input");
                ctl.reset();
                tracker.clear();
                shared.update_snapshot(|s| s.hands.clear());
            }
            continue;
        }
        let cfg = shared.config();
        counter += 1;
        let idle = tracker.tracks.is_empty() && last_hand_seen.is_none_or(|t| t.elapsed() > Duration::from_secs(2));
        let (divisor, detect_interval) = match (cfg.camera.power_mode, idle) {
            // (process every Nth frame, look for an extra hand every M processed frames)
            (PowerMode::LowPower, true) => (4, 1),
            (PowerMode::LowPower, false) => (2, 20),
            (PowerMode::Balanced, true) => (2, 1),
            (PowerMode::Balanced, false) => (1, 8),
            (PowerMode::Performance, _) => (1, 4),
        };
        if counter % divisor != 0 {
            continue;
        }

        let t0 = Instant::now();
        // Fix dark / colour-tinted frames before the hand models see them.
        enhancer.process(&mut frame.rgb, cfg.camera.enhance);
        let params = TrackParams {
            max_hands: cfg.camera.max_hands as usize,
            detection_confidence: cfg.camera.detection_confidence,
            hand_confidence: cfg.camera.hand_confidence,
            detect_interval,
        };
        let (w, h) = (frame.width as usize, frame.height as usize);
        let timings = match tracker.process(&mut models, &frame.rgb, w, h, &params) {
            Ok(t) => {
                if last_error.take().is_some() {
                    shared.update_snapshot(|s| s.error = None);
                }
                t
            }
            Err(e) => {
                let msg = format!("Tracking error: {e:#}");
                if last_error.as_deref() != Some(&msg) {
                    tracing::error!("{msg}");
                    shared.update_snapshot(|s| s.error = Some(msg.clone()));
                    last_error = Some(msg);
                }
                ctl.reset();
                tracker.clear();
                continue;
            }
        };
        let now = Instant::now();
        if !tracker.tracks.is_empty() {
            last_hand_seen = Some(now);
        }
        let upd = ctl.update(&shared, &cfg, &tracker.tracks, w, h, now);
        // Persist the learned palm orientation (used for left/right detection).
        if (upd.palm_facing - cfg.pointer.palm_facing).abs() > 0.25 && facing_saved_at.elapsed() > Duration::from_secs(20) {
            facing_saved_at = Instant::now();
            let mut c = (*cfg).clone();
            c.pointer.palm_facing = upd.palm_facing;
            shared.set_config(c.clone());
            if let Err(e) = c.save() {
                tracing::warn!("saving learned palm orientation: {e:#}");
            }
            tracing::info!("learned palm orientation: {:.2}", upd.palm_facing);
        }
        let frame_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let latency = match (upd.pointer_sent_at, frame.captured_at) {
            (Some(a), Some(b)) => Some((a - b).as_secs_f32() * 1000.0),
            _ => None,
        };

        if shared.want_preview.load(Ordering::Relaxed) {
            let mut p = shared.preview.lock();
            p.width = frame.width;
            p.height = frame.height;
            p.rgb.clear();
            p.rgb.extend_from_slice(&frame.rgb);
            p.seq = frame.seq;
        }

        proc_n += 1;
        let el = proc_t0.elapsed().as_secs_f32();
        let fps = if el >= 1.0 {
            let f = proc_n as f32 / el;
            proc_t0 = Instant::now();
            proc_n = 0;
            Some(f)
        } else {
            None
        };
        shared.update_snapshot(|s| {
            s.hands = upd.hands;
            s.raw_pointer = upd.raw_pointer;
            s.last_hand_seen = last_hand_seen;
            let t = &mut s.timings;
            if let Some(f) = fps {
                t.process_fps = f;
            }
            if timings.detect_ms > 0.0 {
                t.detect_ms = ema(t.detect_ms, timings.detect_ms);
            }
            if timings.landmark_ms > 0.0 {
                t.landmark_ms = ema(t.landmark_ms, timings.landmark_ms);
            }
            t.frame_ms = ema(t.frame_ms, frame_ms);
            if let Some(l) = latency {
                t.latency_ms = ema(t.latency_ms, l);
            }
        });
    }
    ctl.reset();
    tracing::info!("vision thread exiting");
}
