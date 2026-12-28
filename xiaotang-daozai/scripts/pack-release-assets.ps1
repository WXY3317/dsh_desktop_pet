<#
.SYNOPSIS
    生成脱敏的 GitHub Release 运行资源分包，并可选自动上传到指定 Release Tag。
.DESCRIPTION
    输出到 xiaotang-daozai\dist\release-assets\：
      1. daozai-assets-clash.zip         - Mihomo 代理内核、GeoIP/GeoSite 及完全脱敏配置模板
      2. daozai-assets-characters.zip    - AI 联动角色外观与对话头像（characters/）
      3. daozai-assets-pet-shenshen.zip  - 桌宠角色帧序列与 manifest.json（剔除无用 .webm 视频）
      4. daozai-assets-voice.zip         - SenseVoiceSmall + Silero VAD 离线高精度语音模型
      5. SHA256SUMS.txt                  - 全部资源包的 SHA256 校验清单
.EXAMPLE
    .\scripts\pack-release-assets.ps1
.EXAMPLE
    $env:GITHUB_TOKEN = "ghp_xxx"
    .\scripts\pack-release-assets.ps1 -Upload -SkipPack
#>
param(
    [string]$Repo = "WXY3317/dsh_desktop_pet",
    [string]$Tag = "assets-v1",
    [string]$OutDir = "",
    [switch]$SkipPack,
    [switch]$Upload
)

