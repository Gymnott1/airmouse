//! GTK4 Settings window. Every change applies live and is auto-saved.

use crate::config::{Action, Anchor, Config, Enhance, Exposure, FilterKind, PointerMode, HandMapping, Ownership, PowerMode, Side, ThemeChoice, Trigger};
use crate::shared::{CameraStatus, Command, Shared};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;

struct Ctx {
    shared: Arc<Shared>,
    save_pending: Cell<bool>,
    /// Labels refreshed by `tick`.
    live: RefCell<Live>,
    rebuild: RefCell<Option<Box<dyn Fn()>>>,
}

#[derive(Default)]
struct Live {
    status: Option<gtk::Label>,
    gestures: Option<gtk::Label>,
    camera: Option<gtk::Label>,
    conflicts: Option<gtk::Label>,
    pause_btn: Option<gtk::Button>,
    preview: Option<gtk::DrawingArea>,
}

impl Ctx {
    fn cfg(&self) -> Arc<Config> {
        self.shared.config()
    }
    /// Apply an edit to the live config and schedule a save.
    fn edit(self: &Rc<Self>, f: impl FnOnce(&mut Config)) {
        let mut c = (*self.shared.config()).clone();
        f(&mut c);
        self.shared.set_config(c);
        if let Some(l) = self.live.borrow().conflicts.as_ref() {
            set_conflicts(l, &self.cfg());
        }
        if !self.save_pending.replace(true) {
            let me = self.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
                me.save_pending.set(false);
                if let Err(e) = me.shared.config().save() {
                    tracing::error!("saving config: {e:#}");
                }
            });
        }
    }
    fn rebuild(&self) {
        if let Some(f) = self.rebuild.borrow().as_ref() {
            f();
        }
    }
}

fn set_conflicts(l: &gtk::Label, c: &Config) {
    let w = c.conflicts();
    if w.is_empty() {
        l.set_text("No conflicts.");
    } else {
        l.set_text(&format!("⚠ {}", w.join("\n⚠ ")));
    }
}

// ---------- small widget builders ----------

struct Page {
    grid: gtk::Grid,
    row: i32,
}

impl Page {
    fn new() -> Page {
        let grid = gtk::Grid::builder()
            .row_spacing(8)
            .column_spacing(16)
            .margin_top(18)
            .margin_bottom(18)
            .margin_start(22)
            .margin_end(22)
            .build();
        Page { grid, row: 0 }
    }
    fn section(&mut self, title: &str) {
        let l = gtk::Label::new(None);
        l.set_markup(&format!("<b>{}</b>", glib::markup_escape_text(title)));
        l.set_xalign(0.0);
        if self.row > 0 {
            l.set_margin_top(12);
        }
        self.grid.attach(&l, 0, self.row, 2, 1);
        self.row += 1;
    }
    fn add(&mut self, label: &str, w: &impl IsA<gtk::Widget>, help: &str) {
        let l = gtk::Label::new(Some(label));
        l.set_xalign(0.0);
        l.set_hexpand(true);
        if !help.is_empty() {
            l.set_tooltip_text(Some(help));
            w.set_tooltip_text(Some(help));
        }
        w.set_halign(gtk::Align::End);
        w.set_valign(gtk::Align::Center);
        self.grid.attach(&l, 0, self.row, 1, 1);
        self.grid.attach(w, 1, self.row, 1, 1);
        self.row += 1;
    }
    fn full(&mut self, w: &impl IsA<gtk::Widget>) {
        self.grid.attach(w, 0, self.row, 2, 1);
        self.row += 1;
    }
    fn note(&mut self, text: &str) {
        let l = gtk::Label::new(Some(text));
        l.set_xalign(0.0);
        l.set_wrap(true);
        l.set_max_width_chars(70);
        l.add_css_class("dim-label");
        self.full(&l);
    }
    fn scrolled(self) -> gtk::ScrolledWindow {
        gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&self.grid)
            .vexpand(true)
            .build()
    }
}

fn switch(ctx: &Rc<Ctx>, get: impl Fn(&Config) -> bool, set: impl Fn(&mut Config, bool) + 'static) -> gtk::Switch {
    let s = gtk::Switch::new();
    s.set_active(get(&ctx.cfg()));
    let ctx = ctx.clone();
    s.connect_active_notify(move |s| {
        let v = s.is_active();
        ctx.edit(|c| set(c, v));
    });
    s
}

fn spin(
    ctx: &Rc<Ctx>,
    min: f64,
    max: f64,
    step: f64,
    digits: u32,
    get: impl Fn(&Config) -> f64,
    set: impl Fn(&mut Config, f64) + 'static,
) -> gtk::SpinButton {
    let s = gtk::SpinButton::with_range(min, max, step);
    s.set_digits(digits);
    s.set_value(get(&ctx.cfg()));
    s.set_width_chars(7);
    let ctx = ctx.clone();
    s.connect_value_changed(move |s| {
        let v = s.value();
        ctx.edit(|c| set(c, v));
    });
    s
}

fn dropdown(ctx: &Rc<Ctx>, items: &[&str], get: impl Fn(&Config) -> u32, set: impl Fn(&mut Config, u32) + 'static) -> gtk::DropDown {
    let d = gtk::DropDown::from_strings(items);
    d.set_selected(get(&ctx.cfg()));
    let ctx = ctx.clone();
    d.connect_selected_notify(move |d| {
        let v = d.selected();
        ctx.edit(|c| set(c, v));
    });
    d
}

