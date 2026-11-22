$ErrorActionPreference = 'Continue'
$log = @()
$log += '=== BEFORE KILL ==='
Get-CimInstance Win32_Process -Filter "Name='python.exe' OR Name='pythonw.exe'" | ForEach-Object {
    $log += "PID=$($_.ProcessId) START=$($_.CreationDate)"
    $log += "  CMD=$($_.CommandLine)"
    $log += "  OWNER=$((Invoke-CimMethod -InputObject $_ -MethodName GetOwner).User)"
    Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Seconds 3
$log += '=== AFTER KILL ==='
$after = @(Get-CimInstance Win32_Process -Filter "Name='python.exe' OR Name='pythonw.exe'")
if ($after.Count -eq 0) {
    $log += 'ALL_PYTHON_GONE'
} else {
    $after | ForEach-Object { $log += "STILL PID=$($_.ProcessId) OWNER=$((Invoke-CimMethod -InputObject $_ -MethodName GetOwner).User) CMD=$($_.CommandLine)" }
}
$log | Out-File 'C:\Users\Administrator\Desktop\kill_verify_result.txt' -Encoding utf8
