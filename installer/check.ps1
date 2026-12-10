# Installs Estiba from a built installer, looks at what it left, and uninstalls
# it again. It fails when any of that is not as it should be.
#
#   ./installer/check.ps1 -Setup dist/estiba-0.2.0-windows-x64-setup.exe -Version 0.2.0
#
# This installs and uninstalls for real, so it is meant for a CI runner. On
# your own computer it would remove the Estiba you use: pass -Here only if
# that is what you want.

param(
    [Parameter(Mandatory)][string]$Setup,
    [Parameter(Mandatory)][string]$Version,
    [switch]$Here
)

$ErrorActionPreference = "Stop"

if (-not $env:CI -and -not $Here) {
    throw "This installs and then uninstalls Estiba on this computer. Pass -Here to do that."
}

function Wait-Until([scriptblock]$Condition, [string]$What) {
    foreach ($try in 1..60) {
        if (& $Condition) { return }
        Start-Sleep -Milliseconds 500
    }
    throw "Gave up waiting: $What."
}

$app = Join-Path $env:LOCALAPPDATA "Programs\Estiba"
$shortcut = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Estiba.lnk"
$key = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{B1CDA531-1204-4002-A4AE-6201FC284174}_is1"
$log = Join-Path ([IO.Path]::GetTempPath()) "estiba-setup.log"

$setupPath = (Resolve-Path -LiteralPath $Setup).Path
$install = Start-Process -FilePath $setupPath -Wait -PassThru -ArgumentList @(
    "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-", "/LOG=`"$log`""
)
if ($install.ExitCode -ne 0) {
    if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log | Write-Output }
    throw "Setup ended with $($install.ExitCode)."
}

foreach ($name in "estiba.exe", "README.md", "LICENSE", "unins000.exe") {
    if (-not (Test-Path -LiteralPath (Join-Path $app $name))) {
        throw "Setup did not put $name in $app."
    }
}
if (-not (Test-Path -LiteralPath $shortcut)) {
    throw "Setup did not put Estiba in the Start menu: there is no $shortcut."
}
$entry = Get-ItemProperty -LiteralPath $key
if ($entry.DisplayVersion -ne $Version) {
    throw "Windows lists version '$($entry.DisplayVersion)', not '$Version'."
}
if ($entry.DisplayName -ne "Estiba") {
    throw "Windows lists it as '$($entry.DisplayName)', not 'Estiba'."
}
Write-Output "Windows lists $($entry.DisplayName) $($entry.DisplayVersion) by $($entry.Publisher)."

$uninstall = Start-Process -FilePath (Join-Path $app "unins000.exe") -Wait -PassThru -ArgumentList @(
    "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"
)
if ($uninstall.ExitCode -ne 0) {
    throw "The uninstaller ended with $($uninstall.ExitCode)."
}
Wait-Until { -not (Test-Path -LiteralPath (Join-Path $app "estiba.exe")) } "estiba.exe is still in $app"
Wait-Until { -not (Test-Path -LiteralPath $key) } "Windows still lists Estiba as installed"
Wait-Until { -not (Test-Path -LiteralPath $shortcut) } "Estiba is still in the Start menu"
Write-Output "Uninstalled: the exe, the Start menu entry and the entry in Windows are gone."
