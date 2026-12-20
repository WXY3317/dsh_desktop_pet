#!/usr/bin/env bash
# 为 Ubuntu 24.04 桌面安装应用菜单快捷方式与图标（~/.local/share/applications/daozai.desktop）
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/256x256/apps"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$ICON_DIR" "$APP_DIR"

if [ -f "$PROJECT_DIR/assets/daozai-logo.png" ]; then
  cp "$PROJECT_DIR/assets/daozai-logo.png" "$ICON_DIR/daozai.png"
fi

LAUNCHER="$PROJECT_DIR/start-daozai.sh"
chmod 0755 "$LAUNCHER"

cat > "$APP_DIR/daozai.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=岛仔 Daozai
GenericName=Desktop Partner & Dynamic Island
Comment=Ubuntu 24.04 桌面伙伴与信息岛
Exec="$LAUNCHER"
Path=$PROJECT_DIR
Icon=daozai
Terminal=false
Categories=Utility;
StartupNotify=false
EOF

chmod 0644 "$APP_DIR/daozai.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" 2>/dev/null || true
fi

echo "✓ 已安装桌面快捷方式: $APP_DIR/daozai.desktop"
echo "  可在 Ubuntu 应用菜单搜索「岛仔」启动。"
