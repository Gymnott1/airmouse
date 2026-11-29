//! Start-at-login via a systemd *user* service (the single source of truth).
//!
//! A user service runs inside the graphical session with the user's own
//! permissions (camera, display, session bus) and restarts on crashes. It is
//! deliberately not a system service: those start before login and have no display.

use anyhow::{Context, Result};
use std::path::PathBuf;
use std::process::Command;

pub const UNIT: &str = "airmouse.service";

pub fn unit_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("~/.config"))
        .join("systemd/user")
        .join(UNIT)
}

pub fn unit_text(exe: &str) -> String {
    format!(
        "[Unit]
Description=AirMouse gesture controller
Documentation=file://{readme}
After=graphical-session.target
PartOf=graphical-session.target
StartLimitIntervalSec=0

[Service]
Type=simple
ExecStart={exe}
# Exit code 0 (Quit) stays stopped; crashes and a missing display retry.
Restart=on-failure
RestartSec=3
Environment=RUST_LOG=airmouse=info

[Install]
WantedBy=default.target
",
        readme = readme_for(exe),
    )
}

/// The README installed next to the binary (`<prefix>/share/airmouse/README.md`).
fn readme_for(exe: &str) -> String {
    std::path::Path::new(exe)
        .parent()
        .and_then(|bin| bin.parent())
        .map(|prefix| prefix.join("share/airmouse/README.md").to_string_lossy().to_string())
        .unwrap_or_default()
}

fn systemctl(args: &[&str]) -> Result<String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .context("running systemctl --user")?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn is_enabled() -> bool {
    systemctl(&["is-enabled", UNIT]).map(|s| s == "enabled").unwrap_or(false)
}

/// Write the unit file pointing at `exe` (defaults to the running binary).
pub fn install_unit(exe: Option<&str>) -> Result<PathBuf> {
    let exe = match exe {
        Some(e) => e.to_string(),
        None => std::env::current_exe()?.to_string_lossy().to_string(),
    };
    let path = unit_path();
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, unit_text(&exe))?;
    systemctl(&["daemon-reload"])?;
    Ok(path)
}

pub fn set_enabled(on: bool) -> Result<()> {
    if on {
        if !unit_path().exists() {
            install_unit(None)?;
        }
        let out = Command::new("systemctl").args(["--user", "enable", UNIT]).output()?;
        anyhow::ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    } else {
        let out = Command::new("systemctl").args(["--user", "disable", UNIT]).output()?;
        anyhow::ensure!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }
    Ok(())
}
