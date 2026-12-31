# IonHamChat modem adapters

## Start a local external modem with IonHamChat

Select its station profile and open **Settings → Modem → Modem startup**.
Enable startup, choose the executable, and enter any arguments one per line.
Configure the modem to listen on the host ports in the profile. IonHamChat
runs the executable from its own folder. It starts the modem on the next
profile connection, including when the app opens with that profile selected.
**Retry** applies the startup setting when the profile is disconnected.

If the host ports are already in use, IonHamChat tries the existing connection.
It manages only processes it started. The bundled Mercury starts as part of
its built-in profile.

## Try XARA HF in beta 9

Start XARA in HF mode and configure audio and PTT in XARA. In **Settings →
Stations → External modem**, choose **XARA HF (beta)**, then enter the host
and command port. XARA's defaults are 127.0.0.1:8300 for commands and
8301 for data. Reserve both TCP ports for IonHamChat. Beacons and broadcasts
go through XARA's KISS port, 8100 by default: do not start XARA with
`--kiss-port off`, and enter the port if you changed it.

Both stations need IonHamChat and XARA HF. Start with matching 2300 Hz HF
settings. Choose **Send file** in a connected conversation. The receiver
accepts the offer, and the sender sees **Complete** when the receiver saves
and verifies the file. Chat messages use their own delivery receipts.

After an interrupted transfer, call the same station again. When both stations
support file resume, the transfer continues from the bytes the receiver saved.
If IonHamChat lost the connection to XARA, use **Retry** after the modem's host
ports are available, then reconnect to the peer.

### Build and test XARA HF

