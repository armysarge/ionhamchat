//! A built-in CAT engine (M5 Task 11e): a radio's own commands from a CAT
//! commands file, served to Mercury and the app as a rigctld.

pub mod codec;
#[cfg(all(unix, any(test, feature = "fake")))]
pub mod fake_icom;
pub mod file;
pub mod scope;
pub mod serial;
pub mod server;
