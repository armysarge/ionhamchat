use super::{ModemAdapter, ModemCapabilities};
use crate::Command;

pub(super) struct Mercury;
impl ModemAdapter for Mercury {
    fn name(&self) -> &'static str {
        "Mercury"
    }
    fn capabilities(&self) -> ModemCapabilities {
        ModemCapabilities {
            connected_chat: true,
            files: true,
            broadcast: true,
            tune: true,
            tune_level: true,
            telemetry: true,
            spectrum: true,
            encryption: true,
            native_encryption: true,
            busy_control: true,
        }
    }
    fn encode(&self, cmd: &Command) -> Option<String> {
        use Command::*;
        matches!(
            cmd,
            MyCall(_)
                | Listen(_)
                | Public(_)
                | Bw(_)
                | Connect { .. }
                | ConnectMfsk { .. }
                | Disconnect
                | Abort
                | CqFrame { .. }
                | CqFrameMfsk { .. }
                | Mode(_)
                | BusyDetect(_)
                | BusyThreshold(_)
                | BusyHysteresis(_)
                | BusyDebounce(_)
                | BusyHang(_)
                | Monitor(_)
                | Tune(_)
                | Encrypt(_)
        )
        .then(|| cmd.wire())
    }
    fn idle(&self, bw: crate::Bandwidth) -> Vec<Command> {
        vec![Command::Public(false), Command::Listen(false), Command::Bw(bw)]
    }
    fn optional_setup(&self, busy: bool) -> Vec<Command> {
        vec![Command::Mode(crate::kiss::BROADCAST_MODE), Command::Monitor(true), Command::BusyDetect(busy)]
    }
    fn broadcast_capacity(&self, listen_mode: Option<u8>) -> Option<usize> {
        listen_mode.and_then(crate::kiss::wrapped_capacity)
    }
    fn poll_buffer(&self) -> bool {
        true
    }
    fn wait_for_ptt(&self) -> bool {
        true
    }
    fn auto_reconnect(&self) -> bool {
        true
    }
}
