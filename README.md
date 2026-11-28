# AirMouse

Control the mouse pointer with your hands, using the laptop webcam. Rust + GTK4,
built for Linux Mint (Cinnamon) on X11. Everything runs locally; no images
leave the computer.

## Install / remove

```bash
./install.sh      # builds, installs to ~/.local, enables start-at-login, starts it now
./uninstall.sh    # stops it, disables start-at-login, removes files (keeps settings)
```

No root needed. AirMouse starts by itself every time you log in, including after
a reboot or shutdown, and restarts automatically if it ever crashes. "Exit
AirMouse" stops it until the next login. Start at login is a **systemd user service**
(`~/.config/systemd/user/airmouse.service`). Turn it on or off in
Settings → Startup & privacy, or with
`systemctl --user enable|disable airmouse.service`.

## Using it

Hold a hand up in front of the camera, anywhere in view. You don't need to
show all your fingers: AirMouse sees which fingers are up and reacts to that.

| Gesture (either hand)                               | Action                                       |
|-----------------------------------------------------|----------------------------------------------|
| Index finger out, move your hand                    | Moves the cursor (like a touchpad)           |
| Curl the index / make a fist                        | Cursor stops (reposition your hand)          |
| Point, then press your thumb in ("gun trigger")     | Left button: quick = click, twice = double click, hold + move = drag |
| Two fingers up (peace sign), move hand up/down      | Scroll                                       |
| Thumbs up, held briefly                             | Right click                                  |
| Thumb + index pinch                                 | Left click                                   |
| Thumb + middle pinch                                | Right click / context menu                   |
| Thumb + ring pinch (hold it and move to drag)       | Middle click                                 |
| Thumb + little pinch (hold = Forward)               | Back                                         |

The thumb press only counts after your thumb was out a moment before. A thumb
that simply rests folded while you point never clicks. Pinches are ignored
for fingers curled into the palm, so making a fist never clicks.

**Click sounds**: a soft click plays when a button goes down and comes up.
Mute it in Settings → General (with volume and a Test button), or with
`airmouse --mute` / `--unmute`.

Every gesture can be remapped per hand in Settings → Gestures.

**Pause / resume** (stops all mouse output, releases any held button):
- `Ctrl+Alt+M` from anywhere. This works even if hand tracking fails.
- Click the centre of a floating circle.
- `airmouse --toggle` (handy for a desktop keyboard shortcut).

