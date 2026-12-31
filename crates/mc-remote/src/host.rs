//! The service as a program runs it: switched on and off, with its settings
//! kept, and with everything a screen shows about it in one [`HostView`].

use crate::devices::now_utc;
use crate::keys::Fingerprint;
use crate::policy::Role;
use crate::server::{Handover, Station, StationOptions, StationView, Timing};
use crate::DEFAULT_PORT;
use mc_core::app::{AppCommand, AppHandle};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use tokio::sync::{watch, Mutex};

const FILE: &str = "settings.json";
/// Ports below this belong to the system's own services.
const LOWEST_PORT: u16 = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub on: bool,
    pub port: u16,
    /// A station without a window goes on with nobody connected.
    pub by_itself: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { on: false, port: DEFAULT_PORT, by_itself: false }
    }
}

/// The pairing code while it works.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShownCode {
    pub text: String,
    /// The QR code, a string of 0 and 1 for each row; empty if there is none.
    pub qr: Vec<String>,
    pub ends_utc: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    pub on: bool,
    pub port: u16,
    /// On, but it could not start: why, in English.
    pub error: Option<String>,
    /// Where another device reaches this station.
    pub hosts: Vec<String>,
    pub code: Option<ShownCode>,
    #[serde(flatten)]
    pub station: StationView,
}

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("the port must be a number from {LOWEST_PORT} to 65535")]
    BadPort,
    #[error("remote access is off")]
    Off,
    #[error("the settings for remote access cannot be saved: {0}")]
    Data(#[from] io::Error),
}

struct State {
    settings: Settings,
    station: Option<Station>,
    /// Passes the station's view on.
    passing: Option<tokio::task::JoinHandle<()>>,
}

pub struct Host {
    app: AppHandle,
    dir: PathBuf,
    app_version: String,
    started_utc: String,
    windowless: bool,
    state: Mutex<State>,
    view: watch::Sender<HostView>,
}

