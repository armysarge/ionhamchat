//! The network station (NSP/1): this station, controlled from another device
//! over an encrypted connection. The radio, the modem and the sound stay with
//! the station; the device is a screen for it. Nothing here goes on the air.
//!
//! - [`server`]: the station side. It checks which device asks ([`keys`],
//!   [`devices`]) and what it may do ([`policy`]), then hands the command to
//!   the same service the window uses, so every modem behaves as in the app.
//!   It also stops what a device left running when that device goes silent.
//! - [`host`]: the station side as the app runs it, with its settings.
//! - [`client`]: the device side, used by the desktop app and by Mobile.
//! - [`viewer`]: the device side as the app runs it: the stations it knows and
//!   the one it controls.
//! - [`pairing`]: the code a new device reads from the station's screen.
//! - [`wire`]: the messages and their limits.

pub mod client;
pub mod devices;
pub mod host;
pub mod keys;
pub mod pairing;
pub mod policy;
pub mod server;
pub mod viewer;
pub mod wire;

/// The port the station listens on unless the operator picks another.
pub const DEFAULT_PORT: u16 = 47810;
