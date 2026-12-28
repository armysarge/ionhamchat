//! Finished contacts to logging programs (Settings → Logging): an ADIF record
//! or WSJT-X's messages over UDP, or a line at the end of an ADIF file. Off
//! until the operator adds a place. Only to this computer or a private
//! network, never the internet.
//!
//! UDP has no answer: "sent" means that the message left and that nothing said
//! the port was closed, not that the program saved the contact.

use super::export;
use super::logbook::Qso;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use ts_rs::TS;

/// The setting holding the places, as JSON.
pub const SETTING: &str = "log.targets";
/// The most places there can be.
pub const MAX_TARGETS: usize = 8;
/// How long a closed port gets to say so.
const REFUSAL_WAIT: Duration = Duration::from_millis(250);
/// This program's name in WSJT-X's messages.
const WSJTX_ID: &str = "IonHamChat";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum LogFormat {
    /// One ADIF record as the whole message.
    Adif,
    /// The messages WSJT-X sends when a contact is logged in it.
    Wsjtx,
}

/// Where contacts go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[ts(export)]
pub enum LogPlace {
    Program { format: LogFormat, host: String, port: u16 },
    File { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LogTarget {
    pub id: String,
    pub on: bool,
    pub place: LogPlace,
}

/// Why a contact did not reach a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum LogFailure {
    /// The computer answered that no program has the port open.
    NobodyListening,
    /// The message could not be sent at all.
    NotSent,
    /// The file could not be written.
    NotWritten,
    /// Held back: the contact has neither a band nor a frequency.
    NoBand,
}

/// What came of one contact at one place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LogSent {
    /// The place's id.
    pub target: String,
    /// `null`: sent.
    pub failure: Option<LogFailure>,
    /// The system's own words for the failure.
    pub detail: Option<String>,
    pub at_utc: String,
}

/// The stored list; anything unreadable is none.
pub fn sent_from(json: Option<&str>) -> Vec<LogSent> {
    json.and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
}

/// The stored list with `new` in place of the same place's last result.
pub fn with_sent(json: Option<&str>, new: LogSent) -> String {
    let mut all = sent_from(json);
    all.retain(|s| s.target != new.target);
    all.push(new);
    serde_json::to_string(&all).unwrap_or_default()
}

pub fn targets_from(json: Option<&str>) -> Vec<LogTarget> {
    json.and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default()
}

/// The address as typed, if contacts may go there: this computer, a private
/// network, or a multicast group that routers keep on the local network
/// (WSJT-X's usual one is 224.0.0.1).
pub fn local_address(host: &str) -> Option<IpAddr> {
    let host = host.trim();
    if host.eq_ignore_ascii_case("localhost") {
        return Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
    }
    let ip = host.parse::<IpAddr>().ok()?.to_canonical();
    let ok = match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || a == 239
                || (a, b, c) == (224, 0, 0)
                // Private network services such as Tailscale.
                || (a == 100 && b & 0xc0 == 64)
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    };
    ok.then_some(ip)
}

/// A whole path to an ADIF file: contacts are added to no other kind.
pub fn adif_path(path: &str) -> bool {
    let p = Path::new(path);
    p.is_absolute()
        && p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["adi", "adif"].contains(&&*e.to_lowercase()))
}

/// Big-endian fields as Qt's data stream writes them.
struct Message(Vec<u8>);

impl Message {
    fn new(kind: u32) -> Message {
        let mut m = Message(Vec::new());
        // The magic number, then schema 2: every reader of these takes it.
        m.u32(0xadbc_cbda).u32(2).u32(kind).text(WSJTX_ID);
        m
    }

    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }

    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend(v.to_be_bytes());
        self
    }

    fn text(&mut self, s: &str) -> &mut Self {
        self.u32(s.len() as u32);
        self.0.extend(s.as_bytes());
        self
    }

    fn opt(&mut self, s: Option<&str>) -> &mut Self {
        self.text(s.unwrap_or_default())
    }

    /// The Julian day, the milliseconds since midnight, and that it is UTC.
    fn time(&mut self, utc: &str) -> &mut Self {
        use chrono::{Datelike, Timelike};
        let t = chrono::DateTime::parse_from_rfc3339(utc).map(|t| t.to_utc()).unwrap_or_default();
        self.0.extend((i64::from(t.date_naive().num_days_from_ce()) + 1_721_425).to_be_bytes());
        self.u32(t.num_seconds_from_midnight() * 1000 + t.nanosecond() / 1_000_000);
        self.0.push(1);
        self
    }
}

fn heartbeat(version: &str) -> Vec<u8> {
    let mut m = Message::new(0);
    m.u32(3).text(version).text("");
    m.0
}

/// WSJT-X's "QSO logged". Only for a contact with a frequency: the message
/// has no other place for the band.
fn qso_logged(q: &Qso, mode: &str) -> Option<Vec<u8>> {
    let freq = q.freq.as_ref()?.value;
    let mut m = Message::new(5);
    m.time(q.end_utc.as_deref().unwrap_or(&q.start_utc))
        .text(&q.peer)
        .opt(q.grid.as_deref())
        .u64(freq)
        .text(mode)
        .opt(q.rst_sent.as_deref())
        .opt(q.rst_rcvd.as_deref())
        .opt(q.my_power.as_deref())
        .opt(q.notes.as_deref())
        .opt(q.name.as_deref())
        .time(&q.start_utc)
        .text("")
        .opt(q.my_call.as_deref())
        .opt(q.my_grid.as_deref())
        .text("")
        .text("")
        .text("");
    Some(m.0)
}

