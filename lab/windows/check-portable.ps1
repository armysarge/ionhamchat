# Checks the portable zip on Windows, as a user would unpack it:
#   P1 --version: portable, and the bundled modem verifies (unless -NoModem)
#   P2 it starts, stays up and keeps its data and page storage in its folder
#   P3 a second start of the same copy hands over to the first and ends
#   P4 another portable copy, and an installed one, refuse to start beside it
#   P5 the program alone (started from inside the zip) refuses to start
#   P6 the new zip over the folder, and the folder moved, keep the data
#   P7 an installed copy's data folders are untouched by all of it
# Close IonHamChat before running it on your own computer.
param(
  [Parameter(Mandatory)][string]$Zip,
  [switch]$NoModem
)
$ErrorActionPreference = "Stop"
$script:fails = 0
function Check($name, [bool]$ok, $detail = "") {
  if ($ok) { Write-Output "PASS $name" } else { Write-Output "FAIL $name $detail"; $script:fails++ }
}
$id = "org.mercurychat.desktop"
$installed = @((Join-Path $env:APPDATA $id), (Join-Path $env:LOCALAPPDATA $id))
function Snapshot {
  ($installed | ForEach-Object {
    if (Test-Path $_) { Get-ChildItem $_ -Recurse -Force | ForEach-Object { "$($_.FullName) $($_.Length) $($_.LastWriteTimeUtc.Ticks)" } }
    else { "$_ absent" }
  }) -join "`n"
}
$work = Join-Path ([IO.Path]::GetTempPath()) ("portable check " + [char]0xEB + " " + [guid]::NewGuid().ToString().Substring(0, 8))
New-Item -ItemType Directory $work | Out-Null
$started = @()
function Start-Copy($exe) {
  $err = Join-Path $work ([guid]::NewGuid().ToString() + ".txt")
  $p = Start-Process $exe -PassThru -RedirectStandardError $err
  $null = $p.Handle   # keeps ExitCode readable
  $script:started += $p
  [pscustomobject]@{ Process = $p; Err = $err }
}
function Wait-For([scriptblock]$test, $seconds) {
  $end = (Get-Date).AddSeconds($seconds)
  while ((Get-Date) -lt $end) { if (& $test) { return $true }; Start-Sleep -Milliseconds 250 }
  return $false
}
# What a refused copy says (it also goes to stderr); its message box is then closed.
function Refusal($exe) {
  $c = Start-Copy $exe
  $null = Wait-For { $c.Process.HasExited -or (Get-Content $c.Err -Raw) -match "IonHamChat: " } 15
  Start-Sleep -Milliseconds 500
  $said = "$(Get-Content $c.Err -Raw)"
  if (-not $c.Process.HasExited) { Stop-Process -Id $c.Process.Id -Force }
  $said
}
$before = Snapshot
try {
  Expand-Archive $Zip (Join-Path $work "a")
  $dir = Join-Path $work "a\IonHamChat-Portable"
  $exe = Join-Path $dir "IonHamChat-Portable.exe"
  $data = Join-Path $dir "data"
  Check "P1 the zip has no data folder" (-not (Test-Path $data))

  $o = Join-Path $work "version.txt"
  $v = Start-Process $exe -ArgumentList "--version" -Wait -PassThru -RedirectStandardOutput $o
  $text = Get-Content $o -Raw
  Check "P1 --version says it is portable" ($v.ExitCode -eq 0 -and $text -match "(?m)^portable: ") $text
  if (-not $NoModem) { Check "P1 the bundled modem verifies" ($text -match "(?m)^bundle: verified") $text }

  $first = Start-Copy $exe
  $up = Wait-For { (Test-Path "$data\mercurychat.db") -and (Test-Path "$data\webview\EBWebView") } 30
  Check "P2 its data and page storage are in its folder" $up "$(Get-Content $first.Err -Raw)"
  Start-Sleep -Seconds 8
  Check "P2 it stays up" (-not $first.Process.HasExited)

  $again = Start-Copy $exe
  Check "P3 a second start ends by itself" (Wait-For { $again.Process.HasExited } 15)
  Check "P3 the first is still running" (-not $first.Process.HasExited)

  # Not data: the running copy holds its files open.
  New-Item -ItemType Directory (Join-Path $work "b") | Out-Null
  Get-ChildItem $dir | Where-Object Name -ne "data" | Copy-Item -Destination (Join-Path $work "b") -Recurse
  $said = Refusal (Join-Path $work "b\IonHamChat-Portable.exe")
  Check "P4 another portable copy refuses" ($said -match "already running") $said
  New-Item -ItemType Directory (Join-Path $work "c") | Out-Null
  Copy-Item $exe (Join-Path $work "c\mercurychat.exe")
  $said = Refusal (Join-Path $work "c\mercurychat.exe")
  Check "P4 an installed copy refuses" ($said -match "already running") $said
  Check "P4 the first is still running" (-not $first.Process.HasExited)

  Stop-Process -Id $first.Process.Id -Force
  $first.Process.WaitForExit()

  New-Item -ItemType Directory (Join-Path $work "d") | Out-Null
  Copy-Item $exe (Join-Path $work "d")
  $said = Refusal (Join-Path $work "d\IonHamChat-Portable.exe")
  Check "P5 the program alone refuses" ($said -match "Extract the whole zip") $said

  "kept" | Set-Content "$data\marker.txt"
  Expand-Archive $Zip (Join-Path $work "a") -Force
  $moved = Join-Path $work "moved"
  $ok = Wait-For { try { Move-Item $dir $moved -ErrorAction Stop; $true } catch { $false } } 20
  Check "P6 the folder can be moved after it stops" $ok
  $third = Start-Copy (Join-Path $moved "IonHamChat-Portable.exe")
  Start-Sleep -Seconds 8
  Check "P6 it starts after an update and a move" (-not $third.Process.HasExited) "$(Get-Content $third.Err -Raw)"
  Check "P6 the data is kept" ((Test-Path "$moved\data\marker.txt") -and (Test-Path "$moved\data\mercurychat.db"))
  Stop-Process -Id $third.Process.Id -Force
  $third.Process.WaitForExit()

  Check "P7 the installed copy's folders are untouched" ((Snapshot) -eq $before)
} finally {
  $started | Where-Object { -not $_.HasExited } | ForEach-Object { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue }
  Start-Sleep -Seconds 1
  Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
if ($script:fails) { Write-Output "RESULT FAIL ($script:fails)"; exit 1 }
Write-Output "RESULT PASS"
