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