fn colour(ctx: &Rc<Ctx>, get: impl Fn(&Config) -> String, set: impl Fn(&mut Config, String) + 'static) -> gtk::ColorDialogButton {
    let b = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
    if let Ok(rgba) = gdk::RGBA::parse(get(&ctx.cfg()).as_str()) {
        b.set_rgba(&rgba);
    }
    let ctx = ctx.clone();
    b.connect_rgba_notify(move |b| {
        let c = b.rgba();
        let hex = format!(
            "#{:02x}{:02x}{:02x}",
            (c.red() * 255.0).round() as u8,
            (c.green() * 255.0).round() as u8,
            (c.blue() * 255.0).round() as u8
        );
        ctx.edit(|cfg| set(cfg, hex));
    });
    b
}

fn button(label: &str, f: impl Fn() + 'static) -> gtk::Button {
    let b = gtk::Button::with_label(label);
    b.connect_clicked(move |_| f());
    b
}

fn hbox(children: &[&gtk::Widget]) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    for c in children {
        b.append(*c);
    }
    b
}

// ---------- pages ----------

fn page_general(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    p.section("Controller");
    let sh = ctx.shared.clone();
    let pause = button(if sh.is_paused() { "Resume" } else { "Pause" }, move || sh.push_command(Command::TogglePause));
    ctx.live.borrow_mut().pause_btn = Some(pause.clone());
    let sh = ctx.shared.clone();
    let calib = button("Calibrate…", move || sh.push_command(Command::Calibrate));
    let sh = ctx.shared.clone();
    let quit = button("Exit AirMouse", move || sh.push_command(Command::Quit));
    quit.add_css_class("destructive-action");
    p.full(&hbox(&[pause.upcast_ref(), calib.upcast_ref(), quit.upcast_ref()]));

    p.section("Display");
    p.add("Show floating circles", &switch(ctx, |c| c.general.show_floating_circles, |c, v| c.general.show_floating_circles = v), "");
    p.add("Show hand skeleton", &switch(ctx, |c| c.general.show_hand_skeleton, |c, v| c.general.show_hand_skeleton = v), "");
    p.add("Highlight active fingers", &switch(ctx, |c| c.general.show_finger_highlights, |c, v| c.general.show_finger_highlights = v), "");
    p.add(
        "Idle indicator when no hand is visible",
        &switch(ctx, |c| c.general.show_idle_indicator, |c, v| c.general.show_idle_indicator = v),
        "Keeps one dim circle on screen so play/pause is always reachable.",
    );
    p.add(
        "Hide circle after hand is lost (ms)",
        &spin(ctx, 0.0, 10000.0, 100.0, 0, |c| c.general.hide_delay_ms as f64, |c, v| c.general.hide_delay_ms = v as u32),
        "",
    );

    p.section("Click sounds");
    p.add("Play a click sound", &switch(ctx, |c| c.general.click_sounds, |c, v| c.general.click_sounds = v), "Mute or unmute any time; also `airmouse --mute` / `--unmute`.");
    let sh = ctx.shared.clone();
    p.add(
        "Volume (%)",
        &hbox(&[
            spin(ctx, 0.0, 100.0, 5.0, 0, |c| (c.general.click_volume * 100.0).round() as f64, |c, v| c.general.click_volume = (v / 100.0) as f32).upcast_ref(),
            button("Test", move || sh.push_command(Command::TestSound)).upcast_ref(),
        ]),
        "",
    );

    p.section("Pause / resume shortcut");
    let entry = gtk::Entry::new();
    entry.set_text(&ctx.cfg().general.pause_hotkey);
    entry.set_placeholder_text(Some("<Ctrl><Alt>m"));
    let status = gtk::Label::new(None);
    let check = {
        let status = status.clone();
        move |t: &str| {
            status.set_text(if t.is_empty() {
                "disabled"
            } else if crate::hotkey::parse(t).is_some() {
                "✓"
            } else {
                "not understood"
            });
        }
    };
    check(&entry.text());
    {
        let ctx = ctx.clone();
        entry.connect_changed(move |e| {
            let t = e.text().to_string();
            check(&t);
            if t.is_empty() || crate::hotkey::parse(&t).is_some() {
                ctx.edit(|c| c.general.pause_hotkey = t);
            }
        });
    }
    p.add("Global hotkey (X11)", &hbox(&[entry.upcast_ref(), status.upcast_ref()]), "Works even when hand tracking fails. Format: <Ctrl><Alt>m, <Super>F9, Pause");
    p.note("You can also bind desktop shortcuts to commands: `airmouse --toggle`, `--settings`, `--calibrate`, `--quit`.");
    p.scrolled()
}

