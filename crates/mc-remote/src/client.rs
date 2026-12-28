//! The device's side of NSP/1: pairs with a station and controls it. The app's
//! commands, answers and events pass through as JSON, so a device shows what
//! a station of another version sends as far as it knows it.
//!
//! A command that gets no answer is never sent again by itself: the caller is
//! told that the outcome is unknown ([`CallError::Unknown`]), and may ask
//! again under the same number, which the station carries out at most once.

use crate::keys::{device_tls, Fingerprint, Identity};
use crate::pairing::Code;
use crate::policy::Role;
use crate::wire::{self, Down, Fetch, Frame, FrameReader, Goodbye, SmallSpectrum, Up, WireError, PROTOCOL};
use mc_core::app::AppCommand;
use mc_core::files::PhotoSize;
use rand::Rng;
use rustls::pki_types::ServerName;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

const CONNECT_WITHIN: Duration = Duration::from_secs(10);
/// Longer than the station gives its operator to answer.
const PAIR_WITHIN: Duration = Duration::from_secs(150);
/// The pace of the beats, when a station names one that makes no sense.
const BEATS: std::ops::RangeInclusive<Duration> = Duration::from_millis(50)..=Duration::from_secs(10);
/// The slowest beats a station may ask for while this device only watches.
const WATCH_AT_MOST: Duration = Duration::from_secs(10 * 60);
const ANSWER_WITHIN: Duration = Duration::from_secs(60);

