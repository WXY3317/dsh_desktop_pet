# Workspace Rules

本项目已整体整合为单一 Rust 工程，位于 `xiaotang-daozai/` 目录（原 Python 版 `dsh_codex` 桌宠已完整迁移并移除）。

## 开发与构建约定

- 构建 Release 版本：
  ```powershell
  Set-Location g:\dsh_codex\xiaotang-daozai
  cargo build --locked --release --bin daozai
  ```
- 运行单元测试：
  ```powershell
  Set-Location g:\dsh_codex\xiaotang-daozai
  cargo test --locked
  ```
- 打包脱敏便携版（输出到 `xiaotang-daozai/dist/daozai-portable`）：
  ```powershell
  Set-Location g:\dsh_codex\xiaotang-daozai
  powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\pack-portable.ps1
  ```

## 启动提醒

- 禁止在 Agent 隔离终端中直接启动 `daozai.exe` 或 `启动岛仔.cmd`（隔离桌面窗口不可见且会占用单实例锁）。代码改完编译通过后，提示用户在真实桌面双击 `xiaotang-daozai\启动岛仔.cmd` 启动。

## 分支

- 日常开发、验收和发布统一使用 `main`。不要再创建长期存在的 `test/acceptance` 或功能分支。
- 需要隔离复测或审查时可使用临时工作树，完成后删除；提交最终进入 `main`。
- 改动前检查并保留工作树里已有的未提交文件。

## 语音对话架构与备选方案

- **当前主方案（方案 A：本地流式语音管道 + DSH / WorkBuddy）**：
  - `DSH Agent` 与 `WorkBuddy` 均为纯文本 CLI Agent，不支持直收原始音频流，因此采用「本地 SenseVoiceSmall + Silero VAD（含设备断线自动重连、实时字幕预览与自由麦/按住说话切换）→ Agent 流式文本输出 → 按句流式 TTS 队列（优先本地离线 `sherpa-onnx` TTS 模型，回退 Edge-TTS / SAPI）」的级联流式方案。
- **备选方案（方案 B：原生实时双工语音流模型 + Agent 工具委托）**：
  - 后续若希望获得全双工、可随时自然插话、带情绪语调的端到端语音流体验，可另接支持原生音频流的实时语音 API（如 **Gemini Live API**、**OpenAI Realtime API** 或 **豆包实时语音**）承担实时语音对话层，涉及本机代码修改或系统操作时再通过 Function Calling / Tool Call 委托给 `DSH Agent` 或 `WorkBuddy` 执行。

