//! Turns tracked hands into pointer motion and mouse actions.
//!
//! Responsibilities: left/right identity, pointer ownership between two hands,
//! active-region mapping + smoothing, click stabilisation, drag/scroll
//! lifecycle, and the safety rules (never leave a button held).

use crate::config::{Action, Anchor, Config, Ownership, PointerMode, Side, Trigger};
use crate::filter::Filter2;
use crate::gesture::{GestureEngine, GestureEvent};
use crate::input::{InputCmd, InputHandle, MouseButton};
use crate::shared::{GestureState, HandView, Shared};
use crate::vision::Track;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// How long a lost hand keeps its gesture state (drag stays held) before cancel.
const LOST_GRACE: Duration = Duration::from_millis(300);
/// Frames during which a new hand's left/right label may still change.
const SIDE_SETTLE_FRAMES: u32 = 12;
/// Window used to measure hand movement for automatic pointer hand-off.
const MOTION_WINDOW: Duration = Duration::from_millis(600);
/// A frozen (pinching) cursor is released after this long anyway.
const MAX_FREEZE: Duration = Duration::from_millis(1500);

struct HandCtl {
    side: Side,
    engine: GestureEngine,
    last_seen: Instant,
    label: String,
    /// Smoothed evidence that this is a right hand (>0) or left hand (<0).
    side_evidence: f32,
    frames: u32,
    /// Recent anchor positions (normalised camera coords) for hand-off decisions.
    motion: VecDeque<(Instant, [f32; 2])>,
}

impl HandCtl {
    fn travel(&self) -> f32 {
        self.motion
            .iter()
            .zip(self.motion.iter().skip(1))
            .map(|((_, a), (_, b))| ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt())
            .sum()
    }
}

/// Hold-still lock. Once the hand has rested for a moment, the cursor stays
/// exactly where it is until the hand clearly moves away, so tremor and camera
/// noise never shake it while you aim or click.
#[derive(Default)]
struct Steady {
    lock: Option<(f32, f32)>,
    slow_since: Option<Instant>,
    last: Option<(f32, f32)>,
}

impl Steady {
    fn reset(&mut self) {
        *self = Steady::default();
    }
    /// `p` is the filtered pointer position; `radius` is in the same units.
    /// Returns true while the cursor should be held still.
    fn hold(&mut self, p: (f32, f32), radius: f32, dt: f32, now: Instant) -> bool {
        if radius <= 0.0 {
            self.reset();
            return false;
        }
        let dist = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
        let speed = self.last.map(|l| dist(p, l) / dt).unwrap_or(f32::MAX);
        self.last = Some(p);
        if let Some(c) = self.lock {
            if dist(p, c) > radius {
                self.lock = None;
                self.slow_since = None;
                return false;
            }
            return true;
        }
        // Slow enough to be "resting" (radius per 0.25 s) for a short while.
        if speed < radius * 4.0 {
            let since = *self.slow_since.get_or_insert(now);
            if now - since >= Duration::from_millis(100) {
                self.lock = Some(p);
                return true;
            }
        } else {
            self.slow_since = None;
        }
        false
    }
}

struct ScrollState {
    track: u64,
    action: Action,
    last: [f32; 2],
    travel: f32,
    active: bool,
    last_update: Instant,
}

pub struct Controller {
    input: InputHandle,
    hands: HashMap<u64, HandCtl>,
    owner: Option<u64>,
    last_activity: HashMap<Side, Instant>,
    filter: Filter2,
    filter_cfg_version: u64,
    last_out: Option<(f32, f32)>,
    /// Previous filtered anchor (relative mode), in screen-width-scaled pixels.
    rel_prev: Option<(f32, f32)>,
    last_t: Option<Instant>,
    scroll: Option<ScrollState>,
    drag_track: Option<u64>,
    idle_sent: bool,
    /// Screen-space offset added to the mapped position; used to glide instead of
    /// jumping after a pinch freeze or a hand-off. Decays to zero.
    offset: (f32, f32),
    frozen_since: Option<Instant>,
    steady: Steady,
    /// Learned: +1 palms face the camera, -1 backs of hands do.
    palm_facing: f32,
    /// Two hands whose labels contradict their positions since this time.
    crossed_since: Option<Instant>,
}

