@echo off
setlocal EnableExtensions
cd /d "%~dp0"

set "QT_PLUGIN_PATH="
set "QT_QPA_PLATFORM_PLUGIN_PATH="
set "QT_QPA_PLATFORM="

set "PY=%~dp0.venv\Scripts\python.exe"
set "REQ=%~dp0requirements.txt"
set "STAMP=%~dp0.venv\.deps-ok"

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

if not exist "%STAMP%" (
  echo Installing desktop-pet dependencies. This can take several minutes...
  "%PY%" -m pip install -r "%REQ%"
  if errorlevel 1 (
    echo Failed to install requirements
    pause
    exit /b 1
  )
  echo ok>"%STAMP%"
)

start "" /MIN "%PY%" "%~dp0launch.py"
exit /b 0
