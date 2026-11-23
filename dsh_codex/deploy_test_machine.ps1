# ============================================================
# Desktop Pet + DSH test-machine deployment script
# Run on 192.168.5.32: powershell -ExecutionPolicy Bypass -File .\deploy_test_machine.ps1
# NOTE: ASCII-only to avoid PowerShell 5.1 GBK encoding issues.
# ============================================================
$ErrorActionPreference = 'Stop'
$env:PYTHONUTF8 = '1'
$env:PYTHONIOENCODING = 'utf-8'
$ProjectDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $ProjectDir

Write-Host "=== Pet + DSH Deployment ===" -ForegroundColor Cyan
Write-Host "Project dir: $ProjectDir"

# ---------- 1. Check Python ----------
Write-Host "`n[1/4] Checking Python ..." -ForegroundColor Yellow
$pythonCmd = $null
foreach ($candidate in @('py', 'python', 'python3')) {
    try {
        $ver = & $candidate --version 2>&1
        if ($ver -match 'Python (\d+)\.(\d+)') {
            $major = [int]$matches[1]; $minor = [int]$matches[2]
            if ($major -gt 3 -or ($major -eq 3 -and $minor -ge 10)) {
                $pythonCmd = $candidate
                Write-Host "  Found $candidate -> $ver" -ForegroundColor Green
                break
            }
        }
    } catch {}
}
if (-not $pythonCmd) {
    Write-Host "  Python 3.10+ not found. Install from:" -ForegroundColor Red
    Write-Host "  https://www.python.org/downloads/" -ForegroundColor Red
    Write-Host "  Remember to check 'Add Python to PATH' during install." -ForegroundColor Red
    exit 1
}

# ---------- 2. Create venv ----------
$venvPython = Join-Path $ProjectDir '.venv\Scripts\python.exe'
if (-not (Test-Path $venvPython)) {
    Write-Host "`n[2/4] Creating virtual environment .venv ..." -ForegroundColor Yellow
    & $pythonCmd -m venv .venv
    if ($LASTEXITCODE -ne 0) { Write-Host "  Failed to create venv" -ForegroundColor Red; exit 1 }
    Write-Host "  venv created" -ForegroundColor Green
} else {
    Write-Host "`n[2/4] .venv already exists, skipping" -ForegroundColor Gray
}

# ---------- 3. Install dependencies ----------
Write-Host "`n[3/4] Installing Python dependencies (5-10 min first time) ..." -ForegroundColor Yellow
& $venvPython -m pip install --upgrade pip -q
& $venvPython -m pip install -r requirements.txt
if ($LASTEXITCODE -ne 0) { Write-Host "  Dependency install failed" -ForegroundColor Red; exit 1 }

Write-Host "  Ensuring DeepSeek Harness SDK (with bundled runtime) ..." -ForegroundColor Yellow
& $venvPython -m pip install "deepseek-harness-sdk>=0.2.0rc1"
if ($LASTEXITCODE -ne 0) {
    Write-Host "  SDK install failed. You can set SDK source dir in pet settings later." -ForegroundColor Yellow
} else {
    Write-Host "  DSH SDK installed" -ForegroundColor Green
}

# ---------- 4. Config hints ----------
Write-Host "`n[4/4] Config check ..." -ForegroundColor Yellow
if (-not $env:DEEPSEEK_API_KEY) {
    Write-Host "  DEEPSEEK_API_KEY env var not set." -ForegroundColor Yellow
    Write-Host "  After starting pet, set API key in Settings -> AI -> API Key." -ForegroundColor Yellow
}

Write-Host "`n=== Deployment complete ===" -ForegroundColor Cyan
Write-Host "Start pet: double-click run.bat" -ForegroundColor Green
Write-Host "`nFirst-time DSH setup:" -ForegroundColor Cyan
Write-Host "  1. Start pet -> Settings -> AI" -ForegroundColor White
Write-Host "  2. Add/Edit Provider -> Backend = 'DSH Agent'" -ForegroundColor White
Write-Host "  3. Workspace = a test folder (e.g. D:\DSHTest)" -ForegroundColor White
Write-Host "  4. Permission = workspace-write" -ForegroundColor White
Write-Host "  5. API Key = your DeepSeek key" -ForegroundColor White
Write-Host "  6. Click 'Test Connection', then Save" -ForegroundColor White
Write-Host "`nNOTE: DSH controls THIS test machine, your own PC is isolated." -ForegroundColor Magenta
