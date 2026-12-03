<#
.SYNOPSIS
    生成干净、脱敏、可直接拷到其他 Windows 10/11 电脑运行的岛仔便携包（dist\daozai-portable）。
.DESCRIPTION
    - 自动复制最新版本 daozai.exe、桌宠帧序列素材（剔除无用 videos）、对话头像、
      Clash/Mihomo 内核与 GeoIP/GeoSite 数据、SenseVoice + Silero VAD 高精度语音模型与脚本；
    - 严格排除个人代理订阅（settings.json / allowances.json / providers / config.yaml / cache.db），确保不泄露隐私；
    - 生成便携版管理员启动脚本（用于代理 TUN 模式）、一键安装高精度语音环境脚本与使用说明。
#>
param(
    [string]$OutDir = "",
    [switch]$MakeZip
)

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
if (-not $OutDir) {
    $OutDir = Join-Path $project 'dist\daozai-portable'
}

$exe = Join-Path $project 'target\release\daozai.exe'
if (-not (Test-Path -LiteralPath $exe)) {
    throw "未找到发布版可执行文件：$exe（请先执行 cargo build --locked --release --bin daozai）"
}

Write-Host "[1/6] 准备输出目录：$OutDir"
if (Test-Path -LiteralPath $OutDir) {
    Remove-Item -Recurse -Force -LiteralPath $OutDir
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

Write-Host "[2/6] 复制 daozai.exe..."
Copy-Item -LiteralPath $exe -Destination (Join-Path $OutDir 'daozai.exe') -Force

Write-Host "[3/6] 复制桌宠角色帧序列与头像（跳过无用 videos 目录）..."
$srcChars = Join-Path $project 'assets\characters'
$dstChars = Join-Path $OutDir 'assets\characters'
if (Test-Path -LiteralPath $srcChars) {
    $rc = & robocopy $srcChars $dstChars /E /XD videos .git /XF *.tmp Thumbs.db .DS_Store /NFL /NDL /NJH /NJS /NC /NS
    if ($LASTEXITCODE -ge 8) { throw "复制 assets\characters 失败（robocopy exit=$LASTEXITCODE）" }
}
$srcAvatar = Join-Path $project 'characters\deepseek\avatar.webp'
if (Test-Path -LiteralPath $srcAvatar) {
    $dstAvatarDir = Join-Path $OutDir 'characters\deepseek'
    New-Item -ItemType Directory -Force -Path $dstAvatarDir | Out-Null
    Copy-Item -LiteralPath $srcAvatar -Destination (Join-Path $dstAvatarDir 'avatar.webp') -Force
}

Write-Host "[4/6] 复制代理内核与 Geo 数据（已脱敏，不含个人订阅与缓存）..."
$dstCore = Join-Path $OutDir 'clash_engine\core'
$dstData = Join-Path $OutDir 'clash_engine\data'
New-Item -ItemType Directory -Force -Path $dstCore, $dstData | Out-Null
foreach ($f in @('verge-mihomo.exe')) {
    $p = Join-Path $project "clash_engine\core\$f"
    if (Test-Path -LiteralPath $p) { Copy-Item -LiteralPath $p -Destination (Join-Path $dstCore $f) -Force }
}
foreach ($f in @('geoip.dat', 'geosite.dat')) {
    $p = Join-Path $project "clash_engine\data\$f"
    if (Test-Path -LiteralPath $p) { Copy-Item -LiteralPath $p -Destination (Join-Path $dstData $f) -Force }
}

Write-Host "[5/6] 复制高精度语音通话桥与模型（SenseVoiceSmall + Silero VAD）..."
$dstAssets = Join-Path $OutDir 'assets'
New-Item -ItemType Directory -Force -Path $dstAssets | Out-Null
$bridge = Join-Path $project 'assets\voice_bridge.py'
if (Test-Path -LiteralPath $bridge) {
    Copy-Item -LiteralPath $bridge -Destination (Join-Path $dstAssets 'voice_bridge.py') -Force
}
$srcVoiceModels = Join-Path $project 'assets\voice-models'
$dstVoiceModels = Join-Path $OutDir 'assets\voice-models'
if (Test-Path -LiteralPath $srcVoiceModels) {
    $rc = & robocopy $srcVoiceModels $dstVoiceModels /E /NFL /NDL /NJH /NJS /NC /NS
    if ($LASTEXITCODE -ge 8) { throw "复制 voice-models 失败（robocopy exit=$LASTEXITCODE）" }
}

Write-Host "[6/6] 生成便携启动脚本与使用说明..."
$adminPs1 = @'
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $project 'daozai.exe'
if (-not (Test-Path -LiteralPath $exe)) {
    $exe = Join-Path $project 'target\release\daozai.exe'
}
if (-not (Test-Path -LiteralPath $exe)) { throw '未找到 daozai.exe。' }

$admin = '-NoProfile -ExecutionPolicy Bypass -File "' + $MyInvocation.MyCommand.Path + '" -Elevated'
if ($args -notcontains '-Elevated') {
    Start-Process powershell.exe -Verb RunAs -ArgumentList $admin
    exit
}

Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'daozai.exe' -and $_.ExecutablePath -eq $exe
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }

Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'verge-mihomo.exe' -and
    ($_.ExecutablePath -like '*\clash_engine\core\verge-mihomo.exe')
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }

