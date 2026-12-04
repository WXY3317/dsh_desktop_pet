# 岛仔 · Daozai（整合原生 Rust 桌宠版）

本仓库已将原 `dsh_codex` 桌面宠物及其配套功能全部以原生 Rust 重写并整合进 **岛仔（Daozai）** 单一工程中。

## 目录结构

- **`xiaotang-daozai/`**：唯一核心 Rust 工程目录
  - `src/`：岛仔灵动岛主体 + 原生 Rust 桌宠（`desktop_pet.rs` / `desktop_pet_ui.rs`）、AI 对话（`pet_chat.rs`）、Clash/Mihomo 代理控制（`clash_proxy.rs`）、离线高精度语音通话（`voice_call.rs`）、全局快捷键（`global_hotkeys.rs`）等
  - `assets/voice_bridge.py`：SenseVoice + Silero VAD + Edge-TTS 语音桥接脚本
  - `resources/clash/`：随仓库提供的脱敏代理内核包；`scripts/setup-assets.ps1` 负责解压和初始化
  - `拉取运行资源.cmd`：按需安装代理内核、桌宠素材和语音模型
  - `scripts/pack-release-assets.ps1`：生成并上传脱敏 GitHub Release 资源分包
  - `scripts/pack-portable.ps1`：一键生成脱敏 Windows 便携绿色包脚本
  - `启动岛仔.cmd` / `start-daozai-admin.ps1`：本机启动脚本（程序启动时也会自动请求管理员权限以开启代理 TUN 模式）
  - 详见 [xiaotang-daozai/README.md](xiaotang-daozai/README.md)

> 代理内核的脱敏压缩包已纳入 `main`，安装后解压到本机的 `clash_engine/`。个人订阅、登录信息和缓存不会随仓库提供。桌宠与语音的大型运行资源仍需按需下载。

## 在另一台 Windows 电脑上克隆、编译、启动

先安装 Git、Rust stable（`x86_64-pc-windows-msvc`）、Visual Studio C++ Build Tools 和 Windows SDK。私有仓库需要先登录 GitHub 或配置 Git 凭据。

### 1. 只拉取 `main` 分支

```powershell
git clone --branch main --single-branch https://github.com/WXY3317/dsh_desktop_pet.git
Set-Location .\dsh_desktop_pet\xiaotang-daozai
```

以后更新：在该目录执行 `git pull --ff-only origin main`，再重新编译。

### 2. 准备代理内核及可选资源

```powershell
# 直接使用仓库内的脱敏内核包，无需另行下载内核
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\setup-assets.ps1 -Only clash

# 如需完整桌宠素材和离线语音，再拉取其余资源（可能需要 GitHub Release 访问权限）
# powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\setup-assets.ps1 -Only characters,pet,voice

# 如需高精度语音，再加 -InstallVoiceEnv 创建 Python 环境并安装依赖
```

也可以执行 `.\拉取运行资源.cmd -Only clash`。已有的 `clash_engine\data\config.yaml` 和 `settings.json` 不会被覆盖。

### 3. 编译 Release 版本

```powershell
cargo build --locked --release --bin daozai
```

### 4. 启动与首次配置

- 在当前 `xiaotang-daozai` 文件夹双击 `启动岛仔.cmd`。新克隆的电脑会使用刚编译出的 `target\release\daozai.exe`；需要代理 TUN 时会请求管理员权限。
- **首次使用代理**：打开「岛仔设置 → 代理」，粘贴你的订阅链接并启用即可一键连接。
- **首次使用 AI 对话**：打开「岛仔设置 → AI 对话」，填入 API Key 或切换为 WorkBuddy。

## 维护者：打包并发布 Release 资源包

```powershell
cd xiaotang-daozai

# 生成 4 个脱敏分包 + SHA256SUMS.txt 到 dist\release-assets\
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\pack-release-assets.ps1

# 自动创建/更新 GitHub Release (assets-v1) 并上传（需已登录 gh 或设置 GITHUB_TOKEN）
$env:GITHUB_TOKEN = "ghp_xxx"
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\pack-release-assets.ps1 -Upload -SkipPack
```

## 其他常用命令

```powershell
cd xiaotang-daozai
cargo test --locked                                                     # 运行单元测试
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\pack-portable.ps1  # 打包脱敏便携绿色版
```
