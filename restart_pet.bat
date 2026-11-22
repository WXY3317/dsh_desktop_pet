@echo off
chcp 65001 >nul
echo === Restarting pet to load new code ===

echo Killing old pet processes...
taskkill /F /IM python.exe >nul 2>&1
taskkill /F /IM pythonw.exe >nul 2>&1
timeout /t 2 /nobreak >nul

echo Clearing Python cache...
if exist "D:\code\dsh_codex_source\pet\chat\__pycache__" rd /s /q "D:\code\dsh_codex_source\pet\chat\__pycache__"
if exist "D:\code\dsh_codex_source\pet\__pycache__" rd /s /q "D:\code\dsh_codex_source\pet\__pycache__"

echo Starting pet...
cd /d D:\code\dsh_codex_source
start "" cmd /k run.bat

echo Done. Pet should restart in a few seconds.
timeout /t 3 /nobreak >nul
