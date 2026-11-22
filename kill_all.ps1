Get-Process python, pythonw -ErrorAction SilentlyContinue | ForEach-Object {
    Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Seconds 2
$remaining = @(Get-Process python, pythonw -ErrorAction SilentlyContinue)
$result = if ($remaining.Count -eq 0) { "ALL_KILLED" } else { "REMAINING=$($remaining.Count)" }
$result | Out-File 'C:\Users\Administrator\Desktop\kill_result.txt' -Encoding utf8
