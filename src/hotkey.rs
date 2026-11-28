//! Global X11 hotkey for emergency pause/resume (works even if tracking fails).

use crate::shared::{Command, Shared};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, ModMask};
use x11rb::protocol::Event;

/// Parse "<Ctrl><Alt>m" into (modifier mask, keysym).
pub fn parse(spec: &str) -> Option<(u16, u32)> {
    let mut mods = 0u16;
    let mut rest = spec.trim();
    while let Some(s) = rest.strip_prefix('<') {
        let end = s.find('>')?;
        let m = &s[..end];
        mods |= match m.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "primary" => u16::from(ModMask::CONTROL),
            "alt" | "mod1" => u16::from(ModMask::M1),
            "shift" => u16::from(ModMask::SHIFT),
            "super" | "mod4" | "win" => u16::from(ModMask::M4),
            _ => return None,
        };
        rest = &s[end + 1..];
    }
    let key = rest.trim();
    let lower = key.to_ascii_lowercase();
    let keysym = if key.chars().count() == 1 {
        let c = lower.chars().next()?;
        if c.is_ascii_graphic() {
            c as u32
        } else {
            return None;
        }
    } else if let Some(n) = lower.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        if (1..=24).contains(&n) {
            0xffbe + n - 1
        } else {
            return None;
        }
    } else {
        match lower.as_str() {
            "pause" => 0xff13,
            "space" => 0x20,
            "scrolllock" | "scroll_lock" => 0xff14,
            "escape" | "esc" => 0xff1b,
            _ => return None,
        }
    };
    Some((mods, keysym))
}

pub fn spawn(shared: Arc<Shared>) {
    std::thread::Builder::new()
        .name("hotkey".into())
        .spawn(move || {
            if let Err(e) = run(shared) {
                tracing::warn!("global hotkey unavailable: {e:#}");
            }
        })
        .expect("spawn hotkey thread");
}

fn run(shared: Arc<Shared>) -> anyhow::Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let min = conn.setup().min_keycode;
    let max = conn.setup().max_keycode;
    let map = conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
    let per = map.keysyms_per_keycode as usize;

    let mut grabbed: Option<(u16, u8)> = None;
    let mut seen_version = 0u64;
    let mut last_press: Option<std::time::Instant> = None;
    loop {
        if shared.quit.load(Ordering::SeqCst) {
            return Ok(());
        }
        let v = shared.config_version.load(Ordering::SeqCst);
        if v != seen_version {
            seen_version = v;
            let spec = shared.config().general.pause_hotkey.clone();
            let want = parse(&spec).and_then(|(mods, sym)| {
                map.keysyms
                    .chunks(per)
                    .position(|syms| syms.contains(&sym))
                    .map(|i| (mods, min + i as u8))
            });
            if want != grabbed {
                let extra = [0u16, u16::from(ModMask::LOCK), u16::from(ModMask::M2), u16::from(ModMask::LOCK | ModMask::M2)];
                if let Some((mods, kc)) = grabbed.take() {
                    for e in extra {
                        conn.ungrab_key(kc, root, ModMask::from(mods | e))?;
                    }
                }
                if let Some((mods, kc)) = want {
                    let mut ok = true;
                    for e in extra {
                        if conn
                            .grab_key(false, root, ModMask::from(mods | e), kc, GrabMode::ASYNC, GrabMode::ASYNC)?
                            .check()
                            .is_err()
                        {
                            ok = false;
                        }
                    }
                    if ok {
                        tracing::info!("pause hotkey: {spec}");
                    } else {
                        tracing::warn!("hotkey {spec} is already grabbed by another program");
                    }
                    grabbed = Some((mods, kc));
                } else if !spec.is_empty() {
                    tracing::warn!("could not parse hotkey {spec:?}");
                }
                conn.flush()?;
            }
        }
        while let Some(ev) = conn.poll_for_event()? {
            if let Event::KeyPress(_) = ev {
                // Ignore key auto-repeat while the shortcut is held down.
                if last_press.is_none_or(|t: std::time::Instant| t.elapsed() > Duration::from_millis(500)) {
                    shared.push_command(Command::TogglePause);
                }
                last_press = Some(std::time::Instant::now());
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_hotkeys() {
        assert_eq!(super::parse("<Ctrl><Alt>m"), Some((4 | 8, 'm' as u32)));
        assert_eq!(super::parse("<Super>F9"), Some((64, 0xffc6)));
        assert_eq!(super::parse("Pause"), Some((0, 0xff13)));
        assert_eq!(super::parse("<Bogus>m"), None);
    }
}
