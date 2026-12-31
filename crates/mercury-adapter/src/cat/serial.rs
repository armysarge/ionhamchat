//! The radio's serial line (M5 Task 11e) as a [`Port`].

use super::server::{Port, Pumped, Reply};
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

/// Where each line for the CAT log goes.
pub type WireLog = Box<dyn Fn(String) + Send>;

/// What went over the line, for the CAT log. The frequency is read all the
/// time: a read is written down only when the radio starts or stops
/// answering it.
#[derive(Default)]
struct Wire {
    log: Option<WireLog>,
    /// Reads, and whether each was answered the last time.
    reads: Vec<(Vec<u8>, bool)>,
}

impl Wire {
    fn note(&mut self, cmd: &[u8], reply: Reply, heard: &[u8], done: &io::Result<Vec<u8>>) {
        let Some(log) = &self.log else { return };
        if reply != Reply::None {
            match self.reads.iter_mut().find(|(c, _)| c == cmd) {
                Some((_, ok)) if *ok == done.is_ok() => return,
                Some((_, ok)) => *ok = done.is_ok(),
                None => self.reads.push((cmd.to_vec(), done.is_ok())),
            }
        }
        let sent = shown(cmd);
        log(match done {
            Err(e) if e.kind() != io::ErrorKind::TimedOut => format!("sent {sent}: {e}"),
            // Many radios say nothing to a command that is not CI-V.
            Ok(_) if heard.is_empty() && !is_civ(cmd) => format!("sent {sent}"),
            _ if heard.is_empty() => format!("sent {sent}, no answer"),
            _ if heard == cmd => format!("sent {sent}, only its echo came back: no answer from the radio"),
            Err(_) => format!("sent {sent}, answer {} is not complete", shown(heard)),
            Ok(_) => format!("sent {sent}, answer {}", shown(heard)),
        });
    }
}

