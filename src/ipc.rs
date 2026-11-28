//! Single-instance guard and command socket ($XDG_RUNTIME_DIR/airmouse.sock).
//!
//! A second `airmouse` invocation forwards its command (toggle, settings, quit...)
//! to the running instance and exits, so desktop keyboard shortcuts can drive it.

use crate::shared::{Command, Shared};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("airmouse.sock")
}

pub fn parse_command(s: &str) -> Option<Command> {
    Some(match s.trim() {
        "toggle" => Command::TogglePause,
        "pause" => Command::Pause,
        "resume" | "play" => Command::Resume,
        "settings" | "show" => Command::ShowSettings,
        "calibrate" => Command::Calibrate,
        "restart-camera" => Command::RestartCamera,
        "toggle-sound" => Command::ToggleSound,
        "mute" => Command::SetSound(false),
        "unmute" => Command::SetSound(true),
        "quit" | "exit" => Command::Quit,
        _ => return None,
    })
}

/// Try to send `cmd` to a running instance. Returns the reply if one is running.
pub fn send_to_running(cmd: &str) -> Option<String> {
    let mut s = UnixStream::connect(socket_path()).ok()?;
    writeln!(s, "{cmd}").ok()?;
    let mut reply = String::new();
    BufReader::new(s).read_line(&mut reply).ok()?;
    Some(reply.trim().to_string())
}

/// Bind the socket (we are the primary instance) and serve commands.
pub fn serve(shared: Arc<Shared>) -> anyhow::Result<()> {
    let path = socket_path();
    if path.exists() {
        // Stale socket from a crashed instance (we already know nobody answered).
        let _ = std::fs::remove_file(&path);
    }
    let listener = UnixListener::bind(&path)?;
    std::thread::Builder::new().name("ipc".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut line = String::new();
            let mut r = BufReader::new(&stream);
            if r.read_line(&mut line).is_err() {
                continue;
            }
            let mut w = &stream;
            let line = line.trim();
            if line == "status" {
                let s = shared.snapshot.lock().clone();
                let _ = writeln!(
                    w,
                    "{} hands={} camera={:?} fps={:.1} latency={:.0}ms",
                    if s.paused { "paused" } else { "active" },
                    s.hands.len(),
                    s.camera,
                    s.timings.process_fps,
                    s.timings.latency_ms
                );
            } else if let Some(c) = parse_command(line) {
                shared.push_command(c);
                let _ = writeln!(w, "ok");
            } else {
                let _ = writeln!(w, "unknown command");
            }
        }
    })?;
    Ok(())
}

pub fn cleanup() {
    let _ = std::fs::remove_file(socket_path());
}
