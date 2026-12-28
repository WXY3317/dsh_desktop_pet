<#
.SYNOPSIS
    生成全量离线 Windows 安装包（dist\Daozai-Full-Setup-v<version>-x64.exe）。
.DESCRIPTION
    包含最新 Release 主程序 daozai.exe、脱敏代理内核与 Geo 数据（含 Tailscale 放行模板，不含个人订阅）、
    桌宠全部帧序列素材（剔除 videos）、AI 联动外观与头像、离线高精度语音模型（SenseVoiceSmall + Silero VAD）
    以及桌面/开始菜单快捷方式与卸载程序。
#>
param(
    [string]$Executable = "",
    [string]$NsisCompiler = "",
    [string]$OutputDirectory = ""
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path $PSScriptRoot -Parent
Push-Location $projectRoot
try {
    $version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
    if (-not $Executable) {
        $Executable = Join-Path $projectRoot 'target\release\daozai.exe'
    }
    if (-not (Test-Path -LiteralPath $Executable)) {
        throw "未找到发布版程序：$Executable（请先运行 cargo build --locked --release --bin daozai）"
    }
    $binary = Get-Item -LiteralPath $Executable
    & (Join-Path $PSScriptRoot 'check-runtime.ps1') -Executable $binary.FullName

    if (-not $NsisCompiler) {
        $localNsis = Join-Path $projectRoot 'target\tools\nsis\nsis-3.13\makensis.exe'
        $cmd = Get-Command makensis.exe -ErrorAction SilentlyContinue
        if (Test-Path -LiteralPath $localNsis) {
            $NsisCompiler = $localNsis
        } elseif ($cmd) {
            $NsisCompiler = $cmd.Source
        } elseif ($env:NSIS_HOME) {
            $NsisCompiler = Join-Path $env:NSIS_HOME 'makensis.exe'
        } else {
            $NsisCompiler = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
        }
    }
    if (-not (Test-Path -LiteralPath $NsisCompiler)) {
        $nsisDir = Join-Path $projectRoot 'target\tools\nsis'
        New-Item -ItemType Directory -Force -Path $nsisDir | Out-Null
        $NsisCompiler = (& (Join-Path $PSScriptRoot 'get-nsis.ps1') -Directory $nsisDir | Select-Object -Last 1).Trim()
    }
    if (-not (Test-Path -LiteralPath $NsisCompiler)) {
        throw "未找到 NSIS 编译器：$NsisCompiler"
    }

    if (-not $OutputDirectory) {
        $OutputDirectory = Join-Path $projectRoot 'dist'
    }
    $outputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
    New-Item -ItemType Directory -Force -Path $outputDirectory | Out-Null

    $staging = Join-Path $projectRoot 'target\installer-full-staging'
    Write-Host "[1/6] 准备脱敏打包暂存目录：$staging"
    if (Test-Path -LiteralPath $staging) {
        Remove-Item -Recurse -Force -LiteralPath $staging
    }
    New-Item -ItemType Directory -Force -Path $staging | Out-Null

    Write-Host "[2/6] 复制主程序与许可文档..."
    Copy-Item -LiteralPath $binary.FullName -Destination (Join-Path $staging 'daozai.exe') -Force
    foreach ($doc in @('LICENSE', 'THIRD_PARTY_NOTICES.txt')) {
        Copy-Item -LiteralPath (Join-Path $projectRoot $doc) -Destination (Join-Path $staging $doc) -Force
    }

    Write-Host "[3/6] 复制桌宠动画帧序列与 AI 联动角色外观..."
    $srcPet = Join-Path $projectRoot 'assets\characters'
    $dstPet = Join-Path $staging 'assets\characters'
    if (-not (Test-Path -LiteralPath $srcPet)) { throw "缺少桌宠动画素材目录：$srcPet" }
    & robocopy $srcPet $dstPet /E /XD videos .git /XF *.tmp Thumbs.db .DS_Store /NFL /NDL /NJH /NJS /NC /NS | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "复制 assets\characters 失败（robocopy exit=$LASTEXITCODE）" }

    $srcChars = Join-Path $projectRoot 'characters'
    $dstChars = Join-Path $staging 'characters'
    if (-not (Test-Path -LiteralPath $srcChars)) { throw "缺少 AI 联动角色目录：$srcChars" }
    & robocopy $srcChars $dstChars /E /XD .git /XF *.tmp Thumbs.db .DS_Store /NFL /NDL /NJH /NJS /NC /NS | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "复制 characters 失败（robocopy exit=$LASTEXITCODE）" }

    Write-Host "[4/6] 复制离线高精度语音模型与桥接脚本..."
    $dstAssets = Join-Path $staging 'assets'
    New-Item -ItemType Directory -Force -Path $dstAssets | Out-Null
    Copy-Item -LiteralPath (Join-Path $projectRoot 'assets\voice_bridge.py') -Destination (Join-Path $dstAssets 'voice_bridge.py') -Force
    $srcVoice = Join-Path $projectRoot 'assets\voice-models'
    $dstVoice = Join-Path $staging 'assets\voice-models'
    if (-not (Test-Path -LiteralPath $srcVoice)) { throw "缺少离线语音模型目录：$srcVoice" }
    & robocopy $srcVoice $dstVoice /E /NFL /NDL /NJH /NJS /NC /NS | Out-Null
    if ($LASTEXITCODE -ge 8) { throw "复制 voice-models 失败（robocopy exit=$LASTEXITCODE）" }

    Write-Host "[5/6] 复制代理内核并生成脱敏模板配置（含 Tailscale 放行，不含个人订阅）..."
    $dstCore = Join-Path $staging 'clash_engine\core'
    $dstData = Join-Path $staging 'clash_engine\data'
    New-Item -ItemType Directory -Force -Path $dstCore, $dstData | Out-Null
    Copy-Item -LiteralPath (Join-Path $projectRoot 'clash_engine\core\verge-mihomo.exe') -Destination (Join-Path $dstCore 'verge-mihomo.exe') -Force
    Copy-Item -LiteralPath (Join-Path $projectRoot 'clash_engine\data\geoip.dat') -Destination (Join-Path $dstData 'geoip.dat') -Force
    Copy-Item -LiteralPath (Join-Path $projectRoot 'clash_engine\data\geosite.dat') -Destination (Join-Path $dstData 'geosite.dat') -Force

    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $clashConfigTemplate = @'
