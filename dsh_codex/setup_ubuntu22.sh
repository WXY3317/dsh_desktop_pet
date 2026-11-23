#!/usr/bin/env bash
# Ubuntu 22.04 LTS system dependency installer for dsh_codex desktop pet.
# Usage:
#   ./setup_ubuntu22.sh            # install apt deps & mark scripts executable
#   ./setup_ubuntu22.sh --desktop  # also install desktop app launcher entry
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

APT_PACKAGES=(
  python3
  python3-venv
  python3-pip
  libxcb-cursor0
  libxcb-xinerama0
  libxcb-icccm4
  libxcb-image0
  libxcb-keysyms1
  libxcb-randr0
  libxcb-render-util0
  libxcb-shape0
  libxkbcommon-x11-0
  libegl1
  libgl1
  libdbus-1-3
  libglib2.0-0
  libfontconfig1
  libasound2
  libpulse0
  x11-utils
)

echo "=== Installing Ubuntu 22.04 system dependencies for dsh_codex ==="
if command -v apt-get >/dev/null 2>&1; then
  if [ "$(id -u)" -eq 0 ]; then
    apt-get update
    apt-get install -y "${APT_PACKAGES[@]}"
  else
    sudo apt-get update
    sudo apt-get install -y "${APT_PACKAGES[@]}"
  fi
else
  echo "apt-get not found. Please install Qt6 xcb / OpenGL / python3-venv libraries manually."
fi

chmod +x "$ROOT/run.sh" "$ROOT/setup_ubuntu22.sh" "$ROOT/tools/integrate.py" || true

if [ "${1:-}" = "--desktop" ]; then
  APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
  mkdir -p "$APP_DIR"
  DESKTOP_FILE="$APP_DIR/dsh-codex-pet.desktop"
  cat > "$DESKTOP_FILE" <<EOF
[Desktop Entry]
Type=Application
Name=DSH Codex Desktop Pet
Comment=Desktop pet with CrossPet AI follow and DSH Agent chat
Exec=/usr/bin/env bash -lc 'cd "$ROOT" && exec ./run.sh'
Path=$ROOT
Terminal=false
Categories=Utility;
EOF
  echo "Installed desktop entry: $DESKTOP_FILE"
fi

echo ""
echo "=== Ubuntu 22.04 setup complete ==="
echo "Start desktop pet: ./run.sh"
echo "Start in background: ./run.sh --bg"
