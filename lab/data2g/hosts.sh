#!/usr/bin/env bash
set -euo pipefail
cd /opt/data2g
export LANG=C.UTF-8 LD_LIBRARY_PATH="$PWD/lib"
mkfifo /tmp/ab /tmp/ba
start_host() {
  local call=$1 port=$2 audio=$3
  bin/data2g-host --mycall "$call" --listen 0.0.0.0 --command-port "$port" \
    --kiss-port "$((port+10))" --no-rig --no-tci --ptt-method vox --audio-io "pipe:$audio" \
    --config "/tmp/$call.ini" --log-level DEBUG >"/tmp/$call.log" 2>&1 &
}
if [[ "$CHANNEL" == clean ]]; then
  start_host K1ABC 18300 /tmp/ba,/tmp/ab
  start_host W2XYZ 18400 /tmp/ab,/tmp/ba
else
  mkfifo /tmp/a_rx /tmp/b_rx
  python3 /opt/channel.py /tmp/ab /tmp/b_rx 2718 5.3 >/tmp/ab.csv &
  python3 /opt/channel.py /tmp/ba /tmp/a_rx 3141 6.7 >/tmp/ba.csv &
  start_host K1ABC 18300 /tmp/a_rx,/tmp/ab
  start_host W2XYZ 18400 /tmp/b_rx,/tmp/ba
fi
wait -n
exit 1
