#!/usr/bin/env bash
# Build and install AirMouse for the current user (no root needed), enable it
# at login (systemd user service) and start it now.
set -euo pipefail
cd "$(dirname "$0")"
PREFIX="${PREFIX:-$HOME/.local}"
DATA="$PREFIX/share/airmouse"

die() { echo "error: $*" >&2; exit 1; }
warn() { echo "warning: $*" >&2; }
APT="sudo apt install build-essential pkg-config libgtk-4-dev libx11-dev libclang-dev python3 pulseaudio-utils"

echo "==> checking requirements"
command -v cargo >/dev/null || die "Rust is not installed. Install it from https://rustup.rs, open a new terminal, and run ./install.sh again."
command -v python3 >/dev/null || die "python3 is missing. Install the build requirements with:
  $APT"
# A local .cargo/config.toml may provide its own GTK shims; otherwise we need the -dev package.
if [ ! -f .cargo/config.toml ] && ! pkg-config --exists gtk4 2>/dev/null; then
  die "GTK 4 development files are missing. Install the build requirements with:
  $APT"
fi
command -v pacat >/dev/null || warn "'pacat' not found: click sounds will be silent (install pulseaudio-utils)."
command -v systemctl >/dev/null || die "systemd is required for start-at-login."
if [ "${XDG_SESSION_TYPE:-x11}" = "wayland" ]; then
  warn "you are in a Wayland session. AirMouse needs an X11 session (on the login screen choose the X11 / Xorg session)."
fi

echo "==> downloading models and ONNX Runtime (first time only, about 36 MB)"
python3 -I scripts/fetch-deps.py

echo "==> building (release, takes a few minutes the first time)"
cargo build --release

echo "==> installing to $PREFIX"
install -Dm755 target/release/airmouse "$PREFIX/bin/airmouse"
install -d "$DATA/models" "$DATA/lib"
install -m644 models/*.onnx "$DATA/models/"
for f in third_party/onnxruntime/lib/libonnxruntime*.so*; do
  [ -L "$f" ] && continue
  install -m755 "$f" "$DATA/lib/"
done
ln -sf "$(basename "$(ls "$DATA"/lib/libonnxruntime.so.1.* | head -1)")" "$DATA/lib/libonnxruntime.so"
install -m644 README.md "$DATA/README.md"
mkdir -p "$PREFIX/share/applications"
sed "s|@BIN@|$PREFIX/bin/airmouse|g" packaging/airmouse.desktop > "$PREFIX/share/applications/airmouse.desktop"

echo "==> enabling start at login"
"$PREFIX/bin/airmouse" --quit >/dev/null 2>&1 || true
"$PREFIX/bin/airmouse" --install-service "$PREFIX/bin/airmouse"
systemctl --user restart airmouse.service
sleep 2
systemctl --user --no-pager status airmouse.service | head -5 || true
echo
case ":$PATH:" in
  *":$PREFIX/bin:"*) ;;
  *) warn "$PREFIX/bin is not on your PATH yet; log out and back in, or run $PREFIX/bin/airmouse directly." ;;
esac
echo "AirMouse is running. Pause/resume any time with Ctrl+Alt+M."
echo "Settings: 'airmouse --settings' or the AirMouse launcher in the menu."
