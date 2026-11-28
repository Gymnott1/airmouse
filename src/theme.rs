//! Theme-aware palette for the overlays.

use crate::config::{parse_colour, Config, ThemeChoice};

pub type Rgba = (f64, f64, f64, f64);

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub bg: Rgba,
    pub fg: Rgba,
    pub accent: Rgba,
    pub active: Rgba,
    pub inactive: Rgba,
    pub warning: Rgba,
    pub muted: Rgba,
    pub opacity: f64,
}

pub fn system_prefers_dark() -> bool {
    let Some(s) = gtk::Settings::default() else { return false };
    if s.is_gtk_application_prefer_dark_theme() {
        return true;
    }
    s.gtk_theme_name()
        .map(|n| n.to_ascii_lowercase().contains("dark"))
        .unwrap_or(false)
}

pub fn palette(cfg: &Config) -> Palette {
    let a = &cfg.appearance;
    let dark = match a.theme {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::System => system_prefers_dark(),
    };
    let (bg, fg) = if dark {
        ((0.14, 0.14, 0.15, 1.0), (0.93, 0.93, 0.93, 1.0))
    } else {
        ((0.97, 0.97, 0.97, 1.0), (0.13, 0.13, 0.15, 1.0))
    };
    let inactive = parse_colour(&a.inactive_colour).unwrap_or((fg.0, fg.1, fg.2, 0.75));
    Palette {
        bg,
        fg,
        accent: parse_colour(&a.accent_colour).unwrap_or((0.21, 0.52, 0.89, 1.0)),
        active: parse_colour(&a.active_colour).unwrap_or((0.2, 0.82, 0.48, 1.0)),
        inactive,
        warning: parse_colour(&a.warning_colour).unwrap_or((0.96, 0.65, 0.14, 1.0)),
        muted: if dark { (0.5, 0.5, 0.52, 1.0) } else { (0.55, 0.55, 0.57, 1.0) },
        opacity: a.opacity as f64,
    }
}
