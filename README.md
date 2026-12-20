# 岛仔 · Daozai（Ubuntu 24.04 原生 Linux 桌面版）

本分支（`linux`）基于 `main` 分支的原生 Rust 工程 `xiaotang-daozai/` 完整改写，面向 **原生 Ubuntu 24.04 LTS 桌面环境（非 WSL）**，保留 `main` 分支原有 Windows 程序不动。

## Ubuntu 24.04 原生适配特性

- **窗口、多屏与灵动岛**：基于纯 Rust `x11rb`（Xorg / XWayland）+ `eframe`（OpenGL / Vulkan），支持多屏 XRandR 识别、自动避开 GNOME 顶栏与 Dock、`XShape` 像素级透明点击穿透、OLED 像素偏移、自动避让浏览器/自定义应用、全屏隐藏。同时支持 Wayland 后端优雅降级。
- **原生 Rust 桌宠**：透明置顶无边框窗口、像素级 Alpha 命中与穿透恢复、自由拖拽、贴边吸附、弹弓发射、多屏工作区同步与外部 AI 状态文件联动（XDG 路径）。
- **系统托盘与集成**：原生 StatusNotifierItem D-Bus 托盘（适配 Ubuntu 24.04 自带 AppIndicator、KDE Plasma、XFCE）、`flock` + Unix Socket 单实例唤醒、`~/.config/autostart/daozai.desktop` 开机自启、Freedesktop 桌面通知、`pw-play`/`paplay` 提示音、`zenity`/`kdialog` 文件选择器与 `org.freedesktop.FileManager1` 文件定位。
- **系统与硬件监控**：PipeWire (`wpctl`) / PulseAudio (`pactl`) 音量控制、MPRIS2 媒体控制与专辑封面（支持 Spotify / Firefox / Chrome / VLC / 网易云 / mpv 等）、`/proc` + `/sys` + `statvfs` + NVIDIA/AMD/Intel 实时性能监控、BlueZ 蓝牙与 2.4G USB 接收器监控、X11 XFixes 事件驱动剪贴板历史、X11 全局快捷键（`XGrabKey`）、Fcitx5 / IBus / XKB 输入法提示。
- **Clash / Mihomo 代理**：使用原生 Linux `mihomo` 内核，通过 GNOME `gsettings`（及 KDE `kwriteconfig`）原子切换系统代理；TUN 模式通过 `setcap cap_net_admin,cap_net_bind_service,cap_net_raw=+ep` 授权给内核，**无需以 root 运行 GUI**。
- **AI 对话、语音、邮箱、日程与 AI 额度**：支持本地 CLI Agent（WorkBuddy / DSH / Codex / Claude）进程组管理与剪贴板图片/文件粘贴；支持豆包流式 2.0 / 端到端语音与本地 SenseVoice + `ffmpeg`/`espeak-ng` 语音桥；全面启用 Linux Secret Service 钥匙串（GNOME Keyring / KWallet）+ AES-256-GCM 会话加密、原生 IMAP/SMTP/Gmail OAuth、CalDAV 日历、和风天气与各家 AI 额度查询。

> **关于 Xorg 与 Wayland**：Ubuntu 24.04 默认桌面为 GNOME Wayland，同时内置 XWayland。`./start-daozai.sh` 默认优先使用 X11 后端以启用 `XShape` 透明穿透与窗口定位；如需**完整的全局快捷键、顶栏覆盖定位、跨窗口前台检测与自动避让**，建议在 Ubuntu 24.04 登录界面右下角齿轮选择 **Ubuntu on Xorg** 会话。

---

## 快速开始（Ubuntu 24.04 原生桌面）

### 1. 克隆 `linux` 分支

```bash
git clone --branch linux --single-branch https://github.com/WXY3317/dsh_desktop_pet.git
cd dsh_desktop_pet/xiaotang-daozai
```

### 2. 安装系统编译与运行依赖

```bash
chmod +x start-daozai.sh scripts/*.sh

# 安装编译与桌面运行依赖（含 Rust、X11/Wayland/OpenGL/D-Bus/OpenSSL 开发库、zenity、中文字体等）
./scripts/install-ubuntu24-deps.sh

# 如需语音通话功能，额外加 --voice 创建 Python 语音环境
# ./scripts/install-ubuntu24-deps.sh --voice
```

### 3. 准备 Linux 代理内核（可选，使用内置代理时执行）

```bash
# 下载原生 Linux x86_64 mihomo 内核并初始化配置
./scripts/setup-assets-linux.sh

# 如需免 root 开启虚拟网卡 TUN 模式，可一次性授予内核最小网络能力：
# ./scripts/setup-assets-linux.sh --tun-cap
```

### 4. 编译并启动

```bash
# 编译 Release 版本（输出 target/release/daozai）
./scripts/build-ubuntu24.sh

# 启动岛仔
./start-daozai.sh

# 可选：安装到 Ubuntu 应用菜单（~/.local/share/applications/daozai.desktop）
./scripts/install-desktop-entry.sh
```

### 5. 常用开发与打包命令

```bash
cd xiaotang-daozai
cargo test --locked                   # 运行单元测试
./scripts/build-ubuntu24.sh --pack    # 生成便携压缩包 dist/daozai-ubuntu24-x86_64.tar.gz
```

## 用户数据与配置路径（Linux XDG 规范）

- 岛仔配置与状态：`$XDG_CONFIG_HOME/daozai`（默认 `~/.config/daozai`，可用 `DAOZAI_DATA_DIR` 覆盖）
- AI 对话配置：`~/.config/dsh-pet-standalone/config.json`
- 开机自启：`~/.config/autostart/daozai.desktop`
- 单实例锁与唤醒 Socket：`$XDG_RUNTIME_DIR/daozai-<uid>.lock` / `.sock`
- 凭据存储：Linux Secret Service（GNOME Keyring / KDE KWallet）
