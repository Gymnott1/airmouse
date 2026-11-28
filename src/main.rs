//! AirMouse: camera-based hand-gesture mouse controller for Linux (GTK4, X11).

mod app;
mod autostart;
mod calibration;
mod camera;
mod config;
mod controller;
mod engine;
mod enhance;
mod filter;
mod gesture;
mod hotkey;
mod input;
mod ipc;
mod overlay;
mod paths;
mod settings;
mod shared;
mod sound;
mod theme;
mod vision;
mod x11win;

use shared::Command;

const HELP: &str = "\
AirMouse — control the mouse pointer with your hands via the webcam.

USAGE:
  airmouse                     Start (or open Settings if already running)
  airmouse --toggle            Pause/resume the running instance
  airmouse --pause | --resume
  airmouse --settings          Open the Settings window
  airmouse --calibrate         Start corner calibration
  airmouse --mute | --unmute | --toggle-sound   click sounds
  airmouse --restart-camera
  airmouse --status            Print status of the running instance
  airmouse --quit              Stop the running instance (releases buttons)
  airmouse --install-service [EXE]   Install + enable the login service
  airmouse --uninstall-service       Disable the login service
  airmouse --list-cameras
  airmouse --bench [SECS]      Headless camera/tracking benchmark (no mouse output)

Default gestures (either hand): move your hand with the index finger out to
move the cursor (like a touchpad; curl the index or make a fist to stop);
point and press the thumb in = left button (quick = click, hold = drag);
two fingers up = scroll; thumbs up = right click. Pinches also work:
thumb+index = left click, thumb+middle = right click, thumb+ring = middle
click (hold = drag), thumb+little = back (hold = forward).
Emergency pause: Ctrl+Alt+M (configurable).";

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "airmouse=info".into()))
        .with_target(false)
        .init();
    std::process::exit(match real_main() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("airmouse: {e:#}");
            1
        }
    });
}

fn real_main() -> anyhow::Result<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let first = args.first().map(|s| s.as_str()).unwrap_or("");
    let mut initial = Vec::new();
    match first {
        "-h" | "--help" => {
            println!("{HELP}");
            return Ok(0);
        }
        "--bench" => {
            paths::bench(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10))?;
            return Ok(0);
        }
        "--test-image" => {
            paths::test_image(args.get(1).map(|s| s.as_str()).unwrap_or(""))?;
            return Ok(0);
        }
        "--list-cameras" => {
            for c in camera::list_cameras() {
                println!("{}  {}  sizes: {:?}", c.path, c.name, c.sizes);
            }
            return Ok(0);
        }
        "--install-service" => {
            let p = autostart::install_unit(args.get(1).map(|s| s.as_str()))?;
            autostart::set_enabled(true)?;
            println!("installed and enabled {}", p.display());
            return Ok(0);
        }
        "--uninstall-service" => {
            autostart::set_enabled(false)?;
            println!("disabled {}", autostart::UNIT);
            return Ok(0);
        }
        "" => {
            if ipc::send_to_running("settings").is_some() {
                println!("AirMouse is already running; opened Settings.");
                return Ok(0);
            }
        }
        flag if flag.starts_with("--") => {
            let cmd = &flag[2..];
            if cmd == "status" {
                match ipc::send_to_running("status") {
                    Some(r) => println!("{r}"),
                    None => {
                        println!("not running");
                        return Ok(1);
                    }
                }
                return Ok(0);
            }
            let Some(c) = ipc::parse_command(cmd) else {
                eprintln!("unknown option {flag}\n\n{HELP}");
                return Ok(2);
            };
            if let Some(r) = ipc::send_to_running(cmd) {
                println!("{r}");
                return Ok(0);
            }
            match c {
                Command::ShowSettings | Command::Calibrate | Command::Resume => initial.push(c),
                _ => {
                    println!("AirMouse is not running");
                    return Ok(1);
                }
            }
        }
        other => {
            eprintln!("unexpected argument {other:?}\n\n{HELP}");
            return Ok(2);
        }
    }
    start(initial)
}

fn start(initial: Vec<Command>) -> anyhow::Result<i32> {
    // Never leave a mouse button held, even on a crash.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        input::emergency_release();
        default_hook(info);
    }));

    // Fail fast (systemd will retry) if there is no X display yet.
    let backend = input::X11Backend::new().map_err(|e| anyhow::anyhow!("cannot use the X11 display for input: {e}"))?;

    let mut cfg = config::Config::load();
    if initial.contains(&Command::Resume) {
        cfg.general.start_paused = false;
    }
    let shared = shared::Shared::new(cfg);
    ipc::serve(shared.clone())?;

    let sound = sound::spawn(shared.clone());
    let (input, input_thread) = input::spawn(shared.clone(), Box::new(backend), Some(sound.clone()));
    camera::spawn(shared.clone());
    match paths::resolve() {
        Ok(p) => {
            engine::spawn(shared.clone(), input.clone(), p);
        }
        Err(e) => {
            tracing::error!("{e:#}");
            shared.update_snapshot(|s| s.error = Some(format!("{e:#}")));
        }
    }
    hotkey::spawn(shared.clone());
    tracing::info!(
        "AirMouse started ({}). Pause/resume: {}",
        if shared.is_paused() { "paused" } else { "active" },
        shared.config().general.pause_hotkey
    );

    let code = app::run(shared.clone(), input.clone(), sound, initial);

    shared.quit.store(true, std::sync::atomic::Ordering::SeqCst);
    input.send(input::InputCmd::ReleaseAll);
    input.send(input::InputCmd::Shutdown);
    let _ = input_thread.join();
    ipc::cleanup();
    Ok(code)
}