pub struct Update {
    pub hands: Vec<HandView>,
    pub raw_pointer: Option<[f32; 2]>,
    pub pointer_sent_at: Option<Instant>,
    pub palm_facing: f32,
}

fn norm(t: &Track, i: usize, w: f32, h: f32) -> [f32; 2] {
    [t.landmarks.image[i][0] / w, t.landmarks.image[i][1] / h]
}

/// The point that drives the cursor.
fn anchor(t: &Track, w: f32, h: f32, kind: Anchor) -> [f32; 2] {
    if kind == Anchor::Palm {
        // Rigid points only (wrist + four knuckles): averaging them cancels much
        // of the per-landmark noise, and finger movements barely shift them.
        return palm_centre(t, w, h);
    }
    let tip_weight = kind.tip_weight();
    let tip = norm(t, 8, w, h);
    let knuckle = norm(t, 5, w, h);
    [
        knuckle[0] + (tip[0] - knuckle[0]) * tip_weight,
        knuckle[1] + (tip[1] - knuckle[1]) * tip_weight,
    ]
}

/// Palm centre x in "selfie" orientation (0 = your left, 1 = your right).
fn selfie_x(t: &Track, w: f32, mirror: bool) -> f32 {
    let x = [0usize, 5, 9, 13, 17].iter().map(|&i| t.landmarks.image[i][0]).sum::<f32>() / 5.0 / w;
    if mirror { x } else { 1.0 - x }
}

/// Signed 2-D chirality cue: positive for a right hand whose palm faces the
/// camera (or a left hand showing its back), in selfie orientation.
fn chirality(t: &Track, mirror: bool) -> f32 {
    let p = &t.landmarks.image;
    let a = [p[5][0] - p[0][0], p[5][1] - p[0][1]];
    let b = [p[17][0] - p[0][0], p[17][1] - p[0][1]];
    let na = (a[0] * a[0] + a[1] * a[1]).sqrt().max(1e-3);
    let nb = (b[0] * b[0] + b[1] * b[1]).sqrt().max(1e-3);
    let c = (a[0] * b[1] - a[1] * b[0]) / (na * nb);
    if mirror { c } else { -c }
}

impl Controller {
    pub fn new(input: InputHandle, cfg: &Config) -> Controller {
        Controller {
            input,
            hands: HashMap::new(),
            owner: None,
            last_activity: HashMap::new(),
            filter: Filter2::from_config(&cfg.pointer),
            filter_cfg_version: 0,
            last_out: None,
            rel_prev: None,
            last_t: None,
            scroll: None,
            drag_track: None,
            idle_sent: false,
            offset: (0.0, 0.0),
            frozen_since: None,
            steady: Steady::default(),
            palm_facing: cfg.pointer.palm_facing.clamp(-1.0, 1.0),
            crossed_since: None,
        }
    }

    /// Release everything and forget gesture state (pause, camera loss, shutdown).
    pub fn reset(&mut self) {
        for (_, h) in self.hands.iter_mut() {
            h.engine.cancel();
        }
        self.hands.clear();
        self.owner = None;
        self.scroll = None;
        self.drag_track = None;
        self.filter.reset();
        self.last_out = None;
        self.rel_prev = None;
        self.offset = (0.0, 0.0);
        self.frozen_since = None;
        self.steady.reset();
        self.input.send(InputCmd::ReleaseAll);
        self.input.send(InputCmd::Idle);
        self.idle_sent = true;
    }

