# dsh_codex Workspace Rules

## 改完代码后自动重启桌宠

在 `dsh_codex` 仓库完成代码修改并通过语法/测试检查后，按以下规则重启桌宠：

1. **禁止在 Agent 终端中直接启动 `launch.py` 或 `run.bat`**：
   - Agent 的 Windows 终端运行在隔离桌面（`exebox-...`），直接拉起会导致桌宠窗口不可见，并抢占 `Local\dsh_codex_pet_singleton` 与 `overlay-instance.lock`，阻塞用户手动启动。
2. **通过触发文件通知守护进程原地重启**：
   - 先检查本机是否已有 `launch.py` 进程在运行：
     ```powershell
     Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^python' -and $_.CommandLine -match 'launch\.py' }
     ```
   - 若正在运行，向 `%APPDATA%\dsh-pet-standalone\.reload-trigger` 写入当前时间戳以触发 [launch.py](file:///g:/dsh_codex/dsh_codex/launch.py) 驻留守护自动重启真实桌面上的 `--worker`：
     ```powershell
     New-Item -ItemType Directory -Force "$env:APPDATA\dsh-pet-standalone" | Out-Null
     Set-Content -Path "$env:APPDATA\dsh-pet-standalone\.reload-trigger" -Value ([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())
     ```
   - 若当前没有任何 `launch.py` 进程运行，不要在隔离终端里代启，而是在回复中提示用户双击一次 `dsh_codex\run.bat` 启动守护进程（之后再次修改代码即可全自动重启）。

## 测试运行约定

- 本机系统装有 Anaconda，直接跑 `pytest` 可能与 `.venv` 中的 PySide6 DLL 冲突。执行测试统一使用：
  ```powershell
  Set-Location g:\dsh_codex\dsh_codex
  .\.venv\Scripts\python.exe -c "import launch, pytest, sys; launch.prefer_bundled_qt(); sys.exit(pytest.main(['tests', '-q']))"
  ```
