@echo off
setlocal EnableExtensions
cd /d "%~dp0"

rem ---- 自动获取管理员权限：双击即可，无需右键“以管理员身份运行” ----
rem fltmc 只有管理员能执行成功；普通权限下通过 UAC 弹窗以管理员重启自身。
fltmc >nul 2>nul
if errorlevel 1 (
  echo Requesting administrator privileges ...
  powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
  exit /b
)

set "PYTHONUTF8=1"
set "PYTHONIOENCODING=utf-8"
set "QT_PLUGIN_PATH="
set "QT_QPA_PLATFORM_PLUGIN_PATH="
set "QT_QPA_PLATFORM="

set "PY=%~dp0.venv\Scripts\python.exe"
set "REQ=%~dp0requirements.txt"
set "STAMP=%~dp0.venv\.deps-ok"
set "HASHFILE=%~dp0.venv\.deps-hash"

if not exist "%PY%" (
  echo First launch: creating .venv ...
  where python >nul 2>nul
  if not errorlevel 1 (
    python -m venv .venv
  ) else (
    where py >nul 2>nul
    if errorlevel 1 (
      echo Python 3.10+ was not found on PATH.
      pause
      exit /b 1
    )
    py -3 -m venv .venv
  )
  if errorlevel 1 (
    echo Failed to create .venv
    pause
    exit /b 1
  )
)

set "REQ_HASH="
for /f %%H in ('powershell -NoProfile -Command "(Get-FileHash -LiteralPath '%REQ%' -Algorithm SHA256).Hash" 2^>nul') do set "REQ_HASH=%%H"
set "OLD_HASH="
if exist "%HASHFILE%" set /p OLD_HASH=<"%HASHFILE%"

if not exist "%STAMP%" goto install_deps
if not exist "%~dp0.venv\Lib\site-packages\deepseek_harness" goto install_deps
if not defined REQ_HASH goto deps_ready
if /I "%REQ_HASH%"=="%OLD_HASH%" goto deps_ready

:install_deps
  echo Installing desktop-pet and DSH Agent dependencies. This can take several minutes...
  "%PY%" -m pip install -r "%REQ%"
  if errorlevel 1 (
    echo Failed to install requirements
    pause
    exit /b 1
  )
  echo ok>"%STAMP%"
  if defined REQ_HASH >"%HASHFILE%" echo %REQ_HASH%

:deps_ready

start "" /MIN "%PY%" "%~dp0launch.py"
exit /b 0
