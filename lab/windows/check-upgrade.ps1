# Runs only in a disposable Windows runner. The release workflow separately
# exercises the actual signed bundle, including its modem and libraries.
$ErrorActionPreference = "Stop"
if ($env:RUNNER_ENVIRONMENT -ne "github-hosted") { throw "Requires a fresh GitHub-hosted runner" }
# The app under its old name, built from this source with the installer settings
# of MercuryChat 0.5.0-beta.4 (mercurychat.conf.json).
$old = Get-Item "target/debug/bundle/nsis/MercuryChat_0.5.0-beta.4_x64-setup.exe"
$new = Get-Item "target/debug/bundle/nsis/IonHamChat_*_x64-setup.exe"
$registry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall"
$binary = Join-Path $env:LOCALAPPDATA "MercuryChat\mercurychat.exe"
$install = Start-Process $old.FullName -ArgumentList "/S" -Wait -PassThru
if ($install.ExitCode -or !(Test-Path "$registry\MercuryChat") -or !(Test-Path $binary)) {
    throw "MercuryChat installation failed"
}
# It must really be the old product, or the upgrade below proves nothing.
$info = (Get-Item $binary).VersionInfo
if ((Test-Path "$registry\IonHamChat") -or $info.ProductName -ne "MercuryChat" -or $info.ProductVersion -ne "0.5.0-beta.4") {
    throw "Expected MercuryChat 0.5.0-beta.4, found $($info.ProductName) $($info.ProductVersion)"
}
$data = Join-Path $env:APPDATA "org.mercurychat.desktop"
New-Item -ItemType Directory -Force $data | Out-Null
Set-Content "$data\upgrade-marker.txt" "station"
$expected = (Get-Content src-tauri/tauri.conf.json -Raw | ConvertFrom-Json).version
$previousHash = (Get-FileHash $binary).Hash
foreach ($attempt in 1..2) {
    $upgrade = Start-Process $new.FullName -ArgumentList "/S", "/UPDATE" -Wait -PassThru
    if ($upgrade.ExitCode -or (Test-Path "$registry\MercuryChat") -or !(Test-Path "$registry\IonHamChat")) {
        throw "Upgrade $attempt did not migrate the product registration"
    }
    # Tauri patches the NSIS payload and then restores the original build
    # output. Compare installed copies and inspect the embedded product info.
    $info = (Get-Item $binary).VersionInfo
    if ($info.ProductName -ne "IonHamChat" -or $info.ProductVersion -ne $expected) {
        throw "Upgrade $attempt left $($info.ProductName) $($info.ProductVersion) at $binary"
    }
    $installedHash = (Get-FileHash $binary).Hash
    if ($attempt -eq 1 -and $installedHash -eq $previousHash) { throw "Old executable remained in place" }
    if ($attempt -eq 2 -and $installedHash -ne $previousHash) { throw "Reinstall changed the executable" }
    $previousHash = $installedHash
    if ((Get-Content "$data\upgrade-marker.txt") -ne "station") { throw "Station data lost" }
}
