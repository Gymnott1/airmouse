//! Platform-neutral mouse output plus an X11 XTest backend.
//!
//! All output goes through one input thread that owns the backend. It
//! interpolates the pointer toward the latest target at ~125 Hz so motion stays
//! smooth between camera frames, and it tracks held buttons so they can always
//! be released (pause, camera loss, tracking loss, shutdown, panic).

use crate::shared::Shared;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

impl MouseButton {
    fn x11(self) -> u8 {
        match self {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 3,
            MouseButton::Back => 8,
            MouseButton::Forward => 9,
        }
    }
}

#[derive(Debug)]
pub struct InputError(pub String);

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub trait MouseBackend: Send {
    fn move_pointer(&mut self, x: i32, y: i32) -> Result<(), InputError>;
    fn button_down(&mut self, button: MouseButton) -> Result<(), InputError>;
    fn button_up(&mut self, button: MouseButton) -> Result<(), InputError>;
    fn click(&mut self, button: MouseButton) -> Result<(), InputError> {
        self.button_down(button)?;
        self.button_up(button)
    }
    /// Scroll in wheel notches. Positive dy = scroll down, positive dx = right.
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<(), InputError>;
    #[allow(dead_code)] // part of the backend contract; useful for relative modes
    fn pointer_position(&mut self) -> Option<(i32, i32)>;
    fn screen_size(&mut self) -> (i32, i32);
}

/// Bitmask of buttons currently held by us, readable from the panic hook.
pub static HELD_BUTTONS: AtomicU32 = AtomicU32::new(0);

pub struct X11Backend {
    conn: RustConnection,
    root: u32,
}

fn xerr<E: std::fmt::Display>(e: E) -> InputError {
    InputError(e.to_string())
}

