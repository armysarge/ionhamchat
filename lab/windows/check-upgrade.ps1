# Runs only in a disposable Windows runner. The release workflow separately
# exercises the actual signed bundle, including its modem and libraries.
$ErrorActionPreference = "Stop"
if ($env:RUNNER_ENVIRONMENT -ne "github-hosted") { throw "Requires a fresh GitHub-hosted runner" }
$old = Join-Path $env:RUNNER_TEMP "MercuryChat-beta4.exe"
Invoke-WebRequest "https://github.com/armysarge/mercurychat/releases/download/v0.5.0-beta.4/MercuryChat_0.5.0-beta.4_x64-setup.exe" -OutFile $old
if ((Get-FileHash $old).Hash -ne "d66ad99b6e4891b0fadb853cf00bad6990a9995189e5a6f9156b99c610488347") {
    throw "Unexpected MercuryChat installer"
}
$new = Get-Item "target/debug/bundle/nsis/IonHamChat_*_x64-setup.exe"
$registry = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall"
$binary = Join-Path $env:LOCALAPPDATA "MercuryChat\mercurychat.exe"
$install = Start-Process $old -ArgumentList "/S" -Wait -PassThru
if ($install.ExitCode -or !(Test-Path "$registry\MercuryChat") -or !(Test-Path $binary)) {
    throw "MercuryChat installation failed"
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
