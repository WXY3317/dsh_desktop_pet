$ErrorActionPreference = 'Continue'
$root = 'g:\dsh_codex\dsh_codex'
$log = @()
$log += '=== KILL ==='
Get-CimInstance Win32_Process -Filter "Name='python.exe' OR Name='pythonw.exe'" | ForEach-Object {
    $cmd = $_.CommandLine
    # Only kill pet processes (launch.py or pet module), not other python work
    if ($cmd -match 'launch\.py|pet[\\/]__main__|dsh_codex') {
        $log += "KILL PID=$($_.ProcessId) CMD=$cmd"
        Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
    } else {
        $log += "KEEP PID=$($_.ProcessId) CMD=$cmd"
    }
}
Start-Sleep -Seconds 2
# clear cache
Get-ChildItem "$root\pet" -Recurse -Directory -Filter '__pycache__' -ErrorAction SilentlyContinue | ForEach-Object {
    Remove-Item $_.FullName -Recurse -Force -ErrorAction SilentlyContinue
}
$log += '=== START ==='
$venv = "$root\.venv\Scripts\python.exe"
if (-not (Test-Path $venv)) { $venv = 'python' }
$log += "USING $venv"
Start-Process -FilePath $venv -ArgumentList "`"$root\launch.py`"" -WorkingDirectory $root
$log += 'STARTED'
$log | Out-File 'G:\dsh_codex\restart_local_result.txt' -Encoding utf8
