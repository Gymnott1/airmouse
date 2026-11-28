//! GTK application: overlays, settings, calibration, command handling.

use crate::calibration::Calibration;
use crate::input::{InputCmd, InputHandle};
use crate::overlay::Overlays;
use crate::settings::SettingsWindow;
use crate::shared::{Command, Shared};
use crate::x11win::X11;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

struct App {
    app: gtk::Application,
    sound: crate::sound::SoundHandle,
    shared: Arc<Shared>,
    input: InputHandle,
    overlays: RefCell<Option<Overlays>>,
    settings: RefCell<Option<SettingsWindow>>,
    calibration: RefCell<Option<Calibration>>,
    last_seq: Cell<u64>,
    last_cfg: Cell<u64>,
    ticks: Cell<u64>,
}

impl App {
    fn handle(&self, c: Command) {
        match c {
            Command::TogglePause => self.set_paused(!self.shared.is_paused()),
            Command::Pause => self.set_paused(true),
            Command::Resume => self.set_paused(false),
            Command::ShowSettings => self.show_settings(None),
            Command::Calibrate => {
                let open = self.calibration.borrow().as_ref().is_some_and(|c| c.is_open());
                if !open {
                    *self.calibration.borrow_mut() = Some(Calibration::new(&self.app, self.shared.clone()));
                }
            }
            Command::RestartCamera => self.shared.restart_camera.store(true, Ordering::SeqCst),
            Command::ToggleSound | Command::SetSound(_) => {
                let mut cfg = (*self.shared.config()).clone();
                cfg.general.click_sounds = match c {
                    Command::SetSound(on) => on,
                    _ => !cfg.general.click_sounds,
                };
                tracing::info!("click sounds {}", if cfg.general.click_sounds { "on" } else { "muted" });
                self.shared.set_config(cfg.clone());
                let _ = cfg.save();
            }
            Command::TestSound => self.sound.play(crate::sound::Sound::Test),
            Command::Quit => self.quit(),
        }
    }

    fn set_paused(&self, p: bool) {
        if p {
            // Release immediately from the UI thread too, not only via the engine.
            self.input.send(InputCmd::ReleaseAll);
            self.input.send(InputCmd::Idle);
        }
        self.shared.set_paused(p);
    }

    fn show_settings(&self, page: Option<&str>) {
        let mut s = self.settings.borrow_mut();
        if s.as_ref().is_none_or(|w| !w.window.is_visible()) {
            *s = Some(SettingsWindow::new(&self.app, self.shared.clone()));
        }
        if let Some(w) = s.as_ref() {
            if let Some(p) = page {
                w.show_page(p);
            }
            w.present();
        }
    }

    fn quit(&self) {
        tracing::info!("quitting");
        self.shared.quit.store(true, Ordering::SeqCst);
        self.input.send(InputCmd::ReleaseAll);
        self.input.send(InputCmd::Shutdown);
        let _ = self.shared.config().save();
        self.app.quit();
    }

    fn tick(&self) {
        if SIGNALLED.swap(false, Ordering::SeqCst) {
            self.quit();
            return;
        }
        for c in self.shared.take_commands() {
            self.handle(c);
        }
        let n = self.ticks.get() + 1;
        self.ticks.set(n);
        let seq = self.shared.snapshot_seq.load(Ordering::SeqCst);
        let cfg_v = self.shared.config_version.load(Ordering::SeqCst);
        let changed = seq != self.last_seq.get();
        let cfg_changed = cfg_v != self.last_cfg.get();
        self.last_seq.set(seq);
        self.last_cfg.set(cfg_v);
        let cfg = self.shared.config();
        if let Some(o) = self.overlays.borrow_mut().as_mut() {
            if cfg_changed {
                o.apply_layout(&cfg);
            }
            let snap = self.shared.snapshot.lock().clone();
            o.tick(&snap, &cfg, changed || cfg_changed);
        }
        if n % 3 == 0 {
            if let Some(s) = self.settings.borrow().as_ref() {
                s.tick();
            }
        }
        if let Some(c) = self.calibration.borrow().as_ref() {
            c.tick();
        }
    }
}

pub fn run(shared: Arc<Shared>, input: InputHandle, sound: crate::sound::SoundHandle, initial: Vec<Command>) -> i32 {
    let app = gtk::Application::builder()
        .application_id("io.github.airmouse")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    let started = Rc::new(Cell::new(false));
    let initial = RefCell::new(Some(initial));
    app.connect_activate(move |gapp| {
        if started.replace(true) {
            return;
        }
        let css = gtk::CssProvider::new();
        css.load_from_string(
            "window.airmouse-overlay, window.airmouse-overlay > * { background: transparent; box-shadow: none; }\n\
             .monospace { font-family: monospace; }",
        );
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        // Keep running with no visible normal windows.
        std::mem::forget(gapp.hold());

        let overlays = if crate::x11win::is_x11_session() {
            match X11::connect() {
                Ok(x) => Some(Overlays::new(shared.clone(), Rc::new(x))),
                Err(e) => {
                    tracing::error!("X11 connection for overlays failed: {e:#}");
                    None
                }
            }
        } else {
            tracing::warn!("not an X11 session: floating overlays disabled");
            None
        };
        let state = Rc::new(App {
            app: gapp.clone(),
            sound: sound.clone(),
            shared: shared.clone(),
            input: input.clone(),
            overlays: RefCell::new(overlays),
            settings: RefCell::new(None),
            calibration: RefCell::new(None),
            last_seq: Cell::new(u64::MAX),
            last_cfg: Cell::new(u64::MAX),
            ticks: Cell::new(0),
        });
        for c in initial.borrow_mut().take().unwrap_or_default() {
            shared.push_command(c);
        }
        if state.overlays.borrow().is_none() || shared.snapshot.lock().error.is_some() {
            state.show_settings(Some("status"));
        }
        // Follow live theme changes.
        if let Some(gs) = gtk::Settings::default() {
            let st = state.clone();
            gs.connect_gtk_theme_name_notify(move |_| {
                let cfg = st.shared.config();
                if let Some(o) = st.overlays.borrow_mut().as_mut() {
                    o.refresh_palette(&cfg);
                }
            });
        }
        {
            let st = state.clone();
            glib::timeout_add_local(Duration::from_millis(33), move || {
                st.tick();
                if st.shared.quit.load(Ordering::SeqCst) {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        }
        install_signal_handlers();
    });
    let code = app.run_with_args::<&str>(&[]);
    i32::from(code)
}

static SIGNALLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    SIGNALLED.store(true, Ordering::SeqCst);
}

/// SIGTERM (systemctl stop), SIGINT (Ctrl+C), SIGHUP: quit cleanly so buttons are released.
fn install_signal_handlers() {
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        unsafe {
            libc::signal(sig, on_signal as *const () as libc::sighandler_t);
        }
    }
}
