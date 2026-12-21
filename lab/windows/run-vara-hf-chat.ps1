param(
    [Parameter(Mandatory)][string]$Output,
    [string]$Calibration,
    [switch]$Files,
    [switch]$Resume,
    [switch]$Hf,
    [ValidateRange(0.01,1)][double]$HfStrength = 0.1,
    [ValidateRange(-30,0)][double]$HfRxGainDb = 0,
    [switch]$ReverseOnly,
    [ValidateRange(0,360)][int]$LabHelloSeconds = 0,
    [ValidateSet('MPG','MPM','MPP','MPD')][string]$Fading = 'MPM',
    [double]$SnrDb = 3,
    [int]$Seed = 4243,
    [string]$VaraDir = 'C:\VARA',
    [string]$AudioPython = 'python',
    [string]$VirtualPttA = 'COM7',
    [string]$VirtualPttB = 'COM8'
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot/../..").Path
$tools = "$root/lab/run/hf-benchmark-sources"
$engine = (Resolve-Path "$tools/ionos_pipe_48k_gain.exe").Path
$capture = (Resolve-Path "$tools/hf-process-audio.exe").Path
$python = (Get-Command $AudioPython -CommandType Application).Source
$out = [IO.Path]::GetFullPath($Output)
$ports = @(18300, 18400)
if (Test-Path -LiteralPath $out) { throw "Use a new result directory: $out" }
if (Get-NetTCPConnection -State Listen -LocalPort 18300,18301,18400,18401 -ErrorAction SilentlyContinue) {
    throw 'VARA HF lab ports are already in use'
}
if ($Files -and $Resume) { throw 'Choose Files or Resume for a single run' }
if ($Hf -and !$Calibration) { throw 'Pass the clean transmit calibration for the HF profile' }
$calibrate = !$Calibration -and !$Files -and !$Resume
if ($Calibration) {
    $levels = Get-Content -LiteralPath "$Calibration/audio/audio.json" -Raw | ConvertFrom-Json
    if ($levels.mode -ne 'WGN' -or $null -ne $levels.snr_db -or
        $levels.peak_a -le 0 -or $levels.peak_b -le 0) {
        throw 'Expected transmit peaks from a successful clean calibration run'
    }
    foreach ($direction in 'forward','reverse') {
        $result = Get-Content -LiteralPath "$Calibration/$direction/result.json" -Raw | ConvertFrom-Json
        if (!$result.verified -or $result.teardown_error) { throw "Calibration failed in the $direction direction" }
    }
}

$null = New-Item -ItemType Directory -Path $out
$audio = Join-Path $out 'audio'
$modems = @()
$bridge = $null
$previousLab = $env:ION_VARA_HF_LAB
$previousDirection = $env:ION_VARA_HF_REVERSE_ONLY
$previousHello = $env:ION_VARA_HF_HELLO_SECONDS
$invariant = [Globalization.CultureInfo]::InvariantCulture
try {
    foreach ($index in 0,1) {
        $dir = Join-Path $out "station-$index"
        $null = New-Item -ItemType Directory -Path $dir
        foreach ($file in 'VARA.exe','Data.dat','VARAHF500.dat','VARAHF2300.dat','VARAHF2750.dat') {
            Copy-Item -LiteralPath (Join-Path $VaraDir $file) -Destination $dir
        }
        $inputName = @('CABLE-B Output (VB-Audio Cable ', 'CABLE-A Output (VB-Audio Cable ')[$index]
        $port = $ports[$index]
        $virtualPtt = @($VirtualPttA, $VirtualPttB)[$index]
        # Use a fresh unregistered configuration and virtual endpoints only.
        @"
[Soundcard]
Input Device Name=$inputName
Output Device Name=CABLE Input (VB-Audio Virtual C
Channel=0
[PTT]
Rig=0
PTTPort=$virtualPtt
CATPort=$virtualPtt
RTS=0
DTR=0
Via=0
[Setup]
TCP Command Port=$port
RA-Board PTT=0
Updates=0
CW ID=0
ATU=0
Enable KISS=0
[Log]
Enable SysLog=0
CommandsLog=1
"@ | Set-Content -LiteralPath (Join-Path $dir 'VARA.ini') -Encoding ascii
        $exe = Join-Path $dir 'VARA.exe'
        $modems += Start-Process -FilePath $exe -WorkingDirectory $dir -WindowStyle Hidden -PassThru
        Get-FileHash -LiteralPath $exe | Select-Object -ExpandProperty Hash |
            Set-Content -LiteralPath (Join-Path $dir 'binary-sha256.txt')
    }
    $null = New-Item -ItemType Directory -Path $audio
    $mode = if ($Hf) { 'HF' } elseif ($Calibration) { $Fading } else { 'WGN' }
    $bridgeArgs = @("$PSScriptRoot/hf-ionos-bridge.py", '--engine', $engine, '--output', $audio,
                    '--mode', $mode, '--seed', $Seed, '--loopback', $capture,
                    '--pids', $modems[0].Id, $modems[1].Id, '--playback-prefill', 4)
    if ($Calibration) {
        $bridgeArgs += @('--peaks',
                         $levels.peak_a.ToString($invariant), $levels.peak_b.ToString($invariant),
                         '--normalize')
        if ($Hf) {
            $bridgeArgs += @('--hf-strength', $HfStrength.ToString($invariant),
                             '--rx-gain-db', $HfRxGainDb.ToString($invariant))
        } else {
            $bridgeArgs += @('--snr', $SnrDb.ToString($invariant), '--rx-gain-db', '-12')
        }
    }
    $bridgeArgs = $bridgeArgs | ForEach-Object { if ($_ -match '\s') { '"' + $_ + '"' } else { $_ } }
    $bridge = Start-Process -FilePath $python -ArgumentList $bridgeArgs -WindowStyle Hidden -PassThru `
        -RedirectStandardError (Join-Path $audio 'stderr.log')
    $ready = Join-Path $audio 'ready'
    for ($i = 0; $i -lt 20 -and !(Test-Path -LiteralPath $ready); $i++) {
        if ($bridge.HasExited) { break }
        Start-Sleep -Seconds 1
    }
    if (!(Test-Path -LiteralPath $ready)) { throw "Audio bridge did not start. See $audio/stderr.log" }

    if ($calibrate) {
        foreach ($direction in 'forward','reverse') {
            $order = if ($direction -eq 'forward') { @(18300,18400,'N0AAA','N0BBB') } else { @(18400,18300,'N0BBB','N0AAA') }
            & $python "$PSScriptRoot/hf-arq-benchmark.py" --ports $order[0] $order[1] --calls $order[2] $order[3] `
                --modem VARA --channel CLEAN --bytes 128 --timeout 90 --output "$out/$direction" |
                Tee-Object -FilePath "$out/$direction.json"
            if ($LASTEXITCODE -ne 0) { throw "Clean calibration failed in the $direction direction" }
        }
    } else {
        $env:ION_VARA_HF_LAB = 'isolated-audio'
        $env:ION_VARA_HF_REVERSE_ONLY = if ($ReverseOnly) { '1' } else { $null }
        $env:ION_VARA_HF_HELLO_SECONDS = if ($LabHelloSeconds) { "$LabHelloSeconds" } else { $null }
        $test, $log = if ($Resume) {
            'vara_hf_resume_audio_loopback', 'resume.log'
        } elseif ($Files) {
            'vara_hf_file_audio_loopback', 'files.log'
        } elseif ($Hf) {
            'vara_hf_combined_audio_loopback', 'suite.log'
        } else {
            'vara_hf_audio_loopback', 'chat.log'
        }
        cargo test --manifest-path "$root/Cargo.toml" -p mc-core --features sim --test chat $test `
            -- --ignored --nocapture 2>&1 | Tee-Object -FilePath "$out/$log"
        if ($LASTEXITCODE -ne 0) { throw "VARA HF test failed. See $out/$log" }
        if ($bridge.HasExited) { throw "Audio bridge stopped during the test. See $audio/stderr.log" }
    }
} finally {
    $env:ION_VARA_HF_LAB = $previousLab
    $env:ION_VARA_HF_REVERSE_ONLY = $previousDirection
    $env:ION_VARA_HF_HELLO_SECONDS = $previousHello
    if ($bridge -and !$bridge.HasExited) {
        $null = New-Item -ItemType File -Path (Join-Path $audio 'stop')
        if (!$bridge.WaitForExit(8000)) { Stop-Process -InputObject $bridge }
    }
    foreach ($modem in $modems) {
        if (!$modem.HasExited) { Stop-Process -InputObject $modem }
        $null = $modem.WaitForExit(5000)
    }
}
if ($bridge.ExitCode -ne 0) { throw "Audio bridge failed. See $audio/stderr.log" }
$report = Get-Content -LiteralPath "$audio/audio.json" -Raw | ConvertFrom-Json
$engineLog = Get-Content -LiteralPath "$audio/ionos.log" -Raw
if ($engineLog -notmatch '(?m)^BLOCKS (\d+) \([^)]+\), clipped (\d+)\s*$' -or
    [long]$Matches[1] -ne $report.impairment_blocks -or [long]$Matches[2] -ne 0 -or
    $report.engine_exit_code -ne 0 -or $report.impairment_blocks -eq 0 -or
    $report.sample_errors -or $report.input_overflow -or $report.output_underrun -or $report.normalization_clipped_samples) {
    throw "Audio bridge reported faults. See $audio/audio.json"
}
if ($Hf) {
    $paths = $report.hf_paths
    if ($report.mode -ne 'HF' -or $report.hf_strength -ne $HfStrength -or $paths.Count -ne 2) {
        throw "Missing HF channel diagnostics in $audio/audio.json"
    }
    foreach ($path in $paths) {
        if (!$path.active_blocks -or $path.clipped_samples -or
            $path.echo_peak -le 0 -or $path.interference_peak -le 0 -or $path.drift_low_hz -ge $path.drift_high_hz) {
            throw "HF path diagnostics failed. See $audio/audio.json"
        }
    }
}
