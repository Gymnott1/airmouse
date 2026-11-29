//! Per-hand gesture recognition.
//!
//! Two kinds of signal feed one exclusive state machine per hand
//! (Idle -> Candidate -> Pressed -> Cooldown):
//!  * pinches: thumb tip to a fingertip distance, and the thumb "press" (gun trigger);
//!  * finger poses: which fingers are up (index only, peace sign, thumbs-up, ...).
//!
//! Distances use the model's metric "world" landmarks divided by hand size, so
//! they do not depend on distance to the camera or on hand rotation. Every
//! signal has separate start/release thresholds (hysteresis), and finger
//! up/down states have their own hysteresis, so nothing flickers.

use crate::config::{Action, Gestures, HandMapping, Trigger};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GestureEvent {
    /// A short gesture completed (or a press with no hold action).
    Tap(Trigger, Action),
    /// Gesture held long enough: continuous actions start, discrete ones fire.
    HoldStart(Trigger, Action),
    /// A continuous hold action ended (release, tracking loss, cancel).
    HoldEnd(Trigger, Action),
    /// The gesture was pressed.
    Pressed(Trigger),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Candidate { trigger: Trigger, frames: u32 },
    Pressed { trigger: Trigger, since: Instant, tap_fired: bool, hold_fired: bool },
    Cooldown { until: Instant },
}

pub const THUMB: u8 = 1;
pub const INDEX: u8 = 1 << 1;
pub const MIDDLE: u8 = 1 << 2;
pub const RING: u8 = 1 << 3;
pub const LITTLE: u8 = 1 << 4;
const FOUR: u8 = INDEX | MIDDLE | RING | LITTLE;

#[derive(Debug, Clone, Copy, Default)]
pub struct Ratios {
    /// Thumb-to-fingertip distance / hand size for index, middle, ring, little.
    pub pinch: [f32; 4],
    /// Thumb tip to palm (middle/ring/little knuckles) / hand size.
    pub tuck: f32,
    /// Thumb tip to the side of the index (knuckle, middle joint) / hand size.
    pub press: f32,
    /// Fingertip to its own knuckle / hand size (small = curled into the palm).
    pub reach: [f32; 4],
    /// Straightness (cosine of the middle-joint bend) for thumb..little.
    pub straight: [f32; 5],
    /// Thumb tip to palm centre / hand size (large = thumb stuck out).
    pub thumb_out: f32,
}

pub fn compute_ratios(world: &[[f32; 3]; 21]) -> Ratios {
    let d = |a: usize, b: usize| {
        let (p, q) = (world[a], world[b]);
        ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
    };
    let cos = |a: usize, b: usize, c: usize| {
        let v1 = [world[b][0] - world[a][0], world[b][1] - world[a][1], world[b][2] - world[a][2]];
        let v2 = [world[c][0] - world[b][0], world[c][1] - world[b][1], world[c][2] - world[b][2]];
        let n1 = (v1[0] * v1[0] + v1[1] * v1[1] + v1[2] * v1[2]).sqrt().max(1e-6);
        let n2 = (v2[0] * v2[0] + v2[1] * v2[1] + v2[2] * v2[2]).sqrt().max(1e-6);
        (v1[0] * v2[0] + v1[1] * v2[1] + v1[2] * v2[2]) / (n1 * n2)
    };
    let size = d(0, 9).max(1e-4);
    let mut straight = [0.0f32; 5];
    straight[0] = cos(2, 3, 4);
    for (k, (m, p, t)) in [(5, 6, 8), (9, 10, 12), (13, 14, 16), (17, 18, 20)].iter().enumerate() {
        let mut c = cos(*m, *p, *t);
        // A fingertip folded back towards the wrist is never "up".
        if d(0, *t) < d(0, *p) {
            c = c.min(-0.2);
        }
        straight[k + 1] = c;
    }
    Ratios {
        pinch: [d(4, 8) / size, d(4, 12) / size, d(4, 16) / size, d(4, 20) / size],
        tuck: d(4, 9).min(d(4, 13)).min(d(4, 17)) / size,
        press: d(4, 5).min(d(4, 6)).min(d(4, 10)) / size,
        reach: [d(8, 5) / size, d(12, 9) / size, d(16, 13) / size, d(20, 17) / size],
        straight,
        thumb_out: d(4, 9) / size,
    }
}

