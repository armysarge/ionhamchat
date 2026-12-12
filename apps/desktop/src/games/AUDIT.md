# MercuryChat Games audit | 12 December 2026

Reviewed the six-game branch at 9ea4f45 and its integration with the desktop
chat store, history, Tauri permissions, dependencies and simulated transport.
This is a scoped code review and regression test, not certification of the
whole application. The separate signed-messages working tree is outside scope.

## Findings and changes

| Priority | Finding | Change and evidence |
| --- | --- | --- |
| High | The Rust lockfile included serde_json 1.0.154, covered by three RustSec advisories. | Updated to 1.0.157. The three entries cleared in the repeat scan. A dependency finding does not establish that an application path was affected. |
| High | The Games controls relied on the stored profile flag during receive-only changes. | Use live receive-only and pending state, reject stale or closed views, and check the active profile before sending or retrying. This is a UI guard. It does not cancel already queued chat. |
| High | Full snapshot recovery could leave Games behind chat history. | Recreate the view on core resync and re-read the active profile. Ignore stale responses. |
| Medium | Every message state change replayed every game, including expensive chess calculations. | Process turns incrementally. Receipts update the matching message without applying its move again. Delay chess allocation until acceptance. Render 40 match entries at a time. |
| Medium | A send error removed the board and retry controls. | Keep the list and board mounted when a command fails. Browser test simulates a queue error. |
| Medium | Lost private data could cause valid past hit reports to be discarded. | Validate stored ship lengths, direction, boundaries and overlap. Preserve historical results when private data is unavailable, block play and never regenerate an active fleet. |
| Medium | The 3D view could become blank on graphics loss. | Shared rendering lifecycle starts in 2D, releases the renderer on unmount, skips hidden rendering and falls back on context loss. Tested by losing a WebGL context and playing the next turn in 2D. |
| Low | Narrow displays, dark pieces, a missing rock glyph and inherited button styling reduced readability. | Adjusted grid spacing, contrast, lighting, labels and wrapping. Checked the six boards at 340 and 860 CSS pixels. |

## Security and release considerations

- The desktop and root npm audits reported zero known vulnerabilities during this review.
  A new development-only Playwright dependency runs the browser checks.
- The Rust lockfile also moved serde, serde_core and serde_derive to 1.0.230 and
  pin-project-lite to 0.2.19 to clear four withdrawn-version warnings.
- Cargo audit still flags curve25519-dalek 4.1.3 via x25519-dalek 2.0.1.
  RustSec identifies the affected backend as nightly-only for this version.
  The reviewed build used stable Rust 1.100.0. The advisory excludes the
  X25519 x-only operation. Reassess before changing compiler, cryptographic
  backend or signature implementation. The scanner finding is not suppressed.
- RustSec also lists an unsoundness warning for glib and maintenance warnings
  for chrono, proc-macro-error, zbus_names, zvariant and zvariant_derive.
  Review the platform dependency tree before Linux distribution. These warnings
  were not resolved by the game corrections.
- Game messages are visible in chat and use the underlying transport identity.
  There is no independent signature, anti-cheat or state reconciliation.
  A valid manually composed frame can count as a turn. Battleships relies on
  honest remote hit reports and private local storage on the original device.
  Protect chat exports and station data accordingly.
- Reopening the view still reads all chat pages. Long histories and large
  invitation volumes can make initial restore slow. There is no cross-device
  recovery for a missing private fleet.
- No new Tauri privileges were introduced. The test fixture stubs IPC in a
  browser and is outside the production Vite entry points.

## Reproduction

From apps/desktop with Node 24 and Chrome installed, run npm ci, npm run
test:games, npm run test:games-ui, npm run check:i18n and npm run build.
The UI suite uses local Vite and a simulated station. It covers the six boards,
turn submission, narrow layout, receive-only transitions, error handling,
graphics loss and multi-page restoration. The rules suite covers both player
perspectives, end states, sequencing, chess special moves and fleet validation.

From the repository root run the following for the selected Rust suites.

~~~sh
cargo test --locked -p mch-protocol -p mc-storage -p mc-core --features sim --lib --test chat --test events --test peer_identity --test profile --test encryption_privacy --test encrypted_session --test encryption --test gaps --test extras --test service --test sim --no-fail-fast
cargo audit
~~~

Live radio, packaged Tauri WebViews, real GPU drivers, Linux and Raspberry Pi
were not exercised. A two-station hardware run remains necessary before release.

## Advisory references

- https://rustsec.org/advisories/RUSTSEC-2026-0649.html
- https://rustsec.org/advisories/RUSTSEC-2026-0650.html
- https://rustsec.org/advisories/RUSTSEC-2026-0659.html
- https://rustsec.org/advisories/RUSTSEC-2026-0620.html
- https://rustsec.org/advisories/RUSTSEC-2024-0429.html

## Recorded results

- All 20 game tests passed. The Chrome suite passed, including an incoming
  Battleships invitation, uncertain receipt, retry, reload and missing fleet.
- Type checking and the production web build passed. Vite reported large
  chunks and an existing mixed static/dynamic plugin-dialog import. The
  localization check passed for 1,651 keys across four locales.
- With the final lockfile, 531 of 535 selected Rust tests passed in the first
  combined run. Three typing tests timed out waiting for the simulator to
  listen. The reaction test did not receive its expected event in five seconds.
  All 21 extras tests then passed with two workers and again at default
  concurrency. No assertions or timeouts were changed. The initial failures
  are intermittent and the root cause remains unconfirmed.
- One early browser smoke run timed out opening the next invitation. It
  passed on repeat. The checked-in browser suite also passed. These runs
  used mocked chat IPC, with the Rust transport tested separately.
