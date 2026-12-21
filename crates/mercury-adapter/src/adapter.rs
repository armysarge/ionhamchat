//! IonHamChat adapters for paired TCP modems. The transport owns sockets,
//! timeouts and ack ordering. An adapter owns the dialect and feature policy.
use crate::control::parse_event;
use crate::{Command, ControlEvent};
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
    pub broadcast: bool,
    pub tune: bool,
    pub telemetry: bool,
    pub encryption: bool,
    pub busy_control: bool,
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
    fn optional_setup(&self, _busy: bool) -> Vec<Command> {
        Vec::new()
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
}

impl ModemDriver {
    pub fn adapter(self) -> &'static dyn ModemAdapter {
        match self {
            Self::Mercury => &mercury::Mercury,
            Self::Data2g => &data2g::Data2g,
            Self::VaraHf => &vara_hf::VaraHf,
            Self::Xara => &xara::Xara,
        }
    }
}
