# The portable Windows zip: the release's own program and modem in one folder,
# with portable.txt, the file that makes a copy portable (src-tauri/src/portable.rs).
#   make-portable.ps1 -Exe target\release\mercurychat.exe -Modem <bundle>\windows-x64 -Version 0.5.0 -Out <folder>
# Writes <Out>\IonHamChat_<version>_x64-portable.zip. Without -Modem (the check
# gate's debug build) the copy has no built-in modem.
param(
  [Parameter(Mandatory)][string]$Exe,
  [string]$Modem,
  [Parameter(Mandatory)][string]$Version,
  [Parameter(Mandatory)][string]$Out
)
$ErrorActionPreference = "Stop"
$repo = Resolve-Path (Join-Path $PSScriptRoot "..\..")
$work = Join-Path ([IO.Path]::GetTempPath()) ("portable-" + [guid]::NewGuid())
$folder = Join-Path $work "IonHamChat-Portable"
New-Item -ItemType Directory -Force $folder, $Out | Out-Null
try {
  Copy-Item $Exe (Join-Path $folder "IonHamChat-Portable.exe")
  if ($Modem) {
    if (-not (Test-Path (Join-Path $Modem "MANIFEST.sha256"))) { throw "no modem in $Modem" }
    Copy-Item $Modem (Join-Path $folder "modem") -Recurse
  }
  Copy-Item (Join-Path $repo "LICENSE"), (Join-Path $repo "THIRD-PARTY.md") $folder
  @(
    "IonHamChat $Version, portable copy for 64-bit Windows"
    ""
    "Start IonHamChat-Portable.exe. Keep all the files of this folder together."
    "Your stations, messages, logbook and settings are kept in the data folder here."
    ""
    "To update: quit IonHamChat, then copy everything in the new zip's"
    "IonHamChat-Portable folder into this one and replace the files."
    "The zip has no data folder, so yours is kept."
    ""
    "Do not delete this file. Without it IonHamChat does not know that it is portable."
  ) | Set-Content (Join-Path $folder "portable.txt") -Encoding ascii
  $zip = Join-Path $Out "IonHamChat_${Version}_x64-portable.zip"
  Compress-Archive -Path $folder -DestinationPath $zip -Force
  Write-Output $zip
} finally {
  Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
