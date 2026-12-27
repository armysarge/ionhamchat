//! Station driver: one Mercury attachment, one store, one session at a time.
//!
//! Safety defaults (docs/03 §2): after attach the modem is set to PUBLIC OFF
//! and LISTEN OFF (receive-only); listening and calling are explicit. On any
//! recovery the station re-attaches with bounded backoff, quarantines a
//! possibly surviving RF session with ABORT, and never re-calls or resends.

use crate::session::{
    HoldReason, LinkState, ModemSignal, Session, SessionCommand, SessionConfig, SessionEnd, SessionEvent,
};
use mc_storage::Store;
use mercury_adapter::{
    monitor::{parse_broadcast, parse_cq, MonitorBroadcast, MonitorCq},
    Ack, AdapterEvent, Attachment, Bandwidth, BusySettings, Callsign, Command, ControlEvent, Endpoint, ModemDriver,
    Timeouts, TncClient,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::mpsc;

#[derive(Debug, thiserror::Error)]
pub enum StationError {
    #[error("attach: {0}")]
    Attach(#[from] mercury_adapter::AttachError),
    #[error("command: {0}")]
    Command(#[from] mercury_adapter::CommandError),
    #[error("modem refused {0}")]
    Wrong(String),
    #[error("the modem did not say at which level it transmits")]
    NoTuneLevel,
    #[error("not attached")]
    Detached,
    #[error("control connection lost")]
    ControlLost,
    #[error("timed out waiting for {0}")]
    Timeout(&'static str),
    #[error("CONNECTED {src} {dest} does not include local callsign {local}")]
    NotOurSession { src: String, dest: String, local: String },
    #[error("call ended without connecting")]
    CallFailed,
    /// Mercury reported a peer that is not a valid callsign (untrusted input).
    #[error("peer callsign rejected: {0:?}")]
    BadPeer(String),
    #[error("storage: {0}")]
    Storage(#[from] mc_storage::StorageError),
    #[error("{0}")]
    Lock(#[from] crate::lock::LockError),
}

/// How long a session over a real Mercury waits for the peer's HELLO. M0
/// measured the exchange at 23 s on BW2300 and 48.7 s on BW500 over virtual
/// audio; a real channel adds retries. Where only MFSK gets through (24 Dec 2026,
/// −10 to −1 dB) it took 87 to 190 s, so 120 s ended links that worked. The
/// simulator keeps the 5 s default.
pub const RADIO_HELLO_TIMEOUT: Duration = Duration::from_secs(240);

#[derive(Clone, Debug)]
pub struct StationConfig {
    pub callsign: Callsign,
    pub endpoint: Endpoint,
    pub data_dir: PathBuf,
    pub bandwidth: Bandwidth,
    /// The largest incoming file, as it lands on disk (M4: 1 KiB..=1 MiB).
    pub max_file: u64,
    pub chunk: u32,
    pub auto_accept_files: bool,
    /// Where received files land; `None` is `data_dir/files`.
    pub receive_dir: Option<PathBuf>,
    /// Where prepared and incoming wire bytes wait; `None` is `data_dir/tmp`.
    pub tmp_dir: Option<PathBuf>,
    /// An unanswered incoming offer is declined after this (03: 2 min).
    pub offer_timeout: Duration,
    pub free_space: FreeSpace,
    pub hello_timeout: Duration,
    pub timeouts: Timeouts,
    /// The MCH/1 minor and capabilities sessions announce (M3c B1).
    pub proto_minor: u8,
    pub capabilities: Vec<String>,
    /// Mercury's busy detector, sent on attach (owner, 24 Nov: on by default).
    pub busy_detect: bool,
    /// Signed links: the key and the trusted list, read at each link start.
    pub signing: Option<crate::signing::SigningSource>,
    /// Passing on messages for others (relay/1): off unless set.
    pub relay: crate::session::relay::RelaySource,
}

impl StationConfig {
    /// The app's station defaults: BW2300, incoming files up to 64 KiB (M4)
    /// in 1 KiB chunks, never auto-accepted, a 2 min consent window, a 5 s
    /// HELLO wait.
    pub fn defaults(callsign: Callsign, endpoint: Endpoint, data_dir: &std::path::Path) -> Self {
        StationConfig {
            callsign,
            endpoint,
            data_dir: data_dir.to_path_buf(),
            bandwidth: Bandwidth::Bw2300,
            max_file: 64 * 1024,
            chunk: 1024,
            auto_accept_files: false,
            receive_dir: None,
            tmp_dir: None,
            offer_timeout: Duration::from_secs(120),
            free_space: FreeSpace::system(),
            hello_timeout: Duration::from_secs(5),
            timeouts: Timeouts::default(),
            proto_minor: mch_protocol::MINOR,
            capabilities: crate::session::default_capabilities(),
            busy_detect: true,
            signing: None,
            relay: Default::default(),
        }
    }
}

/// How much room a folder's drive has left. The app asks the system; tests
/// fix the answer.
type FreeSpaceFn = dyn Fn(&std::path::Path) -> std::io::Result<u64> + Send + Sync;

#[derive(Clone)]
pub struct FreeSpace(std::sync::Arc<FreeSpaceFn>);

impl FreeSpace {
    pub fn system() -> Self {
        FreeSpace(std::sync::Arc::new(|p| fs4::available_space(p)))
    }

    pub fn fixed(n: u64) -> Self {
        FreeSpace(std::sync::Arc::new(move |_| Ok(n)))
    }

    pub fn of(&self, p: &std::path::Path) -> std::io::Result<u64> {
        (self.0)(p)
    }
}

impl std::fmt::Debug for FreeSpace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FreeSpace(..)")
    }
}

/// Control-plane requests accepted while a session is running.
#[derive(Debug)]
pub enum StationRequest {
    /// DISCONNECT (graceful drain) or ABORT; the session ends on DISCONNECTED.
    Command(Command, tokio::sync::oneshot::Sender<Result<Ack, mercury_adapter::CommandError>>),
    /// Lab fault: close both sockets without telling the modem.
    DropSockets,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectInfo {
    pub source: String,
    pub dest: String,
    pub bandwidth: String,
    pub peer: String,
    pub initiator: bool,
    /// This side's call is a ping (chat extras): set by the caller before the
    /// session runs; never set on an answering station.
    pub ping: bool,
}

/// Raw control transcript entry for fixtures and run logs.
#[derive(Clone, Debug)]
pub struct TranscriptLine {
    pub t_ms: u128,
    pub generation: u64,
    pub line: String,
}

/// What the modem reports about the channel, tapped off the control stream
/// for the heard list, beacon gate and activity log. Observations are
/// advisory: the tap never blocks and never affects a session.
#[derive(Clone, Debug, PartialEq)]
pub enum Observation {
    /// `CQFRAME` as received by this modem.
    Cq {
        source: String,
        bw: String,
    },
    /// A CQ heard through MONITOR, with its SNR.
    MonitorCq(MonitorCq),
    /// A broadcast heard through MONITOR, with its S/N; it names no sender.
    MonitorBroadcast(MonitorBroadcast),
    Ptt(bool),
    /// The busy detector was started (or switched off) while attaching: the
    /// BUSY lines after this are its own, those before it are not.
    DetectorStarted,
    Busy(bool),
    Snr(f32),
    Buffer(u64),
    Pending,
    CancelPending,
    /// A line that is observable but not understood; the full line.
    Unknown(String),
}

/// Map a modem event to an observation (`None`: not an observation).
fn observation_of(ev: &AdapterEvent) -> Option<Observation> {
    let AdapterEvent::Control(c) = ev else { return None };
    Some(match c {
        ControlEvent::CqFrame { source, bandwidth } => {
            Observation::Cq { source: source.clone(), bw: bandwidth.clone() }
        }
        ControlEvent::Monitor(rest) => match parse_cq(rest) {
            Some(cq) => Observation::MonitorCq(cq),
            None => match parse_broadcast(rest) {
                Some(report) => Observation::MonitorBroadcast(report),
                None => Observation::Unknown(format!("MONITOR {rest}")),
            },
        },
        // Only Data2G names a broadcast's S/N this way.
        ControlEvent::BroadcastHeard { snr_db } => {
            Observation::MonitorBroadcast(MonitorBroadcast { mode: "Data2G".into(), snr_db: *snr_db })
        }
        ControlEvent::Ptt(b) => Observation::Ptt(*b),
        ControlEvent::Busy(b) => Observation::Busy(*b),
        ControlEvent::Sn(v) => match v.trim().parse::<f32>() {
            Ok(x) if x.is_finite() => Observation::Snr(x),
            _ => Observation::Unknown(format!("SN {v}")),
        },
        ControlEvent::Buffer(n) => Observation::Buffer(*n),
        ControlEvent::Pending => Observation::Pending,
        ControlEvent::CancelPending => Observation::CancelPending,
        ControlEvent::Unknown(l) => Observation::Unknown(l.clone()),
        _ => return None,
    })
}

/// PTT and BUSY readings that did not fit in the observer's channel: the
/// newest of each is kept and sent before anything else once there is room.
/// Dropped, a PTT OFF left the app thinking Mercury was still keyed (audit 2 M9).
#[derive(Debug, Default)]
pub struct Owed {
    ptt: Option<bool>,
    busy: Option<bool>,
    /// The S/N line just read, if a CQ may follow it.
    sn: Option<f32>,
}

/// Forward `ev` to the observer without ever waiting: a full or closed
/// channel counts a drop, except a PTT or BUSY reading, which is owed.
///
/// `sn_before_cq`: the modem gives a CQ's S/N in the line before it. The S/N
/// then follows the CQ as the monitor's second line would.
fn forward(
    observer: &Option<mpsc::Sender<Observation>>,
    dropped: &mut u64,
    owed: &mut Owed,
    sn_before_cq: bool,
    ev: &AdapterEvent,
) {
    let Some(tx) = observer else { return };
    if let Some(on) = owed.ptt {
        if tx.try_send(Observation::Ptt(on)).is_ok() {
            owed.ptt = None;
        }
    }
    if let Some(on) = owed.busy {
        if owed.ptt.is_none() && tx.try_send(Observation::Busy(on)).is_ok() {
            owed.busy = None;
        }
    }
    if let Some(o) = observation_of(ev) {
        let critical = match o {
            Observation::Ptt(on) => Some((true, on)),
            Observation::Busy(on) => Some((false, on)),
            _ => None,
        };
        // An owed reading goes first: a newer one of the same kind replaces it.
        let behind = match critical {
            Some((true, _)) => owed.ptt.is_some(),
            Some((false, _)) => owed.ptt.is_some() || owed.busy.is_some(),
            None => false,
        };
        if behind || tx.try_send(o).is_err() {
            match critical {
                Some((true, on)) => owed.ptt = Some(on),
                Some((false, on)) => owed.busy = Some(on),
                None => *dropped += 1,
            }
        }
    }
    let AdapterEvent::Control(c) = ev else { return };
    let sn = owed.sn.take();
    match (c, sn) {
        (ControlEvent::Sn(v), _) if sn_before_cq => owed.sn = v.trim().parse().ok().filter(|v: &f32| v.is_finite()),
        (ControlEvent::CqFrame { source, bandwidth }, Some(snr_db)) => {
            let cq = MonitorCq { from: source.clone(), bw: bandwidth.clone(), snr_db };
            if tx.try_send(Observation::MonitorCq(cq)).is_err() {
                *dropped += 1;
            }
        }
        _ => {}
    }
}

pub struct Station {
    pub cfg: StationConfig,
    pub store: Store,
    driver: ModemDriver,
    att: Option<Attachment>,
    /// Events that arrived while stale data was being discarded, for the next
    /// wait. A CONNECTED is always the last of them.
    early: VecDeque<AdapterEvent>,
    started: std::time::Instant,
    pub transcript: Vec<TranscriptLine>,
    pub ptt_events: u64,
    /// Observations lost because the observer channel was full or closed.
    pub observations_dropped: u64,
    observations_owed: Owed,
    observer: Option<mpsc::Sender<Observation>>,
    listen_mode: Option<u8>,
    /// The KISS command broadcasts go under; `None` until the modem names one.
    broadcast_command: Option<u8>,
    /// The modem's last answer to `TUNE ?`.
    tune_level: Option<f32>,
    /// The encryption switch last sent with `ENCRYPT` (`None`: never sent).
    encrypt: Option<bool>,
    /// With the switch on: false once Mercury said it cannot encrypt.
    can_encrypt: bool,
    /// The next session is held as clear whatever Mercury says: the switch was
    /// turned on after Mercury was last told.
    pub hold_next_link: bool,
    pub stale_bytes_discarded: u64,
    pub stale_tx_purged: u64,
    _lock: crate::lock::LockFile,
}

impl Station {
    pub fn open(cfg: StationConfig) -> Result<Self, StationError> {
        std::fs::create_dir_all(cfg.receive_dir.clone().unwrap_or_else(|| cfg.data_dir.join("files"))).ok();
        // MOD-02: the data root is ours alone before the store is opened.
        let lock = crate::lock::lock_data_root(&cfg.data_dir)?;
        let mut store = Store::open(&cfg.data_dir.join("station.db"))?;
        // A previous run may have ended mid-session (crash, kill, power):
        // anything that may have reached the modem is uncertain, never resent
        // on its own. Messages never handed to a session stay queued.
        let n = store.mark_in_flight_uncertain()?;
        if n > 0 {
            store.log_event("recovery", &format!("start-up: {n} message(s) marked uncertain"))?;
        }
        store.transfers_interrupt_unfinished()?;
        Ok(Station {
            encrypt: None,
            can_encrypt: true,
            hold_next_link: false,
            cfg,
            store,
            driver: ModemDriver::Mercury,
            att: None,
            early: VecDeque::new(),
            started: std::time::Instant::now(),
            transcript: Vec::new(),
            ptt_events: 0,
            observations_dropped: 0,
            observations_owed: Owed::default(),
            observer: None,
            listen_mode: None,
            broadcast_command: None,
            tune_level: None,
            stale_bytes_discarded: 0,
            stale_tx_purged: 0,
            _lock: lock,
        })
    }

    pub fn files_dir(&self) -> PathBuf {
        self.cfg.receive_dir.clone().unwrap_or_else(|| self.cfg.data_dir.join("files"))
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.cfg.tmp_dir.clone().unwrap_or_else(|| self.cfg.data_dir.join("tmp"))
    }

    pub fn is_attached(&self) -> bool {
        self.att.as_ref().is_some_and(|a| !a.client.is_closed())
    }

    /// A command went unanswered: Mercury's state is unknown, and only
    /// [`Station::recover`] makes the client usable again.
    pub fn needs_reattach(&self) -> bool {
        self.att.as_ref().is_some_and(|a| a.client.needs_reconcile())
    }

    pub fn generation(&self) -> u64 {
        self.att.as_ref().map(|a| a.client.generation()).unwrap_or(0)
    }

    /// Tap the modem's control stream (CQ, PTT, BUSY, SN, ...). Observations
    /// are sent with `try_send`; a full channel drops and counts them.
    pub fn set_observer(&mut self, tx: mpsc::Sender<Observation>) {
        self.observer = Some(tx);
    }

    /// The DATAC listen mode the modem accepted at attach (`Some(1)`), or
    /// `None` when it refused MODE (or has not been attached).
    pub fn listen_mode(&self) -> Option<u8> {
        self.listen_mode
    }

    /// The KISS command that carries a broadcast on this attachment. `None`:
    /// the modem gave us no port to broadcast on.
    pub fn broadcast_command(&self) -> Option<u8> {
        self.broadcast_command
    }

    /// The most a broadcast may carry now (`None`: listen mode unknown).
    pub fn broadcast_capacity(&self) -> Option<usize> {
        self.driver.adapter().broadcast_capacity(self.listen_mode)
    }

    fn note(&mut self, ev: &AdapterEvent) {
        let sn_before_cq = self.driver.adapter().sn_before_cq();
        forward(&self.observer, &mut self.observations_dropped, &mut self.observations_owed, sn_before_cq, ev);
        if let AdapterEvent::RawLine(l) = ev {
            let generation = self.generation();
            self.transcript.push(TranscriptLine {
                t_ms: self.started.elapsed().as_millis(),
                generation,
                line: l.clone(),
            });
            if self.transcript.len() > 20_000 {
                self.transcript.drain(..5_000);
            }
            if l == "PTT ON" {
                self.ptt_events += 1;
            }
        }
    }

    async fn cmd(&mut self, c: Command) -> Result<(), StationError> {
        let att = self.att.as_ref().ok_or(StationError::Detached)?;
        let wire = c.wire();
        self.transcript.push(TranscriptLine {
            t_ms: self.started.elapsed().as_millis(),
            generation: att.client.generation(),
            line: format!("> {}", wire.trim_end()),
        });
        match att.client.command(&c).await? {
            Ack::Ok => Ok(()),
            Ack::BroadcastPort(port) => {
                // KISS: the port goes in the high half of the command byte.
                self.broadcast_command = Some(port << 4);
                Ok(())
            }
            Ack::Tune(level) => {
                self.tune_level = level;
                Ok(())
            }
            Ack::Wrong => Err(StationError::Wrong(wire.trim_end().into())),
            Ack::Busy => Err(StationError::Wrong(format!("{} (a session is up)", wire.trim_end()))),
        }
    }

    /// Wait for a control event matching `f`, recording everything seen.
    async fn wait_for<F>(
        &mut self,
        what: &'static str,
        timeout: Duration,
        mut f: F,
    ) -> Result<ControlEvent, StationError>
    where
        F: FnMut(&ControlEvent) -> bool,
    {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let att = self.att.as_mut().ok_or(StationError::Detached)?;
            let ev = match self.early.pop_front() {
                Some(ev) => ev,
                None => match tokio::time::timeout_at(deadline, att.events.recv()).await {
                    Err(_) => return Err(StationError::Timeout(what)),
                    Ok(None) => return Err(StationError::ControlLost),
                    Ok(Some(ev)) => ev,
                },
            };
            self.note(&ev);
            match ev {
                AdapterEvent::Control(c) if f(&c) => return Ok(c),
                AdapterEvent::ControlClosed | AdapterEvent::ControlFault(_) => return Err(StationError::ControlLost),
                _ => {}
            }
        }
    }

    /// Attach and put the modem in the safe idle state.
    pub async fn attach(&mut self) -> Result<(), StationError> {
        self.attach_with_driver(self.driver).await
    }

    pub fn driver(&self) -> ModemDriver {
        self.driver
    }

    pub async fn attach_with_driver(&mut self, driver: ModemDriver) -> Result<(), StationError> {
        self.driver = driver;
        self.att = None;
        self.early.clear();
        let att = TncClient::attach_with_driver(&self.cfg.endpoint, self.cfg.timeouts, self.driver).await?;
        tracing::debug!("attach: connected to both ports");
        self.att = Some(att);
        self.early.clear();
        self.init_modem().await
    }

    /// Safe idle configuration on a fresh attachment.
    async fn init_modem(&mut self) -> Result<(), StationError> {
        let call = self.cfg.callsign.clone();
        let adapter = self.driver.adapter();
        for cmd in adapter.startup() {
            self.cmd(cmd).await?;
        }
        let my_call = Command::MyCall(call.clone());
        match (self.cmd(my_call.clone()).await, adapter.startup_disconnect_timeout()) {
            (Err(StationError::Wrong(_)), Some(timeout)) => {
                self.wait_for("startup DISCONNECTED", timeout, |e| *e == ControlEvent::Disconnected).await?;
                self.discard_stale_data(Duration::from_millis(150)).await;
                self.cmd(my_call).await?;
            }
            (result, _) => result?,
        }
        if adapter.awaits_registered_callsign() {
            let want = call.as_str();
            self.wait_for(
                "REGISTERED",
                Duration::from_secs(5),
                |e| matches!(e, ControlEvent::Registered(c) if c == want),
            )
            .await?;
        }
        tracing::debug!("attach: callsign configured");
        for cmd in adapter.idle(self.cfg.bandwidth) {
            self.cmd(cmd).await?;
        }
        self.listen_mode = None;
        self.broadcast_command = adapter.kiss_command();
        for cmd in adapter.optional_setup(self.cfg.busy_detect) {
            let mode = if let Command::Mode(mode) = &cmd { Some(*mode) } else { None };
            let detector = matches!(cmd, Command::BusyDetect(_));
            match self.cmd(cmd).await {
                Ok(()) => {
                    if mode.is_some() {
                        self.listen_mode = mode;
                    }
                    if detector {
                        self.detector_started();
                    }
                }
                Err(StationError::Wrong(_)) => {}
                Err(e) => return Err(e),
            }
        }
        if adapter.poll_buffer() {
            self.purge_stale_tx().await?;
        }
        self.store.log_event("modem", &format!("attached gen {}", self.generation()))?;
        Ok(())
    }

    /// Say that the detector starts over, in order with its BUSY lines.
    fn detector_started(&mut self) {
        self.observations_owed.busy = None;
        if let Some(tx) = &self.observer {
            if tx.try_send(Observation::DetectorStarted).is_err() {
                self.observations_dropped += 1;
            }
        }
    }

    /// Mercury keeps bytes written to its data port while no session is up
    /// and sends them as the first payload of the next session (observed in
    /// the M0 lab). If the idle modem reports queued TX bytes, ABORT discards
    /// them before any session can start. Returns the bytes found queued.
    pub async fn purge_stale_tx(&mut self) -> Result<u64, StationError> {
        self.att.as_ref().ok_or(StationError::Detached)?.client.query("BUFFER").await?;
        let queued =
            match self.wait_for("BUFFER", Duration::from_secs(3), |e| matches!(e, ControlEvent::Buffer(_))).await {
                Ok(ControlEvent::Buffer(n)) => n,
                _ => return Ok(0),
            };
        if queued > 0 {
            self.cmd(Command::Abort).await?;
            let _ = self
                .wait_for("DISCONNECTED after purge", Duration::from_secs(3), |e| *e == ControlEvent::Disconnected)
                .await;
            self.stale_tx_purged += queued;
            self.store.log_event("modem", &format!("idle modem had {queued} queued TX byte(s); purged with ABORT"))?;
        }
        Ok(queued)
    }

    /// Re-attach with bounded exponential backoff (1, 2, 4, 8, 15 s cap,
    /// +/-20% jitter), then quarantine any surviving RF session. Leaves the
    /// station receive-only: no automatic re-call, listen or resend.
    pub async fn recover(&mut self, max_attempts: u32) -> Result<(), StationError> {
        // Reopening these sockets could evict a replacement client.
        if !self.driver.adapter().auto_reconnect() {
            return Err(StationError::Detached);
        }
        self.att = None;
        self.early.clear();
        let n = self.store.mark_in_flight_uncertain()?;
        self.store.transfers_interrupt_unfinished()?;
        self.store.log_event("recovery", &format!("{n} message(s) marked uncertain"))?;
        let mut delay = 1.0f64;
        let mut last = None;
        for attempt in 0..max_attempts {
            // Sockets only: ABORT must be the first command. Mercury treats a
            // vanished host as a DISCONNECT and starts draining; a LISTEN OFF
            // during that drain releases the radio WITHOUT telling the peer
            // (observed in the M0 lab: peer waited ~235 s for its timeout).
            // ABORT sends one DISCONNECT frame, so the peer ends at once.
            let attached = match TncClient::attach_with_driver(&self.cfg.endpoint, self.cfg.timeouts, self.driver).await
            {
                Ok(att) => {
                    self.att = Some(att);
                    self.early.clear();
                    Ok(())
                }
                Err(e) => Err(StationError::from(e)),
            };
            let attached = match attached {
                Ok(()) => {
                    self.cmd(Command::Abort).await?;
                    let _ = self
                        .wait_for("post-recovery DISCONNECTED", Duration::from_secs(5), |e| {
                            *e == ControlEvent::Disconnected
                        })
                        .await;
                    let keyed = self.wait_teardown_keyed(Duration::from_secs(20)).await;
                    self.store.log_event("recovery", &format!("ABORT teardown frame keyed: {keyed}"))?;
                    self.init_modem().await
                }
                Err(e) => Err(e),
            };
            match attached {
                Ok(()) => {
                    let stale = self.discard_stale_data(Duration::from_millis(1500)).await;
                    self.stale_bytes_discarded += stale;
                    self.store.log_event(
                        "recovery",
                        &format!("discarded {stale} stale data byte(s) from the previous session"),
                    )?;
                    self.store.log_event("recovery", &format!("re-attached after {} attempt(s)", attempt + 1))?;
                    return Ok(());
                }
                Err(e) => last = Some(e),
            }
            let jitter = 0.8 + rand::random::<f64>() * 0.4;
            tokio::time::sleep(Duration::from_secs_f64(delay * jitter)).await;
            delay = (delay * 2.0).min(15.0);
        }
        Err(last.unwrap_or(StationError::Detached))
    }

    /// Send one CQ frame and return on the modem's OK. On Mercury it goes out
    /// on MFSK, like beacons and broadcasts; a Mercury without our patch
    /// refuses that, and sends it on DATAC16. Does not wait for PENDING or the
    /// end of the transmission, so an incoming CONNECTED is never consumed here.
    pub async fn cq(&mut self) -> Result<(), StationError> {
        let (source, bw) = (self.cfg.callsign.clone(), self.cfg.bandwidth);
        if self.driver == ModemDriver::Mercury {
            match self.cmd(Command::CqFrameMfsk { source: source.clone(), bw }).await {
                Err(StationError::Wrong(_)) if source.can_cq() => {
                    tracing::info!("this Mercury sends a CQ on DATAC16 only");
                }
                res => return res,
            }
        }
        self.cmd(Command::CqFrame { source, bw }).await
    }

    /// The modem's tuning carrier (M3b): a level, the query, or off. A WRONG
    /// is `StationError::Wrong` (no TUNE, out of range, or a link is up).
    /// A modem whose TUNE would change its transmit level for good is asked
    /// for that level first, and tunes at it instead of the one given.
    pub async fn tune(&mut self, arg: mercury_adapter::TuneArg) -> Result<(), StationError> {
        use mercury_adapter::TuneArg;
        let own_level = matches!(arg, TuneArg::Level(_)) && !self.driver.adapter().capabilities().tune_level;
        if !own_level {
            return self.cmd(Command::Tune(arg)).await;
        }
        self.tune_level = None;
        self.cmd(Command::Tune(TuneArg::Query)).await?;
        let level = self.tune_level.ok_or(StationError::NoTuneLevel)?;
        self.cmd(Command::Tune(TuneArg::Level(level))).await
    }

    /// Give Mercury the busy detector's settings; false if it refused them
    /// (a Mercury older than the commands). Not kept for later attaches.
    pub async fn set_busy_settings(&mut self, b: &BusySettings) -> Result<bool, StationError> {
        let mut levels = false;
        for order in b.level_orders() {
            if self.takes_all(order).await? {
                levels = true;
                break;
            }
        }
        Ok(levels && self.takes_all(b.times()).await?)
    }

    /// Send commands until one is refused; whether none was.
    async fn takes_all(&mut self, cmds: impl IntoIterator<Item = Command>) -> Result<bool, StationError> {
        for c in cmds {
            match self.cmd(c).await {
                Ok(()) => {}
                Err(StationError::Wrong(_)) => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }

    /// Turn Mercury's busy detector on or off now, and on later attaches.
    pub async fn set_busy_detect(&mut self, on: bool) -> Result<(), StationError> {
        self.cfg.busy_detect = on;
        self.cmd(Command::BusyDetect(on)).await
    }

    pub async fn set_listen(&mut self, on: bool) -> Result<(), StationError> {
        self.cmd(Command::Listen(on)).await
    }

    /// `ENCRYPT ON|OFF`: for the sessions made and answered until the next
    /// attach. Mercury follows its `OK` with the status; with the switch on, a
    /// modem that can only say `ENCRYPTION DISABLED` has `[crypto]` off and its
    /// links are in the clear. Send it only while not listening: the wait for
    /// the status would otherwise take an incoming CONNECTED.
    pub async fn set_encryption(&mut self, on: bool) -> Result<(), StationError> {
        if !self.modem_encrypts() {
            // The app does it, link by link: the modem is told nothing.
            self.encrypt = Some(on);
            return Ok(());
        }
        self.encrypt = Some(on);
        self.can_encrypt = true;
        self.cmd(Command::Encrypt(on)).await?;
        if !on {
            return Ok(());
        }
        // An earlier status can still be on its way: one READY settles it. A
        // modem that says nothing is left unknown, which holds the link.
        let mut wait = Duration::from_secs(5);
        let status = |e: &ControlEvent| matches!(e, ControlEvent::Encryption { .. });
        loop {
            match self.wait_for("the encryption status", wait, status).await {
                Ok(ControlEvent::Encryption { ready: true }) => {
                    self.can_encrypt = true;
                    return Ok(());
                }
                Ok(_) => {
                    self.can_encrypt = false;
                    wait = Duration::from_secs(1);
                }
                Err(StationError::Timeout(_)) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
    }

    /// The modem encrypts its links itself (Mercury); otherwise the app does.
    pub fn modem_encrypts(&self) -> bool {
        self.driver.adapter().capabilities().native_encryption
    }

    /// The switch as Mercury was last told it (`None`: never).
    pub fn encryption(&self) -> Option<bool> {
        self.encrypt
    }

    /// Where a link starts, before Mercury says what it is.
    fn link_state(&self) -> LinkState {
        if self.hold_next_link {
            return LinkState::HeldClear;
        }
        match self.encrypt {
            Some(true) if self.can_encrypt => LinkState::Unknown,
            Some(true) => LinkState::HeldClear,
            _ => LinkState::Plain,
        }
    }

    fn connect_info(&self, ev: ControlEvent) -> Result<ConnectInfo, StationError> {
        let ControlEvent::Connected { source, dest, bandwidth } = ev else { unreachable!() };
        let local = self.cfg.callsign.as_str();
        let (peer, initiator) = if source.eq_ignore_ascii_case(local) {
            (dest.clone(), true)
        } else if dest.eq_ignore_ascii_case(local) {
            (source.clone(), false)
        } else {
            return Err(StationError::NotOurSession { src: source, dest, local: local.into() });
        };
        // The normalised callsign is the peer's identity: upper case, any
        // suffix (/P, -1) kept. Anything else is refused before a session,
        // message or dedup key can exist.
        let peer = match Callsign::parse(&peer) {
            Ok(c) => c.as_str().to_string(),
            Err(_) => return Err(StationError::BadPeer(peer.chars().take(64).collect())),
        };
        Ok(ConnectInfo { source, dest, bandwidth, peer, initiator, ping: false })
    }

    /// Place a call and wait for CONNECTED (or DISCONNECTED = failed).
    pub async fn call(&mut self, peer: &Callsign, timeout: Duration) -> Result<ConnectInfo, StationError> {
        self.place_call(peer, timeout, false).await
    }

    /// As [`Self::call`], calling on MFSK like beacons and broadcasts (a
    /// ping). A Mercury without our patch, or another modem, calls as usual.
    pub async fn call_on_mfsk(&mut self, peer: &Callsign, timeout: Duration) -> Result<ConnectInfo, StationError> {
        let mfsk = self.driver == ModemDriver::Mercury;
        self.place_call(peer, timeout, mfsk).await
    }

    async fn place_call(
        &mut self,
        peer: &Callsign,
        timeout: Duration,
        mfsk: bool,
    ) -> Result<ConnectInfo, StationError> {
        // Anything still on the data port is from a link that has ended: it would
        // be read as the start of this one.
        self.discard_stale_data(Duration::from_millis(30)).await;
        let (mycall, theircall) = (self.cfg.callsign.clone(), peer.clone());
        let on_mfsk = Command::ConnectMfsk { mycall: mycall.clone(), theircall: theircall.clone() };
        let plain = Command::Connect { mycall, theircall };
        match self.cmd(if mfsk { on_mfsk } else { plain.clone() }).await {
            Err(StationError::Wrong(_)) if mfsk && self.cfg.callsign.can_call() => {
                tracing::info!("this Mercury starts every call on DATAC16");
                self.cmd(plain).await?;
            }
            res => res?,
        }
        let ev = match self
            .wait_for("CONNECTED", timeout, |e| {
                matches!(e, ControlEvent::Connected { .. } | ControlEvent::Disconnected)
            })
            .await
        {
            Ok(ev) => ev,
            Err(StationError::Timeout(w)) => {
                // Cancel the call; do not leave it running.
                let _ = self.cmd(Command::Disconnect).await;
                return Err(StationError::Timeout(w));
            }
            Err(e) => return Err(e),
        };
        if ev == ControlEvent::Disconnected {
            return Err(StationError::CallFailed);
        }
        self.connect_info(ev)
    }

    /// Stop a call that has not been answered: ABORT, then DISCONNECTED. If
    /// the link came up meanwhile, give its teardown frame a moment to key.
    pub async fn cancel_call(&mut self) -> Result<(), StationError> {
        self.cmd(Command::Abort).await?;
        let _ = self.wait_for("DISCONNECTED", Duration::from_secs(5), |e| *e == ControlEvent::Disconnected).await;
        self.wait_teardown_keyed(Duration::from_secs(2)).await;
        Ok(())
    }

    pub async fn wait_incoming(&mut self, timeout: Duration) -> Result<ConnectInfo, StationError> {
        let ev = self.wait_for("incoming CONNECTED", timeout, |e| matches!(e, ControlEvent::Connected { .. })).await?;
        self.connect_info(ev)
    }

    /// Graceful disconnect: Mercury drains queued data first (may take minutes).
    pub async fn disconnect(&mut self, timeout: Duration) -> Result<(), StationError> {
        self.cmd(Command::Disconnect).await?;
        self.wait_for("DISCONNECTED", timeout, |e| *e == ControlEvent::Disconnected).await?;
        Ok(())
    }

    /// After `run_session` returns: when the application session ended but the
    /// link may still be up (no HELLO, a protocol or storage error, commands
    /// closed), end the link too: a graceful DISCONNECT, then ABORT if it does
    /// not finish within `timeout`. Otherwise the peer would sit on a live link
    /// that no session serves. Any other end means the link is already gone.
    pub async fn end_link_after(&mut self, end: &SessionEnd, timeout: Duration) -> Result<(), StationError> {
        match end {
            SessionEnd::HelloTimeout | SessionEnd::Protocol(_) | SessionEnd::CommandsClosed => {
                match self.disconnect(timeout).await {
                    Err(StationError::Timeout(_)) => self.abort().await,
                    other => other,
                }
            }
            _ => Ok(()),
        }
    }

    /// Abort discards queued modem data; RF may continue briefly.
    pub async fn abort(&mut self) -> Result<(), StationError> {
        self.cmd(Command::Abort).await?;
        let _ = self.wait_for("DISCONNECTED", Duration::from_secs(5), |e| *e == ControlEvent::Disconnected).await;
        self.wait_teardown_keyed(Duration::from_secs(20)).await;
        Ok(())
    }

    /// After ABORT, Mercury reports DISCONNECTED at once but keys its single
    /// DISCONNECT frame later, in its next slot. A LISTEN OFF (or other
    /// radio-releasing command) before that frame is on the air cancels it and
    /// strands the peer until its ~240 s timeout (observed in the M0 lab).
    /// Wait for that PTT ON → PTT OFF cycle, bounded by `max`. Returns whether
    /// it was seen; on timeout the caller proceeds (conservative fallback).
    pub async fn wait_teardown_keyed(&mut self, max: Duration) -> bool {
        if !self.driver.adapter().wait_for_ptt() {
            return false;
        }
        if self.wait_for("teardown PTT ON", max, |e| *e == ControlEvent::Ptt(true)).await.is_err() {
            return false;
        }
        self.wait_for("teardown PTT OFF", Duration::from_secs(35), |e| *e == ControlEvent::Ptt(false)).await.is_ok()
    }

    /// Read and discard data-socket bytes until `quiet` passes with none.
    /// Bytes outside an application session never reach a decoder. A link that
    /// comes up meanwhile ends it: what follows is that link's own data, its
    /// HELLO first, and without that both stations would wait for each other.
    pub async fn discard_stale_data(&mut self, quiet: Duration) -> u64 {
        let Some(att) = self.att.as_mut() else { return 0 };
        let linked = |ev: &AdapterEvent| matches!(ev, AdapterEvent::Control(ControlEvent::Connected { .. }));
        if self.early.back().is_some_and(linked) {
            return 0;
        }
        let mut buf = [0u8; 4096];
        let mut n_total = 0u64;
        let mut deadline = tokio::time::Instant::now() + quiet;
        // The two ports are read by different tasks, so data can be seen before
        // the CONNECTED sent ahead of it: the first bytes wait out `quiet`.
        let mut waited = false;
        loop {
            tokio::select! {
                biased;
                ev = att.events.recv() => {
                    let Some(ev) = ev else { break };
                    let up = linked(&ev);
                    self.early.push_back(ev);
                    if up {
                        break;
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    // Quiet, unless there are bytes that were waiting it out.
                    match att.data.try_read(&mut buf) {
                        Ok(n) if n > 0 => n_total += n as u64,
                        _ => break,
                    }
                    waited = true;
                    deadline = tokio::time::Instant::now() + quiet;
                }
                ready = att.data.readable(), if waited => {
                    if ready.is_err() {
                        break;
                    }
                    match att.data.try_read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            n_total += n as u64;
                            deadline = tokio::time::Instant::now() + quiet;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                }
            }
        }
        n_total
    }

    /// Drop the sockets without telling the modem (simulates a host crash).
    pub fn drop_sockets(&mut self) {
        self.att = None;
        self.early.clear();
    }

    /// Run one MCH/1 session on the established link. Returns when the link
    /// or the application session ends.
    pub async fn run_session(
        &mut self,
        info: &ConnectInfo,
        cmds: &mut mpsc::Receiver<SessionCommand>,
        reqs: &mut mpsc::Receiver<StationRequest>,
        events: mpsc::UnboundedSender<SessionEvent>,
    ) -> SessionEnd {
        let generation = self.generation();
        let (signing, signing_warning) = self.cfg.signing.as_ref().map(|s| s.for_peer(&info.peer)).unwrap_or_default();
        if let Some(reason) = signing_warning {
            let _ = events.send(SessionEvent::PeerSendRefused { what: "link signature", reason });
        }
        let mut capabilities = self.cfg.capabilities.clone();
        let adapter = self.driver.adapter();
        if !adapter.capabilities().files {
            capabilities.retain(|c| c != mch_protocol::CAP_FILE);
        } else if adapter.supports_file_resume() && capabilities.iter().any(|c| c == mch_protocol::CAP_FILE) {
            capabilities.push(mch_protocol::CAP_FILE_RESUME.into());
        }
        if adapter.prefers_compact_hello_ack() {
            capabilities.push(mch_protocol::CAP_COMPACT_HELLO_ACK.into());
        }
        let mut link = self.link_state();
        let (mut seal, mut hold_reason) = (None, None);
        if link == LinkState::Unknown && !self.modem_encrypts() {
            seal = self.cfg.signing.as_ref().and_then(|s| s.seal_keys(&info.peer));
            if seal.is_some() {
                capabilities.push(mch_protocol::CAP_SEAL.into());
            } else {
                link = LinkState::HeldClear;
                hold_reason = Some(HoldReason::NoKey);
            }
        }
        let scfg = SessionConfig {
            link,
            local_call: self.cfg.callsign.as_str().into(),
            peer_call: info.peer.clone(),
            generation,
            files_dir: self.files_dir(),
            tmp_dir: self.tmp_dir(),
            max_file: self.cfg.max_file,
            chunk: self.cfg.chunk,
            auto_accept_files: self.cfg.auto_accept_files,
            offer_timeout: self.cfg.offer_timeout,
            free_space: self.cfg.free_space.clone(),
            hello_timeout: self.cfg.hello_timeout,
            nominal_bps: crate::files::pace::nominal_rate(self.cfg.bandwidth),
            proto_minor: self.cfg.proto_minor,
            capabilities,
            outgoing: info.initiator,
            ping: info.ping && info.initiator,
            link_line_wait: crate::session::LINK_LINE_WAIT,
            signing,
            relay: self.cfg.relay.clone(),
            seal,
            hold_reason,
        };
        let Some(att) = self.att.as_mut() else { return SessionEnd::ControlLost };
        let (sig_tx, mut sig_rx) = mpsc::channel(256);
        let started = self.started;
        let transcript = &mut self.transcript;
        let ptt = &mut self.ptt_events;
        let observer = &self.observer;
        let dropped = &mut self.observations_dropped;
        let owed = &mut self.observations_owed;
        let events_rx = &mut att.events;
        let data = &mut att.data;
        let client = &att.client;
        let session = Session::new(scfg, &mut self.store, events);
        let halt = session.halt_flag();

        // Forward control events into modem signals while the session runs.
        let pump = async {
            let mut poll = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    ev = events_rx.recv() => {
                        let Some(ev) = ev else { let _ = sig_tx.send(ModemSignal::ControlLost).await; break };
                        forward(observer, dropped, owed, adapter.sn_before_cq(), &ev);
                        match &ev {
                            AdapterEvent::RawLine(l) => {
                                transcript.push(TranscriptLine { t_ms: started.elapsed().as_millis(), generation, line: l.clone() });
                                if l == "PTT ON" { *ptt += 1; }
                            }
                            AdapterEvent::Control(ControlEvent::Buffer(n)) => { let _ = sig_tx.send(ModemSignal::Buffer(*n)).await; }
                            AdapterEvent::Control(ControlEvent::Disconnected) => { let _ = sig_tx.send(ModemSignal::Disconnected).await; break }
                            AdapterEvent::Control(ControlEvent::LinkSecurity { encrypted }) => { let _ = sig_tx.send(ModemSignal::LinkSecurity(*encrypted)).await; }
                            AdapterEvent::ControlClosed | AdapterEvent::ControlFault(_) => { let _ = sig_tx.send(ModemSignal::ControlLost).await; break }
                            _ => {}
                        }
                    }
                    _ = poll.tick(), if self.driver.adapter().poll_buffer() => { let _ = client.query("BUFFER").await; }
                    r = reqs.recv() => match r {
                        Some(StationRequest::Command(c, reply)) => {
                            if matches!(c, Command::Abort) {
                                // Ahead of ABORT, so nothing queued follows it (M12).
                                halt.store(true, std::sync::atomic::Ordering::SeqCst);
                            }
                            transcript.push(TranscriptLine { t_ms: started.elapsed().as_millis(), generation, line: format!("> {}", c.wire().trim_end()) });
                            let res = client.command(&c).await;
                            // A hang-up this client cannot get through (this or an
                            // earlier command went unanswered) would leave the link
                            // up: drop the sockets, and the recovery's ABORT ends it.
                            let lost = matches!(res, Err(mercury_adapter::CommandError::Timeout | mercury_adapter::CommandError::NeedsReconcile));
                            let hang_up = matches!(c, Command::Disconnect | Command::Abort);
                            let _ = reply.send(res);
                            if lost && hang_up {
                                return true;
                            }
                        }
                        Some(StationRequest::DropSockets) => return true,
                        None => std::future::pending::<()>().await,
                    }
                }
            }
            std::future::pending::<bool>().await
        };
        let end = tokio::select! {
            end = session.run(data, cmds, &mut sig_rx) => end,
            _drop = pump => SessionEnd::LocalDrop,
        };
        if end == SessionEnd::LocalDrop {
            // The session future is dropped here; record truthful states.
            self.session_dropped();
            self.att = None;
            self.early.clear();
        }
        end
    }

    /// A session's future was dropped before its own cleanup ran (the
    /// sockets were dropped, or the station is stopping mid-session): what
    /// was in flight is uncertain and unfinished transfers are interrupted.
    pub fn session_dropped(&mut self) {
        let _ = self.store.mark_in_flight_uncertain();
        let _ = self.store.transfers_interrupt_unfinished();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ptt(on: bool) -> AdapterEvent {
        AdapterEvent::Control(ControlEvent::Ptt(on))
    }

    /// Audit 2 M9: a PTT reading that meets a full observer channel is not
    /// lost: the newest is sent first once there is room.
    #[test]
    fn a_ptt_off_that_meets_a_full_channel_is_sent_later() {
        let (tx, mut rx) = mpsc::channel(1);
        let observer = Some(tx);
        let (mut dropped, mut owed) = (0u64, Owed::default());
        forward(&observer, &mut dropped, &mut owed, false, &ptt(true));
        forward(&observer, &mut dropped, &mut owed, false, &ptt(false)); // the channel is full
        assert!(matches!(rx.try_recv(), Ok(Observation::Ptt(true))));
        // Anything next, even a line that is not an observation, lets it through.
        forward(&observer, &mut dropped, &mut owed, false, &AdapterEvent::RawLine("BUFFER 0".into()));
        assert!(matches!(rx.try_recv(), Ok(Observation::Ptt(false))), "the PTT OFF was lost");
        assert_eq!(dropped, 0);
    }

    /// VARA HF and XARA give a CQ's S/N in the line before it; an S/N from
    /// anything else is not the CQ's.
    #[test]
    fn the_sn_line_just_before_a_cq_is_its_snr() {
        let (tx, mut rx) = mpsc::channel(16);
        let observer = Some(tx);
        let (mut dropped, mut owed) = (0u64, Owed::default());
        let sn = AdapterEvent::Control(ControlEvent::Sn("7.5".into()));
        let cq = AdapterEvent::Control(ControlEvent::CqFrame { source: "W1AW".into(), bandwidth: "2300".into() });
        let mut snr_of = |sn_before_cq: bool, events: &[&AdapterEvent]| {
            for ev in events {
                forward(&observer, &mut dropped, &mut owed, sn_before_cq, ev);
            }
            let mut found = None;
            while let Ok(o) = rx.try_recv() {
                if let Observation::MonitorCq(m) = o {
                    found = Some((m.from, m.snr_db));
                }
            }
            found
        };
        assert_eq!(snr_of(true, &[&sn, &AdapterEvent::RawLine("CQFRAME".into()), &cq]), Some(("W1AW".into(), 7.5)));
        assert_eq!(snr_of(true, &[&cq]), None, "used once");
        assert_eq!(snr_of(true, &[&sn, &ptt(true), &cq]), None, "something came between");
        assert_eq!(snr_of(false, &[&sn, &cq]), None, "Mercury's MONITOR line has it");
    }
}
