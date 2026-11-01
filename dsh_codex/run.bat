@echo off
setlocal EnableExtensions
cd /d "%~dp0"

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
  if errorlevel 1 (
    echo Python was not found on PATH.
    pause
    exit /b 1
  )
  python -m venv .venv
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
if not defined REQ_HASH goto deps_ready
if /I "%REQ_HASH%"=="%OLD_HASH%" goto deps_ready

:install_deps
  echo Installing desktop-pet dependencies. This can take several minutes...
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
