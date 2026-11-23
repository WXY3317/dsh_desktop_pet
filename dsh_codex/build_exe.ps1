# ============================================================
# dsh_codex 桌宠 onedir 打包脚本（含 DSH Agent 后端）
# 用法（项目根目录）：
#   powershell -ExecutionPolicy Bypass -File .\build_exe.ps1
# 产物：dist-onedir\dsh-codex-pet\  +  dsh-codex-pet-portable.zip
# ============================================================
$ErrorActionPreference = 'Continue'
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'

Write-Host "=== dsh_codex onedir build ===" -ForegroundColor Cyan

# ---------- 前置检查：始终用全局 python（打包工具链装在这里） ----------
$py = 'python'
& $py -m pip show pyinstaller deepseek-harness-sdk 2>$null | Out-Null
if ($LASTEXITCODE -ne 0) {
    Write-Host "Installing PyInstaller and DSH SDK ..." -ForegroundColor Yellow
    & $py -m pip install pyinstaller "deepseek-harness-sdk>=0.2.0rc1"
    if ($LASTEXITCODE -ne 0) { throw "pip install failed" }
}

# ---------- 收集 DSH 运行时数据 ----------
$runtimeDir = & $py -c "import os,deepseek_harness_runtime as r; print(os.path.dirname(r.__file__))"
Write-Host "DSH runtime package: $runtimeDir" -ForegroundColor Gray

# ---------- rapidocr 配置 ----------
$rapidocrDir = & $py -c "import os,rapidocr,pathlib; print(os.path.dirname(rapidocr.__file__))"
Write-Host "rapidocr package: $rapidocrDir" -ForegroundColor Gray
$rapidocrData = @()
foreach ($f in @('config.yaml', 'default_models.yaml')) {
    if (Test-Path (Join-Path $rapidocrDir $f)) {
        $rapidocrData += "--add-data", "$rapidocrDir\$f;rapidocr"
    }
}

# ---------- 排除互斥/臃肿依赖 ----------
$excludes = @()
foreach ($m in @('OpenGL','PyQt5','PyQt6','PySide2','torch','transformers','datasets',
                 'langchain','langchain_core','pandas','numba','pyarrow','polars',
                 'spacy','playwright','sympy','fsspec','matplotlib','IPython',
                 'jupyter_core','jupyter_client','zmq','django','hypothesis')) {
    $excludes += "--exclude-module", $m
}

# ---------- 主打包 ----------
Write-Host "Running PyInstaller (this takes a while) ..." -ForegroundColor Yellow
& $py -m PyInstaller --noconfirm --clean --onedir --windowed --noupx `
    --name dsh-codex-pet `
    --distpath dist-onedir `
    --workpath build-onedir `
    --icon assets\icon.ico `
    --collect-all imageio_ffmpeg `
    --collect-all certifi `
    --collect-all PySide6.QtMultimedia `
    --collect-all edge_tts `
    --collect-all aiofiles `
    --collect-all tzdata `
    --collect-all psutil `
    --collect-all keyring `
    --collect-all win32ctypes `
    --collect-all deepseek_harness `
    --collect-all deepseek_harness_runtime `
    --collect-all pydantic `
    --add-data "assets;assets" `
    --add-data "characters;characters" `
    --add-data "pet\persona_presets;pet\persona_presets" `
    --add-data "pet\menu_templates;pet\menu_templates" `
    --add-data "pet\chat\*.qss;pet\chat" `
    --add-data "resources\presentmon;resources\presentmon" `
    --add-data "resources\rapidocr_models;resources\rapidocr_models" `
    --add-data "integrations;integrations" `
    --add-data "tools;tools" `
    --add-data "LICENSE-dsh-pet.txt;." `
    --add-data "LICENSE-crosspet.txt;." `
    --add-data "THIRD_PARTY_NOTICES.md;." `
    --add-data "README.md;." `
    @rapidocrData `
    --hidden-import pet.screen_capture.ocr `
    --hidden-import pet.screen_capture.ocr_worker `
    --hidden-import pet.chat.dsh_provider `
    @excludes `
    packaging\pet_entry.py
if ($LASTEXITCODE -ne 0) { throw "PyInstaller failed: $LASTEXITCODE" }

# ---------- 验证关键文件 ----------
$appDir = Join-Path $root 'dist-onedir\dsh-codex-pet'
if (-not (Test-Path $appDir)) { throw "Build output missing: $appDir" }
$exe = Join-Path $appDir 'dsh-codex-pet.exe'
if (-not (Test-Path $exe)) { throw "exe missing: $exe" }

# 检查 DSH 运行时是否被收集
$dshRt = Join-Path $appDir '_internal\deepseek_harness_runtime\runtime'
if (-not (Test-Path $dshRt)) {
    Write-Host "WARNING: DSH runtime not found in bundle at $dshRt" -ForegroundColor Yellow
} else {
    Write-Host "DSH runtime bundled OK" -ForegroundColor Green
}

# ---------- 打 zip ----------
Write-Host "Creating portable zip ..." -ForegroundColor Yellow
$zipPath = Join-Path $root 'dsh-codex-pet-portable.zip'
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
Compress-Archive -Path "$appDir\*" -DestinationPath $zipPath
Write-Host "Done." -ForegroundColor Green
Write-Host "  exe: $exe"
Write-Host "  zip: $zipPath  ($([math]::Round((Get-Item $zipPath).Length/1MB,1)) MB)"