fn mapping_grid(ctx: &Rc<Ctx>, side: Side) -> gtk::Box {
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 10);
    outer.set_margin_top(10);
    let en = switch(ctx, move |c| c.gestures.mapping(side).enabled, move |c, v| c.gestures.mapping_mut(side).enabled = v);
    let row = hbox(&[gtk::Label::new(Some(&format!("{} hand enabled", side.name()))).upcast_ref(), en.upcast_ref()]);
    outer.append(&row);

    let grid = gtk::Grid::builder().row_spacing(6).column_spacing(12).build();
    for (i, h) in ["Gesture", "On", "Tap / short", "Hold", "Sensitivity"].iter().enumerate() {
        let l = gtk::Label::new(None);
        l.set_markup(&format!("<b>{h}</b>"));
        l.set_xalign(0.0);
        grid.attach(&l, i as i32, 0, 1, 1);
    }
    let names: Vec<&str> = Action::ALL.iter().map(|a| a.title()).collect();
    let idx = |a: Action| Action::ALL.iter().position(|x| *x == a).unwrap_or(0) as u32;
    for (r, t) in Trigger::ALL.iter().copied().enumerate() {
        let r = r as i32 + 1;
        let l = gtk::Label::new(Some(t.title()));
        l.set_xalign(0.0);
        grid.attach(&l, 0, r, 1, 1);
        grid.attach(
            &switch(ctx, move |c| c.gestures.mapping(side).bindings.iter().any(|b| b.trigger == t && b.enabled), move |c, v| {
                c.gestures.mapping_mut(side).binding_mut(t).enabled = v
            }),
            1,
            r,
            1,
            1,
        );
        let get_b = move |c: &Config| c.gestures.mapping(side).bindings.iter().find(|b| b.trigger == t).cloned().unwrap_or_default();
        grid.attach(
            &dropdown(ctx, &names, move |c| idx(get_b(c).tap), move |c, v| {
                c.gestures.mapping_mut(side).binding_mut(t).tap = Action::ALL[v as usize]
            }),
            2,
            r,
            1,
            1,
        );
        grid.attach(
            &dropdown(ctx, &names, move |c| idx(get_b(c).hold), move |c, v| {
                c.gestures.mapping_mut(side).binding_mut(t).hold = Action::ALL[v as usize]
            }),
            3,
            r,
            1,
            1,
        );
        grid.attach(
            &spin(ctx, 0.5, 2.0, 0.05, 2, move |c| get_b(c).sensitivity as f64, move |c, v| {
                c.gestures.mapping_mut(side).binding_mut(t).sensitivity = v as f32
            }),
            4,
            r,
            1,
            1,
        );
    }
    outer.append(&grid);

    let c1 = ctx.clone();
    let copy = button(&format!("Copy mapping to {} hand", side.other().name().to_lowercase()), move || {
        c1.edit(|c| {
            let m = c.gestures.mapping(side).clone();
            *c.gestures.mapping_mut(side.other()) = m;
        });
        c1.rebuild();
    });
    let c2 = ctx.clone();
    let restore = button("Restore default mapping", move || {
        c2.edit(|c| *c.gestures.mapping_mut(side) = HandMapping::default());
        c2.rebuild();
    });
    outer.append(&hbox(&[copy.upcast_ref(), restore.upcast_ref()]));
    outer
}

fn page_gestures(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    p.section("Finger mapping");
    p.note("The hand that owns the pointer moves the cursor while its index finger is out. Gestures are either pinches (thumb meets a fingertip), the thumb press (point, then press the thumb in), or finger poses (which fingers are up). A tap fires on a short gesture (immediately if no hold action is set); a hold fires after the hold time. Continuous actions (drag, scroll, left button) last until you release.");
    let nb = gtk::Notebook::new();
    for side in [Side::Left, Side::Right] {
        nb.append_page(&mapping_grid(ctx, side), Some(&gtk::Label::new(Some(&format!("{} hand", side.name())))));
    }
    p.full(&nb);
    let conflicts = gtk::Label::new(None);
    conflicts.set_xalign(0.0);
    conflicts.set_wrap(true);
    set_conflicts(&conflicts, &ctx.cfg());
    ctx.live.borrow_mut().conflicts = Some(conflicts.clone());
    p.add("Conflict check", &conflicts, "");

    p.section("Live gesture preview / test");
    let live = gtk::Label::new(Some("Show a hand to the camera…"));
    live.set_xalign(0.0);
    live.add_css_class("monospace");
    ctx.live.borrow_mut().gestures = Some(live.clone());
    p.full(&live);
    p.note("Fingers shows which fingers are detected as up (T I M R L). Pinch values are thumb-to-fingertip distance divided by hand size; a pinch starts below the start threshold. Press is the thumb-press distance.");

    p.section("Thresholds and timing");
    p.add("Pinch start threshold", &spin(ctx, 0.05, 1.0, 0.01, 2, |c| c.gestures.pinch_start as f64, |c, v| c.gestures.pinch_start = v as f32), "");
    p.add("Pinch release threshold", &spin(ctx, 0.05, 1.5, 0.01, 2, |c| c.gestures.pinch_release as f64, |c, v| c.gestures.pinch_release = v as f32), "Must be above the start threshold (hysteresis).");
    p.add("Thumb-press start threshold", &spin(ctx, 0.1, 1.0, 0.01, 2, |c| c.gestures.press_start as f64, |c, v| c.gestures.press_start = v as f32), "Thumb tip to the side of the index (gun trigger), divided by hand size.");
    p.add("Thumb-press release threshold", &spin(ctx, 0.1, 1.5, 0.01, 2, |c| c.gestures.press_release as f64, |c, v| c.gestures.press_release = v as f32), "");
    p.add("Thumb-tuck start threshold", &spin(ctx, 0.05, 1.5, 0.01, 2, |c| c.gestures.tuck_start as f64, |c, v| c.gestures.tuck_start = v as f32), "Thumb tip to palm distance that enters the scroll zone.");
    p.add("Thumb-tuck release threshold", &spin(ctx, 0.05, 2.0, 0.01, 2, |c| c.gestures.tuck_release as f64, |c, v| c.gestures.tuck_release = v as f32), "");
    p.add("Stable frames before a gesture counts", &spin(ctx, 1.0, 10.0, 1.0, 0, |c| c.gestures.stable_frames as f64, |c, v| c.gestures.stable_frames = v as u32), "");
    p.add("Hold time (ms)", &spin(ctx, 100.0, 2000.0, 25.0, 0, |c| c.gestures.hold_ms as f64, |c, v| c.gestures.hold_ms = v as u32), "");
    p.add("Cooldown after release (ms)", &spin(ctx, 0.0, 1000.0, 10.0, 0, |c| c.gestures.cooldown_ms as f64, |c, v| c.gestures.cooldown_ms = v as u32), "");
    p.note("Double click: pinch twice quickly (the desktop's double-click interval applies), or assign the \"Double click\" action.");
    let c = ctx.clone();
    p.full(&button("Restore all gesture defaults", move || {
        c.edit(|cfg| cfg.gestures = Default::default());
        c.rebuild();
    }));
    p.scrolled()
}

