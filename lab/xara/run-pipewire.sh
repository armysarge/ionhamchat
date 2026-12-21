#!/usr/bin/env bash
set -euo pipefail

xara=$1
engine=$2
out=$3
shift 3
mkdir "$out"
export XDG_RUNTIME_DIR
XDG_RUNTIME_DIR=$(mktemp -d)
export PULSE_SERVER="unix:$XDG_RUNTIME_DIR/pulse/native"
pids=()
cleanup() {
    for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
    wait || true
    rmdir "$XDG_RUNTIME_DIR/pulse" "$XDG_RUNTIME_DIR" 2>/dev/null || true
}
trap cleanup EXIT
pipewire >"$out/pipewire.log" 2>&1 &
pids+=("$!")
wireplumber >"$out/wireplumber.log" 2>&1 &
pids+=("$!")
pipewire-pulse >"$out/pipewire-pulse.log" 2>&1 &
pids+=("$!")
for attempt in {1..50}; do
    if pactl info >/dev/null 2>&1; then break; fi
    sleep 0.1
done
for sink in xara_tx_a xara_tx_b xara_rx_a xara_rx_b; do
    pactl load-module module-null-sink "sink_name=$sink" channels=1 rate=48000 >/dev/null
done
pactl list short sinks >"$out/sinks.log"
pactl list short sources >"$out/sources.log"
sha256sum "$xara" "$engine" >"$out/binaries.sha256"

for side in a b; do
    if [[ $side == a ]]; then call=N0AAA; port=18500; else call=N0BBB; port=18600; fi
    printf '# PipeWire virtual audio lab\n' >"$out/side-$side.conf"
    "$xara" --config "$out/side-$side.conf" --call "$call" --hf 2300 --audio pulse \
        --capture "xara_rx_$side.monitor" --playback "xara_tx_$side" --addr 0.0.0.0 --port "$port" \
        --kiss-port off --audio-latency-ms "${XARA_LAB_AUDIO_LATENCY_MS:-200}" \
        --debug-log "$out/modem-$side.log" >"$out/stderr-$side.log" 2>&1 &
    pids+=("$!")
done
python3 "$(dirname "$0")/xara-pulse-bridge.py" "$engine" "$out" "$@" >"$out/bridge.log" 2>&1 &
bridge=$!
pids+=("$bridge")
wait "$bridge"
