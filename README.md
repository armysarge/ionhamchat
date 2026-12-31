# <img align="absmiddle" src="apps/desktop/public/ionhamchat.svg" width="60" height="60" alt="IonHamChat logo" /> IonHamChat

**Chat over HF radio, on Windows and Linux.** An open-source alternative to VarAC, developed by ZS6SHZ. Formerly MercuryChat.

[![Status: Beta](https://img.shields.io/badge/status-beta-B45309)](ROADMAP.md)
[![Platform: Windows and Linux](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-24657D)](https://github.com/armysarge/ionhamchat/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-31595F)](LICENSE)

**[Download](https://github.com/armysarge/ionhamchat/releases)** · **[User manual](manual/IonHamChat-manual.pdf)** · **[Website](https://armysarge.github.io/ionhamchat/)** · **[Discord](https://discord.gg/wW6X8cQHJz)** · [Changelog](CHANGELOG.md) · [Report an issue](https://github.com/armysarge/ionhamchat/issues)

![A chat with SIM1 in the dark theme, with delivered messages and the QSO record beside it](design/screenshots/operate-dark.png)

## What you can do

- **Chat** with delivery receipts, and queue messages for later
- **Send files** and photos
- **Call CQ**, send beacons and see who you hear, in a list or on a map
- **Relay** a message through another station
- **Plan contacts** with other stations, and run a net
- **Use your station from another computer** over an encrypted connection
- **Control your radio** with Hamlib, FLRig or built-in CAT
- **Log contacts** and export them as ADIF or CSV
- **Play games** over the air
- **Sign** your messages, or encrypt them where your licence allows it

Available in English, Spanish, French and Brazilian Portuguese.

## Play over the air

Chess, Battleships, Four in a Row and tic-tac-toe travel as short chat messages. Your moves wait until the two stations are connected, so a game can last days.

![A chess game against SIM1 on a 3D board](design/screenshots/games-chess.png)

## More screenshots

| Map | Four in a Row, light theme |
| --- | --- |
| ![Stations on a world map with the Maidenhead grid](design/screenshots/map.png) | ![A Four in a Row game against SIM1 in the light theme](design/screenshots/games-four.png) |
| **Chat, light theme** | **Logbook** |
| ![A chat with SIM1 in the light theme](design/screenshots/operate-light.png) | ![The logbook with a contact with SIM1](design/screenshots/logbook.png) |

## Modems

[Mercury](https://github.com/Rhizomatica/mercury) is free, open source and built in. You can also use VARA HF, XARA HF, Data2G or [Aether HF](https://github.com/KK4ODA/aether-hf) (beta), which you install yourself. Both stations need IonHamChat and the same modem.

| | Mercury | VARA HF | XARA HF | Data2G | Aether HF |
| --- | :---: | :---: | :---: | :---: | :---: |
| Chat, files, relay and games | ✓ | ✓ | ✓ | ✓ | ✓ |
| CQ, beacons and broadcasts | ✓ | ✓ | ✓ | ✓ | ✓ |
| Spectrum and waterfall | ✓ | ✓ | ✓ | ✓ | ✓ |
| Tune | ✓ | ✓ | ✓ | | ✓ |
| Encryption | ✓ | ✓ | ✓ | ✓ | ✓ |

## Testers wanted

IonHamChat is in beta. Only an Icom IC-7300 has been tried on air so far, and contacts between two stations still need field testing. Relaying, signing, encryption, planned contacts and nets have not been tried on air. The new Band page needs testing with a real Icom, GPS with a real receiver, and logging with real programs. If you have another radio, please try it and [tell us how it went](https://github.com/armysarge/ionhamchat/issues), good or bad.

On [Discord](https://discord.gg/wW6X8cQHJz) you can get help and find another station to test with.

## Coming next

**0.6.0** will let you run your station on a Raspberry Pi without a screen. That is built and needs testing. A phone app and mail are also planned. See the [roadmap](ROADMAP.md).

## Help out

Translations, radio definitions, on-air tests and code are all welcome: see [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems as described in [SECURITY.md](SECURITY.md). Developers can start with the [modem adapter guide](crates/mercury-adapter/README.md) and the [modem lab](lab/README.md).

Built with Rust, Tauri, Vue and SQLite.
