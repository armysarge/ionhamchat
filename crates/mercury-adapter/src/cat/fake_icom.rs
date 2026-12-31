//! A stand-in IC-7300 on a pretend serial port: it streams its scope data at
//! the pace of a 115200 line while it is tuned and keyed, and answers each
//! command between two pieces, as the radio does.

use super::codec::{decode_freq, encode_freq, FreqCoding};
use super::scope::fake::pieces as sweep;
use serialport::{SerialPort, TTYPort};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The radio's settings and what was done to it.
#[derive(Debug, Clone)]
pub struct Icom {
    /// Its CI-V address, and the pieces and points of a picture.
    pub addr: u8,
    pub pieces: u8,
    pub points: usize,
    pub freq: u64,
    pub keyed: bool,
    /// Its scope screen, whether it sends the data, its mode (0: Center) and width.
    pub scope_on: bool,
    pub sending: bool,
    pub mode: u8,
    pub span_hz: u32,
    /// Refuse to send scope data (linked to REMOTE, or not at 115200).
    pub refuses: bool,
    /// Agree to send it, and send nothing.
    pub empty: bool,
    /// Answer nothing while it sends scope data.
    pub deaf_while_sending: bool,
    /// Lose this many commands to come, as if they had not arrived.
    pub lose: u8,
    /// Every change of `keyed`, and every command as it came.
    pub keyings: Vec<(Instant, bool)>,
    pub heard: Vec<Vec<u8>>,
}

impl Default for Icom {
    fn default() -> Icom {
        Icom {
            addr: 0x94,
            pieces: 11,
            points: 475,
            freq: 14_105_000,
            keyed: false,
            scope_on: false,
            sending: false,
            mode: 1,
            span_hz: 100_000,
            refuses: false,
            empty: false,
            deaf_while_sending: false,
            lose: 0,
            keyings: vec![],
            heard: vec![],
        }
    }
}

/// One piece takes this long at 115200 baud (61 bytes).
const PIECE_TIME: Duration = Duration::from_micros(5_300);

/// Switch such a radio on. It is off once the app has closed the port and the
/// returned [`Power`] is dropped.
pub fn power_on(radio: Icom) -> io::Result<(String, Arc<Mutex<Icom>>, Power)> {
    let (mut line, app) = TTYPort::pair().map_err(io::Error::other)?;
    let path = app.name().ok_or_else(|| io::Error::other("the pretend port has no name"))?;
    for fd in [line.as_raw_fd(), app.as_raw_fd()] {
        // SAFETY: both descriptors are open here. Programs a test starts must
        // not keep the pretend port open.
        unsafe { libc_cloexec(fd) };
    }
    line.set_timeout(Duration::from_millis(1)).map_err(io::Error::other)?;
    let state = Arc::new(Mutex::new(radio));
    let on = Arc::new(());
    let (shared, alive) = (state.clone(), Arc::downgrade(&on));
    std::thread::spawn(move || {
        let mut pieces: Vec<Vec<u8>> = vec![];
        let mut rx = vec![];
        let mut buf = [0u8; 256];
        while alive.upgrade().is_some() {
            if let Ok(n) = line.read(&mut buf) {
                rx.extend_from_slice(&buf[..n]);
            }
            while let Some(end) = rx.iter().position(|b| *b == 0xFD) {
                let cmd: Vec<u8> = rx.drain(..=end).collect();
                let answer = shared.lock().unwrap().answer(&cmd);
                let _ = line.write_all(&answer);
            }
            let r = shared.lock().unwrap().clone();
            if !(r.sending && r.scope_on) || r.empty {
                pieces.clear();
                continue;
            }
            if pieces.is_empty() {
                let points: Vec<u8> =
                    (0..r.points).map(|i| if i.abs_diff(r.points / 2) < 8 { 120 } else { 20 }).collect();
                pieces = sweep(r.addr, r.pieces, r.freq + 1500, r.span_hz, &points);
                pieces.reverse();
            }
            if let Some(p) = pieces.pop() {
                let _ = line.write_all(&p);
                std::thread::sleep(PIECE_TIME);
            }
        }
    });
    Ok((path, state, Power { _on: on, _app: app }))
}

/// The pretend radio's power switch, and its end of the cable.
pub struct Power {
    _on: Arc<()>,
    _app: TTYPort,
}

/// Close `fd` in every program this one starts.
unsafe fn libc_cloexec(fd: i32) {
    #[cfg(target_os = "linux")]
    libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
    #[cfg(not(target_os = "linux"))]
    let _ = fd;
}

impl Icom {
    fn answer(&mut self, cmd: &[u8]) -> Vec<u8> {
        if self.lose > 0 {
            self.lose -= 1;
            return vec![];
        }
        self.heard.push(cmd.to_vec());
        let Some(body) = cmd.strip_prefix(&[0xFE, 0xFE, self.addr, 0xE0]).and_then(|c| c.strip_suffix(&[0xFD])) else {
            return vec![];
        };
        let deaf = self.deaf_while_sending && self.sending;
        let digits = |hex: String| super::codec::hex_to_bytes(&hex).unwrap_or_default();
        let bcd = |hz: u64| digits(encode_freq(FreqCoding::Bcd, hz, 1, 10).unwrap_or_default());
        let number = |b: &[u8]| decode_freq(FreqCoding::Bcd, &super::codec::bytes_to_hex(b), 1).unwrap_or_default();
        let (yes, no) = (vec![0xFB], vec![0xFA]);
        let said = match body {
            [0x03] => [&[0x03][..], &bcd(self.freq)].concat(),
            [0x05, hz @ ..] => {
                self.freq = number(hz);
                yes
            }
            [0x26, ..] => yes,
            [0x1C, 0x00, on] => {
                self.keyed = *on == 1;
                self.keyings.push((Instant::now(), self.keyed));
                yes
            }
            [0x27, 0x10] => vec![0x27, 0x10, self.scope_on.into()],
            [0x27, 0x10, on] => {
                self.scope_on = *on == 1;
                yes
            }
            [0x27, 0x11, 1] if self.refuses => no,
            [0x27, 0x11, on] => {
                self.sending = *on == 1;
                yes
            }
            [0x27, 0x14, 0] => vec![0x27, 0x14, 0, self.mode],
            [0x27, 0x14, 0, mode] => {
                self.mode = *mode;
                yes
            }
            [0x27, 0x15, 0] => [&[0x27, 0x15, 0][..], &bcd(self.span_hz.into())].concat(),
            [0x27, 0x15, 0, hz @ ..] if self.mode == 0 => {
                self.span_hz = number(hz) as u32;
                yes
            }
            _ => no,
        };
        if deaf {
            return vec![];
        }
        // The echo, as on a radio with USB Echo Back on, then the answer.
        [cmd, &[0xFE, 0xFE, 0xE0, self.addr], &said, &[0xFD]].concat()
    }
}
