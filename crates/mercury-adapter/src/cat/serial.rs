//! The radio's serial line (M5 Task 11e) as a [`Port`].

use super::server::{Port, Reply};
use serialport::{ClearBuffer, SerialPort};
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

/// How long to wait for a reply, and for the rest of one once it has begun.
const REPLY_WAIT: Duration = Duration::from_millis(600);
const IDLE_GAP: Duration = Duration::from_millis(40);
/// How long a CI-V radio gets to acknowledge a command. One that says nothing
/// must not hold up keying or unkeying for longer.
const ACK_WAIT: Duration = Duration::from_millis(100);
/// At most this many reads to empty what is left of an earlier reply.
const DRAIN_READS: usize = 8;

pub struct SerialRadio {
    port: Box<dyn SerialPort>,
}

impl SerialRadio {
    /// Open `path` (`COM3`, `/dev/ttyUSB0`) at `baud`, 8N1 with no flow control.
    pub fn open(path: &str, baud: u32) -> io::Result<SerialRadio> {
        let port = serialport::new(path, baud)
            .timeout(Duration::from_millis(20))
            .open()
            .map_err(|e| io::Error::other(format!("{path}: {e}")))?;
        Ok(SerialRadio { port })
    }
}

impl SerialRadio {
    /// Wait until a CI-V radio has answered `cmd`, whatever it says. Its
    /// answer and the next command share one line on many radios, and a slow
    /// one (the Xiegu G90) misses a command sent while it is still answering:
    /// the PTT, which follows the data mode at once.
    fn await_ack(&mut self, cmd: &[u8]) {
        let mut got = Vec::new();
        let mut buf = [0u8; 64];
        let start = Instant::now();
        while start.elapsed() < ACK_WAIT && !civ_answered(&got, cmd) {
            match self.port.read(&mut buf) {
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                // The command has gone out; a real fault shows at the next one.
                Err(_) => return,
            }
        }
    }
}

/// An Icom CI-V frame (Icom and Xiegu radios).
fn is_civ(cmd: &[u8]) -> bool {
    cmd.starts_with(&[0xFE, 0xFE]) && cmd.ends_with(&[0xFD])
}

/// Whether `got` holds a whole frame that is not the echo of `cmd`.
fn civ_answered(got: &[u8], cmd: &[u8]) -> bool {
    got.split_inclusive(|b| *b == 0xFD).any(|f| f.ends_with(&[0xFD]) && !f.ends_with(cmd))
}

impl Port for SerialRadio {
    fn transact(&mut self, cmd: &[u8], reply: Reply) -> io::Result<Vec<u8>> {
        self.port.clear(ClearBuffer::Input).map_err(io::Error::other)?;
        // The IC-7300's USB driver keeps bytes the clear should have dropped (a
        // late `FB FD`), so read away whatever is still waiting.
        let port = &mut self.port;
        let pending = port.bytes_to_read().map_err(io::Error::other)?;
        if pending > 0 {
            drain(pending, |buf| {
                let n = port.read(buf)?;
                Ok((n, port.bytes_to_read().map_err(io::Error::other)?))
            })?;
        }
        self.port.write_all(cmd)?;
        self.port.flush()?;
        let want = match reply {
            Reply::None => {
                if is_civ(cmd) {
                    self.await_ack(cmd);
                }
                return Ok(vec![]);
            }
            Reply::Bytes(n) => n,
        };
        let mut got = Vec::new();
        let mut buf = [0u8; 64];
        let start = Instant::now();
        let mut last = Instant::now();
        loop {
            match self.port.read(&mut buf) {
                Ok(n) if n > 0 => {
                    got.extend_from_slice(&buf[..n]);
                    last = Instant::now();
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) => return Err(e),
            }
            // Enough, and quiet: the echo (if any) and the reply are both in.
            if got.len() >= want && last.elapsed() >= IDLE_GAP {
                return Ok(got);
            }
            if start.elapsed() >= REPLY_WAIT {
                return if got.len() >= want {
                    Ok(got)
                } else {
                    Err(io::Error::new(io::ErrorKind::TimedOut, "the radio did not answer"))
                };
            }
        }
    }
}