fn page_pointer(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    p.section("Movement");
    p.add(
        "Pointer movement",
        &dropdown(ctx, &["Touchpad-style (move from where the cursor is)", "Screen-mapped (hand position = screen position)"], |c| (c.pointer.mode == PointerMode::Absolute) as u32, |c, v| {
            c.pointer.mode = if v == 1 { PointerMode::Absolute } else { PointerMode::Relative }
        }),
        "Touchpad-style works wherever your hand is in the camera view: move to steer, curl your index or make a fist to stop and reposition. Screen-mapped needs calibration.",
    );
    p.add(
        "Cursor moves only while the index finger is out",
        &switch(ctx, |c| c.pointer.require_index, |c, v| c.pointer.require_index = v),
        "Curl the index (fist, thumbs-up) to hold the cursor still, like lifting a mouse.",
    );
    p.add("Sensitivity", &spin(ctx, 0.2, 5.0, 0.05, 2, |c| c.pointer.sensitivity as f64, |c, v| c.pointer.sensitivity = v as f32), "Higher = less hand travel to cross the screen.");
    p.add(
        "Pointer follows",
        &dropdown(ctx, &["Palm centre (steadiest, recommended)", "Index knuckle + fingertip blend", "Index knuckle only", "Index fingertip (most direct, shakiest)"], |c| match c.pointer.anchor {
            Anchor::Palm => 0,
            Anchor::Blend => 1,
            Anchor::Knuckle => 2,
            Anchor::Fingertip => 3,
        }, |c, v| {
            c.pointer.anchor = match v {
                1 => Anchor::Blend,
                2 => Anchor::Knuckle,
                3 => Anchor::Fingertip,
                _ => Anchor::Palm,
            }
        }),
        "Palm centre: move your whole hand to steer. Pressing the thumb or pinching doesn't move the cursor.",
    );
    p.add(
        "Filter",
        &dropdown(ctx, &["One Euro (adaptive)", "Exponential moving average"], |c| (c.pointer.filter == FilterKind::Ema) as u32, |c, v| {
            c.pointer.filter = if v == 1 { FilterKind::Ema } else { FilterKind::OneEuro }
        }),
        "",
    );
    p.add("Smoothing", &spin(ctx, 0.0, 1.0, 0.05, 2, |c| c.pointer.smoothing as f64, |c, v| c.pointer.smoothing = v as f32), "0 = raw and fast, 1 = very smooth (more lag).");
    p.add("Responsiveness on fast moves (One Euro beta)", &spin(ctx, 0.0, 0.2, 0.002, 3, |c| c.pointer.one_euro_beta as f64, |c, v| c.pointer.one_euro_beta = v as f32), "");
    p.add("Acceleration", &spin(ctx, 0.0, 3.0, 0.1, 1, |c| c.pointer.acceleration as f64, |c, v| c.pointer.acceleration = v as f32), "0 = off.");
    p.add("Dead zone (px)", &spin(ctx, 0.0, 20.0, 0.5, 1, |c| c.pointer.dead_zone_px as f64, |c, v| c.pointer.dead_zone_px = v as f32), "");
    p.add("Cursor speed limit (px/s, 0 = none)", &spin(ctx, 0.0, 20000.0, 100.0, 0, |c| c.pointer.max_speed as f64, |c, v| c.pointer.max_speed = v as f32), "");
    p.add("Frame interpolation (ms)", &spin(ctx, 1.0, 100.0, 1.0, 0, |c| c.pointer.interpolation_ms as f64, |c, v| c.pointer.interpolation_ms = v as u32), "Smooths the cursor between camera frames.");

    p.section("Clicking precision");
    p.add(
        "Hold-still lock",
        &spin(ctx, 0.0, 3.0, 0.1, 1, |c| (c.pointer.steady_radius * 100.0) as f64, |c, v| c.pointer.steady_radius = v as f32 / 100.0),
        "When your hand rests, the cursor locks in place until you move more than this (% of the camera width). Raise it if the cursor still shakes; 0 = off.",
    );
    p.add("Click lands where the cursor was (ms before pinch)", &spin(ctx, 0.0, 400.0, 10.0, 0, |c| c.pointer.click_rewind_ms as f64, |c, v| c.pointer.click_rewind_ms = v as u32), "Compensates for the hand moving while a click gesture forms.");
    p.add("Hold the cursor still while a click forms", &switch(ctx, |c| c.pointer.pinch_damping, |c, v| c.pointer.pinch_damping = v), "The cursor freezes while a pinch closes, the thumb presses in, or the hand changes shape.");

    p.section("Hands");
    p.add(
        "Pointer owner when both hands are visible",
        &dropdown(ctx, &["Automatic (the hand you move takes the pointer)", "Left hand points", "Right hand points"], |c| match c.pointer.ownership {
            Ownership::MostRecentlyActive => 0,
            Ownership::LeftPriority => 1,
            Ownership::RightPriority => 2,
        }, |c, v| {
            c.pointer.ownership = match v {
                1 => Ownership::LeftPriority,
                2 => Ownership::RightPriority,
                _ => Ownership::MostRecentlyActive,
            }
        }),
        "Both hands are always tracked and both can click; one of them moves the pointer.",
    );
    p.add("Mirror camera (selfie view)", &switch(ctx, |c| c.pointer.mirror_camera, |c, v| c.pointer.mirror_camera = v), "");
    p.add("Swap left/right detection", &switch(ctx, |c| c.pointer.swap_handedness, |c, v| c.pointer.swap_handedness = v), "Use if your left hand shows up as R.");
    p.note("Left/right learns how you hold your hands each time both are in view; showing both hands for a few seconds improves single-hand labelling.");

    p.section("Active camera region (screen-mapped mode)");
    p.note("The part of the camera image that maps to the whole screen. Use Calibrate to set it by pointing at the screen corners.");
    p.add("Left edge", &spin(ctx, 0.0, 0.95, 0.01, 2, |c| c.pointer.region.x0 as f64, |c, v| c.pointer.region.x0 = v as f32), "");
    p.add("Right edge", &spin(ctx, 0.05, 1.0, 0.01, 2, |c| c.pointer.region.x1 as f64, |c, v| c.pointer.region.x1 = v as f32), "");
    p.add("Top edge", &spin(ctx, 0.0, 0.95, 0.01, 2, |c| c.pointer.region.y0 as f64, |c, v| c.pointer.region.y0 = v as f32), "");
    p.add("Bottom edge", &spin(ctx, 0.05, 1.0, 0.01, 2, |c| c.pointer.region.y1 as f64, |c, v| c.pointer.region.y1 = v as f32), "");
    let sh = ctx.shared.clone();
    let c = ctx.clone();
    p.full(&hbox(&[
        button("Recalibrate…", move || sh.push_command(Command::Calibrate)).upcast_ref(),
        button("Restore pointer defaults", move || {
            c.edit(|cfg| cfg.pointer = Default::default());
            c.rebuild();
        })
        .upcast_ref(),
    ]));
    p.scrolled()
}

