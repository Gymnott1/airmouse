//! Full-screen calibration: point at each screen corner and hold still.
//! Uses dwell (no clicking needed). Esc cancels.

use crate::config::Region;
use crate::shared::Shared;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::f64::consts::PI;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

const DWELL: Duration = Duration::from_millis(1300);
const STILL: f32 = 0.018;
const CORNERS: [(&str, f64, f64); 4] = [
    ("top-left", 0.0, 0.0),
    ("top-right", 1.0, 0.0),
    ("bottom-right", 1.0, 1.0),
    ("bottom-left", 0.0, 1.0),
];

struct State {
    step: usize,
    samples: [[f32; 2]; 4],
    history: VecDeque<(Instant, [f32; 2])>,
    progress: f64,
    raw: Option<[f32; 2]>,
    started: Instant,
    done: bool,
}

pub struct Calibration {
    pub window: gtk::Window,
    st: Rc<RefCell<State>>,
    area: gtk::DrawingArea,
    shared: Arc<Shared>,
}

impl Calibration {
    pub fn new(app: &gtk::Application, shared: Arc<Shared>) -> Calibration {
        let st = Rc::new(RefCell::new(State {
            step: 0,
            samples: [[0.0; 2]; 4],
            history: VecDeque::new(),
            progress: 0.0,
            raw: None,
            started: Instant::now(),
            done: false,
        }));
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("AirMouse calibration")
            .decorated(false)
            .build();
        let area = gtk::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        let s2 = st.clone();
        area.set_draw_func(move |_, cr, w, h| draw(cr, w as f64, h as f64, &s2.borrow()));
        window.set_child(Some(&area));
        let key = gtk::EventControllerKey::new();
        {
            let w = window.clone();
            key.connect_key_pressed(move |_, k, _, _| {
                if k == gdk::Key::Escape {
                    w.close();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
        }
        window.add_controller(key);
        {
            let sh = shared.clone();
            window.connect_close_request(move |_| {
                sh.calibrating.store(false, Ordering::SeqCst);
                glib::Propagation::Proceed
            });
        }
        let window: gtk::Window = window.upcast();
        shared.calibrating.store(true, Ordering::SeqCst);
        if shared.is_paused() {
            shared.set_paused(false);
        }
        window.fullscreen();
        window.present();
        Calibration { window, st, area, shared }
    }

    pub fn is_open(&self) -> bool {
        self.window.is_visible()
    }

    pub fn tick(&self) {
        if !self.is_open() {
            return;
        }
        let raw = self.shared.snapshot.lock().raw_pointer;
        let mut s = self.st.borrow_mut();
        if s.done {
            return;
        }
        let now = Instant::now();
        if now - s.started > Duration::from_secs(120) {
            drop(s);
            self.window.close();
            return;
        }
        s.raw = raw;
        match raw {
            Some(p) => {
                s.history.push_back((now, p));
                while s.history.front().is_some_and(|(t, _)| now - *t > DWELL) {
                    s.history.pop_front();
                }
                let first = s.history.front().map(|(t, _)| *t).unwrap_or(now);
                let still = s
                    .history
                    .iter()
                    .all(|(_, q)| (q[0] - p[0]).abs() < STILL && (q[1] - p[1]).abs() < STILL);
                if !still {
                    // Restart the dwell from the newest sample.
                    s.history.clear();
                    s.history.push_back((now, p));
                    s.progress = 0.0;
                } else {
                    s.progress = ((now - first).as_secs_f64() / DWELL.as_secs_f64()).min(1.0);
                    if s.progress >= 0.98 {
                        let n = s.history.len() as f32;
                        let avg = s.history.iter().fold([0.0f32; 2], |a, (_, q)| [a[0] + q[0] / n, a[1] + q[1] / n]);
                        let step = s.step;
                        s.samples[step] = avg;
                        s.step += 1;
                        s.history.clear();
                        s.progress = 0.0;
                        if s.step == 4 {
                            s.done = true;
                            let region = region_from(&s.samples);
                            drop(s);
                            self.finish(region);
                            return;
                        }
                    }
                }
            }
            None => {
                s.history.clear();
                s.progress = 0.0;
            }
        }
        drop(s);
        self.area.queue_draw();
    }

    fn finish(&self, region: Region) {
        tracing::info!("calibrated region: {region:?}");
        let mut c = (*self.shared.config()).clone();
        c.pointer.region = region;
        c.pointer.sensitivity = 1.0;
        self.shared.set_config(c.clone());
        if let Err(e) = c.save() {
            tracing::error!("saving calibration: {e:#}");
        }
        self.area.queue_draw();
        let w = self.window.clone();
        glib::timeout_add_local_once(Duration::from_millis(1200), move || w.close());
    }
}

fn region_from(s: &[[f32; 2]; 4]) -> Region {
    // Corners: TL, TR, BR, BL. Use the average of matching edges, then add a
    // small margin so the very edge of the screen stays reachable.
    let x0 = (s[0][0] + s[3][0]) / 2.0;
    let x1 = (s[1][0] + s[2][0]) / 2.0;
    let y0 = (s[0][1] + s[1][1]) / 2.0;
    let y1 = (s[2][1] + s[3][1]) / 2.0;
    let (x0, x1) = (x0.min(x1), x0.max(x1));
    let (y0, y1) = (y0.min(y1), y0.max(y1));
    let mx = ((x1 - x0) * 0.04).max(0.005);
    let my = ((y1 - y0) * 0.04).max(0.005);
    let mut r = Region {
        x0: (x0 + mx).clamp(0.0, 0.95),
        y0: (y0 + my).clamp(0.0, 0.95),
        x1: (x1 - mx).clamp(0.05, 1.0),
        y1: (y1 - my).clamp(0.05, 1.0),
    };
    if r.x1 - r.x0 < 0.1 {
        let c = (r.x0 + r.x1) / 2.0;
        r.x0 = (c - 0.05).max(0.0);
        r.x1 = (c + 0.05).min(1.0);
    }
    if r.y1 - r.y0 < 0.1 {
        let c = (r.y0 + r.y1) / 2.0;
        r.y0 = (c - 0.05).max(0.0);
        r.y1 = (c + 0.05).min(1.0);
    }
    r
}

fn draw(cr: &cairo::Context, w: f64, h: f64, s: &State) {
    cr.set_source_rgba(0.08, 0.09, 0.11, 0.96);
    let _ = cr.paint();
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(30.0);
    cr.set_source_rgb(0.95, 0.95, 0.95);
    let title = if s.done {
        "Calibration saved ✓".to_string()
    } else {
        format!("Point your index finger at the {} corner and hold still", CORNERS[s.step.min(3)].0)
    };
    if let Ok(e) = cr.text_extents(&title) {
        cr.move_to((w - e.width()) / 2.0, h / 2.0 - 30.0);
        let _ = cr.show_text(&title);
    }
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(18.0);
    cr.set_source_rgb(0.7, 0.72, 0.75);
    let sub = if s.done {
        "Your comfortable hand area now maps to the whole screen.".to_string()
    } else if s.raw.is_none() {
        format!("Step {} of 4 — show one hand to the camera.  Esc cancels.", s.step + 1)
    } else {
        format!("Step {} of 4 — move to where reaching that corner feels comfortable.  Esc cancels.", s.step + 1)
    };
    if let Ok(e) = cr.text_extents(&sub) {
        cr.move_to((w - e.width()) / 2.0, h / 2.0 + 14.0);
        let _ = cr.show_text(&sub);
    }
    if s.done {
        return;
    }
    // Target in the current corner.
    let (_, fx, fy) = CORNERS[s.step];
    let m = 60.0;
    let tx = m + fx * (w - 2.0 * m);
    let ty = m + fy * (h - 2.0 * m);
    cr.set_line_width(3.0);
    cr.set_source_rgb(0.3, 0.6, 1.0);
    cr.arc(tx, ty, 26.0, 0.0, 2.0 * PI);
    let _ = cr.stroke();
    cr.move_to(tx - 36.0, ty);
    cr.line_to(tx + 36.0, ty);
    cr.move_to(tx, ty - 36.0);
    cr.line_to(tx, ty + 36.0);
    let _ = cr.stroke();
    if s.progress > 0.0 {
        cr.set_source_rgb(0.2, 0.85, 0.45);
        cr.set_line_width(6.0);
        cr.arc(tx, ty, 34.0, -PI / 2.0, -PI / 2.0 + 2.0 * PI * s.progress);
        let _ = cr.stroke();
    }
    // Live raw fingertip (camera space spread over the whole screen).
    if let Some(p) = s.raw {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
        cr.arc(p[0] as f64 * w, p[1] as f64 * h, 9.0, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
}
