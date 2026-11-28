//! X11 window-management helpers for the floating overlays.
//!
//! GTK4 deliberately has no API for keep-above, global positioning or
//! focus-less windows, so on X11 we talk to the server directly. The overlay
//! windows are made override-redirect (unmanaged): they sit above normal
//! windows, never take keyboard focus, can be placed anywhere, and their input
//! shape is restricted to the circle so the rest is click-through.

use gtk::prelude::*;
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt as _, PropMode,
    Rectangle, StackMode,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

pub struct X11 {
    conn: RustConnection,
    root: u32,
}

/// XID of a realized GTK window, if it is an X11 surface.
pub fn xid_of(w: &impl IsA<gtk::Native>) -> Option<u32> {
    let surface = w.surface()?;
    let x = surface.downcast_ref::<gdk4_x11::X11Surface>()?;
    Some(x.xid() as u32)
}

pub fn is_x11_session() -> bool {
    gtk::gdk::Display::default().is_some_and(|d| d.is::<gdk4_x11::X11Display>())
}

impl X11 {
    pub fn connect() -> anyhow::Result<X11> {
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        Ok(X11 { conn, root })
    }

    fn atom(&self, name: &str) -> u32 {
        self.conn
            .intern_atom(false, name.as_bytes())
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.atom)
            .unwrap_or(0)
    }

    /// Must be called after realize and before the window is mapped.
    pub fn make_overlay(&self, xid: u32) {
        let _ = self
            .conn
            .change_window_attributes(xid, &ChangeWindowAttributesAux::new().override_redirect(1));
        // Hints for compositors/WMs that still look at unmanaged windows.
        let wm_type = self.atom("_NET_WM_WINDOW_TYPE");
        let notif = self.atom("_NET_WM_WINDOW_TYPE_NOTIFICATION");
        let _ = self
            .conn
            .change_property32(PropMode::REPLACE, xid, wm_type, AtomEnum::ATOM, &[notif]);
        let st = self.atom("_NET_WM_STATE");
        let above = self.atom("_NET_WM_STATE_ABOVE");
        let sticky = self.atom("_NET_WM_STATE_STICKY");
        let skip_tb = self.atom("_NET_WM_STATE_SKIP_TASKBAR");
        let skip_pg = self.atom("_NET_WM_STATE_SKIP_PAGER");
        let _ = self
            .conn
            .change_property32(PropMode::REPLACE, xid, st, AtomEnum::ATOM, &[above, sticky, skip_tb, skip_pg]);
        // WM_HINTS: InputHint set, input = False (never take focus).
        let _ = self
            .conn
            .change_property32(PropMode::REPLACE, xid, AtomEnum::WM_HINTS, AtomEnum::WM_HINTS, &[1, 0, 1, 0, 0, 0, 0, 0, 0]);
        let _ = self.conn.flush();
    }

    pub fn move_window(&self, xid: u32, x: i32, y: i32) {
        let _ = self
            .conn
            .configure_window(xid, &ConfigureWindowAux::new().x(x).y(y).stack_mode(StackMode::ABOVE));
        let _ = self.conn.flush();
    }

    pub fn raise(&self, xid: u32) {
        let _ = self
            .conn
            .configure_window(xid, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        let _ = self.conn.flush();
    }

    /// Only these rectangles (window-relative) receive pointer input.
    pub fn set_input_shape(&self, xid: u32, rects: &[(i16, i16, u16, u16)]) {
        let rs: Vec<Rectangle> = rects
            .iter()
            .map(|&(x, y, width, height)| Rectangle { x, y, width, height })
            .collect();
        let _ = self.conn.shape_rectangles(
            shape::SO::SET,
            shape::SK::INPUT,
            x11rb::protocol::xproto::ClipOrdering::UNSORTED,
            xid,
            0,
            0,
            &rs,
        );
        let _ = self.conn.flush();
    }

    pub fn pointer_root(&self) -> Option<(i32, i32)> {
        let r = self.conn.query_pointer(self.root).ok()?.reply().ok()?;
        Some((r.root_x as i32, r.root_y as i32))
    }

    pub fn screen_size(&self) -> (i32, i32) {
        match self.conn.get_geometry(self.root).ok().and_then(|c| c.reply().ok()) {
            Some(g) => (g.width as i32, g.height as i32),
            None => (1920, 1080),
        }
    }
}
