//! The station's side of NSP/1. It answers paired devices only, gives each
//! what its level allows, and hands allowed commands to the app's service.
//!
//! A device that goes silent leaves nothing running behind it: see
//! [`Timing`] and `watch`. IonHamChat never holds the transmit key, so the
//! modem's and the app's own limits stay as they are underneath.

mod files;
mod session;
mod watch;

use crate::devices::{clean_name, Device, Devices};
use crate::keys::{shown_key, station_tls, Fingerprint, Identity};
use crate::pairing::{self, Code, Window};
use crate::policy::{self, Role};
use crate::wire::{self, Down, Frame, FrameReader, Goodbye, Up, PROTOCOL};
use mc_core::app::{AppCommand, AppHandle, WaitKind};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch as latest, OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;

/// Connections that have not shown a paired key yet, and in all.
const MAX_STRANGERS: usize = 8;
const MAX_CONNECTIONS: usize = 64;
/// The handshake and the first message, together.
const FIRST_WITHIN: Duration = Duration::from_secs(10);
/// Answers kept for repeats, for each device.
const ANSWERS_KEPT: usize = 256;

/// The waits of the rules for a device that goes silent (tests shorten them).
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// The station's beats, and the device's.
    pub beat: Duration,
    /// Tune stops when the device that started it has been silent this long.
    pub tune: Duration,
    /// A device silent this long is gone: its connection ends, and what it
    /// left waiting for a clear channel is dropped.
    pub gone: Duration,
    /// A link that a device started ends when it has been silent this long
    /// and no other device could take over.
    pub unattended: Duration,
    /// A command that answers an older beat than this is refused.
    pub late: Duration,
    /// The beats of a device that only watches; it is gone after two and a
    /// half of them.
    pub watch: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            beat: Duration::from_secs(2),
            tune: Duration::from_secs(5),
            gone: Duration::from_secs(15),
            unattended: Duration::from_secs(2 * 60),
            late: Duration::from_secs(10),
            watch: Duration::from_secs(60),
        }
    }
}

pub struct StationOptions {
    pub app: AppHandle,
    /// Where the key, the device list and files on their way are kept.
    pub dir: PathBuf,
    pub listen: SocketAddr,
    /// Answer addresses on the public internet too, not only private ones.
    pub allow_internet: bool,
    pub app_version: String,
    /// When the app started, RFC 3339.
    pub started_utc: String,
    /// With no device connected that may operate, the station answers no
    /// calls and starts nothing by itself: for one without a window.
    pub needs_operator: bool,
    pub timing: Timing,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the station's key or device list cannot be read: {0}")]
    Data(io::Error),
    #[error("port {port} cannot be opened: {error}")]
    Port { port: u16, error: io::Error },
    #[error("the encrypted connection cannot be set up: {0}")]
    Tls(#[from] rustls::Error),
}

/// A device that showed the right code and waits for the operator.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Asking {
    pub id: String,
    pub name: String,
    pub address: String,
    pub role: Role,
}

/// What the station's own screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct StationView {
    pub devices: Vec<Device>,
    /// The ids of the devices connected now.
    pub connected: Vec<String>,
    /// A pairing code is showing and still works.
    pub pairing: bool,
    pub asking: Option<Asking>,
}

