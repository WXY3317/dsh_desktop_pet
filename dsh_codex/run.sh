#!/usr/bin/env bash
# Ubuntu 22.04 / Linux launcher for dsh_codex desktop pet (with DSH Agent SDK).
# Usage:
#   ./run.sh          # create/update .venv if needed and launch in foreground
#   ./run.sh --bg     # launch detached in background (logs to ~/.cache/dsh_codex/pet.log)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"

export PYTHONUTF8=1
export PYTHONIOENCODING=utf-8
unset QT_PLUGIN_PATH QT_QPA_PLATFORM_PLUGIN_PATH

BACKGROUND=0
if [ "${1:-}" = "--bg" ]; then
  BACKGROUND=1
  shift
fi

find_python() {
  local cand
  for cand in python3 python3.12 python3.11 python3.10; do
    if command -v "$cand" >/dev/null 2>&1; then
      if "$cand" -c 'import sys; raise SystemExit(0 if sys.version_info >= (3, 10) else 1)' 2>/dev/null; then
        echo "$cand"
        return 0
      fi
    fi
  done
  return 1
}

VENV="$ROOT/.venv"
PY="$VENV/bin/python"
REQ="$ROOT/requirements.txt"
STAMP="$VENV/.deps-ok"
HASHFILE="$VENV/.deps-hash"

# Warn early if Ubuntu is missing libxcb-cursor0 (required by Qt6 xcb).
# Note: avoid `grep -q` under `set -o pipefail` because early close sends SIGPIPE to ldconfig.
if command -v ldconfig >/dev/null 2>&1; then
  if ! ldconfig -p 2>/dev/null | grep 'libxcb-cursor\.so\.0' >/dev/null; then
    echo "[WARN] libxcb-cursor0 not found; Qt xcb plugin may fail on Ubuntu." >&2
    echo "       Run ./setup_ubuntu22.sh first to install required system libraries." >&2
  fi
fi

if [ ! -x "$PY" ]; then
  SYS_PY="$(find_python || true)"
  if [ -z "$SYS_PY" ]; then
    echo "Python 3.10+ was not found. On Ubuntu 22.04 run: ./setup_ubuntu22.sh" >&2
    exit 1
  fi
  echo "First launch: creating .venv with $SYS_PY ..."
  if ! "$SYS_PY" -m venv "$VENV"; then
    echo "Failed to create .venv. On Ubuntu 22.04 run: sudo apt install -y python3-venv" >&2
    exit 1
  fi
fi

REQ_HASH=""
if command -v sha256sum >/dev/null 2>&1; then
  REQ_HASH="$(sha256sum "$REQ" | awk '{print $1}')"
fi
OLD_HASH=""
if [ -f "$HASHFILE" ]; then
  OLD_HASH="$(cat "$HASHFILE" 2>/dev/null || true)"
fi

NEED_INSTALL=0
if [ ! -f "$STAMP" ]; then
  NEED_INSTALL=1
elif ! compgen -G "$VENV/lib/python*/site-packages/deepseek_harness" >/dev/null 2>&1; then
  NEED_INSTALL=1
elif [ -n "$REQ_HASH" ] && [ "$REQ_HASH" != "$OLD_HASH" ]; then
  NEED_INSTALL=1
fi

if [ "$NEED_INSTALL" -eq 1 ]; then
  echo "Installing desktop-pet and DSH Agent dependencies. This can take several minutes..."
  "$PY" -m pip install --upgrade pip
  "$PY" -m pip install -r "$REQ"
  printf 'ok\n' > "$STAMP"
  if [ -n "$REQ_HASH" ]; then
    printf '%s\n' "$REQ_HASH" > "$HASHFILE"
  fi
fi

# On Ubuntu 22.04/24.04 GNOME Wayland or WSLg, prefer XWayland (xcb) when DISPLAY is present so
# frameless transparent overlay positioning, cursor polling, and click-through work.
if [ -z "${QT_QPA_PLATFORM:-}" ] && [ -n "${WAYLAND_DISPLAY:-}" ] && [ -n "${DISPLAY:-}" ]; then
  export QT_QPA_PLATFORM=xcb
fi

# Silence harmless PipeWire client.conf probe warnings on WSLg / PulseAudio-only environments.
if [ ! -f /usr/share/pipewire/client.conf ]; then
  export PIPEWIRE_DEBUG="${PIPEWIRE_DEBUG:-0}"
fi
export QT_LOGGING_RULES="${QT_LOGGING_RULES:-qt.multimedia.ffmpeg=false}"

if [ "$BACKGROUND" -eq 1 ]; then
  LOG_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/dsh_codex"
  mkdir -p "$LOG_DIR"
  LOG_FILE="$LOG_DIR/pet.log"
  nohup "$PY" "$ROOT/launch.py" "$@" >"$LOG_FILE" 2>&1 </dev/null &
  echo "Started dsh_codex in background (PID=$!, log=$LOG_FILE)"
  exit 0
fi

exec "$PY" "$ROOT/launch.py" "$@"
