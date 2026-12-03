# 岛仔 · Daozai（整合原生 Rust 桌宠版）

本仓库已将原 `dsh_codex` 桌面宠物及其配套功能全部以原生 Rust 重写并整合进 **岛仔（Daozai）** 单一工程中。

## 目录结构

- **`xiaotang-daozai/`**：唯一核心 Rust 工程目录
  - `src/`：岛仔灵动岛主体 + 原生 Rust 桌宠（`desktop_pet.rs` / `desktop_pet_ui.rs`）、AI 对话（`pet_chat.rs`）、Clash/Mihomo 代理控制（`clash_proxy.rs`）、离线高精度语音通话（`voice_call.rs`）、全局快捷键（`global_hotkeys.rs`）等
  - `assets/voice_bridge.py`：SenseVoice + Silero VAD + Edge-TTS 语音桥接脚本
  - `scripts/pack-portable.ps1`：一键生成脱敏 Windows 便携绿色包脚本
  - `启动岛仔.cmd` / `start-daozai-admin.ps1`：本机启动脚本（支持代理 TUN 管理员模式）
  - 详见 [xiaotang-daozai/README.md](xiaotang-daozai/README.md)

> 本地运行所需的超大素材与个人配置（`target/`、`assets/characters/`、`assets/voice-models/`、`characters/`、`clash_engine/`、`.venv/`、`dist/`）均已通过 `.gitignore` 忽略，不提交到 Git 仓库。

## 构建与运行

```powershell
cd xiaotang-daozai

# 编译 Release 版本
cargo build --locked --release --bin daozai

# 运行测试
cargo test --locked

# 打包脱敏便携版（输出到 xiaotang-daozai/dist/daozai-portable）
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\pack-portable.ps1
```

编译完成后，双击 `xiaotang-daozai\启动岛仔.cmd`（管理员模式，支持代理 TUN）或直接运行 `xiaotang-daozai\target\release\daozai.exe`。
