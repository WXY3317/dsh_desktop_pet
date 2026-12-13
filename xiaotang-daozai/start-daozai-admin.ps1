$ErrorActionPreference = 'Stop'
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
$isAdmin = $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    if ($args -contains '-Elevated') {
        throw 'Administrator privileges are required to start Daozai with TUN support.'
    }
    $admin = '-NoProfile -ExecutionPolicy Bypass -File "' + $MyInvocation.MyCommand.Path + '" -Elevated'
    Start-Process powershell.exe -Verb RunAs -ArgumentList $admin
    exit 0
}
$project = Split-Path -Parent $MyInvocation.MyCommand.Path
$candidates = @()
$builds = Join-Path $project 'target\local\builds'
if (Test-Path -LiteralPath $builds) {
    $candidates += Get-ChildItem -LiteralPath $builds -Directory -ErrorAction SilentlyContinue |
        ForEach-Object { Join-Path $_.FullName 'daozai.exe' }
}
$candidates += @(
    (Join-Path $project 'target\local\daozai.exe'),
    (Join-Path $project 'target\release\daozai.exe'),
    (Join-Path $project 'target\x86_64-pc-windows-msvc\release\daozai.exe')
)
$latestExe = $candidates |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    ForEach-Object { Get-Item -LiteralPath $_ } |
    Sort-Object LastWriteTimeUtc -Descending |
    Select-Object -First 1
$prebuilt = Join-Path $project 'prebuilt\daozai.exe'
$exe = if ($latestExe) { $latestExe.FullName } else { $prebuilt }
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'Daozai executable not found.' }
if ($exe -eq $prebuilt) {
    $sumFile = Join-Path $project 'prebuilt\SHA256SUMS.txt'
    $expected = (Get-Content -LiteralPath $sumFile -Raw).Trim().Split(' ')[0]
    $actual = (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash
    if ($actual -ne $expected) { throw 'Prebuilt executable checksum mismatch. Pull main again.' }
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
