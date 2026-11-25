#!/bin/sh
# Optional: run once on your cloud VM (the app can also do this from its Terminal tab).
set -e
if command -v apt-get >/dev/null; then
  sudo apt-get update
  sudo apt-get install -y xfce4 xfce4-goodies tigervnc-standalone-server dbus-x11
elif command -v dnf >/dev/null; then
  sudo dnf install -y @xfce-desktop-environment tigervnc-server
else
  echo "Install XFCE and TigerVNC with your package manager."; exit 1
fi
echo "Done. Open SkyDesk > Desktop tab > Start."
