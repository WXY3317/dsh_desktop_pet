#!/usr/bin/env bash
# 在 Ubuntu 24.04 (x86_64) 上编译 Release 并打包标准 .deb 安装包（dist/daozai_<ver>_amd64.deb）
# 用法：
#   ./scripts/build-deb-ubuntu24.sh                   # 编译 Release 并生成 .deb
#   ./scripts/build-deb-ubuntu24.sh --skip-build      # 复用已编译的 release/daozai 直接打包 .deb
#   ./scripts/build-deb-ubuntu24.sh --update-prebuilt # 额外同步更新 prebuilt/（.deb + 二进制 + SHA256）
set -euo pipefail

SKIP_BUILD=0
UPDATE_PREBUILT=0
for arg in "$@"; do
  case "$arg" in
    --skip-build) SKIP_BUILD=1 ;;
    --update-prebuilt) UPDATE_PREBUILT=1 ;;
    -h|--help)
      echo "用法: $0 [--skip-build] [--update-prebuilt]"
      exit 0
      ;;
    *)
      echo "未知参数: $1" >&2
      exit 1
      ;;
  esac
done

SCRIPT_PATH="$(readlink -f "${BASH_SOURCE[0]}" 2>/dev/null || echo "${BASH_SOURCE[0]}")"
SCRIPT_DIR="$(cd "$(dirname "$SCRIPT_PATH")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

VERSION="$(awk -F'"' '/^version = / {print $2; exit}' "$PROJECT_DIR/Cargo.toml")"
ARCH="$(dpkg --print-architecture)"
TARGET_DIR="${CARGO_TARGET_DIR:-$PROJECT_DIR/target}"
BIN="$TARGET_DIR/release/daozai"

if [ "$SKIP_BUILD" -eq 0 ] || [ ! -x "$BIN" ]; then
  echo "==> 开始多核编译 daozai ${VERSION} (Ubuntu 24.04 release)..."
  (cd "$PROJECT_DIR" && cargo build --locked --release --bin daozai)
fi

if [ ! -x "$BIN" ]; then
  echo "错误: 未找到可执行文件 $BIN" >&2
  exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

PKG_ROOT="$STAGE/daozai_${VERSION}_${ARCH}"
mkdir -p \
  "$PKG_ROOT/DEBIAN" \
  "$PKG_ROOT/opt/daozai/assets" \
  "$PKG_ROOT/opt/daozai/scripts" \
  "$PKG_ROOT/usr/bin" \
  "$PKG_ROOT/usr/share/applications" \
  "$PKG_ROOT/usr/share/icons/hicolor/256x256/apps"

echo "==> 组装 /opt/daozai 安装目录..."
install -m 0755 "$BIN" "$PKG_ROOT/opt/daozai/daozai"
install -m 0755 "$PROJECT_DIR/start-daozai.sh" "$PKG_ROOT/opt/daozai/start-daozai.sh"
install -m 0644 "$PROJECT_DIR/assets/daozai-logo.png" "$PKG_ROOT/opt/daozai/assets/daozai-logo.png"
install -m 0644 "$PROJECT_DIR/assets/voice_bridge.py" "$PKG_ROOT/opt/daozai/assets/voice_bridge.py"
install -m 0755 "$PROJECT_DIR/scripts/setup-assets-linux.sh" "$PKG_ROOT/opt/daozai/scripts/setup-assets-linux.sh"
install -m 0755 "$PROJECT_DIR/scripts/install-ubuntu24-deps.sh" "$PKG_ROOT/opt/daozai/scripts/install-ubuntu24-deps.sh"
install -m 0755 "$PROJECT_DIR/scripts/claude-statusline.sh" "$PKG_ROOT/opt/daozai/scripts/claude-statusline.sh"

# 提取脱敏 GeoIP/GeoSite 与配置模板（排除 Windows .exe，控制 .deb 体积）
CLASH_ZIP="$PROJECT_DIR/resources/clash/daozai-assets-clash.zip"
if [ -f "$CLASH_ZIP" ] && command -v unzip >/dev/null 2>&1; then
  CLASH_TMP="$STAGE/clash-extract"
  mkdir -p "$CLASH_TMP" "$PKG_ROOT/opt/daozai/resources/clash-data/data"
  unzip -q -o "$CLASH_ZIP" -x "*.exe" -d "$CLASH_TMP"
  if [ -d "$CLASH_TMP/clash_engine/data" ]; then
    cp -a "$CLASH_TMP/clash_engine/data/." "$PKG_ROOT/opt/daozai/resources/clash-data/data/"
    find "$PKG_ROOT/opt/daozai/resources/clash-data" -type d -exec chmod 0755 {} +
    find "$PKG_ROOT/opt/daozai/resources/clash-data" -type f -exec chmod 0644 {} +
  fi
  if [ -f "$CLASH_TMP/clash_engine/settings.template.json" ]; then
    install -m 0644 "$CLASH_TMP/clash_engine/settings.template.json" \
      "$PKG_ROOT/opt/daozai/resources/clash-data/settings.template.json"
  fi
