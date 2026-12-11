# Builds the installer of Estiba from an exe that is already built:
#
#   ./installer/build.ps1 -Exe target/release/estiba.exe -Version 0.2.0 -Arch x64 -Out dist
#
# It writes estiba-<version>-windows-<arch>-setup.exe into -Out. It needs
# Inno Setup 6, which the GitHub runners have.

param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidateSet("x64", "arm64")][string]$Arch,
    [Parameter(Mandatory)][string]$Out
)

$ErrorActionPreference = "Stop"

$found = Get-Command iscc -ErrorAction SilentlyContinue
$compiler = if ($found) { $found.Source } else { Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe" }
if (-not (Test-Path -LiteralPath $compiler)) {
    throw "Inno Setup 6 is not installed: there is no $compiler."
}

$exePath = (Resolve-Path -LiteralPath $Exe).Path
New-Item -ItemType Directory -Force $Out | Out-Null
$outPath = (Resolve-Path -LiteralPath $Out).Path

& $compiler "/DAppVersion=$Version" "/DArch=$Arch" "/DExe=$exePath" "/DOutDir=$outPath" (Join-Path $PSScriptRoot "estiba.iss")
if ($LASTEXITCODE -ne 0) {
    throw "The installer did not build: ISCC ended with $LASTEXITCODE."
}

$setup = Join-Path $outPath "estiba-$Version-windows-$Arch-setup.exe"
if (-not (Test-Path -LiteralPath $setup)) {
    throw "ISCC ended well but $setup is not there."
}
Write-Output $setup
