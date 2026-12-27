//! IonHamChat adapters for paired TCP modems. The transport owns sockets,
//! timeouts and ack ordering. An adapter owns the dialect and feature policy.
use crate::control::parse_event;
use crate::kiss::{CMD_DATA_STD, WRAPPED_CAPACITY};
use crate::{Command, ControlEvent};
mod aether;
mod data2g;
mod mercury;
mod vara_hf;
mod xara;
use serde::Serialize;
use std::time::Duration;
use ts_rs::TS;

/// Support in this adapter. A particular installation can still refuse a
/// command or omit an optional port, so runtime probes remain authoritative.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ModemCapabilities {
    pub connected_chat: bool,
    pub files: bool,
    /// CQ, beacons and messages to everyone, sent and heard.
    pub broadcast: bool,
    pub tune: bool,
    /// The app sets Tune's level. False: Tune runs at the modem's own level,
    /// because its TUNE would change that for everything sent afterwards.
    pub tune_level: bool,
    pub telemetry: bool,
    /// A spectrum and waterfall. Every modem can have one: Mercury and XARA
    /// send their own, and the app can make one from the radio's sound.
    pub spectrum: bool,
    /// Links can be encrypted: by the modem, or else by the app.
    pub encryption: bool,
    /// The modem does it itself, with its own key exchange (Mercury).
    pub native_encryption: bool,
    pub busy_control: bool,
}

/// What on the control port shows that a CQ this station sent went on the air.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CqEvidence {
    /// PENDING, then CANCELPENDING.
    #[default]
    Pending,
    /// PTT ON, then PTT OFF.
    Ptt,
}