/// Update finger up/down states with hysteresis.
fn update_fingers(prev: u8, r: &Ratios) -> u8 {
    let mut f = prev;
    // Thumb: stuck out and fairly straight.
    let t_on = r.thumb_out > 0.75 && r.straight[0] > 0.5;
    let t_off = r.thumb_out < 0.6 || r.straight[0] < 0.2;
    if t_on {
        f |= THUMB;
    } else if t_off {
        f &= !THUMB;
    }
    for k in 0..4 {
        let bit = 1 << (k + 1);
        let on = r.straight[k + 1] > 0.6 && r.reach[k] > 0.5;
        let off = r.straight[k + 1] < 0.3 || r.reach[k] < 0.38;
        if on {
            f |= bit;
        } else if off {
            f &= !bit;
        }
    }
    f
}

/// Does the current finger state match a pose trigger?
fn pose_matches(t: Trigger, f: u8) -> bool {
    let four = f & FOUR;
    match t {
        Trigger::TwoFingers => four == INDEX | MIDDLE,
        Trigger::ThumbsUp => f & THUMB != 0 && four == 0,
        Trigger::OpenPalm => four == FOUR && f & THUMB != 0,
        Trigger::Fist => four == 0 && f & THUMB == 0,
        _ => false,
    }
}

pub struct GestureEngine {
    phase: Phase,
    /// Smallest pinch ratio on the previous frame (to see whether a pinch is closing).
    prev_min: f32,
    /// The continuous action currently running, if any.
    pub continuous: Option<(Trigger, Action)>,
    pub ratios: Ratios,
    /// Finger up/down bitmask (bit 0 = thumb .. bit 4 = little).
    pub fingers: u8,
    /// Last time the thumb was clearly out while pointing ("cocked" for a press).
    thumb_cocked_at: Option<Instant>,
    /// Thumb-press ratio on the previous frame (to see whether the thumb is moving in).
    prev_press: f32,
    /// When a finger other than the index last went up or down.
    shape_changed_at: Option<Instant>,
}

impl Default for GestureEngine {
    fn default() -> Self {
        GestureEngine {
            phase: Phase::Idle,
            prev_min: f32::MAX,
            continuous: None,
            ratios: Ratios::default(),
            fingers: 0,
            thumb_cocked_at: None,
            prev_press: f32::MAX,
            shape_changed_at: None,
        }
    }
}

impl GestureEngine {
    /// The trigger currently pressed, if any.
    pub fn pressed(&self) -> Option<Trigger> {
        match self.phase {
            Phase::Pressed { trigger, .. } => Some(trigger),
            _ => None,
        }
    }

    pub fn index_up(&self) -> bool {
        self.fingers & INDEX != 0
    }

    /// True while a click gesture is closing, held (without a running drag/scroll)
    /// or just released: the cursor is held still so clicks land where you aimed.
    pub fn pinch_engaged(&self, g: &Gestures) -> bool {
        if self.continuous.is_some_and(|(_, a)| a != Action::LeftButton) {
            return false;
        }
        if let Some((_, Action::LeftButton)) = self.continuous {
            // Button held: let the pointer move (this is a drag) once settled.
            return matches!(self.phase, Phase::Pressed { since, .. } if since.elapsed() < Duration::from_millis(250));
        }
        let m = self.ratios.pinch.iter().cloned().fold(f32::MAX, f32::min);
        let r = &self.ratios;
        // The thumb is on its way in for a gun-trigger press.
        let thumb_closing = self.fingers & INDEX != 0
            && self.thumb_cocked_at.is_some_and(|t0| t0.elapsed() < Duration::from_millis(900))
            && r.press < g.press_release * 1.15
            && r.press < self.prev_press - 0.006;
        match self.phase {
            Phase::Candidate { trigger, .. } | Phase::Pressed { trigger, .. } => trigger.is_pinch() || trigger == Trigger::ThumbPress,
            Phase::Cooldown { .. } => true,
            Phase::Idle => (m < g.pinch_start * 1.3 && m < self.prev_min - 0.008) || thumb_closing,
        }
    }