/// A station this device has paired with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownStation {
    /// Names and addresses, the likeliest first. A wrong one is harmless: only the
    /// station with this key is talked to.
    pub hosts: Vec<String>,
    pub port: u16,
    pub key: Fingerprint,
}

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("the station could not be reached")]
    Unreachable,
    /// The station's key is another one, or it does not know this device.
    #[error("the station did not accept this device, or is not the one paired with")]
    NotAccepted,
    #[error("the station ended the connection: {0:?}")]
    Goodbye(Goodbye),
    #[error(transparent)]
    Wire(#[from] WireError),
    #[error(transparent)]
    Tls(#[from] rustls::Error),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CallError {
    /// The station's own answer: an `AppError`, as the window gets it.
    #[error("{0}")]
    Refused(Value),
    /// No answer came: it may or may not have been done. Look at the
    /// station's state before asking for it anew.
    #[error("the station did not answer; it is not known whether this was done")]
    Unknown,
    /// Not sent.
    #[error("not connected to the station")]
    NotConnected,
    #[error("the file could not be read or written: {0}")]
    File(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    /// One of the app's events, in its envelope.
    App(Value),
    /// Events were dropped: ask with [`Client::since`].
    Missed,
    Spectrum(SmallSpectrum),
    /// The radio's own spectrum, or why there is none.
    Band(Value),
    /// The connection is over; `None`: it was lost.
    Ended(Option<Goodbye>),
}

/// Something fetched from the station.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    /// Its name at the station, safe to use as a file's name here.
    pub name: String,
    pub size: u64,
    /// Of an export: how many records or messages are in it.
    pub count: Option<u32>,
}

/// What the station said when it let this device in.
#[derive(Debug, Clone, PartialEq)]
pub struct Welcome {
    pub app: String,
    pub role: Role,
    pub commands: Vec<String>,
    /// When the app at the station started.
    pub started_utc: String,
    /// It knows devices that only watch ([`Client::watch`]).
    pub can_watch: bool,
    /// It can send the radio's own spectrum ([`Client::band`]).
    pub band: bool,
}

/// How long an address has before the next one is tried beside it.
const NEXT_ADDRESS_AFTER: Duration = Duration::from_millis(700);

/// The first address where the station answers. The others are not waited
/// for: away from home, those of the home network lead nowhere.
async fn open(me: &Identity, to: &KnownStation) -> Result<TlsStream<TcpStream>, ConnectError> {
    let tls = TlsConnector::from(device_tls(me, to.key)?);
    let mut attempts = JoinSet::new();
    for (i, host) in to.hosts.iter().cloned().enumerate() {
        let (tls, port) = (tls.clone(), to.port);
        attempts.spawn(async move {
            tokio::time::sleep(NEXT_ADDRESS_AFTER * i as u32).await;
            let attempt = async {
                let socket = TcpStream::connect((host.as_str(), port)).await?;
                let _ = socket.set_nodelay(true);
                let name = ServerName::try_from("station.invalid").expect("a plain name");
                Ok::<_, std::io::Error>(tls.connect(name, socket).await)
            };
            tokio::time::timeout(CONNECT_WITHIN, attempt).await
        });
    }
    let mut refused = false;
    while let Some(done) = attempts.join_next().await {
        match done {
            Ok(Ok(Ok(Ok(stream)))) if stream.get_ref().1.alpn_protocol() == Some(wire::ALPN) => return Ok(stream),
            // Something answered there, but not this station.
            Ok(Ok(Ok(Ok(_)))) => refused = true,
            Ok(Ok(Ok(Err(e)))) if e.kind() == std::io::ErrorKind::InvalidData => refused = true,
            // Closed without a word: the station answers only private networks.
            _ => {}
        }
    }
    Err(if refused { ConnectError::NotAccepted } else { ConnectError::Unreachable })
}

/// A station that does not know this device's key ends the connection right
/// after the handshake, which in TLS 1.3 the device sees only here.
fn first_error(e: WireError) -> ConnectError {
    match e {
        WireError::Ended | WireError::Io(_) => ConnectError::NotAccepted,
        e => ConnectError::Wire(e),
    }
}

/// Pair with the station whose code this is. Answers once its operator has.
pub async fn pair(me: &Identity, code: &Code, name: &str, app: &str) -> Result<(KnownStation, Role), ConnectError> {
    let station = KnownStation { hosts: code.hosts.clone(), port: code.port, key: code.station };
    let (read, mut write) = tokio::io::split(open(me, &station).await?);
    let ask = Up::Pair { protocol: PROTOCOL, app: app.into(), secret: hex::encode(code.secret), name: name.into() };
    // A refused key can fail the write before the reason is read.
    let _ = write.write_all(&wire::message(&ask)).await;
    let _ = write.flush().await;
    let mut reader = FrameReader::new(read);
    let answer = async {
        loop {
            match reader.next::<Down>(wire::MAX_FIRST, || {}).await.map_err(first_error)? {
                Frame::Message(Down::Paired { role }) => return Ok(role),
                Frame::Message(Down::Goodbye { reason }) => return Err(ConnectError::Goodbye(reason)),
                Frame::Message(Down::Asking) => {}
                _ => return Err(ConnectError::Wire(WireError::Malformed)),
            }
        }
    };
    let role = tokio::time::timeout(PAIR_WITHIN, answer).await.map_err(|_| ConnectError::NotAccepted)??;
    Ok((station, role))
}

type Waiting = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Reply>>>>>;

enum Reply {
    Answer(Result<Value, Value>),
    Piece(Vec<u8>),
}

/// A connection to a station. Dropping it ends the connection.
pub struct Client {
    pub welcome: Welcome,
    out: mpsc::Sender<Vec<u8>>,
    /// What waits for an answer; `None` once the connection is over.
    waiting: Waiting,
    beat: Arc<AtomicU64>,
    watching: watch::Sender<bool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|t| t.abort());
    }
}

/// A number for a command. Keep it to ask again about the same command.
pub fn new_id() -> u64 {
    rand::rng().random()
}

impl Client {
    pub async fn connect(
        me: &Identity,
        to: &KnownStation,
        app: &str,
    ) -> Result<(Self, mpsc::Receiver<ClientEvent>), ConnectError> {
        Self::connect_as(me, to, app, false).await
    }

