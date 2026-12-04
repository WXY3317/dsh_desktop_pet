<#
.SYNOPSIS
    新设备克隆仓库后，默认安装随仓库提供的代理内核；其他资源按需从 GitHub Release 或本地目录安装。
.DESCRIPTION
    自动下载并解压以下脱敏运行资产到 xiaotang-daozai\：
      - clash      : Mihomo 代理内核、GeoIP/GeoSite 及默认脱敏配置模板（不覆盖已有个人配置）
      - characters : AI 联动角色外观与对话头像（characters/）
      - pet        : 桌宠角色帧序列与 manifest（assets/characters/shenshen/）
      - voice      : SenseVoiceSmall + Silero VAD 离线高精度语音模型（assets/voice-models/）
.EXAMPLE
    .\scripts\setup-assets.ps1
.EXAMPLE
    .\scripts\setup-assets.ps1 -Mirror "https://gh-proxy.com/"
.EXAMPLE
    .\scripts\setup-assets.ps1 -Only clash,pet
.EXAMPLE
    .\scripts\setup-assets.ps1 -LocalDir "E:\daozai-release-assets"
.EXAMPLE
    .\scripts\setup-assets.ps1 -InstallVoiceEnv
#>
param(
    [string]$Repo = "WXY3317/dsh_desktop_pet",
    [string]$Tag = "assets-v1",
    [string[]]$Only = @("clash"),
    [switch]$SkipVoice,
    [switch]$Force,
    [string]$Mirror = "",
    [string]$LocalDir = "",
    [string]$Token = "",
    [string]$TargetDir = "",
    [switch]$InstallVoiceEnv
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$project = if ($TargetDir) { $TargetDir } else { Split-Path -Parent $PSScriptRoot }
$tokenProject = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'release-auth.ps1')
$bundledClashDir = Join-Path (Split-Path -Parent $PSScriptRoot) 'resources\clash'
New-Item -ItemType Directory -Force -Path $project | Out-Null

# 兼容逗号分隔的 -Only "clash,pet"
$selected = @()
foreach ($item in $Only) {
    foreach ($part in ($item -split ',')) {
        $k = $part.Trim().ToLowerInvariant()
        if ($k) { $selected += $k }
    }
}
if ($SkipVoice) {
    $selected = $selected | Where-Object { $_ -ne 'voice' }
}

$packages = [ordered]@{
    clash = @{
        File = 'daozai-assets-clash.zip'
        Marker = 'clash_engine\core\verge-mihomo.exe'
        Desc = '代理内核与 Geo 数据'
    }
    characters = @{
        File = 'daozai-assets-characters.zip'
        Marker = 'characters\deepseek\avatar.webp'
        Desc = 'AI 联动外观与头像'
    }
    pet = @{
        File = 'daozai-assets-pet-shenshen.zip'
        Marker = 'assets\characters\shenshen\frameseq'
        Desc = '桌宠帧序列素材'
    }
    voice = @{
        File = 'daozai-assets-voice.zip'
        Marker = 'assets\voice-models\silero_vad.onnx'
        Desc = '离线高精度语音模型'
    }
}

foreach ($k in $selected) {
    if (-not $packages.Contains($k)) {
        throw "未知资源包名称：$k（可选：clash, characters, pet, voice）"
    }
}

if (-not $Token) {
    $Token = $env:GITHUB_TOKEN
    if (-not $Token) { $Token = $env:GH_TOKEN }
    if (-not $Token) { $Token = Get-LocalReleaseToken -Project $tokenProject }
}
if (-not $Token -and -not $LocalDir -and (($selected | Where-Object { $_ -ne 'clash' }).Count -gt 0 -or -not (Test-Path -LiteralPath (Join-Path $bundledClashDir 'daozai-assets-clash.zip')))) {
    try {
        $psi = New-Object System.Diagnostics.ProcessStartInfo
        $psi.FileName = "git"
        $psi.Arguments = "credential fill"
        $psi.RedirectStandardInput = $true
        $psi.RedirectStandardOutput = $true
        $psi.RedirectStandardError = $true
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $p = [System.Diagnostics.Process]::Start($psi)
        $p.StandardInput.Write("protocol=https`nhost=github.com`n`n")
        $p.StandardInput.Close()
        if ($p.WaitForExit(4000) -and $p.ExitCode -eq 0) {
            $credOut = $p.StandardOutput.ReadToEnd()
            if ($credOut -match '(?m)^password=(.+)$') {
                $Token = $Matches[1].Trim()
            }
        } elseif (-not $p.HasExited) {
            $p.Kill()
        }
    } catch {}
}