fi

# 全局命令、桌面图标与菜单快捷方式
ln -s /opt/daozai/start-daozai.sh "$PKG_ROOT/usr/bin/daozai"
install -m 0644 "$PROJECT_DIR/assets/daozai-logo.png" \
  "$PKG_ROOT/usr/share/icons/hicolor/256x256/apps/daozai.png"

cat > "$PKG_ROOT/usr/share/applications/daozai.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=岛仔 Daozai
GenericName=Desktop Partner & Dynamic Island
Comment=Ubuntu 24.04 桌面伙伴与灵动信息岛
Exec=/usr/bin/daozai
Path=/opt/daozai
Icon=daozai
Terminal=false
Categories=Utility;
StartupNotify=false
EOF
chmod 0644 "$PKG_ROOT/usr/share/applications/daozai.desktop"

INSTALLED_KB="$(du -sk "$PKG_ROOT/opt" "$PKG_ROOT/usr" | awk '{sum += $1} END {print sum}')"

cat > "$PKG_ROOT/DEBIAN/control" <<EOF
Package: daozai
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${ARCH}
Installed-Size: ${INSTALLED_KB}
Maintainer: WXY3317 <wxy3317@users.noreply.github.com>
Homepage: https://github.com/WXY3317/dsh_desktop_pet
Depends: libc6 (>= 2.38), libdbus-1-3, libssl3t64 | libssl3, libgl1, libegl1, libx11-6, libxext6, libxfixes3, libxrandr2, libxkbcommon0, libxcb1, libxcb-shape0, libxcb-xfixes0, libwayland-client0, xdg-utils, ca-certificates
Recommends: fonts-noto-cjk, zenity | kdialog, libnotify-bin, xclip, wl-clipboard, libcap2-bin, unzip, curl, pipewire-audio-client-libraries | pulseaudio-utils | alsa-utils
Suggests: gnome-shell-extension-appindicator, ffmpeg, espeak-ng, python3-venv
Description: 岛仔 Daozai - Ubuntu 24.04 原生桌面伙伴与灵动信息岛
 面向 Ubuntu 24.04 LTS 原生桌面的 Rust 桌面伙伴与动态信息岛，支持灵动岛多屏停靠、
 XShape 透明点击穿透、桌面宠物、系统托盘、MPRIS2 媒体控制、实时性能监控、
 蓝牙设备、日程/邮件/天气、AI 对话与额度监控，以及内置 Mihomo 代理控制。
EOF

cat > "$PKG_ROOT/DEBIAN/postinst" <<'EOF'
#!/usr/bin/env bash
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "$PKG_ROOT/DEBIAN/postinst"

cat > "$PKG_ROOT/DEBIAN/postrm" <<'EOF'
#!/usr/bin/env bash
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -f -t /usr/share/icons/hicolor || true
fi
exit 0
EOF
chmod 0755 "$PKG_ROOT/DEBIAN/postrm"

OUT_DIR="$PROJECT_DIR/dist"
mkdir -p "$OUT_DIR"
DEB_NAME="daozai_${VERSION}_${ARCH}.deb"
DEB_PATH="$OUT_DIR/$DEB_NAME"

echo "==> 生成 Ubuntu 24.04 .deb 安装包..."
dpkg-deb --root-owner-group -Zxz --build "$PKG_ROOT" "$DEB_PATH"
echo "✓ 安装包已生成: $DEB_PATH ($(du -h "$DEB_PATH" | awk '{print $1}'))"

if [ "$UPDATE_PREBUILT" -eq 1 ]; then
  PREBUILT_DIR="$PROJECT_DIR/prebuilt"
  mkdir -p "$PREBUILT_DIR"
  rm -f "$PREBUILT_DIR/daozai.exe"
  cp -f "$DEB_PATH" "$PREBUILT_DIR/$DEB_NAME"
  install -m 0755 "$BIN" "$PREBUILT_DIR/daozai-linux-x86_64"
  (
    cd "$PREBUILT_DIR"
    sha256sum "$DEB_NAME" "daozai-linux-x86_64" > SHA256SUMS.txt
  )
  echo "✓ 已同步预编译产物到 $PREBUILT_DIR："
  ls -lh "$PREBUILT_DIR"
  cat "$PREBUILT_DIR/SHA256SUMS.txt"
fi
