# 岛仔 · Daozai（整合原生 Rust 桌宠版）

本仓库已将原 `dsh_codex` 桌面宠物及其配套功能全部以原生 Rust 重写并整合进 **岛仔（Daozai）** 单一工程中。

## 目录结构

- **`xiaotang-daozai/`**：唯一核心 Rust 工程目录
  - `src/`：岛仔灵动岛主体（`app.rs`、`app/`）+ 原生 Rust 桌宠（`desktop_pet.rs`、`desktop_pet/`、`desktop_pet_ui.rs`、`desktop_pet_ui/`）、AI 对话（`pet_chat/`）、Clash/Mihomo 代理控制（`clash_proxy.rs`、`clash_proxy/`）、离线高精度语音通话（`voice_call.rs`）、全局快捷键（`global_hotkeys.rs`）等
  - `assets/voice_bridge.py`：SenseVoice + Silero VAD + Edge-TTS 语音桥接脚本
  - `resources/clash/`：随仓库提供的脱敏代理内核包；`scripts/setup-assets.ps1` 负责解压和初始化
  - `prebuilt/daozai.exe`：随 `main` 提供的 Windows x64 程序，克隆后可直接启动
  - `拉取运行资源.cmd`：双击默认准备代理内核；其他素材用 `-Only` 参数按需安装
  - `scripts/pack-release-assets.ps1`：生成并上传脱敏 GitHub Release 资源分包
  - `scripts/pack-portable.ps1`：一键生成脱敏 Windows 便携绿色包脚本
  - `启动岛仔.cmd` / `start-daozai-admin.ps1`：本机启动脚本（程序启动时也会自动请求管理员权限以开启代理 TUN 模式）
  - 详见 [xiaotang-daozai/README.md](xiaotang-daozai/README.md)

> 代理内核的脱敏压缩包已纳入 `main`，安装后解压到本机的 `clash_engine/`。个人订阅、登录信息和缓存不会随仓库提供。桌宠与语音的大型运行资源仍需按需下载。

## 在另一台 Windows 电脑上克隆并启动

只需安装 Git。私有仓库需要先登录 GitHub 或配置 Git 凭据；直接启动不需要安装 Rust 或 MSVC 构建工具。

### 1. 只拉取 `main` 分支

```powershell
git clone --branch main --single-branch https://github.com/WXY3317/dsh_desktop_pet.git
Set-Location .\dsh_desktop_pet\xiaotang-daozai
```

以后更新：在该目录执行 `git pull --ff-only origin main`，再重新编译。

### 2. 双击启动

```powershell
.\启动岛仔.cmd
```

启动脚本在新电脑上使用 `prebuilt/daozai.exe`，首次启动自动校验并解压仓库自带的代理内核包；无需另行运行「拉取运行资源.cmd」。代理订阅和个人设置需要自行填写；启动时会请求管理员权限。

### 3. 按需安装其他运行资源或自行编译

```powershell

# 如需完整桌宠素材和离线语音，从 GitHub Release 拉取；私有仓库会隐藏输入 PAT
.\拉取运行资源.cmd -Only characters,pet,voice

# 只需要桌宠画面时，语音包可省略
# .\拉取运行资源.cmd -Only characters,pet

# 可选：在这台电脑保存 PAT，供下次下载或上传 Release 自动使用
# powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\save-release-token.ps1

# 如需高精度语音，再加 -InstallVoiceEnv 创建 Python 环境并安装依赖

# 如要自行编译，需先安装 Rust stable、MSVC C++ Build Tools 和 Windows SDK
# cargo build --locked --release --bin daozai
```

- 已有的 `clash_engine\data\config.yaml` 和 `settings.json` 不会被覆盖。
- 本机保存的 PAT 使用 Windows 用户加密，位于被 Git 忽略的 `.secrets/`；换电脑需在新电脑重新保存。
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