fn page_scroll(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    p.note("Default: hold two fingers up (index + middle, like a peace sign) and move your hand up or down. The cursor stays still while scrolling.");
    p.add("Vertical speed", &spin(ctx, 0.1, 10.0, 0.1, 1, |c| c.scroll.vertical_speed as f64, |c, v| c.scroll.vertical_speed = v as f32), "");
    p.add("Horizontal speed", &spin(ctx, 0.1, 10.0, 0.1, 1, |c| c.scroll.horizontal_speed as f64, |c, v| c.scroll.horizontal_speed = v as f32), "");
    p.add("Natural (inverted) direction", &switch(ctx, |c| c.scroll.natural, |c, v| c.scroll.natural = v), "");
    p.add("Movement threshold before scrolling", &spin(ctx, 0.0, 0.2, 0.005, 3, |c| c.scroll.threshold as f64, |c, v| c.scroll.threshold = v as f32), "Fraction of the camera frame.");
    p.add("Scroll stop delay (ms)", &spin(ctx, 0.0, 2000.0, 10.0, 0, |c| c.scroll.stop_delay_ms as f64, |c, v| c.scroll.stop_delay_ms = v as u32), "");
    p.note("To scroll horizontally, assign \"Scroll horizontal\" or \"Scroll both directions\" to a gesture in the Gestures page.");
    p.scrolled()
}

fn page_camera(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    let cams = crate::camera::list_cameras();
    let cfg = ctx.cfg();
    p.section("Device");
    let mut names: Vec<String> = vec!["Automatic (built-in camera)".into()];
    names.extend(cams.iter().map(|c| format!("{} ({})", c.name, c.path)));
    let name_refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let cams2 = cams.clone();
    let c = ctx.clone();
    let dev = dropdown(
        ctx,
        &name_refs,
        move |c| cams.iter().position(|x| x.path == c.camera.device).map(|i| i as u32 + 1).unwrap_or(0),
        move |cfg, v| {
            cfg.camera.device = if v == 0 { "auto".into() } else { cams2[v as usize - 1].path.clone() };
        },
    );
    dev.connect_selected_notify(move |_| {
        let c = c.clone();
        glib::idle_add_local_once(move || c.rebuild());
    });
    p.add("Camera", &dev, "");

    let cams = crate::camera::list_cameras();
    let selected = cams
        .iter()
        .find(|x| x.path == cfg.camera.device)
        .or(cams.first())
        .map(|c| c.sizes.clone())
        .unwrap_or_else(|| vec![(640, 360), (640, 480)]);
    let size_names: Vec<String> = selected.iter().map(|(w, h)| format!("{w} × {h}")).collect();
    let size_refs: Vec<&str> = size_names.iter().map(|s| s.as_str()).collect();
    let s1 = selected.clone();
    p.add(
        "Resolution",
        &dropdown(
            ctx,
            &size_refs,
            move |c| s1.iter().position(|&(w, h)| w == c.camera.width && h == c.camera.height).unwrap_or(0) as u32,
            move |c, v| {
                let (w, h) = selected[v as usize];
                c.camera.width = w;
                c.camera.height = h;
            },
        ),
        "640×360 or 640×480 is plenty; higher costs CPU for no accuracy gain.",
    );
    p.add("Frame rate", &dropdown(ctx, &["15 fps", "30 fps"], |c| (c.camera.fps >= 30) as u32, |c, v| c.camera.fps = if v == 1 { 30 } else { 15 }), "");
    p.add(
        "Dim-light exposure",
        &dropdown(ctx, &["Automatic", "Keep full frame rate", "Always brighter (slower)"], |c| match c.camera.exposure {
            Exposure::Auto => 0,
            Exposure::SteadyFps => 1,
            Exposure::Brighter => 2,
        }, |c, v| {
            c.camera.exposure = match v {
                1 => Exposure::SteadyFps,
                2 => Exposure::Brighter,
                _ => Exposure::Auto,
            }
        }),
        "In a dark room the webcam can expose longer for a brighter, cleaner image at a lower frame rate.",
    );
    p.add(
        "Low-light & colour correction",
        &dropdown(ctx, &["Automatic", "Always on", "Off"], |c| match c.camera.enhance {
            Enhance::Auto => 0,
            Enhance::On => 1,
            Enhance::Off => 2,
        }, |c, v| {
            c.camera.enhance = match v {
                1 => Enhance::On,
                2 => Enhance::Off,
                _ => Enhance::Auto,
            }
        }),
        "Brightens dark frames and removes coloured light (e.g. a green lamp) before hand tracking. The preview shows the corrected image.",
    );

    p.section("Tracking");
    p.add("Hand confidence threshold", &spin(ctx, 0.1, 0.99, 0.01, 2, |c| c.camera.hand_confidence as f64, |c, v| c.camera.hand_confidence = v as f32), "");
    p.add("Palm detection threshold", &spin(ctx, 0.1, 0.99, 0.01, 2, |c| c.camera.detection_confidence as f64, |c, v| c.camera.detection_confidence = v as f32), "");
    p.add("Maximum hands", &dropdown(ctx, &["One", "Two"], |c| (c.camera.max_hands >= 2) as u32, |c, v| c.camera.max_hands = v + 1), "");
    p.add(
        "Performance mode",
        &dropdown(ctx, &["Low power", "Balanced", "Performance"], |c| match c.camera.power_mode {
            PowerMode::LowPower => 0,
            PowerMode::Balanced => 1,
            PowerMode::Performance => 2,
        }, |c, v| {
            c.camera.power_mode = match v {
                0 => PowerMode::LowPower,
                2 => PowerMode::Performance,
                _ => PowerMode::Balanced,
            }
        }),
        "Thread count changes apply after restart.",
    );

    p.section("Status and preview");
    let status = gtk::Label::new(Some("…"));
    status.set_xalign(0.0);
    status.set_wrap(true);
    ctx.live.borrow_mut().camera = Some(status.clone());
    let sh = ctx.shared.clone();
    p.add("Status", &hbox(&[status.upcast_ref(), button("Restart camera", move || sh.push_command(Command::RestartCamera)).upcast_ref()]), "");
    let area = gtk::DrawingArea::new();
    area.set_content_width(480);
    area.set_content_height(270);
    let sh = ctx.shared.clone();
    area.set_draw_func(move |_, cr, w, h| draw_preview(cr, w, h, &sh));
    ctx.live.borrow_mut().preview = Some(area.clone());
    p.full(&area);
    p.note("The green box is the active region mapped to your screen. Frames are processed locally on this computer and never uploaded.");
    p.scrolled()
}