    /// The same; `watches`: nobody is at this device, from the start.
    pub async fn connect_as(
        me: &Identity,
        to: &KnownStation,
        app: &str,
        watches: bool,
    ) -> Result<(Self, mpsc::Receiver<ClientEvent>), ConnectError> {
        let (read, mut write) = tokio::io::split(open(me, to).await?);
        let hello = Up::Hello { protocol: PROTOCOL, app: app.into(), watch: watches };
        let _ = write.write_all(&wire::message(&hello)).await;
        let _ = write.flush().await;
        let mut reader = FrameReader::new(read);
        let first = tokio::time::timeout(CONNECT_WITHIN, reader.next::<Down>(wire::MAX_DOWN, || {}))
            .await
            .map_err(|_| ConnectError::Unreachable)?
            .map_err(first_error)?;
        let (welcome, beat, beat_ms, watch_ms) = match first {
            Frame::Message(Down::Welcome {
                app, role, commands, started_utc, beat, beat_ms, watch_ms, band, ..
            }) => {
                let can_watch = watch_ms.is_some();
                (Welcome { app, role, commands, started_utc, can_watch, band }, beat, beat_ms, watch_ms)
            }
            Frame::Message(Down::Goodbye { reason }) => return Err(ConnectError::Goodbye(reason)),
            _ => return Err(ConnectError::Wire(WireError::Malformed)),
        };
        let pace = Duration::from_millis(beat_ms.into()).clamp(*BEATS.start(), *BEATS.end());
        let slow = watch_ms.map_or(pace, |ms| Duration::from_millis(ms.into()).clamp(pace, WATCH_AT_MOST));
        // A station silent for seven beats and a half (15 seconds) is not
        // there; while watching, for two and a half of the slow ones.
        let silent = Silent { usual: pace * 15 / 2, watching: (slow * 5 / 2).max(pace * 15 / 2) };
        let watching = watch::channel(watches && welcome.can_watch).0;
        let beat = Arc::new(AtomicU64::new(beat));
        let waiting: Waiting = Arc::new(Mutex::new(Some(HashMap::new())));
        let (out, queue) = mpsc::channel(16);
        let (events, rx) = mpsc::channel(256);
        let tasks = vec![
            tokio::spawn(send_all(write, queue, pace, slow, watching.subscribe())),
            tokio::spawn(receive(
                reader,
                beat.clone(),
                waiting.clone(),
                events,
                silent,
                watching.subscribe(),
                out.clone(),
            )),
        ];
        Ok((Client { welcome, out, waiting, beat, watching, tasks }, rx))
    }

    /// Nobody is at this device now, so the station sends it only what is
    /// news, and minds what it left running as if it were gone; or somebody
    /// is back. Only with a station that [can do this](Welcome::can_watch).
    pub async fn watch(&self, on: bool) -> Result<(), CallError> {
        if !self.welcome.can_watch {
            return Err(CallError::NotConnected);
        }
        // Said first: the slower beats start once the station has been told,
        // the usual ones at once.
        self.watching.send_replace(on);
        let id = new_id();
        self.answer(id, Up::Watch { id, on }).await.map(|_| ())
    }

    async fn ask(&self, id: u64, up: Up) -> Result<Reply, CallError> {
        let (tx, rx) = oneshot::channel();
        match self.waiting.lock().unwrap().as_mut() {
            Some(w) => w.insert(id, tx),
            None => return Err(CallError::NotConnected),
        };
        if self.out.send(wire::message(&up)).await.is_err() {
            return Err(CallError::NotConnected);
        }
        match tokio::time::timeout(ANSWER_WITHIN, rx).await {
            Ok(Ok(r)) => Ok(r),
            _ => {
                if let Some(w) = self.waiting.lock().unwrap().as_mut() {
                    w.remove(&id);
                }
                Err(CallError::Unknown)
            }
        }
    }

    async fn answer(&self, id: u64, up: Up) -> Result<Value, CallError> {
        match self.ask(id, up).await? {
            Reply::Answer(r) => r.map_err(CallError::Refused),
            Reply::Piece(_) => Err(CallError::Unknown),
        }
    }

    /// One of the app's commands; the answer is a `CommandOk`.
    pub async fn call(&self, cmd: &AppCommand) -> Result<Value, CallError> {
        self.call_as(new_id(), serde_json::to_value(cmd).map_err(|e| CallError::File(e.to_string()))?).await
    }