pub trait ModemAdapter: Sync {
    fn name(&self) -> &'static str;
    fn capabilities(&self) -> ModemCapabilities;
    /// Advertise file-resume/1 once file transfers across a new link are verified.
    fn supports_file_resume(&self) -> bool {
        false
    }
    fn prefers_compact_hello_ack(&self) -> bool {
        false
    }
    fn startup(&self) -> Vec<Command> {
        Vec::new()
    }
    /// Some modems acknowledge a startup ABORT before an old link ends.
    /// If MYCALL is refused, wait this long for DISCONNECTED before retrying it.
    fn startup_disconnect_timeout(&self) -> Option<Duration> {
        None
    }
    /// Whether MYCALL also reports REGISTERED with the configured callsign.
    fn awaits_registered_callsign(&self) -> bool {
        true
    }
    fn idle(&self, bw: crate::Bandwidth) -> Vec<Command> {
        vec![Command::Listen(false), Command::Bw(bw)]
    }
    /// What to tell the operator when the modem refuses the bandwidth at attach.
    fn bandwidth_refused(&self) -> Option<&'static str> {
        None
    }
    /// How long the modem's tuning carrier lasts, if less than the app lets it.
    fn tune_max(&self) -> Option<Duration> {
        None
    }
    /// The longest callsign the modem takes, its own station's or another's.
    fn callsign_max(&self) -> usize {
        15
    }
    fn optional_setup(&self, _busy: bool) -> Vec<Command> {
        Vec::new()
    }
    /// The KISS command, port included, that carries a payload to everyone.
    /// `None`: the modem names a port of ours in answer to
    /// [`Command::BroadcastOpen`], which `optional_setup` then sends.
    fn kiss_command(&self) -> Option<u8> {
        Some(CMD_DATA_STD)
    }
    /// The longest payload a broadcast carries. Only Mercury's depends on its
    /// listen mode; the others split a payload over frames themselves, and
    /// take what Mercury's default mode does, so that a message that fits on
    /// one modem fits on all.
    fn broadcast_capacity(&self, _listen_mode: Option<u8>) -> Option<usize> {
        Some(WRAPPED_CAPACITY)
    }
    fn cq_evidence(&self) -> CqEvidence {
        CqEvidence::Pending
    }
    /// How long a broadcast may take to be seen on the air and done, if the
    /// app's own limit does not suit this modem.
    fn transmit_window(&self) -> Option<Duration> {
        None
    }
    /// Whether the SN line just before a CQFRAME line is that CQ's S/N.
    fn sn_before_cq(&self) -> bool {
        false
    }
    /// None means refused locally, before the transport creates an ack waiter.
    fn encode(&self, command: &Command) -> Option<String>;
    fn event(&self, line: &str) -> ControlEvent {
        parse_event(line)
    }
    fn poll_buffer(&self) -> bool {
        false
    }
    fn wait_for_ptt(&self) -> bool {
        false
    }
    /// Opt in only if a new socket cannot evict an existing client.
    fn auto_reconnect(&self) -> bool {
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModemDriver {
    Mercury,
    Data2g,
    VaraHf,
    Xara,
    Aether,
}

impl ModemDriver {
    pub fn adapter(self) -> &'static dyn ModemAdapter {
        match self {
            Self::Mercury => &mercury::Mercury,
            Self::Data2g => &data2g::Data2g,
            Self::VaraHf => &vara_hf::VaraHf,
            Self::Xara => &xara::Xara,
            Self::Aether => &aether::Aether,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bandwidth, Callsign};

    const ALL: [ModemDriver; 5] =
        [ModemDriver::Mercury, ModemDriver::Data2g, ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Aether];

    /// A feature for everyone on the air works with every modem.
    #[test]
    fn every_modem_calls_cq_and_broadcasts() {
        let cq = Command::CqFrame { source: Callsign::parse("ZS6ABC").unwrap(), bw: Bandwidth::Bw2300 };
        for driver in ALL {
            let a = driver.adapter();
            assert!(a.capabilities().broadcast, "{driver:?}");
            assert_eq!(a.encode(&cq).as_deref(), Some("CQFRAME ZS6ABC 2300\r"), "{driver:?}");
            let mode = Some(crate::kiss::BROADCAST_MODE);
            assert_eq!(a.broadcast_capacity(mode), Some(WRAPPED_CAPACITY), "{driver:?}");
            let opens = a.optional_setup(true).iter().any(|c| matches!(c, Command::BroadcastOpen(_)));
            assert_eq!(a.kiss_command().is_none(), opens, "{driver:?}: a port is asked for exactly when it needs one");
        }
    }

    /// Data2G has no command that keys a steady tone.
    #[test]
    fn every_modem_that_can_tune_does() {
        use crate::TuneArg::{Level, Off, Query};
        for driver in ALL {
            let a = driver.adapter();
            assert_eq!(a.capabilities().tune, driver != ModemDriver::Data2g, "{driver:?}");
            assert_eq!(a.capabilities().tune_level, driver == ModemDriver::Mercury, "{driver:?}");
            for (arg, wire) in [(Query, "TUNE ?\r"), (Level(-5.0), "TUNE -5\r"), (Off, "TUNE OFF\r")] {
                let want = a.capabilities().tune.then_some(wire);
                assert_eq!(a.encode(&Command::Tune(arg)).as_deref(), want, "{driver:?}");
            }
        }
    }

    #[test]
    fn every_modem_can_show_a_spectrum() {
        assert!(ALL.iter().all(|d| d.adapter().capabilities().spectrum));
    }

    #[test]
    fn data2g_reports_our_group_only() {
        let a = ModemDriver::Data2g.adapter();
        assert_eq!(a.event("BCAST PORT 3"), ControlEvent::BroadcastPort(3));
        assert_eq!(a.event("BCAST 1 HEARD 7.5"), ControlEvent::BroadcastHeard { snr_db: 7.5 });
        assert_eq!(a.event("BCAST 1 HEARD W1AW -3.0"), ControlEvent::BroadcastHeard { snr_db: -3.0 });
        // Port 0 is open to every program; 16 and up do not exist in KISS.
        for other in [
            "BCAST 0 HEARD 7.5",
            "BCAST 1 HEARD nan",
            "BCAST 1 HEARD",
            "BCAST 1 LOST 2",
            "BCAST PORT 0",
            "BCAST PORT 16",
        ] {
            assert!(matches!(a.event(other), ControlEvent::Unknown(_)), "{other}");
        }
    }
}
