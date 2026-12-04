$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $MyInvocation.MyCommand.Path
$builds = Join-Path $project 'target\local\builds'
$latest = Get-ChildItem -LiteralPath $builds -Directory -ErrorAction SilentlyContinue |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'daozai.exe') } |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1
$exe = if ($latest) {
    Join-Path $latest.FullName 'daozai.exe'
} else {
    Join-Path $project 'target\local\daozai.exe'
}
if (-not (Test-Path -LiteralPath $exe)) {
    $exe = Join-Path $project 'target\release\daozai.exe'
}
if (-not (Test-Path -LiteralPath $exe)) {
    $exe = Join-Path $project 'target\x86_64-pc-windows-msvc\release\daozai.exe'
}
$prebuilt = Join-Path $project 'prebuilt\daozai.exe'
if (-not (Test-Path -LiteralPath $exe)) { $exe = $prebuilt }
if (-not (Test-Path -LiteralPath $exe)) { throw 'Daozai executable not found.' }
if ($exe -eq $prebuilt) {
    $sumFile = Join-Path $project 'prebuilt\SHA256SUMS.txt'
    $expected = (Get-Content -LiteralPath $sumFile -Raw).Trim().Split(' ')[0]
    $actual = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    if ($actual -ne $expected) { throw 'Prebuilt executable checksum mismatch. Pull main again.' }
}
$admin = '-NoProfile -ExecutionPolicy Bypass -File "' + $MyInvocation.MyCommand.Path + '" -Elevated'
if ($args -notcontains '-Elevated') {
    Start-Process powershell.exe -Verb RunAs -ArgumentList $admin
    exit
}
$engineExe = Join-Path $project 'clash_engine\core\verge-mihomo.exe'
$engineConfig = Join-Path $project 'clash_engine\data\config.yaml'
if (-not (Test-Path -LiteralPath $engineExe) -or -not (Test-Path -LiteralPath $engineConfig)) {
    & (Join-Path $project 'scripts\setup-assets.ps1') -Only clash
    if (-not (Test-Path -LiteralPath $engineExe) -or -not (Test-Path -LiteralPath $engineConfig)) {
        throw 'Proxy engine setup failed.'
    }
}
Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'daozai.exe'
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'verge-mihomo.exe' -and
    ($_.ExecutablePath -like '*\clash_engine\core\verge-mihomo.exe')
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Process -FilePath $exe -WorkingDirectory $project
