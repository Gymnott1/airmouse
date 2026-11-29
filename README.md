# AirMouse

**Control your mouse with your hands, using only your webcam.** No mouse, no
touchpad, no special hardware. Point to move the cursor, press your thumb to
click, raise two fingers to scroll.

AirMouse is a small native Linux app (Rust + GTK 4) for X11 desktops such as
Linux Mint Cinnamon. Hand tracking runs entirely on your computer: no image
ever leaves it.

![AirMouse floating circles and gesture guide on the desktop](docs/images/overlay.png)

*One floating circle per hand. The panel beside each circle shows what the camera
sees; the hand button opens a guide to what each finger does.*

## Features

- **Either hand, or both at once.** Point with one hand and click with the other.
- **Natural gestures.** It reacts to which fingers are up, so you don't need to
  show your whole hand. Point to move, thumb press to click and drag, two
  fingers to scroll, thumbs up for right click, plus pinch gestures.
- **Steady cursor.** Touchpad-style movement, a palm-centred pointer, and a
  hold-still lock make the cursor stay put while you click.
- **Click sounds** (optional, with volume and mute).
- **Floating circles** you can drag anywhere, with play/pause, a gesture
  guide and settings.
- **Starts with your computer** and restarts itself if it ever crashes.
- **Safe.** It never leaves a mouse button held down, even if it crashes or
  loses your hand. `Ctrl+Alt+M` pauses it at any time.
- **Configurable.** Every gesture can be remapped per hand.

## Requirements

- Linux with an **X11** session (Linux Mint Cinnamon, Ubuntu on Xorg, Xfce,
  MATE, ...). Wayland is not supported.