$cacheDir = Join-Path $project 'dist\.asset-cache'
New-Item -ItemType Directory -Force -Path $cacheDir | Out-Null

$releaseAssetsByName = @{}
$useGhCli = $false
if (-not $LocalDir -and (($selected | Where-Object { $_ -ne 'clash' }).Count -gt 0 -or -not (Test-Path -LiteralPath (Join-Path $bundledClashDir 'daozai-assets-clash.zip')))) {
    if (-not $Token -and (Get-Command gh -ErrorAction SilentlyContinue)) {
        & gh auth status *> $null
        if ($LASTEXITCODE -eq 0) {
            $useGhCli = $true
        }
    }
    if (-not $Token -and -not $useGhCli -and -not [Console]::IsInputRedirected) {
        Write-Host '需要访问 GitHub Release。私有仓库请粘贴有读取权限的 PAT；输入不会显示，也不会保存。'
        $secureToken = Read-Host 'GitHub PAT（直接回车尝试匿名下载）' -AsSecureString
        if ($secureToken -and $secureToken.Length -gt 0) {
            $tokenPtr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secureToken)
            try {
                $Token = [Runtime.InteropServices.Marshal]::PtrToStringBSTR($tokenPtr)
            } finally {
                [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($tokenPtr)
            }
        }
    }
    if ($Token) {
        $apiHeaders = @{
            Authorization = "Bearer $Token"
            Accept = "application/vnd.github+json"
            "User-Agent" = "daozai-asset-setup"
            "X-GitHub-Api-Version" = "2022-11-28"
        }
        Write-Host "正在通过 GitHub API 查询 Release ($Repo @ $Tag)..."
        $rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$Tag" -Headers $apiHeaders -Method Get -TimeoutSec 30
        foreach ($a in $rel.assets) {
            $releaseAssetsByName[$a.name] = $a
        }
    }
}

function Get-AssetFile {
    param([string]$FileName, [switch]$Optional)
    if ($LocalDir) {
        $lp = Join-Path $LocalDir $FileName
        if (Test-Path -LiteralPath $lp) { return $lp }
        if ($Optional) { return $null }
        throw "在本地目录未找到文件：$lp"
    }

    if ($FileName -eq 'daozai-assets-clash.zip') {
        $bundled = Join-Path $bundledClashDir $FileName
        if (Test-Path -LiteralPath $bundled) { return $bundled }
    }

    $dst = Join-Path $cacheDir $FileName
    if (-not $Force -and (Test-Path -LiteralPath $dst) -and (Get-Item -LiteralPath $dst).Length -gt 0) {
        return $dst
    }

    if ($useGhCli) {
        Write-Host "  [gh] 下载 $FileName ..."
        & gh release download $Tag --repo $Repo --pattern $FileName --dir $cacheDir --clobber
        if ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $dst)) {
            return $dst
        }
        if ($Optional) { return $null }
        throw "gh release download 失败：$FileName"
    }

    if ($Token) {
        if (-not $releaseAssetsByName.ContainsKey($FileName)) {
            if ($Optional) { return $null }
            throw "Release $Tag 中未找到附件：$FileName"
        }
        $asset = $releaseAssetsByName[$FileName]
        Write-Host "  [API] 下载 $FileName ..."
        if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
            $cfgFile = Join-Path $env:TEMP ("daozai-curl-dl-" + [guid]::NewGuid().ToString("N") + ".cfg")
            try {
                $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
                $cfgContent = "header = `"Authorization: Bearer $Token`"`nheader = `"Accept: application/octet-stream`"`nheader = `"User-Agent: daozai-asset-setup`"`n"
                [System.IO.File]::WriteAllText($cfgFile, $cfgContent, $utf8NoBom)
                # 先不带 -L 请求 GitHub Asset API 获取 302 预签名 S3 直链，避免把 Authorization 头带给 S3 触发 400
                $hdrOut = & curl.exe -sS -I -K $cfgFile $asset.url
                $signedUrl = ($hdrOut | Where-Object { $_ -match '^location:\s*(.+)$' } | Select-Object -First 1) -replace '^location:\s*', ''
                $signedUrl = if ($signedUrl) { $signedUrl.Trim() } else { "" }
                if ($signedUrl) {
                    & curl.exe -fL --retry 3 --retry-delay 2 --progress-bar -o $dst $signedUrl
                } else {
                    & curl.exe -fL --retry 3 --retry-delay 2 --progress-bar -K $cfgFile -o $dst $asset.url
                }
                if ($LASTEXITCODE -ne 0) { throw "curl exit=$LASTEXITCODE" }
            } finally {
                Remove-Item -LiteralPath $cfgFile -Force -ErrorAction SilentlyContinue
            }
        } else {
            $headers = @{
                Authorization = "Bearer $Token"
                Accept = "application/octet-stream"
                "User-Agent" = "daozai-asset-setup"
            }
            Invoke-WebRequest -Uri $asset.url -Headers $headers -OutFile $dst -TimeoutSec 1800
        }
        return $dst
    }

    $rawUrl = "https://github.com/$Repo/releases/download/$Tag/$FileName"
    $url = if ($Mirror) { ($Mirror.TrimEnd('/') + '/' + $rawUrl) } else { $rawUrl }
    Write-Host "  [HTTP] 下载 $FileName ..."
    try {
        if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
            & curl.exe -fL --retry 3 --retry-delay 2 --progress-bar -o $dst $url
            if ($LASTEXITCODE -ne 0) { throw "curl exit=$LASTEXITCODE" }
        } else {
            Invoke-WebRequest -Uri $url -OutFile $dst -TimeoutSec 1800
        }
        return $dst
    } catch {
        if (Test-Path -LiteralPath $dst) { Remove-Item -LiteralPath $dst -Force -ErrorAction SilentlyContinue }
        if ($Optional) { return $null }
        throw "下载 $FileName 失败：$url`n如果这是私有仓库，请先登录 gh CLI，或设置 `$env:GITHUB_TOKEN 后重跑；也可使用 -LocalDir 指定离线包目录。原始错误：$_"
    }
}