mixed-port: 7891
allow-lan: false
bind-address: '127.0.0.1'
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
    [System.IO.File]::WriteAllText((Join-Path $dstData 'config.yaml'), $clashConfigTemplate, $utf8NoBom)

    $clashSettingsTemplate = @'
{
  "bypass_rules": [],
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
    [System.IO.File]::WriteAllText((Join-Path $staging 'clash_engine\settings.json'), $clashSettingsTemplate, $utf8NoBom)

    $adminPs1 = @'
$ErrorActionPreference = 'Stop'
$project = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $project 'daozai.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw '未找到 daozai.exe。' }

$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    if ($args -contains '-Elevated') { throw '需要管理员权限才能开启虚拟网卡 TUN 模式。' }
    $admin = '-NoProfile -ExecutionPolicy Bypass -File "' + $MyInvocation.MyCommand.Path + '" -Elevated'
    Start-Process powershell.exe -Verb RunAs -ArgumentList $admin
    exit 0
}

Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'daozai.exe'
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }

Get-CimInstance Win32_Process | Where-Object {
    $_.Name -eq 'verge-mihomo.exe' -and
    ($_.ExecutablePath -like '*\clash_engine\core\verge-mihomo.exe')
} | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }

Start-Process -FilePath $exe -WorkingDirectory $project
'@
    [System.IO.File]::WriteAllText((Join-Path $staging 'start-daozai-admin.ps1'), $adminPs1, $utf8NoBom)

    $startCmd = "@echo off`r`nsetlocal`r`ncd /d `"%~dp0`"`r`npowershell.exe -NoProfile -ExecutionPolicy Bypass -File `"%~dp0start-daozai-admin.ps1`"`r`nif errorlevel 1 pause`r`n"
    [System.IO.File]::WriteAllText((Join-Path $staging '启动岛仔（管理员模式）.cmd'), $startCmd, [System.Text.Encoding]::GetEncoding(936))

    $voiceSetupCmd = @"