/// The running service. Dropping it closes the port and every connection.
pub struct Station {
    inner: Arc<Inner>,
    addr: SocketAddr,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Drop for Station {
    fn drop(&mut self) {
        self.tasks.iter().for_each(|t| t.abort());
        self.inner.lock().conns.clear();
    }
}

struct Inner {
    app: AppHandle,
    key: Fingerprint,
    dir: PathBuf,
    allow_internet: bool,
    app_version: String,
    started_utc: String,
    needs_operator: bool,
    timing: Timing,
    strangers: Arc<Semaphore>,
    connections: Arc<Semaphore>,
    state: Mutex<State>,
    view: latest::Sender<StationView>,
}

struct State {
    devices: Devices,
    window: Option<Window>,
    asking: Option<(Asking, oneshot::Sender<Option<Role>>)>,
    /// One connection a device: a new one replaces it. Dropping the sender
    /// ends the connection.
    conns: HashMap<Fingerprint, Conn>,
    /// When something last came from each device with somebody at it; kept
    /// when it disconnects. One that only watches counts as silent.
    heard: HashMap<Fingerprint, Instant>,
    /// What devices started that must not outlive them.
    left: Left,
    answers: HashMap<Fingerprint, Answers>,
    /// Whether the app was last told that nobody is there.
    unattended: Option<bool>,
    serial: u64,
}

struct Conn {
    serial: u64,
    stop: oneshot::Sender<Goodbye>,
}

/// What devices had started when a service stopped, for the one that takes its
/// place ([`Station::take_up`]), or to be stopped ([`Handover::stop`]).
pub struct Handover {
    app: AppHandle,
    left: Left,
    heard: HashMap<Fingerprint, Instant>,
}

#[derive(Default)]
struct Left {
    tune: Option<Fingerprint>,
    wait: Option<Wait>,
    /// The station called.
    link: Option<(Fingerprint, String)>,
}

type Wait = (Fingerprint, WaitKind, Option<String>);

type Answer = Arc<Result<Value, Value>>;

/// The answers to one device's latest commands, by id: a command is carried
/// out once, and a repeat waits for, or gets, that answer.
#[derive(Default)]
struct Answers {
    by_id: HashMap<u64, latest::Receiver<Option<Answer>>>,
    order: VecDeque<u64>,
}

impl State {
    fn silent(&self, id: &Fingerprint, now: Instant) -> Duration {
        self.heard.get(id).map_or(Duration::MAX, |t| now.saturating_duration_since(*t))
    }

