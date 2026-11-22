@echo off
chcp 65001 >nul
echo === Kill old pet ===
taskkill /F /IM python.exe >nul 2>&1
taskkill /F /IM pythonw.exe >nul 2>&1
timeout /t 3 /nobreak >nul

echo === Clear cache ===
for /d /r "D:\code\dsh_codex_source\pet" %%d in (__pycache__) do @if exist "%%d" rd /s /q "%%d" 2>nul

echo === Verify code version ===
"D:\code\dsh_codex_source\.venv\Scripts\python.exe" C:\Users\Administrator\Desktop\dsh_module_check.py

echo === Start pet (venv python, full path) ===
start "" "D:\code\dsh_codex_source\.venv\Scripts\python.exe" "D:\code\dsh_codex_source\launch.py"

echo === Done. Wait 5s, then open Settings ===
timeout /t 5 /nobreak >nul
