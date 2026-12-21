use super::{ModemAdapter, ModemCapabilities};
use crate::{control::parse_event, Command, ControlEvent};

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
    fn startup(&self) -> Vec<Command> {
        vec![Command::Data2gOn, Command::ChatOn, Command::Abort]
    }
    fn encode(&self, cmd: &Command) -> Option<String> {
        use Command::*;
        matches!(cmd, Data2gOn | ChatOn | MyCall(_) | Listen(_) | Bw(_) | Connect { .. } | Disconnect | Abort)
            .then(|| cmd.wire())
    }
    fn event(&self, line: &str) -> ControlEvent {
        if line.starts_with("DISCONNECTED ") {
            ControlEvent::Disconnected
        } else {
            parse_event(line)
        }
    }
}