impl Host {
    /// Its data is in `dir`. Nothing runs before [`Host::resume`].
    pub fn new(app: AppHandle, dir: PathBuf, app_version: String) -> Self {
        // A damaged file is as if it were never switched on.
        let settings: Settings = std::fs::read(dir.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .filter(|s: &Settings| s.port >= LOWEST_PORT)
            .unwrap_or_default();
        let view = HostView { on: settings.on, port: settings.port, ..HostView::default() };
        let state = Mutex::new(State { settings, station: None, passing: None });
        Host { app, dir, app_version, started_utc: now_utc(), windowless: false, state, view: watch::channel(view).0 }
    }

    /// For a program without a window: nobody can stop the station but over a
    /// connection, so with nobody connected it holds back what it would do by
    /// itself, unless [`Settings::by_itself`] allows it.
    pub fn windowless(self) -> Self {
        Host { windowless: true, ..self }
    }

    pub async fn settings(&self) -> Settings {
        self.state.lock().await.settings
    }

    pub fn view(&self) -> watch::Receiver<HostView> {
        self.view.subscribe()
    }

    /// Start as it was left.
    pub async fn resume(&self) {
        let mut s = self.state.lock().await;
        if s.settings.on {
            self.start(&mut s).await;
        }
    }

    /// Switch on or off, or change the port: saved, and done at once. A
    /// service that cannot start stays on, and its view says why.
    pub async fn set(&self, new: Settings) -> Result<(), HostError> {
        if new.port < LOWEST_PORT {
            return Err(HostError::BadPort);
        }
        let mut s = self.state.lock().await;
        std::fs::create_dir_all(&self.dir)?;
        let (path, tmp) = (self.dir.join(FILE), self.dir.join(format!("{FILE}.tmp")));
        std::fs::write(&tmp, serde_json::to_vec(&new).map_err(io::Error::from)?)?;
        std::fs::rename(tmp, path)?;
        let as_it_is = new == s.settings && s.station.is_some() == new.on;
        s.settings = new;
        if !as_it_is {
            let from = self.stop(&mut s).await;
            if new.on {
                self.start(&mut s).await;
            }
            // What devices had started: minded by the new one, or stopped.
            match (from, &s.station) {
                (Some(from), Some(station)) => station.take_up(from),
                (Some(from), None) => from.stop(!self.windowless).await,
                (None, _) => {}
            }
        }
        Ok(())
    }

    async fn stop(&self, s: &mut State) -> Option<Handover> {
        if let Some(p) = s.passing.take() {
            p.abort();
        }
        self.view.send_replace(HostView { on: s.settings.on, port: s.settings.port, ..HostView::default() });
        match s.station.take() {
            Some(station) => Some(station.stop().await),
            None => None,
        }
    }

    async fn start(&self, s: &mut State) {
        let needs_operator = self.windowless && !s.settings.by_itself;
        if self.windowless {
            if let Err(e) = self.app.set_unattended(needs_operator) {
                tracing::warn!("station service: {e}");
            }
        }
        let options = StationOptions {
            app: self.app.clone(),
            dir: self.dir.clone(),
            listen: SocketAddr::from((Ipv4Addr::UNSPECIFIED, s.settings.port)),
            allow_internet: false,
            app_version: self.app_version.clone(),
            started_utc: self.started_utc.clone(),
            needs_operator,
            timing: Timing::default(),
        };
        match Station::start(options).await {
            Ok(station) => {
                let mut from = station.view();
                let first = from.borrow_and_update().clone();
                self.view.send_modify(|v| {
                    (v.error, v.hosts, v.station) = (None, hosts(), first);
                });
                let to = self.view.clone();
                s.passing = Some(tokio::spawn(async move {
                    while from.changed().await.is_ok() {
                        let now = from.borrow_and_update().clone();
                        to.send_modify(|v| {
                            // Used, out of date or put away: not shown any more.
                            v.code = v.code.take().filter(|_| now.pairing);
                            v.station = now;
                        });
                    }
                }));
                s.station = Some(station);
            }
            Err(e) => {
                tracing::warn!("remote access did not start: {e}");
                self.view.send_modify(|v| v.error = Some(e.to_string()));
            }
        }
    }

    /// Show a new pairing code.
    pub async fn pair(&self) -> Result<(), HostError> {
        let s = self.state.lock().await;
        let station = s.station.as_ref().ok_or(HostError::Off)?;
        // Looked up again: the computer may have joined another network.
        let hosts = hosts();
        // The level is chosen when the operator answers; this is the suggestion.
        let text = station.open_pairing(Role::Operate, hosts.clone()).text();
        let ends = chrono::Utc::now() + chrono::Duration::from_std(crate::pairing::OPEN_FOR).unwrap_or_default();
        let code =
            ShownCode { qr: qr_rows(&text), text, ends_utc: ends.to_rfc3339_opts(chrono::SecondsFormat::Secs, true) };
        self.view.send_modify(|v| (v.hosts, v.code) = (hosts, Some(code)));
        Ok(())
    }

    /// Put the code away, and refuse a device that is asking.
    pub async fn stop_pairing(&self) {
        if let Some(station) = &self.state.lock().await.station {
            station.close_pairing();
        }
        self.view.send_modify(|v| v.code = None);
    }

    /// The operator's answer about a device. `false`: it no longer asks.
    pub async fn answer(&self, id: &str, role: Option<Role>) -> bool {
        self.state.lock().await.station.as_ref().is_some_and(|s| s.answer(id, role))
    }

    pub async fn remove(&self, id: &str) -> Result<bool, HostError> {
        Ok(self.state.lock().await.station.as_ref().ok_or(HostError::Off)?.remove(id)?)
    }

    pub async fn set_role(&self, id: &str, role: Role) -> Result<bool, HostError> {
        Ok(self.state.lock().await.station.as_ref().ok_or(HostError::Off)?.set_role(id, role)?)
    }

    /// See [`Station::used_here`].
    pub async fn used_here(&self, cmd: &AppCommand) {
        if let Some(station) = &self.state.lock().await.station {
            station.used_here(cmd);
        }
    }

    /// The key other devices know this station by, while it runs.
    pub async fn key(&self) -> Option<Fingerprint> {
        self.state.lock().await.station.as_ref().map(Station::key)
    }
}

/// The code as black (1) and white (0) squares, one string a row.
fn qr_rows(text: &str) -> Vec<String> {
    let Ok(qr) = QrCode::encode_text(text, QrCodeEcc::Medium) else { return Vec::new() };
    let row = |y| (0..qr.size()).map(|x| if qr.get_module(x, y) { '1' } else { '0' }).collect();
    (0..qr.size()).map(row).collect()
}

/// This computer's addresses as other devices reach them, and its name last:
/// a name still works after the network gives it another address.
fn hosts() -> Vec<String> {
    // Asks the system which address it would use towards each: nothing is
    // sent. First any other network, then a Tailscale one (100.64/10).
    let towards = |to: &str| -> Option<String> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect((to, 9)).ok()?;
        let ip = socket.local_addr().ok()?.ip();
        (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
    };
    let mut hosts: Vec<String> =
        ["192.0.2.1", "192.168.0.1", "10.0.0.1", "100.100.100.100"].into_iter().filter_map(towards).collect();
    hosts.extend(computer_name().map(|n| format!("{n}.local")));
    let mut seen = std::collections::HashSet::new();
    hosts.retain(|h| seen.insert(h.clone()));
    hosts
}

pub(crate) fn computer_name() -> Option<String> {
    let name = std::env::var("COMPUTERNAME").ok().or_else(|| std::fs::read_to_string("/etc/hostname").ok())?;
    let name = name.trim().split('.').next().unwrap_or_default().to_ascii_lowercase();
    let plain = !name.is_empty() && name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    (plain && name != "localhost").then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::Code;

    #[test]
    fn a_code_fits_in_a_qr_code_a_phone_can_read() {
        let code = Code {
            hosts: vec!["192.168.100.100".into(), "100.100.100.100".into(), "a-long-computer-name.local".into()],
            port: DEFAULT_PORT,
            station: Fingerprint([0xab; 32]),
            secret: [7; 16],
        };
        let rows = qr_rows(&code.text());
        assert!((21..=65).contains(&rows.len()), "{}", rows.len());
        assert!(rows.iter().all(|r| r.len() == rows.len()));
        assert!(rows[0].starts_with("11111110"));
    }

    #[test]
    fn the_addresses_are_plain_and_not_repeated() {
        let all = hosts();
        assert!(all.iter().all(|h| !h.starts_with("127.") && !h.is_empty()), "{all:?}");
        assert!(all.iter().enumerate().all(|(i, h)| !all[..i].contains(h)), "{all:?}");
    }
}
