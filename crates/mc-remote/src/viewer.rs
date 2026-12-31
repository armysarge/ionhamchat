//! The device side as a program runs it: the stations this device has paired
//! with, which of them its screen shows, and a connection that is made again
//! by itself when it drops. What a screen shows about it is a [`ViewerView`].

use crate::client::{self, CallError, Client, ClientEvent, ConnectError, KnownStation, Welcome};
use crate::devices::clean_name;
use crate::host::computer_name;
use crate::keys::{Fingerprint, Identity};
use crate::pairing::Code;
use crate::policy::Role;
use crate::wire::Goodbye;
use mc_core::app::AppCommand;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{broadcast, watch, Notify};
use tokio::task::JoinHandle;
use tokio::time::Instant;

const FILE: &str = "stations.json";
const KEY: &str = "device.key";
/// Between two attempts: the first, and the longest.
const RETRY: Duration = Duration::from_secs(1);
const RETRY_AT_MOST: Duration = Duration::from_secs(20);
/// While the device is put away, a station that is off costs little battery.
const RETRY_WATCHING: Duration = Duration::from_secs(5 * 60);
/// How long the station has to say that it knows the operator is back, before
/// the connection is made anew.
const BACK_WITHIN: Duration = Duration::from_secs(4);
/// The spectrum's pace on a screen of this computer.
const SPECTRUM_EVERY: Duration = Duration::from_millis(200);
const EVENTS_KEPT: usize = 1024;

/// A station this device has paired with, as kept and as shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Known {
    /// The fingerprint of the station's key, in hex.
    pub id: String,
    /// Its callsign when last seen; its address until then.
    pub name: String,
    pub hosts: Vec<String>,
    pub port: u16,
    pub role: Role,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    /// The station on the screen; `None`: this computer's own.
    current: Option<String>,
    stations: Vec<Known>,
}

/// Why there is no connection, or why pairing did not work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Trouble {
    Unreachable,
    /// It was there and went.
    Lost,
    /// Another station answers at that address, or this device was removed.
    NotAccepted,
    UpdateStation,
    UpdateDevice,
    Full,
    /// Another copy of the app connected with this device's key.
    Replaced,
    /// What was pasted is not a pairing code, or not a whole one.
    NotACode,
    /// The code is used or out of date.
    BadCode,
    Declined,
    /// The code is this computer's own.
    OwnStation,
    Cancelled,
    Other,
}

impl Trouble {
    /// Trying again by itself would not help, or would do harm.
    fn is_final(self) -> bool {
        matches!(self, Trouble::UpdateStation | Trouble::UpdateDevice | Trouble::Replaced)
    }
}

impl From<Goodbye> for Trouble {
    fn from(g: Goodbye) -> Self {
        match g {
            Goodbye::UpdateStation => Trouble::UpdateStation,
            Goodbye::UpdateDevice => Trouble::UpdateDevice,
            Goodbye::BadCode => Trouble::BadCode,
            Goodbye::NotAllowed => Trouble::Declined,
            Goodbye::Replaced => Trouble::Replaced,
            Goodbye::Full => Trouble::Full,
            Goodbye::Changed => Trouble::Lost,
            Goodbye::Protocol | Goodbye::Unknown => Trouble::Other,
        }
    }
}

impl From<ConnectError> for Trouble {
    fn from(e: ConnectError) -> Self {
        match e {
            ConnectError::Unreachable => Trouble::Unreachable,
            ConnectError::NotAccepted => Trouble::NotAccepted,
            ConnectError::Goodbye(g) => g.into(),
            ConnectError::Wire(_) | ConnectError::Tls(_) => Trouble::Other,
        }
    }
}