    /// The hand is changing shape (a finger other than the index just went up
    /// or down). Hand shape changes shift the whole hand a little, so the
    /// cursor waits for it to settle.
    pub fn settling(&self, now: Instant) -> bool {
        self.shape_changed_at.is_some_and(|t| now - t < Duration::from_millis(180))
    }

    /// End everything (tracking lost, pause). Returns HoldEnd for a running continuous action.
    pub fn cancel(&mut self) -> Vec<GestureEvent> {
        self.phase = Phase::Idle;
        match self.continuous.take() {
            Some((t, a)) => vec![GestureEvent::HoldEnd(t, a)],
            None => vec![],
        }
    }

    /// Activation level of a trigger: < 1 means "on" (smaller = stronger).
    fn level(&self, t: Trigger, g: &Gestures, sens: f32) -> f32 {
        let r = &self.ratios;
        match t {
            Trigger::PinchIndex => r.pinch[0] / (g.pinch_start * sens),
            Trigger::PinchMiddle => r.pinch[1] / (g.pinch_start * sens),
            Trigger::PinchRing => r.pinch[2] / (g.pinch_start * sens),
            Trigger::PinchLittle => r.pinch[3] / (g.pinch_start * sens),
            Trigger::ThumbTuck => r.tuck / (g.tuck_start * sens),
            Trigger::ThumbPress => r.press / (g.press_start * sens),
            _ => {
                if pose_matches(t, self.fingers) {
                    0.5
                } else {
                    2.0
                }
            }
        }
    }

    /// Level above which a pressed trigger is released.
    fn release_level(t: Trigger, g: &Gestures) -> f32 {
        match t {
            Trigger::ThumbTuck => g.tuck_release / g.tuck_start,
            Trigger::ThumbPress => g.press_release / g.press_start,
            t if t.is_pinch() => g.pinch_release / g.pinch_start,
            _ => 1.0,
        }
    }

    /// Is `t` allowed to start right now (beyond its level)?
    fn eligible(&self, t: Trigger, now: Instant) -> bool {
        let r = &self.ratios;
        let f = self.fingers;
        match t {
            // A pinch needs the fingertip out of the palm: a fist or a curled
            // finger next to the thumb is not a pinch.
            Trigger::PinchIndex => r.reach[0] > 0.4 && f & FOUR != 0,
            Trigger::PinchMiddle => r.reach[1] > 0.4 && f & FOUR != 0,
            Trigger::PinchRing => r.reach[2] > 0.4 && f & FOUR != 0 && !pose_matches(Trigger::TwoFingers, f),
            Trigger::PinchLittle => r.reach[3] > 0.4 && f & FOUR != 0 && !pose_matches(Trigger::TwoFingers, f),
            // Gun trigger: index pointing, and the thumb was out a moment ago,
            // so a thumb that simply rests folded while pointing never clicks.
            Trigger::ThumbPress => f & INDEX != 0 && self.thumb_cocked_at.is_some_and(|t0| now - t0 < Duration::from_millis(900)),
            _ => true,
        }
    }

