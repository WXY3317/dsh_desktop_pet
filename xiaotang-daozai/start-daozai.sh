#!/usr/bin/env bash
# 岛仔 · Daozai — Ubuntu 24.04 原生桌面启动脚本（非 WSL）
set -euo pipefail

SCRIPT_PATH="$(readlink -f "${BASH_SOURCE[0]}" 2>/dev/null || echo "${BASH_SOURCE[0]}")"
SCRIPT_DIR="$(cd "$(dirname "$SCRIPT_PATH")" && pwd)"
cd "$SCRIPT_DIR"

# 查找最新可用二进制
BIN=""
for cand in \
  "$SCRIPT_DIR/target/release/daozai" \
  "$SCRIPT_DIR/target/local/daozai" \
  "$SCRIPT_DIR/daozai" \
  "$SCRIPT_DIR/prebuilt/daozai-linux-x86_64"
do
  if [ -x "$cand" ]; then
    BIN="$cand"
    break
  fi
done

if [ -z "$BIN" ]; then
  echo "未找到已编译的 daozai 可执行文件。" >&2
  echo "请先运行:" >&2
  echo "  ./scripts/install-ubuntu24-deps.sh" >&2
  echo "  ./scripts/build-ubuntu24.sh" >&2
  exit 1
fi

# 供程序内「开机启动」写入正确的启动入口
export DAOZAI_LAUNCH_CMD="\"$SCRIPT_DIR/start-daozai.sh\""

# 显示后端选择：
# - 灵动岛多屏停靠、像素级点击穿透（XShape）、桌面宠物自由移动/吸附/弹弓、全局快捷键与自动避让
#   在 X11（Ubuntu on Xorg 或 XWayland）下完整支持。
# - 若存在 $DISPLAY 且用户未强制指定 DAOZAI_BACKEND=wayland，优先使用 X11 后端；
#   纯 Wayland（无 $DISPLAY）时自动使用原生 Wayland 后端。
if [ "${DAOZAI_BACKEND:-}" = "wayland" ]; then
  export WINIT_UNIX_BACKEND=wayland
elif [ -n "${DISPLAY:-}" ]; then
  export WINIT_UNIX_BACKEND="${WINIT_UNIX_BACKEND:-x11}"
  if [ "${XDG_SESSION_TYPE:-}" = "wayland" ]; then
    echo "[岛仔] 当前为 Wayland 会话，已通过 XWayland 启动；如需完整全局快捷键与顶栏覆盖定位，可在 Ubuntu 登录界面右下角切换「Ubuntu on Xorg」。" >&2
  fi
else
  export WINIT_UNIX_BACKEND="${WINIT_UNIX_BACKEND:-wayland}"
fi

exec "$BIN" "$@"
