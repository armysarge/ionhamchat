use super::{ModemAdapter, ModemCapabilities};
use crate::{Bandwidth, Command};
use std::time::Duration;

pub(super) struct VaraHf;

impl ModemAdapter for VaraHf {
    fn name(&self) -> &'static str {
        "VARA HF"
    }

    fn capabilities(&self) -> ModemCapabilities {
        ModemCapabilities {
            connected_chat: true,
            // VARA sends BUFFER updates as the transmit queue drains.
            files: true,
            broadcast: false,
            tune: false,
            telemetry: false,
            encryption: false,
            busy_control: false,
        }
    }

    fn supports_file_resume(&self) -> bool {
        true
    }

    fn prefers_compact_hello_ack(&self) -> bool {
        true
    }

    fn startup(&self) -> Vec<Command> {
        vec![Command::Abort]
    }

    fn startup_disconnect_timeout(&self) -> Option<Duration> {
        Some(Duration::from_secs(30))
    }

    fn awaits_registered_callsign(&self) -> bool {
        // VARA acknowledges MYCALL with OK. Its later REGISTERED status
        // describes modem registration and does not echo the callsign.
        false
    }

    fn idle(&self, bw: Bandwidth) -> Vec<Command> {
        // CHAT ON enables listening, so explicitly disable it until the
        // station applies its current operating state.
        vec![Command::ChatOn, Command::Listen(false), Command::Bw(bw)]
    }

    fn encode(&self, cmd: &Command) -> Option<String> {
        use Command::*;
        matches!(cmd, ChatOn | MyCall(_) | Listen(_) | Bw(_) | Connect { .. } | Disconnect | Abort).then(|| cmd.wire())
    }
}
