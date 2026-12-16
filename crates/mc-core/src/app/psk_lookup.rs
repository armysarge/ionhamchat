//! Looking up where a heard station was received (PSK Reporter's query
//! service). Off by default; a lookup sends the callsign asked about to
//! `retrieve.pskreporter.info`, and nothing else. At most one request per
//! callsign every five minutes, as the service asks; the rest come from here.

use crate::psk_query::{self, PskSpot};
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// The setting: "1" when lookups are on (anything else, or none, is off).
pub const SETTING: &str = "psk_lookup";
/// How long a callsign's reports are kept before the service is asked again.
pub const LOOKUP_TTL: Duration = Duration::from_secs(5 * 60);
/// The longest a request may take, and the most of a reply that is read.
pub const TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_BODY: u64 = 1024 * 1024;

/// What the service answered, failures included.
pub type Answer = Result<Vec<PskSpot>, String>;

#[derive(Default)]
struct State {
    /// The last answer per callsign: a failure counts for the five minutes too.
    cache: HashMap<String, (Instant, Answer)>,
    /// Callsigns asked about now, with whoever waits for the same answer.
    asking: HashMap<String, Vec<oneshot::Sender<Answer>>>,
}

/// The cache and where requests go; cheap to clone into a task.
#[derive(Clone)]
pub struct Lookup {
    pub base: String,
    state: Arc<Mutex<State>>,
}

/// What to do about a lookup (audit 2 L11: one request per callsign at a time,
/// and none again within five minutes of the last, even a failed one).
pub enum Turn {
    /// The kept answer, and its age in seconds.
    Kept(Answer, u64),
    /// Being asked already: the answer comes here.
    Wait(oneshot::Receiver<Answer>),
    /// Ask the service, then [`Lookup::finish`].
    Ask,
}

impl Lookup {
    pub fn new(base: Option<String>) -> Self {
        Lookup { base: base.unwrap_or_else(|| psk_query::DEFAULT_BASE.to_string()), state: Arc::default() }
    }

    pub fn turn(&self, callsign: &str) -> Turn {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, answer)) = s.cache.get(callsign) {
            if at.elapsed() < LOOKUP_TTL {
                return Turn::Kept(answer.clone(), at.elapsed().as_secs());
            }
        }
        if let Some(waiting) = s.asking.get_mut(callsign) {
            let (tx, rx) = oneshot::channel();
            waiting.push(tx);
            return Turn::Wait(rx);
        }
        s.asking.insert(callsign.to_string(), Vec::new());
        Turn::Ask
    }

    /// The service answered (or failed): kept, and given to whoever waits.
    pub fn finish(&self, callsign: &str, answer: &Answer) {
        let waiting = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.cache.insert(callsign.to_string(), (Instant::now(), answer.clone()));
            s.asking.remove(callsign).unwrap_or_default()
        };
        for w in waiting {
            let _ = w.send(answer.clone());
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
