$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $MyInvocation.MyCommand.Path
$builds = Join-Path $project 'target\acceptance\builds'
$latest = Get-ChildItem -LiteralPath $builds -Directory -ErrorAction SilentlyContinue |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'daozai.exe') } |
    Sort-Object LastWriteTime -Descending |
    Select-Object -First 1
$exe = if ($latest) {
    Join-Path $latest.FullName 'daozai.exe'
} else {
    Join-Path $project 'target\acceptance\daozai.exe'
}
if (-not (Test-Path -LiteralPath $exe)) {
    $exe = Join-Path $project 'target\release\daozai.exe'
}
if (-not (Test-Path -LiteralPath $exe)) {
    $exe = Join-Path $project 'target\x86_64-pc-windows-msvc\release\daozai.exe'
}
if (-not (Test-Path -LiteralPath $exe)) { throw 'Daozai executable not found.' }
$admin = '-NoProfile -ExecutionPolicy Bypass -File "' + $MyInvocation.MyCommand.Path + '" -Elevated'
if ($args -notcontains '-Elevated') {
    Start-Process powershell.exe -Verb RunAs -ArgumentList $admin
    exit
}
Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'daozai.exe'
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'verge-mihomo.exe' -and
    ($_.ExecutablePath -like '*\clash_engine\core\verge-mihomo.exe')
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Process -FilePath $exe -WorkingDirectory $project
