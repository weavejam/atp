# Runs Claude Code on GitHub Copilot models through copilot-claude-bridge.
# Usage: claude-copilot [claude args...]
# Env: BRIDGE_PORT (4142), COPILOT_GH_USER (gh account; default active), MAP_OPUS / MAP_SONNET / MAP_HAIKU
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
$port = if ($env:BRIDGE_PORT) { $env:BRIDGE_PORT } else { '4142' }
$stateDir = Join-Path $HOME '.copilot-claude-bridge'
New-Item -ItemType Directory -Force $stateDir | Out-Null
$base = "http://127.0.0.1:$port"

# Loopback must bypass any HTTP proxy, or Esc/abort never reaches the bridge.
$noProxy = @('127.0.0.1', 'localhost') + (($env:NO_PROXY -split ',') | Where-Object { $_ })
$env:NO_PROXY = ($noProxy | Select-Object -Unique) -join ','
$env:no_proxy = $env:NO_PROXY

function Test-Bridge { try { (Invoke-WebRequest "$base/health" -UseBasicParsing -TimeoutSec 2 -NoProxy).StatusCode -eq 200 } catch { $false } }

if (-not (Test-Bridge)) {
  $env:PORT = $port
  if ($env:COPILOT_GH_USER) { $env:GH_USER = $env:COPILOT_GH_USER }
  $log = Join-Path $stateDir 'bridge.log'
  # Prefer the Rust build (~10 MB RAM); fall back to the Bun implementation.
  $rustExe = Join-Path $repo 'rust\target\release\copilot-claude-bridge.exe'
  if (Test-Path $rustExe) {
    $exe = $rustExe; $exeArgs = @()
  } else {
    # `bun` on PATH may be an npm shim that Start-Process cannot run; ask bun for the real executable.
    $exe = (& bun -e 'console.log(process.execPath)').Trim(); $exeArgs = @('src/main.ts')
  }
  $startArgs = @{ FilePath = $exe; WorkingDirectory = $repo; WindowStyle = 'Hidden'; RedirectStandardOutput = $log; RedirectStandardError = "$log.err" }
  if ($exeArgs.Count) { $startArgs.ArgumentList = $exeArgs }
  Start-Process @startArgs | Out-Null
  for ($i = 0; $i -lt 50 -and -not (Test-Bridge); $i++) { Start-Sleep -Milliseconds 200 }
  if (-not (Test-Bridge)) { Write-Error "copilot-claude-bridge did not start; see $log.err" }
}

$settings = [ordered]@{
  env = [ordered]@{
    ANTHROPIC_BASE_URL             = $base
    ANTHROPIC_AUTH_TOKEN           = 'copilot-bridge'
    ANTHROPIC_MODEL                = 'claude-opus-5-5[1m]'
    ANTHROPIC_DEFAULT_OPUS_MODEL   = 'claude-opus-5-5[1m]'
    ANTHROPIC_DEFAULT_SONNET_MODEL = 'claude-sonnet-5-5[1m]'
    ANTHROPIC_DEFAULT_HAIKU_MODEL  = 'claude-haiku-5-5'
    ENABLE_TOOL_SEARCH             = 'true'
    CLAUDE_CODE_ATTRIBUTION_HEADER = '0'
    NO_PROXY                       = $env:NO_PROXY
  }
}
$settingsPath = Join-Path $stateDir 'claude-settings.json'
$settings | ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 $settingsPath

& claude --settings $settingsPath @args
exit $LASTEXITCODE
