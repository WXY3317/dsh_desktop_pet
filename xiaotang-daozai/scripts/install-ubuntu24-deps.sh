#!/usr/bin/env bash
# Ubuntu 24.04 LTS 原生桌面依赖安装脚本（非 WSL）
# 用法：
#   ./scripts/install-ubuntu24-deps.sh          # 安装编译与桌面运行依赖
#   ./scripts/install-ubuntu24-deps.sh --voice  # 额外创建语音通话 Python 虚拟环境
set -euo pipefail

INSTALL_VOICE=0
for arg in "$@"; do
  case "$arg" in
    --voice) INSTALL_VOICE=1 ;;
    -h|--help)
      echo "用法: $0 [--voice]"
      exit 0
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

echo "==> 检查系统版本..."
if [ -r /etc/os-release ]; then
  . /etc/os-release
  echo "    检测到: ${PRETTY_NAME:-Linux}"
fi

echo "==> 安装 Ubuntu 24.04 编译与桌面运行依赖..."
sudo apt-get update
sudo apt-get install -y \
  build-essential \
  pkg-config \
  libssl-dev \
  libdbus-1-dev \
  libx11-dev \
  libxext-dev \
  libxfixes-dev \
  libxrandr-dev \
  libxkbcommon-dev \
  libxcb1-dev \
  libxcb-render0-dev \
  libxcb-shape0-dev \
  libxcb-xfixes0-dev \
  libgl1-mesa-dev \
  libwayland-dev \
  libasound2-dev \
  ca-certificates \
  curl \
  unzip \
  zenity \
  xdg-utils \
  libnotify-bin \
  xclip \
  wl-clipboard \
  libcap2-bin \
  fonts-noto-cjk

# Ubuntu 24.04 GNOME 桌面自带 AppIndicator，确保扩展已装以显示系统托盘图标
if command -v gnome-shell >/dev/null 2>&1; then
  sudo apt-get install -y gnome-shell-extension-appindicator || true
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "==> 未检测到 Rust 工具链，正在安装 rustup (stable)..."
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
  export PATH="$HOME/.cargo/bin:$PATH"
fi

echo "    rustc: $(rustc --version)"
echo "    cargo: $(cargo --version)"

if [ "$INSTALL_VOICE" -eq 1 ]; then
  echo "==> 安装 Ubuntu 24.04 语音通话系统依赖与 Python 虚拟环境..."
  sudo apt-get install -y \
    python3 \
    python3-venv \
    python3-pip \
    portaudio19-dev \
    ffmpeg \
    espeak-ng

  if [ -w "$PROJECT_DIR" ]; then
    VENV_DIR="$PROJECT_DIR/.venv"
  else
    VENV_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/daozai/.venv"
    mkdir -p "$(dirname "$VENV_DIR")"
  fi
  if [ ! -d "$VENV_DIR" ]; then
    python3 -m venv "$VENV_DIR"
  fi
  "$VENV_DIR/bin/pip" install --upgrade pip
  "$VENV_DIR/bin/pip" install numpy sounddevice aiohttp edge-tts sherpa-onnx
  echo "    语音虚拟环境已就绪: $VENV_DIR"
fi

echo ""
echo "✓ 依赖安装完成！接下来可执行："
echo "  ./scripts/setup-assets-linux.sh   # 准备 Linux 代理内核（mihomo）"
echo "  ./scripts/build-ubuntu24.sh       # 编译 Release 版本"
echo "  ./start-daozai.sh                 # 启动岛仔"
