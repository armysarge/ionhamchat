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
foreach ($attempt in 1..2) {
    $upgrade = Start-Process $new.FullName -ArgumentList "/S", "/UPDATE" -Wait -PassThru
    if ($upgrade.ExitCode -or (Test-Path "$registry\MercuryChat") -or !(Test-Path "$registry\IonHamChat")) {
        throw "Upgrade $attempt did not migrate the product registration"
    }
    if ((Get-FileHash $binary).Hash -ne (Get-FileHash "target/debug/mercurychat.exe").Hash) {
        throw "Upgrade $attempt did not replace the installed executable in place"
    }
    if ((Get-Content "$data\upgrade-marker.txt") -ne "station") { throw "Station data lost" }
}