/// Bytes as the CAT log shows them: text as it is, anything else in hex.
fn shown(bytes: &[u8]) -> String {
    if bytes.iter().all(|b| (0x20..0x7F).contains(b)) {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
}

/// The wait between attempts to open a port that has gone.
const REOPEN_EVERY: Duration = Duration::from_secs(1);

/// The radio's port. One that is lost while in use (the cable pulled out, the
/// radio switched off) is opened again at a later command, once it is back.
pub struct SerialRadio {
    path: String,
    baud: u32,
    port: Option<Box<dyn SerialPort>>,
    /// Sent first to a port that was opened again.
    on_reopen: Vec<Vec<u8>>,
    /// Why the port is closed, and when it was last tried.
    lost: Option<(String, Instant)>,
    /// While the radio streams its scope data: what has been read of it.
    stream: Option<Stream>,
    wire: Wire,
}

/// The line while an Icom radio streams scope data on it. It is never quiet
/// then, so nothing is cleared or waited out: every frame is read, and goes
/// to where it belongs.
#[derive(Default)]
struct Stream {
    /// Read, and not yet a whole frame.
    rx: Vec<u8>,
    /// Scope frames not yet asked for.
    scope: Vec<Vec<u8>>,
    /// Commands in a row that got no answer.
    unanswered: u8,
}

/// The longest frame that is believed; anything longer is noise.
const MAX_FRAME: usize = 512;
/// The most scope frames kept for the next [`Port::pump`].
const MAX_KEPT: usize = 64;

impl Stream {
    /// Take what was read. The frames that answer a command of ours come
    /// back; scope data is kept, and echoes and news for others are dropped.
    fn sort(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut answers = vec![];
        for b in bytes {
            self.rx.push(*b);
            // The start of a frame, wherever it comes: the end of the last one was lost.
            if self.rx.len() > 2 && self.rx.ends_with(&[0xFE, 0xFE]) {
                self.rx = vec![0xFE, 0xFE];
            }
            if *b != 0xFD {
                if self.rx.len() > MAX_FRAME {
                    self.rx.clear();
                }
                continue;
            }
            let f = std::mem::take(&mut self.rx);
            if !f.starts_with(&[0xFE, 0xFE, super::scope::CONTROLLER]) || f.len() < 6 {
                continue;
            }
            if f[4..].starts_with(&[0x27, 0x00]) {
                if self.scope.len() < MAX_KEPT {
                    self.scope.push(f);
                }
            } else {
                answers.push(f);
            }
        }
        answers
    }
}

/// Whether `f` answers `cmd`: a plain yes or no, or the value it asked for.
fn answers(f: &[u8], cmd: &[u8]) -> bool {
    let plain = matches!(f[4..], [0xFB | 0xFA, 0xFD]);
    // `27 14` and `27 15` differ only in their second byte.
    let known = if cmd.get(4) == Some(&0x27) { 2 } else { 1 };
    f.get(3) == cmd.get(2) && (plain || f.get(4..4 + known) == cmd.get(4..4 + known))
}

impl SerialRadio {
    /// Open `path` (`COM3`, `/dev/ttyUSB0`) at `baud`, 8N1 with no flow control.
    pub fn open(path: &str, baud: u32) -> io::Result<SerialRadio> {
        let port = Some(open(path, baud)?);
        Ok(SerialRadio {
            path: path.into(),
            baud,
            port,
            on_reopen: vec![],
            lost: None,
            stream: None,
            wire: Wire::default(),
        })
    }

    /// What a radio whose port was lost gets first when it is back: its start
    /// commands and its stop command, as it may have been left transmitting.
    pub fn on_reopen(mut self, commands: Vec<Vec<u8>>) -> SerialRadio {
        self.on_reopen = commands;
        self
    }

    /// Have what is sent and what comes back written to the CAT log.
    pub fn logged(mut self, log: WireLog) -> SerialRadio {
        self.wire.log = Some(log);
        self
    }

    fn reopen(&mut self) -> io::Result<()> {
        if let Some((why, at)) = &self.lost {
            if at.elapsed() < REOPEN_EVERY {
                return Err(io::Error::other(why.clone()));
            }
        }
        match open(&self.path, self.baud) {
            Ok(p) => self.port = Some(p),
            Err(e) => {
                self.lost = Some((e.to_string(), Instant::now()));
                return Err(e);
            }
        }
        for c in self.on_reopen.clone() {
            if let Err(e) = self.converse(&c, Reply::None) {
                self.port = None;
                self.lost = Some((format!("{}: {e}", self.path), Instant::now()));
                return Err(e);
            }
        }
        self.lost = None;
        Ok(())
    }

    /// Wait until a CI-V radio has answered `cmd`, whatever it says. Its
    /// answer and the next command share one line on many radios, and a slow
    /// one (the Xiegu G90) misses a command sent while it is still answering:
    /// the PTT, which follows the data mode at once.
    fn await_ack(port: &mut dyn SerialPort, cmd: &[u8], got: &mut Vec<u8>) {
        let mut buf = [0u8; 64];
        let start = Instant::now();
        while start.elapsed() < ACK_WAIT && !civ_answered(got, cmd) {
            match port.read(&mut buf) {
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                // The command has gone out; a real fault shows at the next one.
                Err(_) => return,
            }
        }
    }
}

fn open(path: &str, baud: u32) -> io::Result<Box<dyn SerialPort>> {
    serialport::new(path, baud)
        .timeout(Duration::from_millis(20))
        .open()
        .map_err(|e| io::Error::other(format!("{path}: {e}")))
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
        let done = match self.port {
            Some(_) => self.converse(cmd, reply),
            None => self.reopen().and_then(|()| self.converse(cmd, reply)),
        };
        if let Err(e) = &done {
            self.failed(e);
        }
        done
    }

    fn stream(&mut self, on: bool) {
        self.stream = on.then(Stream::default);
    }

    fn pump(&mut self) -> io::Result<Pumped> {
        let (Some(port), Some(stream)) = (self.port.as_mut(), self.stream.as_mut()) else {
            return Err(io::Error::other("the radio's port is closed"));
        };
        if let Err(e) = read_waiting(port.as_mut(), stream) {
            self.failed(&e);
            return Err(e);
        }
        Ok(Pumped { frames: std::mem::take(&mut stream.scope), unanswered: stream.unanswered })
    }
}

