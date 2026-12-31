//! The Settings link test (M3b): one short-lived connection to a rigctld,
//! separate from the running client, that only reads (`\dump_caps`, `f`,
//! `m`, `t`) and says, step by step, what worked.

use super::proto::{block_complete, caps_vfo_mode, parse_reply, RigProtoError, RigReply, RigRequest};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// One step's outcome: `ok` is `None` when the step was skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeStep {
    pub name: &'static str,
    pub ok: Option<bool>,
    pub detail: String,
}

/// What `t` answers when rigctld has no way to read PTT.
pub const RPRT_PTT_UNREADABLE: i32 = -11;
/// What `m` answers when the mode cannot be read (Hamlib's RIG_ENAVAIL).
const RPRT_MODE_UNREADABLE: i32 = -11;

/// How often the frequency is asked for before the radio counts as silent, and
/// the wait in between. A radio may miss a command, above all just after its
/// port was opened.
const FREQ_TRIES: u32 = 3;
const FREQ_AGAIN: Duration = Duration::from_millis(300);

/// Whether `e` says that the radio itself was silent (Hamlib's timeout and I/O error).
fn radio_silent(e: &str) -> bool {
    matches!(e, "RPRT -5" | "RPRT -6")
}

/// What an error to `f` means, for the operator: the radio is reached through
/// the serial port, so it is nearly always one of its settings.
fn explain_no_reading(e: &str) -> Option<String> {
    let code: i32 = e.strip_prefix("RPRT ")?.parse().ok()?;
    let what = match code {
        -5 | -6 => "the radio did not answer",
        -7 => "Hamlib could not read from the radio",
        -8 | -9 => "the radio's answer could not be used",
        _ => return None,
    };
    Some(format!("{what} ({e}): check that it is on, the serial port, the speed and the chosen radio"))
}

fn step(name: &'static str, ok: Option<bool>, detail: impl Into<String>) -> ProbeStep {
    ProbeStep { name, ok, detail: detail.into() }
}

async fn ask(
    sock: &mut TcpStream,
    req: &RigRequest,
    timeout: Duration,
    vfo_mode: &mut bool,
) -> Result<RigReply, String> {
    let io = async {
        sock.write_all(req.wire_for_vfo_mode(*vfo_mode).as_bytes())
            .await
            .map_err(|e| format!("could not send: {e}"))?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = sock.read(&mut chunk).await.map_err(|e| format!("could not read: {e}"))?;
            if n == 0 {
                return Err("rigctld closed the connection".to_string());
            }
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf);
            if block_complete(&text) {
                let reply = parse_reply(req, &text).map_err(|e| match e {
                    RigProtoError::Rprt(n) => format!("RPRT {n}"),
                    other => format!("{other:?}"),
                })?;
                if matches!(reply, RigReply::Caps(_)) {
                    *vfo_mode = caps_vfo_mode(&text);
                }
                return Ok(reply);
            }
        }
    };
    tokio::time::timeout(timeout, io).await.unwrap_or_else(|_| Err(format!("no answer within {} s", timeout.as_secs())))
}

/// Connect to `addr` and read the rig's capabilities, frequency, mode and
/// PTT, each within `timeout`. A step after a failed connection, or after a
/// read that left the connection unusable, is skipped.
pub async fn probe(addr: &str, timeout: Duration) -> Vec<ProbeStep> {
    let mut steps = Vec::new();
    let names = ["caps", "frequency", "mode", "ptt"];
    let mut sock = match tokio::time::timeout(timeout, TcpStream::connect(addr)).await {
        Ok(Ok(s)) => {
            steps.push(step("connect", Some(true), format!("connected to {addr}")));
            s
        }
        Ok(Err(e)) => {
            steps.push(step("connect", Some(false), format!("could not connect to {addr}: {e}")));
            steps.extend(names.iter().map(|n| step(n, None, "skipped: not connected")));
            return steps;
        }
        Err(_) => {
            steps.push(step("connect", Some(false), format!("no answer from {addr} within {} s", timeout.as_secs())));
            steps.extend(names.iter().map(|n| step(n, None, "skipped: not connected")));
            return steps;
        }
    };
    let reqs = [RigRequest::DumpCaps, RigRequest::GetFreq, RigRequest::GetMode, RigRequest::GetPtt];
    let mut usable = true;
    let mut vfo_mode = false;
    let mut mode_unreadable = false;
    for (name, req) in names.into_iter().zip(reqs) {
        if !usable {
            steps.push(step(name, None, "skipped: the connection stopped answering"));
            continue;
        }
        let mut answer = ask(&mut sock, &req, timeout, &mut vfo_mode).await;
        for _ in 1..FREQ_TRIES {
            if name != "frequency" || !answer.as_ref().is_err_and(|e| radio_silent(e)) {
                break;
            }
            tokio::time::sleep(FREQ_AGAIN).await;
            answer = ask(&mut sock, &req, timeout, &mut vfo_mode).await;
        }
        let s = match answer {
            Ok(RigReply::Caps(c)) => {
                mode_unreadable = !c.can_get_mode;
                step(name, Some(true), format!("{} ({} modes)", c.model, c.modes.len()))
            }
            Ok(RigReply::Freq(hz)) => step(name, Some(true), format!("{:.6} MHz", hz as f64 / 1e6)),
            Ok(RigReply::Mode { mode, passband_hz }) => step(name, Some(true), format!("{mode}, {passband_hz} Hz")),
            Ok(RigReply::Ptt(on)) => step(name, Some(true), if on { "transmitting" } else { "receiving" }),
            Ok(other) => step(name, Some(false), format!("unexpected answer {other:?}")),
            Err(e) if name == "ptt" && e == format!("RPRT {RPRT_PTT_UNREADABLE}") => step(
                name,
                Some(false),
                "rigctld cannot read PTT: start it with -P RIG (or your rig's PTT type), or IonHamChat cannot check transmissions",
            ),
            // Built-in radio control knows only a mode it has set itself, and
            // says in its caps that it cannot read one: nothing is wrong.
            Err(e) if name == "mode" && mode_unreadable && e == format!("RPRT {RPRT_MODE_UNREADABLE}") => {
                step(name, None, "not checked: this radio control cannot read the mode from the radio")
            }
            Err(e) => {
                usable = e.starts_with("RPRT");
                let detail = (name == "frequency").then(|| explain_no_reading(&e)).flatten().unwrap_or(e);
                step(name, Some(false), detail)
            }
        };
        steps.push(s);
    }
    steps
}
