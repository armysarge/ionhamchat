# XARA HF weak-signal loopback

The Docker image keeps both XARA v0.1.2 instances on private PipeWire virtual
audio devices. A separate IONOS channel connects each transmitter to the other
modem's receiver. Both modems use 2300 Hz bandwidth and a 200 ms lab audio
latency allowance. The test uses the default IonHamChat handshake timeout.

The clean calibration and the +3 dB MPM run each passed both call directions
and all four delivery receipts. The impaired calls completed IonHamChat's
handshake in 64.5 and 73.6 seconds. IONOS reported zero clipped samples over
220.2 seconds of audio.

From the repository root in PowerShell, build the image and compile the app
test before starting the audio streams.

```powershell
docker build -t ionhamchat-xara-pipewire:0.1.2 lab/xara
cargo test -p mc-core --features sim --test chat --no-run
New-Item -ItemType Directory -Force target/xara-pipewire
```

Start with a clean calibration. Supply a new child directory of `/out` for
each run. The four modem ports need to be free on the host.

```powershell
$run = 'calibration'
docker run -d --name ion-xara-loopback `
    -p 127.0.0.1:18500-18501:18500-18501 -p 127.0.0.1:18600-18601:18600-18601 `
    -v "${PWD}/target/xara-pipewire:/out" ionhamchat-xara-pipewire:0.1.2 "/out/$run"
```

Once `target/xara-pipewire/$run/ready` exists, run both call directions and shut
down the bridge so it can write its report.

```powershell
$env:ION_XARA_LAB = 'isolated-audio'
try {
    cargo test -p mc-core --features sim --test chat xara_audio_loopback -- --ignored --nocapture 2>&1 |
        Tee-Object -FilePath "target/xara-pipewire/$run/chat.log"
    $appStatus = $LASTEXITCODE
} finally {
    New-Item -ItemType File "target/xara-pipewire/$run/stop" | Out-Null
}
$bridgeStatus = docker wait ion-xara-loopback
docker rm ion-xara-loopback
if ($appStatus -ne 0 -or $bridgeStatus -ne '0') {
    throw "XARA lab failed (app=$appStatus, bridge=$bridgeStatus)"
}
```

For the impaired run, use the measured transmit peaks from the clean run's
`audio.json`. The requested SNR references a sine at the calibrated transmit
peak. Fading and waveform power vary the instantaneous received SNR.

```powershell
$levels = Get-Content target/xara-pipewire/calibration/audio.json -Raw | ConvertFrom-Json
$run = 'mpm3'
docker run -d --name ion-xara-loopback `
    -p 127.0.0.1:18500-18501:18500-18501 -p 127.0.0.1:18600-18601:18600-18601 `
    -v "${PWD}/target/xara-pipewire:/out" ionhamchat-xara-pipewire:0.1.2 "/out/$run" `
    --snr 3 --peaks $levels.peak_a $levels.peak_b
```

Repeat the app test and shutdown commands for this run. Check for four
matching delivery receipts in `chat.log`, a successful container exit, and
the noise levels and clipping counts in `ionos.log`. The impaired run uses
3 kHz Gaussian noise and IONOS MPM fading with base seed 4243.
