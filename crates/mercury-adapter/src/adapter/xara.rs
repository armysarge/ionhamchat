use super::{ModemAdapter, ModemCapabilities};
use crate::{Bandwidth, Command};
use std::time::Duration;

pub(super) struct Xara;

impl ModemAdapter for Xara {
    fn name(&self) -> &'static str {
        "XARA"
    }

    fn supports_file_resume(&self) -> bool {
        true
    }

    fn capabilities(&self) -> ModemCapabilities {
        ModemCapabilities {
            connected_chat: true,
            files: true,
            broadcast: false,
            tune: false,
            telemetry: false,
            encryption: false,
            busy_control: false,
        }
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
        false
    }

    fn idle(&self, bw: Bandwidth) -> Vec<Command> {
        // IonHamChat frames travel as raw bytes on XARA's data socket.
        vec![Command::Listen(false), Command::ChatOff, Command::CompressionOff, Command::Bw(bw)]
    }

    fn encode(&self, cmd: &Command) -> Option<String> {
        use Command::*;
        matches!(cmd, ChatOff | CompressionOff | MyCall(_) | Listen(_) | Bw(_) | Connect { .. } | Disconnect | Abort)
            .then(|| cmd.wire())
    }
}
