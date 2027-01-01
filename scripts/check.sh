#!/usr/bin/env bash
# The gate every change passes before it is committed (docs/DEVELOPING.md).
# CI runs the same script.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo fmt --all --check
# Test hooks must never reach a shipped crate (they carry an arbitrary-payload path).
if grep -rn "test-hooks" src-tauri/Cargo.toml tools/*/Cargo.toml; then
  echo "test-hooks must not be enabled outside mc-core's own dev-dependencies" >&2
  exit 1
fi
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --features mc-core/sim
# The workspace build turns the simulator on (src-tauri enables it); check the
# core without it too, so the cfg(not(feature = "sim")) path keeps compiling.
cargo clippy -p mc-core --all-targets -- -D warnings
# A release build has no simulator (M5 §5.6): the shell builds without it, and a
# stored simulator profile reads as unavailable.
cargo check -p mercurychat --no-default-features
cargo check -p ionhamchat-station --no-default-features
cargo test -p mc-core --test profile
# The bundle build's check that Mercury's transmissions stay under the limit.
bash lab/docker/test-check-mercury-limits.sh
# The bundle build skips a Mercury patch once Mercury has it upstream.
bash lab/docker/test-mercury-patches.sh
node apps/desktop/scripts/check-i18n.mjs
# Themes: contrast (WCAG AA/AAA), no colour literals outside the theme files, apply.ts unit tests.
node apps/desktop/scripts/check-contrast.mjs
node apps/desktop/scripts/check-colours.mjs --self-test
node apps/desktop/scripts/check-colours.mjs
node --test apps/desktop/scripts/apply.test.mjs
node --test apps/desktop/scripts/switchChange.test.mjs
node --test apps/desktop/scripts/pendingMerge.test.mjs
node --test apps/desktop/scripts/busy.test.mjs
node --test apps/desktop/scripts/unsavedForms.test.mjs
# Busy detector settings: the sliders keep the pair Mercury takes (busyTuning.ts).
node --test apps/desktop/scripts/busyTuning.test.mjs
# Desktop notifications: the pure decision (notify.ts).
node --test apps/desktop/scripts/notify.test.mjs
node --test apps/desktop/scripts/chatExtras.test.mjs
# Spell check: the word under the pointer, and which words are underlined (spelling.ts).
node --test apps/desktop/scripts/spelling.test.mjs
# Turn-based games: the rules, what chat counts as a move, and the boards' theme colours (src/games).
node --test apps/desktop/scripts/games.test.mjs
node --test apps/desktop/scripts/gameFrame.test.mjs
node --test apps/desktop/scripts/gamePalette.test.mjs
node --test apps/desktop/scripts/gameScene.test.mjs
# Signed messages: the settings switch and the verified marks.
node --test apps/desktop/scripts/signing.test.mjs
# The station strip's tuning arithmetic (freqStep.ts).
node --test apps/desktop/scripts/freqStep.test.mjs
# Settings → Rig: which boxes show, which PTT choices fit (rigForm.ts).
node --test apps/desktop/scripts/rigForm.test.mjs
node --test apps/desktop/scripts/heardRun.test.mjs
# The Map: Maidenhead locators to positions, and the grid lines (map/maidenhead.ts).
node --test apps/desktop/scripts/maidenhead.test.mjs
# The Map's day and night: the shade lies exactly where the sun is down (map/night.ts).
node --test apps/desktop/scripts/night.test.mjs
# The Propagation page: sun, path, band estimate and heard overlay (propagation.ts).
node --test apps/desktop/scripts/propagation.test.mjs
node --test apps/desktop/scripts/trustedForm.test.mjs
node --test apps/desktop/scripts/linkSecurity.test.mjs
# Callsigns Mercury cannot place calls or send a CQ from (callsignLimit.ts).
node --test apps/desktop/scripts/callsignLimit.test.mjs
# Where a paired modem's spectrum comes from (modems.ts).
node --test apps/desktop/scripts/modems.test.mjs
# Quick messages first in the composer's macro menu (quick.ts).
node --test apps/desktop/scripts/quick.test.mjs
node --test apps/desktop/scripts/transfers.test.mjs
node --test apps/desktop/scripts/wizard.test.mjs
node --test apps/desktop/scripts/third-party.test.mjs
node --test apps/desktop/scripts/logExport.test.mjs
# Contacts sent to logging programs: what the Logbook says of each (logSend.ts).
node --test apps/desktop/scripts/logSend.test.mjs
# The latest broadcasts: the list, its dates and S/N (broadcastList.ts).
node --test apps/desktop/scripts/broadcastList.test.mjs
node --test apps/desktop/scripts/onAir.test.mjs
node --test apps/desktop/scripts/onAirLog.test.mjs
# The waves in the header while the radio transmits (txWave.ts).
node --test apps/desktop/scripts/txWave.test.mjs
# Relay: the carried messages' order and the words under a relayed message (relay.ts).
node --test apps/desktop/scripts/relay.test.mjs
# Planned contacts: the lists, the times in UTC and here, and what the form takes (plans.ts).
node --test apps/desktop/scripts/plans.test.mjs
# Nets: how their texts read, where each station stands and who is next (nets.ts).
node --test apps/desktop/scripts/nets.test.mjs
# Remote access: the port, the QR code's shape and who is connected (remote.ts).
node --test apps/desktop/scripts/remote.test.mjs
# Another station on this screen: what this device may do there (viewer.ts).
node --test apps/desktop/scripts/viewer.test.mjs
# A chat with no link: what it says of its queued messages (queueNote.ts).
node --test apps/desktop/scripts/queueNote.test.mjs
# Waiting for a clear channel: its clocks and the Now cell (channelWait.ts).
node --test apps/desktop/scripts/channelWait.test.mjs
# The station ID notice during a link: when it shows, and its clock (stationId.ts).
node --test apps/desktop/scripts/stationId.test.mjs
# The layouts: what each one has, and what comes back while it needs the operator (layout.ts).
node --test apps/desktop/scripts/layout.test.mjs
# The app tour: its steps, when it is offered, what ends it, and where its spotlight and card go (tour.ts).
node --test apps/desktop/scripts/tour.test.mjs
# Asking before Call and Ping go on the air (callConfirm.ts).
node --test apps/desktop/scripts/callConfirm.test.mjs
# Updates (U1): the words and the notice for what the shell found (updates.ts).
node --test apps/desktop/scripts/updates.test.mjs
# This computer and the tray (A1): the settings rule and the tooltip (desktop.ts).
node --test apps/desktop/scripts/desktop.test.mjs
node --test apps/desktop/scripts/chimes.test.mjs
node --test apps/desktop/scripts/waterfallLook.test.mjs
node --test apps/desktop/scripts/spectrumView.test.mjs
node --test apps/desktop/scripts/bandView.test.mjs
# Every command the window calls is allowed by the shell (build.rs and capabilities/).
node --test apps/desktop/scripts/commands.test.mjs
# The counters beside Heard, Broadcasts and Chats (badges.ts).
node --test apps/desktop/scripts/badges.test.mjs
# Diagnostics on the rail only for development builds and pre-releases.
node --test apps/desktop/scripts/buildKind.test.mjs
node --test apps/desktop/scripts/voiceMode.test.mjs
# The window header: which parts go when it is too full (headerFit.ts).
node --test apps/desktop/scripts/headerFit.test.mjs
# The start-up splash: its page shows the same picture before its script runs (splash.html).
node --test apps/desktop/scripts/splash.test.mjs
# The GitHub workflows: read-only token, actions pinned by commit.
node --test apps/desktop/scripts/workflows.test.mjs
# The text of a GitHub release, and the script that creates it as a draft (never published).
node --test apps/desktop/scripts/releaseNotes.test.mjs
# The updater's latest.json, written when a release is published (U1).
node --test apps/desktop/scripts/latestJson.test.mjs
bash lab/release/test-publish-draft.sh
# The user manual names only labels and pictures that exist (manual/).
node --test apps/desktop/scripts/manual.test.mjs
# Help inside the app: every topic has its words, its place in the manual and a control (help.ts, manual.ts).
node --test apps/desktop/scripts/help.test.mjs
npm --prefix apps/desktop run build

# The UI's TypeScript contract is generated from the Rust types by `cargo test`
# (ts-rs); what is committed must match what the code generates.
b=apps/desktop/src/bindings
if ! git diff --quiet -- "$b" || [ -n "$(git ls-files --others --exclude-standard -- "$b")" ]; then
  echo "UI bindings in $b are out of date: commit what cargo test generated" >&2
  exit 1
fi