    /// Per-frame evidence that a hand is a right hand (>0) or left (<0).
    fn side_vote(&self, t: &Track, w: f32, mirror: bool) -> f32 {
        let pos = ((selfie_x(t, w, mirror) - 0.5) * 3.0).clamp(-1.0, 1.0);
        let chir = (chirality(t, mirror) * 3.0).clamp(-1.0, 1.0) * self.palm_facing;
        let model = if mirror { t.right_ema } else { 1.0 - t.right_ema } * 2.0 - 1.0;
        // Chirality is the strongest cue once palm orientation is learned;
        // position breaks ties; the model's own score is weak for this model.
        1.2 * chir + 0.7 * pos + 0.2 * model
    }

    fn assign_sides(&mut self, cfg: &Config, tracks: &[Track], w: f32, now: Instant, events: &mut Vec<(u64, GestureEvent)>) {
        let mirror = cfg.pointer.mirror_camera;
        let swap = |s: Side| if cfg.pointer.swap_handedness { s.other() } else { s };

        // Learn palm orientation whenever two hands are clearly side by side:
        // then position tells us which is which with near certainty.
        if tracks.len() == 2 {
            let (x0, x1) = (selfie_x(&tracks[0], w, mirror), selfie_x(&tracks[1], w, mirror));
            if (x0 - x1).abs() > 0.15 {
                let (l, r) = if x0 < x1 { (0, 1) } else { (1, 0) };
                let sample = (chirality(&tracks[r], mirror) - chirality(&tracks[l], mirror)) / 2.0;
                if sample.abs() > 0.08 {
                    let target = (sample * 4.0).clamp(-1.0, 1.0);
                    self.palm_facing += (target - self.palm_facing) * 0.03;
                }
            }
        }

        for t in tracks {
            let vote = self.side_vote(t, w, mirror);
            let other_side = tracks
                .iter()
                .filter(|o| o.id != t.id)
                .find_map(|o| self.hands.get(&o.id).map(|h| h.side));
            match self.hands.get_mut(&t.id) {
                None => {
                    let side = match other_side {
                        Some(s) => s.other(),
                        None => swap(if vote >= 0.0 { Side::Right } else { Side::Left }),
                    };
                    self.hands.insert(
                        t.id,
                        HandCtl {
                            side,
                            engine: GestureEngine::default(),
                            last_seen: now,
                            label: String::new(),
                            side_evidence: vote,
                            frames: 0,
                            motion: VecDeque::new(),
                        },
                    );
                }
                Some(hc) => {
                    hc.side_evidence = hc.side_evidence * 0.75 + vote * 0.25;
                    hc.frames += 1;
                    // While a new hand settles, let accumulated evidence correct its label
                    // (only if it is alone and not in the middle of a gesture).
                    if hc.frames < SIDE_SETTLE_FRAMES && other_side.is_none() && hc.engine.pressed().is_none() {
                        let want = swap(if hc.side_evidence >= 0.0 { Side::Right } else { Side::Left });
                        if want != hc.side && hc.side_evidence.abs() > 0.35 {
                            for e in hc.engine.cancel() {
                                events.push((t.id, e));
                            }
                            hc.side = want;
                        }
                    }
                }
            }
        }

        // Two hands: never share a side; and if their labels contradict their
        // positions for a sustained time (not just a brief crossing), swap them.
        if tracks.len() == 2 {
            let (a, b) = (tracks[0].id, tracks[1].id);
            let (sa, sb) = (self.hands[&a].side, self.hands[&b].side);
            let (xa, xb) = (selfie_x(&tracks[0], w, mirror), selfie_x(&tracks[1], w, mirror));
            let left_is_a = xa < xb;
            let want_a = swap(if left_is_a { Side::Left } else { Side::Right });
            if sa == sb {
                self.hands.get_mut(&a).unwrap().side = want_a;
                self.hands.get_mut(&b).unwrap().side = want_a.other();
            } else if sa != want_a && (xa - xb).abs() > 0.2 {
                let since = *self.crossed_since.get_or_insert(now);
                if now - since > Duration::from_millis(1500) {
                    for id in [a, b] {
                        let hc = self.hands.get_mut(&id).unwrap();
                        for e in hc.engine.cancel() {
                            events.push((id, e));
                        }
                        hc.side = hc.side.other();
                    }
                    self.crossed_since = None;
                }
            } else {
                self.crossed_since = None;
            }
        } else {
            self.crossed_since = None;
        }
    }