    pub fn update(&mut self, world: &[[f32; 3]; 21], map: &HandMapping, g: &Gestures, now: Instant) -> Vec<GestureEvent> {
        self.prev_min = self.ratios.pinch.iter().cloned().fold(f32::MAX, f32::min);
        self.prev_press = self.ratios.press;
        self.ratios = compute_ratios(world);
        let before = self.fingers;
        self.fingers = update_fingers(self.fingers, &self.ratios);
        if (before ^ self.fingers) & !INDEX != 0 {
            self.shape_changed_at = Some(now);
        }
        if self.fingers & INDEX != 0 && self.ratios.press > g.press_release {
            self.thumb_cocked_at = Some(now);
        }
        let mut ev = Vec::new();
        if !map.enabled {
            ev.extend(self.cancel());
            return ev;
        }

        // Pick the best candidate: pinches (closest wins), then the thumb press,
        // then finger poses, then the thumb tuck.
        let sens_of = |t: Trigger| map.binding(t).map(|b| b.sensitivity);
        let mut best: Option<(Trigger, f32)> = None;
        let mut any_pinch_near = false;
        for t in [Trigger::PinchIndex, Trigger::PinchMiddle, Trigger::PinchRing, Trigger::PinchLittle] {
            let near = self.level(t, g, 1.0) < Self::release_level(t, g);
            if near && self.eligible(t, now) {
                any_pinch_near = true;
            }
            if let Some(s) = sens_of(t) {
                let l = self.level(t, g, s);
                if l < 1.0 && self.eligible(t, now) && best.is_none_or(|(_, bl)| l < bl) {
                    best = Some((t, l));
                }
            }
        }
        if best.is_none() {
            for t in [Trigger::ThumbPress, Trigger::TwoFingers, Trigger::ThumbsUp, Trigger::OpenPalm, Trigger::Fist] {
                if let Some(s) = sens_of(t) {
                    let l = self.level(t, g, s);
                    if l < 1.0 && self.eligible(t, now) {
                        best = Some((t, l));
                        break;
                    }
                }
            }
        }
        if best.is_none() && !any_pinch_near {
            if let Some(s) = sens_of(Trigger::ThumbTuck) {
                let l = self.level(Trigger::ThumbTuck, g, s);
                if l < 1.0 {
                    best = Some((Trigger::ThumbTuck, l));
                }
            }
        }

        let hold_dur = Duration::from_millis(g.hold_ms as u64);
        // Poses need a little longer to be sure they are not a transition.
        let stable_for = |t: Trigger| if t.is_pose() { g.stable_frames.max(3) } else { g.stable_frames };
        self.phase = match self.phase {
            Phase::Cooldown { until } if now < until => Phase::Cooldown { until },
            Phase::Cooldown { .. } | Phase::Idle => match best {
                Some((trigger, _)) => {
                    if stable_for(trigger) <= 1 {
                        self.press(trigger, map, now, &mut ev)
                    } else {
                        Phase::Candidate { trigger, frames: 1 }
                    }
                }
                None => Phase::Idle,
            },
            Phase::Candidate { trigger, frames } => {
                let sens = sens_of(trigger).unwrap_or(1.0);
                let still = self.level(trigger, g, sens) < Self::release_level(trigger, g)
                    && (!trigger.is_pinch() || self.eligible(trigger, now));
                match best {
                    Some((t, _)) if t != trigger && !still => Phase::Candidate { trigger: t, frames: 1 },
                    _ if still => {
                        if frames + 1 >= stable_for(trigger) {
                            self.press(trigger, map, now, &mut ev)
                        } else {
                            Phase::Candidate { trigger, frames: frames + 1 }
                        }
                    }
                    _ => Phase::Idle,
                }
            }
            Phase::Pressed { trigger, since, tap_fired, mut hold_fired } => {
                let b = map.binding(trigger).cloned().unwrap_or_default();
                let released = self.level(trigger, g, b.sensitivity) > Self::release_level(trigger, g)
                    // Thumb-tuck also ends when a pinch takes over.
                    || (trigger == Trigger::ThumbTuck && any_pinch_near && self.continuous.is_none());
                if released {
                    if let Some((t, a)) = self.continuous.take() {
                        ev.push(GestureEvent::HoldEnd(t, a));
                    } else if !tap_fired && !hold_fired {
                        let tap = if b.tap.is_continuous() { Action::None } else { b.tap };
                        if tap != Action::None {
                            ev.push(GestureEvent::Tap(trigger, tap));
                        }
                    }
                    if trigger == Trigger::ThumbPress {
                        // Allow a quick second press for a double click.
                        self.thumb_cocked_at = Some(now);
                    }
                    Phase::Cooldown { until: now + Duration::from_millis(g.cooldown_ms as u64) }
                } else {
                    if !hold_fired && !tap_fired && now.duration_since(since) >= hold_dur && b.hold != Action::None {
                        hold_fired = true;
                        ev.push(GestureEvent::HoldStart(trigger, b.hold));
                        if b.hold.is_continuous() {
                            self.continuous = Some((trigger, b.hold));
                        }
                    }
                    Phase::Pressed { trigger, since, tap_fired, hold_fired }
                }
            }
        };
        ev
    }

