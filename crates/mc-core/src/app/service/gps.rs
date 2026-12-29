//! The actor's side of the GPS receiver: its settings, the position, and the
//! locator that takes the place of the typed one.

use super::{storage, App};
use crate::app::chat;
use crate::app::contract::{AppError, CommandOk};
use crate::app::events::AppEvent;
use crate::app::gps::{self, GpsConfig, GpsNews, GpsProblem, GpsSource, GpsState, GpsView, BAUDS, SETTING};
use crate::app::rigconfig::RigConfig;
use crate::gps::{Position, Square, SETTLE};
use crate::profile::StationProfile;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// A position that moves inside its square is told this often.
const TELL_EVERY: Duration = Duration::from_secs(10);

pub(super) struct GpsSide {
    config: GpsConfig,
    task: Option<JoinHandle<()>>,
    /// The reading task's news. A new task gets a new channel, so nothing of
    /// an old one is taken for the new one's.
    inbox: Option<mpsc::Receiver<GpsNews>>,
    state: GpsState,
    problem: Option<(GpsProblem, Option<String>)>,
    /// The last position, and when.
    last: Option<(Position, String)>,
    square: Square,
    settle: Duration,
    told: Option<Instant>,
}

impl Drop for GpsSide {
    fn drop(&mut self) {
        self.stop();
    }
}

impl GpsSide {
    pub(super) fn new(stored: Option<&str>, settle: Option<Duration>) -> GpsSide {
        let config: GpsConfig = stored.and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
        let settle = settle.unwrap_or(SETTLE);
        GpsSide {
            square: Square::new(config.chars, settle),
            config,
            task: None,
            inbox: None,
            state: GpsState::Off,
            problem: None,
            last: None,
            settle,
            told: None,
        }
    }

    /// The next news of the receiver; never without one.
    pub(super) async fn next(&mut self) -> GpsNews {
        match self.inbox.as_mut() {
            Some(inbox) => match inbox.recv().await {
                Some(news) => news,
                None => std::future::pending().await,
            },
            None => std::future::pending().await,
        }
    }

    fn stop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
        self.inbox = None;
    }

    pub(super) fn on(&self) -> bool {
        self.config.on
    }

    pub(super) fn view(&self) -> GpsView {
        let (problem, detail) = self.problem.clone().map_or((None, None), |(p, d)| (Some(p), d));
        let at = self.last.as_ref();
        GpsView {
            on: self.config.on,
            source: self.config.source.clone(),
            chars: self.config.chars,
            state: self.state,
            problem,
            detail,
            lat: at.map(|(p, _)| p.lat),
            lon: at.map(|(p, _)| p.lon),
            at_utc: at.map(|(_, utc)| utc.clone()),
            locator: self.square.locator().map(String::from),
        }
    }
}

fn invalid(field: &str, message: &str) -> AppError {
    AppError::Validation { errors: chat::field(field, message) }
}

impl App {
    /// The station in use as it is now: its locator is the GPS's while there
    /// is one. For what is sent, reported and logged; never to be saved.
    pub(super) fn station_now(&self) -> Option<StationProfile> {
        let mut p = self.active_profile()?;
        if let Some(l) = self.gps.square.locator() {
            p.grid = Some(l.to_string());
        }
        Some(p)
    }

    /// Whether some station's radio is on `port`. Opening it could key the
    /// radio, so every station's settings count, in use or not.
    fn radio_on(&self, port: &str) -> bool {
        let of_stations = self.store.profiles().unwrap_or_default().into_iter().any(|p| {
            let c = RigConfig::load(&self.store, &p.id);
            gps::same_port(&c.cat.serial_port, port) || gps::same_port(&c.ptt.ptt_port, port)
        });
        of_stations || self.rig.mercurys_port().is_some_and(|p| gps::same_port(p, port))
    }

    fn keep_gps(&mut self, config: GpsConfig) -> Result<CommandOk, AppError> {
        let json = serde_json::to_string(&config).map_err(|e| AppError::Internal { message: e.to_string() })?;
        self.store.set_setting(SETTING, &json).map_err(storage)?;
        let same = self.gps.config == config;
        self.gps.config = config;
        if !same {
            self.start_gps();
        }
        Ok(CommandOk::Done)
    }