    /// End a device's connection; it is told why.
    fn hang_up(&mut self, id: &Fingerprint, why: Goodbye) {
        if let Some(c) = self.conns.remove(id) {
            let _ = c.stop.send(why);
        }
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Show the station's screen what `s` holds now.
    fn publish(&self, s: &State) {
        let now = Instant::now();
        let mut connected: Vec<String> = s.conns.keys().map(Fingerprint::hex).collect();
        connected.sort();
        let view = StationView {
            devices: s.devices.list().to_vec(),
            connected,
            pairing: s.window.as_ref().is_some_and(|w| w.is_open(now)),
            asking: s.asking.as_ref().map(|(a, _)| a.clone()),
        };
        self.view.send_if_modified(|v| {
            let changed = *v != view;
            *v = view;
            changed
        });
    }

    fn note(&self, text: String) {
        if let Err(e) = self.app.note_remote(text) {
            tracing::warn!("activity log: {e}");
        }
    }

    fn remove(&self, id: &str) -> io::Result<bool> {
        let Some(key) = Fingerprint::from_hex(id) else { return Ok(false) };
        let mut s = self.lock();
        let name = s.devices.get(&key).map(|d| d.name.clone());
        if !s.devices.remove(id)? {
            return Ok(false);
        }
        s.hang_up(&key, Goodbye::Changed);
        // Counts as silent from now on, so what it left running stops.
        s.heard.remove(&key);
        s.answers.remove(&key);
        self.publish(&s);
        drop(s);
        self.note(format!("removed the device {}", name.unwrap_or_default()));
        Ok(true)
    }
}

/// Private networks, this computer, and the shared range that private network
/// services such as Tailscale use.
pub fn is_private(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let shared = u32::from(v4) & 0xffc0_0000 == u32::from(Ipv4Addr::new(100, 64, 0, 0));
            v4.is_private() || v4.is_loopback() || v4.is_link_local() || shared
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

impl Station {
    /// Open the port and answer paired devices.
    pub async fn start(o: StationOptions) -> Result<Self, StartError> {
        let identity = Identity::load_or_create(&o.dir.join("station.key")).map_err(StartError::Data)?;
        let devices = Devices::load(&o.dir.join("devices.json")).map_err(StartError::Data)?;
        files::clear(&o.dir);
        let port = o.listen.port();
        let listener = TcpListener::bind(o.listen).await.map_err(|error| StartError::Port { port, error })?;
        let addr = listener.local_addr().map_err(|error| StartError::Port { port, error })?;
        let inner = Arc::new(Inner {
            app: o.app,
            key: identity.fingerprint(),
            dir: o.dir,
            allow_internet: o.allow_internet,
            app_version: o.app_version,
            started_utc: o.started_utc,
            needs_operator: o.needs_operator,
            timing: o.timing,
            strangers: Arc::new(Semaphore::new(MAX_STRANGERS)),
            connections: Arc::new(Semaphore::new(MAX_CONNECTIONS)),
            state: Mutex::new(State {
                devices,
                window: None,
                asking: None,
                conns: HashMap::new(),
                heard: HashMap::new(),
                left: Left::default(),
                answers: HashMap::new(),
                unattended: None,
                serial: 0,
            }),
            view: latest::channel(StationView::default()).0,
        });
        inner.publish(&inner.lock());
        // An unknown key gets through the handshake only while a code shows.
        let known = {
            let inner = Arc::downgrade(&inner);
            move |f: &Fingerprint| {
                inner.upgrade().is_some_and(|i| {
                    let s = i.lock();
                    s.devices.get(f).is_some() || s.window.as_ref().is_some_and(|w| w.is_open(Instant::now()))
                })
            }
        };
        let tls = TlsAcceptor::from(station_tls(&identity, Arc::new(known))?);
        let tasks = vec![tokio::spawn(accept(inner.clone(), listener, tls)), tokio::spawn(watch::watch(inner.clone()))];
        Ok(Station { inner, addr, tasks })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Close the port and every connection. The port is free once this is done,
    /// so another service can take it at once.
    pub async fn stop(mut self) -> Handover {
        for task in std::mem::take(&mut self.tasks) {
            task.abort();
            let _ = task.await;
        }
        let mut s = self.inner.lock();
        let (left, heard) = (std::mem::take(&mut s.left), std::mem::take(&mut s.heard));
        drop(s);
        Handover { app: self.inner.app.clone(), left, heard }
    }

    /// Go on minding what devices started before this service took the place
    /// of another.
    pub fn take_up(&self, from: Handover) {
        let mut s = self.inner.lock();
        // A device that is back already has been heard since.
        for (id, at) in from.heard {
            s.heard.entry(id).or_insert(at);
        }
        let left = &mut s.left;
        left.tune = left.tune.or(from.left.tune);
        left.wait = left.wait.take().or(from.left.wait);
        left.link = left.link.take().or(from.left.link);
    }

    /// The key that devices know this station by.
    pub fn key(&self) -> Fingerprint {
        self.inner.key
    }

    pub fn view(&self) -> latest::Receiver<StationView> {
        self.inner.view.subscribe()
    }

    /// Show a new code; the one before it stops working. `hosts` are the
    /// station's names and addresses as another device can reach them.
    pub fn open_pairing(&self, role: Role, hosts: Vec<String>) -> Code {
        let secret = pairing::new_secret();
        let mut s = self.inner.lock();
        s.window = Some(Window::open(&secret, role, Instant::now()));
        self.inner.publish(&s);
        Code { hosts, port: self.addr.port(), station: self.inner.key, secret }
    }

    /// Put the code away, and refuse a device that is waiting.
    pub fn close_pairing(&self) {
        let mut s = self.inner.lock();
        s.window = None;
        s.asking = None;
        self.inner.publish(&s);
    }

    /// The operator's answer about the device `id` that is asking: the level
    /// it gets, or `None` for no. `false`: it is not asking any more.
    pub fn answer(&self, id: &str, role: Option<Role>) -> bool {
        let mut s = self.inner.lock();
        if s.asking.as_ref().is_none_or(|(a, _)| a.id != id) {
            return false;
        }
        let (_, reply) = s.asking.take().expect("checked above");
        self.inner.publish(&s);
        reply.send(role).is_ok()
    }

    /// Take a device off the list and cut its connection. `false`: not there.
    pub fn remove(&self, id: &str) -> io::Result<bool> {
        self.inner.remove(id)
    }

    /// Give a device another level; it connects again with it.
    pub fn set_role(&self, id: &str, role: Role) -> io::Result<bool> {
        let Some(key) = Fingerprint::from_hex(id) else { return Ok(false) };
        let mut s = self.inner.lock();
        let found = s.devices.set_role(id, role)?;
        if found {
            s.hang_up(&key, Goodbye::Changed);
        }
        self.inner.publish(&s);
        Ok(found)
    }

    /// The operator at the station did `cmd` in its own window: what a device
    /// had started is theirs now, and does not stop when the device goes.
    pub fn used_here(&self, cmd: &AppCommand) {
        if !policy::takes_over(cmd) {
            return;
        }
        let mut s = self.inner.lock();
        s.left.link = None;
        if matches!(cmd, AppCommand::Tune { .. } | AppCommand::SetTuneLevel { .. }) {
            s.left.tune = None;
        }
        if !policy::stops(cmd) {
            s.left.wait = None;
        }
    }
}

async fn accept(inner: Arc<Inner>, listener: TcpListener, tls: TlsAcceptor) {
    // Ends every connection when the service stops.
    let mut running = tokio::task::JoinSet::new();
    loop {
        let (socket, from) = match listener.accept().await {
            Ok(x) => x,
            Err(e) => {
                // Out of handles, say: wait rather than spin.
                tracing::warn!("station service: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        while running.try_join_next().is_some() {}
        if !inner.allow_internet && !is_private(from.ip()) {
            tracing::warn!("station service: refused {from}, which is not on a private network");
            continue;
        }
        // Too many already: closed without a word.
        let Ok(stranger) = inner.strangers.clone().try_acquire_owned() else { continue };
        let Ok(seat) = inner.connections.clone().try_acquire_owned() else { continue };
        let (inner, tls) = (inner.clone(), tls.clone());
        running.spawn(async move {
            let _seat = seat;
            if let Err(e) = connection(inner, tls, socket, from, stranger).await {
                tracing::debug!("station service: {from}: {e}");
            }
        });
    }
}

async fn connection(
    inner: Arc<Inner>,
    tls: TlsAcceptor,
    socket: TcpStream,
    from: SocketAddr,
    stranger: OwnedSemaphorePermit,
) -> Result<(), wire::WireError> {
    let _ = socket.set_nodelay(true);
    let by = Instant::now() + FIRST_WITHIN;
    let timed_out = |_| wire::WireError::Io(io::ErrorKind::TimedOut.into());
    let stream = tokio::time::timeout_at(by, tls.accept(socket)).await.map_err(timed_out)??;
    let tls_side = stream.get_ref().1;
    let key = shown_key(tls_side.peer_certificates()).ok_or(wire::WireError::Malformed)?;
    if tls_side.alpn_protocol() != Some(wire::ALPN) {
        return Err(wire::WireError::Malformed);
    }
    let (read, mut write) = tokio::io::split(stream);
    let mut reader = FrameReader::new(read);
    let first = tokio::time::timeout_at(by, reader.next::<Up>(wire::MAX_FIRST, || {})).await.map_err(timed_out)??;
    let device = inner.lock().devices.get(&key).cloned();
    match (first, device) {
        (Frame::Message(Up::Hello { protocol, .. } | Up::Pair { protocol, .. }), _) if protocol != PROTOCOL => {
            let reason = if protocol > PROTOCOL { Goodbye::UpdateStation } else { Goodbye::UpdateDevice };
            goodbye(&mut write, reason).await
        }
        (Frame::Message(Up::Hello { watch, .. }), Some(device)) => {
            drop(stranger);
            session::run(inner, key, device, watch, reader, write).await
        }
        (Frame::Message(Up::Pair { secret, name, .. }), _) => pair(inner, key, &secret, &name, from, &mut write).await,
        // A key that was let in for pairing and then did something else.
        _ => goodbye(&mut write, Goodbye::NotAllowed).await,
    }
}

async fn send(write: &mut (impl AsyncWrite + Unpin), m: &Down) -> Result<(), wire::WireError> {
    let write = async {
        write.write_all(&wire::message(m)).await?;
        write.flush().await
    };
    tokio::time::timeout(FIRST_WITHIN, write).await.map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    Ok(())
}

async fn goodbye(write: &mut (impl AsyncWrite + Unpin), reason: Goodbye) -> Result<(), wire::WireError> {
    send(write, &Down::Goodbye { reason }).await?;
    write.shutdown().await?;
    Ok(())
}

/// A device shows the code's secret, and the operator is asked about it.
async fn pair(
    inner: Arc<Inner>,
    key: Fingerprint,
    secret: &str,
    name: &str,
    from: SocketAddr,
    write: &mut (impl AsyncWrite + Unpin),
) -> Result<(), wire::WireError> {
    let asked = {
        let mut s = inner.lock();
        let now = Instant::now();
        let role = s.window.as_mut().and_then(|w| w.accepts(secret, now).then_some(w.role));
        let out = match role {
            None => Err(Goodbye::BadCode),
            Some(_) if s.devices.full() && s.devices.get(&key).is_none() => Err(Goodbye::Full),
            Some(role) => {
                // Used: it works once, whatever the operator answers.
                s.window = None;
                let (tx, rx) = oneshot::channel();
                let asking = Asking {
                    id: key.hex(),
                    name: clean_name(name),
                    address: from.ip().to_canonical().to_string(),
                    role,
                };
                s.asking = Some((asking, tx));
                Ok(rx)
            }
        };
        inner.publish(&s);
        out
    };
    let answer = match asked {
        Err(reason) => return goodbye(write, reason).await,
        Ok(rx) => {
            // Told to wait; if it is not there any more, nobody need be asked.
            let told = send(write, &Down::Asking).await;
            let answer = match &told {
                Ok(()) => tokio::time::timeout(pairing::ANSWER_WITHIN, rx).await.ok().and_then(Result::ok).flatten(),
                Err(_) => {
                    drop(rx);
                    None
                }
            };
            let mut s = inner.lock();
            // Only this question: the device may have asked again meanwhile.
            if s.asking.as_ref().is_some_and(|(_, reply)| reply.is_closed()) {
                s.asking = None;
                inner.publish(&s);
            }
            drop(s);
            told?;
            answer
        }
    };
    let Some(role) = answer else { return goodbye(write, Goodbye::NotAllowed).await };
    {
        let mut s = inner.lock();
        s.devices.add(&key, name, role)?;
        s.hang_up(&key, Goodbye::Changed);
        inner.publish(&s);
    }
    inner.note(format!("paired the device {}", clean_name(name)));
    send(write, &Down::Paired { role }).await?;
    write.shutdown().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_private_networks_are_answered() {
        for yes in ["127.0.0.1", "192.168.1.9", "10.1.2.3", "172.16.0.1", "169.254.1.1", "100.64.0.1", "100.127.255.1"]
        {
            assert!(is_private(yes.parse().unwrap()), "{yes}");
        }
        for yes in ["::1", "fd7a:115c:a1e0::1", "fe80::1", "::ffff:192.168.1.9"] {
            assert!(is_private(yes.parse().unwrap()), "{yes}");
        }
        for no in ["8.8.8.8", "100.128.0.1", "100.63.0.1", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!is_private(no.parse().unwrap()), "{no}");
        }
    }
}