    pub fn update(&mut self, shared: &Shared, cfg: &Config, tracks: &[Track], frame_w: usize, frame_h: usize, now: Instant) -> Update {
        let (w, h) = (frame_w as f32, frame_h as f32);
        let output_enabled = !shared.calibrating.load(Ordering::SeqCst);
        let v = shared.config_version.load(Ordering::SeqCst);
        if v != self.filter_cfg_version {
            self.filter = Filter2::from_config(&cfg.pointer);
            self.filter_cfg_version = v;
        }
        let dt = self.last_t.map(|t| (now - t).as_secs_f32()).unwrap_or(1.0 / 30.0).clamp(1e-3, 0.5);
        self.last_t = Some(now);
        let tip_w = cfg.pointer.anchor;

        // 1-2. Left/right identity and hand registration.
        let mut events: Vec<(u64, GestureEvent)> = Vec::new();
        self.assign_sides(cfg, tracks, w, now, &mut events);
        for t in tracks {
            let hc = self.hands.get_mut(&t.id).unwrap();
            hc.last_seen = now;
            hc.motion.push_back((now, anchor(t, w, h, tip_w)));
            while hc.motion.front().is_some_and(|(t0, _)| now - *t0 > MOTION_WINDOW) {
                hc.motion.pop_front();
            }
        }

        // 3. Lost hands: cancel after a grace period.
        let lost: Vec<u64> = self
            .hands
            .iter()
            .filter(|(id, hc)| !tracks.iter().any(|t| t.id == **id) && now - hc.last_seen > LOST_GRACE)
            .map(|(id, _)| *id)
            .collect();
        for id in lost {
            if let Some(mut hc) = self.hands.remove(&id) {
                for e in hc.engine.cancel() {
                    events.push((id, e));
                }
            }
            if self.owner == Some(id) {
                self.owner = None;
            }
        }

        // 4. Gesture recognition.
        let low_conf_limit = cfg.camera.hand_confidence + 0.15;
        for t in tracks {
            let hc = self.hands.get_mut(&t.id).unwrap();
            let map = cfg.gestures.mapping(hc.side);
            for e in hc.engine.update(&t.landmarks.world, map, &cfg.gestures, now) {
                events.push((t.id, e));
            }
        }

        // 5. Pointer ownership. Both hands are tracked and both can click; one
        //    of them moves the pointer.
        let present: Vec<(u64, Side, u32)> = tracks
            .iter()
            .filter(|t| self.hands.get(&t.id).is_some_and(|hc| cfg.gestures.mapping(hc.side).enabled))
            .map(|t| (t.id, self.hands[&t.id].side, t.age))
            .collect();
        let stable: Vec<&(u64, Side, u32)> = present.iter().filter(|(_, _, age)| *age >= 2).collect();
        let pick_side = |s: Side| stable.iter().find(|(_, side, _)| *side == s).map(|(id, _, _)| *id);
        let prev_owner = self.owner;
        match cfg.pointer.ownership {
            Ownership::LeftPriority => {
                if let Some(id) = pick_side(Side::Left).or_else(|| pick_side(Side::Right)) {
                    self.owner = Some(id);
                }
            }
            Ownership::RightPriority => {
                if let Some(id) = pick_side(Side::Right).or_else(|| pick_side(Side::Left)) {
                    self.owner = Some(id);
                }
            }
            Ownership::MostRecentlyActive => {
                if self.owner.is_none() {
                    let mut c: Vec<_> = stable.clone();
                    c.sort_by_key(|(_, s, _)| std::cmp::Reverse(self.last_activity.get(s).copied()));
                    self.owner = c.first().map(|(id, _, _)| *id);
                }
                // Automatic hand-off: the other hand takes the pointer when it
                // clearly moves while the current pointer hand stays still.
                if let Some(o) = self.owner {
                    let owner_travel = self.hands.get(&o).map(|h| h.travel()).unwrap_or(0.0);
                    let busy = self.drag_track.is_some() || self.scroll.is_some();
                    if !busy {
                        for (id, _, _) in &stable {
                            if *id == o {
                                continue;
                            }
                            let hc = &self.hands[id];
                            if hc.travel() > 0.18 && owner_travel < 0.06 && hc.engine.pressed().is_none() {
                                self.owner = Some(*id);
                                break;
                            }
                        }
                    }
                }
            }
        }
        if self.owner != prev_owner && prev_owner.is_some() {
            // Glide from the old cursor position instead of jumping to the new hand.
            self.filter.reset();
            self.steady.reset();
            self.rel_prev = None;
            if let (Some(last), Some(t)) = (self.last_out, self.owner.and_then(|o| tracks.iter().find(|t| t.id == o))) {
                let m = self.map_to_screen(shared, cfg, anchor(t, w, h, tip_w));
                self.offset = (last.0 - m.0, last.1 - m.1);
            }
        }

        // 6. Act on events (any hand; actions happen at the shared cursor).
        let paused_now = shared.is_paused();
        for (id, e) in events {
            match e {
                GestureEvent::Pressed(_) => {
                    if let Some(s) = self.hands.get(&id).map(|h| h.side) {
                        self.last_activity.insert(s, now);
                    }
                }
                GestureEvent::Tap(trig, action) | GestureEvent::HoldStart(trig, action) if !action.is_continuous() => {
                    if !output_enabled || paused_now {
                        continue;
                    }
                    let conf = tracks.iter().find(|t| t.id == id).map(|t| t.landmarks.presence).unwrap_or(0.0);
                    if conf < low_conf_limit && action != Action::PauseResume {
                        tracing::debug!("suppressed {action:?}: low confidence {conf:.2}");
                        continue;
                    }
                    self.discrete(shared, cfg, action, now);
                    if let Some(hc) = self.hands.get_mut(&id) {
                        hc.label = format!("{} ({})", action.title(), trig_short(trig));
                    }
                }
                GestureEvent::HoldStart(trig, action) => {
                    if !output_enabled || paused_now {
                        continue;
                    }
                    if action == Action::Drag || action == Action::LeftButton {
                        if self.drag_track.is_none() {
                            // A thumb press lands where you aimed; a long-pinch drag
                            // starts where the cursor is now.
                            let rewind_ms = if action == Action::LeftButton { cfg.pointer.click_rewind_ms } else { 0 };
                            self.input.send(InputCmd::Down { button: MouseButton::Left, rewind_ms });
                            self.drag_track = Some(id);
                        }
                    } else if action.is_scroll() {
                        if let Some(t) = tracks.iter().find(|t| t.id == id) {
                            self.scroll = Some(ScrollState {
                                track: id,
                                action,
                                last: palm_centre(t, w, h),
                                travel: 0.0,
                                active: false,
                                last_update: now,
                            });
                        }
                    }
                    if let Some(hc) = self.hands.get_mut(&id) {
                        hc.label = format!("{} ({})", action.title(), trig_short(trig));
                    }
                }
                GestureEvent::HoldEnd(_, action) => {
                    if matches!(action, Action::Drag | Action::LeftButton) && self.drag_track == Some(id) {
                        self.input.send(InputCmd::Up { button: MouseButton::Left });
                        self.drag_track = None;
                    } else if action.is_scroll() && self.scroll.as_ref().is_some_and(|s| s.track == id) {
                        self.scroll = None;
                    }
                    if let Some(hc) = self.hands.get_mut(&id) {
                        hc.label.clear();
                    }
                }
                GestureEvent::Tap(..) => {}
            }
        }
        // A drag whose hand vanished for good is always released.
        if let Some(d) = self.drag_track {
            if !self.hands.contains_key(&d) {
                self.input.send(InputCmd::Up { button: MouseButton::Left });
                self.drag_track = None;
            }
        }

        // 7. Scrolling.
        let mut scrolling_track = None;
        if let Some(s) = self.scroll.as_mut() {
            if let Some(t) = tracks.iter().find(|t| t.id == s.track) {
                scrolling_track = Some(s.track);
                let p = palm_centre(t, w, h);
                let d = [p[0] - s.last[0], p[1] - s.last[1]];
                s.last = p;
                s.last_update = now;
                if !s.active {
                    s.travel += (d[0].powi(2) + d[1].powi(2)).sqrt();
                    if s.travel >= cfg.scroll.threshold {
                        s.active = true;
                    }
                } else if output_enabled {
                    let sign = if cfg.scroll.natural { -1.0 } else { 1.0 };
                    let k = 40.0;
                    let dy = if matches!(s.action, Action::ScrollVertical | Action::ScrollBoth) {
                        d[1] * k * cfg.scroll.vertical_speed * sign
                    } else {
                        0.0
                    };
                    let dx = if matches!(s.action, Action::ScrollHorizontal | Action::ScrollBoth) {
                        d[0] * k * cfg.scroll.horizontal_speed * sign
                    } else {
                        0.0
                    };
                    if dx != 0.0 || dy != 0.0 {
                        self.input.send(InputCmd::Scroll { dx, dy });
                    }
                }
            } else if now - s.last_update > Duration::from_millis(cfg.scroll.stop_delay_ms as u64) {
                self.scroll = None;
            }
        }

        // 8. Pointer motion from the owner hand's anchor point.
        let mut raw_pointer = None;
        let mut pointer_sent_at = None;
        let owner_track = self.owner.and_then(|o| tracks.iter().find(|t| t.id == o));
        if let Some(t) = owner_track {
            let a = anchor(t, w, h, tip_w);
            raw_pointer = Some(a);
            let hc = &self.hands[&t.id];
            let scrolling = scrolling_track == Some(t.id);
            // Index curled (fist, thumbs-up, ...) = "lift the mouse": hold still.
            let clutched = cfg.pointer.require_index && !hc.engine.index_up() && self.drag_track.is_none();
            // Hold the cursor still while a click gesture is closing, and while
            // the hand changes shape (that shifts the whole hand a little).
            let engaged = cfg.pointer.pinch_damping
                && self.hands.values().any(|hc| hc.engine.pinch_engaged(&cfg.gestures) || hc.engine.settling(now));
            let frozen = scrolling
                || clutched
                || (engaged && self.frozen_since.get_or_insert(now).elapsed() < MAX_FREEZE);
            if !engaged {
                self.frozen_since = None;
            }
            let sw = shared.screen_w.load(Ordering::SeqCst) as f32;
            let sh = shared.screen_h.load(Ordering::SeqCst) as f32;
            match cfg.pointer.mode {
                PointerMode::Relative => {
                    // Touchpad-style: hand movement moves the cursor from where it is.
                    // Both axes use the screen width so movement is isotropic.
                    let (fx, fy) = self.filter.filter(a[0] * sw, a[1] * sw, dt);
                    let prev = self.rel_prev.replace((fx, fy));
                    let held = self.steady.hold((fx, fy), cfg.pointer.steady_radius * sw, dt, now);
                    if let (Some((px0, py0)), false, false, true) = (prev, frozen, held, output_enabled) {
                        let (mut dx, mut dy) = (fx - px0, fy - py0);
                        // Speed-dependent gain: slow = precise, fast = travels far.
                        let v = (dx * dx + dy * dy).sqrt() / sw / dt; // frame widths per second
                        let accel = (0.45 + v / 0.45).clamp(0.45, 2.4) * (1.0 + cfg.pointer.acceleration * (v / 1.5).min(1.0));
                        let gain = 2.2 * cfg.pointer.sensitivity * accel;
                        dx *= gain;
                        dy *= gain;
                        let mag = (dx * dx + dy * dy).sqrt();
                        if mag < cfg.pointer.dead_zone_px.max(0.4) {
                            dx = 0.0;
                            dy = 0.0;
                        }
                        if cfg.pointer.max_speed > 0.0 && mag > cfg.pointer.max_speed * dt {
                            let k = cfg.pointer.max_speed * dt / mag;
                            dx *= k;
                            dy *= k;
                        }
                        if dx != 0.0 || dy != 0.0 {
                            self.input.send(InputCmd::Move { dx, dy });
                            self.idle_sent = false;
                            pointer_sent_at = Some(Instant::now());
                        }
                    }
                }
                PointerMode::Absolute => {
                    self.rel_prev = None;
                    let (mx, my) = self.map_to_screen(shared, cfg, a);
                    let (fx, fy) = self.filter.filter(mx, my, dt);
                    let r = cfg.pointer.region;
                    let px_per_frame = sw * cfg.pointer.sensitivity.max(0.1) / (r.x1 - r.x0).max(0.05);
                    let held = self.steady.hold((fx, fy), cfg.pointer.steady_radius * px_per_frame, dt, now);
                    if frozen || held {
                        // Track how far the hand drifted so we can glide back afterwards.
                        if let Some(last) = self.last_out {
                            self.offset = (last.0 - fx, last.1 - fy);
                        }
                    } else if output_enabled {
                        let decay = (-dt / 0.25).exp();
                        self.offset.0 *= decay;
                        self.offset.1 *= decay;
                        let (mut px, mut py) = (fx + self.offset.0, fy + self.offset.1);
                        if let Some((lx, ly)) = self.last_out {
                            let (mut dx, mut dy) = (px - lx, py - ly);
                            if cfg.pointer.acceleration > 0.0 {
                                let speed = (dx * dx + dy * dy).sqrt() / dt;
                                let gain = 1.0 + cfg.pointer.acceleration * (speed / 1500.0).min(1.5);
                                dx *= gain;
                                dy *= gain;
                            }
                            let mag = (dx * dx + dy * dy).sqrt();
                            if mag < cfg.pointer.dead_zone_px {
                                dx = 0.0;
                                dy = 0.0;
                            }
                            if cfg.pointer.max_speed > 0.0 && mag > cfg.pointer.max_speed * dt {
                                let k = cfg.pointer.max_speed * dt / mag;
                                dx *= k;
                                dy *= k;
                            }
                            px = lx + dx;
                            py = ly + dy;
                        }
                        px = px.clamp(0.0, sw - 1.0);
                        py = py.clamp(0.0, sh - 1.0);
                        self.last_out = Some((px, py));
                        self.input.send(InputCmd::Target { x: px, y: py, snap: false });
                        self.idle_sent = false;
                        pointer_sent_at = Some(Instant::now());
                    }
                }
            }
        } else if !self.idle_sent {
            self.input.send(InputCmd::Idle);
            self.filter.reset();
            self.steady.reset();
            self.last_out = None;
            self.rel_prev = None;
            self.offset = (0.0, 0.0);
            self.idle_sent = true;
        }

        // 9. UI views.
        let show_hl = cfg.general.show_finger_highlights;
        let hands = tracks
            .iter()
            .map(|t| {
                let hc = &self.hands[&t.id];
                let is_owner = self.owner == Some(t.id);
                let mut active = 0u8;
                let mut state = GestureState::Idle;
                if show_hl {
                    if is_owner && scrolling_track != Some(t.id) {
                        active |= 1 << 1;
                    }
                    if let Some(tr) = hc.engine.pressed() {
                        active |= 1 | tr.finger_bit();
                        state = GestureState::Clicking;
                    }
                }
                if self.drag_track == Some(t.id) {
                    state = GestureState::Dragging;
                }
                if scrolling_track == Some(t.id) {
                    state = GestureState::Scrolling;
                    active |= 1;
                }
                let mut lms = [[0.0f32; 2]; 21];
                for (i, l) in lms.iter_mut().enumerate() {
                    *l = norm(t, i, w, h);
                }
                let r = hc.engine.ratios;
                HandView {
                    side: hc.side,
                    landmarks: lms,
                    confidence: t.landmarks.presence,
                    low_confidence: t.landmarks.presence < low_conf_limit,
                    active_fingers: active,
                    is_owner,
                    state,
                    ratios: [r.pinch[0], r.pinch[1], r.pinch[2], r.pinch[3], r.press],
                    fingers: hc.engine.fingers,
                    gesture_label: hc.label.clone(),
                }
            })
            .collect();
        Update {
            hands,
            raw_pointer,
            pointer_sent_at,
            palm_facing: self.palm_facing,
        }
    }

