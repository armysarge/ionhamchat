#!/usr/bin/env bash
# Install the station's package on this computer and see that it works: its
# libraries, its modem, and the service answering in a terminal. For a throwaway
# computer or container, as it leaves the package installed.
#   packaging/station/check-deb.sh <package.deb>
set -euo pipefail
deb=$(realpath "${1:?the package}")
fail() { echo "FAIL $*" >&2; exit 1; }
root=(); [ "$(id -u)" = 0 ] || root=(sudo)
"${root[@]}" apt-get install -y -qq "$deb" >/dev/null || fail "it does not install"

! ldd /usr/bin/ionhamchat-station /usr/lib/ionhamchat-station/{mercury,rigctld} | grep "not found" || fail "a library is missing"
# A release carries no simulator.
! grep -aq "SIM1 station notes" /usr/bin/ionhamchat-station || fail "the program contains the simulator"
version=$(ionhamchat-station --version)
grep -q "^bundle: verified" <<< "$version" || fail "the modem: $version"

MC_DATA_DIR=$(mktemp -d)
export MC_DATA_DIR
ionhamchat-station run &
service=$!
trap 'kill "$service" 2>/dev/null || true' EXIT
for _ in $(seq 50); do ionhamchat-station status >/dev/null 2>&1 && break; sleep 0.2; done
ionhamchat-station status | grep "The station answers on port" || fail "the service does not answer"
# It waits for a device, so it is stopped.
code=$(timeout 3 ionhamchat-station pair < /dev/null || true)
grep -q "^IONHAM" <<< "$code" || fail "no pairing code"
kill "$service"
wait "$service" || fail "it did not stop well"
rm -rf "$MC_DATA_DIR"
echo "$version"
echo "PASS $(basename "$deb")"
