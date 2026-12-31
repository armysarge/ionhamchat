# The network station service

One device controls the station that runs on another. This crate holds both
sides: `server` in front of the station's app, and `client` in the device.
The desktop app can be either, under Settings → Remote access: `host` runs its
station side, and `viewer` keeps the stations it is paired with and the
connection to the one on its screen. `crates/ionhamchat-station`
is a station without a window. `cargo run -p mc-remote --example device`
is a device on the command line.

It is not used on the air, and the modem's own ports are never exposed: a
device sends the app's commands, and the station decides on each one.

## The connection (NSP/1)

- TCP, port 47810 unless changed. TLS 1.3 only, protocol name `ionhamchat-nsp/1`.
- Each side has its own Ed25519 key and shows it as a raw public key (RFC 7250). There are no certificates and no passwords: a device talks only to the station key it paired with, and a station only to the device keys on its list.
- The station answers private networks only, unless told otherwise.
- A frame is a length (4 bytes, big endian), a kind (1 byte) and a payload: JSON, a piece of a file, or a spectrum. `wire.rs` has the messages and the limits. New fields and messages may be added; anything else needs a new protocol number.

## Pairing

The station shows a code for five minutes, as a QR code or as text: its addresses, its key and a secret. The secret works once, and five wrong ones close it. The operator at the station then allows the device and picks its level, or says no.

## Levels

| Level | What it adds |
| --- | --- |
| View | Reading everything the app shows, and fetching files |
| Operate | Calls, chat, files, broadcasts, the radio, Tune |
| Settings | Changing how the station is set up, and removing devices |

Some commands stay at the station at every level: those that name a program or a file there, its private key and whom it trusts, updates, and closing the app. `policy.rs` lists every command by name, and does not compile when a new one is missing.

## When a device goes silent

Both sides send a beat every 2 seconds.

| Silent for | What the station does |
| --- | --- |
| 5 seconds | Stops the Tune that the device started |
| 15 seconds | Ends the connection, and drops what the device left waiting for a clear channel |
| 2 minutes | Ends the link that the device called, unless another device that may operate is connected |

A station without a window has nobody at it. When no device that may operate has been heard for 2 minutes, it answers no calls, sends no beacons and calls nobody by itself, unless its owner allowed that. A link that is up is not cut by this.

Using the station's own window takes these over from the device. A command names the last beat the device saw, and one more than 10 seconds old is refused, except a command that stops something. A command also has a random number: the station carries it out once, and answers a repeat with the first answer.

## A phone that was put away

A device can say that it only watches. The station then sends it a beat a minute and only what is news to its operator: a session, a message, a file, a favourite heard, a call that failed, a fault, a planned contact, a net. It gets no spectrum. For everything in the table above it counts as silent from that moment, so nobody is at a station that is only watched. It may still read and still stop something. Once its operator is back it says so, gets a fresh beat, and is in charge again. After two and a half minutes without a word from it, the connection ends.

The station's welcome says whether it knows this. A device lets go of one that does not, rather than hold its place while nobody looks.

These rules come on top of the app's and the modem's own limits. IonHamChat never holds the transmit key itself.

## Tests

`cargo test -p mc-remote` runs a station and its devices over real sockets, with simulated modems of all four kinds. No radio is needed.
