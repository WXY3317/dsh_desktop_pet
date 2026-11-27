@echo off
cd /d "%~dp0"
"%~dp0dsh_codex\.venv\Scripts\python.exe" "%~dp0launch_daozai_pet.py"
if errorlevel 1 pause