    /// Map a normalised camera point through the active region to screen pixels.
    fn map_to_screen(&self, shared: &Shared, cfg: &Config, p: [f32; 2]) -> (f32, f32) {
        let sw = shared.screen_w.load(Ordering::SeqCst) as f32;
        let sh = shared.screen_h.load(Ordering::SeqCst) as f32;
        let r = cfg.pointer.region;
        let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
        let s = cfg.pointer.sensitivity.max(0.1);
        let u = ((p[0] - cx) / ((r.x1 - r.x0) / s) + 0.5).clamp(0.0, 1.0);
        let v = ((p[1] - cy) / ((r.y1 - r.y0) / s) + 0.5).clamp(0.0, 1.0);
        (u * (sw - 1.0), v * (sh - 1.0))
    }

    fn discrete(&mut self, shared: &Shared, cfg: &Config, action: Action, now: Instant) {
        let rewind_ms = cfg.pointer.click_rewind_ms;
        let click = |b, count| InputCmd::Click { button: b, rewind_ms, count };
        match action {
            Action::LeftClick => self.input.send(click(MouseButton::Left, 1)),
            Action::DoubleClick => self.input.send(click(MouseButton::Left, 2)),
            Action::RightClick => self.input.send(click(MouseButton::Right, 1)),
            Action::MiddleClick => self.input.send(click(MouseButton::Middle, 1)),
            Action::Back => self.input.send(InputCmd::Click { button: MouseButton::Back, rewind_ms: 0, count: 1 }),
            Action::Forward => self.input.send(InputCmd::Click { button: MouseButton::Forward, rewind_ms: 0, count: 1 }),
            Action::PauseResume => shared.push_command(crate::shared::Command::TogglePause),
            Action::None | Action::Drag | Action::LeftButton | Action::ScrollVertical | Action::ScrollHorizontal | Action::ScrollBoth => {}
        }
        let _ = now;
        tracing::debug!("action {action:?}");
    }
}

fn palm_centre(t: &Track, w: f32, h: f32) -> [f32; 2] {
    let idx = [0usize, 5, 9, 13, 17];
    let mut x = 0.0;
    let mut y = 0.0;
    for &i in &idx {
        x += t.landmarks.image[i][0];
        y += t.landmarks.image[i][1];
    }
    [x / 5.0 / w, y / 5.0 / h]
}

fn trig_short(t: Trigger) -> &'static str {
    match t {
        Trigger::PinchIndex => "thumb+index",
        Trigger::PinchMiddle => "thumb+middle",
        Trigger::PinchRing => "thumb+ring",
        Trigger::PinchLittle => "thumb+little",
        Trigger::ThumbTuck => "thumb tuck",
        Trigger::ThumbPress => "thumb press",
        Trigger::TwoFingers => "two fingers",
        Trigger::ThumbsUp => "thumbs up",
        Trigger::OpenPalm => "open palm",
        Trigger::Fist => "fist",
    }
}