The Windows lab builds [NR5P's XARA fork](https://github.com/NR5P/xara/tree/d4c1ef74196a3e563f07faf44bceb762f8032ea2)
at commit `d4c1ef74196a3e563f07faf44bceb762f8032ea2` with Rust 1.100.0,
the checked-in Cargo lockfile and the Windows MSVC toolchain. The build
uses `--no-default-features` and the native WASAPI backend.
The runner remaps source paths and enables reproducible linking. Two builds
from separate checkouts on the same Windows toolchain produced identical
executables (SHA-256
`50df606f1897034d9161346a668b2c76f352d6a3600f78ed81ba1c2cbbfb1d11`).

Install VB-Audio Cable A and Cable B, then run from the repository root:

```powershell
./lab/windows/run-xara-chat.ps1 -Output target/xara-chat-lab
```

The runner starts two unregistered XARA processes with crossed virtual audio
and no hardware PTT. It records the built executable's SHA-256, both modem
logs and the application test in the output folder. Each station initiates a
call, verifies both messages and their receipts, and returns to listening.

### Repeat the XARA HF weak-signal test

The [PipeWire lab](../../lab/xara/README.md) builds the same pinned XARA
source for Linux. It uses a dedicated virtual transmit and receive path for
each modem, with IONOS MPM fading and 3 kHz Gaussian noise applied in both
directions. The IonHamChat scenarios verify both call directions, exact
message text and file contents, matching receipts, and interrupted transfers
resumed from a saved offset.

## Try Aether HF

[Aether HF](https://github.com/KK4ODA/aether-hf) takes VARA HF's published
commands. In Aether's Setup, step 5, turn on **External programs** (port 8300,
data on 8301) and **KISS programs** (port 8100). In **Settings → Stations →
External modem**, choose **Aether HF (beta)**. Both stations need IonHamChat and
Aether HF.

It differs from VARA HF in these ways:

- Callsigns have at most 9 characters.
- `PENDING` announces only a call coming in, so a CQ is seen by its PTT.
- `TUNE <dB>` ignores the level and stops after 10 seconds.
- Aether FM refuses the `BW` commands, so it is refused when IonHamChat attaches.

Two Aether 0.3.0-beta.29 programs built from source passed calls, chat, files,
resume, Tune, CQ, beacons and broadcasts on Aether's simulated channel. It has
not been tried with a radio.

### Repeat the Aether HF test

Start two `aetherd` programs, each with its own folder and `station.toml`. The
second one has `connect` in place of `listen`, and its own ports, 18516, 18400
and 18410:

```toml
schema_version = 23
callsign = "K1ABC"
[control]
bind = "127.0.0.1:18515"
[host]
enabled = true
bind = "127.0.0.1:18300"
[kiss]
enabled = true
bind = "127.0.0.1:18310"
[record]
send_to_project = false
[sim]
listen = "127.0.0.1:18600"
snr_db = 20.0
```

```sh
cargo test -p mc-core --features sim --test chat -- --ignored --nocapture --test-threads=1 aether_sim
ION_EVERYONE_LAB=aether \
  cargo test -p mc-core --features sim --test chat -- --ignored --nocapture everyone_audio_loopback
```

## Try VARA HF in beta 8

1. Install and start [VARA HF](https://rosmodem.wordpress.com/) separately at each station. Configure audio and PTT in VARA HF and reserve its host ports for IonHamChat.
2. In Settings → Stations, choose **External modem → VARA HF (beta)**. Use the modem's control host and port. With the local defaults, the control port is 127.0.0.1:8300 and the data port is 8301. Beacons and broadcasts need VARA HF's KISS interface, on port 8100 by default.
3. Put both stations in **Operate** and call the other station by callsign. Both ends need IonHamChat and VARA HF. Confirm the message status moves to **Delivered** after the receiving app acknowledges it.
4. After losing the modem connection, use **Retry** when both host ports are free.

Settings → Modem shows supported features. Choose **Send file** in a connected
conversation. The receiving operator accepts the offer, and the sender sees
**Complete** after the receiving app saves and verifies the file. If an accepted
transfer is interrupted, connect to the same station again. When both stations
support resume, IonHamChat continues from the bytes the receiver saved and
verifies the full file before sending the completion receipt. Spectrum
telemetry and tuning are unavailable. IonHamChat encrypts the link itself
when both stations have encryption on.

### Repeat the VARA HF audio test

Use two dedicated VARA HF installations with separate settings and control
ports 18300 and 18400. The matching data ports are 18301 and 18401. In VARA HF,
set station A's playback to virtual cable A and its recording to cable B.
Set station B's playback to cable B and its recording to cable A. Keep the
lab disconnected from the radio and set PTT to an unused virtual serial port
with RTS and DTR disabled. Close other clients on those ports.

From the repository root in PowerShell:

```powershell
$env:ION_VARA_HF_LAB = "isolated-audio"
cargo test -p mc-core --features sim --test chat vara_hf_audio_loopback -- --ignored --nocapture
```

The test uses two fresh IonHamChat station stores. Each station originates a
call, sends and receives a message, verifies the matching application
receipt, and returns to listening. The test connects only to the modem host
ports. The virtual cables carry all ARQ audio. The Windows lab passed using two
unregistered instances reporting v4.9.0 and the default 2300 Hz bandwidth.

### Repeat the VARA HF weak-signal test

On Windows, follow the [HF benchmark tool setup](../../lab/README.md#one-time-setup)
to build the audio bridge and install VB-Audio Cable, Cable A and Cable B.
Reserve those virtual audio devices for the test and keep the lab disconnected
from the radio. The runner starts two unregistered VARA HF copies from fresh
settings. Use `-VaraDir` for a different installation location and
`-VirtualPttA` and `-VirtualPttB` for your lab's virtual serial ports.

From the repository root in PowerShell:

```powershell
./lab/windows/run-vara-hf-chat.ps1 -Output lab/run/vara-chat-cal
./lab/windows/run-vara-hf-chat.ps1 -Output lab/run/vara-chat-mpm -Calibration lab/run/vara-chat-cal
```

Use `-AudioPython` if NumPy and SoundDevice are installed in a separate Python
environment. The first run measures the transmit peak for each direction
over a clean simulated path. The second applies IONOS MPM fading and 3 kHz
Gaussian noise together with nominal +3 dB SNR and seed 4243. The SNR
references a sine at the calibrated transmit peak. Fading and the transmitted
waveform change the instantaneous received SNR.

The app test checks that both stations can initiate a call, exchange messages
with matching delivery receipts, and return to listening. `chat.log` records
the message IDs and state changes. The `audio` directory records the
impairment settings, simulator block counts, clipping and audio stream faults.

### Repeat the VARA HF file transfer test

After preparing the bridge and recording a calibration as above, run:

```powershell
./lab/windows/run-vara-hf-chat.ps1 -Files -Output lab/run/vara-files-clean
./lab/windows/run-vara-hf-chat.ps1 -Files -Output lab/run/vara-files-mpm -Calibration lab/run/vara-chat-cal
```

Each station initiates one call and sends a binary file spanning multiple
chunks. The test checks the saved bytes and the matching completion receipt
before disconnecting. See `files.log` and the `audio` directory in each result.

### Repeat the VARA HF resume test

```powershell
./lab/windows/run-vara-hf-chat.ps1 -Resume -Output lab/run/vara-resume-clean
```

In each direction the test drops both apps' TCP connections to the modems
mid-transfer, leaving the VARA HF processes and virtual audio running. It
reattaches both station profiles, lets the receiving station place the new
call, and verifies a nonzero resume offset for the original transfer ID.
The receiver saves one byte-identical copy, the sender receives a completion
receipt, and the temporary resume files are cleared. See `resume.log` and
the `audio` directory in the result.

### Repeat the VARA HF multipath, interference and drift tests

Use the same bridge and clean transmit calibration as above.

```powershell
./lab/windows/run-vara-hf-chat.ps1 -Hf -Calibration lab/run/vara-chat-cal -Output lab/run/vara-hf-combined
```

The 48 kHz bridge uses the Data2G echo, drift and interference model at
10% strength by default. Both directions receive echoes delayed by 1.25 ms
and 3 ms, with gains of +0.04 and −0.024. The A → B path drifts around
+1.7 Hz by up to 0.9 Hz on a 31-second cycle. The B → A path drifts around
−1.3 Hz by up to 0.7 Hz on a 39-second cycle. Each path has its own in-band
interference tone (1,350 Hz or 1,650 Hz), active for 1.6 seconds every four
seconds. The tone peaks at 0.011 of full scale and the calibrated transmit
signal peaks at 0.5 of full scale. The runner also accepts `-HfStrength`
and `-HfRxGainDb` for testing other levels.

Each station initiates a call, exchanges chat and receipts, and sends one
file to completion. It then starts another file. The lab cuts both hosts'
connections to the modems, reconnects, and verifies that the original file
transfer resumes from the receiver's saved offset. The results are in
`suite.log`. Check `audio/audio.json` for the measured drift range and
echo and interference peaks on active audio, along with stream fault counts.
This suite uses the desktop's two-minute HELLO window by default.
Use `-ReverseOnly` to start the B → A case with a fresh modem pair.
`-LabHelloSeconds 240` gives the test apps four minutes to exchange
HELLO messages while leaving the desktop app's timeout at two minutes.

VARA HF sessions advertise `ack/1` in their HELLO. When both peers advertise
it, a HELLO_ACK has an 18-byte payload containing its major version, minor
version and 16-byte echoed nonce. Both sides derive the agreed capabilities
from their HELLO messages. Peers without `ack/1` use the original JSON
HELLO_ACK.

## Try Data2G in beta 7

1. Start [Data2G](https://github.com/arodland/Data2G/blob/v0.6.2/docs/user-guide.md) separately at each station. Configure audio and PTT there. Reserve its host ports for IonHamChat. A second TCP client can disconnect the first.
2. In Settings → Stations, select **External modem → Data2G (beta)**. Use the control host and port configured in Data2G. The defaults are 127.0.0.1 and 8300. The data port follows automatically at 8301. Beacons and broadcasts use Data2G's KISS port, 8100 by default, in the broadcast group `IONHAMCHAT`.
3. Check **Settings → Modem**. This adapter supports connected text chat, file transfers, CQ, beacons and broadcasts. For a first test, use two IonHamChat stations on matching Data2G settings with isolated loopback audio. Call the other station by callsign, exchange messages, check delivery receipts, disconnect and reverse the call.
4. If the modem disconnects, check for other clients, then deselect and reselect the station. IonHamChat avoids reconnecting automatically because doing so could take over another session.

Both ends need the IonHamChat application protocol. Selecting Data2G does not make a Mercury station compatible on air. The beta adapter leaves telemetry and tuning unavailable. IonHamChat encrypts the link itself. The capability list describes adapter and port support. A running modem may also refuse individual commands.

## Switch modems

Use the modem button in the operating window to change the connection for
the active station. The menu shows connection status and features. From
**Configure a modem**, fill in the new endpoint and keep the option to use the
active station's history selected. The previous modem settings are available
from the menu when you want to switch back.

The station keeps its conversations, history, drafts and outbox. An existing
profile with the same callsign can supply its modem settings. Its history
stays accessible through that profile in **Settings → Station profiles**.

Finish the call or transmission and wait for PTT to release before switching.
IonHamChat checks both modem and radio PTT when those readings are available.
The core closes the previous task before opening the new connection.

## How to add a modem

Start with [Data2G](src/adapter/data2g.rs) or [VARA HF](src/adapter/vara_hf.rs) for a minimal external adapter.
[Mercury](src/adapter/mercury.rs) shows optional commands, buffer polling and PTT
teardown. These are compiled Rust adapters. Adding one requires rebuilding the app.

### 1. Check the transport

Record a session against a specific modem version. Identify framing, control
and data ports, which side opens each socket, registration replies, callsign
limits, incoming and outgoing events, bandwidth selection, busy reports,
buffer semantics and the owner of audio and PTT. Check how the modem handles
a second TCP client before enabling probes or reconnects.

The [paired TCP client](src/client.rs) assumes CR-delimited control messages,
one outstanding command with an OK/WRONG acknowledgement, and an ordered
binary stream. It handles deadlines, socket lifetimes and acknowledgement
ordering. For a serial, framed or non-acknowledging modem, first introduce a
transport that can expose the same session events and byte stream. Keep MCH/1
HELLO, message IDs, receipts, duplicate suppression, history and retries in
[mc-core](../mc-core/src/session.rs).

### 2. Implement the dialect

Create `src/adapter/example.rs`. This outline assumes the modem accepts the
shared call, listen and bandwidth commands. Check those assumptions with a
fixture before using it.

```rust
use super::{ModemAdapter, ModemCapabilities};
use crate::Command;

pub(super) struct Example;

impl ModemAdapter for Example {
    fn name(&self) -> &'static str { "Example" }

    fn capabilities(&self) -> ModemCapabilities {
        ModemCapabilities {
            connected_chat: true,
            files: false,
            broadcast: false,
            tune: false,
            tune_level: false,
            telemetry: false,
            // Every modem has it: with no encryption of its own, the app encrypts.
            encryption: true,
            native_encryption: false,
            busy_control: false,
        }
    }

    fn encode(&self, cmd: &Command) -> Option<String> {
        use Command::*;
        matches!(cmd, MyCall(_) | Listen(_) | Bw(_) | Connect { .. } |
                 Disconnect | Abort).then(|| cmd.wire())
    }
}
```

Register `mod example;`, add `Example` to `ModemDriver` and map it to
`&example::Example` in [adapter.rs](src/adapter.rs). The compiler checks that
every driver has an implementation.

| Hook | Responsibility |
| --- | --- |
| `startup` | Required commands before MYCALL and REGISTERED. |
| `idle` | Required commands after registration. The default disables listening and sets bandwidth. |
| `optional_setup` | Best-effort controls. A rejected optional command may be skipped. |
| `encode` | Translate a supported command, including its terminator. Return `None` to refuse locally. |
| `event` | Normalize incoming lines into [ControlEvent](src/control.rs). Preserve caller and destination order. |
| `poll_buffer` | Opt in to the Mercury BUFFER query and stale transmit queue cleanup only if both are supported. |
| `wait_for_ptt` | Opt in if the modem reports teardown keying. |
| `auto_reconnect` | Opt in only if opening a socket cannot evict another client. |
| `kiss_command` | The KISS command, port included, that carries a payload to everyone. `None` if the modem names a port in answer to `BroadcastOpen`, sent from `optional_setup`. |
| `broadcast_capacity` | The longest payload of a broadcast. The default suits every current modem but Mercury, whose limit follows its listen mode. |
| `cq_evidence`, `transmit_window` | What shows that a CQ went on the air, and how long a broadcast may take to be seen there. |
| `sn_before_cq` | Whether an SN line just before CQFRAME is that CQ's S/N. |

### 3. Register a station profile

1. In [profile.rs](../mc-core/src/profile.rs), add an external `ModemTarget`
   variant with the necessary connection fields. Map it in `driver()` and
   validate the host, every port and any derived ports. Restrict capabilities
   when optional ports are absent.
2. Update `to_row` and `from_row` with a stable storage tag. Preserve the
   existing Mercury tags. Test old profiles, invalid input and a round trip
   in [profile tests](../mc-core/tests/profile.rs).
3. In [app/modem.rs](../mc-core/src/app/modem.rs) resolve the endpoint and
   pass the driver to the shared attach path. Reuse its lock and shutdown
   handling. For exclusive clients update `probe_would_disrupt` and test
   overlapping ports. Avoid opening a connection just to see if it responds.

### 4. Connect the desktop and feature gates

- Add the profile option and its fields to [ProfileForms.vue](../../apps/desktop/src/components/ProfileForms.vue).
  Include the modem kind in profile matching. Map external setup in Wizard.vue
  and label the station in Settings.vue, App.vue and SessionPanel.vue.
- The core publishes `AppSnapshot.modemCapabilities` by profile ID.
  [store.ts](../../apps/desktop/src/store.ts) selects the current entry.
  Use those flags for controls and explanations. Keep runtime probes and peer
  negotiation as additional checks. A feature flag alone cannot implement a
  new broadcast protocol or telemetry channel.
- Enforce the same restrictions in the core and adapter. Never silently send
  clear text when encryption is required. Filter unsupported file capabilities
  before HELLO. A drained modem queue never proves delivery.
- For a new feature, add a field to `ModemCapabilities`, set it explicitly on
  every adapter, update all four locales and the `features.` key list in
  `apps/desktop/scripts/check-i18n.mjs`. Regenerate bindings with the Rust
  tests below. Do not hand-edit generated TypeScript.

### 5. Test the adapter

Use the [Data2G fixture and live test](../mc-core/tests/chat/data2g.rs) as a
template. Cover refused commands, unsolicited events, both call directions,
binary-safe chat, receipts, disconnects, socket loss, and switching profiles
with a queued message. Run from the repository root.

```sh
cargo test -p mercury-adapter --lib
cargo test -p mc-core --features sim --lib --test profile --test chat --test modem
cargo clippy --workspace --all-targets -- -D warnings
node apps/desktop/scripts/check-i18n.mjs
npm --prefix apps/desktop run build
```

## Repeat the CQ, beacon and broadcast test

Start two hosts of one modem on crossed virtual audio, each with its KISS port
10 above its control port. The test sends a CQ, a beacon and a broadcast each
way and checks that the other station lists them. `ION_EVERYONE_LAB` is
`data2g`, `varaHf`, `xara` or `aether`:

```sh
ION_EVERYONE_LAB=data2g ION_EVERYONE_PORTS=18300,18400 \
  cargo test -p mc-core --features sim --test chat -- --ignored --nocapture everyone_audio_loopback
```

## Repeat the Data2G audio test

With Docker running Linux containers, Python 3.9+, Rust and free localhost
ports 18300–18301 and 18400–18401, run `python lab/data2g/run.py`. The runner
downloads the pinned [Data2G 0.6.2 Linux x86-64 release](https://github.com/arodland/Data2G/releases/tag/v0.6.2),
checks its SHA-256 and builds a disposable lab container. It keeps the image,
download and modem logs for reuse. Logs are under `target/data2g-lab/`.

Two real `data2g-host` processes exchange 8 kHz mono float audio through crossed
named pipes. Each has its own control and data sockets. Two fresh IonHamChat
services call each other in turn and exchange a message and reply on each call.
The test checks text, IDs, sender receipts, history counts and return to
listening. No sound card, rig, physical PTT or RF path participates.

### Resume a Data2G file

An unexpected link loss pauses an accepted transfer if both stations negotiated
resume support. Call the same peer again to continue from the receiver's saved
wire offset. The file offer keeps its original ID and metadata. Peers that
negotiated `file-resume/1` can answer with `FILE_RESUME_AT`, which carries the
saved wire-byte offset and chunk limit. A receiver that already published the
file can repeat its completion receipt. If the host sockets closed, first reconnect to Data2G using the
station's **Retry** control. The final file is verified before it is published
and acknowledged. An explicit disconnect or cancel ends the active transfer.

A station can keep one paused outgoing and one paused incoming file. A newer
interruption in the same direction supersedes the previous checkpoint. Use
**Discard saved transfer** in Files to remove the paused copy.

Run `python lab/data2g/run.py --test resume --channel clean` to reproduce the
recovery test. It cuts both apps' host sockets part-way through a file, restores
the connections, and reconnects the RF session with the receiver placing the
second call. It checks that the same transfer resumes at a nonzero offset and
publishes exactly one matching file. The test records its log under
`target/data2g-lab/resume-clean/`.

### Test file transfers

Add `--test files` to the lab command. Each Data2G station initiates one call
and sends a 2,304-byte binary file. The other station accepts it and checks
the saved bytes. Both stations must report completion using the same transfer
ID before the test disconnects. The test uses the standard IonHamChat file
protocol, including the receiver's completion receipt.

```sh
python lab/data2g/run.py --test files --channel clean
python lab/data2g/run.py --test files --channel weak
```

File runs save logs under `target/data2g-lab/files-<profile>/`.

### Simulate a weak path

Run one profile at a time. Each command runs both call directions through the
same chat and receipt assertions. The default `clean` profile connects the
two modem audio pipes directly.

| Command | Added Gaussian noise RMS | Fade depth |
| --- | ---: | ---: |
| `python lab/data2g/run.py --channel noise` | 0.18 | 0 dB |
| `python lab/data2g/run.py --channel fading` | 0.15 | 8 dB |
| `python lab/data2g/run.py --channel weak` | 0.25 | 10 dB |
| `python lab/data2g/run.py --channel deep` | 0.38 | 12 dB |

[The channel](../../lab/data2g/channel.py) applies a smooth sinusoidal loss
in dB to the entire waveform. K1ABC → W2XYZ uses a 5.3 s period, and the
reverse direction uses 6.7 s. Each direction has its own seeded noise stream
and initial fade phase. Noise continues through silence. The same fixed
headroom is applied to signal and noise. Scheduling affects which part of a
fade each burst encounters.

Inspect `target/data2g-lab/<profile>/chat.log` for matching message IDs and
receipts and the two callsign logs for modem retries. Each run replaces that
profile's logs. For impaired paths, `ab.csv` records K1ABC → W2XYZ and
`ba.csv` the reverse. Each row describes 100 ms before the common headroom
scaling. The summary computes `20 log10(faded RMS / noise RMS)` across the
full 0–4 kHz audio band for blocks with original RMS ≥ 0.01. It includes call
setup, control bursts and retries. Use these figures to compare lab runs only.
This model omits multipath delay, frequency drift, interference and radio
hardware. A successful run does not establish an on-air sensitivity limit.

### Test with multipath, interference and frequency drift

Run `python lab/data2g/run.py --channel hf --test suite` from the repository
root. The suite makes fresh connections for chat, file transfer, and a
cut-and-resume test with each station as the file sender. Logs and the two
directional channel traces are saved separately for each test.

Both paths have continuous Gaussian noise (RMS 0.10 before headroom scaling)
and flat fades up to 6 dB. The multipath model adds echoes delayed by 1.25 ms
and 3.0 ms, with gains of +0.40 and −0.24 relative to the direct path.
K1ABC → W2XYZ has a frequency offset of +17 ± 9 Hz on a 31-second cycle.
W2XYZ → K1ABC uses −13 ± 7 Hz on a 39-second cycle. The interference is
a 1,350 Hz or 1,650 Hz tone, depending on direction, with peak amplitude
0.11 and a 1.6-second burst every four seconds. The phases differ by direction.

The channel shifts the real audio spectrum using a continuous quadrature
signal so that all modem tones receive the same frequency offset. The
HF trace reports echo and interference RMS alongside the applied drift and
the signal-to-interference-plus-noise ratio over active blocks. This is a
repeatable audio model with fixed echo taps and a narrowband interferer.
