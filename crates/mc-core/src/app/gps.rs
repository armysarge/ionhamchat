//! The station's GPS receiver (Settings → GPS): what it is, and the task that
//! reads it. Off until the operator turns it on.
//!
//! Only the port the operator picked is ever opened. No port is tried to see
//! what is on it: opening the radio's can key the radio.

use crate::gps::{gpsd, nmea, Lines, Position, Said};
use serde::{Deserialize, Serialize};
use std::io::{self, Read};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use ts_rs::TS;

/// The setting holding [`GpsConfig`], as JSON.
pub const SETTING: &str = "gps.config";
/// The speeds a receiver may talk at.
pub const BAUDS: [u32; 6] = [4800, 9600, 19_200, 38_400, 57_600, 115_200];
/// How long a receiver may say nothing before the app says so.
const QUIET: Duration = Duration::from_secs(10);
/// The wait before it is tried again.
const AGAIN: Duration = Duration::from_secs(5);
const CONNECT_WAIT: Duration = Duration::from_secs(5);
/// One position a second is enough; receivers say each several times.
const FIX_EVERY: Duration = Duration::from_millis(900);
/// More than this without one good line is not a GPS (or not at this speed).
const NOISE: usize = 200;
/// Tells gpsd to send its reports.
const WATCH: &[u8] = b"?WATCH={\"enable\":true,\"json\":true};\n";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum GpsSource {
    /// A USB or serial receiver that sends NMEA text.
    Serial { port: String, baud: u32 },
    /// The GPS service of Linux.
    Gpsd { host: String, port: u16 },
    /// NMEA text over TCP, from a phone for one.
    Network { host: String, port: u16 },
}

/// As stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GpsConfig {
    pub on: bool,
    pub source: GpsSource,
    /// The characters of the locator: 4, 6 or 8.
    pub chars: u8,
    /// The USB device that was on the port when it was picked.
    pub usb: Option<String>,
}