fn draw_preview(cr: &cairo::Context, w: i32, h: i32, shared: &Shared) {
    cr.set_source_rgb(0.1, 0.1, 0.1);
    let _ = cr.paint();
    let f = shared.preview.lock();
    if f.rgb.is_empty() {
        cr.set_source_rgb(0.8, 0.8, 0.8);
        cr.move_to(16.0, 24.0);
        let _ = cr.show_text("No camera image (paused or unavailable)");
        return;
    }
    let (fw, fh) = (f.width as i32, f.height as i32);
    let Ok(mut surf) = cairo::ImageSurface::create(cairo::Format::Rgb24, fw, fh) else { return };
    let stride = surf.stride() as usize;
    {
        let Ok(mut data) = surf.data() else { return };
        for y in 0..fh as usize {
            let src = &f.rgb[y * fw as usize * 3..(y + 1) * fw as usize * 3];
            let dst = &mut data[y * stride..y * stride + fw as usize * 4];
            for x in 0..fw as usize {
                dst[x * 4] = src[x * 3 + 2];
                dst[x * 4 + 1] = src[x * 3 + 1];
                dst[x * 4 + 2] = src[x * 3];
                dst[x * 4 + 3] = 255;
            }
        }
    }
    drop(f);
    let scale = (w as f64 / fw as f64).min(h as f64 / fh as f64);
    let (ow, oh) = (fw as f64 * scale, fh as f64 * scale);
    let (ox, oy) = ((w as f64 - ow) / 2.0, (h as f64 - oh) / 2.0);
    cr.save().ok();
    cr.translate(ox, oy);
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(&surf, 0.0, 0.0);
    let _ = cr.paint();
    cr.restore().ok();
    let cfg = shared.config();
    let r = cfg.pointer.region;
    cr.set_source_rgba(0.2, 0.85, 0.45, 0.9);
    cr.set_line_width(2.0);
    cr.rectangle(ox + r.x0 as f64 * ow, oy + r.y0 as f64 * oh, (r.x1 - r.x0) as f64 * ow, (r.y1 - r.y0) as f64 * oh);
    let _ = cr.stroke();
    let snap = shared.snapshot.lock().clone();
    for hv in &snap.hands {
        for (a, b) in [(0, 1), (1, 2), (2, 3), (3, 4), (0, 5), (5, 6), (6, 7), (7, 8), (5, 9), (9, 10), (10, 11), (11, 12), (9, 13), (13, 14), (14, 15), (15, 16), (13, 17), (17, 18), (18, 19), (19, 20), (0, 17)] {
            let pa = hv.landmarks[a];
            let pb = hv.landmarks[b];
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.85);
            cr.move_to(ox + pa[0] as f64 * ow, oy + pa[1] as f64 * oh);
            cr.line_to(ox + pb[0] as f64 * ow, oy + pb[1] as f64 * oh);
            let _ = cr.stroke();
        }
        let t = hv.landmarks[8];
        cr.set_source_rgba(0.2, 0.85, 0.45, 1.0);
        cr.arc(ox + t[0] as f64 * ow, oy + t[1] as f64 * oh, 5.0, 0.0, 6.3);
        let _ = cr.fill();
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        cr.move_to(ox + hv.landmarks[0][0] as f64 * ow, oy + hv.landmarks[0][1] as f64 * oh + 16.0);
        let _ = cr.show_text(&format!("{}{}", hv.side.name(), if hv.is_owner { " (pointer)" } else { "" }));
    }
}

