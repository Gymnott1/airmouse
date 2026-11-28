#!/usr/bin/env bash
# Stop AirMouse, disable start at login and remove installed files.
# Your settings in ~/.config/airmouse are kept.
set -uo pipefail
PREFIX="${PREFIX:-$HOME/.local}"
systemctl --user disable --now airmouse.service 2>/dev/null
"$PREFIX/bin/airmouse" --quit 2>/dev/null
rm -f "$HOME/.config/systemd/user/airmouse.service" "$PREFIX/bin/airmouse" "$PREFIX/share/applications/airmouse.desktop"
rm -rf "$PREFIX/share/airmouse"
systemctl --user daemon-reload
echo "AirMouse removed (settings kept in ~/.config/airmouse)."