/// Read and drop `pending` bytes, and any that arrive meanwhile, in at most
/// [`DRAIN_READS`] reads. `read` returns the bytes it read and how many are
/// still waiting. A timeout ends it quietly: nothing is left to read.
fn drain(mut pending: u32, mut read: impl FnMut(&mut [u8]) -> io::Result<(usize, u32)>) -> io::Result<()> {
    let mut buf = [0u8; 64];
    for _ in 0..DRAIN_READS {
        if pending == 0 {
            break;
        }
        match read(&mut buf) {
            Ok((0, _)) => break,
            Ok((_, still)) => pending = still,
            Err(e) if e.kind() == io::ErrorKind::TimedOut => break,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn an_echo_is_not_the_radios_answer() {
        let cmd = [0xFE, 0xFE, 0xA4, 0xE0, 0x1C, 0x00, 0x01, 0xFD];
        let ack = [0xFE, 0xFE, 0xE0, 0xA4, 0xFB, 0xFD];
        assert!(is_civ(&cmd) && !is_civ(b"TX;"));
        assert!(!civ_answered(&[], &cmd));
        assert!(!civ_answered(&cmd, &cmd));
        assert!(!civ_answered(&[&cmd[..], &ack[..5]].concat(), &cmd), "not whole yet");
        assert!(civ_answered(&[&cmd[..], &ack[..]].concat(), &cmd));
        assert!(civ_answered(&ack, &cmd), "a radio that does not echo");
    }

    /// A radio that loses what is sent to it while it is busy answering, as
    /// on one shared line: every command of a key-up must still reach it.
    #[cfg(unix)]
    #[test]
    fn a_slow_radio_gets_the_ptt_after_the_data_mode() {
        use crate::cat::{file::builtin, server::Engine};
        use serialport::TTYPort;
        use std::sync::{Arc, Mutex};
        let (mut radio_end, app_end) = TTYPort::pair().unwrap();
        radio_end.set_timeout(Duration::from_millis(5)).unwrap();
        let heard = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let log = heard.clone();
        std::thread::spawn(move || {
            let mut frame = vec![];
            let mut b = [0u8; 1];
            loop {
                match radio_end.read(&mut b) {
                    Ok(1) => frame.push(b[0]),
                    Err(e) if e.kind() == io::ErrorKind::TimedOut => continue,
                    _ => return,
                }
                if b[0] == 0xFD {
                    log.lock().unwrap().push(std::mem::take(&mut frame));
                    std::thread::sleep(Duration::from_millis(10));
                    let _ = radio_end.clear(ClearBuffer::Input);
                    let _ = radio_end.write_all(&[0xFE, 0xFE, 0xE0, 0xA4, 0xFB, 0xFD]);
                }
            }
        });
        let g90 = builtin().into_iter().find(|r| r.name == "Xiegu G90").unwrap();
        let want = [g90.modes["PKTUSB"].clone(), g90.ptt_on.clone()].concat();
        let mut engine = Engine::new(g90, Box::new(SerialRadio { port: Box::new(app_end) }));
        heard.lock().unwrap().clear();
        engine.set_ptt(true).unwrap();
        assert_eq!(*heard.lock().unwrap(), want);
    }

    #[test]
    fn a_leftover_reply_tail_is_read_away() {
        let left = Cell::new(2usize); // the IC-7300's stray FB FD
        let reads = Cell::new(0);
        drain(2, |buf| {
            reads.set(reads.get() + 1);
            let n = left.get().min(buf.len());
            left.set(left.get() - n);
            Ok((n, left.get() as u32))
        })
        .unwrap();
        assert_eq!(left.get(), 0);
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn a_line_that_keeps_talking_is_not_drained_forever() {
        let reads = Cell::new(0);
        drain(64, |buf| {
            reads.set(reads.get() + 1);
            Ok((buf.len(), 64))
        })
        .unwrap();
        assert_eq!(reads.get(), DRAIN_READS);
    }

    #[test]
    fn a_timeout_while_draining_is_not_an_error() {
        assert!(drain(5, |_| Err(io::Error::new(io::ErrorKind::TimedOut, "t"))).is_ok());
    }

    #[test]
    fn nothing_waiting_reads_nothing() {
        let reads = Cell::new(0);
        drain(0, |_| {
            reads.set(reads.get() + 1);
            Ok((0, 0))
        })
        .unwrap();
        assert_eq!(reads.get(), 0);
    }
}