fn page_appearance(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    p.add(
        "Theme",
        &dropdown(ctx, &["Follow system", "Light", "Dark"], |c| match c.appearance.theme {
            ThemeChoice::System => 0,
            ThemeChoice::Light => 1,
            ThemeChoice::Dark => 2,
        }, |c, v| {
            c.appearance.theme = match v {
                1 => ThemeChoice::Light,
                2 => ThemeChoice::Dark,
                _ => ThemeChoice::System,
            }
        }),
        "",
    );
    p.add("Accent colour", &colour(ctx, |c| c.appearance.accent_colour.clone(), |c, v| c.appearance.accent_colour = v), "Used while dragging or scrolling.");
    p.add("Active finger colour", &colour(ctx, |c| c.appearance.active_colour.clone(), |c, v| c.appearance.active_colour = v), "");
    p.add("Low-confidence colour", &colour(ctx, |c| c.appearance.warning_colour.clone(), |c, v| c.appearance.warning_colour = v), "");
    let custom = switch(ctx, |c| !c.appearance.inactive_colour.is_empty(), |c, v| {
        c.appearance.inactive_colour = if v { "#9a9a9a".into() } else { String::new() }
    });
    let ic = colour(ctx, |c| if c.appearance.inactive_colour.is_empty() { "#9a9a9a".into() } else { c.appearance.inactive_colour.clone() }, |c, v| {
        c.appearance.inactive_colour = v
    });
    p.add("Custom inactive landmark colour", &hbox(&[custom.upcast_ref(), ic.upcast_ref()]), "Off = follow the theme.");
    p.add("Circle size (px)", &spin(ctx, 32.0, 256.0, 4.0, 0, |c| c.appearance.circle_size as f64, |c, v| c.appearance.circle_size = v as u32), "");
    p.add("Opacity", &spin(ctx, 0.2, 1.0, 0.02, 2, |c| c.appearance.opacity as f64, |c, v| c.appearance.opacity = v as f32), "");
    p.add("Show hand skeleton", &switch(ctx, |c| c.general.show_hand_skeleton, |c, v| c.general.show_hand_skeleton = v), "");
    let c = ctx.clone();
    p.full(&button("Reset circle positions", move || {
        let (sw, sh) = (c.shared.screen_w.load(Ordering::SeqCst), c.shared.screen_h.load(Ordering::SeqCst));
        c.edit(|cfg| {
            cfg.overlay_positions.remove(&Config::screen_key(sw, sh));
        });
    }));
    p.note("Drag a circle from anywhere to place it. Its buttons: hand = gesture guide, middle = pause/resume, gear = settings. Positions are remembered per screen size.");
    p.scrolled()
}

fn page_startup(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    p.section("Startup");
    let auto = gtk::Switch::new();
    auto.set_active(crate::autostart::is_enabled());
    let msg = gtk::Label::new(None);
    {
        let msg = msg.clone();
        auto.connect_active_notify(move |s| match crate::autostart::set_enabled(s.is_active()) {
            Ok(()) => msg.set_text(if s.is_active() { "Enabled (systemd user service)" } else { "Disabled" }),
            Err(e) => msg.set_text(&format!("Failed: {e:#}")),
        });
    }
    p.add("Start automatically when I log in", &hbox(&[msg.upcast_ref(), auto.upcast_ref()]), "Installs/enables ~/.config/systemd/user/airmouse.service");
    p.add("Start paused", &switch(ctx, |c| c.general.start_paused, |c, v| c.general.start_paused = v), "");

    p.section("Privacy");
    p.add("Release the camera while paused", &switch(ctx, |c| c.camera.release_on_pause, |c, v| c.camera.release_on_pause = v), "Off = keep it open for instant resume.");
    let sh = ctx.shared.clone();
    p.full(&button("Stop camera now", move || {
        sh.force_release.store(true, Ordering::SeqCst);
        sh.push_command(Command::Pause);
    }));
    p.note("Camera frames are processed locally on this computer by the bundled hand-tracking model. AirMouse makes no network connections and never stores or uploads images. The webcam's own indicator light shows when the camera is in use; the Camera page shows its status.");
    p.scrolled()
}

fn page_status(ctx: &Rc<Ctx>) -> gtk::ScrolledWindow {
    let mut p = Page::new();
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());
    let x11 = crate::x11win::is_x11_session();
    p.section("Desktop compatibility");
    let mut lines = vec![format!(
        "Session: {session}  ·  Desktop: {}",
        std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default()
    )];
    if x11 && session != "wayland" {
        lines.push("✓ Global pointer movement and clicks (XTest)".into());
        lines.push("✓ Always-on-top, focus-free, click-through floating circles".into());
        lines.push("✓ Global pause hotkey".into());
    } else {
        lines.push("✗ Wayland restricts global pointer injection, window placement and keep-above.".into());
        lines.push("  Best supported mode: log in with an X11 session (e.g. \"Cinnamon\" rather than \"Cinnamon on Wayland\").".into());
    }
    let l = gtk::Label::new(Some(&lines.join("\n")));
    l.set_xalign(0.0);
    p.full(&l);
    p.section("Live status");
    let st = gtk::Label::new(Some("…"));
    st.set_xalign(0.0);
    st.add_css_class("monospace");
    ctx.live.borrow_mut().status = Some(st.clone());
    p.full(&st);
    p.section("Files");
    let f = gtk::Label::new(Some(&format!(
        "Config: {}\nCommand socket: {}\nLogs: journalctl --user -u airmouse -f",
        crate::config::config_path().display(),
        crate::ipc::socket_path().display()
    )));
    f.set_xalign(0.0);
    f.set_selectable(true);
    p.full(&f);
    p.scrolled()
}

// ---------- window ----------

pub struct SettingsWindow {
    pub window: gtk::Window,
    ctx: Rc<Ctx>,
    stack: Rc<RefCell<gtk::Stack>>,
}

fn build_stack(ctx: &Rc<Ctx>) -> gtk::Stack {
    *ctx.live.borrow_mut() = Live::default();
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.add_titled(&page_general(ctx), Some("general"), "General");
    stack.add_titled(&page_gestures(ctx), Some("gestures"), "Gestures");
    stack.add_titled(&page_pointer(ctx), Some("pointer"), "Pointer");
    stack.add_titled(&page_scroll(ctx), Some("scroll"), "Scroll");
    stack.add_titled(&page_camera(ctx), Some("camera"), "Camera");
    stack.add_titled(&page_appearance(ctx), Some("appearance"), "Appearance");
    stack.add_titled(&page_startup(ctx), Some("startup"), "Startup & privacy");
    stack.add_titled(&page_status(ctx), Some("status"), "Status");
    stack
}

