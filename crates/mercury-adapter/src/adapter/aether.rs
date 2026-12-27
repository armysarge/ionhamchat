use super::{CqEvidence, ModemAdapter, ModemCapabilities};
use crate::{Bandwidth, Command};
use std::time::Duration;

/// Aether HF (<https://github.com/KK4ODA/aether-hf>). Its external programs
/// port takes VARA HF's published commands, with the differences below.
pub(super) struct Aether;

impl ModemAdapter for Aether {
    fn name(&self) -> &'static str {
        "Aether HF"
    }

    fn capabilities(&self) -> ModemCapabilities {
        ModemCapabilities {
            connected_chat: true,
            // Aether sends BUFFER updates as the transmit queue drains.
            files: true,
            broadcast: true,
            tune: true,
            // It tunes at its own level whatever level it is given.
            tune_level: false,
            telemetry: false,
            spectrum: true,
            encryption: true,
            native_encryption: false,
            busy_control: false,
        }
    }

    fn supports_file_resume(&self) -> bool {
        true
    }

    fn prefers_compact_hello_ack(&self) -> bool {
        true
    }

    fn tune_max(&self) -> Option<Duration> {
        Some(Duration::from_secs(10))
    }

    fn callsign_max(&self) -> usize {
        9
    }

    fn startup(&self) -> Vec<Command> {
        vec![Command::Abort]
    }

    fn awaits_registered_callsign(&self) -> bool {
        // It says REGISTERED only once a link is up.
        false
    }

    fn idle(&self, bw: Bandwidth) -> Vec<Command> {
        // CHAT ON lets the KISS port transmit while we hold this one. It also
        // starts listening: disable that until the station applies its own state.
        vec![Command::ChatOn, Command::Listen(false), Command::Bw(bw)]
    }

    fn bandwidth_refused(&self) -> Option<&'static str> {
        // On FM it has no bandwidth to set. On HF it refuses while the station
        // is still at another one for a link that is ending.
        Some("Aether refused the 2300 Hz bandwidth. IonHamChat works with Aether HF, not yet with Aether FM. If a link was just ending, wait half a minute and press Retry")
    }

    fn kiss_command(&self) -> Option<u8> {
        // 0x00 and 0x01 are for AX.25 packets only.
        Some(crate::kiss::CMD_GENERIC)
    }

    fn cq_evidence(&self) -> CqEvidence {
        // Its PENDING is about a call coming in, never a CQ going out.
        CqEvidence::Ptt
    }

    fn transmit_window(&self) -> Option<Duration> {
        // Up to 25 s on the air at its usual rate, and it first waits for a
        // clear channel, however long that takes.
        Some(Duration::from_secs(80))
    }

    fn sn_before_cq(&self) -> bool {
        true
    }

    fn encode(&self, cmd: &Command) -> Option<String> {
        use Command::*;
        matches!(
            cmd,
            ChatOn | CqFrame { .. } | MyCall(_) | Listen(_) | Bw(_) | Connect { .. } | Disconnect | Abort | Tune(_)
        )
        .then(|| cmd.wire())
    }
}
