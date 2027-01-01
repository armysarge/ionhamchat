# IonHamChat roadmap

IonHamChat was formerly MercuryChat.

IonHamChat is in beta. It has not been tested on air beyond one radio, an Icom IC-7300. The dates below are targets, not promises.

| Release | Target |
| --- | --- |
| Public beta (Windows and Linux) | Out: 0.5.0-beta.1 (6 December), beta.2 (9 December), beta.3 (12 December) and beta.4 (14 December 2026) |
| Beta 6 | Released 19 December 2026 |
| Beta 7 | Released 20 December 2026 |
| Beta 8 | Released 21 December 2026 |
| Beta 9 | Released 22 December 2026 |
| Beta 10 | Released 22 December 2026 |
| Beta 11 | [Released 23 December 2026](https://github.com/armysarge/ionhamchat/releases/tag/v0.5.0-beta.11) |
| Beta 12 | [Released 26 December 2026](https://github.com/armysarge/ionhamchat/releases/tag/v0.5.0-beta.12) |
| Beta 13 | [Released 27 December 2026](https://github.com/armysarge/ionhamchat/releases/tag/v0.5.0-beta.13) |
| 0.6.0-beta.1 | [Released 29 December 2026](https://github.com/armysarge/ionhamchat/releases/tag/v0.6.0-beta.1) |
| 0.6.0 | The first release out of beta, with the features listed under "Before 1.0" |
| 1.0 | February 2027 |

## Built so far

- **Chat:** calls and auto-answer, a saved outbox, delivery receipts from the other station, and recovery that marks unconfirmed messages as uncertain instead of resending them.
- **Discovery:** CQ, beacons, short broadcast messages and the heard list.
- **Station tools:** QSO logging with ADIF and CSV export, macros, history search and desktop notifications.
- **Rig control:** the bundled or your own Hamlib `rigctld`, FLRig, or IonHamChat's own CAT control with importable command files. PTT is cross-checked against the modem.
- **Operator extras:** QSY proposals, SNR and station information requests, and extended beacons.
- **Files:** consent before receiving, compression, photo shrinking and a checksum on every received file.
- **Live readings:** SNR, transmit or receive, queued bytes, throughput, audio health and the radio's frequency.
- **Languages:** English, Spanish, French and Brazilian Portuguese.
- **Packaging:** a built-in Mercury modem, a first-run wizard, a diagnostics file, a Windows installer and a portable zip, and `.deb` and Arch packages.
- **Updates and the tray:** automatic updates on Windows (a notice on Linux), start when you sign in, and keep running in the tray.
- **Audits:** a security audit before the first beta, and a bug audit whose fixes are all in 0.5.0-beta.3.

## Still open from the beta checklist

- **Done:** the security audit. Web pages can no longer drive the radio or the modem, the data folder is private on Linux, and the dependencies are clean. See the changelog.
- **Done:** release notes that say an existing Mercury or `rigctld` is not protected by our patches (in every beta's release text).
- **Done:** release builds with the latest Mercury and Hamlib, approved by hand.
- **Done:** a check in Firefox, Chrome and Edge that a web page cannot drive the radio or the modem (`crates/mercury-adapter/tests/browser_guard.rs`, 12 December 2026).
- A clean install test of the Windows installer on a fresh machine.
- **Done:** start time and memory over a long run, on the installed 0.5.0-beta.3 with a lab station (built-in Mercury, no sound card, no radio, Receive only; `lab/windows/long-run.mjs`, 13 December 2026). Cold start 586 ms median, warm start 763 ms median. Over 6.4 hours on Operate the app's private memory went 240 → 224 MB (peak 254 MB) and the built-in Mercury stayed at 229 MB: no growth. Idle CPU: the app 3.6% of one core, Mercury 15%. The run was cut short of 8 hours when the session that ran it ended; the warm starts come from a short second run.

## Beta 2 (all in 0.5.0-beta.3 or 0.5.0-beta.4)

- **Done:** **automatic updates**: a check once a day, on by default, one switch to turn it off (Settings → Updates). On Windows a signed update installs only on Install now or at quit, and only while the station is idle; Linux shows a notice.
- **Done:** **start when I sign in**, with a **system tray icon** and a start-in-the-background option, and **when I close the window**: a setting to quit or keep running in the tray, so notifications and sounds still come through (Settings → This computer).
- **Done:** **chat extras** that need a small protocol addition: a typing indicator, message reactions, a link check (ping) and "I'm away". They go together behind a capability flag so older stations are unaffected.
- **Done:** **wizard**: a "This computer" step (start with the computer, closing the window, updates, sounds), and the language chosen on the first page.

## Before 1.0

- **Encryption** is *in the beta* for the Mercury modem, which encrypts by itself, and since 0.5.0-beta.13 for VARA HF, XARA HF, Data2G and Aether HF, where IonHamChat encrypts: messages and files between two stations that hold each other's public key, never on by default. Setting up keys for your own Mercury comes later (see below). Encrypting amateur radio traffic is illegal in most countries. IonHamChat shows this warning, and encryption stays off until you have acknowledged it. Lawful use is your responsibility.
- **Done:** **signed messages** (in 0.5.0-beta.4), so that field testing covers them: "Sign my messages" (off by default) signs each link once at its start and each broadcast with a second frame, with the station key encryption uses; signatures received are always checked against the trusted stations.
- **Field testing on air** between two stations with real radios, including longer sessions on links of varying quality.
- **Modem benchmark:** Mercury against VARA HF over the same simulated channels.
- **Done:** **busy detector calibration** (in 0.5.0-beta.11): measure the channel and suggest how loud a signal must be to count as busy, with manual settings too, for noisy locations. It is under Settings → Modem → Busy detector and needs Mercury 1.9.29, which is built in. Not yet tried on real radio noise.

### New features, in planned order

These were planned for after 1.0 and moved before it (owner's decision, 23 December 2026). Each item needs its own protocol proposal and tests before it ships.

1. **Animated tour** of the app for new users. *Done early: in the beta, offered once and under Settings → About.*
2. **Network station service:** your station (the desktop app, or a Raspberry Pi with no screen) can be controlled from another device over an encrypted connection. Devices are paired with a QR code and can be revoked. The modem's own ports are never exposed. *In 0.5.0-beta.13: your station from another computer. The Raspberry Pi package is built and comes later. Not tried yet on a real Raspberry Pi or with a radio.*
3. **IonHamChat Mobile:** an Android app first, then iOS, working as a remote screen for your station. The radio, modem and audio stay with the station.
4. **MercuryMail:** addressed mail that is delivered later, with mailbox limits, expiry and delivery states, kept separate from chat.
5. **Relay:** reach a station you cannot hear by passing a message through one that hears you both. *First part done: in 0.5.0-beta.12, through one station in between, with receipts. Tested with simulated stations only, not on the air.*
    - **Off by default:** a station passes on messages for others only when its operator turns that on.
    - **Limits:** a message travels through only a few stations and expires if it cannot be delivered in time.
    - **Receipts:** the sender sees whether a message is still on its way, has reached the other station or has expired.
    - **Who it came from:** the message shows who wrote it and which stations passed it on.
    - **On the air:** a relaying station follows the same rules as any other. It waits for a clear channel and identifies itself. Passing on messages for others is restricted in some countries, so the Relay settings and the manual tell operators to check their licence first.
    - MercuryMail holds mail until it is collected; relay passes a chat message on while the stations are on the air.
6. **GPS, world map and spotting:**
   - **GPS device:** connect a GPS receiver for your own station's position. *In 0.6.0-beta.1. Not tried yet with a real receiver.*
   - **World map:** the stations you have contacted and heard, with a date picker that starts on today. *In the beta: pins from grid locators, with the Maidenhead grid, and day and night; GPS positions and gateway pins come later.*
   - **Positions:** each callsign is placed from a GPS position when one is known, otherwise from its grid locator. Email and AI gateway stations appear as pins on the map.
   - **PSK Reporter:** report the stations you hear to PSK Reporter. This sends data over the internet, so the setup guide explains what is sent and has a switch to turn it off, which is also in Settings. *In the beta: on by default (owner's decision, 2 Dec 2026).*
7. **Other integrations:** logging programs, forms and an email gateway, each as a separate option with its own internet permission. A station that runs a gateway (email, AI) can advertise it in its beacon with a short abbreviation, with a switch per gateway, and only once that gateway is set up and working. *In 0.6.0-beta.1: finished contacts go to logging programs on your own network. Not tried yet with a real one.*
8. **Frequency slots:** first dial-offset slots set through rig control, later audio slots inside the passband, which need a change to Mercury.
9. **User manual:** a PDF with screenshots generated from the app. *Done early: [IonHamChat-manual.pdf](manual/IonHamChat-manual.pdf), in English.*
10. **Help inside the app:** *Done early: in 0.5.0-beta.12.*
    - **The full manual in the app:** read the whole user manual without leaving IonHamChat or opening the PDF.
    - **A question mark button:** click it, then click anything on the screen you need help with, and the app explains it. That click only shows the help; it does not press the button or change the setting.
11. **Raspberry Pi (ARM64)** testing and packages.
12. **SDR tuner page:** a live spectrum and waterfall of a whole stretch of band from a receive-only SDR (software-defined radio), next to the radio you already use. Today's spectrum shows only the 3 kHz of audio the modem hears.
    - **First step, the radio's own spectrum:** starting with the Icom IC-7300, draw the scope data the radio sends over its USB cable, with no SDR needed. It covers only the band around the radio's own frequency and cannot hear other stations while transmitting, so it serves click to tune and finding a clear spot, not a second frequency. The steady data must be tested alongside tuning and PTT. *In 0.6.0-beta.1, also for other Icom radios, with click to tune and clear spots. Tested with simulated radios only.*
    - **Click to tune:** click a signal and your radio goes to that frequency, set so the signal lands in the middle of the modem's passband. The page can also follow the radio's dial. As now, the radio is not retuned during a call.
    - **Find a clear spot:** the page marks quiet gaps wide enough for the modem, to use before calling CQ or as a QSY proposal.
    - **Listen on a second frequency:** the SDR feeds a second, receive-only Mercury, so CQs and beacons on your usual calling frequency still reach the heard list while the radio is somewhere else.
    - **Hardware:** for a separate SDR, RTL-SDR and Airspy HF+ first, on Windows and Linux, through open-source drivers. SDRplay receivers need SDRplay's own driver, installed by the operator.
    - **Safety:** an SDR that shares the transmitting antenna can be destroyed by the radio's own signal. It needs its own antenna or an automatic transmit/receive switch, and the setup guide will warn about this before anything else.
13. **Planned contacts:** agree with another station on a time, a frequency, a modem and who calls, once or every day or week. IonHamChat reminds both operators and can move the radio; the operator makes the call. Works with every modem. *In 0.6.0-beta.1. Tested with simulated stations only, not on the air.*
14. **Nets:** a page for running a net: the list of stations that checked in, whose turn it is and what is still to be passed on, with the net's times announced in plain text so that stations with other programs can read them. Works with every modem. *In 0.6.0-beta.1. Tested with simulated stations only, not on the air.*
15. **Simple layout:** a window with only the parts a new operator needs, with the rest one switch away. *Built, for the next 0.6.0 beta.*
16. **Emergency layout:** large, plain controls for passing messages quickly, built on relay, planned contacts and nets.

## More modems

**Beta 7 shipped.** The [modem adapter framework](crates/mercury-adapter/README.md)
supports built-in Mercury and external Data2G. Data2G 0.6.2 passed virtual-audio
tests for two-way chat, delivery receipts, file transfers and interrupted
transfer resume. On-air validation remains pending. Modem switching preserves
station history and is blocked during active calls and transmissions.

**Beta 8 shipped.** The VARA HF adapter supports connected IonHamChat
text chat, delivery receipts, file transfers and interrupted-transfer resume.
Operators install VARA HF separately,
configure its audio and PTT, and select **VARA HF (beta)** using its control
port and the adjacent data port. Both stations need IonHamChat and VARA HF.
Two unregistered VARA HF instances reporting v4.9.0 passed virtual-audio chat
and receipt tests on clean audio and with [MPM fading plus Gaussian noise at
a nominal +3 dB SNR](crates/mercury-adapter/README.md#repeat-the-vara-hf-weak-signal-test).
In both cases, each station initiated a call. Mercury remains the built-in default.
The same clean and impaired profiles also passed binary file transfers
and completion receipts in both directions.
On clean virtual audio, both stations resumed an interrupted file after
reattaching to VARA HF and reconnecting to the peer. Each resumed from the
receiver's saved offset and produced one verified copy with a completion receipt.
The [combined echo, interference and drift test](crates/mercury-adapter/README.md#repeat-the-vara-hf-multipath-interference-and-drift-tests)
verified chat receipts, file delivery and resume in both directions at 10%
model strength with the default two-minute handshake window. After adding
compact acknowledgements, the four calls negotiated in 74.3–100.5 seconds,
including the time to establish the modem link. The lab recorded one brief
cluster of playback underruns, and all application checks passed. Earlier
runs before the handshake change timed out at higher impairment levels.

**Beta 9 shipped.** XARA HF uses a pinned build of [NR5P's maintained
fork](https://github.com/NR5P/xara). Its adapter supports connected chat and
file transfers with delivery receipts. The [Windows audio lab](crates/mercury-adapter/README.md#build-and-test-xara-hf)
reproduced the same executable in two builds. With two real instances over
crossed virtual audio at 2300 Hz, each station initiated a call and verified
both messages and their delivery receipts. The [PipeWire lab](lab/xara/README.md)
also passed both call directions and all four receipts with IONOS MPM fading
and 3 kHz Gaussian noise at nominal +3 dB SNR. File transfers passed in both
directions on clean audio and under the same noise and fading profile. After
dropping the host connections mid-transfer on clean audio, both directions
reconnected and resumed from the receiver's saved offset. Resume also passed
in both directions with IONOS MPG fading and 3 kHz Gaussian noise at nominal
+12 dB SNR.
The PipeWire lab also passed chat receipts, complete files, and interrupted
file resume in both directions with simulated echoes, intermittent in-band
tones, and frequency drift active together.

**After beta 11,** CQ, beacons, broadcasts and the list of heard stations work
with Data2G, VARA HF and XARA HF too. Two real Data2G 0.6.2 programs and two
real XARA 0.1.2 programs heard each other's CQ, beacon and broadcast on clean
virtual audio, both ways. VARA HF was checked only against its known replies,
not with the program itself.

The spectrum and waterfall work with all three as well. XARA HF gives its own.
For VARA HF and Data2G, IonHamChat makes one from the sound input the modem
uses, which it finds by itself and opens beside the modem. On Linux with PipeWire it
found the input of a real XARA 0.1.2 and a real Data2G 0.6.2 program.

**After beta 12,** [Aether HF](https://github.com/KK4ODA/aether-hf) joins them,
asked for by its author in issue 137. It takes VARA HF's published commands. Two
real Aether 0.3.0-beta.29 programs passed calls, chat, files, resume and
broadcasts on Aether's simulated channel. It has not been tried with a radio.

### Remaining modem work

1. **Qualify VARA HF on air.** Check on-air calls, PTT release on real
   rigs, and interruption and resume over the air. Document the VARA HF builds
   and settings tested.
2. **Qualify XARA HF on air.** Check calls, file transfers, delivery receipts,
   radio PTT and interrupted-transfer resume.
3. **Qualify Aether HF.** Check calls, files, resume, CQ, beacons, broadcasts and
   Tune between two real Aether HF programs, first on simulated audio, then on
   air. Aether FM belongs to the VHF/UHF work.
4. **Evaluate VARA FM for VHF/UHF.** Check its separate host behavior and
   audio settings as part of the VHF/UHF work.
5. **Add JS8Call for weak-signal text chat.** [JS8Call](https://js8call.com/) is
   based on FT8 but made for typed messages, and gets through when conditions
   are too poor for Mercury or VARA HF. IonHamChat would connect to a JS8Call
   that the operator installs separately, and could then also reach people who
   use JS8Call without IonHamChat. It is slow, about 8 to 40 words per minute
   depending on the speed chosen, and carries text only, with no files. Today's
   modems all work over a connected link and JS8Call does not, so this needs a
   new "slow text" kind of chat first. JS8Call has its own relaying and stored
   messages; how they fit with IonHamChat's relay is not decided. No date yet.
6. **Add ARDOP.** ARDOP is an open protocol, free to use and known from Winlink.
   IonHamChat would connect to an ARDOP modem that the operator installs
   separately, starting with [ardopcf](https://github.com/pflarue/ardop) for
   Windows and Linux, for chat, files and relay, with CQ, beacons, broadcasts and
   Tune where ARDOP allows them. It works over a connected link, 200 to 2000 Hz
   wide, but has its own commands, so it needs its own adapter. Both stations
   would need IonHamChat and ARDOP. The author of ardopcf has stopped developing
   it, so the first step is to choose which ARDOP program to support. No date yet.

## After everything above

- **Done:** **games over the air**: turn-based games between two stations (chess, tic-tac-toe, Battleships and Four in a Row), carried as chat lines (`apps/desktop/src/games`, in 0.5.0-beta.4). Island Survival and Frequency Wars are written but hidden for now.

## Ideas, not yet scheduled

Each would need a place in the order above before work starts.

- **Bandwidth choice:** pick a narrow (about 500 Hz) or wide (about 2300 Hz) QSO. This depends on what the Mercury modem supports.
- **More languages:** at least 10 in total.
- **VHF and UHF, including FM:** use IonHamChat on the VHF and UHF bands with FM radios, handhelds and repeaters, and not only on HF. Mercury's modes are made for HF single sideband, so this needs a modem that works over an FM channel, plus the frequency lists, band limits, rig control and PTT handling that go with it. Not scheduled until that modem is chosen.
- **Winlink:** send and receive Winlink email from IonHamChat through the Winlink network. Winlink works through its own gateways and protocols, so this needs a way to talk to them that Mercury does not provide today; how is not decided. Not scheduled.
- **Encryption keys for your own Mercury, set up from IonHamChat:** waits until Mercury can do all of it by command, whether it runs on this computer or another one. So far its development branch can show the station's public key and list, add and remove trusted stations, with adding and removing only from the same computer. Creating the station key and choosing the encryption mode are still done in Mercury ([Rhizomatica/mercury#732](https://github.com/Rhizomatica/mercury/issues/732)).