fn logged_adif(adif: &str) -> Vec<u8> {
    let mut m = Message::new(12);
    m.text(adif);
    m.0
}

/// What goes to a program for `q`, one datagram each.
pub fn datagrams(format: LogFormat, q: &Qso, version: &str, mode: &str) -> Vec<Vec<u8>> {
    match format {
        LogFormat::Adif => vec![export::adif_record(q, mode).into_bytes()],
        LogFormat::Wsjtx => [Some(heartbeat(version)), qso_logged(q, mode)]
            .into_iter()
            .flatten()
            .chain([logged_adif(&export::adif(std::slice::from_ref(q), version, mode))])
            .collect(),
    }
}

/// What a test sends: nothing that a logging program would log.
pub fn test_datagrams(format: LogFormat, version: &str) -> Vec<Vec<u8>> {
    match format {
        LogFormat::Adif => vec![export::adif_header(version).into_bytes()],
        LogFormat::Wsjtx => vec![heartbeat(version)],
    }
}

pub type Failed = (LogFailure, Option<String>);

async fn send_udp(host: &str, port: u16, datagrams: &[Vec<u8>]) -> Result<(), Failed> {
    let not_sent = |e: io::Error| match e.kind() {
        // Windows says "reset" for a port that is closed.
        io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset => (LogFailure::NobodyListening, None),
        _ => (LogFailure::NotSent, Some(e.to_string())),
    };
    let ip = local_address(host).ok_or((LogFailure::NotSent, None))?;
    let any: IpAddr = if ip.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
    let socket = UdpSocket::bind(SocketAddr::new(any, 0)).await.map_err(not_sent)?;
    // Connected, so that a closed port is reported to this socket.
    socket.connect(SocketAddr::new(ip, port)).await.map_err(not_sent)?;
    for d in datagrams {
        socket.send(d).await.map_err(not_sent)?;
    }
    if !ip.is_multicast() {
        // An answer (WSJT-X's readers may send one) is as good as silence.
        if let Ok(Err(e)) = tokio::time::timeout(REFUSAL_WAIT, socket.recv(&mut [0; 64])).await {
            // Too long for the buffer: it was an answer.
            if matches!(e.kind(), io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset) {
                return Err(not_sent(e));
            }
        }
    }
    Ok(())
}

/// Add `record` at the end of the file, which gets a header when it is new.
/// `None` only checks that it can be written.
fn append(path: &str, header: &str, record: Option<&str>) -> io::Result<()> {
    let mut f = std::fs::OpenOptions::new().create(true).read(true).append(true).open(path)?;
    let len = f.seek(SeekFrom::End(0))?;
    let mut text = String::new();
    if len == 0 {
        text.push_str(header);
    } else {
        f.seek(SeekFrom::End(-1))?;
        let mut last = [0u8];
        f.read_exact(&mut last)?;
        if last != *b"\n" && record.is_some() {
            text.push('\n');
        }
    }
    if let Some(r) = record {
        text.push_str(r);
        text.push('\n');
    }
    // In one write: another program reading the file sees whole records.
    f.write_all(text.as_bytes())?;
    f.sync_data()
}

/// One contact for one place.
#[derive(Debug)]
pub struct Job {
    /// The station it belongs to.
    pub profile: String,
    pub qso: Qso,
    pub target: LogTarget,
    pub mode: String,
}

/// What came of a job.
#[derive(Debug)]
pub struct Done {
    pub profile: String,
    pub qso: String,
    pub sent: LogSent,
}

pub async fn send(place: &LogPlace, qso: Option<&Qso>, version: &str, mode: &str) -> Result<(), Failed> {
    match place {
        LogPlace::Program { format, host, port } => {
            let d = qso.map_or_else(|| test_datagrams(*format, version), |q| datagrams(*format, q, version, mode));
            send_udp(host, *port, &d).await
        }
        LogPlace::File { path } => {
            let (path, header) = (path.clone(), export::adif_header(version));
            let record = qso.map(|q| export::adif_record(q, mode));
            tokio::task::spawn_blocking(move || append(&path, &header, record.as_deref()))
                .await
                .unwrap_or_else(|e| Err(io::Error::other(e)))
                .map_err(|e| (LogFailure::NotWritten, Some(e.to_string())))
        }
    }
}

/// Send the jobs one after another, in order: a long backlog does not flood a
/// logging program, and two contacts never write to a file together.
pub fn spawn_sender(version: &'static str) -> (mpsc::UnboundedSender<Job>, mpsc::UnboundedReceiver<Done>) {
    let (tx, mut jobs) = mpsc::unbounded_channel::<Job>();
    let (done, results) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(job) = jobs.recv().await {
            let (failure, detail) = match send(&job.target.place, Some(&job.qso), version, &job.mode).await {
                Ok(()) => (None, None),
                Err((f, d)) => (Some(f), d),
            };
            let sent = LogSent { target: job.target.id, failure, detail, at_utc: mc_storage::now_utc() };
            if done.send(Done { profile: job.profile, qso: job.qso.id, sent }).is_err() {
                return;
            }
        }
    });
    (tx, results)
}