impl SettingsWindow {
    pub fn new(app: &gtk::Application, shared: Arc<Shared>) -> SettingsWindow {
        let ctx = Rc::new(Ctx {
            shared,
            save_pending: Cell::new(false),
            live: RefCell::new(Live::default()),
            rebuild: RefCell::new(None),
        });
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("AirMouse Settings")
            .default_width(860)
            .default_height(640)
            .build();
        let hb = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let sidebar = gtk::StackSidebar::new();
        let stack = build_stack(&ctx);
        sidebar.set_stack(&stack);
        hb.append(&sidebar);
        hb.append(&gtk::Separator::new(gtk::Orientation::Vertical));
        stack.set_hexpand(true);
        hb.append(&stack);
        window.set_child(Some(&hb));
        let stack = Rc::new(RefCell::new(stack));
        {
            let ctx2 = ctx.clone();
            let hb = hb.clone();
            let sidebar = sidebar.clone();
            let stack = stack.clone();
            *ctx.rebuild.borrow_mut() = Some(Box::new(move || {
                let old = stack.borrow().clone();
                let page = old.visible_child_name();
                let new = build_stack(&ctx2);
                new.set_hexpand(true);
                hb.remove(&old);
                hb.append(&new);
                sidebar.set_stack(&new);
                if let Some(p) = page {
                    new.set_visible_child_name(&p);
                }
                *stack.borrow_mut() = new;
            }));
        }
        let window: gtk::Window = window.upcast();
        {
            let sh = ctx.shared.clone();
            window.connect_close_request(move |_| {
                sh.want_preview.store(false, Ordering::Relaxed);
                let _ = sh.config().save();
                glib::Propagation::Proceed
            });
        }
        SettingsWindow { window, ctx, stack }
    }

    pub fn present(&self) {
        self.window.present();
    }

    pub fn show_page(&self, name: &str) {
        self.stack.borrow().set_visible_child_name(name);
    }

    /// Refresh live labels (called from the main timer).
    pub fn tick(&self) {
        let visible = self.window.is_visible();
        let page = self.stack.borrow().visible_child_name().map(|s| s.to_string()).unwrap_or_default();
        self.ctx.shared.want_preview.store(visible && page == "camera", Ordering::Relaxed);
        if !visible {
            return;
        }
        let snap = self.ctx.shared.snapshot.lock().clone();
        let live = self.ctx.live.borrow();
        if let Some(b) = &live.pause_btn {
            b.set_label(if snap.paused { "Resume" } else { "Pause" });
        }
        let cam = match &snap.camera {
            CameraStatus::Starting => "Starting…".to_string(),
            CameraStatus::Running { fps, brightness } => {
                let light = if *brightness < 50.0 {
                    "too dark — add light for reliable tracking"
                } else if *brightness < 80.0 {
                    "dim"
                } else {
                    "good"
                };
                format!("Running at {fps:.0} fps · lighting {light}")
            }
            CameraStatus::Released => "Released (paused)".to_string(),
            CameraStatus::Unavailable(e) => format!("Unavailable: {e}"),
        };
        if let Some(l) = &live.camera {
            l.set_text(&cam);
        }
        if page == "camera" {
            if let Some(a) = &live.preview {
                a.queue_draw();
            }
        }
        if let Some(l) = &live.status {
            let t = &snap.timings;
            l.set_text(&format!(
                "State:        {}\nCamera:       {}\nTracking:     {:.1} fps (camera {:.1} fps)\nPalm detect:  {:.1} ms (async)\nLandmarks:    {:.1} ms\nFrame work:   {:.1} ms\nLatency:      {:.0} ms (capture → pointer command)\nHands:        {}\nError:        {}",
                if snap.paused { "paused" } else { "active" },
                cam,
                t.process_fps,
                t.capture_fps,
                t.detect_ms,
                t.landmark_ms,
                t.frame_ms,
                t.latency_ms,
                snap.hands.len(),
                snap.error.clone().unwrap_or_else(|| "none".into())
            ));
        }
        if let Some(l) = &live.gestures {
            if snap.hands.is_empty() {
                l.set_text(if snap.paused { "Paused." } else { "Show a hand to the camera…" });
            } else {
                let cfg = self.ctx.cfg();
                let g = &cfg.gestures;
                let mark = |r: f32, start: f32| if r < start { "●" } else { "○" };
                let s: Vec<String> = snap
                    .hands
                    .iter()
                    .map(|h| {
                        let f: String = ['T', 'I', 'M', 'R', 'L']
                            .iter()
                            .enumerate()
                            .map(|(k, c)| if h.fingers & (1 << k) != 0 { *c } else { '·' })
                            .collect();
                        format!(
                            "{:<5} {:<8} conf {:.2}  fingers {}  press {:.2}{}  pinch I {:.2}{} M {:.2}{} R {:.2}{} L {:.2}{}  {}",
                            h.side.name(),
                            if h.is_owner { "pointer" } else { "clicks" },
                            h.confidence,
                            f,
                            h.ratios[4],
                            mark(h.ratios[4], g.press_start),
                            h.ratios[0],
                            mark(h.ratios[0], g.pinch_start),
                            h.ratios[1],
                            mark(h.ratios[1], g.pinch_start),
                            h.ratios[2],
                            mark(h.ratios[2], g.pinch_start),
                            h.ratios[3],
                            mark(h.ratios[3], g.pinch_start),
                            h.gesture_label
                        )
                    })
                    .collect();
                l.set_text(&s.join("\n"));
            }
        }
    }
}
