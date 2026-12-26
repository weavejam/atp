# ATP user installer for Windows PowerShell 5.1+ and PowerShell 7.
# .\install.ps1 [-Login] [-Server https://hub.example] [-NoBrowser]
[CmdletBinding()]
param(
    [switch]$Login,
    [string]$Server = 'https://atp.weavejam.com',
    [switch]$NoBrowser
)
$ErrorActionPreference = 'Stop'
$interactiveSetup = $Login -or $NoBrowser -or $PSBoundParameters.ContainsKey('Server')
if ($interactiveSetup -and ($env:CI -or [Console]::IsInputRedirected -or [Console]::IsOutputRedirected -or [Console]::IsErrorRedirected)) {
    throw 'Login requires a private interactive terminal.'
}
if ($Server -notmatch '^https://[a-zA-Z0-9][a-zA-Z0-9.-]*(:[0-9]+)?/?$') { throw 'Use an HTTPS Hub origin, not an invitation link.' }
$Server = ([Uri]$Server).GetLeftPart([UriPartial]::Authority)
$version = if ($env:ATP_VERSION) { $env:ATP_VERSION } else { 'latest' }
if ($version -notmatch '^(latest|[0-9]+\.[0-9]+\.[0-9]+)$') { throw 'Invalid ATP_VERSION.' }
$binDir = if ($env:ATP_BIN_DIR) { $env:ATP_BIN_DIR } else { Join-Path $env:LOCALAPPDATA 'atp\bin' }
if (-not [IO.Path]::IsPathRooted($binDir) -or $binDir.Contains(';')) { throw 'Invalid ATP_BIN_DIR.' }
$binDir = [IO.Path]::GetFullPath($binDir)
$exe = Join-Path $binDir 'atp.exe'
$root = 'https://github.com/weavejam/atp/releases'
$sums = if ($version -eq 'latest') { "$root/latest/download/SHA256SUMS" } else { "$root/download/v$version/SHA256SUMS" }
$tmp = Join-Path ([IO.Path]::GetTempPath()) ('atp-install-' + [guid]::NewGuid())
$stage = Join-Path $binDir ('.atp-install-' + [guid]::NewGuid())
$ProgressPreference = 'SilentlyContinue'
$protocol = [Net.ServicePointManager]::SecurityProtocol
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    [Net.ServicePointManager]::SecurityProtocol = $protocol -bor [Net.SecurityProtocolType]::Tls12
    Write-Host '[1/3] 下载并校验 ATP / Downloading and verifying ATP'
    $manifest = Join-Path $tmp 'SHA256SUMS'
    Invoke-WebRequest -UseBasicParsing -Uri $sums -OutFile $manifest
    $matchesForArch = [regex]::Matches([IO.File]::ReadAllText($manifest), '(?m)^([a-fA-F0-9]{64}) +\*?(atp-([0-9]+\.[0-9]+\.[0-9]+)-x86_64-pc-windows-msvc\.zip)\r?$')
    if ($matchesForArch.Count -ne 1) { throw 'Expected one Windows ZIP in SHA256SUMS.' }
    $match = $matchesForArch[0]
    $name = $match.Groups[2].Value
    $v = $match.Groups[3].Value
    if ($version -ne 'latest' -and $v -ne $version) { throw 'Release version mismatch.' }
    $zip = Join-Path $tmp $name
    Invoke-WebRequest -UseBasicParsing -Uri "$root/download/v$v/$name" -OutFile $zip
    if ((Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash -ne $match.Groups[1].Value) { throw 'SHA-256 mismatch; nothing installed.' }
    [void][IO.Directory]::CreateDirectory($binDir)
    New-Item -ItemType Directory -Path $stage | Out-Null
    $new = Join-Path $stage 'atp.exe'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entry = $archive.GetEntry('atp.exe')
        if (!$entry) { throw 'Missing atp.exe in release.' }
        [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,$new)
    } finally { $archive.Dispose() }
    $actual = & $new --version
    if ($LASTEXITCODE -ne 0 -or $actual -ne "atp $v") { throw 'Executable version mismatch.' }
    # Never kill running proxies. Rename the old image and restore it on replacement failure.
    if ([IO.File]::Exists($exe)) {
        $previous = Join-Path $binDir ('atp.old-' + [guid]::NewGuid())
        [IO.File]::Move($exe,$previous)
        try { [IO.File]::Move($new,$exe) } catch { [IO.File]::Move($previous,$exe); throw }
        try { [IO.File]::Delete($previous) } catch { Write-Host "旧版仍在使用，未中断会话：$previous" }
    } else { [IO.File]::Move($new,$exe) }
    if (!$env:ATP_BIN_DIR) {
        $userPath = [string][Environment]::GetEnvironmentVariable('Path', 'User')
        if (($userPath -split ';') -notcontains $binDir) {
            [Environment]::SetEnvironmentVariable('Path', ($userPath.TrimEnd(';') + ';' + $binDir).TrimStart(';'), 'User')
        }
    }
    if (($env:Path -split ';') -notcontains $binDir) { $env:Path = "$binDir;$env:Path" }
    Write-Host "Installed ATP $v : $exe"
} finally {
    [Net.ServicePointManager]::SecurityProtocol = $protocol
    if ([IO.Directory]::Exists($stage)) { [IO.Directory]::Delete($stage,$true) }
    [IO.Directory]::Delete($tmp,$true)
}
if (!$interactiveSetup) { Write-Host 'Next: atp login  |  atp claude  |  atp codex'; return }
Write-Host "`n[2/3] 登录 / Sign in: $Server"
# Windows PowerShell 5.1 treats redirected native stderr as a PowerShell error.
$ErrorActionPreference = 'Continue'
$identity = & $exe whoami --cloud 2>$null
$signedIn = $LASTEXITCODE -eq 0
$ErrorActionPreference = 'Stop'
if ($signedIn) {
    if (($identity | ConvertFrom-Json).server -ne $Server) { throw '当前已登录其他 Hub。请先运行 atp whoami 核对账号，不会自动切换。' }
    Write-Host '已登录此 Hub，复用当前账号。'
} else {
    Write-Host '在浏览器填写可选邀请码，再登录并确认兑换。批准设备时请使用终端显示的设备码，不是邀请码。'
    $loginArgs = @('login','--server',$Server)
    if ($NoBrowser) { $loginArgs += '--no-browser' }
    & $exe @loginArgs
    if ($LASTEXITCODE -ne 0) { throw 'ATP 已安装，登录未完成。请检查系统凭据管理器或运行 atp doctor。' }
}
Write-Host "`n[3/3] 激活和模型权限 / Activation"
$models = & $exe models --cloud
if ($LASTEXITCODE -ne 0) { throw '无法查询模型，请稍后运行 atp whoami --cloud。' }
if ((Read-Host '还需要在终端输入邀请码或邀请链接吗？已在网页兑换请直接回车。 [y/N]') -match '^(y|yes|是)$') {
    Write-Host '请在隐藏输入框粘贴邀请码或同一 Hub 的邀请链接，核对后输入 yes 确认。'
    & $exe activate
    if ($LASTEXITCODE -ne 0) { throw '未确认激活结果。登录已保留，请核对 atp whoami --cloud 后再试。' }
    $models = & $exe models --cloud
    if ($LASTEXITCODE -ne 0) { throw '无法查询模型，请运行 atp whoami --cloud。' }
}
if (!$models) { Write-Host '已登录，暂无可用模型。请联系管理员确认授权和上游资源。未更改默认来源。'; return }
Write-Host '已有可用模型。云端模式会将请求内容发送到所选 Hub。'
if ((Read-Host '是否将 Cloud 设为默认？ [y/N]') -match '^(y|yes|是)$') {
    & $exe use cloud
    if ($LASTEXITCODE -ne 0) { throw '无法保存默认来源。' }
}
Write-Host '开始使用：atp claude --cloud  或  atp codex --cloud'