/// The connection to the station on the screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Link {
    Connecting,
    Up {
        role: Role,
        /// The app's version at the station.
        app: String,
        /// What this device may ask of it.
        commands: Vec<String>,
        /// When the app there started.
        #[serde(rename = "startedUtc")]
        started_utc: String,
        /// Counts the connections, so a screen knows a new one.
        serial: u64,
    },
    Down {
        why: Trouble,
        /// It is tried again by itself.
        again: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerView {
    /// The station on the screen; `null`: this computer's own.
    pub current: Option<String>,
    pub stations: Vec<Known>,
    pub link: Option<Link>,
    /// Waiting for the answer at a station that this device pairs with.
    pub pairing: bool,
    /// The name this device has for itself.
    pub device_name: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ViewerError {
    #[error("the list of stations cannot be saved: {0}")]
    Data(#[from] io::Error),
    #[error("that station is not on the list")]
    NoStation,
    #[error("that is not an address")]
    BadAddress,
    #[error("pairing did not work: {0:?}")]
    Pairing(Trouble),
}

#[derive(Default)]
struct State {
    kept: Kept,
    client: Option<Arc<Client>>,
    /// Keeps the connection.
    task: Option<JoinHandle<()>>,
    spectrum: bool,
    band: bool,
    /// Nobody is at this device: see [`Viewer::watch`].
    watching: bool,
    serial: u64,
    /// Counts what [`State::task`] has been: one that was stopped while it
    /// ran on another thread changes nothing any more.
    turn: u64,
}

struct Inner {
    dir: PathBuf,
    app_version: String,
    state: Mutex<State>,
    view: watch::Sender<ViewerView>,
    events: broadcast::Sender<ClientEvent>,
    cancel: Notify,
}

pub struct Viewer(Arc<Inner>);

impl Drop for Viewer {
    fn drop(&mut self) {
        if let Some(t) = self.0.lock().task.take() {
            t.abort();
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn identity(&self) -> io::Result<Identity> {
        Identity::load_or_create(&self.dir.join(KEY))
    }

    /// Change what is kept, and keep the change only if it reached the disk.
    fn change<T>(&self, s: &mut State, f: impl FnOnce(&mut Kept) -> T) -> io::Result<T> {
        let mut new = s.kept.clone();
        let out = f(&mut new);
        if new != s.kept {
            std::fs::create_dir_all(&self.dir)?;
            let path = self.dir.join(FILE);
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(&new)?)?;
            std::fs::rename(&tmp, path)?;
            s.kept = new;
        }
        self.view.send_modify(|v| (v.current, v.stations) = (s.kept.current.clone(), s.kept.stations.clone()));
        Ok(out)
    }

    fn known(&self, id: &str) -> Option<KnownStation> {
        let s = self.lock();
        let k = s.kept.stations.iter().find(|k| k.id == id)?;
        Some(KnownStation { hosts: k.hosts.clone(), port: k.port, key: Fingerprint::from_hex(&k.id)? })
    }

    fn show(&self, link: Link) {
        self.view.send_modify(|v| v.link = Some(link));
    }

    /// The state, for the task of `turn` only.
    fn turn(&self, turn: u64) -> Option<MutexGuard<'_, State>> {
        Some(self.lock()).filter(|s| s.turn == turn)
    }

    /// Connected: what the station said of itself is kept with it.
    fn up(&self, turn: u64, id: &str, client: Arc<Client>, callsign: Option<String>) {
        let Some(mut s) = self.turn(turn) else { return };
        let Welcome { app, role, commands, started_utc, .. } = client.welcome.clone();
        let r = self.change(&mut s, |k| {
            if let Some(k) = k.stations.iter_mut().find(|k| k.id == id) {
                k.role = role;
                if let Some(c) = callsign {
                    k.name = c;
                }
            }
        });
        if let Err(e) = r {
            tracing::warn!("the list of stations: {e}");
        }
        s.client = Some(client);
        s.serial += 1;
        self.show(Link::Up { role, app, commands, started_utc, serial: s.serial });
    }

    async fn keep(self: Arc<Self>, id: String, turn: u64) {
        let mut wait = RETRY;
        loop {
            let Some(to) = self.known(&id) else { return };
            let watching = self.lock().watching;
            let why = match self.identity() {
                Ok(me) => match Client::connect_as(&me, &to, &self.app_version, watching).await {
                    // Nobody is here, and this station would take it otherwise.
                    Ok((client, _)) if watching && !client.welcome.can_watch => {
                        if let Some(_s) = self.turn(turn) {
                            self.show(Link::Connecting);
                        }
                        return;
                    }
                    Ok((client, events)) => {
                        let since = Instant::now();
                        let why = self.stay(turn, &id, client, events).await;
                        if since.elapsed() > RETRY_AT_MOST || why == Some(Goodbye::Changed) {
                            wait = RETRY;
                        }
                        why.map_or(Trouble::Lost, Trouble::from)
                    }
                    Err(e) => e.into(),
                },
                Err(e) => {
                    tracing::warn!("this device's key: {e}");
                    Trouble::Other
                }
            };
            {
                let Some(mut s) = self.turn(turn) else { return };
                s.client = None;
                self.show(Link::Down { why, again: !why.is_final() });
            }
            if why.is_final() {
                return;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(if self.lock().watching { RETRY_WATCHING } else { RETRY_AT_MOST });
        }
    }

    /// Pass the station's events on until the connection ends.
    async fn stay(
        &self,
        turn: u64,
        id: &str,
        client: Client,
        mut events: tokio::sync::mpsc::Receiver<ClientEvent>,
    ) -> Option<Goodbye> {
        let client = Arc::new(client);
        let callsign = client.call(&AppCommand::Snapshot).await.ok().and_then(|s| callsign(&s));
        self.up(turn, id, client.clone(), callsign);
        // Nobody looks at a device that was put away: `watch` asks for these
        // once its operator is back.
        let wants = |s: &State| (s.spectrum && !s.watching, s.band && !s.watching);
        let (spectrum, band) = wants(&self.lock());
        if spectrum {
            let _ = client.spectrum(true, SPECTRUM_EVERY).await;
        }
        if band {
            let _ = client.band(true, SPECTRUM_EVERY).await;
        }
        loop {
            match events.recv().await {
                Some(ClientEvent::Ended(why)) => return why,
                None => return None,
                Some(e) => {
                    let _ = self.events.send(e);
                }
            }
        }
    }
}

/// The callsign in use, from a snapshot of any version.
fn callsign(snapshot: &Value) -> Option<String> {
    let id = snapshot["activeProfileId"].as_str()?;
    let profile = snapshot["profiles"].as_array()?.iter().find(|p| p["id"] == id)?;
    profile["callsign"].as_str().map(clean_name)
}

/// `host`, `host:port` or `[v6 address]:port`.
fn parse_address(text: &str) -> Option<(String, Option<u16>)> {
    let text = text.trim();
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let (host, rest) = rest.split_once(']')?;
            (host, rest.strip_prefix(':').map(str::parse).transpose().ok()?)
        }
        None if text.matches(':').count() == 1 => {
            let (host, port) = text.split_once(':')?;
            (host, Some(port.parse().ok()?))
        }
        None => (text, None),
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '%');
    let ok = !host.is_empty() && host.len() <= 253 && host.chars().all(plain) && port != Some(0);
    ok.then(|| (host.to_string(), port))
}

impl Viewer {
    /// Its data is in `dir`, which may be the service's own. Nothing runs
    /// before [`Viewer::resume`].
    pub fn new(dir: PathBuf, app_version: String) -> Self {
        let kept: Kept = match std::fs::read(dir.join(FILE)) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                // Put aside, not written over: it holds the pairings.
                tracing::warn!("the list of stations cannot be read: {e}");
                let _ = std::fs::rename(dir.join(FILE), dir.join("stations-damaged.json"));
                Kept::default()
            }),
            Err(_) => Kept::default(),
        };
        let view = ViewerView {
            current: kept.current.clone(),
            stations: kept.stations.clone(),
            link: kept.current.as_ref().map(|_| Link::Connecting),
            pairing: false,
            device_name: clean_name(&computer_name().unwrap_or_else(|| "IonHamChat".into())),
        };
        Viewer(Arc::new(Inner {
            dir,
            app_version,
            state: Mutex::new(State { kept, ..State::default() }),
            view: watch::channel(view).0,
            events: broadcast::channel(EVENTS_KEPT).0,
            cancel: Notify::new(),
        }))
    }

    pub fn view(&self) -> watch::Receiver<ViewerView> {
        self.0.view.subscribe()
    }

    /// What the station on the screen sends.
    pub fn events(&self) -> broadcast::Receiver<ClientEvent> {
        self.0.events.subscribe()
    }

    /// Whether the screen shows another station, connected or not.
    pub fn is_on(&self) -> bool {
        self.0.lock().kept.current.is_some()
    }

    /// Go on with the station that was on the screen last.
    pub fn resume(&self) {
        let mut s = self.0.lock();
        if let Some(id) = s.kept.current.clone() {
            self.go(&mut s, id);
        }
    }

    fn go(&self, s: &mut State, id: String) {
        self.stop(s);
        self.0.show(Link::Connecting);
        s.task = Some(tokio::spawn(self.0.clone().keep(id, s.turn)));
    }

    fn stop(&self, s: &mut State) {
        if let Some(t) = s.task.take() {
            t.abort();
        }
        s.turn += 1;
        s.client = None;
        self.0.view.send_modify(|v| v.link = None);
    }

    /// Show the station `id`, or this computer's own. Asked again about the
    /// one on the screen, it is tried at once.
    pub fn show(&self, id: Option<&str>) -> Result<(), ViewerError> {
        let mut s = self.0.lock();
        if id.is_some_and(|id| !s.kept.stations.iter().any(|k| k.id == id)) {
            return Err(ViewerError::NoStation);
        }
        self.0.change(&mut s, |k| k.current = id.map(str::to_string))?;
        match id {
            Some(id) => self.go(&mut s, id.to_string()),
            None => self.stop(&mut s),
        }
        Ok(())
    }

    /// Pair with the station whose code was scanned or pasted, and put it on
    /// the list. Answers its id once its operator has said yes.
    pub async fn pair(&self, code: &str, name: &str) -> Result<String, ViewerError> {
        let code = Code::parse(code).map_err(|_| ViewerError::Pairing(Trouble::NotACode))?;
        let own = self.0.dir.join("station.key");
        if own.exists() && Identity::load_or_create(&own)?.fingerprint() == code.station {
            return Err(ViewerError::Pairing(Trouble::OwnStation));
        }
        let me = self.0.identity()?;
        self.0.view.send_modify(|v| v.pairing = true);
        let name = clean_name(name);
        let done = tokio::select! {
            r = client::pair(&me, &code, &name, &self.0.app_version) => r.map_err(Trouble::from),
            () = self.0.cancel.notified() => Err(Trouble::Cancelled),
        };
        self.0.view.send_modify(|v| v.pairing = false);
        let (to, role) = done.map_err(ViewerError::Pairing)?;
        let id = to.key.hex();
        let known = Known {
            id: id.clone(),
            name: to.hosts.first().cloned().unwrap_or_default(),
            hosts: to.hosts,
            port: to.port,
            role,
        };
        let mut s = self.0.lock();
        self.0.change(&mut s, |k| match k.stations.iter_mut().find(|o| o.id == known.id) {
            Some(old) => *old = Known { name: old.name.clone(), ..known },
            None => k.stations.push(known),
        })?;
        Ok(id)
    }

    /// Stop waiting for the answer at the station.
    pub fn stop_pairing(&self) {
        self.0.cancel.notify_waiters();
    }

    /// Take a station off the list. The station still has this device on its
    /// own list, until it is removed there too.
    pub fn forget(&self, id: &str) -> Result<(), ViewerError> {
        let mut s = self.0.lock();
        if s.kept.current.as_deref() == Some(id) {
            self.stop(&mut s);
        }
        Ok(self.0.change(&mut s, |k| {
            k.stations.retain(|o| o.id != id);
            k.current.take_if(|c| c == id);
        })?)
    }

    /// The station has another address now: tried first from here on.
    pub fn set_address(&self, id: &str, address: &str) -> Result<(), ViewerError> {
        let (host, port) = parse_address(address).ok_or(ViewerError::BadAddress)?;
        let mut s = self.0.lock();
        let found = self.0.change(&mut s, |k| {
            let known = k.stations.iter_mut().find(|o| o.id == id)?;
            known.hosts.retain(|h| *h != host);
            known.hosts.insert(0, host);
            // The addresses in a code are few; do not gather them for ever.
            known.hosts.truncate(8);
            known.port = port.unwrap_or(known.port);
            Some(())
        })?;
        found.ok_or(ViewerError::NoStation)?;
        if s.kept.current.as_deref() == Some(id) {
            self.go(&mut s, id.to_string());
        }
        Ok(())
    }

    /// The connection to the station on the screen.
    pub fn client(&self) -> Result<Arc<Client>, CallError> {
        self.0.lock().client.clone().ok_or(CallError::NotConnected)
    }

    /// This device was put away and only watches: its station sends what is
    /// news, and minds what the device left running as if it were gone. Or
    /// its operator is back. A station that does not know watching is let go
    /// meanwhile. Answers whether it is watched now.
    pub async fn watch(&self, on: bool) -> bool {
        let client = {
            let mut s = self.0.lock();
            if s.watching == on {
                return on && s.client.is_some();
            }
            s.watching = on;
            s.client.clone()
        };
        let told = match &client {
            Some(c) => matches!(tokio::time::timeout(BACK_WITHIN, c.watch(on)).await, Ok(Ok(()))),
            None => false,
        };
        let again = {
            let mut s = self.0.lock();
            // Changed again meanwhile: the last word counts.
            if s.watching != on {
                return false;
            }
            if on && client.as_ref().is_some_and(|c| !c.welcome.can_watch) {
                drop(s);
                self.rest();
                return false;
            } else if !on && !told {
                if let Some(id) = s.kept.current.clone() {
                    self.go(&mut s, id);
                }
            }
            (!on && told && s.spectrum, !on && told && s.band)
        };
        if let Some(c) = client {
            if again.0 {
                let _ = c.spectrum(true, SPECTRUM_EVERY).await;
            }
            if again.1 {
                let _ = c.band(true, SPECTRUM_EVERY).await;
            }
        }
        on && told
    }

    /// This device was put away and does not watch: its station is let go, and
    /// taken up again by `watch(false)`.
    pub fn rest(&self) {
        let mut s = self.0.lock();
        s.watching = true;
        self.stop(&mut s);
        self.0.view.send_modify(|v| v.link = v.current.as_ref().map(|_| Link::Connecting));
    }

    /// The screen shows the spectrum, or not; kept over a new connection.
    pub async fn spectrum(&self, on: bool) {
        let client = {
            let mut s = self.0.lock();
            s.spectrum = on;
            s.client.clone()
        };
        if let Some(c) = client {
            let _ = c.spectrum(on, SPECTRUM_EVERY).await;
        }
    }

    /// The screen shows the Band page, or not; kept over a new connection.
    /// False: the station's version does not have it.
    pub async fn band(&self, on: bool) -> bool {
        let client = {
            let mut s = self.0.lock();
            s.band = on;
            s.client.clone()
        };
        match client {
            Some(c) => c.band(on, SPECTRUM_EVERY).await.unwrap_or(true),
            None => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_may_name_a_port() {
        let is = |t: &str, h: &str, p| assert_eq!(parse_address(t), Some((h.to_string(), p)), "{t}");
        is(" 192.168.1.9 ", "192.168.1.9", None);
        is("shack.local:4711", "shack.local", Some(4711));
        is("fd00::5", "fd00::5", None);
        is("[fd00::5]:4711", "fd00::5", Some(4711));
        for bad in ["", ":1", "a b", "http://x", "x:", "x:0", "x:99999", "[fd00::5"] {
            assert_eq!(parse_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_damaged_list_is_put_aside() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "{").unwrap();
        let v = Viewer::new(dir.path().into(), "1".into());
        assert_eq!(v.view().borrow().stations, []);
        assert!(dir.path().join("stations-damaged.json").exists());
    }
}
