# atp installer for Windows (PowerShell 5+).
#   gh api -H "Accept: application/vnd.github.raw" repos/weavejam/atp/contents/install.ps1 | Out-String | iex
# Env: ATP_VERSION (default: latest release), ATP_BIN_DIR (default: %LOCALAPPDATA%\atp\bin)
$ErrorActionPreference = 'Stop'
$repo = 'weavejam/atp'
$version = if ($env:ATP_VERSION) { $env:ATP_VERSION } else { 'latest' }
$binDir = if ($env:ATP_BIN_DIR) { $env:ATP_BIN_DIR } else { Join-Path $env:LOCALAPPDATA 'atp\bin' }
$asset = 'x86_64-pc-windows-msvc.zip'
if ($env:PROCESSOR_ARCHITECTURE -ne 'AMD64') { Write-Host "note: x64 build (runs on ARM64 Windows under emulation)" }

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("atp-install-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp | Out-Null
try {
    $gh = Get-Command gh -ErrorAction SilentlyContinue
    $ghReady = $false
    if ($gh) { & gh auth status *> $null; $ghReady = ($LASTEXITCODE -eq 0) }
    if ($ghReady) {
        # Works for private repositories too.
        if ($version -eq 'latest') { & gh release download --repo $repo --pattern "atp-*-$asset" --dir $tmp }
        else { & gh release download "v$version" --repo $repo --pattern "atp-*-$asset" --dir $tmp }
        if ($LASTEXITCODE -ne 0) { throw "gh release download failed" }
    } else {
        # Public repositories only.
        $api = if ($version -eq 'latest') { "https://api.github.com/repos/$repo/releases/latest" } else { "https://api.github.com/repos/$repo/releases/tags/v$version" }
        $rel = Invoke-RestMethod $api
        $a = $rel.assets | Where-Object { $_.name -like "atp-*-$asset" } | Select-Object -First 1
        if (-not $a) { throw "no $asset in $repo release $version (private repository? sign in with: gh auth login)" }
        Invoke-WebRequest $a.browser_download_url -OutFile (Join-Path $tmp $a.name)
    }
    $zip = Get-ChildItem $tmp -Filter "atp-*-$asset" | Select-Object -First 1
    if (-not $zip) { throw 'download failed' }
    Expand-Archive $zip.FullName -DestinationPath (Join-Path $tmp 'x') -Force
    New-Item -ItemType Directory -Force $binDir | Out-Null
    # A running proxy locks atp.exe: stop it first.
    Get-Process atp -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Copy-Item (Join-Path $tmp 'x\atp.exe') (Join-Path $binDir 'atp.exe') -Force
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not (($userPath -split ';') -contains $binDir)) {
        [Environment]::SetEnvironmentVariable('Path', ($userPath.TrimEnd(';') + ";$binDir"), 'User')
        $env:Path += ";$binDir"
        Write-Host "added $binDir to your user PATH (new terminals pick it up)"
    }
    $v = & (Join-Path $binDir 'atp.exe') --version
    Write-Host "installed $v to $binDir\atp.exe"
    Write-Host 'next: atp claude   |   atp codex   |   atp setup codex   (atp account discover shows the logins it will use)'
} finally {
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
}
