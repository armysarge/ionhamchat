use super::{CqEvidence, ModemAdapter, ModemCapabilities};
use crate::{control::parse_event, Command, ControlEvent};
use std::time::Duration;

/// The broadcast group IonHamChat stations share. Data2G keeps it apart from
/// other programs' traffic, such as APRS on its KISS port 0.
const GROUP: &str = "IONHAMCHAT";

/// Data2G's own broadcast lines: `BCAST PORT <n>` answers BCAST OPEN, and
/// `BCAST <n> HEARD [call] <snr>` reports a broadcast heard on port n. We open
/// one port, so any port but 0 (every program's) is ours.
fn broadcast_event(line: &str) -> Option<ControlEvent> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let port = |n: &str| n.parse::<u8>().ok().filter(|n| (1..=15).contains(n));
    match words.as_slice() {
        ["BCAST", "PORT", n] => port(n).map(ControlEvent::BroadcastPort),
        ["BCAST", n, "HEARD", snr] | ["BCAST", n, "HEARD", _, snr] => {
            port(n)?;
            let snr_db = snr.parse::<f32>().ok().filter(|v| v.is_finite())?;
            Some(ControlEvent::BroadcastHeard { snr_db })
        }
        _ => None,
    }
}

pub(super) struct Data2g;
impl ModemAdapter for Data2g {
    fn name(&self) -> &'static str {
        "Data2G"
    }
    fn capabilities(&self) -> ModemCapabilities {
        ModemCapabilities {
            connected_chat: true,
            // DATA2G ON makes BUFFER report all unacknowledged bytes. The
            // shared transfer scheduler can use these unsolicited reports.
            files: true,
            broadcast: true,
            tune: false,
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
    fn startup(&self) -> Vec<Command> {
        vec![Command::Data2gOn, Command::ChatOn, Command::Abort]
    }
    fn optional_setup(&self, _busy: bool) -> Vec<Command> {
        vec![Command::BroadcastOpen(GROUP)]
    }
    fn kiss_command(&self) -> Option<u8> {
        None
    }
    fn cq_evidence(&self) -> CqEvidence {
        // Its PENDING is about a call coming in, never a CQ going out.
        CqEvidence::Ptt
    }
    fn transmit_window(&self) -> Option<Duration> {
        // It holds a broadcast up to 60 s for a clear channel, then sends it.
        Some(Duration::from_secs(80))
    }
    fn encode(&self, cmd: &Command) -> Option<String> {
        use Command::*;
        matches!(
            cmd,
            Data2gOn
                | ChatOn
                | BroadcastOpen(_)
                | CqFrame { .. }
                | MyCall(_)
                | Listen(_)
                | Bw(_)
                | Connect { .. }
                | Disconnect
                | Abort
        )
        .then(|| cmd.wire())
    }
    fn event(&self, line: &str) -> ControlEvent {
        if line.starts_with("DISCONNECTED ") {
            ControlEvent::Disconnected
        } else {
            broadcast_event(line).unwrap_or_else(|| parse_event(line))
        }
    }
}
