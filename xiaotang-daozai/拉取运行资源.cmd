@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo ============================================================
echo   岛仔运行资源：默认准备仓库自带代理内核
echo ============================================================
echo.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\setup-assets.ps1" %*
if errorlevel 1 (
    echo.
    echo [失败] 如为私有仓库，请先执行 set GITHUB_TOKEN=你的Token 后重试，
    echo        或传入 -LocalDir "资源包文件夹路径" 进行离线安装。
    pause
    exit /b 1
)
echo.
pause