Start-Process -FilePath $exe -WorkingDirectory $project
'@
Set-Content -Path (Join-Path $OutDir 'start-daozai-admin.ps1') -Value $adminPs1 -Encoding UTF8

$startCmd = "@echo off`r`nsetlocal`r`ncd /d `"%~dp0`"`r`npowershell.exe -NoProfile -ExecutionPolicy Bypass -File `"%~dp0start-daozai-admin.ps1`"`r`nif errorlevel 1 pause`r`n"
[System.IO.File]::WriteAllText((Join-Path $OutDir '启动岛仔（管理员模式）.cmd'), $startCmd, [System.Text.Encoding]::GetEncoding(936))

$voiceSetupCmd = @"
@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo ============================================================
echo   岛仔高精度语音通话环境一键安装（SenseVoice + Edge-TTS）
echo ============================================================
echo.
where python >nul 2>nul
if errorlevel 1 (
    echo [错误] 未检测到 Python，请先安装 Python 3.10~3.13 并勾选 Add to PATH：
    echo        https://www.python.org/downloads/
    echo.
    echo 提示：不安装 Python 也可以直接使用岛仔，语音通话会自动回退为 Windows 自带语音引擎。
    pause
    exit /b 1
)
if not exist ".venv\Scripts\python.exe" (
    echo [1/2] 正在创建本地虚拟环境 .venv ...
    python -m venv .venv
    if errorlevel 1 (
        echo [错误] 创建 .venv 失败。
        pause
        exit /b 1
    )
)
echo [2/2] 正在安装 sherpa-onnx、sounddevice、numpy、edge-tts（清华源）...
".venv\Scripts\python.exe" -m pip install -i https://pypi.tuna.tsinghua.edu.cn/simple sherpa-onnx sounddevice numpy edge-tts
if errorlevel 1 (
    echo [错误] 依赖安装失败，请检查网络连接后重试。
    pause
    exit /b 1
)
echo.
echo [完成] 高精度语音环境已就绪！重启岛仔或在语音通话中点击“重试”即可生效。
pause
"@
[System.IO.File]::WriteAllText((Join-Path $OutDir '安装高精度语音环境.cmd'), $voiceSetupCmd, (New-Object System.Text.UTF8Encoding($false)))

$readme = @"
岛仔 + 小蓝鲸桌宠（Windows 便携绿色版）
========================================

一、如何启动
- 普通模式：直接双击 daozai.exe 即可运行（灵动岛、桌宠、AI 对话、系统代理均可用）。
- 管理员模式（需要开启代理 TUN 虚拟网卡时）：双击「启动岛仔（管理员模式）.cmd」。

二、首次配置说明（本包已彻底脱敏，不含原机隐私数据）
1. AI 对话：
   打开「岛仔设置 -> AI 对话」，填入你的 DeepSeek / OpenAI 兼容 API Key，或在本机登录 WorkBuddy 后切换为 WorkBuddy 后端。
2. 网络代理：
   打开「岛仔设置 -> 代理」，粘贴你的机场订阅链接或导入本地 Clash YAML 即可一键连接与测速。
3. 语音通话：
   - 开箱即用：无 Python 时自动使用 Windows 系统内置中文语音识别与朗读；
   - 高精度模式（推荐）：本包已内置 SenseVoiceSmall + Silero VAD 离线模型（assets\voice-models），
     若目标电脑装有 Python 3.10~3.13，双击一次「安装高精度语音环境.cmd」即可启用离线高精度中文/中英混合识别与 Edge 自然女声朗读。

三、快捷键
- 可在「岛仔设置 -> 快捷键」自定义全局快捷键，随时一键呼出设置窗口或 AI 对话窗口。
"@
Set-Content -Path (Join-Path $OutDir '使用说明.txt') -Value $readme -Encoding UTF8

if ($MakeZip) {
    $zipPath = "$OutDir.zip"
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -Force -LiteralPath $zipPath }
    Write-Host "正在压缩为：$zipPath ..."
    Compress-Archive -Path "$OutDir\*" -DestinationPath $zipPath -CompressionLevel Optimal
}

$totalBytes = (Get-ChildItem -LiteralPath $OutDir -Recurse -File | Measure-Object Length -Sum).Sum
Write-Host ("打包完成：{0}（共 {1:N1} MB）" -f $OutDir, ($totalBytes / 1MB))
