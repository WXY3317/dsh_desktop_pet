#!/usr/bin/env bash
# Ubuntu 24.04 运行资源初始化脚本：准备 Linux x86_64 Mihomo 代理内核与可选 Release 素材包。
# 用法：
#   ./scripts/setup-assets-linux.sh                      # 准备 clash_engine 与 Linux mihomo 内核
#   ./scripts/setup-assets-linux.sh --tun-cap            # 额外授予 mihomo TUN 网络能力（无需 root 运行 GUI）
#   ./scripts/setup-assets-linux.sh --mihomo-bin /path   # 使用本地已有 mihomo 二进制
set -euo pipefail

GRANT_TUN_CAP=0
CUSTOM_MIHOMO=""
MIHOMO_VERSION="${MIHOMO_VERSION:-v1.19.10}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --tun-cap) GRANT_TUN_CAP=1 ;;
    --mihomo-bin)
      shift
      CUSTOM_MIHOMO="${1:-}"
      ;;
    -h|--help)
      echo "用法: $0 [--tun-cap] [--mihomo-bin /path/to/mihomo]"
      exit 0
      ;;
    *)
      echo "未知参数: $1" >&2
      exit 1
      ;;
  esac
  shift
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
ENGINE_DIR="$PROJECT_DIR/clash_engine"
CORE_DIR="$ENGINE_DIR/core"
DATA_DIR="$ENGINE_DIR/data"
MIHOMO_DST="$CORE_DIR/mihomo"

mkdir -p "$CORE_DIR" "$DATA_DIR"

# 1. 从仓库脱敏包解压跨平台 data 资源（GeoIP/GeoSite/默认模板），跳过 Windows .exe
CLASH_ZIP="$PROJECT_DIR/resources/clash/daozai-assets-clash.zip"
if [ -f "$CLASH_ZIP" ] && command -v unzip >/dev/null 2>&1; then
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  echo "==> 解压脱敏代理配置与 Geo 数据库..."
  unzip -q -o "$CLASH_ZIP" -d "$TMP_DIR"
  if [ -d "$TMP_DIR/clash_engine/data" ]; then
    SRC_DATA="$TMP_DIR/clash_engine/data"
  elif [ -d "$TMP_DIR/data" ]; then
    SRC_DATA="$TMP_DIR/data"
  else
    SRC_DATA=""
  fi
  if [ -n "$SRC_DATA" ]; then
    for item in "$SRC_DATA"/*; do
      [ -e "$item" ] || continue
      base="$(basename "$item")"
      if [ "$base" = "config.yaml" ] && [ -f "$DATA_DIR/config.yaml" ]; then
        echo "    保留已有 $DATA_DIR/config.yaml"
        continue
      fi
      cp -rn "$item" "$DATA_DIR/" 2>/dev/null || cp -r "$item" "$DATA_DIR/"
    done
  fi
  for f in settings.json; do
    if [ -f "$TMP_DIR/clash_engine/$f" ] && [ ! -f "$ENGINE_DIR/$f" ]; then
      cp "$TMP_DIR/clash_engine/$f" "$ENGINE_DIR/$f"
    elif [ -f "$TMP_DIR/$f" ] && [ ! -f "$ENGINE_DIR/$f" ]; then
      cp "$TMP_DIR/$f" "$ENGINE_DIR/$f"
    fi
  done
fi

# 2. 准备原生 Linux x86_64 mihomo 内核
if [ -n "$CUSTOM_MIHOMO" ]; then
  if [ ! -f "$CUSTOM_MIHOMO" ]; then
    echo "错误: 找不到指定的 mihomo 文件: $CUSTOM_MIHOMO" >&2
    exit 1
  fi
  cp "$CUSTOM_MIHOMO" "$MIHOMO_DST"
  chmod 0755 "$MIHOMO_DST"
  echo "==> 已安装本地 mihomo 内核到 $MIHOMO_DST"
elif [ ! -x "$MIHOMO_DST" ]; then
  ARCH="$(uname -m)"
  case "$ARCH" in
    x86_64|amd64) ASSET_NAME="mihomo-linux-amd64-compatible-${MIHOMO_VERSION}.gz" ;;
    aarch64|arm64) ASSET_NAME="mihomo-linux-arm64-${MIHOMO_VERSION}.gz" ;;
    *)
      echo "不支持的 CPU 架构: $ARCH，请手动放入 mihomo 到 $MIHOMO_DST" >&2
      exit 1
      ;;
  esac
  URL="https://github.com/MetaCubeX/mihomo/releases/download/${MIHOMO_VERSION}/${ASSET_NAME}"
  echo "==> 下载 Linux mihomo 内核 (${MIHOMO_VERSION})..."
  echo "    $URL"
  GZ_TMP="$(mktemp)"
  curl -fL --retry 3 -o "$GZ_TMP" "$URL"
  gzip -dc "$GZ_TMP" > "$MIHOMO_DST"
  rm -f "$GZ_TMP"
  chmod 0755 "$MIHOMO_DST"
  echo "    已安装: $MIHOMO_DST"
else
  echo "==> 已存在可执行 mihomo 内核: $MIHOMO_DST"
fi

# 3. 可选：授予 mihomo TUN 所需最小网络能力，避免以 root 运行桌面 GUI
if [ "$GRANT_TUN_CAP" -eq 1 ]; then
  echo "==> 授予 mihomo TUN 网络能力（cap_net_admin / cap_net_bind_service / cap_net_raw）..."
  sudo setcap cap_net_admin,cap_net_bind_service,cap_net_raw=+ep "$MIHOMO_DST"
  getcap "$MIHOMO_DST" || true
fi

# 4. 确保存在最小默认 config.yaml（避免首次未配置订阅时报错）
if [ ! -f "$DATA_DIR/config.yaml" ]; then
  cat > "$DATA_DIR/config.yaml" <<'YAML'
mixed-port: 7897
allow-lan: false
mode: rule
log-level: warning
external-controller: 127.0.0.1:9097
YAML
  echo "==> 已创建初始 $DATA_DIR/config.yaml（请在「岛仔设置 → 代理」填入订阅链接）"
fi

echo "✓ Linux 代理资源准备完成。"