impl Default for GpsConfig {
    fn default() -> Self {
        GpsConfig { on: false, source: GpsSource::Serial { port: String::new(), baud: 9600 }, chars: 6, usb: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum GpsState {
    Off,
    Opening,
    /// The receiver works, but does not know where it is (any more).
    Searching,
    Fix,
    Problem,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum GpsProblem {
    /// The port could not be opened.
    PortFailed,
    /// It is the radio's port, which is never opened.
    RadioPort,
    /// Another device than the one picked is on the port now.
    OtherDevice,
    /// Nothing answers at the address.
    NotReached,
    /// The receiver has gone (unplugged, or the program closed).
    Lost,
    /// Nothing comes from it.
    Silent,
    /// What comes is not a GPS's text: another device, or another speed.
    NotGps,
    /// gpsd has no receiver.
    NoReceiver,
}

/// Settings → GPS. The position is for the operator's own screens only; the
/// rest of the app uses the locator.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GpsView {
    pub on: bool,
    pub source: GpsSource,
    pub chars: u8,
    pub state: GpsState,
    pub problem: Option<GpsProblem>,
    /// The system's own words for it.
    pub detail: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// When it was there last.
    pub at_utc: Option<String>,
    /// The locator in use instead of the typed one; none until the first position.
    pub locator: Option<String>,
}

/// A position is never "not a number" ([`Position::new`]).
impl Eq for GpsView {}

/// From the reading task.
#[derive(Debug)]
pub enum GpsNews {
    Fix(Position),
    Searching,
    Problem(GpsProblem, Option<String>),
}

/// Two names of one serial port.
pub fn same_port(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if cfg!(windows) {
        let bare = |s: &str| s.trim_start_matches(r"\\.\").to_ascii_uppercase();
        return bare(a) == bare(b);
    }
    // `/dev/serial/by-id/...` is a link to `/dev/ttyUSB0`.
    let real = |s: &str| std::fs::canonicalize(s).unwrap_or_else(|_| Path::new(s).to_path_buf());
    real(a) == real(b)
}

/// The USB device on `port`, from the system's own records: nothing is opened.
pub fn usb_device(port: &str) -> Option<String> {
    let found = serialport::available_ports().ok()?.into_iter().find(|p| same_port(&p.port_name, port))?;
    match found.port_type {
        serialport::SerialPortType::UsbPort(u) => {
            Some(format!("{:04x}:{:04x}:{}", u.vid, u.pid, u.serial_number.unwrap_or_default()))
        }
        _ => None,
    }
}

/// Read `source` until the task is dropped, opening it again whenever it goes.
pub async fn read(source: GpsSource, usb: Option<String>, news: mpsc::Sender<GpsNews>) {
    loop {
        let (problem, detail) = match open(&source, usb.clone()).await {
            Ok(bytes) => listen(bytes, matches!(source, GpsSource::Gpsd { .. }), &news).await,
            Err(e) => e,
        };
        if news.send(GpsNews::Problem(problem, detail)).await.is_err() {
            return;
        }
        tokio::time::sleep(AGAIN).await;
    }
}

type Failed = (GpsProblem, Option<String>);

/// What the receiver sends, piece by piece. It ends when the receiver goes,
/// and dropping it closes the receiver.
async fn open(source: &GpsSource, usb: Option<String>) -> Result<mpsc::Receiver<Vec<u8>>, Failed> {
    let (tx, rx) = mpsc::channel(16);
    match source.clone() {
        GpsSource::Serial { port, baud } => {
            let (ready, opened) = oneshot::channel();
            // A thread of its own: opening and reading a serial port block.
            std::thread::spawn(move || {
                // Port names move from one device to another when cables are
                // changed, and the radio may have this one now.
                if usb.is_some() && usb_device(&port).is_some_and(|now| Some(now) != usb) {
                    let _ = ready.send(Err((GpsProblem::OtherDevice, None)));
                    return;
                }
                let mut line = open_serial(&port, baud);
                // Read a moment ago at other settings: that task still has it.
                for _ in 0..4 {
                    if line.is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                    line = open_serial(&port, baud);
                }
                match line {
                    Ok(line) => {
                        if ready.send(Ok(())).is_ok() {
                            read_serial(line, &tx);
                        }
                    }
                    Err(e) => {
                        let _ = ready.send(Err((GpsProblem::PortFailed, Some(e.to_string()))));
                    }
                }
            });
            opened.await.unwrap_or(Err((GpsProblem::PortFailed, None)))?;
        }
        GpsSource::Gpsd { host, port } => connect(&host, port, WATCH, tx).await?,
        GpsSource::Network { host, port } => connect(&host, port, b"", tx).await?,
    }
    Ok(rx)
}

fn open_serial(port: &str, baud: u32) -> serialport::Result<Box<dyn serialport::SerialPort>> {
    serialport::new(port, baud).timeout(Duration::from_millis(200)).open()
}

fn read_serial(mut line: Box<dyn serialport::SerialPort>, tx: &mpsc::Sender<Vec<u8>>) {
    let mut buf = [0u8; 512];
    while !tx.is_closed() {
        match line.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if tx.blocking_send(buf[..n].to_vec()).is_err() {
                    return;
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(_) => return,
        }
    }
}

async fn connect(host: &str, port: u16, hello: &[u8], tx: mpsc::Sender<Vec<u8>>) -> Result<(), Failed> {
    let not_reached = |e: String| (GpsProblem::NotReached, Some(e));
    let ip = super::logsend::local_address(host).ok_or((GpsProblem::NotReached, None))?;
    let mut stream = tokio::time::timeout(CONNECT_WAIT, tokio::net::TcpStream::connect((ip, port)))
        .await
        .map_err(|_| (GpsProblem::NotReached, None))?
        .map_err(|e| not_reached(e.to_string()))?;
    stream.write_all(hello).await.map_err(|e| not_reached(e.to_string()))?;
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        loop {
            let read = tokio::select! {
                r = stream.read(&mut buf) => r,
                () = tx.closed() => return,
            };
            match read {
                Ok(n @ 1..) if tx.send(buf[..n].to_vec()).await.is_ok() => {}
                _ => return,
            }
        }
    });
    Ok(())
}

/// Tell what the receiver says until it goes.
async fn listen(mut bytes: mpsc::Receiver<Vec<u8>>, from_gpsd: bool, news: &mpsc::Sender<GpsNews>) -> Failed {
    let mut lines = Lines::default();
    let opened = Instant::now();
    // When it last sent anything, a good line, and a position.
    let (mut heard, mut good, mut fixed) = (opened, None::<Instant>, None::<Instant>);
    let mut noise = 0;
    let mut no_receiver = false;
    // What was told last, with nothing told twice.
    let mut told: Option<Option<GpsProblem>> = None;
    loop {
        match tokio::time::timeout(Duration::from_secs(1), bytes.recv()).await {
            Ok(None) => return (GpsProblem::Lost, None),
            Ok(Some(piece)) => {
                heard = Instant::now();
                noise += piece.len();
                for line in lines.push(&piece) {
                    let Some(said) = (if from_gpsd { gpsd(&line) } else { nmea(&line) }) else { continue };
                    noise = 0;
                    good = Some(heard);
                    // Said once, among gpsd's other first lines.
                    if said != Said::Other {
                        no_receiver = said == Said::NoReceiver;
                    }
                    if let Said::Fix(p) = said {
                        if fixed.is_none_or(|t| t.elapsed() >= FIX_EVERY) {
                            fixed = Some(heard);
                            told = None;
                            if news.send(GpsNews::Fix(p)).await.is_err() {
                                return (GpsProblem::Lost, None);
                            }
                        }
                    }
                }
            }
            Err(_) => {}
        }
        let lately = |t: Option<Instant>| t.is_some_and(|t| t.elapsed() < QUIET);
        if lately(fixed) {
            continue;
        }
        // Nothing to say yet: it may still be starting.
        if !lately(good) && noise <= NOISE && heard.elapsed() < QUIET {
            continue;
        }
        let now = if no_receiver {
            Some(GpsProblem::NoReceiver)
        } else if noise > NOISE && !lately(good) {
            Some(GpsProblem::NotGps)
        } else if heard.elapsed() >= QUIET {
            Some(GpsProblem::Silent)
        } else {
            None
        };
        if told != Some(now) {
            told = Some(now);
            let say = now.map_or(GpsNews::Searching, |p| GpsNews::Problem(p, None));
            if news.send(say).await.is_err() {
                return (GpsProblem::Lost, None);
            }
        }
    }
}
