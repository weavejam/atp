# Build atp-<version>-x86_64-pc-windows-msvc.msi from a built atp.exe, then check it by
# unpacking it and running the packaged atp.exe (no install, no admin rights needed).
#   pwsh packaging/windows/build-msi.ps1 -Version 0.2.2 -Exe rust/target/release/atp.exe -OutDir out
# Downloads the WiX 3.14 binaries (pinned by SHA-256) unless $env:WIX points to a folder with candle.exe.
param(
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $Exe,
    [Parameter(Mandatory)] [string] $OutDir
)
$ErrorActionPreference = 'Stop'
$here = $PSScriptRoot
$repo = (Resolve-Path "$here\..\..").Path
$work = Join-Path ([IO.Path]::GetTempPath()) ("atp-msi-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $work, $OutDir | Out-Null
try {
    $wix = $env:WIX
    if (-not $wix -or -not (Test-Path "$wix\candle.exe")) {
        $wix = Join-Path ([IO.Path]::GetTempPath()) 'wix314'
        if (-not (Test-Path "$wix\candle.exe")) {
            $zip = "$work\wix.zip"
            Invoke-WebRequest https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip -OutFile $zip
            $sha = (Get-FileHash $zip -Algorithm SHA256).Hash
            if ($sha -ne '6AC824E1642D6F7277D0ED7EA09411A508F6116BA6FAE0AA5F2C7DAA2FF43D31') { throw "WiX download checksum mismatch: $sha" }
            Expand-Archive $zip -DestinationPath $wix -Force
        }
    }
    $stage = "$work\stage"
    New-Item -ItemType Directory -Force $stage | Out-Null
    Copy-Item $Exe "$stage\atp.exe"
    Copy-Item "$repo\README.md" $stage
    & "$wix\candle.exe" -nologo -arch x64 "-dVersion=$Version" "-dBinDir=$stage" "$here\atp.wxs" -out "$work\atp.wixobj"
    if ($LASTEXITCODE -ne 0) { throw "candle failed" }
    $msi = Join-Path (Resolve-Path $OutDir).Path "atp-$Version-x86_64-pc-windows-msvc.msi"
    # ICE validation needs the Windows Installer service, which CI runner service accounts can't
    # use (LGHT0217). It passes on a desktop: set ATP_MSI_VALIDATE=1 to run it.
    $lightArgs = @('-nologo', "$work\atp.wixobj", '-out', $msi)
    if ($env:ATP_MSI_VALIDATE -ne '1') { $lightArgs += '-sval' }
    & "$wix\light.exe" $lightArgs
    if ($LASTEXITCODE -ne 0) { throw "light failed" }

    # Unpack with WiX's decompiler: msiexec needs the Windows Installer service (1601 on CI runners).
    $x = "$work\extract"
    & "$wix\dark.exe" -nologo -x $x $msi "$x\atp.wxs" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "dark failed to read the MSI" }
    Copy-Item "$x\File\AtpExeFile" "$x\atp.exe"
    $v = & "$x\atp.exe" --version
    if ($v -ne "atp $Version") { throw "the MSI's atp.exe says '$v', expected 'atp $Version'" }
    $msi
} finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
