//! Versioned user configuration, persisted as TOML in the XDG config dir.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const CONFIG_VERSION: u32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Side::Left => "L",
            Side::Right => "R",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "Left",
            Side::Right => "Right",
        }
    }
}

/// A physical gesture that can be bound to actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// Thumb tip touches index tip.
    PinchIndex,
    /// Thumb tip touches middle tip.
    PinchMiddle,
    /// Thumb tip touches ring tip.
    PinchRing,
    /// Thumb tip touches little-finger tip.
    PinchLittle,
    /// Thumb tucked into the palm (the thumb "scroll zone"); move the hand to scroll.
    ThumbTuck,
    /// Point with the index, then press the thumb in against the side of the hand
    /// ("gun trigger"). The pointer keeps still because the index does not move.
    ThumbPress,
    /// Index + middle up, ring + little curled (peace sign).
    TwoFingers,
    /// Only the thumb up.
    ThumbsUp,
    /// All fingers spread.
    OpenPalm,
    /// All fingers curled.
    Fist,
}

impl Trigger {
    pub const ALL: [Trigger; 10] = [
        Trigger::ThumbPress,
        Trigger::PinchIndex,
        Trigger::PinchMiddle,
        Trigger::PinchRing,
        Trigger::PinchLittle,
        Trigger::TwoFingers,
        Trigger::ThumbsUp,
        Trigger::OpenPalm,
        Trigger::Fist,
        Trigger::ThumbTuck,
    ];
    pub fn is_pinch(self) -> bool {
        matches!(self, Trigger::PinchIndex | Trigger::PinchMiddle | Trigger::PinchRing | Trigger::PinchLittle)
    }
    pub fn is_pose(self) -> bool {
        matches!(self, Trigger::TwoFingers | Trigger::ThumbsUp | Trigger::OpenPalm | Trigger::Fist)
    }
    pub fn title(self) -> &'static str {
        match self {
            Trigger::PinchIndex => "Thumb + index pinch",
            Trigger::PinchMiddle => "Thumb + middle pinch",
            Trigger::PinchRing => "Thumb + ring pinch",
            Trigger::PinchLittle => "Thumb + little pinch",
            Trigger::ThumbTuck => "Thumb tucked into palm (scroll zone)",
            Trigger::ThumbPress => "Point, then press thumb in (gun trigger)",
            Trigger::TwoFingers => "Two fingers up (peace sign)",
            Trigger::ThumbsUp => "Thumbs up",
            Trigger::OpenPalm => "Open palm (all fingers)",
            Trigger::Fist => "Fist",
        }
    }
    /// Finger bit used for highlighting (0=thumb .. 4=little).
    pub fn finger_bit(self) -> u8 {
        match self {
            Trigger::PinchIndex => 1 << 1,
            Trigger::PinchMiddle => 1 << 2,
            Trigger::PinchRing => 1 << 3,
            Trigger::PinchLittle => 1 << 4,
            Trigger::ThumbTuck | Trigger::ThumbPress | Trigger::ThumbsUp => 1,
            Trigger::TwoFingers => (1 << 1) | (1 << 2),
            Trigger::OpenPalm => 0b11111,
            Trigger::Fist => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    None,
    LeftClick,
    /// Left button follows the gesture: down while held, up on release
    /// (quick = click, hold + move = drag, twice = double click).
    LeftButton,
    DoubleClick,
    RightClick,
    MiddleClick,
    Drag,
    ScrollVertical,
    ScrollHorizontal,
    ScrollBoth,
    Back,
    Forward,
    PauseResume,
}

impl Action {
    pub const ALL: [Action; 13] = [
        Action::None,
        Action::LeftClick,
        Action::LeftButton,
        Action::DoubleClick,
        Action::RightClick,
        Action::MiddleClick,
        Action::Drag,
        Action::ScrollVertical,
        Action::ScrollHorizontal,
        Action::ScrollBoth,
        Action::Back,
        Action::Forward,
        Action::PauseResume,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Action::None => "No action",
            Action::LeftClick => "Left click",
            Action::LeftButton => "Left button (hold = drag)",
            Action::DoubleClick => "Double click",
            Action::RightClick => "Right click / context menu",
            Action::MiddleClick => "Middle click",
            Action::Drag => "Drag and drop (left button)",
            Action::ScrollVertical => "Scroll vertical",
            Action::ScrollHorizontal => "Scroll horizontal",
            Action::ScrollBoth => "Scroll both directions",
            Action::Back => "Back",
            Action::Forward => "Forward",
            Action::PauseResume => "Pause / resume",
        }
    }
    /// Continuous actions last for as long as the gesture is held.
    pub fn is_continuous(self) -> bool {
        matches!(
            self,
            Action::Drag | Action::LeftButton | Action::ScrollVertical | Action::ScrollHorizontal | Action::ScrollBoth
        )
    }
    pub fn is_scroll(self) -> bool {
        matches!(
            self,
            Action::ScrollVertical | Action::ScrollHorizontal | Action::ScrollBoth
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Binding {
    pub trigger: Trigger,
    pub enabled: bool,
    /// Fired on a short pinch (or immediately on press when `hold` is None).
    pub tap: Action,
    /// Fired/started once the gesture is held for `gestures.hold_ms`.
    pub hold: Action,
    /// Threshold multiplier: >1 makes the gesture easier to trigger.
    pub sensitivity: f32,
}

impl Default for Binding {
    fn default() -> Self {
        Binding {
            trigger: Trigger::PinchIndex,
            enabled: true,
            tap: Action::None,
            hold: Action::None,
            sensitivity: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HandMapping {
    pub enabled: bool,
    pub bindings: Vec<Binding>,
}

impl Default for HandMapping {
    fn default() -> Self {
        let b = |trigger, tap, hold| Binding {
            trigger,
            enabled: true,
            tap,
            hold,
            sensitivity: 1.0,
        };
        HandMapping {
            enabled: true,
            bindings: vec![
                b(Trigger::ThumbPress, Action::LeftButton, Action::None),
                b(Trigger::PinchIndex, Action::LeftClick, Action::None),
                b(Trigger::PinchMiddle, Action::RightClick, Action::None),
                b(Trigger::PinchRing, Action::MiddleClick, Action::Drag),
                b(Trigger::PinchLittle, Action::Back, Action::Forward),
                b(Trigger::TwoFingers, Action::None, Action::ScrollVertical),
                b(Trigger::ThumbsUp, Action::None, Action::RightClick),
                Binding { enabled: false, ..b(Trigger::OpenPalm, Action::None, Action::None) },
                Binding { enabled: false, ..b(Trigger::Fist, Action::None, Action::None) },
                Binding { enabled: false, ..b(Trigger::ThumbTuck, Action::None, Action::ScrollVertical) },
            ],
        }
    }
}

impl HandMapping {
    pub fn binding(&self, t: Trigger) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.trigger == t && b.enabled)
    }
    pub fn binding_mut(&mut self, t: Trigger) -> &mut Binding {
        if let Some(i) = self.bindings.iter().position(|b| b.trigger == t) {
            &mut self.bindings[i]
        } else {
            self.bindings.push(Binding {
                trigger: t,
                ..Default::default()
            });
            self.bindings.last_mut().unwrap()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gestures {
    pub left: HandMapping,
    pub right: HandMapping,
    /// Pinch starts when tip distance / hand size drops below this.
    pub pinch_start: f32,
    /// Pinch releases when the ratio rises above this (hysteresis).
    pub pinch_release: f32,
    /// Thumb-tuck starts when thumb-tip-to-palm ratio is below this.
    pub tuck_start: f32,
    pub tuck_release: f32,
    /// Thumb-press ("gun trigger"): thumb tip to the side of the index/middle.
    pub press_start: f32,
    pub press_release: f32,
    /// Frames a gesture must be stable before it counts.
    pub stable_frames: u32,
    /// Time before a held gesture switches from tap to hold.
    pub hold_ms: u32,
    /// Interval used by the explicit "Double click" action.
    pub double_click_ms: u32,
    /// Ignore re-triggers this long after a release.
    pub cooldown_ms: u32,
}

impl Default for Gestures {
    fn default() -> Self {
        Gestures {
            left: HandMapping::default(),
            right: HandMapping::default(),
            pinch_start: 0.33,
            pinch_release: 0.45,
            tuck_start: 0.45,
            tuck_release: 0.60,
            press_start: 0.42,
            press_release: 0.55,
            stable_frames: 2,
            hold_ms: 350,
            double_click_ms: 80,
            cooldown_ms: 120,
        }
    }
}

impl Gestures {
    pub fn mapping(&self, side: Side) -> &HandMapping {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }
    pub fn mapping_mut(&mut self, side: Side) -> &mut HandMapping {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    OneEuro,
    Ema,
}

/// How hand movement maps to the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PointerMode {
    /// Like a touchpad: moving the hand moves the cursor from where it is.
    /// Works wherever the hand is in the camera view; make a fist to reposition.
    Relative,
    /// A region of the camera view maps directly onto the screen (needs calibration).
    Absolute,
}

/// Which point of the hand drives the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    /// Centre of the palm (wrist and knuckles): steadiest. Finger movements,
    /// such as pressing the thumb or pinching, do not move the cursor (default).
    Palm,
    /// Index fingertip: most direct, but the tip moves when you pinch.
    Fingertip,
    /// Mostly the index knuckle with some fingertip.
    Blend,
    /// Index knuckle only: steadiest; move the whole hand to point.
    Knuckle,
}

impl Anchor {
    /// Weight of the fingertip (landmark 8) vs the knuckle (landmark 5).
    pub fn tip_weight(self) -> f32 {
        match self {
            Anchor::Fingertip => 1.0,
            Anchor::Blend => 0.35,
            Anchor::Knuckle | Anchor::Palm => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ownership {
    MostRecentlyActive,
    LeftPriority,
    RightPriority,
}

/// Active camera region in normalized (mirrored) camera coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Region {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Default for Region {
    fn default() -> Self {
        Region {
            x0: 0.18,
            y0: 0.18,
            x1: 0.82,
            y1: 0.78,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pointer {
    /// Gain around the centre of the active region (>1 = less hand travel).
    pub sensitivity: f32,
    pub mode: PointerMode,
    /// The cursor only moves while the index finger is out; curl it (or make a
    /// fist / thumbs-up) to hold the cursor still and reposition your hand.
    pub require_index: bool,
    pub anchor: Anchor,
    pub filter: FilterKind,
    /// 0 = raw/fast, 1 = very smooth.
    pub smoothing: f32,
    /// One Euro speed coefficient (higher = less lag on fast moves).
    pub one_euro_beta: f32,
    /// 0 = off. Adds extra gain on fast movement.
    pub acceleration: f32,
    /// Ignore movements smaller than this many pixels.
    pub dead_zone_px: f32,
    /// Maximum cursor speed in px/s (0 = unlimited).
    pub max_speed: f32,
    pub mirror_camera: bool,
    pub swap_handedness: bool,
    /// Learned automatically while both hands are visible: +1 = you usually show
    /// the camera your palms, -1 = the backs of your hands. Used to tell left from
    /// right when only one hand is visible.
    pub palm_facing: f32,
    pub ownership: Ownership,
    pub region: Region,
    /// Clicks land where the cursor was this many ms before the pinch closed.
    pub click_rewind_ms: u32,
    /// Hold the cursor still while a pinch closes / is held, so clicks land where you aimed.
    pub pinch_damping: bool,
    /// Hold-still lock: once the hand rests, the cursor stays put until the hand
    /// moves more than this fraction of the camera width (0 = off).
    pub steady_radius: f32,
    /// Pointer interpolation time constant (ms) between camera frames.
    pub interpolation_ms: u32,
}

impl Default for Pointer {
    fn default() -> Self {
        Pointer {
            sensitivity: 1.0,
            mode: PointerMode::Relative,
            require_index: true,
            anchor: Anchor::Palm,
            filter: FilterKind::OneEuro,
            smoothing: 0.5,
            one_euro_beta: 0.02,
            acceleration: 0.0,
            dead_zone_px: 0.0,
            max_speed: 0.0,
            mirror_camera: true,
            swap_handedness: false,
            palm_facing: 0.5,
            ownership: Ownership::MostRecentlyActive,
            region: Region::default(),
            click_rewind_ms: 200,
            pinch_damping: true,
            steady_radius: 0.007,
            interpolation_ms: 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scroll {
    pub vertical_speed: f32,
    pub horizontal_speed: f32,
    pub natural: bool,
    /// Minimum hand travel (fraction of frame) before scrolling starts.
    pub threshold: f32,
    /// Keep scroll mode alive this long after the gesture flickers off.
    pub stop_delay_ms: u32,
}

impl Default for Scroll {
    fn default() -> Self {
        Scroll {
            vertical_speed: 1.0,
            horizontal_speed: 1.0,
            natural: false,
            threshold: 0.015,
            stop_delay_ms: 150,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerMode {
    LowPower,
    Balanced,
    Performance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    /// "auto" or a device path such as /dev/video0.
    pub device: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Minimum landmark-model hand presence score.
    pub hand_confidence: f32,
    /// Minimum palm-detector score.
    pub detection_confidence: f32,
    pub max_hands: u32,
    /// Close the camera while paused (privacy / power) instead of keeping it warm.
    pub release_on_pause: bool,
    pub power_mode: PowerMode,
    /// Webcam exposure strategy for dim rooms.
    pub exposure: Exposure,
    /// Software low-light / colour-cast correction before tracking.
    pub enhance: Enhance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exposure {
    /// Let the webcam expose longer (lower frame rate) only when the room is dark.
    Auto,
    /// Always keep the full frame rate (darker image in dim light).
    SteadyFps,
    /// Always allow longer exposure (brighter, but slower in dim light).
    Brighter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Enhance {
    /// Correct only dark or colour-tinted frames.
    Auto,
    On,
    Off,
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            device: "auto".into(),
            width: 640,
            height: 360,
            fps: 30,
            hand_confidence: 0.5,
            detection_confidence: 0.45,
            max_hands: 2,
            release_on_pause: true,
            power_mode: PowerMode::Balanced,
            exposure: Exposure::Auto,
            // Measured on a real dim, green-lit frame: brightening/white balance
            // amplified noise and lowered hand detection, so it is opt-in.
            enhance: Enhance::Off,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: ThemeChoice,
    pub accent_colour: String,
    pub circle_size: u32,
    pub opacity: f32,
    pub active_colour: String,
    pub inactive_colour: String,
    pub warning_colour: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance {
            theme: ThemeChoice::System,
            accent_colour: "#3584e4".into(),
            circle_size: 76,
            opacity: 0.6,
            active_colour: "#33d17a".into(),
            inactive_colour: "".into(),
            warning_colour: "#f5a623".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
pub struct Pos {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct OverlayPositions {
    pub left: Option<Pos>,
    pub right: Option<Pos>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub start_paused: bool,
    pub show_floating_circles: bool,
    pub show_hand_skeleton: bool,
    pub show_finger_highlights: bool,
    /// Keep a dim circle on screen when no hand is visible (so pause/resume is reachable).
    pub show_idle_indicator: bool,
    /// Grace period before a lost hand's circle hides.
    pub hide_delay_ms: u32,
    /// Global X11 hotkey for pause/resume, e.g. "<Ctrl><Alt>m". Empty disables it.
    pub pause_hotkey: String,
    /// Play a mouse-click sound when a button goes down / up.
    pub click_sounds: bool,
    /// 0.0 .. 1.0
    pub click_volume: f32,
}

impl Default for General {
    fn default() -> Self {
        General {
            start_paused: false,
            show_floating_circles: true,
            show_hand_skeleton: true,
            show_finger_highlights: true,
            show_idle_indicator: true,
            hide_delay_ms: 1500,
            pause_hotkey: "<Ctrl><Alt>m".into(),
            click_sounds: true,
            click_volume: 0.5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub config_version: u32,
    pub general: General,
    pub pointer: Pointer,
    pub scroll: Scroll,
    pub gestures: Gestures,
    pub camera: Camera,
    pub appearance: Appearance,
    /// Floating circle positions keyed by screen layout, e.g. "1920x1080".
    pub overlay_positions: BTreeMap<String, OverlayPositions>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            config_version: CONFIG_VERSION,
            general: General::default(),
            pointer: Pointer::default(),
            scroll: Scroll::default(),
            gestures: Gestures::default(),
            camera: Camera::default(),
            appearance: Appearance::default(),
            overlay_positions: BTreeMap::new(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("~/.config"))
        .join("airmouse")
}

pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}

impl Config {
    pub fn load() -> Config {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => match toml::from_str::<Config>(&text) {
                Ok(mut c) => {
                    let old = c.config_version;
                    c.migrate();
                    c.sanitize();
                    if old != c.config_version {
                        tracing::info!("migrated config v{old} -> v{}", c.config_version);
                        if let Err(e) = c.save() {
                            tracing::warn!("saving migrated config: {e:#}");
                        }
                    }
                    c
                }
                Err(e) => {
                    tracing::error!("config {} is invalid ({e}); using defaults", path.display());
                    let bak = path.with_extension("toml.invalid");
                    let _ = std::fs::copy(&path, &bak);
                    Config::default()
                }
            },
            Err(_) => Config::default(),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir)?;
        let text = toml::to_string_pretty(self)?;
        let tmp = dir.join("config.toml.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, config_path())?;
        Ok(())
    }

    fn migrate(&mut self) {
        // v1 -> v2: lighter, more transparent overlay; easier pinches;
        // region default moved down for the knuckle-blend anchor.
        // Only values still at the old defaults are changed.
        if self.config_version < 2 {
            let a = &mut self.appearance;
            if (a.opacity - 0.88).abs() < 1e-3 {
                a.opacity = 0.6;
            }
            if a.circle_size == 64 {
                a.circle_size = 76;
            }
            let g = &mut self.gestures;
            if (g.pinch_start - 0.30).abs() < 1e-3 && (g.pinch_release - 0.42).abs() < 1e-3 {
                g.pinch_start = 0.33;
                g.pinch_release = 0.45;
            }
            if (self.camera.hand_confidence - 0.6).abs() < 1e-3 {
                self.camera.hand_confidence = 0.5;
            }
            let r = self.pointer.region;
            if (r.x0 - 0.18).abs() < 1e-3 && (r.y0 - 0.12).abs() < 1e-3 && (r.x1 - 0.82).abs() < 1e-3 && (r.y1 - 0.72).abs() < 1e-3 {
                self.pointer.region = Region::default();
            }
        }
        // v2 -> v3: finger-pose gestures. Add the new default bindings (enabled)
        // and retire the thumb-tuck scroll in favour of the two-finger pose,
        // unless the user had customised it.
        if self.config_version < 3 {
            if (self.camera.detection_confidence - 0.5).abs() < 1e-3 {
                self.camera.detection_confidence = 0.45;
            }
            let defaults = HandMapping::default();
            for side in [Side::Left, Side::Right] {
                let m = self.gestures.mapping_mut(side);
                for d in &defaults.bindings {
                    if d.trigger.is_pose() || d.trigger == Trigger::ThumbPress {
                        m.bindings.retain(|b| b.trigger != d.trigger);
                        m.bindings.push(d.clone());
                    }
                }
                if let Some(t) = m.bindings.iter_mut().find(|b| b.trigger == Trigger::ThumbTuck) {
                    if t.tap == Action::None && t.hold == Action::ScrollVertical {
                        t.enabled = false;
                    }
                }
            }
        }
        // v3 -> v4: steadier cursor (palm anchor, hold-still lock, longer rewind).
        if self.config_version < 4 {
            let p = &mut self.pointer;
            if p.anchor == Anchor::Blend {
                p.anchor = Anchor::Palm;
            }
            if p.click_rewind_ms == 120 {
                p.click_rewind_ms = 200;
            }
        }
        self.config_version = CONFIG_VERSION;
        // Make sure every trigger exists in both mappings.
        for side in [Side::Left, Side::Right] {
            let defaults = HandMapping::default();
            let m = self.gestures.mapping_mut(side);
            for d in defaults.bindings {
                if !m.bindings.iter().any(|b| b.trigger == d.trigger) {
                    m.bindings.push(Binding {
                        enabled: false,
                        ..d
                    });
                }
            }
        }
    }

    fn sanitize(&mut self) {
        let p = &mut self.pointer;
        p.sensitivity = p.sensitivity.clamp(0.2, 5.0);
        p.smoothing = p.smoothing.clamp(0.0, 1.0);
        p.steady_radius = p.steady_radius.clamp(0.0, 0.05);
        let r = &mut p.region;
        r.x0 = r.x0.clamp(0.0, 0.95);
        r.y0 = r.y0.clamp(0.0, 0.95);
        r.x1 = r.x1.clamp(r.x0 + 0.05, 1.0);
        r.y1 = r.y1.clamp(r.y0 + 0.05, 1.0);
        let g = &mut self.gestures;
        if g.pinch_release <= g.pinch_start {
            g.pinch_release = g.pinch_start + 0.08;
        }
        if g.tuck_release <= g.tuck_start {
            g.tuck_release = g.tuck_start + 0.1;
        }
        self.camera.max_hands = self.camera.max_hands.clamp(1, 2);
        self.appearance.circle_size = self.appearance.circle_size.clamp(32, 256);
        self.appearance.opacity = self.appearance.opacity.clamp(0.2, 1.0);
    }

    /// Human-readable warnings about conflicting or useless gesture mappings.
    pub fn conflicts(&self) -> Vec<String> {
        let mut out = Vec::new();
        for side in [Side::Left, Side::Right] {
            let m = self.gestures.mapping(side);
            if !m.enabled {
                continue;
            }
            let mut drag_count = 0;
            for b in m.bindings.iter().filter(|b| b.enabled) {
                if b.tap.is_continuous() {
                    out.push(format!(
                        "{} hand: {} uses a continuous action ({}) as a tap; it will be treated as a hold.",
                        side.name(),
                        b.trigger.title(),
                        b.tap.title()
                    ));
                }
                if b.tap == Action::None && b.hold == Action::None {
                    out.push(format!(
                        "{} hand: {} is enabled but has no action.",
                        side.name(),
                        b.trigger.title()
                    ));
                }
                if b.tap == Action::Drag || b.hold == Action::Drag {
                    drag_count += 1;
                }
            }
            if drag_count > 2 {
                out.push(format!(
                    "{} hand: drag is assigned to more than one gesture.",
                    side.name()
                ));
            }
            let has_left = m
                .bindings
                .iter()
                .any(|b| b.enabled && (b.tap == Action::LeftClick || b.hold == Action::LeftClick));
            if !has_left {
                out.push(format!("{} hand: no gesture performs a left click.", side.name()));
            }
        }
        out
    }

    pub fn screen_key(w: i32, h: i32) -> String {
        format!("{w}x{h}")
    }
}

/// Parse a colour like "#rrggbb" or "#rrggbbaa" into RGBA floats.
pub fn parse_colour(s: &str) -> Option<(f64, f64, f64, f64)> {
    let s = s.trim().trim_start_matches('#');
    let h = |i: usize| u8::from_str_radix(s.get(i..i + 2)?, 16).ok().map(|v| v as f64 / 255.0);
    match s.len() {
        6 => Some((h(0)?, h(2)?, h(4)?, 1.0)),
        8 => Some((h(0)?, h(2)?, h(4)?, h(6)?)),
        _ => None,
    }
}
