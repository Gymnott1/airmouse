//! Floating per-hand control circles and the gesture guide.
//!
//! Each circle has three buttons: a hand icon (shows the finger guide),
//! play/pause in the middle, and a gear (opens Settings). Drag the circle from
//! anywhere to move it; a short tap on an icon activates it.

use crate::config::{Action, Config, HandMapping, Side, Trigger};
use crate::shared::{Command, GestureState, HandView, Shared, UiSnapshot};
use crate::theme::{palette, Palette, Rgba};
use crate::x11win::{xid_of, X11};
use gtk::cairo;
use gtk::prelude::*;
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FADE: Duration = Duration::from_millis(450);
const GAP: i32 = 6;
/// Pointer movement (px) before a press becomes a drag instead of a tap.
const DRAG_SLOP: f64 = 5.0;

const BONES: [(usize, usize, u8); 21] = [
    (0, 1, 0),
    (1, 2, 0),
    (2, 3, 0),
    (3, 4, 0),
    (5, 6, 1),
    (6, 7, 1),
    (7, 8, 1),
    (9, 10, 2),
    (10, 11, 2),
    (11, 12, 2),
    (13, 14, 3),
    (14, 15, 3),
    (15, 16, 3),
    (17, 18, 4),
    (18, 19, 4),
    (19, 20, 4),
    (0, 5, 9),
    (5, 9, 9),
    (9, 13, 9),
    (13, 17, 9),
    (0, 17, 9),
];

