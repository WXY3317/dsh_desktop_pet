function Get-LocalReleaseToken {
    param([string]$Project)

    $path = Join-Path $Project '.secrets\github-release-token.dpapi'
    if (-not (Test-Path -LiteralPath $path)) { return '' }

    try {
        $encrypted = (Get-Content -LiteralPath $path -Raw).Trim()
        $secure = ConvertTo-SecureString $encrypted -ErrorAction Stop
        $ptr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
        try {
            return [Runtime.InteropServices.Marshal]::PtrToStringBSTR($ptr)
        } finally {
            [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($ptr)
        }
    } catch {
        Write-Warning 'Local GitHub token could not be decrypted for this Windows user.'
        return ''
    }
}
