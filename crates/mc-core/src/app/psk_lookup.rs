//! Looking up where a heard station was received (PSK Reporter's query
//! service). Off by default; a lookup sends the callsign asked about to
//! `retrieve.pskreporter.info`, and nothing else. At most one request per
//! callsign every five minutes, as the service asks; the rest come from here.

use crate::psk_query::{self, PskSpot};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The setting: "1" when lookups are on (anything else, or none, is off).
pub const SETTING: &str = "psk_lookup";
/// How long a callsign's reports are kept before the service is asked again.
pub const LOOKUP_TTL: Duration = Duration::from_secs(5 * 60);
/// The longest a request may take, and the most of a reply that is read.
pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_BODY: u64 = 1024 * 1024;

type Cache = HashMap<String, (Instant, Vec<PskSpot>)>;

/// The cache and where requests go; cheap to clone into a task.
#[derive(Clone)]
pub struct Lookup {
    pub base: String,
    cache: Arc<Mutex<Cache>>,
}

impl Lookup {
    pub fn new(base: Option<String>) -> Self {
        Lookup { base: base.unwrap_or_else(|| psk_query::DEFAULT_BASE.to_string()), cache: Arc::default() }
    }

    /// The kept reports for `callsign` and their age, when younger than `LOOKUP_TTL`.
    pub fn cached(&self, callsign: &str) -> Option<(Vec<PskSpot>, u64)> {
        let cache = self.cache.lock().ok()?;
        let (at, spots) = cache.get(callsign)?;
        (at.elapsed() < LOOKUP_TTL).then(|| (spots.clone(), at.elapsed().as_secs()))
    }

    pub fn store(&self, callsign: &str, spots: &[PskSpot]) {
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(callsign.to_string(), (Instant::now(), spots.to_vec()));
        }
    }
}

/// One blocking request for `callsign` (already validated), parsed. Call it
/// from `spawn_blocking`.
pub fn fetch(base: &str, callsign: &str) -> Result<Vec<PskSpot>, String> {
    let url = psk_query::query_url(base, callsign);
    // rustls 0.23.48 deprecates its ring provider for lacking post-quantum key
    // exchange; a plain TLS 1.2/1.3 request to a public host does not need it, and
    // the alternative (aws-lc) would add a C and cmake build step to every platform.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("MercuryChat/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut resp = agent.get(&url).call().map_err(|e| format!("PSK Reporter could not be reached: {e}"))?;
    let mut body = String::new();
    resp.body_mut()
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_string(&mut body)
        .map_err(|e| format!("PSK Reporter's reply could not be read: {e}"))?;
    if body.len() as u64 > MAX_BODY {
        return Err("PSK Reporter's reply was too large".into());
    }
    psk_query::parse_reports(&body)
}
