$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
$secure = Read-Host 'GitHub Release PAT' -AsSecureString
if (-not $secure -or $secure.Length -eq 0) { throw 'Token cannot be empty.' }

$dir = Join-Path $project '.secrets'
New-Item -ItemType Directory -Path $dir -Force | Out-Null
$path = Join-Path $dir 'github-release-token.dpapi'
$encrypted = ConvertFrom-SecureString $secure
[IO.File]::WriteAllText($path, $encrypted, [Text.Encoding]::ASCII)
Write-Host "Encrypted token saved locally: $path"