# 读取 SHA256SUMS.txt（存在时自动校验）
$expectedHashes = @{}
$onlyBundledClash = $selected.Count -eq 1 -and $selected[0] -eq 'clash' -and -not $LocalDir -and (Test-Path -LiteralPath (Join-Path $bundledClashDir 'daozai-assets-clash.zip'))
$sumsPath = if ($onlyBundledClash) { Join-Path $bundledClashDir 'SHA256SUMS.txt' } else { Get-AssetFile -FileName 'SHA256SUMS.txt' -Optional }
if ($sumsPath -and (Test-Path -LiteralPath $sumsPath)) {
    foreach ($line in (Get-Content -LiteralPath $sumsPath -Encoding UTF8)) {
        if ($line -match '^\s*([0-9a-fA-F]{64})\s+\*?(.+?)\s*$') {
            $expectedHashes[$Matches[2]] = $Matches[1].ToLowerInvariant()
        }
    }
    Write-Host "已加载校验清单：SHA256SUMS.txt（$($expectedHashes.Count) 项）"
}
if (-not $LocalDir -and (Test-Path -LiteralPath (Join-Path $bundledClashDir 'daozai-assets-clash.zip'))) {
    $bundledSum = (Get-Content -LiteralPath (Join-Path $bundledClashDir 'SHA256SUMS.txt') -Raw).Trim()
    if ($bundledSum -match '^([0-9a-fA-F]{64})\s+daozai-assets-clash\.zip$') {
        $expectedHashes['daozai-assets-clash.zip'] = $Matches[1].ToLowerInvariant()
    } else {
        throw '仓库内代理内核校验清单格式错误。'
    }
}