    fn press(&mut self, trigger: Trigger, map: &HandMapping, now: Instant, ev: &mut Vec<GestureEvent>) -> Phase {
        let b = map.binding(trigger).cloned().unwrap_or_default();
        ev.push(GestureEvent::Pressed(trigger));
        let mut tap_fired = false;
        let mut hold_fired = false;
        // Continuous action used as tap (or hold with no tap): start right away.
        let immediate_cont = if b.tap.is_continuous() {
            Some(b.tap)
        } else if b.tap == Action::None && b.hold.is_continuous() {
            Some(b.hold)
        } else {
            None
        };
        if let Some(a) = immediate_cont {
            ev.push(GestureEvent::HoldStart(trigger, a));
            self.continuous = Some((trigger, a));
            hold_fired = true;
        } else if b.hold == Action::None && b.tap != Action::None {
            // No hold alternative: fire immediately for the snappiest click.
            ev.push(GestureEvent::Tap(trigger, b.tap));
            tap_fired = true;
        }
        Phase::Pressed { trigger, since: now, tap_fired, hold_fired }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    /// Synthetic world landmarks. Wrist at origin, fingers point up (-y).
    /// `up` = which of index..little are extended; thumb position given explicitly.
    fn hand_pose(up: [bool; 4], thumb: [f32; 3]) -> [[f32; 3]; 21] {
        let mut w = [[0.0f32; 3]; 21];
        let xs = [-0.03, -0.01, 0.01, 0.03];
        for k in 0..4 {
            let m = 5 + k * 4;
            let x = xs[k];
            w[m] = [x, -0.09, 0.0];
            if up[k] {
                w[m + 1] = [x, -0.12, 0.0];
                w[m + 2] = [x, -0.14, 0.0];
                w[m + 3] = [x, -0.16, 0.0];
            } else {
                // Curled: PIP forward, tip folded back near the palm.
                w[m + 1] = [x, -0.10, -0.025];
                w[m + 2] = [x, -0.085, -0.035];
                w[m + 3] = [x, -0.075, -0.02];
            }
        }
        w[1] = [-0.03, -0.02, 0.0];
        w[2] = [-0.05, -0.04, 0.0];
        let t = thumb;
        w[3] = [(w[2][0] + t[0]) / 2.0, (w[2][1] + t[1]) / 2.0, (w[2][2] + t[2]) / 2.0];
        w[4] = t;
        w
    }

    const THUMB_OUT: [f32; 3] = [-0.11, -0.08, 0.0];

    fn run(e: &mut GestureEngine, w: &[[f32; 3]; 21], c: &Config, t0: Instant, ms: u64) -> Vec<GestureEvent> {
        e.update(w, &c.gestures.left, &c.gestures, t0 + Duration::from_millis(ms))
    }

    #[test]
    fn finger_states_follow_pose() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        run(&mut e, &hand_pose([true, false, false, false], THUMB_OUT), &c, t0, 0);
        assert_eq!(e.fingers, THUMB | INDEX);
        run(&mut e, &hand_pose([true, true, false, false], [-0.03, -0.08, -0.03]), &c, t0, 33);
        assert_eq!(e.fingers & FOUR, INDEX | MIDDLE);
    }