/// Sort what has already arrived, without waiting for more.
fn read_waiting(port: &mut dyn SerialPort, stream: &mut Stream) -> io::Result<()> {
    let mut buf = [0u8; 1024];
    for _ in 0..DRAIN_READS {
        if port.bytes_to_read().map_err(io::Error::other)? == 0 {
            break;
        }
        match port.read(&mut buf) {
            // An answer nobody waits for any more is dropped here.
            Ok(n) => drop(stream.sort(&buf[..n])),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => break,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

impl SerialRadio {
    /// A radio that says nothing is still connected. After any other error the
    /// port is dead for good, even once it is plugged in again.
    fn failed(&mut self, e: &io::Error) {
        if e.kind() != io::ErrorKind::TimedOut && self.port.take().is_some() {
            self.lost = Some((format!("{}: {e}", self.path), Instant::now()));
        }
    }

    fn converse(&mut self, cmd: &[u8], reply: Reply) -> io::Result<Vec<u8>> {
        let mut heard = Vec::new();
        let done = match (self.port.as_mut(), self.stream.as_mut()) {
            (Some(port), Some(stream)) if is_civ(cmd) => {
                Self::exchange_in_stream(port.as_mut(), stream, cmd, reply, &mut heard)
            }
            _ => self.exchange(cmd, reply, &mut heard),
        };
        self.wire.note(cmd, reply, &heard, &done);
        done
    }

    /// Send `cmd` and wait for its own answer, while scope data keeps coming.
    fn exchange_in_stream(
        port: &mut dyn SerialPort,
        stream: &mut Stream,
        cmd: &[u8],
        reply: Reply,
        heard: &mut Vec<u8>,
    ) -> io::Result<Vec<u8>> {
        read_waiting(port, stream)?;
        let wait = if reply == Reply::None { ACK_WAIT } else { REPLY_WAIT };
        // A command that sets something is sent once more if nothing answers
        // it: a stop command must not be lost among the data.
        let tries = if reply == Reply::None { 2 } else { 1 };
        let mut buf = [0u8; 256];
        for _ in 0..tries {
            port.write_all(cmd)?;
            port.flush()?;
            let start = Instant::now();
            while start.elapsed() < wait {
                let n = match port.read(&mut buf) {
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::TimedOut => 0,
                    Err(e) => return Err(e),
                };
                if let Some(f) = stream.sort(&buf[..n]).into_iter().find(|f| answers(f, cmd)) {
                    stream.unanswered = 0;
                    heard.clone_from(&f);
                    return Ok(if reply == Reply::None { vec![] } else { f });
                }
            }
        }
        stream.unanswered = stream.unanswered.saturating_add(1);
        match reply {
            // As without the stream: the command went out, whatever became of its answer.
            Reply::None => Ok(vec![]),
            Reply::Bytes(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "the radio did not answer")),
        }
    }

    fn exchange(&mut self, cmd: &[u8], reply: Reply, got: &mut Vec<u8>) -> io::Result<Vec<u8>> {
        let port = self.port.as_mut().ok_or_else(|| io::Error::other("the radio's port is closed"))?;
        port.clear(ClearBuffer::Input).map_err(io::Error::other)?;
        // The IC-7300's USB driver keeps bytes the clear should have dropped (a
        // late `FB FD`), so read away whatever is still waiting.
        let pending = port.bytes_to_read().map_err(io::Error::other)?;
        if pending > 0 {
            drain(pending, |buf| {
                let n = port.read(buf)?;
                Ok((n, port.bytes_to_read().map_err(io::Error::other)?))
            })?;
        }
        port.write_all(cmd)?;
        port.flush()?;
        let want = match reply {
            Reply::None => {
                if is_civ(cmd) {
                    Self::await_ack(port.as_mut(), cmd, got);
                }
                return Ok(vec![]);
            }
            Reply::Bytes(n) => n,
        };
        let mut buf = [0u8; 64];
        let start = Instant::now();
        let mut last = Instant::now();
        loop {
            match port.read(&mut buf) {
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
                return Ok(got.clone());
            }
            if start.elapsed() >= REPLY_WAIT {
                return if got.len() >= want {
                    Ok(got.clone())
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

    #[cfg(unix)]
    fn over(port: serialport::TTYPort) -> SerialRadio {
        SerialRadio {
            path: "test".into(),
            baud: 19200,
            port: Some(Box::new(port)),
            on_reopen: vec![],
            lost: None,
            stream: None,
            wire: Wire::default(),
        }
    }

    /// The CAT log tells a silent radio from one that refuses a command and
    /// from a cable that only echoes, and is not filled by the frequency reads.
    #[cfg(unix)]
    #[test]
    fn the_log_shows_what_was_sent_and_what_came_back() {
        use serialport::TTYPort;
        use std::sync::{Arc, Mutex};
        let (mut radio, app) = TTYPort::pair().unwrap();
        let lines = Arc::new(Mutex::new(vec![]));
        let to = lines.clone();
        let mut port = over(app).logged(Box::new(move |l| to.lock().unwrap().push(l)));
        let read = [0xFE, 0xFE, 0xA4, 0xE0, 0x03, 0xFD];
        let freq = [0xFE, 0xFE, 0xE0, 0xA4, 0x03, 0x00, 0x60, 0x04, 0x07, 0x00, 0xFD];
        let answered = |port: &mut SerialRadio, radio: &mut TTYPort, cmd: &[u8], reply, answer: &[u8]| {
            std::thread::scope(|s| {
                s.spawn(|| {
                    std::thread::sleep(Duration::from_millis(30));
                    radio.write_all(answer).unwrap();
                });
                port.transact(cmd, reply)
            })
        };
        for _ in 0..2 {
            assert!(port.transact(&read, Reply::Bytes(11)).is_err());
        }
        for _ in 0..2 {
            assert_eq!(answered(&mut port, &mut radio, &read, Reply::Bytes(11), &freq).unwrap(), freq);
        }
        assert!(answered(&mut port, &mut radio, &read, Reply::Bytes(11), &read).is_err());
        let ptt = [0xFE, 0xFE, 0xA4, 0xE0, 0x1C, 0x00, 0x01, 0xFD];
        let no = [0xFE, 0xFE, 0xE0, 0xA4, 0xFA, 0xFD];
        answered(&mut port, &mut radio, &ptt, Reply::None, &no).unwrap();
        port.transact(b"TX;", Reply::None).unwrap();
        assert_eq!(
            *lines.lock().unwrap(),
            [
                "sent FE FE A4 E0 03 FD, no answer",
                "sent FE FE A4 E0 03 FD, answer FE FE E0 A4 03 00 60 04 07 00 FD",
                "sent FE FE A4 E0 03 FD, only its echo came back: no answer from the radio",
                "sent FE FE A4 E0 1C 00 01 FD, answer FE FE E0 A4 FA FD",
                "sent TX;",
            ]
        );
    }

    /// The cable pulled out and put back: the same port works again without
    /// restarting anything, and the radio is told to stop transmitting first.
    #[cfg(unix)]
    #[test]
    fn a_port_that_comes_back_is_opened_again() {
        use serialport::TTYPort;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("radio");
        let plug = || {
            let _ = std::fs::remove_file(&path);
            let (mut radio, app) = TTYPort::pair().unwrap();
            radio.set_timeout(Duration::from_millis(500)).unwrap();
            std::os::unix::fs::symlink(app.name().unwrap(), &path).unwrap();
            // Kept open, but not locked: the radio's end reads as gone while
            // nobody has it.
            let app = std::fs::File::open(&path).unwrap();
            (radio, app)
        };
        let cable = plug();
        let mut port = SerialRadio::open(path.to_str().unwrap(), 19200).unwrap().on_reopen(vec![b"RX;".to_vec()]);
        port.transact(b"ID;", Reply::None).unwrap();
        drop(cable);
        std::fs::remove_file(&path).unwrap();
        assert!(port.transact(b"ID;", Reply::None).is_err());
        std::thread::sleep(REOPEN_EVERY + Duration::from_millis(50));
        let why = port.transact(b"ID;", Reply::None).unwrap_err().to_string();
        assert!(why.contains("radio"), "it names the port: {why}");
        let (mut radio, _app) = plug();
        std::thread::sleep(REOPEN_EVERY + Duration::from_millis(50));
        port.transact(b"TX;", Reply::None).unwrap();
        let mut got = [0u8; 6];
        radio.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"RX;TX;");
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
        let mut engine = Engine::new(g90, Box::new(over(app_end)));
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