impl X11Backend {
    pub fn new() -> Result<X11Backend, InputError> {
        let (conn, screen) = x11rb::connect(None).map_err(xerr)?;
        let root = conn.setup().roots[screen].root;
        // Verify XTest is present.
        conn.xtest_get_version(2, 2)
            .map_err(xerr)?
            .reply()
            .map_err(|e| InputError(format!("XTest extension unavailable: {e}")))?;
        Ok(X11Backend { conn, root })
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<(), InputError> {
        self.conn
            .xtest_fake_input(kind, detail, x11rb::CURRENT_TIME, self.root, x, y, 0)
            .map_err(xerr)?;
        self.conn.flush().map_err(xerr)
    }
}

const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION_NOTIFY: u8 = 6;

impl MouseBackend for X11Backend {
    fn move_pointer(&mut self, x: i32, y: i32) -> Result<(), InputError> {
        self.fake(MOTION_NOTIFY, 0, x as i16, y as i16)
    }
    fn button_down(&mut self, b: MouseButton) -> Result<(), InputError> {
        HELD_BUTTONS.fetch_or(1 << b.x11(), Ordering::SeqCst);
        self.fake(BUTTON_PRESS, b.x11(), 0, 0)
    }
    fn button_up(&mut self, b: MouseButton) -> Result<(), InputError> {
        HELD_BUTTONS.fetch_and(!(1 << b.x11()), Ordering::SeqCst);
        self.fake(BUTTON_RELEASE, b.x11(), 0, 0)
    }
    fn scroll(&mut self, dx: i32, dy: i32) -> Result<(), InputError> {
        let (bv, nv) = if dy < 0 { (4, -dy) } else { (5, dy) };
        for _ in 0..nv.min(20) {
            self.fake(BUTTON_PRESS, bv, 0, 0)?;
            self.fake(BUTTON_RELEASE, bv, 0, 0)?;
        }
        let (bh, nh) = if dx < 0 { (6, -dx) } else { (7, dx) };
        for _ in 0..nh.min(20) {
            self.fake(BUTTON_PRESS, bh, 0, 0)?;
            self.fake(BUTTON_RELEASE, bh, 0, 0)?;
        }
        Ok(())
    }
    fn pointer_position(&mut self) -> Option<(i32, i32)> {
        let r = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((r.root_x as i32, r.root_y as i32))
    }
    fn screen_size(&mut self) -> (i32, i32) {
        match self.conn.get_geometry(self.root).ok().and_then(|c| c.reply().ok()) {
            Some(g) => (g.width as i32, g.height as i32),
            None => (1920, 1080),
        }
    }
}

/// Release any buttons we hold using a fresh X connection (used from the panic hook).
pub fn emergency_release() {
    let held = HELD_BUTTONS.swap(0, Ordering::SeqCst);
    if held == 0 {
        return;
    }
    if let Ok((conn, screen)) = x11rb::connect(None) {
        let root = conn.setup().roots[screen].root;
        for b in 1..=9u8 {
            if held & (1 << b) != 0 {
                let _ = conn.xtest_fake_input(BUTTON_RELEASE, b, x11rb::CURRENT_TIME, root, 0, 0, 0);
            }
        }
        let _ = conn.flush();
    }
}

#[derive(Debug, Clone, Copy)]
pub enum InputCmd {
    /// New absolute pointer target; `snap` skips interpolation.
    Target { x: f32, y: f32, snap: bool },
    /// Relative pointer movement in screen pixels (touchpad-style mode).
    Move { dx: f32, dy: f32 },
    /// Stop moving toward the target (hand lost / paused).
    Idle,
    /// Click where the pointer was `rewind_ms` ago (clicks land where you aimed,
    /// not where the finger drifted while pinching).
    Click { button: MouseButton, rewind_ms: u32, count: u8 },
    Down { button: MouseButton, rewind_ms: u32 },
    Up { button: MouseButton },
    /// Fractional wheel notches; positive = down / right.
    Scroll { dx: f32, dy: f32 },
    ReleaseAll,
    Shutdown,
}

#[derive(Clone)]
pub struct InputHandle {
    tx: Sender<InputCmd>,
}

impl InputHandle {
    pub fn send(&self, c: InputCmd) {
        let _ = self.tx.send(c);
    }
}

pub fn spawn(
    shared: Arc<Shared>,
    mut backend: Box<dyn MouseBackend>,
    sound: Option<crate::sound::SoundHandle>,
) -> (InputHandle, std::thread::JoinHandle<()>) {
    let (tx, rx) = crossbeam_channel::unbounded();
    let (w, h) = backend.screen_size();
    shared.screen_w.store(w, Ordering::SeqCst);
    shared.screen_h.store(h, Ordering::SeqCst);
    let jh = std::thread::Builder::new()
        .name("input".into())
        .spawn(move || run(shared, backend.as_mut(), rx, sound))
        .expect("spawn input thread");
    (InputHandle { tx }, jh)
}

fn run(shared: Arc<Shared>, be: &mut dyn MouseBackend, rx: Receiver<InputCmd>, sound: Option<crate::sound::SoundHandle>) {
    use crate::sound::Sound;
    let play = |s: Sound| {
        if let Some(h) = &sound {
            h.play(s);
        }
    };
    // Recent pointer positions, for click rewind.
    let mut path: VecDeque<(Instant, (f32, f32))> = VecDeque::new();
    let tick = Duration::from_millis(8);
    let mut cur: Option<(f32, f32)> = None;
    let mut target: Option<(f32, f32)> = None;
    let mut sent: Option<(i32, i32)> = None;
    let mut held: Vec<MouseButton> = Vec::new();
    let mut scroll_acc = (0.0f32, 0.0f32);
    let mut last = Instant::now();
    let mut last_geom = Instant::now();

    let log_err = |r: Result<(), InputError>| {
        if let Err(e) = r {
            tracing::warn!("input backend: {e}");
        }
    };

    'outer: loop {
        let cmd = rx.recv_timeout(tick);
        let mut cmds = Vec::new();
        match cmd {
            Ok(c) => cmds.push(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(c) = rx.try_recv() {
            cmds.push(c);
        }

        for c in cmds {
            match c {
                InputCmd::Target { x, y, snap } => {
                    target = Some((x, y));
                    if snap || cur.is_none() {
                        cur = Some((x, y));
                    }
                }
                InputCmd::Move { dx, dy } => {
                    let base = match target {
                        Some(t) => t,
                        None => {
                            // Start from wherever the pointer really is (it may have
                            // been moved by a touchpad or keyboard in between).
                            let p = be.pointer_position().map(|(x, y)| (x as f32, y as f32)).unwrap_or((
                                shared.screen_w.load(Ordering::SeqCst) as f32 / 2.0,
                                shared.screen_h.load(Ordering::SeqCst) as f32 / 2.0,
                            ));
                            cur = Some(p);
                            p
                        }
                    };
                    let w = shared.screen_w.load(Ordering::SeqCst) as f32;
                    let h = shared.screen_h.load(Ordering::SeqCst) as f32;
                    target = Some(((base.0 + dx).clamp(0.0, w - 1.0), (base.1 + dy).clamp(0.0, h - 1.0)));
                }
                InputCmd::Idle => {
                    target = None;
                    cur = None;
                }
                InputCmd::Click { button, rewind_ms, count } => {
                    if let Some(p) = rewound(&path, rewind_ms) {
                        move_now(be, &mut cur, &mut sent, p);
                        if target.is_some() {
                            target = Some(p);
                        }
                    }
                    for i in 0..count.max(1) {
                        if i > 0 {
                            std::thread::sleep(Duration::from_millis(40));
                        }
                        log_err(be.click(button));
                        play(Sound::Down);
                        play(Sound::Up);
                    }
                }
                InputCmd::Down { button, rewind_ms } => {
                    if let Some(p) = rewound(&path, rewind_ms) {
                        move_now(be, &mut cur, &mut sent, p);
                        if target.is_some() {
                            target = Some(p);
                        }
                    }
                    if !held.contains(&button) {
                        held.push(button);
                        log_err(be.button_down(button));
                        play(Sound::Down);
                    }
                }
                InputCmd::Up { button } => {
                    if let Some(i) = held.iter().position(|b| *b == button) {
                        held.remove(i);
                        log_err(be.button_up(button));
                        play(Sound::Up);
                    }
                }
                InputCmd::Scroll { dx, dy } => {
                    scroll_acc.0 += dx;
                    scroll_acc.1 += dy;
                    let ix = scroll_acc.0.trunc() as i32;
                    let iy = scroll_acc.1.trunc() as i32;
                    if ix != 0 || iy != 0 {
                        scroll_acc.0 -= ix as f32;
                        scroll_acc.1 -= iy as f32;
                        log_err(be.scroll(ix, iy));
                    }
                }
                InputCmd::ReleaseAll => {
                    for b in held.drain(..) {
                        log_err(be.button_up(b));
                        play(Sound::Up);
                    }
                    scroll_acc = (0.0, 0.0);
                }
                InputCmd::Shutdown => break 'outer,
            }
        }

        // Interpolate toward the target.
        let now = Instant::now();
        let dt = (now - last).as_secs_f32();
        last = now;
        if let (Some(t), Some(c)) = (target, cur.as_mut()) {
            let tau = shared.config().pointer.interpolation_ms.max(1) as f32 / 1000.0;
            let k = 1.0 - (-dt / tau).exp();
            c.0 += (t.0 - c.0) * k;
            c.1 += (t.1 - c.1) * k;
            if (t.0 - c.0).abs() < 0.5 && (t.1 - c.1).abs() < 0.5 {
                *c = t;
            }
            let p = (c.0.round() as i32, c.1.round() as i32);
            if sent != Some(p) {
                log_err(be.move_pointer(p.0, p.1));
                sent = Some(p);
            }
            path.push_back((now, *c));
        }
        while path.front().is_some_and(|(t, _)| now - *t > Duration::from_millis(800)) {
            path.pop_front();
        }

        if last_geom.elapsed() > Duration::from_secs(3) {
            last_geom = Instant::now();
            let (w, h) = be.screen_size();
            shared.screen_w.store(w, Ordering::SeqCst);
            shared.screen_h.store(h, Ordering::SeqCst);
        }
    }
    for b in held.drain(..) {
        let _ = be.button_up(b);
    }
    tracing::info!("input thread exiting");
}

/// Where the pointer was `ms` milliseconds ago (or the oldest known point).
fn rewound(path: &VecDeque<(Instant, (f32, f32))>, ms: u32) -> Option<(f32, f32)> {
    if ms == 0 {
        return None;
    }
    let cutoff = Instant::now().checked_sub(Duration::from_millis(ms as u64))?;
    path.iter().rev().find(|(t, _)| *t <= cutoff).or(path.front()).map(|(_, p)| *p)
}

fn move_now(be: &mut dyn MouseBackend, cur: &mut Option<(f32, f32)>, sent: &mut Option<(i32, i32)>, p: (f32, f32)) {
    *cur = Some(p);
    let ip = (p.0.round() as i32, p.1.round() as i32);
    if *sent != Some(ip) {
        let _ = be.move_pointer(ip.0, ip.1);
        *sent = Some(ip);
    }
}