    /// The same, as JSON and under a number of the caller's.
    pub async fn call_as(&self, id: u64, cmd: Value) -> Result<Value, CallError> {
        let beat = self.beat.load(Ordering::Relaxed);
        self.answer(id, Up::Command { id, beat, cmd }).await
    }

    /// Events after `seq`, as the app's `Since`.
    pub async fn since(&self, seq: u64) -> Result<Value, CallError> {
        let id = new_id();
        self.answer(id, Up::Since { id, seq }).await
    }

    /// Ask for the spectrum while it is on the screen, or stop it.
    pub async fn spectrum(&self, on: bool, every: Duration) -> Result<(), CallError> {
        let every_ms = every.as_millis().min(u32::MAX.into()) as u32;
        self.out.send(wire::message(&Up::Spectrum { on, every_ms })).await.map_err(|_| CallError::NotConnected)
    }

    /// Ask for the radio's own spectrum while it is on the screen, or stop it.
    /// False: this station's version does not have it.
    pub async fn band(&self, on: bool, every: Duration) -> Result<bool, CallError> {
        if !self.welcome.band {
            return Ok(false);
        }
        let every_ms = every.as_millis().min(u32::MAX.into()) as u32;
        let sent = self.out.send(wire::message(&Up::Band { on, every_ms })).await;
        sent.map(|()| true).map_err(|_| CallError::NotConnected)
    }

    pub async fn devices(&self) -> Result<Value, CallError> {
        let id = new_id();
        self.answer(id, Up::Devices { id }).await
    }

    pub async fn remove_device(&self, device: &str) -> Result<Value, CallError> {
        let id = new_id();
        self.answer(id, Up::RemoveDevice { id, device: device.into() }).await
    }

    /// Send a file's contents and have the station make it ready to send on
    /// the air: answers as `prepareFile` does.
    pub async fn prepare_file(
        &self,
        name: &str,
        size: u64,
        mut from: impl AsyncRead + Unpin,
        photo: PhotoSize,
    ) -> Result<Value, CallError> {
        let file = |e: std::io::Error| CallError::File(e.to_string());
        let id = new_id();
        let opened = self.answer(id, Up::Upload { id, name: name.into(), size }).await?;
        let handle = opened["handle"].as_u64().ok_or(CallError::Unknown)?;
        let mut offset = 0;
        let mut buf = vec![0; wire::CHUNK];
        while offset < size {
            let n = match from.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    let _ = self.out.send(wire::message(&Up::Close { handle })).await;
                    return Err(file(e));
                }
            };
            let bytes = wire::piece(handle, offset, &buf[..n]);
            self.out.send(bytes).await.map_err(|_| CallError::NotConnected)?;
            offset += n as u64;
        }
        let id = new_id();
        self.answer(id, Up::PrepareUpload { id, handle, photo }).await
    }

    /// Fetch something the station has into `to`.
    pub async fn fetch(&self, fetch: Fetch, mut to: impl AsyncWrite + Unpin) -> Result<Fetched, CallError> {
        let id = new_id();
        let opened = self.answer(id, Up::Open { id, fetch }).await?;
        let handle = opened["handle"].as_u64().ok_or(CallError::Unknown)?;
        let name = mc_core::files::sanitize_name(opened["name"].as_str().unwrap_or_default());
        let size = opened["size"].as_u64().ok_or(CallError::Unknown)?;
        let count = opened["count"].as_u64().and_then(|n| u32::try_from(n).ok());
        let mut offset = 0;
        let r = loop {
            let id = new_id();
            let bytes = match self.ask(id, Up::Read { id, handle, offset }).await {
                Ok(Reply::Piece(b)) => b,
                Ok(Reply::Answer(Err(e))) => break Err(CallError::Refused(e)),
                Ok(Reply::Answer(Ok(_))) => break Err(CallError::Unknown),
                Err(e) => break Err(e),
            };
            if bytes.is_empty() {
                break to
                    .flush()
                    .await
                    .map(|()| Fetched { name, size: offset, count })
                    .map_err(|e| CallError::File(e.to_string()));
            }
            // More than it said there is: not a file, and it could go on for ever.
            if offset + bytes.len() as u64 > size {
                break Err(CallError::Unknown);
            }
            if let Err(e) = to.write_all(&bytes).await {
                break Err(CallError::File(e.to_string()));
            }
            offset += bytes.len() as u64;
        };
        let _ = self.out.send(wire::message(&Up::Close { handle })).await;
        r
    }
}

