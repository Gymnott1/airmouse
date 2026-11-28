#!/usr/bin/env bash
# Build and install AirMouse for the current user (no root needed), enable it
# at login (systemd user service) and start it now.
set -euo pipefail
cd "$(dirname "$0")"
PREFIX="${PREFIX:-$HOME/.local}"
DATA="$PREFIX/share/airmouse"

echo "==> building (release)"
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
echo "AirMouse is running. Pause/resume any time with Ctrl+Alt+M."
echo "Settings: 'airmouse --settings' or the AirMouse launcher in the menu."