fn finger_of(i: usize) -> u8 {
    match i {
        1..=4 => 0,
        5..=8 => 1,
        9..=12 => 2,
        13..=16 => 3,
        17..=20 => 4,
        _ => 9,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Icon {
    Guide,
    PlayPause,
    Settings,
}

struct OvState {
    side: Side,
    xid: Option<u32>,
    view: Option<HandView>,
    present: bool,
    lost_at: Option<Instant>,
    shown: bool,
    idle: bool,
    paused: bool,
    pal: Palette,
    size: i32,
    panel: i32,
    pos: (i32, i32),
    /// Press start: (window pos, pointer root pos, press point in widget).
    press: Option<((i32, i32), (i32, i32), (f64, f64))>,
    dragging: bool,
    hover: Option<Icon>,
}

impl OvState {
    fn width(&self) -> i32 {
        self.size + if self.panel > 0 { GAP + self.panel } else { 0 }
    }
    fn height(&self) -> i32 {
        self.size.max(self.panel)
    }
    /// Circle centre and radius in window coordinates.
    fn circle(&self) -> (f64, f64, f64) {
        let x0 = match self.side {
            Side::Left => 0,
            Side::Right => self.width() - self.size,
        };
        let r = self.size as f64 / 2.0;
        (x0 as f64 + r, self.height() as f64 / 2.0, r - 1.5)
    }
    fn icon_centre(&self, icon: Icon) -> (f64, f64) {
        let (cx, cy, r) = self.circle();
        match icon {
            Icon::Guide => (cx - r * 0.5, cy + r * 0.05),
            Icon::PlayPause => (cx, cy + r * 0.05),
            Icon::Settings => (cx + r * 0.5, cy + r * 0.05),
        }
    }
    fn icon_at(&self, x: f64, y: f64) -> Option<Icon> {
        let (_, _, r) = self.circle();
        [Icon::Guide, Icon::PlayPause, Icon::Settings].into_iter().find(|&i| {
            let (ix, iy) = self.icon_centre(i);
            ((x - ix).powi(2) + (y - iy).powi(2)).sqrt() < r * 0.24
        })
    }
    fn in_circle(&self, x: f64, y: f64) -> bool {
        let (cx, cy, r) = self.circle();
        ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() <= r + 1.0
    }
    fn input_rect(&self) -> (i16, i16, u16, u16) {
        let (cx, cy, r) = self.circle();
        ((cx - r) as i16, (cy - r) as i16, (2.0 * r) as u16 + 1, (2.0 * r) as u16 + 1)
    }
    fn panel_origin(&self) -> (f64, f64) {
        let x = match self.side {
            Side::Left => self.size + GAP,
            Side::Right => 0,
        };
        (x as f64, ((self.height() - self.panel) / 2) as f64)
    }
}

pub struct Overlay {
    window: gtk::Window,
    area: gtk::DrawingArea,
    st: Rc<RefCell<OvState>>,
}

pub struct Overlays {
    x11: Rc<X11>,
    items: Vec<Overlay>,
    guide: Rc<Guide>,
    idle_side: Side,
    last_raise: Instant,
    layout_key: (i32, i32, bool),
}

fn set_src(cr: &cairo::Context, c: Rgba, alpha: f64) {
    cr.set_source_rgba(c.0, c.1, c.2, (c.3 * alpha).clamp(0.0, 1.0));
}

fn default_pos(side: Side, w: i32, h: i32, sw: i32, sh: i32) -> (i32, i32) {
    match side {
        Side::Left => (24, sh - h - 72),
        Side::Right => (sw - w - 24, sh - h - 72),
    }
}

fn panel_size(cfg: &Config, size: i32) -> i32 {
    if cfg.general.show_hand_skeleton {
        (size as f64 * 1.6) as i32
    } else {
        0
    }
}

impl Overlays {
    pub fn new(shared: Arc<Shared>, x11: Rc<X11>) -> Overlays {
        let cfg = shared.config();
        let guide = Rc::new(Guide::new(&x11, &cfg));
        let mut items = Vec::new();
        for side in [Side::Left, Side::Right] {
            items.push(Self::build(&shared, &x11, &guide, &cfg, side));
        }
        let mut o = Overlays {
            x11,
            items,
            guide,
            idle_side: Side::Right,
            last_raise: Instant::now(),
            layout_key: (0, 0, false),
        };
        o.apply_layout(&cfg);
        o
    }

    fn build(shared: &Arc<Shared>, x11: &Rc<X11>, guide: &Rc<Guide>, cfg: &Config, side: Side) -> Overlay {
        let size = cfg.appearance.circle_size as i32;
        let st = Rc::new(RefCell::new(OvState {
            side,
            xid: None,
            view: None,
            present: false,
            lost_at: None,
            shown: false,
            idle: false,
            paused: shared.is_paused(),
            pal: palette(cfg),
            size,
            panel: panel_size(cfg, size),
            pos: (0, 0),
            press: None,
            dragging: false,
            hover: None,
        }));
        let area = gtk::DrawingArea::new();
        {
            let s = st.borrow();
            area.set_content_width(s.width());
            area.set_content_height(s.height());
        }
        let st_draw = st.clone();
        area.set_draw_func(move |_, cr, _, _| draw(cr, &st_draw.borrow()));

        let window = gtk::Window::builder()
            .decorated(false)
            .resizable(false)
            .title(format!("AirMouse {} hand", side.name()))
            .build();
        window.add_css_class("airmouse-overlay");
        window.set_child(Some(&area));

        // Hover highlight for the icons.
        let motion = gtk::EventControllerMotion::new();
        {
            let st = st.clone();
            let area = area.clone();
            motion.connect_motion(move |_, x, y| {
                let mut s = st.borrow_mut();
                let h = s.icon_at(x, y);
                if h != s.hover {
                    s.hover = h;
                    area.queue_draw();
                }
            });
        }
        {
            let st = st.clone();
            let area = area.clone();
            motion.connect_leave(move |_| {
                st.borrow_mut().hover = None;
                area.queue_draw();
            });
        }
        area.add_controller(motion);

        // One gesture handles both taps (on icons) and dragging (from anywhere).
        let drag = gtk::GestureDrag::new();
        {
            let st = st.clone();
            let x11 = x11.clone();
            drag.connect_drag_begin(move |_, x, y| {
                let mut s = st.borrow_mut();
                if !s.in_circle(x, y) {
                    return;
                }
                if let Some(p) = x11.pointer_root() {
                    s.press = Some((s.pos, p, (x, y)));
                    s.dragging = false;
                }
            });
        }
        {
            let st = st.clone();
            let x11 = x11.clone();
            let guide = guide.clone();
            drag.connect_drag_update(move |_, _, _| {
                let mut s = st.borrow_mut();
                let (Some((start, p0, _)), Some(xid), Some(p)) = (s.press, s.xid, x11.pointer_root()) else { return };
                let (dx, dy) = (p.0 - p0.0, p.1 - p0.1);
                if !s.dragging && ((dx * dx + dy * dy) as f64).sqrt() < DRAG_SLOP {
                    return;
                }
                s.dragging = true;
                let (sw, sh) = x11.screen_size();
                let nx = (start.0 + dx).clamp(0, (sw - s.width()).max(0));
                let ny = (start.1 + dy).clamp(0, (sh - s.height()).max(0));
                s.pos = (nx, ny);
                x11.move_window(xid, nx, ny);
                drop(s);
                guide.hide();
            });
        }
        {
            let st = st.clone();
            let shared = shared.clone();
            let x11 = x11.clone();
            let guide = guide.clone();
            drag.connect_drag_end(move |_, _, _| {
                let mut s = st.borrow_mut();
                let Some((_, _, (px, py))) = s.press.take() else { return };
                if s.dragging {
                    s.dragging = false;
                    let (sw, sh) = x11.screen_size();
                    let mut c = (*shared.config()).clone();
                    let entry = c.overlay_positions.entry(Config::screen_key(sw, sh)).or_default();
                    let p = Some(crate::config::Pos { x: s.pos.0, y: s.pos.1 });
                    match s.side {
                        Side::Left => entry.left = p,
                        Side::Right => entry.right = p,
                    }
                    drop(s);
                    shared.set_config(c.clone());
                    if let Err(e) = c.save() {
                        tracing::warn!("saving overlay position: {e:#}");
                    }
                    return;
                }
                match s.icon_at(px, py) {
                    Some(Icon::PlayPause) => shared.push_command(Command::TogglePause),
                    Some(Icon::Settings) => {
                        drop(s);
                        guide.hide();
                        shared.push_command(Command::ShowSettings);
                    }
                    Some(Icon::Guide) => {
                        let (cx, cy, r) = s.circle();
                        let anchor = (s.pos.0 + cx as i32, s.pos.1 + cy as i32, r as i32);
                        let side = s.side;
                        drop(s);
                        guide.toggle(side, anchor, &shared.config());
                    }
                    None => {}
                }
            });
        }
        area.add_controller(drag);

        WidgetExt::realize(&window);
        if let Some(xid) = xid_of(&window) {
            x11.make_overlay(xid);
            st.borrow_mut().xid = Some(xid);
            x11.set_input_shape(xid, &[]);
        } else {
            tracing::warn!("overlay window is not an X11 surface; always-on-top unavailable");
        }
        window.set_visible(true);
        Overlay { window, area, st }
    }

    /// Size/position from config (on start and whenever appearance changes).
    pub fn apply_layout(&mut self, cfg: &Config) {
        let (sw, sh) = self.x11.screen_size();
        let key = Config::screen_key(sw, sh);
        let saved = cfg.overlay_positions.get(&key).cloned().unwrap_or_default();
        for o in &self.items {
            let mut s = o.st.borrow_mut();
            if s.press.is_some() {
                continue;
            }
            s.size = cfg.appearance.circle_size as i32;
            s.panel = panel_size(cfg, s.size);
            s.pal = palette(cfg);
            o.area.set_content_width(s.width());
            o.area.set_content_height(s.height());
            o.window.set_default_size(s.width(), s.height());
            let p = match s.side {
                Side::Left => saved.left,
                Side::Right => saved.right,
            };
            let (w, h) = (s.width(), s.height());
            let mut pos = p.map(|p| (p.x, p.y)).unwrap_or_else(|| default_pos(s.side, w, h, sw, sh));
            pos.0 = pos.0.clamp(0, (sw - w).max(0));
            pos.1 = pos.1.clamp(0, (sh - h).max(0));
            s.pos = pos;
            if let Some(xid) = s.xid {
                self.x11.move_window(xid, pos.0, pos.1);
                if s.shown {
                    self.x11.set_input_shape(xid, &[s.input_rect()]);
                }
            }
            drop(s);
            o.area.queue_draw();
        }
        self.guide.set_palette(cfg);
        self.layout_key = (sw, sh, cfg.general.show_hand_skeleton);
    }

    /// Called ~30x/s from the GTK main loop.
    pub fn tick(&mut self, snap: &UiSnapshot, cfg: &Config, changed: bool) {
        let now = Instant::now();
        let (sw, sh) = self.x11.screen_size();
        if self.layout_key != (sw, sh, cfg.general.show_hand_skeleton) {
            self.apply_layout(cfg);
        }
        let any_hand = !snap.hands.is_empty();
        if let Some(h) = snap.hands.iter().find(|h| h.is_owner).or(snap.hands.first()) {
            self.idle_side = h.side;
        }
        let hide_delay = Duration::from_millis(cfg.general.hide_delay_ms as u64);
        for o in &self.items {
            let mut s = o.st.borrow_mut();
            let mut redraw = changed;
            s.paused = snap.paused;
            let view = snap.hands.iter().find(|h| h.side == s.side).cloned();
            if let Some(v) = view {
                s.view = Some(v);
                s.present = true;
                s.lost_at = None;
            } else if s.present {
                s.present = false;
                s.lost_at = Some(now);
            }
            let recently = s.lost_at.is_some_and(|t| now - t < hide_delay);
            if s.lost_at.is_some_and(|t| now - t < FADE + Duration::from_millis(50)) {
                redraw = true;
            }
            let idle_anchor = !any_hand && s.side == self.idle_side && (cfg.general.show_idle_indicator || snap.paused);
            // Never hide a circle while it is being pressed or dragged.
            let busy = s.press.is_some();
            let show = cfg.general.show_floating_circles && (s.present || recently || idle_anchor || busy);
            s.idle = show && !s.present && !recently;
            if show != s.shown {
                s.shown = show;
                redraw = true;
                if let Some(xid) = s.xid {
                    let rect = s.input_rect();
                    let rects: &[(i16, i16, u16, u16)] = if show { &[rect] } else { &[] };
                    self.x11.set_input_shape(xid, rects);
                    if show {
                        self.x11.move_window(xid, s.pos.0, s.pos.1);
                    }
                }
            }
            drop(s);
            if redraw {
                o.area.queue_draw();
            }
        }
        if now - self.last_raise > Duration::from_millis(700) {
            self.last_raise = now;
            for o in &self.items {
                let s = o.st.borrow();
                if let (true, Some(xid)) = (s.shown, s.xid) {
                    if s.press.is_none() {
                        self.x11.raise(xid);
                    }
                }
            }
            self.guide.raise();
        }
    }

    pub fn refresh_palette(&mut self, cfg: &Config) {
        for o in &self.items {
            o.st.borrow_mut().pal = palette(cfg);
            o.area.queue_draw();
        }
        self.guide.set_palette(cfg);
    }
}

// ---------------------------------------------------------------- drawing --

fn draw_hand_icon(cr: &cairo::Context, x: f64, y: f64, s: f64) {
    cr.set_line_width((s * 0.16).max(1.2));
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let pw = s * 0.9;
    let ph = s * 0.75;
    let (px, py) = (x - pw / 2.0, y - ph * 0.15);
    cr.new_path();
    cr.move_to(px, py);
    cr.line_to(px, py + ph * 0.6);
    cr.curve_to(px, py + ph, px + pw, py + ph, px + pw, py + ph * 0.6);
    cr.line_to(px + pw, py);
    let _ = cr.stroke();
    for (i, len) in [0.95, 1.1, 1.0, 0.8].iter().enumerate() {
        let fx = px + pw * (0.12 + i as f64 * 0.25);
        cr.move_to(fx, py);
        cr.line_to(fx, py - s * 0.62 * len);
        let _ = cr.stroke();
    }
    cr.move_to(px, py + ph * 0.35);
    cr.line_to(px - s * 0.35, py - s * 0.05);
    let _ = cr.stroke();
}

fn draw_gear(cr: &cairo::Context, x: f64, y: f64, s: f64) {
    let teeth = 8;
    let ro = s * 0.62;
    let ri = s * 0.45;
    cr.new_path();
    for k in 0..teeth * 2 {
        let a0 = k as f64 * PI / teeth as f64;
        let a1 = a0 + PI / teeth as f64;
        let rr = if k % 2 == 0 { ro } else { ri };
        cr.arc(x, y, rr, a0, a1);
    }
    cr.close_path();
    cr.new_sub_path();
    cr.arc_negative(x, y, s * 0.2, 2.0 * PI, 0.0);
    cr.set_fill_rule(cairo::FillRule::EvenOdd);
    let _ = cr.fill();
    cr.set_fill_rule(cairo::FillRule::Winding);
}

fn draw(cr: &cairo::Context, s: &OvState) {
    cr.set_operator(cairo::Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    let _ = cr.paint();
    cr.set_operator(cairo::Operator::Over);
    if !s.shown {
        return;
    }
    let p = &s.pal;
    let fade = match s.lost_at {
        Some(t) => (1.0 - t.elapsed().as_secs_f64() / FADE.as_secs_f64()).clamp(0.0, 1.0),
        None => 1.0,
    };
    let dim = if s.idle { 0.6 } else { 1.0 };
    let op = p.opacity * dim;

    // --- circle: translucent disc + thin ring ---
    let (cx, cy, r) = s.circle();
    cr.arc(cx, cy, r, 0.0, 2.0 * PI);
    set_src(cr, p.bg, op * 0.5);
    let _ = cr.fill();

    let view = if s.present { s.view.as_ref() } else { None };
    let ring = if s.paused {
        p.muted
    } else if let Some(v) = view {
        if v.low_confidence {
            p.warning
        } else if matches!(v.state, GestureState::Dragging | GestureState::Scrolling) {
            p.accent
        } else if v.is_owner {
            p.active
        } else {
            p.inactive
        }
    } else {
        p.inactive
    };
    let ring_w = (r * 0.06).max(1.5);
    cr.set_line_width(ring_w);
    cr.arc(cx, cy, r - ring_w / 2.0, 0.0, 2.0 * PI);
    set_src(cr, ring, op * if view.is_some() { 1.1 } else { 0.7 });
    let _ = cr.stroke();

    // Side label at the top (identity without relying on colour).
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size((r * 0.26).max(7.0));
    let label = s.side.label();
    if let Ok(ext) = cr.text_extents(label) {
        set_src(cr, p.fg, op * 0.9);
        cr.move_to(cx - ext.width() / 2.0 - ext.x_bearing(), cy - r * 0.5 - ext.y_bearing() - ext.height() / 2.0);
        let _ = cr.show_text(label);
    }

    // Icons: hand guide, play/pause, settings.
    let icon_s = r * 0.3;
    for icon in [Icon::Guide, Icon::PlayPause, Icon::Settings] {
        let (ix, iy) = s.icon_centre(icon);
        if s.hover == Some(icon) {
            cr.arc(ix, iy, r * 0.24, 0.0, 2.0 * PI);
            set_src(cr, p.fg, 0.15);
            let _ = cr.fill();
        }
        match icon {
            Icon::Guide => {
                set_src(cr, p.fg, op * 1.15);
                draw_hand_icon(cr, ix, iy + icon_s * 0.15, icon_s * 0.8);
            }
            Icon::Settings => {
                set_src(cr, p.fg, op * 1.15);
                draw_gear(cr, ix, iy, icon_s * 0.85);
            }
            Icon::PlayPause => {
                let g = icon_s * 0.62;
                if s.paused {
                    set_src(cr, p.active, (op * 1.4).max(0.7));
                    cr.move_to(ix - g * 0.65, iy - g);
                    cr.line_to(ix + g, iy);
                    cr.line_to(ix - g * 0.65, iy + g);
                    cr.close_path();
                    let _ = cr.fill();
                } else {
                    set_src(cr, p.fg, op * 1.3);
                    cr.rectangle(ix - g * 0.7, iy - g, g * 0.45, g * 2.0);
                    cr.rectangle(ix + g * 0.25, iy - g, g * 0.45, g * 2.0);
                    let _ = cr.fill();
                }
            }
        }
    }

    // --- skeleton panel ---
    if s.panel <= 0 || fade <= 0.0 {
        return;
    }
    let Some(v) = s.view.as_ref() else { return };
    if !s.present && s.lost_at.is_none() {
        return;
    }
    let (px, py) = s.panel_origin();
    let ps = s.panel as f64;
    let rad = 10.0;
    cr.new_sub_path();
    cr.arc(px + ps - rad, py + rad, rad, -PI / 2.0, 0.0);
    cr.arc(px + ps - rad, py + ps - rad, rad, 0.0, PI / 2.0);
    cr.arc(px + rad, py + ps - rad, rad, PI / 2.0, PI);
    cr.arc(px + rad, py + rad, rad, PI, 1.5 * PI);
    cr.close_path();
    set_src(cr, p.bg, p.opacity * 0.4 * fade);
    let _ = cr.fill();

    let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for l in &v.landmarks {
        minx = minx.min(l[0]);
        maxx = maxx.max(l[0]);
        miny = miny.min(l[1]);
        maxy = maxy.max(l[1]);
    }
    let aspect = 16.0 / 9.0;
    let bw = ((maxx - minx) as f64 * aspect).max(1e-3);
    let bh = ((maxy - miny) as f64).max(1e-3);
    let margin = ps * 0.1;
    let label_h = 13.0;
    let avail = ps - 2.0 * margin;
    let scale = (avail / bw).min((avail - label_h) / bh);
    let ox = px + (ps - bw * scale) / 2.0;
    let oy = py + margin + (avail - label_h - bh * scale) / 2.0;
    let pt = |i: usize| -> (f64, f64) {
        (
            ox + (v.landmarks[i][0] - minx) as f64 * aspect * scale,
            oy + (v.landmarks[i][1] - miny) as f64 * scale,
        )
    };
    let colour_for = |finger: u8| -> Rgba {
        if s.paused {
            p.muted
        } else if finger < 5 && v.active_fingers & (1 << finger) != 0 {
            p.active
        } else if v.low_confidence {
            p.warning
        } else {
            p.inactive
        }
    };
    let line_alpha = (p.opacity * 1.3).min(1.0) * fade;
    cr.set_line_cap(cairo::LineCap::Round);
    for &(a, b, f) in &BONES {
        let active = f < 5 && v.active_fingers & (1 << f) != 0 && !s.paused;
        cr.set_line_width(if active { 2.4 } else { 1.4 });
        set_src(cr, colour_for(f), line_alpha * if active { 1.0 } else { 0.8 });
        let (x0, y0) = pt(a);
        let (x1, y1) = pt(b);
        cr.move_to(x0, y0);
        cr.line_to(x1, y1);
        let _ = cr.stroke();
    }
    for i in 0..21 {
        let (x, y) = pt(i);
        let tip = matches!(i, 4 | 8 | 12 | 16 | 20);
        set_src(cr, colour_for(finger_of(i)), line_alpha);
        cr.arc(x, y, if tip { 2.8 } else { 1.7 }, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
    let text = if s.paused {
        "Paused".to_string()
    } else if !v.gesture_label.is_empty() {
        v.gesture_label.clone()
    } else if v.is_owner {
        "Pointer".to_string()
    } else {
        "Clicks only".to_string()
    };
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(10.0);
    if let Ok(ext) = cr.text_extents(&text) {
        set_src(cr, p.fg, line_alpha);
        let tx = (px + (ps - ext.width()) / 2.0 - ext.x_bearing()).max(px + 4.0);
        cr.move_to(tx, py + ps - margin * 0.5);
        let _ = cr.show_text(&text);
    }
}

// ------------------------------------------------------------ gesture guide --

const GUIDE_W: i32 = 560;
const GUIDE_H: i32 = 330;

/// A right hand in the mirrored (selfie) view, palm towards the camera (normalised).
const TEMPLATE: [(f64, f64); 21] = [
    (0.50, 0.97),
    (0.32, 0.86),
    (0.22, 0.70),
    (0.14, 0.58),
    (0.03, 0.47),
    (0.36, 0.46),
    (0.32, 0.32),
    (0.29, 0.20),
    (0.26, 0.09),
    (0.48, 0.45),
    (0.48, 0.29),
    (0.48, 0.15),
    (0.49, 0.03),
    (0.58, 0.48),
    (0.61, 0.35),
    (0.62, 0.22),
    (0.63, 0.09),
    (0.68, 0.56),
    (0.75, 0.48),
    (0.80, 0.42),
    (0.86, 0.32),
];

const FINGER_COLOURS: [Rgba; 5] = [
    (0.97, 0.64, 0.23, 1.0),
    (0.20, 0.82, 0.48, 1.0),
    (0.30, 0.60, 0.98, 1.0),
    (0.76, 0.40, 0.82, 1.0),
    (0.95, 0.38, 0.33, 1.0),
];

struct GuideState {
    xid: Option<u32>,
    shown: bool,
    side: Side,
    lines: Vec<GuideRow>,
    pal: Palette,
}

pub struct Guide {
    x11: Rc<X11>,
    area: gtk::DrawingArea,
    st: Rc<RefCell<GuideState>>,
    _window: gtk::Window,
}

fn describe(map: &HandMapping, t: Trigger) -> Option<String> {
    let b = map.bindings.iter().find(|b| b.trigger == t)?;
    if !b.enabled || (b.tap == Action::None && b.hold == Action::None) {
        return None;
    }
    let mut parts = Vec::new();
    if b.tap != Action::None {
        parts.push(b.tap.title().to_string());
    }
    if b.hold != Action::None {
        if b.hold.is_scroll() && b.tap == Action::None {
            parts.push(format!("move hand to {}", b.hold.title().to_lowercase()));
        } else if b.tap == Action::None {
            parts.push(format!("hold: {}", b.hold.title()));
        } else {
            parts.push(format!("hold: {}", b.hold.title()));
        }
    }
    Some(parts.join(" · "))
}

/// (colour index or None for poses, name, description)
type GuideRow = (Option<usize>, String, String);

fn guide_lines(cfg: &Config, side: Side) -> Vec<GuideRow> {
    let m = cfg.gestures.mapping(side);
    let mut rows: Vec<GuideRow> = Vec::new();
    let stop = if cfg.pointer.require_index { " (curl it or make a fist to stop)" } else { "" };
    rows.push((Some(1), "Index".into(), format!("out = move the cursor{stop}")));
    if let Some(d) = describe(m, Trigger::ThumbPress) {
        rows.push((Some(0), "Thumb".into(), format!("point, then press thumb in: {d}")));
    }
    for (k, name, t) in [
        (1, "Thumb + index pinch", Trigger::PinchIndex),
        (2, "Thumb + middle pinch", Trigger::PinchMiddle),
        (3, "Thumb + ring pinch", Trigger::PinchRing),
        (4, "Thumb + little pinch", Trigger::PinchLittle),
    ] {
        if let Some(d) = describe(m, t) {
            rows.push((Some(k), name.into(), d));
        }
    }
    for (name, t) in [
        ("Two fingers up", Trigger::TwoFingers),
        ("Thumbs up", Trigger::ThumbsUp),
        ("Open palm", Trigger::OpenPalm),
        ("Fist", Trigger::Fist),
        ("Thumb tucked in palm", Trigger::ThumbTuck),
    ] {
        if let Some(d) = describe(m, t) {
            rows.push((None, name.into(), d));
        }
    }
    rows
}

impl Guide {
    fn new(x11: &Rc<X11>, cfg: &Config) -> Guide {
        let st = Rc::new(RefCell::new(GuideState {
            xid: None,
            shown: false,
            side: Side::Right,
            lines: guide_lines(cfg, Side::Right),
            pal: palette(cfg),
        }));
        let area = gtk::DrawingArea::new();
        area.set_content_width(GUIDE_W);
        area.set_content_height(GUIDE_H);
        let s2 = st.clone();
        area.set_draw_func(move |_, cr, w, h| draw_guide(cr, w as f64, h as f64, &s2.borrow()));
        let window = gtk::Window::builder()
            .decorated(false)
            .resizable(false)
            .title("AirMouse gesture guide")
            .build();
        window.add_css_class("airmouse-overlay");
        window.set_child(Some(&area));
        // Any click on the guide closes it.
        let click = gtk::GestureClick::new();
        {
            let st = st.clone();
            let x11 = x11.clone();
            let area = area.clone();
            click.connect_released(move |_, _, _, _| {
                let mut s = st.borrow_mut();
                s.shown = false;
                if let Some(xid) = s.xid {
                    x11.set_input_shape(xid, &[]);
                }
                drop(s);
                area.queue_draw();
            });
        }
        area.add_controller(click);
        WidgetExt::realize(&window);
        if let Some(xid) = xid_of(&window) {
            x11.make_overlay(xid);
            x11.set_input_shape(xid, &[]);
            st.borrow_mut().xid = Some(xid);
        }
        window.set_visible(true);
        Guide {
            x11: x11.clone(),
            area,
            st,
            _window: window,
        }
    }

    fn set_palette(&self, cfg: &Config) {
        let mut s = self.st.borrow_mut();
        s.pal = palette(cfg);
        let side = s.side;
        s.lines = guide_lines(cfg, side);
        drop(s);
        self.area.queue_draw();
    }

    fn hide(&self) {
        let mut s = self.st.borrow_mut();
        if s.shown {
            s.shown = false;
            if let Some(xid) = s.xid {
                self.x11.set_input_shape(xid, &[]);
            }
            drop(s);
            self.area.queue_draw();
        }
    }

    fn raise(&self) {
        let s = self.st.borrow();
        if let (true, Some(xid)) = (s.shown, s.xid) {
            self.x11.raise(xid);
        }
    }

    /// Show next to the circle centred at `anchor` (x, y, radius), or hide if already shown.
    fn toggle(&self, side: Side, anchor: (i32, i32, i32), cfg: &Config) {
        let mut s = self.st.borrow_mut();
        if s.shown && s.side == side {
            drop(s);
            self.hide();
            return;
        }
        s.side = side;
        s.lines = guide_lines(cfg, side);
        s.pal = palette(cfg);
        s.shown = true;
        let (sw, sh) = self.x11.screen_size();
        let (ax, ay, r) = anchor;
        // Prefer above the circle, otherwise below; keep it on screen.
        let mut x = ax - GUIDE_W / 2;
        let mut y = ay - r - 10 - GUIDE_H;
        if y < 0 {
            y = ay + r + 10;
        }
        x = x.clamp(4, (sw - GUIDE_W - 4).max(0));
        y = y.clamp(4, (sh - GUIDE_H - 4).max(0));
        if let Some(xid) = s.xid {
            self.x11.move_window(xid, x, y);
            self.x11.set_input_shape(xid, &[(0, 0, GUIDE_W as u16, GUIDE_H as u16)]);
        }
        drop(s);
        self.area.queue_draw();
    }
}

fn draw_guide(cr: &cairo::Context, w: f64, h: f64, s: &GuideState) {
    cr.set_operator(cairo::Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    let _ = cr.paint();
    cr.set_operator(cairo::Operator::Over);
    if !s.shown {
        return;
    }
    let p = &s.pal;
    let rad = 14.0;
    cr.new_sub_path();
    cr.arc(w - rad - 1.0, rad + 1.0, rad, -PI / 2.0, 0.0);
    cr.arc(w - rad - 1.0, h - rad - 1.0, rad, 0.0, PI / 2.0);
    cr.arc(rad + 1.0, h - rad - 1.0, rad, PI / 2.0, PI);
    cr.arc(rad + 1.0, rad + 1.0, rad, PI, 1.5 * PI);
    cr.close_path();
    set_src(cr, p.bg, 0.9);
    let _ = cr.fill_preserve();
    set_src(cr, p.fg, 0.15);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(14.0);
    set_src(cr, p.fg, 1.0);
    cr.move_to(18.0, 28.0);
    let _ = cr.show_text(&format!("{} hand gestures", s.side.name()));
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(11.0);
    set_src(cr, p.fg, 0.6);
    cr.move_to(w - 98.0, 27.0);
    let _ = cr.show_text("click to close");

    // Hand diagram with colour-coded fingers.
    let (hx, hy, hs) = (18.0, 46.0, 150.0);
    let mirror = s.side == Side::Left;
    let pt = |i: usize| {
        let (tx, ty) = TEMPLATE[i];
        let tx = if mirror { 1.0 - tx } else { tx };
        (hx + tx * hs, hy + ty * hs * 1.25)
    };
    cr.set_line_cap(cairo::LineCap::Round);
    for &(a, b, f) in &BONES {
        let c = if f < 5 { FINGER_COLOURS[f as usize] } else { p.inactive };
        set_src(cr, c, if f < 5 { 0.95 } else { 0.6 });
        cr.set_line_width(if f < 5 { 3.0 } else { 2.0 });
        let (x0, y0) = pt(a);
        let (x1, y1) = pt(b);
        cr.move_to(x0, y0);
        cr.line_to(x1, y1);
        let _ = cr.stroke();
    }
    for (k, tip) in [4usize, 8, 12, 16, 20].iter().enumerate() {
        let (x, y) = pt(*tip);
        set_src(cr, FINGER_COLOURS[k], 1.0);
        cr.arc(x, y, 5.0, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }

    // One row per gesture: name in bold, action after it.
    let tx = 192.0;
    let mut ty = 56.0;
    for (colour, name, text) in s.lines.iter() {
        match colour {
            Some(k) => set_src(cr, FINGER_COLOURS[*k], 1.0),
            None => set_src(cr, p.fg, 0.45),
        }
        cr.arc(tx, ty - 4.0, 4.5, 0.0, 2.0 * PI);
        let _ = cr.fill();
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
        cr.set_font_size(12.0);
        set_src(cr, p.fg, 1.0);
        cr.move_to(tx + 11.0, ty);
        let _ = cr.show_text(name);
        cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
        cr.set_font_size(11.0);
        set_src(cr, p.fg, 0.85);
        cr.move_to(tx + 11.0, ty + 14.0);
        let _ = cr.show_text(text);
        ty += 31.0;
    }
    cr.set_font_size(10.5);
    set_src(cr, p.fg, 0.55);
    cr.move_to(18.0, h - 14.0);
    let _ = cr.show_text("Drag the circle to move it  ·  middle button pauses  ·  gear: settings  ·  Ctrl+Alt+M");
}