@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"
echo ============================================================
echo   岛仔高精度语音通话环境一键安装（SenseVoice + Edge-TTS）
echo ============================================================
echo.
where python >nul 2>nul
if errorlevel 1 (
    echo [错误] 未检测到 Python，请先安装 Python 3.10~3.13 并勾选 Add to PATH：
    echo        https://www.python.org/downloads/
    echo.
    echo 提示：不安装 Python 也可以直接使用岛仔，语音通话会自动回退为 Windows 自带语音引擎。
    pause
    exit /b 1
)
if not exist ".venv\Scripts\python.exe" (
    echo [1/2] 正在创建本地虚拟环境 .venv ...
    python -m venv .venv
    if errorlevel 1 (
        echo [错误] 创建 .venv 失败。
        pause
        exit /b 1
    )
)
echo [2/2] 正在安装 sherpa-onnx、sounddevice、numpy、edge-tts（清华源）...
".venv\Scripts\python.exe" -m pip install -i https://pypi.tuna.tsinghua.edu.cn/simple sherpa-onnx sounddevice numpy edge-tts
if errorlevel 1 (
    echo [错误] 依赖安装失败，请检查网络连接后重试。
    pause
    exit /b 1
)
echo.
echo [完成] 高精度语音环境已就绪！重启岛仔或在语音通话中点击“重试”即可生效。
pause
"@
    [System.IO.File]::WriteAllText((Join-Path $staging '安装高精度语音环境.cmd'), $voiceSetupCmd, $utf8NoBom)

    $readme = @"
岛仔 Daozai（Windows 全量离线安装版 v$version）
================================================

一、如何启动
- 普通模式：直接双击桌面「岛仔」快捷方式即可启动。
- 管理员模式（需要开启虚拟网卡 TUN 代理时）：在开始菜单打开「岛仔（管理员模式·TUN代理）」或安装目录下的「启动岛仔（管理员模式）.cmd」。

二、首次配置说明（本安装包已彻底脱敏，不含原机订阅或账号信息）
1. 网络代理：
   打开「岛仔设置 → 代理」，添加机场订阅链接或导入本地 Clash YAML 即可连接与测速；
   支持在灵动岛直接切换订阅，并可在「直连放行网段 / IP」中随时添加放行内网/NAS 网段（已内置放行 Tailscale / CGNAT 与常见局域网）。
2. AI 对话与桌宠：
   已内置桌宠全部动画素材与 AI 联动换装外观；打开「岛仔设置 → AI 对话」配置 API Key 或连接 WorkBuddy / DSH CLI 即可使用。
3. 离线高精度语音：
   已内置 SenseVoiceSmall + Silero VAD 模型（assets\voice-models）。若本机装有 Python 3.10~3.13，双击安装目录下的「安装高精度语音环境.cmd」即可启用离线高精度识别与自然朗读；无 Python 时自动回退 Windows 系统语音。
"@
    [System.IO.File]::WriteAllText((Join-Path $staging '使用说明.txt'), $readme, $utf8NoBom)

    # 隐私脱敏自检：确保暂存目录中不含任何个人订阅 token 或本地 providers 缓存
    if (Test-Path -LiteralPath (Join-Path $staging 'clash_engine\data\providers')) {
        throw '脱敏检查失败：暂存目录中不应包含 providers 缓存'
    }
    $cfgCheck = Get-Content -LiteralPath (Join-Path $dstData 'config.yaml') -Raw
    $setCheck = Get-Content -LiteralPath (Join-Path $staging 'clash_engine\settings.json') -Raw
    if ($cfgCheck -match 'token=' -or $setCheck -match 'token=') {
        throw '脱敏检查失败：配置文件中包含订阅 token'
    }

    $setupFile = Join-Path $outputDirectory "Daozai-Full-Setup-v$version-x64.exe"
    if (Test-Path -LiteralPath $setupFile) {
        Remove-Item -Force -LiteralPath $setupFile
    }
    Write-Host "[6/6] 正在使用 NSIS 生成全量离线安装包：$setupFile ..."
    & $NsisCompiler /V2 /WX "/DAPP_VERSION=$version" "/DPROJECT_DIR=$projectRoot" "/DSTAGING_DIR=$staging" "/DOUTPUT_FILE=$setupFile" (Join-Path $projectRoot 'installer\setup-full.nsi')
    if ($LASTEXITCODE -ne 0) {
        throw "NSIS 安装包编译失败（exit=$LASTEXITCODE）"
    }

    $hash = (Get-FileHash -LiteralPath $setupFile -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $([IO.Path]::GetFileName($setupFile))" | Set-Content -LiteralPath "$setupFile.sha256" -Encoding ascii
    $sizeMb = (Get-Item -LiteralPath $setupFile).Length / 1MB
    Write-Host ("打包完成：{0}（{1:N1} MB，SHA256={2}）" -f $setupFile, $sizeMb, $hash)

    # 清理暂存目录以节省磁盘空间
    Remove-Item -Recurse -Force -LiteralPath $staging
} finally {
    Pop-Location
}
