@echo off
setlocal
cd /d "%~dp0"
set "PYW=%LOCALAPPDATA%\Programs\Python\Python311\pythonw.exe"
if exist "%PYW%" goto launch
for /f "delims=" %%i in ('where pythonw 2^>nul') do (
  set "PYW=%%i"
  goto launch
)
if exist "%LOCALAPPDATA%\Programs\Python\Python312\pythonw.exe" (
  set "PYW=%LOCALAPPDATA%\Programs\Python\Python312\pythonw.exe"
  goto launch
)
if exist "%LOCALAPPDATA%\Programs\Python\Python313\pythonw.exe" (
  set "PYW=%LOCALAPPDATA%\Programs\Python\Python313\pythonw.exe"
  goto launch
)
echo Python 3 not found. Install Python or use the desktop shortcut.
pause
exit /b 1
:launch
start "" "%PYW%" "%~dp0src\app.py"
exit /b 0
