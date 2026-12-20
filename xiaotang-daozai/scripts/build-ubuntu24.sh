#!/usr/bin/env bash
# Ubuntu 24.04 原生编译与可选便携打包脚本
# 用法：
#   ./scripts/build-ubuntu24.sh          # 编译 Release 二进制 target/release/daozai
#   ./scripts/build-ubuntu24.sh --pack   # 额外打包便携压缩包 dist/daozai-ubuntu24-x86_64.tar.gz
set -euo pipefail

DO_PACK=0
for arg in "$@"; do
  case "$arg" in
    --pack) DO_PACK=1 ;;
    -h|--help)
      echo "用法: $0 [--pack]"
      exit 0
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

cd "$PROJECT_DIR"
echo "==> 开始编译 daozai (Ubuntu 24.04 release)..."
cargo build --locked --release --bin daozai

TARGET_DIR="${CARGO_TARGET_DIR:-$PROJECT_DIR/target}"
BIN="$TARGET_DIR/release/daozai"
echo "✓ 编译完成: $BIN ($(du -h "$BIN" | awk '{print $1}'))"

if [ "$DO_PACK" -eq 1 ]; then
  OUT_ROOT="$PROJECT_DIR/dist/daozai-ubuntu24"
  rm -rf "$OUT_ROOT"
  mkdir -p "$OUT_ROOT/assets" "$OUT_ROOT/scripts"
  cp "$BIN" "$OUT_ROOT/daozai"
  chmod 0755 "$OUT_ROOT/daozai"
  cp "$PROJECT_DIR/start-daozai.sh" "$OUT_ROOT/"
  chmod 0755 "$OUT_ROOT/start-daozai.sh"
  cp "$PROJECT_DIR/scripts/install-desktop-entry.sh" "$OUT_ROOT/scripts/"
  cp "$PROJECT_DIR/scripts/setup-assets-linux.sh" "$OUT_ROOT/scripts/"
  chmod 0755 "$OUT_ROOT/scripts/"*.sh
  cp "$PROJECT_DIR/assets/daozai-logo.png" "$OUT_ROOT/assets/"
  cp "$PROJECT_DIR/assets/voice_bridge.py" "$OUT_ROOT/assets/"
  if [ -d "$PROJECT_DIR/assets/pet" ]; then
    cp -r "$PROJECT_DIR/assets/pet" "$OUT_ROOT/assets/"
  fi
  if [ -d "$PROJECT_DIR/resources/clash" ]; then
    mkdir -p "$OUT_ROOT/resources"
    cp -r "$PROJECT_DIR/resources/clash" "$OUT_ROOT/resources/"
  fi
  TARBALL="$PROJECT_DIR/dist/daozai-ubuntu24-x86_64.tar.gz"
  tar -czf "$TARBALL" -C "$PROJECT_DIR/dist" daozai-ubuntu24
  echo "✓ 便携包已生成: $TARBALL ($(du -h "$TARBALL" | awk '{print $1}'))"
fi