/// Sends what is asked, and a beat when there is nothing else to say.
async fn send_all(
    mut write: impl AsyncWrite + Unpin,
    mut queue: mpsc::Receiver<Vec<u8>>,
    beat: Duration,
    slow: Duration,
    watching: watch::Receiver<bool>,
) {
    loop {
        let every = if *watching.borrow() { slow } else { beat };
        let bytes = match tokio::time::timeout(every, queue.recv()).await {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(_) => wire::message(&Up::Beat),
        };
        if write.write_all(&bytes).await.is_err() || write.flush().await.is_err() {
            return;
        }
    }
    let _ = write.shutdown().await;
}

/// How long a station may be silent before it counts as gone.
struct Silent {
    usual: Duration,
    watching: Duration,
}

async fn receive(
    mut reader: FrameReader<impl AsyncRead + Unpin>,
    beat: Arc<AtomicU64>,
    waiting: Waiting,
    events: mpsc::Sender<ClientEvent>,
    silent: Silent,
    mut watching: watch::Receiver<bool>,
    out: mpsc::Sender<Vec<u8>>,
) {
    let settle = |id: u64, r: Reply| {
        let tx = waiting.lock().unwrap().as_mut().and_then(|w| w.remove(&id));
        if let Some(tx) = tx {
            let _ = tx.send(r);
        }
    };
    let why = loop {
        // Any bytes are a sign of life, also those of a long answer.
        let heard = Mutex::new(tokio::time::Instant::now());
        let next = reader.next::<Down>(wire::MAX_DOWN, || *heard.lock().unwrap() = tokio::time::Instant::now());
        tokio::pin!(next);
        let frame = loop {
            let silent = if *watching.borrow_and_update() { silent.watching } else { silent.usual };
            let until = *heard.lock().unwrap() + silent;
            tokio::select! {
                f = &mut next => break Some(f),
                _ = tokio::time::sleep_until(until) => {
                    if heard.lock().unwrap().elapsed() >= silent {
                        break None;
                    }
                }
                // It has the whole of the new limit to say something.
                Ok(()) = watching.changed() => *heard.lock().unwrap() = tokio::time::Instant::now(),
            }
        };
        let event = match frame {
            None | Some(Err(_)) => break None,
            Some(Ok(Frame::Piece(p))) => {
                settle(p.id, Reply::Piece(p.bytes));
                continue;
            }
            Some(Ok(Frame::Spectrum(s))) => ClientEvent::Spectrum(s),
            Some(Ok(Frame::Message(m))) => match m {
                Down::Band { picture } => ClientEvent::Band(picture),
                Down::Beat { n } => {
                    beat.store(n, Ordering::Relaxed);
                    // A phone that sleeps wakes for what arrives, while its
                    // clocks stand still: this is when it can say it is there.
                    if *watching.borrow() {
                        let _ = out.try_send(wire::message(&Up::Beat));
                    }
                    continue;
                }
                Down::Answer { id, ok, error } => {
                    settle(id, Reply::Answer(error.map_or(Ok(ok.unwrap_or(Value::Null)), Err)));
                    continue;
                }
                Down::Event { envelope } => ClientEvent::App(envelope),
                Down::Missed => ClientEvent::Missed,
                Down::Goodbye { reason } => break Some(reason),
                Down::Welcome { .. } | Down::Paired { .. } | Down::Asking => continue,
            },
        };
        if events.send(event).await.is_err() {
            break None;
        }
    };
    // Whoever still waits learns that the outcome is unknown.
    waiting.lock().unwrap().take();
    let _ = events.send(ClientEvent::Ended(why)).await;
}
