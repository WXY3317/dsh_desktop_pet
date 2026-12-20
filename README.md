# 岛仔 · Daozai（Ubuntu 24.04 原生 Linux 桌面版）

本分支（`linux`）基于 `main` 分支的原生 Rust 工程 `xiaotang-daozai/` 完整改写，面向 **原生 Ubuntu 24.04 LTS 桌面环境（非 WSL）**，保留 `main` 分支原有 Windows 程序不动。

## 方式一：直接安装已编译好的 Ubuntu 24.04 `.deb` 安装包（推荐，免编译）

仓库 `linux` 分支的 `xiaotang-daozai/prebuilt/` 已预编译好 Ubuntu 24.04 (`amd64`) 安装包与二进制，无需安装 Rust 即可直接安装运行：

```bash
# 1. 克隆 linux 分支（或直接下载 xiaotang-daozai/prebuilt/daozai_0.6.70_amd64.deb）
git clone --branch linux --single-branch https://github.com/WXY3317/dsh_desktop_pet.git
cd dsh_desktop_pet/xiaotang-daozai

# 2. 一键安装（apt 会自动补齐全部 Ubuntu 24.04 运行时依赖与桌面图标）
sudo apt update
sudo apt install ./prebuilt/daozai_0.6.70_amd64.deb

# 3. 启动（也可以直接在 Ubuntu 应用菜单搜索「岛仔 Daozai」点击启动）
daozai
```

> - **卸载命令**：`sudo apt remove daozai`
> - **可选 — 初始化内置 Mihomo 代理内核**（安装到 `~/.local/share/daozai/clash_engine`）：
>   ```bash
>   /opt/daozai/scripts/setup-assets-linux.sh           # 基础代理模式
>   /opt/daozai/scripts/setup-assets-linux.sh --tun-cap # 免 root 开启 TUN 虚拟网卡模式
>   ```
> - **可选 — 安装语音通话 Python 虚拟环境**（安装到 `~/.local/share/daozai/.venv`）：
>   ```bash
>   /opt/daozai/scripts/install-ubuntu24-deps.sh --voice
>   ```
> - **不安装 `.deb` 也可免编译直接运行**：克隆 `linux` 分支后直接执行 `./start-daozai.sh`（自动使用 `prebuilt/daozai-linux-x86_64`）。

> **关于 Xorg 与 Wayland**：Ubuntu 24.04 默认桌面为 GNOME Wayland，同时内置 XWayland。`daozai` 启动器默认优先使用 X11 后端以启用 `XShape` 透明穿透与窗口定位；如需**完整的全局快捷键、顶栏覆盖定位、跨窗口前台检测与自动避让**，建议在 Ubuntu 24.04 登录界面右下角齿轮选择 **Ubuntu on Xorg** 会话。

---

## 方式二：在 Ubuntu 24.04 上从源码自行编译与打包

```bash
git clone --branch linux --single-branch https://github.com/WXY3317/dsh_desktop_pet.git
cd dsh_desktop_pet/xiaotang-daozai

# 1. 安装编译与桌面运行依赖（含 Rust、X11/Wayland/OpenGL/D-Bus/OpenSSL 开发库、中文字体等）
./scripts/install-ubuntu24-deps.sh

# 2. 编译 Release 版本（或直接打包 .deb）
./scripts/build-ubuntu24.sh
# ./scripts/build-deb-ubuntu24.sh            # 生成 dist/daozai_0.6.70_amd64.deb
# ./scripts/build-ubuntu24.sh --pack         # 生成便携包 dist/daozai-ubuntu24-x86_64.tar.gz

# 3. 启动或安装应用菜单图标
./start-daozai.sh
./scripts/install-desktop-entry.sh
```

> 日常开发改代码需要快速多核增量重编时，可执行 `cargo build --locked --profile local --bin daozai`（关闭全量 LTO，速度更快，`./start-daozai.sh` 会自动优先启动最新产物）。

---

## Ubuntu 24.04 原生适配特性

- **窗口、多屏与灵动岛**：基于纯 Rust `x11rb`（Xorg / XWayland）+ `eframe`（OpenGL / Vulkan），支持多屏 XRandR 识别、自动避开 GNOME 顶栏与 Dock、`XShape` 像素级透明点击穿透、OLED 像素偏移、自动避让浏览器/自定义应用、全屏隐藏。同时支持 Wayland 后端优雅降级。
- **原生 Rust 桌宠**：透明置顶无边框窗口、像素级 Alpha 命中与穿透恢复、自由拖拽、贴边吸附、弹弓发射、多屏工作区同步与外部 AI 状态文件联动（XDG 路径）。
- **系统托盘与集成**：原生 StatusNotifierItem D-Bus 托盘（适配 Ubuntu 24.04 自带 AppIndicator、KDE Plasma、XFCE）、`flock` + Unix Socket 单实例唤醒、`~/.config/autostart/daozai.desktop` 开机自启、Freedesktop 桌面通知、`pw-play`/`paplay` 提示音、`zenity`/`kdialog` 文件选择器与 `org.freedesktop.FileManager1` 文件定位。
- **系统与硬件监控**：PipeWire (`wpctl`) / PulseAudio (`pactl`) 音量控制、MPRIS2 媒体控制与专辑封面（支持 Spotify / Firefox / Chrome / VLC / 网易云 / mpv 等）、`/proc` + `/sys` + `statvfs` + NVIDIA/AMD/Intel 实时性能监控、BlueZ 蓝牙与 2.4G USB 接收器监控、X11 XFixes 事件驱动剪贴板历史、X11 全局快捷键（`XGrabKey`）、Fcitx5 / IBus / XKB 输入法提示。
- **Clash / Mihomo 代理**：使用原生 Linux `mihomo` 内核，通过 GNOME `gsettings`（及 KDE `kwriteconfig`）原子切换系统代理；TUN 模式通过 `setcap cap_net_admin,cap_net_bind_service,cap_net_raw=+ep` 授权给内核，**无需以 root 运行 GUI**。
- **AI 对话、语音、邮箱、日程与 AI 额度**：支持本地 CLI Agent（WorkBuddy / DSH / Codex / Claude）进程组管理与剪贴板图片/文件粘贴；支持豆包流式 2.0 / 端到端语音与本地 SenseVoice + `ffmpeg`/`espeak-ng` 语音桥；全面启用 Linux Secret Service 钥匙串（GNOME Keyring / KWallet）+ AES-256-GCM 会话加密、原生 IMAP/SMTP/Gmail OAuth、CalDAV 日历、和风天气与各家 AI 额度查询。

## 用户数据与配置路径（Linux XDG 规范）

- 岛仔配置与状态：`$XDG_CONFIG_HOME/daozai`（默认 `~/.config/daozai`，可用 `DAOZAI_DATA_DIR` 覆盖）
- 用户扩展数据（代理内核 / 桌宠素材 / 语音虚拟环境）：`~/.local/share/daozai/`
- AI 对话配置：`~/.config/dsh-pet-standalone/config.json`
- 开机自启：`~/.config/autostart/daozai.desktop`
- 单实例锁与唤醒 Socket：`$XDG_RUNTIME_DIR/daozai-<uid>.lock` / `.sock`
- 凭据存储：Linux Secret Service（GNOME Keyring / KDE KWallet，无服务时回退 `0600` 本地库）
