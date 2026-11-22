$ErrorActionPreference = 'Continue'
$log = @()
# Kill all python processes
Get-Process python, pythonw -ErrorAction SilentlyContinue | ForEach-Object {
    $log += "KILL PID=$($_.Id) PATH=$($_.Path)"
    Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Seconds 2
# Verify
$remaining = Get-Process python, pythonw -ErrorAction SilentlyContinue
if ($remaining) {
    $log += "STILL_RUNNING: $($remaining.Count)"
} else {
    $log += "ALL_PYTHON_KILLED"
}
# Clear all pycache under project
Get-ChildItem 'D:\code\dsh_codex_source' -Recurse -Directory -Filter '__pycache__' -ErrorAction SilentlyContinue | ForEach-Object {
    Remove-Item $_.FullName -Recurse -Force -ErrorAction SilentlyContinue
    $log += "CLEARED $($_.FullName)"
}
$log += "=== STARTING PET ==="
Start-Process -FilePath 'cmd.exe' -ArgumentList '/c cd /d D:\code\dsh_codex_source && run.bat' -WindowStyle Normal
$log += "STARTED"
$log | Out-File 'C:\Users\Administrator\Desktop\force_restart_result.txt' -Encoding utf8
