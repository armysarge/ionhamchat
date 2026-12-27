//! Station keys: Mercury's session encryption (1.9.27) and signed messages.
//! Mercury encrypts its own links; for modems that cannot, the app does it
//! (`link`). The app makes, stores and reads the key files, and signs and
//! checks with the same key (XEdDSA).

pub mod keys;
pub mod link;
pub mod sign;
