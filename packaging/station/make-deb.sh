#!/usr/bin/env bash
# The Debian package of the station without a window (crates/ionhamchat-station),
# for the computer it runs on: Raspberry Pi OS (64-bit), Debian or Ubuntu.
#   packaging/station/make-deb.sh <ionhamchat-station> <out folder> [<modem folder>]
# The modem folder holds the built-in modem for this kind of computer (mercury,
# rigctld, BUILD.txt, MANIFEST.sha256). The program must have been built with
# MC_BUNDLE_MANIFEST naming that manifest. Without it the package has no modem.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
program=${1:?the built program} out=${2:?the out folder} modem=${3:-}
arch=$(dpkg --print-architecture)
# (It fails here, as its modem is not installed yet, but names its version first.)
version=$({ "$program" --version 2>/dev/null || true; } | sed -n '1s/^IonHamChat station //p')
test -n "$version" || { echo "FAIL $program does not say its version" >&2; exit 1; }
# A pre-release sorts before its release (lab/release/release-linux.sh).
version=${version/-/\~}

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
install -Dm755 "$program" "$root/usr/bin/ionhamchat-station"
install -Dm644 "$here/ionhamchat-station.service" "$root/usr/lib/systemd/user/ionhamchat-station.service"
install -Dm644 "$here/../../LICENSE" "$root/usr/share/doc/ionhamchat-station/copyright"
install -Dm644 "$here/../../THIRD-PARTY.md" "$root/usr/share/doc/ionhamchat-station/THIRD-PARTY.md"
if [ -n "$modem" ]; then
  test -f "$modem/MANIFEST.sha256" || { echo "FAIL no built-in modem in $modem" >&2; exit 1; }
  for f in "$modem"/*; do
    case $(basename "$f") in mercury | rigctld) mode=755 ;; *) mode=644 ;; esac
    install -Dm$mode "$f" "$root/usr/lib/ionhamchat-station/$(basename "$f")"
  done
fi
mkdir -p "$root/DEBIAN" "$out"
cat > "$root/DEBIAN/control" <<CONTROL
Package: ionhamchat-station
Version: $version
Architecture: $arch
Maintainer: Shaun Scholtz <armysarge@users.noreply.github.com>
Section: hamradio
Priority: optional
Depends: libc6, libasound2t64 | libasound2, libpulse0
Homepage: https://github.com/armysarge/ionhamchat
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Description: IonHamChat station without a window
 Keyboard chat and file transfer over HF radio. This is the station alone, for a
 Raspberry Pi or another computer beside the radio. You use it from IonHamChat
 on another computer, over an encrypted connection.
CONTROL
deb="$out/ionhamchat-station_${version}_$arch.deb"
dpkg-deb --root-owner-group --build "$root" "$deb" >/dev/null
echo "$deb"