- A webcam.
- A 64-bit Intel/AMD or ARM CPU. Any laptop from the last ~8 years works.
- A reasonably lit room. See [Tips](#tips-for-the-best-tracking).

## Install

AirMouse installs for your user only; the build itself needs no root. Building
takes a few minutes the first time.

**1. Install the build tools** (Debian, Ubuntu, Linux Mint):

```bash
sudo apt install build-essential pkg-config libgtk-4-dev libx11-dev libclang-dev python3 pulseaudio-utils git
```

**2. Install Rust**, if you don't have it, from [rustup.rs](https://rustup.rs):

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

Then open a new terminal.

**3. Download and install AirMouse:**

```bash
git clone https://github.com/Gymnott1/airmouse.git
cd airmouse
./install.sh
```

`install.sh` does the following:

- downloads the hand-tracking models and ONNX Runtime (about 36 MB; each file
  is checked against a known SHA-256);
- builds AirMouse and installs it to `~/.local`;
- adds AirMouse to the applications menu;
- turns on start-at-login and starts AirMouse right away.

To update, run `git pull && ./install.sh`. To remove:

```bash
./uninstall.sh    # stops it, turns off start-at-login, removes the files (keeps your settings)
```

## How to use it

Hold a hand up in front of the camera, anywhere in view.

![Gesture cheat sheet](docs/images/gestures.png)

| Hand shape (either hand)                         | What it does                                                  |
|--------------------------------------------------|---------------------------------------------------------------|
| Index finger out, move your hand                 | Moves the cursor, like a touchpad                             |
| Curl the index, or make a fist                   | Cursor stops, so you can reposition your hand ("lift the mouse") |
| Point, then press your thumb in ("gun trigger")  | Left button: quick = click, twice = double click, hold and move = drag |
| Two fingers up (peace sign), move up or down     | Scroll                                                        |
| Thumbs up, held briefly                          | Right click                                                   |
| Pinch thumb + index                              | Left click                                                    |
| Pinch thumb + middle                             | Right click / context menu                                    |
| Pinch thumb + ring (hold it and move to drag)    | Middle click                                                  |
| Pinch thumb + little (hold = Forward)            | Back                                                          |

Some built-in protections stop accidental clicks:

- A fist never clicks.
- A thumb that simply rests folded while you point never clicks. The thumb
  press only counts if your thumb was out a moment before.
- Pinches with a finger curled into the palm are ignored.

### Pointing and clicking precisely

- **Move your whole hand**, not just a finger. By default the cursor follows
  the centre of your palm, so pressing your thumb or pinching doesn't move it.
- **Pause before you click.** When your hand rests for a moment, the cursor
  locks in place, so small tremors and camera noise can't shake it. Move
  again and it follows at once.
- **Slow is precise, fast travels far.** Slow movements move the cursor a
  little, quick ones cross the screen.
- **Clicks land where you aimed.** The cursor freezes while a click gesture
  forms. The click is placed where the cursor was a fraction of a second
  earlier, before your hand started to move for the click.

If the cursor still shakes for you, raise **Settings → Pointer → Hold-still
lock** or **Smoothing**, and add more light (see Tips).

### The floating circles

![Gesture guide](docs/images/guide.png)

Each detected hand gets a circle, labelled **L** or **R**, with three buttons:

- **Hand button**: opens the guide above, showing what each finger does for
  that hand. Click the guide to close it.
- **Middle button**: pause or resume.
- **Gear button**: opens Settings.

Drag a circle from anywhere on it to move it; a short tap clicks a button.
Positions are remembered. The ring colour shows the hand's role:

| Ring | Meaning |
|---|---|
| Green | This hand moves the pointer |
| Grey | This hand only clicks |
| Amber | Tracking is uncertain, so clicks are held back |
| Blue | Dragging or scrolling |

With no hand visible, one dim circle stays on screen so you can always resume.

### Two hands

Both hands are tracked at the same time, and both can click, scroll and drag.
One of them moves the pointer: by default, whichever hand you move while the
other stays still. So you can point with one hand and click with the other.
You can also fix the pointer to the left or right hand in Settings.

### Pause, sounds and shortcuts

- **Pause / resume**: press `Ctrl+Alt+M` anywhere, click the middle of a
  circle, or run `airmouse --toggle`. While paused, no mouse output happens
  and any held button is released.
- **Click sounds**: a soft click when a button goes down and comes up. Mute it
  or set the volume in Settings → General, or run `airmouse --mute` /
  `airmouse --unmute`.
- **Settings**: the gear button, the AirMouse entry in the applications menu,
  or `airmouse --settings`.

## Settings

| | |
|---|---|
| ![General settings](docs/images/settings-general.png) | ![Pointer settings](docs/images/settings-pointer.png) |
| **General**: display, click sounds, pause shortcut | **Pointer**: movement style, smoothing, hold-still lock |

![Gesture mapping](docs/images/settings-gestures.png)

**Gestures**: choose what each gesture does, separately for each hand. Tap and
hold can trigger different actions. The page also shows a live readout of which
fingers AirMouse sees as up, which is handy for checking what it detects.

Other pages:

- **Camera**: pick the camera and see a live preview with a lighting
  indicator.
- **Scroll**: speed and direction.
- **Appearance**: circle size and transparency.
- **Startup & privacy**: start at login, and turn the camera off while paused.
- **Status**: live frame rate and latency.

Settings are saved in `~/.config/airmouse/config.toml`.

**Screen-mapped mode** (Settings → Pointer): hand position equals screen
position, like a pointer on a big screen. Run **Calibrate** first (Settings →
Pointer, or `airmouse --calibrate`): point at each screen corner and hold
still for about a second. Esc cancels.

## Tips for the best tracking

- **Light matters most.** In a dark room the webcam image is mostly noise and
  hands get missed, especially in dark corners of the view. A lamp lighting
  your hands from the front helps more than any setting. In the dark, AirMouse
  lets the webcam expose longer (Settings → Camera → Dim-light exposure).
- **Keep your hand inside the picture**, about 40–80 cm from the camera, palm
  or back of the hand towards it.
- **CPU speed matters.** On a power-saver profile a busy laptop tracks slowly.
  `powerprofilesctl set balanced` gives noticeably smoother tracking.
  Settings → Status shows the live frame rate.
- **Left and right swapped?** Labels settle within a second and learn whether
  you show your palms or the backs of your hands. If they are still backwards,
  use Settings → Pointer → Swap left/right detection.
- When tracking confidence is low, clicks are held back rather than guessed.

## Command line

```
airmouse                  start (or open Settings if it is already running)
airmouse --settings       open Settings
airmouse --toggle         pause / resume (also --pause, --resume)
airmouse --mute           turn click sounds off (--unmute turns them on)
airmouse --calibrate      calibrate screen-mapped mode
airmouse --status         show whether it is running, hands seen, frame rate
airmouse --quit           stop until the next login
airmouse --restart-camera | --list-cameras
airmouse --install-service [EXE] | --uninstall-service
airmouse --bench [SECS]   headless camera + tracking benchmark, no mouse output
```

You can bind any of these to keyboard shortcuts in your desktop's settings.

Start-at-login is a systemd user service. To manage it yourself:
`systemctl --user enable|disable|restart airmouse.service`.

To see the logs: `journalctl --user -u airmouse -f`.

## Privacy

- Camera frames are processed in memory, on your computer, and are never
  saved or sent anywhere. AirMouse makes no network connections.
  `install.sh` uses the network only to download the models and ONNX Runtime.
- The camera light is on while AirMouse is tracking. It can switch the camera
  off while paused (Settings → Startup & privacy).

## Troubleshooting

| Problem | Try |
|---|---|
| Nothing happens | Run `airmouse --status`. If it says `paused`, press `Ctrl+Alt+M`. |
| Hands are not detected | Add light in front of you. Make sure no other app is using the camera. Check Settings → Camera. |
| The cursor shakes | Raise Settings → Pointer → Hold-still lock (try 1.0–1.5) or Smoothing. |
| Accidental clicks | Lower the gesture's sensitivity in Settings → Gestures, or turn the gesture off. |
| Wrong camera | Settings → Camera, or `airmouse --list-cameras`. |
| Cursor doesn't move in a Wayland session | Log in with the X11 / Xorg session instead. |

## How it works

```mermaid
flowchart LR
    A[Webcam<br/>V4L2] --> B[Palm detector<br/>finds hands]
    B --> C[Hand landmark model<br/>21 points per hand]
    C --> D[Gesture engine<br/>which fingers are up,<br/>pinches, thumb press]
    D --> E[Controller<br/>pointer, clicks,<br/>drag, scroll]
    E --> F[X11 XTest<br/>mouse events]
    C --> G[Floating circles<br/>and Settings UI]
```

1. Frames come from the webcam through V4L2 and are mirrored, like a selfie.
2. MediaPipe's palm detector finds hands, and the hand landmark model places
   21 points on each hand. Both models run through ONNX Runtime on the CPU,
   with two hands processed in parallel.
3. The gesture engine works out which fingers are up, how close the thumb is
   to each fingertip, and whether the thumb pressed in. It measures these in
   3-D, scaled to your hand's size, with hysteresis so states don't flicker.
4. The controller turns this into pointer movement and button events.
   - Pointer movement goes through a One Euro filter, a hold-still lock and
     speed-dependent gain.
   - It sends the events to X11 through the XTest extension, smoothed at
     125 Hz between camera frames.

## For developers

```
src/
  main.rs        CLI, single instance, thread start-up, panic-safe button release
  config.rs      versioned TOML config, defaults, migration
  shared.rs      engine <-> UI state (latest-frame slot, snapshot, commands)
  camera.rs      V4L2 capture thread -> mirrored RGB, auto exposure for dim rooms
  vision.rs      palm detector (async) + landmark models via ONNX Runtime, tracker
  gesture.rs     finger states, pinches, thumb press, poses (state machines)
  controller.rs  left/right identity, pointer ownership, smoothing, hold-still lock, actions
  filter.rs      One Euro / EMA filters
  input.rs       X11 XTest backend, 125 Hz interpolating input thread, click rewind
  sound.rs       synthesised click sounds through a pacat stream
  enhance.rs     optional low-light / colour correction
  engine.rs      processing loop and timings
  app.rs         GTK application, command handling
  overlay.rs     floating circles, skeleton panel, gesture guide (X11 override-redirect)
  settings.rs    GTK 4 settings window
  calibration.rs dwell-based corner calibration
  hotkey.rs      global X11 pause hotkey
  ipc.rs         $XDG_RUNTIME_DIR/airmouse.sock command socket
  autostart.rs   systemd user service
scripts/fetch-deps.py   downloads models + ONNX Runtime (SHA-256 checked)
```

- **Build and test.** Run `python3 scripts/fetch-deps.py` once, then use
  `cargo build --release` and `cargo test`. The tests cover the gesture state
  machines and hotkey parsing.
- **Try without a camera.** `airmouse --test-image file.ppm` runs the tracker
  on a still image. `AIRMOUSE_FAKE_FRAME=file.ppm airmouse` replays an image as
  the camera.
- **Data lookup.** Models and `libonnxruntime.so` are looked up in this order:
  1. `$AIRMOUSE_DATA_DIR`
  2. `<prefix>/share/airmouse`, next to the binary
  3. `~/.local/share/airmouse`
  4. the source tree
- **No `libgtk-4-dev`?** If you can't install it, you can point `pkg-config`
  at the runtime libraries with a local `.cargo/config.toml` `[env]` override.
  That file is git-ignored.

Contributions are welcome: issues, gesture ideas, and support for more desktops.

## Credits and license

- Hand tracking models: [MediaPipe](https://github.com/google-ai-edge/mediapipe)
  palm detection and hand landmarks, in the ONNX versions from the
  [OpenCV Model Zoo](https://github.com/opencv/opencv_zoo) (Apache-2.0).
- Inference: [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT),
  used through the [`ort`](https://github.com/pykeio/ort) crate.
- UI: [GTK 4](https://gtk.org) through [gtk4-rs](https://gtk-rs.org).

AirMouse is dual-licensed under either the [MIT](LICENSE-MIT) or the
[Apache-2.0](LICENSE-APACHE) license, at your option. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the downloaded components.
