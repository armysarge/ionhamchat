# XARA HF virtual audio lab

The Docker image keeps both XARA v0.1.2 instances on private PipeWire virtual
audio devices. A separate IONOS channel connects each transmitter to the other
modem's receiver. Both modems use 2300 Hz bandwidth and a 200 ms lab audio
latency allowance by default. Pass `-e XARA_LAB_AUDIO_LATENCY_MS=450` to
`docker run` if the virtual path delays a modem answer past its call window.
The test uses the default IonHamChat handshake timeout.

The clean calibration and the +3 dB MPM run each passed both call directions
and all four delivery receipts. The impaired calls completed IonHamChat's
handshake in 64.5 and 73.6 seconds. IONOS reported zero clipped samples over
220.2 seconds of audio.

From the repository root in PowerShell, build the image and compile the app
test before starting the audio streams.

```powershell
docker build -t ionhamchat-xara-pipewire:0.1.2 -f lab/xara/Dockerfile lab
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
peak. Fading and waveform power vary the instantaneous received SNR. The
simulator attenuates signal and noise together to leave headroom for peaks.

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

For file transfers, run the clean and impaired paths with fresh output folders
and use `xara_file_audio_loopback` in the Cargo command. A station calls the
other station and offers a 1,152-byte binary file in each direction. The test
checks that the receiver saves the exact bytes, both sides report completion
for the same transfer ID, and both return to listening.

Both directions passed on clean audio and under MPM fading with 3 kHz
Gaussian noise at nominal +3 dB SNR. The validated impaired runs reported
zero clipped samples. The XARA file test allows up to eight minutes after
acceptance for the payload and completion receipt.

To run the paths in parallel, publish one container's ports on 18700–18701
and 18800–18801. Set `ION_XARA_LAB_BASE_PORT=18700` in the test shell for that
container. The file test defaults to both directions. Use
`ION_XARA_LAB_FILE_DIRECTION=forward` or `reverse` to repeat one direction.

To test resume, start a fresh path and use
`xara_resume_audio_loopback` in the Cargo command. The test cuts both stations'
control and data connections after the receiver saves part of a 768-byte file.
The two XARA processes and the virtual audio path stay up. The test checks that
IonHamChat parks the transfer and that reattaching each profile restores
listening. The original receiver then calls back. Both apps must resume the
same transfer ID at the receiver's saved offset, deliver the exact file,
confirm its receipt, and clear the saved resume state.

The clean runs and the +12 dB MPG runs passed in both directions after
resuming at byte 256. The receivers saved all 768 bytes exactly, and the
simulator reported zero clipped samples. For a repeat with noise and fading, use
`-e XARA_LAB_AUDIO_LATENCY_MS=600` as a Docker option, and pass
`--fading MPG --snr 12 --peaks $levels.peak_a $levels.peak_b` after the output
path. The extra latency allowance applies to the virtual audio path.
The MPM attempts stalled during call setup or application negotiation,
before reaching the transfer interruption.

To exercise multipath, interference, and frequency drift together, use
`-e XARA_LAB_AUDIO_LATENCY_MS=600` as a Docker option and pass
`--hf-strength 0.1` after the output path. Run `xara_combined_audio_loopback`
in the Cargo command. Each direction checks two chat receipts and a complete
576-byte file before dropping the host connections during a separate
768-byte transfer. The receiver calls back and both apps verify the resumed
file and its receipt. The audio report records the echoes, intermittent tones,
frequency drift, and clipping independently for each path.

Both call directions passed at strength 0.1. The measured drift ranged from
+0.8 to +2.6 Hz on one path and −2.0 to −0.6 Hz on the other. All chat and file
receipts arrived, both interrupted files resumed at byte 256, and neither the
combined channel nor the IONOS pipe clipped samples.
