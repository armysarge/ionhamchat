#![allow(clippy::absurd_extreme_comparisons, clippy::too_many_arguments)]
//! IonHamChat headless core: station driver and MCH/1 session engine.
//! No UI dependency; the Tauri shell and the M0 test client both use it.

pub mod app;
pub mod band;
pub mod bundle;
pub mod crypto;
pub mod files;
pub mod gps;
pub mod lock;
pub mod logs;
pub mod macros;
pub mod presets;
pub mod profile;
pub mod psk;
pub mod psk_query;
pub mod session;
pub mod signing;
#[cfg(feature = "sim")]
pub mod sim;
pub mod startup;
pub mod station;

pub use session::{ModemSignal, SessionCommand, SessionEnd, SessionEvent};
pub use station::{ConnectInfo, Observation, Station, StationConfig, StationError, StationRequest, TranscriptLine};