$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot 'release-auth.ps1')
if (-not $OutDir) {
    $OutDir = Join-Path $project 'dist\release-assets'
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Invoke-TarZip {
    param(
        [string]$WorkDir,
        [string]$ZipPath,
        [string[]]$Items
    )
    if (Test-Path -LiteralPath $ZipPath) {
        Remove-Item -LiteralPath $ZipPath -Force
    }
    Push-Location $WorkDir
    try {
        & tar.exe -a -c -f $ZipPath @Items
        if ($LASTEXITCODE -ne 0) {
            throw "tar.exe 打包失败：$ZipPath (exit=$LASTEXITCODE)"
        }
    } finally {
        Pop-Location
    }
}

$clashConfigTemplate = @'
# Daozai Clash/Mihomo 默认脱敏配置模板（首次连接前在「设置 -> 代理」粘贴订阅链接即可）
mixed-port: 7891
allow-lan: false
bind-address: 127.0.0.1
mode: rule
log-level: info
ipv6: false
unified-delay: true
tcp-concurrent: true
find-process-mode: "off"
keep-alive-interval: 30
geodata-mode: true
geodata-loader: memconservative
geo-auto-update: false
external-controller: 127.0.0.1:9091
secret: ""

profile:
  store-selected: false
  store-fake-ip: true

sniffer:
  enable: true
  force-dns-mapping: true
  parse-pure-ip: true
  override-destination: false
  sniff:
    HTTP:
      ports: [80, 8080-8880]
      override-destination: true
    TLS:
      ports: [443, 8443]
    QUIC:
      ports: [443, 8443]

dns:
  enable: true
  listen: 127.0.0.1:1053
  ipv6: false
  enhanced-mode: fake-ip
  fake-ip-range: 198.18.0.1/16
  fake-ip-filter:
    - "*.ts.net"
    - "*.lan"
    - "*.local"
    - "*.localdomain"
    - "*.localhost"
    - "+.msftconnecttest.com"
    - "+.msftncsi.com"
    - "localhost.ptlogin2.qq.com"
    - "time.*.com"
    - "ntp.*.com"
  default-nameserver:
    - 223.5.5.5
    - 119.29.29.29
  nameserver:
    - https://doh.pub/dns-query
    - https://dns.alidns.com/dns-query
  proxy-server-nameserver:
    - https://doh.pub/dns-query
    - https://dns.alidns.com/dns-query
  nameserver-policy:
    "geosite:cn":
      - https://doh.pub/dns-query
      - https://dns.alidns.com/dns-query

tun:
  enable: false
  stack: mixed
  device: ClashOne
  auto-route: true
  route-exclude-address:
    - 100.64.0.0/10
    - fd7a:115c:a1e0::/48
  auto-detect-interface: true
  strict-route: false
  dns-hijack:
    - any:53
  mtu: 9000

proxy-providers:
  sub0:
    type: http
    url: ""
    path: ./providers/sub0.yaml
    interval: 3600
    filter: "(?i)((日本|东京|大阪|埼玉|japan|tokyo|osaka|🇯🇵|(?<![a-z])jp(?![a-z]))|(新加坡|狮城|singapore|sgp|🇸🇬|(?<![a-z])sg(?![a-z]))|(韩国|首尔|korea|seoul|🇰🇷|(?<![a-z])kr(?![a-z]))|(美国|洛杉矶|圣何塞|西雅图|硅谷|纽约|达拉斯|united states|america|usa|los angeles|san jose|seattle|🇺🇸|(?<![a-z])us(?![a-z])))"
    header:
      User-Agent:
        - "clash-verge/v2.4.2"
        - "mihomo/1.19.33"
    health-check:
      enable: true
      interval: 600

proxy-groups:
  - name: "自动选择"
    type: select
    use: [sub0]
    filter: "(?i)((日本|东京|大阪|埼玉|japan|tokyo|osaka|🇯🇵|(?<![a-z])jp(?![a-z]))|(新加坡|狮城|singapore|sgp|🇸🇬|(?<![a-z])sg(?![a-z]))|(韩国|首尔|korea|seoul|🇰🇷|(?<![a-z])kr(?![a-z]))|(美国|洛杉矶|圣何塞|西雅图|硅谷|纽约|达拉斯|united states|america|usa|los angeles|san jose|seattle|🇺🇸|(?<![a-z])us(?![a-z])))"
  - name: "AI 出口"
    type: url-test
    use: [sub0]
    filter: "(?i)((日本|东京|大阪|埼玉|japan|tokyo|osaka|🇯🇵|(?<![a-z])jp(?![a-z]))|(新加坡|狮城|singapore|sgp|🇸🇬|(?<![a-z])sg(?![a-z]))|(韩国|首尔|korea|seoul|🇰🇷|(?<![a-z])kr(?![a-z]))|(美国|洛杉矶|圣何塞|西雅图|硅谷|纽约|达拉斯|united states|america|usa|los angeles|san jose|seattle|🇺🇸|(?<![a-z])us(?![a-z])))"
    url: https://api.openai.com/v1/models
    expected-status: 401
    interval: 600
    tolerance: 120
    lazy: true
    timeout: 4000

rules:
  - IP-CIDR,127.0.0.0/8,DIRECT,no-resolve
  - IP-CIDR,10.0.0.0/8,DIRECT,no-resolve
  - IP-CIDR,172.16.0.0/12,DIRECT,no-resolve
  - IP-CIDR,192.168.0.0/16,DIRECT,no-resolve
  - IP-CIDR,100.64.0.0/10,DIRECT,no-resolve
  - IP-CIDR6,fd7a:115c:a1e0::/48,DIRECT,no-resolve
  - DOMAIN-SUFFIX,ts.net,DIRECT
  - IP-CIDR,169.254.0.0/16,DIRECT,no-resolve
  - IP-CIDR6,fe80::/10,DIRECT,no-resolve
  - DOMAIN-SUFFIX,openai.com,AI 出口
  - DOMAIN-SUFFIX,chatgpt.com,AI 出口
  - DOMAIN-SUFFIX,oaistatic.com,AI 出口
  - DOMAIN-SUFFIX,oaiusercontent.com,AI 出口
  - DOMAIN-SUFFIX,openai.org,AI 出口
  - DOMAIN-SUFFIX,sora.com,AI 出口
  - DOMAIN-SUFFIX,anthropic.com,AI 出口
  - DOMAIN-SUFFIX,claude.ai,AI 出口
  - DOMAIN-KEYWORD,openai,AI 出口
  - GEOSITE,private,DIRECT
  - GEOSITE,cn,DIRECT
  - GEOIP,CN,DIRECT
  - MATCH,自动选择
'@

$clashSettingsTemplate = @'
{
  "country_priority": ["SG", "KR", "US", "JP"],
  "direct_cn": true,
  "discover_verge": false,
  "gh_proxy": "",
  "secret": "",
  "source": {},
  "sources": [],
  "tun_mode": true
}
'@

if (-not $SkipPack) {
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $stage = Join-Path $OutDir '_staging'
    if (Test-Path -LiteralPath $stage) {
        Remove-Item -Recurse -Force -LiteralPath $stage
    }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null

    try {
        # 1. 代理内核与脱敏模板
        Write-Host "[1/5] 打包 daozai-assets-clash.zip（脱敏，不含个人订阅）..."
        $clashStage = Join-Path $stage 'clash'
        $dstCore = Join-Path $clashStage 'clash_engine\core'
        $dstData = Join-Path $clashStage 'clash_engine\data'
        New-Item -ItemType Directory -Force -Path $dstCore, $dstData | Out-Null

        $mihomo = Join-Path $project 'clash_engine\core\verge-mihomo.exe'
        if (-not (Test-Path -LiteralPath $mihomo)) {
            throw "未找到代理内核：$mihomo"
        }
        Copy-Item -LiteralPath $mihomo -Destination (Join-Path $dstCore 'verge-mihomo.exe') -Force
        foreach ($geo in @('geoip.dat', 'geosite.dat')) {
            $gp = Join-Path $project "clash_engine\data\$geo"
            if (-not (Test-Path -LiteralPath $gp)) { throw "未找到地理库：$gp" }
            Copy-Item -LiteralPath $gp -Destination (Join-Path $dstData $geo) -Force
        }
        [System.IO.File]::WriteAllText((Join-Path $dstData 'config.template.yaml'), $clashConfigTemplate, $utf8NoBom)
        [System.IO.File]::WriteAllText((Join-Path $clashStage 'clash_engine\settings.template.json'), $clashSettingsTemplate, $utf8NoBom)
        Invoke-TarZip -WorkDir $clashStage -ZipPath (Join-Path $OutDir 'daozai-assets-clash.zip') -Items @('clash_engine')

        # 2. AI 联动角色外观与对话头像
        Write-Host "[2/5] 打包 daozai-assets-characters.zip..."
        $srcCharacters = Join-Path $project 'characters'
        if (-not (Test-Path -LiteralPath $srcCharacters)) {
            throw "未找到目录：$srcCharacters"
        }
        Invoke-TarZip -WorkDir $project -ZipPath (Join-Path $OutDir 'daozai-assets-characters.zip') -Items @('characters')

        # 3. 桌宠帧序列（剔除无用 .webm 视频，仅保留 manifest.json 与 frameseq）
        Write-Host "[3/5] 打包 daozai-assets-pet-shenshen.zip（仅帧序列与 manifest，跳过 .webm 视频）..."
        $srcPet = Join-Path $project 'assets\characters\shenshen'
        if (-not (Test-Path -LiteralPath (Join-Path $srcPet 'frameseq'))) {
            throw "未找到桌宠帧序列：$srcPet\frameseq"
        }
        $petItems = @('assets/characters/shenshen/frameseq')
        foreach ($jsonRel in @('assets/characters/shenshen/videos/manifest.json', 'assets/characters/shenshen/videos/move_strides.json')) {
            if (Test-Path -LiteralPath (Join-Path $project $jsonRel)) {
                $petItems += $jsonRel
            }
        }
        Invoke-TarZip -WorkDir $project -ZipPath (Join-Path $OutDir 'daozai-assets-pet-shenshen.zip') -Items $petItems

        # 4. 离线高精度语音模型
        Write-Host "[4/5] 打包 daozai-assets-voice.zip..."
        $srcVoice = Join-Path $project 'assets\voice-models'
        if (-not (Test-Path -LiteralPath $srcVoice)) {
            throw "未找到离线语音模型：$srcVoice"
        }
        Invoke-TarZip -WorkDir $project -ZipPath (Join-Path $OutDir 'daozai-assets-voice.zip') -Items @('assets/voice-models')

        # 5. 生成 SHA256SUMS.txt
        Write-Host "[5/5] 生成 SHA256SUMS.txt 校验清单..."
        $zips = @(
            'daozai-assets-clash.zip',
            'daozai-assets-characters.zip',
            'daozai-assets-pet-shenshen.zip',
            'daozai-assets-voice.zip'
        )
        $hashLines = @()
        foreach ($z in $zips) {
            $zp = Join-Path $OutDir $z
            $h = (Get-FileHash -LiteralPath $zp -Algorithm SHA256).Hash.ToLowerInvariant()
            $mb = [math]::Round((Get-Item -LiteralPath $zp).Length / 1MB, 1)
            $hashLines += "$h  $z"
            Write-Host ("  - {0,-32} {1,7:N1} MB  {2}" -f $z, $mb, $h.Substring(0, 12))
        }
        [System.IO.File]::WriteAllText((Join-Path $OutDir 'SHA256SUMS.txt'), ($hashLines -join "`n") + "`n", $utf8NoBom)
        Write-Host "打包完成，输出目录：$OutDir"
    } finally {
        if (Test-Path -LiteralPath $stage) {
            Remove-Item -Recurse -Force -LiteralPath $stage
        }
    }
}

if ($Upload) {
    $files = @(
        'daozai-assets-clash.zip',
        'daozai-assets-characters.zip',
        'daozai-assets-pet-shenshen.zip',
        'daozai-assets-voice.zip',
        'SHA256SUMS.txt'
    ) | ForEach-Object {
        $p = Join-Path $OutDir $_
        if (-not (Test-Path -LiteralPath $p)) { throw "缺少待上传文件：$p（请先去掉 -SkipPack 执行打包）" }
        $p
    }

    $gh = Get-Command gh -ErrorAction SilentlyContinue
    if ($gh) {
        Write-Host "使用 gh CLI 上传到 https://github.com/$Repo/releases/tag/$Tag ..."
        & gh release view $Tag --repo $Repo *> $null
        if ($LASTEXITCODE -ne 0) {
            & gh release create $Tag --repo $Repo --title "运行资源包 ($Tag)" --notes "岛仔 Rust 版脱敏运行资源包（代理内核 + 桌宠素材 + 语音模型），供 scripts/setup-assets.ps1 一键拉取。"
            if ($LASTEXITCODE -ne 0) { throw "创建 Release 失败" }
        }
        & gh release upload $Tag @files --repo $Repo --clobber
        if ($LASTEXITCODE -ne 0) { throw "上传 Release 资源失败" }
        Write-Host "上传完成！"
        exit 0
    }

    $token = $env:GITHUB_TOKEN
    if (-not $token) { $token = $env:GH_TOKEN }
    if (-not $token) { $token = Get-LocalReleaseToken -Project $project }
    if (-not $token) {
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
                    $token = $Matches[1].Trim()
                }
            } elseif (-not $p.HasExited) {
                $p.Kill()
            }
        } catch {}
    }
    if (-not $token) {
        throw "未检测到 gh CLI、GITHUB_TOKEN/GH_TOKEN 或已保存的 Git 凭据。请设置 `$env:GITHUB_TOKEN 后重试，或直接打开 https://github.com/$Repo/releases/new（Tag 填 $Tag）手动上传 $OutDir 内的 5 个文件。"
    }

    $headers = @{
        Authorization = "Bearer $token"
        Accept = "application/vnd.github+json"
        "User-Agent" = "daozai-asset-publisher"
        "X-GitHub-Api-Version" = "2022-11-28"
    }

    $release = $null
    try {
        $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/tags/$Tag" -Headers $headers -Method Get
        Write-Host "已找到现有 Release：$Tag (id=$($release.id))"
    } catch {
        Write-Host "正在创建 Release：$Tag ..."
        $body = @{
            tag_name = $Tag
            name = "运行资源包 ($Tag)"
            body = "岛仔 Rust 版脱敏运行资源包（代理内核 + 桌宠素材 + 语音模型），供 scripts/setup-assets.ps1 一键拉取。"
            draft = $false
            prerelease = $false
        } | ConvertTo-Json -Depth 4
        $release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases" -Headers $headers -Method Post -ContentType "application/json; charset=utf-8" -Body ([System.Text.Encoding]::UTF8.GetBytes($body))
    }

    $uploadBase = ($release.upload_url -replace '\{\?.*\}$', '')
    $existingAssets = @()
    if ($release.assets) { $existingAssets = $release.assets }

    foreach ($filePath in $files) {
        $name = Split-Path -Leaf $filePath
        $old = $existingAssets | Where-Object { $_.name -eq $name }
        if ($old) {
            Write-Host "删除旧附件：$name ..."
            Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/assets/$($old.id)" -Headers $headers -Method Delete | Out-Null
        }
        $uploadUrl = "${uploadBase}?name=$([Uri]::EscapeDataString($name))"
        $mb = [math]::Round((Get-Item -LiteralPath $filePath).Length / 1MB, 1)
        Write-Host "正在上传 $name ($mb MB)..."
        if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
            # 使用 curl.exe -X POST -T 流式上传（零整文件内存缓冲），token 通过临时私有配置传递避免出现在命令行
            $cfgFile = Join-Path $env:TEMP ("daozai-curl-up-" + [guid]::NewGuid().ToString("N") + ".cfg")
            $respFile = Join-Path $env:TEMP ("daozai-curl-resp-" + [guid]::NewGuid().ToString("N") + ".json")
            try {
                $cfgContent = "header = `"Authorization: Bearer $token`"`nheader = `"Accept: application/vnd.github+json`"`nheader = `"User-Agent: daozai-asset-publisher`"`nheader = `"Content-Type: application/octet-stream`"`n"
                [System.IO.File]::WriteAllText($cfgFile, $cfgContent, $utf8NoBom)
                $httpCode = & curl.exe -sS --retry 2 --retry-delay 3 -K $cfgFile -X POST -T $filePath -o $respFile -w "%{http_code}" $uploadUrl
                if ($LASTEXITCODE -ne 0 -or $httpCode -notmatch '^20\d$') {
                    $errBody = if (Test-Path -LiteralPath $respFile) { Get-Content -LiteralPath $respFile -Raw -ErrorAction SilentlyContinue } else { "" }
                    throw "上传 $name 失败（curl exit=$LASTEXITCODE, HTTP=$httpCode）：$errBody"
                }
            } finally {
                Remove-Item -LiteralPath $cfgFile, $respFile -Force -ErrorAction SilentlyContinue
            }
        } else {
            $upHeaders = @{
                Authorization = "Bearer $token"
                Accept = "application/vnd.github+json"
                "User-Agent" = "daozai-asset-publisher"
                "Content-Type" = "application/octet-stream"
            }
            Invoke-RestMethod -Uri $uploadUrl -Headers $upHeaders -Method Post -InFile $filePath -TimeoutSec 1800 | Out-Null
        }
        Write-Host "  上传完成：$name"
    }
    Write-Host "全部资源包已上传至：https://github.com/$Repo/releases/tag/$Tag"
}
