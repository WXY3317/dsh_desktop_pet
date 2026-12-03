# 岛仔 · Daozai（整合原生 Rust 桌宠版）

本仓库已将原 `dsh_codex` 桌面宠物及其配套功能全部以原生 Rust 重写并整合进 **岛仔（Daozai）** 单一工程中。

## 目录结构

- **`xiaotang-daozai/`**：唯一核心 Rust 工程目录
  - `src/`：岛仔灵动岛主体 + 原生 Rust 桌宠（`desktop_pet.rs` / `desktop_pet_ui.rs`）、AI 对话（`pet_chat.rs`）、Clash/Mihomo 代理控制（`clash_proxy.rs`）、离线高精度语音通话（`voice_call.rs`）、全局快捷键（`global_hotkeys.rs`）等
  - `assets/voice_bridge.py`：SenseVoice + Silero VAD + Edge-TTS 语音桥接脚本
  - `scripts/setup-assets.ps1` / `拉取运行资源.cmd`：新设备克隆后一键拉取 GitHub Release 运行资源包
  - `scripts/pack-release-assets.ps1`：生成并上传脱敏 GitHub Release 资源分包
  - `scripts/pack-portable.ps1`：一键生成脱敏 Windows 便携绿色包脚本
  - `启动岛仔.cmd` / `start-daozai-admin.ps1`：本机启动脚本（程序启动时也会自动请求管理员权限以开启代理 TUN 模式）
  - 详见 [xiaotang-daozai/README.md](xiaotang-daozai/README.md)

> 大体积运行资产与个人配置（`target/`、`assets/characters/`、`assets/voice-models/`、`characters/`、`clash_engine/`、`.venv/`、`dist/`）均已通过 `.gitignore` 排除，通过 GitHub Release 资源包按需拉取。

## 新设备克隆后 3 步开箱跑通

### 1. 克隆仓库并拉取运行资源（桌宠 + 代理内核 + 语音模型）

```powershell
git clone git@github.com:WXY3317/dsh_desktop_pet.git
cd dsh_desktop_pet\xiaotang-daozai

# 公开仓库（或已登录 gh CLI）直接运行：
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\setup-assets.ps1

# 如仓库为私有且未安装 gh CLI，设置只读 Token 后运行：
# $env:GITHUB_TOKEN = "github_pat_xxx"
# powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\setup-assets.ps1

# 常用可选参数：
#   -Mirror "https://gh-proxy.com/"   # 国内镜像加速
#   -SkipVoice                        # 跳过 229MB 语音模型（改用 Windows 内置语音）
#   -InstallVoiceEnv                  # 一键创建 .venv 并安装高精度语音 Python 依赖
#   -LocalDir "E:\release-assets"     # 从 U 盘/局域网离线包安装
```

也可以直接双击 `xiaotang-daozai\拉取运行资源.cmd`。

### 2. 编译 Release 版本

```powershell
cd xiaotang-daozai
cargo build --locked --release --bin daozai
```

### 3. 启动与首次配置

- 双击 `xiaotang-daozai\启动岛仔.cmd` 或直接双击 `xiaotang-daozai\target\release\daozai.exe`（会自动请求管理员权限以支持代理 TUN 虚拟网卡模式）。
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
