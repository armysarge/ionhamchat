//! The Band page's picture: the spectrum the radio itself sends
//! (mercury-adapter, `cat::scope`), in the frequencies the app shows, and why
//! there is none when there is none. It has nothing to do with the modem.

use super::rigconfig::{FreqControl, RigConfig};
use mercury_adapter::cat::file::Radio;
use mercury_adapter::cat::scope::{ScopeLink, ScopeState, ScopeViewer, Sweep};
use mercury_adapter::cat::server::Engine;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::watch;
use ts_rs::TS;

/// How the radio's spectrum is doing, or why there is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BandState {
    /// No radio control is set up.
    #[default]
    NoRadio,
    /// Another program (Hamlib, FLRig) has the radio's port.
    NotBuiltIn,
    /// Built-in control, with a radio whose spectrum cannot be shown.
    OtherRadio,
    /// The radio's port is not at 115200.
    TooSlow,
    /// Not asked for.
    Off,
    Starting,
    On,
    /// The radio will not send it: a setting on the radio.
    Refused,
    /// The radio agreed to send it, and nothing came.
    NoData,
    /// Switched off, as it got in the way of the radio's control.
    Stopped,
}

/// What the Band page draws.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BandPicture {
    pub state: BandState,
    /// The first and the last point's frequency, as the app shows frequencies.
    #[ts(type = "number")]
    pub low_hz: i64,
    #[ts(type = "number")]
    pub high_hz: i64,
    /// The picture is as wide on both sides of the radio's frequency.
    pub centred: bool,
    /// The points, two hex digits each, 00 to A0 on the radio's own scale.
    pub points: String,
}

/// What the rig settings say about the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Setup {
    /// Why there can be none; `None`: the radio's own state counts.
    pub no: Option<BandState>,
    pub offset_hz: i32,
}

impl Setup {
    pub fn of(cfg: &RigConfig, radio: Option<&Radio>) -> Setup {
        let no = match cfg.freq_control {
            FreqControl::None => Some(BandState::NoRadio),
            FreqControl::ManagedRigctld | FreqControl::ExternalRigctld | FreqControl::Flrig => {
                Some(BandState::NotBuiltIn)
            }
            FreqControl::CatFile if !radio.is_some_and(Engine::has_scope) => Some(BandState::OtherRadio),
            FreqControl::CatFile if !radio.is_some_and(|r| Engine::scope_speed_ok(r, cfg.cat.baud)) => {
                Some(BandState::TooSlow)
            }
            FreqControl::CatFile => None,
        };
        Setup { no, offset_hz: cfg.offset_hz }
    }

    /// The radio has a spectrum to show, once its port is fast enough.
    pub fn supported(&self) -> bool {
        matches!(self.no, None | Some(BandState::TooSlow))
    }
}

/// The core's end: set by the rig, read by whoever shows the picture.
#[derive(Debug, Clone)]
pub(super) struct BandScope {
    pub link: ScopeLink,
    setup: Arc<watch::Sender<Setup>>,
}

impl Default for BandScope {
    fn default() -> Self {
        let none = Setup { no: Some(BandState::NoRadio), offset_hz: 0 };
        BandScope { link: ScopeLink::default(), setup: Arc::new(watch::channel(none).0) }
    }
}

impl BandScope {
    pub fn set_up(&self, setup: Setup) {
        self.setup.send_replace(setup);
    }

    pub fn on(&self) -> bool {
        self.setup.borrow().no.is_none() && *self.link.state().borrow() == ScopeState::On
    }

    pub fn feed(&self) -> BandFeed {
        BandFeed {
            link: self.link.clone(),
            setup: self.setup.subscribe(),
            state: self.link.state(),
            sweeps: self.link.sweeps(),
        }
    }
}

/// The radio's spectrum for one screen. The radio sends it only while a
/// [`BandFeed::view`] is held.
#[derive(Debug, Clone)]
pub struct BandFeed {
    link: ScopeLink,
    setup: watch::Receiver<Setup>,
    state: watch::Receiver<ScopeState>,
    sweeps: watch::Receiver<Option<Arc<Sweep>>>,
}

impl BandFeed {
    pub fn view(&self) -> ScopeViewer {
        self.link.view()
    }

    /// Wait for something new to draw. False: there will be no more.
    pub async fn changed(&mut self) -> bool {
        tokio::select! {
            r = self.setup.changed() => r.is_ok(),
            r = self.state.changed() => r.is_ok(),
            r = self.sweeps.changed() => r.is_ok(),
        }
    }

    /// The picture as it is now.
    pub fn picture(&mut self) -> BandPicture {
        let setup = *self.setup.borrow_and_update();
        let state = *self.state.borrow_and_update();
        let sweep = self.sweeps.borrow_and_update().clone();
        let state = setup.no.unwrap_or(match state {
            ScopeState::Off => BandState::Off,
            ScopeState::Starting => BandState::Starting,
            ScopeState::On => BandState::On,
            ScopeState::Refused => BandState::Refused,
            ScopeState::NoData => BandState::NoData,
            ScopeState::Stopped => BandState::Stopped,
        });
        match sweep {
            Some(s) if state == BandState::On => {
                let shown = |hz: i64| hz + i64::from(setup.offset_hz);
                BandPicture {
                    state,
                    low_hz: shown(s.low_hz),
                    high_hz: shown(s.high_hz),
                    centred: s.centred,
                    points: s.points.iter().map(|p| format!("{p:02X}")).collect(),
                }
            }
            _ => BandPicture { state, ..BandPicture::default() },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mercury_adapter::cat::file::builtin;
    use mercury_adapter::cat::scope::SCOPE_BAUD;

    #[test]
    fn why_there_is_no_picture() {
        let radio = |name: &str| builtin().into_iter().find(|r| r.name == name);
        let (icom, g90) = (radio("Icom IC-7300"), radio("Xiegu G90"));
        let mut cfg = RigConfig { offset_hz: 5, ..RigConfig::default() };
        assert_eq!(Setup::of(&cfg, None).no, Some(BandState::NoRadio));
        cfg.freq_control = FreqControl::Flrig;
        assert_eq!(Setup::of(&cfg, None).no, Some(BandState::NotBuiltIn));
        cfg.freq_control = FreqControl::CatFile;
        assert_eq!(Setup::of(&cfg, g90.as_ref()).no, Some(BandState::OtherRadio));
        cfg.cat.baud = 19_200;
        assert_eq!(Setup::of(&cfg, radio("Icom IC-705").as_ref()).no, None, "its USB port has no speed");
        assert_eq!(Setup::of(&cfg, radio("Icom IC-7610").as_ref()).no, Some(BandState::TooSlow));
        assert_eq!(Setup::of(&cfg, icom.as_ref()).no, Some(BandState::TooSlow));
        assert!(Setup::of(&cfg, icom.as_ref()).supported() && !Setup::of(&cfg, g90.as_ref()).supported());
        cfg.cat.baud = SCOPE_BAUD;
        assert_eq!(Setup::of(&cfg, icom.as_ref()), Setup { no: None, offset_hz: 5 });
    }
}