**Floating circles**: one per detected hand, labelled **L**/**R**, with three buttons:
- ✋ **hand**: shows a guide to what each finger does for that hand. Click the guide to close it.
- ▶/‖ **middle**: resume or pause.
- ⚙ **gear**: opens Settings.

Drag a circle from anywhere to place it; a short tap on a button clicks it. Positions are remembered.
- Green ring: this hand moves the pointer. Grey: the hand only clicks. Amber: uncertain tracking.
- Blue ring: dragging or scrolling.
- The panel next to a circle shows the hand skeleton, with the active fingers in green.
- With no hand visible, one dim circle stays on screen so you can always resume.

**Two hands**: both are tracked at the same time, and both can click, scroll and
drag at the cursor. One hand moves the pointer. With the default "automatic"
policy, the pointer moves to whichever hand you move while the other stays
still. So you can point with one hand and click with the other. A fixed
left- or right-hand pointer is also available.

**Smooth pointing and clicking**: by default the pointer works like a touchpad.
Moving your hand moves the cursor from where it is, slow movement is precise,
and fast movement travels far. It works wherever your hand is in the camera
view. Curl your index (or make a fist) to "lift" and reposition. The cursor
follows a blend of your index knuckle and fingertip, and holds still while a
click gesture closes. Settings → Pointer can switch to screen-mapped mode
(hand position = screen position; calibrate first) and to fingertip or
knuckle-only tracking.

**Calibrate** (only for screen-mapped mode; Settings → Pointer → Recalibrate, or `airmouse --calibrate`):
point at each screen corner where it feels comfortable and hold still for about
a second. No clicking is needed, and Esc cancels.

## Command line

```
airmouse                 start (or open Settings if already running)
airmouse --settings | --calibrate | --toggle | --pause | --resume | --quit | --status
airmouse --restart-camera | --list-cameras
airmouse --install-service [EXE] | --uninstall-service
airmouse --bench [SECS]  headless camera+tracking benchmark, no mouse output
```

Logs: `journalctl --user -u airmouse -f`. Settings: `~/.config/airmouse/config.toml`.

## Tips and limitations

- **Light matters most.** In a dark room the webcam image is mostly noise, and
  hands, especially in dark corners of the view, are missed. A lamp lighting
  your hands from the front helps more than any setting. AirMouse already
  denoises frames before detection, and in the dark lets the webcam expose
  longer (Settings → Camera → Dim-light exposure). Software brightening is
  available there too, but is off by default because it amplifies noise.
  Settings → Camera shows a lighting indicator and a live preview.
- **CPU speed matters.** On power-saver, a busy laptop spends 50–100 ms per
  frame. Switch to the Balanced profile (`powerprofilesctl set balanced`) for
  noticeably smoother tracking. Settings → Status shows live frame rate and latency.
- The hand model handles the rotations and angles it was trained on. Extreme
  occlusion, a hand partly outside the frame, gloves, motion blur, or a camera
  looking from an unusual angle reduce accuracy.
- Tracking confidence is low? Clicks are suppressed rather than guessed.
- Left/right labelling combines hand shape (which way the thumb sits relative
  to the palm), position in the mirrored view, and the model's own guess.
  Whenever both hands are in view, AirMouse learns whether you show the camera
  your palms or the backs of your hands, and saves that. Labels settle in the
  first few frames, then stick (briefly crossing hands does not swap them). If
  it is still backwards, use Settings → Pointer → Swap left/right detection.
- **Wayland**: global pointer injection, window placement and keep-above are
  restricted there. Use an X11 session ("Cinnamon", not "Cinnamon on Wayland").
  Settings → Status shows what the current session supports.
- On a crash or `systemctl --user stop`, AirMouse releases any held mouse button.
  It is never left in a drag.

## For developers

```
src/
  main.rs        CLI, single instance, thread start-up, panic-safe button release
  config.rs      versioned TOML config, defaults, migration, conflict checks
  shared.rs      engine <-> UI state (latest-frame slot, snapshot, commands)
  camera.rs      V4L2 YUYV capture thread -> mirrored RGB, latest frame only
  vision.rs      palm detector (async thread) + 21-landmark model via ONNX Runtime
  gesture.rs     per-hand pinch / thumb-tuck state machines with hysteresis
  controller.rs  hand identity, pointer ownership, mapping, smoothing, actions
  filter.rs      One Euro / EMA filters
  input.rs       MouseBackend trait, X11 XTest backend, 125 Hz interpolating input thread
  engine.rs      processing loop and timings
  app.rs         GTK application, command handling
  overlay.rs     floating circles + skeleton (override-redirect X11 windows)
  settings.rs    GTK4 settings window
  calibration.rs dwell-based corner calibration
  hotkey.rs      global X11 pause hotkey
  ipc.rs         $XDG_RUNTIME_DIR/airmouse.sock command socket
  autostart.rs   systemd user service
```

- **Models**: `models/` holds MediaPipe palm detection and hand landmark models,
  converted to ONNX by OpenCV Zoo (Apache-2.0):
  `opencv/palm_detection_mediapipe` and `opencv/handpose_estimation_mediapipe`
  on Hugging Face. They are loaded at runtime and can be swapped independently.
- **ONNX Runtime**: `third_party/onnxruntime/lib` holds `libonnxruntime.so`
  1.32 (MIT), taken from the official `onnxruntime` PyPI wheel. It is loaded
  dynamically through the `ort` crate.
- **GTK4 dev files**: the machine has the GTK4 runtime but not `libgtk-4-dev`.
  `packaging/sysroot` and `.cargo/config.toml` provide pkg-config shims that
  link against the runtime `.so`. If you install `libgtk-4-dev`, delete the
  `[env]` section in `.cargo/config.toml`.
- **Tests**: `cargo test` covers the gesture state machines and hotkey parsing.
  `airmouse --test-image file.ppm` runs the tracker on a still image.
  `AIRMOUSE_FAKE_FRAME=file.ppm airmouse --bench` replays that image as the camera.
# airmouse