Write-Host "目标项目目录：$project"
foreach ($k in $selected) {
    $pkg = $packages[$k]
    $markerPath = Join-Path $project $pkg.Marker
    if (-not $Force -and (Test-Path -LiteralPath $markerPath)) {
        Write-Host "[跳过] $k（$($pkg.Desc)）已存在：$markerPath"
        continue
    }

    Write-Host "[安装] $k（$($pkg.Desc)）..."
    $zipPath = Get-AssetFile -FileName $pkg.File
    if ($expectedHashes.ContainsKey($pkg.File)) {
        $actual = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expectedHashes[$pkg.File]) {
            throw "校验失败：$($pkg.File) SHA256 不匹配（期望 $($expectedHashes[$pkg.File])，实际 $actual），请加 -Force 重新下载。"
        }
        Write-Host "  SHA256 校验通过。"
    }

    Write-Host "  正在解压 $($pkg.File) ..."
    & tar.exe -x -f $zipPath -C $project
    if ($LASTEXITCODE -ne 0) {
        throw "解压失败：$zipPath (exit=$LASTEXITCODE)"
    }
}

# 若拉取了代理包，用脱敏模板初始化缺失的配置文件（绝不覆盖已有配置）
if ($selected -contains 'clash') {
    $cfgTpl = Join-Path $project 'clash_engine\data\config.template.yaml'
    $cfgDst = Join-Path $project 'clash_engine\data\config.yaml'
    $setTpl = Join-Path $project 'clash_engine\settings.template.json'
    $setDst = Join-Path $project 'clash_engine\settings.json'
    $missingTemplates = @()
    if (-not (Test-Path -LiteralPath $cfgDst) -and -not (Test-Path -LiteralPath $cfgTpl)) {
        $missingTemplates += 'clash_engine/data/config.template.yaml'
    }
    if (-not (Test-Path -LiteralPath $setDst) -and -not (Test-Path -LiteralPath $setTpl)) {
        $missingTemplates += 'clash_engine/settings.template.json'
    }
    if ($missingTemplates.Count -gt 0) {
        $zipPath = Get-AssetFile -FileName $packages.clash.File
        if ($expectedHashes.ContainsKey($packages.clash.File)) {
            $actual = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($actual -ne $expectedHashes[$packages.clash.File]) { throw '代理内核资源包 SHA256 校验失败。' }
        }
        & tar.exe -x -f $zipPath -C $project @missingTemplates
        if ($LASTEXITCODE -ne 0) { throw '从代理内核资源包恢复配置模板失败。' }
    }
    if ((Test-Path -LiteralPath $cfgTpl) -and -not (Test-Path -LiteralPath $cfgDst)) {
        Copy-Item -LiteralPath $cfgTpl -Destination $cfgDst -Force
        Write-Host "[初始化] 已生成默认代理配置：$cfgDst"
    }
    if ((Test-Path -LiteralPath $setTpl) -and -not (Test-Path -LiteralPath $setDst)) {
        Copy-Item -LiteralPath $setTpl -Destination $setDst -Force
        Write-Host "[初始化] 已生成默认代理设置：$setDst"
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $project 'clash_engine\data\providers') | Out-Null
}

if ($InstallVoiceEnv) {
    $venvPy = Join-Path $project '.venv\Scripts\python.exe'
    if (-not (Test-Path -LiteralPath $venvPy)) {
        $py = Get-Command python -ErrorAction SilentlyContinue
        if (-not $py) {
            throw "未检测到 Python，请先安装 Python 3.10~3.13 并勾选 Add to PATH。"
        }
        Write-Host "[语音环境] 正在创建 .venv ..."
        & python -m venv (Join-Path $project '.venv')
        if ($LASTEXITCODE -ne 0) { throw "创建 .venv 失败" }
    }
    Write-Host "[语音环境] 正在安装 sherpa-onnx、sounddevice、numpy、edge-tts ..."
    & $venvPy -m pip install -i https://pypi.tuna.tsinghua.edu.cn/simple sherpa-onnx sounddevice numpy edge-tts
    if ($LASTEXITCODE -ne 0) { throw "语音依赖安装失败" }
}

Write-Host ""
Write-Host "============================================================"
Write-Host "  全部运行资源已准备就绪！"
Write-Host "  下一步："
if (Test-Path -LiteralPath (Join-Path $project 'prebuilt\daozai.exe')) {
    Write-Host "    1. 无需编译：双击 xiaotang-daozai\启动岛仔.cmd"
} else {
    Write-Host "    1. 编译：在 xiaotang-daozai 目录执行 cargo build --locked --release --bin daozai"
    Write-Host "    2. 启动：双击 xiaotang-daozai\启动岛仔.cmd"
}
Write-Host "    首次使用代理：在「设置 -> 代理」粘贴你的订阅链接即可连接"
Write-Host "============================================================"