    /// Settings → GPS: which receiver, and how exact the locator is.
    pub(super) fn set_gps(&mut self, source: GpsSource, chars: u8) -> Result<CommandOk, AppError> {
        if !matches!(chars, 4 | 6 | 8) {
            return Err(invalid("chars", "4, 6 or 8"));
        }
        let mut config = GpsConfig { on: self.gps.config.on, source, chars, usb: None };
        match &mut config.source {
            GpsSource::Serial { port, baud } => {
                *port = port.trim().to_string();
                if port.is_empty() || port.len() > 255 || port.chars().any(char::is_control) {
                    return Err(invalid("port", "the serial port of the receiver"));
                }
                if !BAUDS.contains(baud) {
                    return Err(invalid("baud", "a speed from the list"));
                }
                if self.radio_on(port) {
                    return Err(radio_port());
                }
                config.usb = gps::usb_device(port);
            }
            GpsSource::Gpsd { host, port } | GpsSource::Network { host, port } => {
                *host = host.trim().to_string();
                if crate::app::logsend::local_address(host).is_none() {
                    return Err(invalid("host", "an address on this computer or your own network, as numbers"));
                }
                if *port == 0 {
                    return Err(invalid("port", "1 to 65535"));
                }
            }
        }
        self.keep_gps(config)
    }

    pub(super) fn switch_gps(&mut self, on: bool) -> Result<CommandOk, AppError> {
        if let (true, GpsSource::Serial { port, .. }) = (on, &self.gps.config.source) {
            if port.is_empty() {
                return Err(AppError::Refused { reason: "gps.noPort", message: "choose the receiver first".into() });
            }
            if self.radio_on(port) {
                return Err(radio_port());
            }
        }
        self.keep_gps(GpsConfig { on, ..self.gps.config.clone() })
    }

    /// Start reading as the settings say, from nothing: the typed locator is
    /// used until there is a position.
    pub(super) fn start_gps(&mut self) {
        self.gps.stop();
        self.gps.last = None;
        self.gps.problem = None;
        self.gps.square = Square::new(self.gps.config.chars, self.gps.settle);
        self.gps.state = if self.gps.config.on { GpsState::Opening } else { GpsState::Off };
        if self.gps.config.on && !self.gps_keeps_off_the_radio() {
            let (tx, rx) = mpsc::channel(8);
            let GpsConfig { source, usb, .. } = self.gps.config.clone();
            self.gps.inbox = Some(rx);
            self.gps.task = Some(tokio::spawn(gps::read(source, usb, tx)));
        }
        self.sync_psk();
        self.tell_gps();
    }

    /// The radio's settings changed: a receiver on what is the radio's port
    /// now is let go before the radio is, and one that was held back is read.
    pub(super) fn check_gps_port(&mut self) {
        let held = self.gps.problem.as_ref().is_some_and(|(p, _)| *p == GpsProblem::RadioPort);
        if self.gps.config.on && !self.gps_keeps_off_the_radio() && held {
            self.start_gps();
        } else if !held && self.gps.problem.as_ref().is_some_and(|(p, _)| *p == GpsProblem::RadioPort) {
            self.tell_gps();
        }
    }

    /// Whether the receiver's port is the radio's; then it is not read.
    fn gps_keeps_off_the_radio(&mut self) -> bool {
        let GpsSource::Serial { port, .. } = &self.gps.config.source else { return false };
        if !self.radio_on(port) {
            return false;
        }
        self.gps.stop();
        self.gps.state = GpsState::Problem;
        self.gps.problem = Some((GpsProblem::RadioPort, None));
        true
    }

    pub(super) fn on_gps(&mut self, news: GpsNews) {
        let (before, mut moved) = (self.gps.state, false);
        let had = self.gps.problem.take();
        match news {
            GpsNews::Fix(p) => {
                self.gps.state = GpsState::Fix;
                self.gps.last = Some((p, mc_storage::now_utc()));
                moved = self.gps.square.at(p, std::time::Instant::now());
            }
            GpsNews::Searching => self.gps.state = GpsState::Searching,
            GpsNews::Problem(p, detail) => {
                self.gps.state = GpsState::Problem;
                self.gps.problem = Some((p, detail));
            }
        }
        if moved {
            self.sync_psk();
        }
        let due = self.gps.told.is_none_or(|t| t.elapsed() >= TELL_EVERY);
        if moved || due || before != self.gps.state || had != self.gps.problem {
            self.tell_gps();
        }
    }

    fn tell_gps(&mut self) {
        self.gps.told = Some(Instant::now());
        self.emit(AppEvent::Gps { gps: self.gps.view() });
    }
}

fn radio_port() -> AppError {
    AppError::Refused { reason: "gps.radioPort", message: "that is the radio's port".into() }
}