    #[test]
    fn index_pinch_clicks_once() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        // OK sign: index tip meets thumb, others up.
        let mut w = hand_pose([true, true, true, true], THUMB_OUT);
        w[4] = [w[8][0] + 0.005, w[8][1], w[8][2]];
        let mut all = vec![];
        for i in 0..10 {
            all.extend(run(&mut e, &w, &c, t0, i * 33));
        }
        let taps = all.iter().filter(|e| matches!(e, GestureEvent::Tap(_, Action::LeftClick))).count();
        assert_eq!(taps, 1, "{all:?}");
    }

    #[test]
    fn fist_never_pinches() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        // Fist with the thumb resting on the curled index tip.
        let mut w = hand_pose([false, false, false, false], THUMB_OUT);
        w[4] = [w[8][0] + 0.004, w[8][1], w[8][2]];
        let mut all = vec![];
        for i in 0..15 {
            all.extend(run(&mut e, &w, &c, t0, i * 33));
        }
        assert!(all.iter().all(|e| !matches!(e, GestureEvent::Tap(..))), "{all:?}");
    }

    #[test]
    fn gun_trigger_presses_left_button() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        let mut all = vec![];
        // Point with thumb out (cocked)...
        for i in 0..4 {
            all.extend(run(&mut e, &hand_pose([true, false, false, false], THUMB_OUT), &c, t0, i * 33));
        }
        // ...press the thumb against the index knuckle...
        let pressed = hand_pose([true, false, false, false], [-0.03, -0.1, -0.01]);
        for i in 4..10 {
            all.extend(run(&mut e, &pressed, &c, t0, i * 33));
        }
        assert!(all.contains(&GestureEvent::HoldStart(Trigger::ThumbPress, Action::LeftButton)), "{all:?}");
        // ...and release.
        let ev = run(&mut e, &hand_pose([true, false, false, false], THUMB_OUT), &c, t0, 400);
        assert!(ev.contains(&GestureEvent::HoldEnd(Trigger::ThumbPress, Action::LeftButton)), "{ev:?}");
    }

    #[test]
    fn resting_folded_thumb_does_not_click() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        // Pointing with the thumb folded from the start (never cocked).
        let w = hand_pose([true, false, false, false], [-0.03, -0.1, -0.01]);
        let mut all = vec![];
        for i in 0..20 {
            all.extend(run(&mut e, &w, &c, t0, i * 33));
        }
        assert!(all.iter().all(|e| !matches!(e, GestureEvent::HoldStart(Trigger::ThumbPress, _))), "{all:?}");
    }

    #[test]
    fn peace_sign_scrolls() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        let w = hand_pose([true, true, false, false], [-0.02, -0.07, -0.03]);
        let mut all = vec![];
        for i in 0..8 {
            all.extend(run(&mut e, &w, &c, t0, i * 33));
        }
        assert!(all.contains(&GestureEvent::HoldStart(Trigger::TwoFingers, Action::ScrollVertical)), "{all:?}");
        assert!(all.iter().all(|e| !matches!(e, GestureEvent::Tap(..))), "{all:?}");
    }

    #[test]
    fn thumbs_up_right_clicks_after_hold() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        let w = hand_pose([false, false, false, false], [-0.05, -0.16, 0.0]);
        let mut all = vec![];
        for i in 0..20 {
            all.extend(run(&mut e, &w, &c, t0, i * 33));
        }
        let n = all.iter().filter(|e| matches!(e, GestureEvent::HoldStart(Trigger::ThumbsUp, Action::RightClick))).count();
        assert_eq!(n, 1, "{all:?}");
    }

    #[test]
    fn cancel_releases_continuous() {
        let c = Config::default();
        let mut e = GestureEngine::default();
        let t0 = Instant::now();
        let w = hand_pose([true, true, false, false], [-0.02, -0.07, -0.03]);
        for i in 0..8 {
            run(&mut e, &w, &c, t0, i * 33);
        }
        assert_eq!(e.cancel(), vec![GestureEvent::HoldEnd(Trigger::TwoFingers, Action::ScrollVertical)]);
        assert!(e.cancel().is_empty());
    }
}
