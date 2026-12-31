//! The actor's side of rig control (M3b design §7.1): it owns the rigctld
//! client task, checks every change against the gate at the moment it is
//! forwarded, holds a call while a frequency change is in flight, feeds the
//! policy what the client and Mercury report, and carries out its actions.

use super::wait::Waiting;
use super::{conflict, storage, App};
use crate::app::bandscope::{BandScope, Setup};
use crate::app::broadcast::BroadcastKind;
use crate::app::contract::{AppError, CommandOk};
use crate::app::discovery::Reading;
use crate::app::events::{AppEvent, ModemState};
use crate::app::modem::{ModemCmd, TuneResult};
use crate::app::rig::{
    rig_gate, Activity, OwnerCheck, RigAction, RigBanner, RigChange, RigPolicy, RigRefusal, RigTestStep, TuneView,
    TxLevelResult, RIG_SOURCE,
};
use crate::app::rigconfig::{
    mercury_ptt_for, ptt_echo_matches, rig_key, rigctld_spec_for, BandLevels, FreqControl, HamlibModelView, RigConfig,
    TUNE_RANGE,
};
use crate::app::telemetry::Tuning;
use crate::band::{band_for, BANDS};
use mc_storage::now_utc;
use mercury_adapter::cat::server::TxLimitEvent;
use mercury_adapter::flrig::FlrigClient;
use mercury_adapter::rigctl::{
    find_rigctld, parse_model_list, probe, Before, DaemonState, Level, PollRate, RigCaps, RigClient, RigClientCmd,
    RigLink, RigMsg, RigReply, RigRequest, RigctldDaemon, LOG_LINES,
};
use mercury_adapter::telemetry::{RadioList, TelemetryCmd, TelemetryMsg};
use mercury_adapter::{Callsign, TuneArg};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{self, UnboundedReceiver};
use tokio::task::AbortHandle;
use tokio::time::Instant;

/// A rig reading this fresh is the heard list's and the logbook's frequency.
pub const RIG_FRESH: Duration = Duration::from_secs(2);
/// The longest a call waits for a frequency change already sent to the rig.
pub const CALL_HOLD: Duration = Duration::from_secs(1);
/// How long a CQ, beacon, broadcast or Tune waits for the radio to take
/// data mode before it is given up.
pub const DATA_MODE_HOLD: Duration = Duration::from_secs(3);
/// The data mode set before IonHamChat transmits when Settings names none:
/// Mercury's audio goes out on upper sideband, and on a voice mode the radio
/// sends its microphone (owner, 30 Nov). Settings → Rig "Data mode" chooses
/// another (audit 2 L8).
const DATA_MODE: &str = "PKTUSB";

/// The modes the modem's signal goes through, and its width in Hz.
const MODEM_MODES: [&str; 4] = ["PKTUSB", "PKTLSB", "USB", "LSB"];
const MODEM_WIDTH_HZ: i32 = 2300;
/// Asked for when the radio's default would cut the modem's signal. Hamlib
/// gives a radio without this width its widest data filter.
const WIDE_PASSBAND_HZ: i32 = 3000;
/// Rig events at most this often; the snapshot always has the latest.
pub const RIG_EVENT_GAP: Duration = Duration::from_millis(500);
/// The last frequency is stored at most this often.
pub const LAST_SAVE_GAP: Duration = Duration::from_secs(5);
/// How long Mercury has to confirm a new TX level in its status (RIG-04).
pub const TX_LEVEL_CONFIRM: Duration = Duration::from_secs(5);
/// Two levels this close are the same.
pub const TX_LEVEL_TOLERANCE: f32 = 0.01;
/// How long each step of the Settings link test may take.
pub const RIG_TEST_TIMEOUT: Duration = Duration::from_secs(3);

/// IonHamChat stops Tune after this (RIG-05); the modem's own stop is 60 s.
pub const TUNE_LIMIT: Duration = Duration::from_secs(30);

/// Highest frequency a rig change may ask for (6 m tops out at 54 MHz).
pub const MAX_FREQ_HZ: u64 = 60_000_000;

/// Mercury's PTT setting is not sent again sooner than this (its
/// radio_list follows a change, and it answers a refused one with an error).
pub const PTT_RESEND_GAP: Duration = Duration::from_secs(10);
/// Tries at one PTT setting Mercury has not taken before giving up on it
/// (owner's log, 29 Nov: each try hung Mercury and dropped the UI link, and
/// every reconnect sent it again).
const PTT_TRIES: u8 = 2;
const PTT_GAVE_UP: &str = "Mercury did not take the PTT setting after 2 tries: not sent again until the rig \
                           settings are saved. Mercury's log (mercury.log) says why.";

/// Where IonHamChat's own rigctld listens (M3b.1 §5.3).
pub const MANAGED_LISTEN: &str = "127.0.0.1:4532";
/// How long `rigctld -l` may take.
pub const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// Pass what built-in radio control's time limit does to the rig channel,
/// until the engine is released.
pub(super) async fn forward_tx_limit(mut events: UnboundedReceiver<TxLimitEvent>, out: mpsc::Sender<RigMsg>) {
    while let Some(e) = events.recv().await {
        if out.send(RigMsg::TxLimit(e)).await.is_err() {
            return;
        }
    }
}

/// The frequency shown for the rig's dial reading: dial + offset (M3b.1 §5.1).
pub fn to_display(dial: u64, offset_hz: i32) -> u64 {
    (dial as i64).saturating_add(i64::from(offset_hz)).max(0) as u64
}

/// The dial frequency for a frequency shown: shown - offset; refused below 1 Hz.
pub fn to_dial(shown: u64, offset_hz: i32) -> Result<u64, AppError> {
    let dial = (shown as i64).saturating_sub(i64::from(offset_hz));
    if dial < 1 {
        return Err(invalid("frequency", "With the frequency offset, that is below 0 Hz on the radio's dial"));
    }
    if dial as u64 > MAX_FREQ_HZ {
        return Err(invalid("frequency", "With the frequency offset, that is above 60 MHz on the radio's dial"));
    }
    Ok(dial as u64)
}

/// How long quitting waits for the modem IonHamChat started to go.
const MODEM_STOP_WAIT: Duration = Duration::from_secs(6);

/// The built-in CAT engine's task. Stopping it is graceful and awaited by
/// whoever needs the radio's port next: the receiver of [`CatEngine::stop`]
/// answers once the radio is unkeyed and its port is closed. Dropping it stops
/// the engine too, without anyone waiting.
struct CatEngine {
    /// Why the radio's port is not open, while it is not.
    closed: Arc<std::sync::Mutex<Option<String>>>,
    stop: Option<tokio::sync::oneshot::Sender<tokio::sync::oneshot::Sender<()>>>,
}

impl CatEngine {
    fn stop(mut self) -> tokio::sync::oneshot::Receiver<()> {
        let (ack, done) = tokio::sync::oneshot::channel();
        if let Some(s) = self.stop.take() {
            let _ = s.send(ack);
        }
        done
    }
}

/// The CAT log's own lines: the rig link's errors, and what the built-in radio
/// control sent and heard.
#[derive(Clone, Default)]
struct CatLog(Arc<std::sync::Mutex<VecDeque<String>>>);

impl CatLog {
    fn note(&self, line: &str) {
        let mut l = self.0.lock().unwrap();
        if l.len() == LOG_LINES {
            l.pop_front();
        }
        l.push_back(format!("{} {line}", now_utc()));
    }

    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().cloned().collect()
    }
}

/// The wait before a radio's port that did not open is tried again.
const ENGINE_RETRY: Duration = Duration::from_secs(3);

/// Open the radio's port and start IonHamChat's own CAT engine on it.
async fn start_engine(
    radio: mercury_adapter::cat::file::Radio,
    port: &str,
    baud: u32,
    listen: std::net::SocketAddr,
    stop_owed: bool,
    limit_out: mpsc::Sender<RigMsg>,
    scope: Option<mercury_adapter::cat::scope::ScopeLink>,
    log: CatLog,
) -> Result<mercury_adapter::cat::server::CatServer, String> {
    use mercury_adapter::cat::{serial::SerialRadio, server};
    let path = port.to_string();
    let opened = tokio::task::spawn_blocking(move || SerialRadio::open(&path, baud)).await;
    let line = opened.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    let line =
        line.on_reopen([radio.start.clone(), radio.ptt_off.clone()].concat()).logged(Box::new(move |l| log.note(&l)));
    let mut engine = server::Engine::new(radio, Box::new(line));
    tokio::spawn(forward_tx_limit(engine.limit_events(), limit_out));
    if stop_owed {
        engine.owe_stop();
    }
    if let Some(link) = scope {
        engine = tokio::task::spawn_blocking(move || engine.with_scope(link)).await.map_err(|e| e.to_string())?;
    }
    server::CatServer::start(listen, engine).await.map_err(|e| e.to_string())
}

struct AbortOnDrop(AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A call held until the frequency change before it reaches the rig.
/// A transmission waiting for the radio to take data mode.
pub(super) enum HeldTx {
    Broadcast { kind: BroadcastKind, payload: Vec<u8> },
    Tune,
}

pub(super) struct HeldCall {
    peer: Callsign,
    before: ModemState,
    until: Instant,
}

/// The last tuning, restored on startup when the operator opts in (RIG-03).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LastTuning {
    freq_hz: u64,
    mode: Option<String>,
    passband_hz: Option<i32>,
}

/// Mercury's tuning carrier, as the actor tracks it.
/// How soon a `TUNE OFF` that did not go out, or was refused, is sent again.
const TUNE_OFF_RETRY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct TuneState {
    supported: Option<bool>,
    pub(super) active: bool,
    level: Option<f32>,
    /// When IonHamChat stops it, and that wall-clock time for the UI.
    until: Option<(Instant, String)>,
    off_sent: bool,
    /// A `TUNE OFF` that did not go out or was refused: sent again then
    /// (audit 2 H3). Tune stays shown on meanwhile, as the carrier may be.
    off_retry: Option<Instant>,
    shown: Option<TuneView>,
}

impl TuneState {
    pub(super) fn view(&self) -> TuneView {
        TuneView {
            supported: self.supported,
            active: self.active,
            ends_utc: self.until.as_ref().map(|u| u.1.clone()),
            level_dbfs: self.level.unwrap_or(TuneView::default().level_dbfs),
        }
    }

    fn stopped(&mut self) {
        self.active = false;
        self.until = None;
        self.off_sent = false;
        self.off_retry = None;
    }
}

pub(super) struct RigSide {
    pub(super) policy: RigPolicy,
    profile_id: Option<String>,
    tx: Option<mpsc::Sender<RigClientCmd>>,
    task: Option<AbortOnDrop>,
    /// A new client's message stream, for the actor loop to take.
    pub(super) inbox: Option<mpsc::Receiver<RigMsg>>,
    pub(super) inbox_new: bool,
    rate: Option<PollRate>,
    seq: u64,
    /// Changes sent and not yet answered; a call waits for all of them.
    in_flight: Vec<(u64, RigChange)>,
    /// The one PTT-off sent after a recovery, until the rig answers it.
    ptt_off: Option<u64>,
    held_call: Option<HeldCall>,
    /// A transmission waiting for data mode, and until when.
    held_tx: Option<(HeldTx, Instant)>,
    dirty: bool,
    emitted_at: Option<Instant>,
    restore_pending: bool,
    last_saved: Option<LastTuning>,
    last_saved_at: Option<Instant>,
    /// The rig settings the link runs on.
    cfg: RigConfig,
    /// Commands for the modem's telemetry client (set_tx_gain), if it has one.
    pub(super) tele_tx: Option<mpsc::Sender<TelemetryCmd>>,
    /// Mercury's last `radio_list`, for the two-owner check.
    radio_list: Option<RadioList>,
    /// The band the rig was last on, and a TX level waiting to be applied.
    band: Option<String>,
    tx_pending: Option<(String, f32)>,
    /// A TX level sent, awaiting Mercury's status: (band, dB, deadline).
    tx_wait: Option<(String, f32, Instant)>,
    pub(super) tune: TuneState,
    tune_limit: Duration,
    /// The simulator's fake rigctld, while the simulator runs.
    sim: Option<std::net::SocketAddr>,
    /// IonHamChat's own rigctld, and the task forwarding what it does.
    daemon: Option<RigctldDaemon>,
    daemon_bridge: Option<AbortOnDrop>,
    /// IonHamChat's own CAT engine, while a profile uses one (it owns the radio's port).
    cat_engine: Option<CatEngine>,
    /// The radio's own spectrum, through that engine.
    pub(super) band_scope: BandScope,
    /// The rigctld program (tests); `None`: look for it.
    rigctld_program: Option<Option<PathBuf>>,
    managed_listen: SocketAddr,
    /// The active profile is built-in (M5 §5.4): its own rigctld is the
    /// bundled one, on the profile's port, and never one already running.
    pub(super) builtin: Option<BuiltInRig>,
    /// IonHamChat's own rig link errors, for the CAT log.
    cat_log: CatLog,
    /// Mercury's PTT setting, last sent (and when): not sent again until
    /// Mercury's radio_list has had time to answer it.
    ptt_sent: Option<(TelemetryCmd, Instant)>,
    /// How often `ptt_sent` has been sent without Mercury taking it.
    ptt_tries: u8,
    /// The PTT setting Mercury last refused, and how often in a row. Its
    /// radio_list does not count as taken then: 1.9.29 lists a device that
    /// did not open.
    ptt_refused: Option<(TelemetryCmd, u8)>,
    /// Mercury's PTT should change, but the station was busy.
    ptt_deferred: bool,
}

/// A built-in profile's rigctld: the bundle it comes from and where it listens.
#[derive(Debug, Clone)]
pub(super) struct BuiltInRig {
    pub bundle: Option<crate::bundle::Bundle>,
    pub listen: SocketAddr,
}

impl RigSide {
    /// The port Mercury says that its radio is on.
    pub(super) fn mercurys_port(&self) -> Option<&str> {
        self.radio_list.as_ref().map(|r| r.device_path.as_str())
    }

    /// Where IonHamChat's own rigctld listens for the active profile.
    pub(super) fn listen(&self) -> SocketAddr {
        self.builtin.as_ref().map_or(self.managed_listen, |b| b.listen)
    }

    /// The port IonHamChat's own rigctld or built-in radio control holds now.
    pub(super) fn own_port(&self) -> Option<u16> {
        (self.daemon.is_some() || self.cat_engine.is_some()).then(|| self.listen().port())
    }

    pub(super) fn with_options(
        limit: Option<Duration>,
        rigctld_program: Option<Option<PathBuf>>,
        managed_listen: Option<SocketAddr>,
    ) -> RigSide {
        RigSide {
            tune_limit: limit.unwrap_or(TUNE_LIMIT),
            rigctld_program,
            managed_listen: managed_listen.unwrap_or_else(|| MANAGED_LISTEN.parse().unwrap()),
            ..RigSide::default()
        }
    }

    fn cat_note(&mut self, line: String) {
        self.cat_log.note(&line);
    }

    /// The rigctld to start: the test's, else on the PATH or in `hamlib_dir`.
    fn rigctld_program(&self, hamlib_dir: &str) -> Option<PathBuf> {
        match &self.rigctld_program {
            Some(p) => p.clone(),
            None => {
                let dir = hamlib_dir.trim();
                find_rigctld((!dir.is_empty()).then(|| std::path::Path::new(dir)))
            }
        }
    }
}

impl Default for RigSide {
    fn default() -> Self {
        RigSide {
            policy: RigPolicy::new(false),
            profile_id: None,
            tx: None,
            task: None,
            inbox: None,
            inbox_new: false,
            rate: None,
            seq: 0,
            in_flight: Vec::new(),
            ptt_off: None,
            held_call: None,
            held_tx: None,
            dirty: false,
            emitted_at: None,
            restore_pending: false,
            last_saved: None,
            last_saved_at: None,
            cfg: RigConfig::default(),
            tele_tx: None,
            radio_list: None,
            band: None,
            tx_pending: None,
            tx_wait: None,
            tune: TuneState { shown: Some(TuneView::default()), ..TuneState::default() },
            tune_limit: TUNE_LIMIT,
            sim: None,
            daemon: None,
            daemon_bridge: None,
            cat_engine: None,
            band_scope: BandScope::default(),
            rigctld_program: None,
            managed_listen: MANAGED_LISTEN.parse().unwrap(),
            builtin: None,
            cat_log: CatLog::default(),
            ptt_sent: None,
            ptt_tries: 0,
            ptt_refused: None,
            ptt_deferred: false,
        }
    }
}

/// Does Mercury key through the rigctld IonHamChat reads (RIG-01; design §2.11)?
fn owner_check(cfg: &RigConfig, rl: Option<&RadioList>, managed: SocketAddr) -> OwnerCheck {
    let Some(rl) = rl else { return OwnerCheck::Unknown };
    let ours = match cfg.freq_control {
        FreqControl::ExternalRigctld => format!("{}:{}", cfg.external.host, cfg.external.port),
        FreqControl::ManagedRigctld | FreqControl::CatFile => managed.to_string(),
        FreqControl::Flrig | FreqControl::None => return OwnerCheck::Ok,
    };
    if rl.ptt_method != "hamlib" {
        return OwnerCheck::Ok;
    }
    let norm = |a: &str| a.trim().replace("localhost", "127.0.0.1");
    match rl.selected_model {
        Some(2) if norm(&rl.device_path) == norm(&ours) => OwnerCheck::Ok,
        Some(2) => OwnerCheck::Warn {
            reason: format!(
                "Mercury keys through the rigctld at {}, IonHamChat reads the one at {ours}: the PTT check only works if both reach the same rigctld",
                rl.device_path
            ),
        },
        Some(model) => OwnerCheck::Refused {
            reason: format!(
                "Mercury keys the radio through its own CAT connection (Hamlib model {model} on {}), so the CAT port would have two owners: set the PTT in Mercury to Hamlib model 2 (rigctld) at {ours}",
                rl.device_path
            ),
        },
        None => OwnerCheck::Warn { reason: "Mercury keys through Hamlib, but which rig it uses could not be read".into() },
    }
}

fn refused(r: crate::app::rig::RigRefusal) -> AppError {
    AppError::Refused { reason: r.key(), message: r.message().to_string() }
}

fn invalid(field: &str, message: &str) -> AppError {
    AppError::Validation { errors: crate::app::chat::field(field, message) }
}

fn request_for(change: &RigChange) -> Option<RigRequest> {
    Some(match change {
        RigChange::Frequency { hz } => RigRequest::SetFreq(*hz),
        RigChange::Mode { mode, passband_hz } => RigRequest::SetMode { mode: mode.clone(), passband_hz: *passband_hz },
        RigChange::Vfo { vfo } => RigRequest::SetVfo(vfo.clone()),
        RigChange::Split { on, tx_vfo } => RigRequest::SetSplit { on: *on, tx_vfo: tx_vfo.clone() },
        RigChange::RfPower { level } => RigRequest::SetLevel(Level::RfPower, *level),
        RigChange::TxLevel | RigChange::Tune => return None,
    })
}

/// The passband to send for a mode. 0 asks for the radio's default, which on
/// many radios is a narrow filter for data (issue #79: 600 Hz on the FTdx10).
fn passband_for(caps: Option<&RigCaps>, mode: &str, passband_hz: i32) -> i32 {
    let too_narrow = passband_hz == 0
        && MODEM_MODES.contains(&mode)
        && caps.is_some_and(|c| c.default_passbands.iter().any(|(m, hz)| m == mode && *hz < MODEM_WIDTH_HZ));
    if too_narrow {
        WIDE_PASSBAND_HZ
    } else {
        passband_hz
    }
}

fn token_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 16 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Reject a change that is malformed whatever the rig's state.
fn validate(change: &RigChange) -> Result<(), AppError> {
    match change {
        RigChange::Frequency { hz } if *hz == 0 || *hz > MAX_FREQ_HZ => {
            Err(invalid("frequency", "Enter a frequency between 1 Hz and 60 MHz"))
        }
        RigChange::Mode { mode, passband_hz } if !token_ok(mode) || !(0..=20_000).contains(passband_hz) => {
            Err(invalid("mode", "Choose a mode and a passband of 0 to 20000 Hz"))
        }
        RigChange::Vfo { vfo } if !token_ok(vfo) => Err(invalid("vfo", "Choose a VFO")),
        RigChange::Split { tx_vfo, .. } if !token_ok(tx_vfo) => Err(invalid("vfo", "Choose a VFO")),
        RigChange::RfPower { level } if !level.is_finite() || !(0.0..=1.0).contains(level) => {
            Err(invalid("power", "RF power is 0 to 100 %"))
        }
        RigChange::TxLevel | RigChange::Tune => Err(invalid("change", "use the TX level or Tune controls")),
        _ => Ok(()),
    }
}

impl App {
    /// What the station is doing, for the rig gate.
    pub(super) fn activity(&self) -> Activity {
        match self.modem {
            ModemState::Calling | ModemState::Negotiating => Activity::Calling,
            ModemState::Connected => Activity::Connected,
            ModemState::Draining | ModemState::Recovering => Activity::Draining,
            _ if self.rig.held_call.is_some() => Activity::Calling,
            _ if matches!(self.rig.held_tx, Some((HeldTx::Tune, _))) => Activity::Tuning,
            _ if self.rig.held_tx.is_some() => Activity::Broadcasting,
            // What waits for a clear channel: no retuning under it. A waiting
            // call is Calling already, through its modem state.
            _ if self.wait.as_ref().is_some_and(|w| matches!(w.what, Waiting::Tune)) => Activity::Tuning,
            _ if self.wait.is_some() => Activity::Broadcasting,
            _ if self.rig.tune.active => Activity::Tuning,
            _ if self.broadcasts.deadline().is_some() => Activity::Broadcasting,
            _ => Activity::Idle,
        }
    }

    /// The modem is attached (Tune and TX level go through it).
    pub(super) fn attached(&self) -> bool {
        matches!(
            self.modem,
            ModemState::Ready
                | ModemState::Listening
                | ModemState::Calling
                | ModemState::Negotiating
                | ModemState::Connected
                | ModemState::Draining
        )
    }

    /// Start (or stop) the rig link for a profile's settings. `None`: no profile.
    pub(super) fn start_rig(&mut self, profile_id: Option<&str>) {
        let cfg = match (self.rig.sim, profile_id) {
            // The simulator's own rig, whatever the profile stores.
            (Some(addr), Some(_)) => RigConfig::external(&addr.ip().to_string(), addr.port()),
            _ => profile_id.map(|id| RigConfig::load(&self.store, id)).unwrap_or_default(),
        };
        let r = &mut self.rig;
        r.task = None;
        r.tx = None;
        r.rate = None;
        r.in_flight.clear();
        // IonHamChat's own rigctld, if it started one: a new one starts once
        // it has gone (below), or it is stopped at the end.
        r.daemon_bridge = None;
        // The old engine lets go of the radio's port before a new one opens it:
        // the new engine's task waits for this to be answered.
        let previous_engine = r.cat_engine.take().map(CatEngine::stop);
        let mut previous = r.daemon.take();
        let same_station = profile_id.is_some() && r.profile_id.as_deref() == profile_id;
        r.profile_id = profile_id.map(String::from);
        let configured = profile_id.is_some() && cfg.freq_control != FreqControl::None;
        // No rig before and none now: nothing to tell the UI.
        let was_configured = r.policy.configured();
        let old = std::mem::replace(&mut r.policy, RigPolicy::new(configured));
        if same_station && configured && was_configured {
            r.policy.carry_safety(&old);
        }
        r.policy.set_activity(Activity::Idle);
        let check = owner_check(&cfg, r.radio_list.as_ref(), r.listen());
        let refused = matches!(check, OwnerCheck::Refused { .. });
        r.policy.set_owner_check(check);
        r.band_scope.set_up(Setup::of(&cfg, None));
        r.cfg = cfg.clone();
        r.restore_pending = configured && cfg.restore_on_startup;
        r.inbox_new = true;
        r.inbox = None;
        r.dirty = configured || was_configured;
        if configured && refused {
            // Two owners of the CAT port: no rig link until Mercury is changed.
            let reason = "not connected: Mercury owns the CAT port".to_string();
            r.policy.on_msg(&RigMsg::Link(RigLink::Lost { reason }), Instant::now());
        } else if configured {
            let (cmd_tx, cmd_rx) = mpsc::channel(32);
            let (out_tx, out_rx) = mpsc::channel(256);
            let read_every = Duration::from_secs(u64::from(cfg.read_every_s.max(1)));
            let task = match cfg.freq_control {
                FreqControl::None => None,
                FreqControl::ExternalRigctld => Some(RigClient::spawn_every(
                    format!("{}:{}", cfg.external.host, cfg.external.port),
                    read_every,
                    cmd_rx,
                    out_tx,
                )),
                FreqControl::Flrig => Some(FlrigClient::spawn(
                    format!("{}:{}", cfg.flrig.host, cfg.flrig.port),
                    read_every,
                    cmd_rx,
                    out_tx,
                )),
                FreqControl::CatFile => {
                    let listen = r.listen();
                    match crate::app::catradios::find(&self.store, &cfg.cat.radio) {
                        None => {
                            let reason = format!("the radio {:?} is not in the CAT commands file", cfg.cat.radio);
                            r.cat_note(reason.clone());
                            r.policy.on_msg(&RigMsg::Link(RigLink::Lost { reason }), Instant::now());
                            None
                        }
                        Some(radio) => {
                            let setup = Setup::of(&cfg, Some(&radio));
                            r.band_scope.set_up(setup);
                            r.policy.set_band_scope(setup.supported());
                            let scope = setup.no.is_none().then(|| r.band_scope.link.clone());
                            let (port, baud) = (cfg.cat.serial_port.trim().to_string(), cfg.cat.baud);
                            let failed = out_tx.clone();
                            let limit_out = out_tx.clone();
                            let closed = Arc::new(std::sync::Mutex::new(None));
                            let why_closed = closed.clone();
                            let log = r.cat_log.clone();
                            let stop_owed = r.policy.owes_tx_stop();
                            let (stop, mut stop_rx) =
                                tokio::sync::oneshot::channel::<tokio::sync::oneshot::Sender<()>>();
                            // Our rigctld may have the same serial port: it is
                            // stopped, and gone, before the port is opened (audit 2 A2-8).
                            let previous_daemon = previous.take();
                            let previous = previous_engine;
                            // The engine runs for as long as this profile does.
                            tokio::spawn(async move {
                                if let Some(d) = previous_daemon {
                                    d.shutdown().await;
                                }
                                if let Some(prev) = previous {
                                    let _ = tokio::time::timeout(Duration::from_secs(3), prev).await;
                                }
                                // The radio may be off or unplugged, or its port in use: it is
                                // tried again until it opens.
                                let mut said = None;
                                let server = loop {
                                    let limit_out = limit_out.clone();
                                    let started = start_engine(
                                        radio.clone(),
                                        &port,
                                        baud,
                                        listen,
                                        stop_owed,
                                        limit_out,
                                        scope.clone(),
                                        log.clone(),
                                    )
                                    .await;
                                    let reason = match started {
                                        Ok(server) => break server,
                                        Err(reason) => reason,
                                    };
                                    if said.as_ref() != Some(&reason) {
                                        let lost = RigLink::Lost { reason: reason.clone() };
                                        *why_closed.lock().unwrap() = Some(reason.clone());
                                        let _ = failed.send(RigMsg::Link(lost)).await;
                                        said = Some(reason);
                                    }
                                    tokio::select! {
                                        ack = &mut stop_rx => {
                                            if let Ok(ack) = ack {
                                                let _ = ack.send(());
                                            }
                                            return;
                                        }
                                        _ = tokio::time::sleep(ENGINE_RETRY) => {}
                                    }
                                };
                                *why_closed.lock().unwrap() = None;
                                drop((failed, limit_out));
                                // Until stopped (or dropped), then the radio goes back as found.
                                let ack = stop_rx.await.ok();
                                server.shutdown().await;
                                if let Some(ack) = ack {
                                    let _ = ack.send(());
                                }
                            });
                            r.cat_engine = Some(CatEngine { closed, stop: Some(stop) });
                            Some(RigClient::spawn_every(listen.to_string(), read_every, cmd_rx, out_tx))
                        }
                    }
                }
                FreqControl::ManagedRigctld => {
                    let listen = r.listen();
                    // A built-in profile: the bundled rigctld, checked, or nothing.
                    let program = match &r.builtin {
                        Some(b) => match b.bundle.as_ref().map(|b| b.verify_program(crate::bundle::RIGCTLD_EXE)) {
                            Some(Ok(exe)) => Ok(Some(exe)),
                            Some(Err(e)) => Err(e.to_string()),
                            None => Err("the built-in rigctld is not part of this build".to_string()),
                        },
                        None => Ok(r.rigctld_program(&cfg.hamlib_dir)),
                    };
                    let owned = r.builtin.is_some();
                    match (program, rigctld_spec_for(&cfg, listen)) {
                        (Err(reason), _) => {
                            r.policy.set_daemon(Some(format!("failed: {reason}")));
                            r.cat_note(reason.clone());
                            r.policy.on_msg(&RigMsg::Link(RigLink::Lost { reason }), Instant::now());
                            None
                        }
                        (Ok(Some(exe)), Some(spec)) => {
                            let (dtx, mut drx) = mpsc::channel(8);
                            // The built-in CAT engine's serial port is closed first (audit L10).
                            let before = Before { daemon: previous.take(), port_free: previous_engine };
                            r.daemon = Some(RigctldDaemon::start_once(exe, spec, dtx, before, owned));
                            let fwd = out_tx.clone();
                            let bridge = tokio::spawn(async move {
                                while let Some(state) = drx.recv().await {
                                    if fwd.send(RigMsg::Daemon(state)).await.is_err() {
                                        break;
                                    }
                                }
                            });
                            r.daemon_bridge = Some(AbortOnDrop(bridge.abort_handle()));
                            r.policy.set_daemon(Some("starting".into()));
                            Some(RigClient::spawn_every(listen.to_string(), read_every, cmd_rx, out_tx))
                        }
                        (Ok(None), _) => {
                            r.policy.set_daemon(Some("notFound".into()));
                            let reason = "rigctld not found: install Hamlib or choose its folder".to_string();
                            r.cat_note(reason.clone());
                            r.policy.on_msg(&RigMsg::Link(RigLink::Lost { reason }), Instant::now());
                            None
                        }
                        (_, None) => {
                            let reason = "no rig model chosen".to_string();
                            r.policy.set_daemon(Some(format!("failed: {reason}")));
                            r.policy.on_msg(&RigMsg::Link(RigLink::Lost { reason }), Instant::now());
                            None
                        }
                    }
                }
            };
            if let Some(task) = task {
                r.task = Some(AbortOnDrop(task));
                r.tx = Some(cmd_tx);
                r.inbox = Some(out_rx);
            }
        }
        // No new rigctld took over from the old one: stop it.
        if let Some(p) = previous {
            tokio::spawn(p.shutdown());
        }
    }

    /// The app is exiting: stop the modem IonHamChat started and its own
    /// rigctld, and answer once they have gone (a dropped handle would only be killed if the runtime lived on).
    /// Stopping it unkeys the radio first, so a radio Mercury was keying
    /// through it is not left transmitting (audit 2 H2: a rigctld "left
    /// running" was killed with the app anyway on Windows).
    pub(super) fn shutdown(&mut self, reply: super::Reply<CommandOk>) {
        self.rig.task = None;
        self.rig.tx = None;
        self.rig.daemon_bridge = None;
        let cat = self.rig.cat_engine.take().map(CatEngine::stop);
        let daemon = self.rig.daemon.take();
        // The modem task holds its slot until the Mercury it started has gone.
        self.task = None;
        let slot = self.modem_opts.slot.clone();
        tokio::spawn(async move {
            let modem = async {
                if tokio::time::timeout(MODEM_STOP_WAIT, slot.lock_owned()).await.is_err() {
                    tracing::warn!("the modem had not stopped {} s after quitting began", MODEM_STOP_WAIT.as_secs());
                }
            };
            let radio = async {
                if let Some(d) = daemon {
                    d.shutdown().await;
                }
                // The radio is unkeyed and its port closed before the app says it is done.
                if let Some(c) = cat {
                    let _ = tokio::time::timeout(Duration::from_secs(3), c).await;
                }
            };
            tokio::join!(radio, modem);
            let _ = reply.send(Ok(CommandOk::Done));
        });
    }

    /// Why a rig-settings change is refused now, if it is.
    pub(super) fn busy_refusal(&self) -> Option<RigRefusal> {
        match self.activity() {
            _ if self.rig.tune.active => Some(RigRefusal::Tuning),
            Activity::Idle => None,
            Activity::Calling => Some(RigRefusal::Calling),
            Activity::Connected => Some(RigRefusal::Connected),
            Activity::Draining => Some(RigRefusal::Draining),
            Activity::Broadcasting => Some(RigRefusal::Broadcasting),
            Activity::Tuning => Some(RigRefusal::Tuning),
        }
    }

    /// Hamlib's rig models (`rigctld -l`), from its own task.
    pub(super) fn hamlib_models(&mut self, hamlib_dir: String, reply: super::Reply<CommandOk>) {
        let bundled = self
            .rig
            .builtin
            .as_ref()
            .and_then(|b| b.bundle.as_ref())
            .and_then(|b| b.verify_program(crate::bundle::RIGCTLD_EXE).ok());
        let Some(exe) = bundled.or_else(|| self.rig.rigctld_program(&hamlib_dir)) else {
            let _ = reply.send(Ok(CommandOk::HamlibModels { models: vec![], found: false }));
            return;
        };
        tokio::spawn(async move {
            let mut cmd = mercury_adapter::child::command(&exe);
            cmd.arg("-l");
            let result = match tokio::time::timeout(MODEL_LIST_TIMEOUT, cmd.output()).await {
                Ok(Ok(out)) => {
                    let models = parse_model_list(&String::from_utf8_lossy(&out.stdout))
                        .into_iter()
                        .map(|m| HamlibModelView { id: m.id, mfg: m.mfg, model: m.model, status: m.status })
                        .collect();
                    Ok(CommandOk::HamlibModels { models, found: true })
                }
                Ok(Err(e)) => Err(conflict(format!("{}: {e}", exe.display()))),
                Err(_) => Err(conflict("rigctld -l did not finish within 10 s".into())),
            };
            let _ = reply.send(result);
        });
    }

    /// The CAT log: rigctld's stderr, then IonHamChat's own rig link errors.
    pub(super) fn cat_log(&self) -> Result<CommandOk, AppError> {
        Ok(CommandOk::CatLog { lines: self.rig_log_lines() })
    }

    /// IonHamChat's rigctld's output, then the rig link's own errors.
    pub(super) fn rig_log_lines(&self) -> Vec<String> {
        let mut lines = self.rig.daemon.as_ref().map(|d| d.log()).unwrap_or_default();
        lines.extend(self.rig.cat_log.lines());
        lines
    }

    /// What IonHamChat's own rigctld is doing.
    fn on_daemon(&mut self, state: DaemonState) {
        let shown = match &state {
            DaemonState::Reused => "reused".to_string(),
            DaemonState::Starting => "starting".to_string(),
            DaemonState::Running => "running".to_string(),
            DaemonState::Restarting => "restarting".to_string(),
            DaemonState::Failed { reason } => format!("failed: {reason}"),
        };
        match &state {
            DaemonState::Reused => {
                let line = self.discovery.note("rig", "using the rigctld already running on this computer");
                self.emit(line);
            }
            DaemonState::Restarting | DaemonState::Failed { .. } => {
                self.rig.cat_note(format!("rigctld {shown}"));
                let line = self.discovery.note("rig", format!("IonHamChat's rigctld: {shown}"));
                self.emit(line);
            }
            _ => {}
        }
        if let Some(why) = &self.rigctld_why {
            if let Ok(mut w) = why.lock() {
                match &state {
                    DaemonState::Failed { reason } => *w = Some(reason.clone()),
                    DaemonState::Running | DaemonState::Reused | DaemonState::Starting => *w = None,
                    DaemonState::Restarting => {}
                }
            }
        }
        self.rig.policy.set_daemon(Some(shown));
        self.rig.dirty = true;
    }

    /// The Settings link test: a separate connection that only reads, run in
    /// its own task so the actor never waits on the network; plus whether
    /// Mercury keys through the same rigctld (from its last radio_list).
    pub(super) fn test_rig(&mut self, mut config: RigConfig, reply: super::Reply<CommandOk>) {
        // IonHamChat's own rigctld is tested where it runs (M5 W4): a
        // built-in station's on its own port, else 127.0.0.1:4532.
        if matches!(config.freq_control, FreqControl::ManagedRigctld | FreqControl::CatFile) {
            let l = self.rig.listen();
            config.external.host = l.ip().to_string();
            config.external.port = l.port();
        }
        let own_engine = config.freq_control == FreqControl::CatFile;
        let host = config.external.host.trim().to_string();
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) || config.external.port == 0 {
            let _ = reply.send(Err(invalid("host", "Enter the rigctld host and port, e.g. 127.0.0.1 and 4532")));
            return;
        }
        let cfg = RigConfig::external(&host, config.external.port);
        let owner = match owner_check(&cfg, self.rig.radio_list.as_ref(), self.rig.listen()) {
            OwnerCheck::Ok => {
                RigTestStep { name: "owner".into(), ok: Some(true), detail: "Mercury keys through this rigctld".into() }
            }
            OwnerCheck::Warn { reason } => RigTestStep { name: "owner".into(), ok: None, detail: reason },
            OwnerCheck::Refused { reason } => RigTestStep { name: "owner".into(), ok: Some(false), detail: reason },
            OwnerCheck::Unknown => RigTestStep {
                name: "owner".into(),
                ok: None,
                detail: "Mercury's PTT settings are not known: it has no telemetry connection".into(),
            },
        };
        let addr = format!("{}:{}", cfg.external.host, cfg.external.port);
        tokio::spawn(async move {
            let mut steps: Vec<RigTestStep> = probe(&addr, RIG_TEST_TIMEOUT)
                .await
                .into_iter()
                .map(|s| RigTestStep { name: s.name.into(), ok: s.ok, detail: s.detail })
                .map(|s| match (s.name.as_str(), s.ok) {
                    // Built-in radio control answers from what it sent itself: a
                    // tick would say that the radio's PTT works.
                    ("ptt", Some(true)) if own_engine => RigTestStep {
                        ok: None,
                        detail:
                            "not checked: this radio control cannot read PTT from the radio. Press Test PTT to try it"
                                .into(),
                        ..s
                    },
                    _ => s,
                })
                .collect();
            steps.push(owner);
            let _ = reply.send(Ok(CommandOk::RigTest { steps }));
        });
    }

    pub(super) fn set_rig_config(&mut self, config: RigConfig) -> Result<CommandOk, AppError> {
        let Some(id) = self.active_profile().map(|p| p.id) else {
            return Err(conflict("no station is selected".into()));
        };
        // A PTT test still waiting for a clear channel is not on the air: it
        // gives way, or saving is refused as "tuning" with nothing tuning.
        self.cancel_waiting_tune();
        // Saving restarts the rig link and IonHamChat's rigctld, which Mercury
        // may be keying through: never while busy (final review).
        if let Some(r) = self.busy_refusal() {
            return Err(AppError::Refused { reason: r.key(), message: r.message().to_string() });
        }
        if let Some(e) = config.validate().into_iter().next() {
            return Err(invalid(&e.field, &e.message));
        }
        if config.freq_control == FreqControl::ExternalRigctld {
            let host = config.external.host.trim();
            if host.is_empty() || host.len() > 253 || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(invalid("host", "Enter the rigctld host, e.g. 127.0.0.1"));
            }
            if config.external.port == 0 {
                return Err(invalid("port", "Enter the rigctld port, e.g. 4532"));
            }
        }
        let mut config = config;
        config.external.host = config.external.host.trim().to_string();
        config.save(&mut self.store, &id).map_err(|message| AppError::Storage { message })?;
        self.check_gps_port();
        self.start_rig(Some(&id));
        self.rig.ptt_sent = None;
        self.rig.ptt_tries = 0;
        // Still refused until Mercury says otherwise, so that it is sent again.
        if let Some((_, times)) = &mut self.rig.ptt_refused {
            *times = 0;
        }
        self.push_mercury_ptt();
        Ok(CommandOk::Done)
    }

    fn rig_request(&mut self, req: RigRequest) -> Option<u64> {
        let req = match req {
            RigRequest::SetMode { mode, passband_hz } => {
                let passband_hz = passband_for(self.rig.policy.caps(), &mode, passband_hz);
                RigRequest::SetMode { mode, passband_hz }
            }
            other => other,
        };
        let tx = self.rig.tx.as_ref()?;
        self.rig.seq += 1;
        let id = self.rig.seq;
        tx.try_send(RigClientCmd::Request { id, req }).ok()?;
        Some(id)
    }

    pub(super) fn rig_set(&mut self, change: RigChange) -> Result<CommandOk, AppError> {
        self.rig_set_all(std::slice::from_ref(&change))
    }

    /// The radio's own spectrum, wider or narrower. It changes what the radio
    /// shows and nothing that it sends or hears.
    pub(super) fn set_band_span(&mut self, hz: u32) -> Result<CommandOk, AppError> {
        if !self.rig.band_scope.on() {
            return Err(conflict("the radio is not sending its spectrum".into()));
        }
        if !self.rig.band_scope.link.set_span(hz) {
            return Err(invalid("hz", "not a width the radio has"));
        }
        Ok(CommandOk::Done)
    }

    /// Several changes as one: every one is checked before any is sent, so
    /// there is one refusal for all. The first is the one a call waits for.
    pub(super) fn rig_set_all(&mut self, changes: &[RigChange]) -> Result<CommandOk, AppError> {
        self.rig_set_all_ids(changes).map(|_| CommandOk::Done)
    }

    /// As `rig_set_all`, answering the ids of the requests sent.
    pub(super) fn rig_set_all_ids(&mut self, changes: &[RigChange]) -> Result<Vec<u64>, AppError> {
        let activity = self.activity();
        for change in changes {
            validate(change)?;
            rig_gate(activity, &self.rig.policy, change, self.attached()).map_err(refused)?;
            request_for(change).ok_or_else(|| invalid("change", "not a rig change"))?;
        }
        let offset = self.rig.cfg.offset_hz;
        let mut reqs = Vec::with_capacity(changes.len());
        for change in changes {
            reqs.push(match request_for(change).ok_or_else(|| invalid("change", "not a rig change"))? {
                RigRequest::SetFreq(hz) => RigRequest::SetFreq(to_dial(hz, offset)?),
                other => other,
            });
        }
        let mut ids = Vec::with_capacity(changes.len());
        for (change, req) in changes.iter().zip(reqs) {
            let id = self.rig_request(req).ok_or_else(|| conflict("the rig link is not accepting commands".into()))?;
            // Tracked as soon as it is sent, so a later failure leaves none untracked.
            self.rig.in_flight.push((id, change.clone()));
            ids.push(id);
        }
        Ok(ids)
    }

    /// The QSY rig gate (M3c B3) for a candidate's displayed tuning. With
    /// Frequency control None or the link down it is `NoRig` (the manual
    /// path). Mercury keying during the session is expected; the retune
    /// itself waits for its PTT to be off.
    /// This station's frequency offset (displayed = dial + offset, B4).
    pub(super) fn rig_offset_hz(&self) -> i32 {
        self.rig.cfg.offset_hz
    }

    pub(super) fn rig_gate_for_qsy(&self, t: &crate::app::qsy::Tuning) -> crate::app::qsy::Gate {
        use crate::app::qsy::Gate;
        if self.rig.cfg.freq_control == FreqControl::None || !self.rig.policy.link_up() {
            return Gate::NoRig;
        }
        let busy = match self.activity() {
            _ if self.rig.tune.active => Some(RigRefusal::Tuning),
            Activity::Idle | Activity::Connected => None,
            Activity::Calling => Some(RigRefusal::Calling),
            Activity::Draining => Some(RigRefusal::Draining),
            Activity::Broadcasting => Some(RigRefusal::Broadcasting),
            Activity::Tuning => Some(RigRefusal::Tuning),
        };
        if let Some(r) = busy {
            return Gate::Fail(r.message());
        }
        let p = &self.rig.policy;
        // Keyed with Mercury not keying it: the rig is stuck in transmit.
        if p.rig_ptt() == crate::app::rig::RigPttView::On && p.mercury_ptt() != Some(true) {
            return Gate::Fail(RigRefusal::PttOn.message());
        }
        if p.rig_ptt() == crate::app::rig::RigPttView::Unknown {
            return Gate::Fail(RigRefusal::PttUnknown.message());
        }
        if !p.caps().is_some_and(|c| c.can_set_freq) {
            return Gate::Fail(RigRefusal::Unsupported.message());
        }
        match to_dial(t.freq_hz, self.rig.cfg.offset_hz) {
            Err(_) => Gate::Fail("With the frequency offset, that is below 0 Hz on the radio's dial"),
            Ok(dial) if dial > MAX_FREQ_HZ || t.freq_hz > MAX_FREQ_HZ => {
                Gate::Fail("With the frequency offset, that is above 60 MHz on the radio's dial")
            }
            Ok(_) => Gate::Pass,
        }
    }

    /// The station is idle and neither Mercury nor the rig is keyed (RIG-03).
    pub(super) fn retune_clear(&self) -> bool {
        let p = &self.rig.policy;
        self.activity() == Activity::Idle
            && p.mercury_ptt() != Some(true)
            && p.rig_ptt() != crate::app::rig::RigPttView::On
    }

    pub(super) fn dismiss_rig_banner(&mut self, banner: RigBanner) -> Result<CommandOk, AppError> {
        if !self.rig.policy.dismiss(banner) {
            return Err(conflict(match banner {
                RigBanner::LostWhileKeyed => "not yet: the rig is not known to be unkeyed".into(),
                RigBanner::TxLimitStopFailed => "not yet: the radio is still reported as transmitting".into(),
                _ => "not yet: the rig still disagrees with the modem".into(),
            }));
        }
        self.rig.dirty = true;
        Ok(CommandOk::Done)
    }

    /// A call arrives: hold it while rig changes are on their way to the
    /// rig, so none lands after `CONNECT` (Review Focus 1).
    /// Returns true if it was held (the caller then only shows Calling).
    pub(super) fn hold_call(&mut self, peer: &Callsign) -> bool {
        if self.rig.in_flight.is_empty() {
            return false;
        }
        self.rig.held_call =
            Some(HeldCall { peer: peer.clone(), before: self.modem, until: Instant::now() + CALL_HOLD });
        true
    }

    /// The idle state a held call goes back to if it is not made.
    pub(super) fn held_call_returns_to(&mut self, state: ModemState) {
        if let Some(h) = &mut self.rig.held_call {
            h.before = state;
        }
        self.waiting_call_returns_to(state);
    }

    /// Cancel a held call, or one waiting for a clear channel (CancelCall or
    /// Abort before it went out).
    pub(super) fn cancel_held_call(&mut self) -> bool {
        let Some(h) = self.rig.held_call.take() else { return self.cancel_waiting_call() };
        self.call_unseen = false;
        self.set_modem(h.before, None);
        true
    }

    /// The rig changes a held call waited for are done. `failed`: the rig
    /// did not confirm one (it may still land later), so the call is given
    /// up rather than made with the rig possibly retuning under it.
    fn release_held_call(&mut self, failed: Option<&str>) {
        let Some(h) = self.rig.held_call.take() else { return };
        if self.modem != ModemState::Calling {
            return; // the state moved on (a fault, a new selection)
        }
        if let Some(why) = failed {
            self.call_unseen = false;
            self.set_modem(h.before, None);
            let reason = format!("the rig did not confirm the change ({why}); call again");
            let line = self.discovery.note("rig", format!("call to {} not made: {reason}", h.peer.as_str()));
            self.emit(line);
            self.emit(AppEvent::CallFailed { peer: h.peer.as_str().to_string(), reason });
            return;
        }
        // Then the channel: the call waits for it if busy.
        let peer = h.peer.as_str().to_string();
        if self.send_when_clear(Waiting::Call { peer: h.peer, before: h.before }).is_err() {
            self.call_unseen = false;
            self.set_modem(h.before, None);
            self.emit(AppEvent::CallFailed { peer, reason: "the modem is not accepting commands".into() });
        }
    }

    /// Before IonHamChat transmits: with a Hamlib rig link, a radio on any
    /// mode but data is set to it. True when that change is on its way (the
    /// transmission then waits for it); false when there is nothing to do or
    /// no way to do it (no rig link, a mode the radio lacks, flrig, whose
    /// mode names are the radio's own; the built-in CAT file sets it itself
    /// at each key-up).
    pub(super) fn ensure_data_mode(&mut self) -> bool {
        if !matches!(self.rig.cfg.freq_control, FreqControl::ManagedRigctld | FreqControl::ExternalRigctld) {
            return false;
        }
        if !self.rig.policy.link_up() {
            return false;
        }
        let v = self.rig.policy.view(Instant::now());
        let data = match self.rig.cfg.data_mode.trim() {
            "" => DATA_MODE.to_string(),
            m => m.to_string(),
        };
        let has_data = v.caps.as_ref().is_some_and(|c| c.can_set_mode && c.modes.contains(&data));
        if !has_data || v.mode.as_deref() == Some(data.as_str()) {
            return false;
        }
        let Some(id) = self.rig_request(RigRequest::SetMode { mode: data.clone(), passband_hz: 0 }) else {
            return false;
        };
        self.rig.in_flight.push((id, RigChange::Mode { mode: data.clone(), passband_hz: 0 }));
        let was = v.mode.unwrap_or_else(|| "an unknown mode".into());
        let text = format!("set the radio to {data} (data) to transmit; it was on {was}");
        let line = self.discovery.note("rig", text);
        self.emit(line);
        true
    }

    /// A broadcast about to go out: held while the radio takes data mode
    /// (`None`), or handed back to send now.
    pub(super) fn hold_broadcast_for_data_mode(&mut self, kind: BroadcastKind, payload: Vec<u8>) -> Option<Vec<u8>> {
        if !self.ensure_data_mode() {
            return Some(payload);
        }
        self.rig.held_tx = Some((HeldTx::Broadcast { kind, payload }, Instant::now() + DATA_MODE_HOLD));
        None
    }

    /// A transmission is waiting for data mode.
    pub(super) fn tx_held(&self) -> bool {
        self.rig.held_tx.is_some()
    }

    /// The radio has answered (or not): send what waited, or say why not.
    fn release_held_tx(&mut self, failed: Option<&str>) {
        let Some((held, _)) = self.rig.held_tx.take() else { return };
        match (held, failed) {
            (HeldTx::Broadcast { kind, .. }, Some(why)) => {
                let _ = self.refuse_broadcast(kind, format!("not sent: the radio did not take data mode ({why})"));
            }
            (HeldTx::Broadcast { kind, payload }, None) => {
                let _ = self.send_when_clear(Waiting::Broadcast { kind, payload });
            }
            (HeldTx::Tune, failed) => {
                let result = match failed {
                    Some(why) => Err(format!("the radio did not take data mode ({why})")),
                    // Checked again: things may have changed while the radio
                    // answered (audit 2 M3). Then the channel: with it busy, Tune waits.
                    None => {
                        self.tune_checks().and_then(|()| self.send_when_clear(Waiting::Tune)).map_err(|e| e.to_string())
                    }
                };
                if let Err(why) = result {
                    let line = self.discovery.note("rig", format!("Tune not started: {why}"));
                    self.emit(line);
                }
            }
        }
    }

    /// Why our own CAT engine has no radio, for the built-in Mercury that waits
    /// for it.
    fn engine_trouble(&self, reason: Option<String>) {
        if self.rig.cat_engine.is_some() {
            if let Some(Ok(mut why)) = self.rigctld_why.as_ref().map(|w| w.lock()) {
                *why = reason;
            }
        }
    }

    /// Something the rigctld client said.
    pub(super) fn on_rig(&mut self, msg: RigMsg) {
        let msg = match msg {
            RigMsg::Daemon(state) => return self.on_daemon(state),
            RigMsg::Freq(dial) => RigMsg::Freq(to_display(dial, self.rig.cfg.offset_hz)),
            // Nobody listens because the radio's port is closed: that is the
            // reason, not the refused connection.
            RigMsg::Link(RigLink::Lost { reason }) => {
                let closed = self.rig.cat_engine.as_ref().and_then(|e| e.closed.lock().unwrap().clone());
                RigMsg::Link(RigLink::Lost { reason: closed.unwrap_or(reason) })
            }
            other => other,
        };
        match &msg {
            RigMsg::Link(RigLink::Lost { reason }) => {
                self.rig.cat_note(format!("rig link lost: {reason}"));
                self.engine_trouble(Some(reason.clone()));
            }
            RigMsg::Link(RigLink::Up) => self.engine_trouble(None),
            RigMsg::Done { result: Err(e), .. } => self.rig.cat_note(format!("request failed: {e}")),
            _ => {}
        }
        let now = Instant::now();
        if let RigMsg::Done { id, result } = &msg {
            self.rig_done(*id, result.clone(), now);
        }
        let came_up = matches!(msg, RigMsg::Link(RigLink::Up));
        let lost = matches!(msg, RigMsg::Link(RigLink::Lost { .. }));
        let actions = self.rig.policy.on_msg(&msg, now);
        self.rig_actions(actions);
        if lost {
            self.stop_tune_unchecked("the rig link was lost");
        }
        if came_up && self.rig.restore_pending {
            self.rig.restore_pending = false;
            self.restore_last();
        }
        if matches!(msg, RigMsg::Freq(_) | RigMsg::Mode { .. }) {
            self.save_last(now);
        }
        self.rig.dirty = true;
    }

    /// Mercury's `PTT ON` / `PTT OFF`.
    /// Without our control connection (gone, recovering, a new modem) no
    /// PTT OFF can reach us: Mercury's last PTT ON must not hold the rig as
    /// transmitting for ever (audit H3). The rig's own PTT reading still
    /// guards it, and the cross-check flags a rig left keyed.
    pub(super) fn mercury_ptt_unseen(&mut self, state: ModemState) {
        let unseen = matches!(
            state,
            ModemState::Unavailable | ModemState::Attaching | ModemState::Recovering | ModemState::Faulted
        );
        if unseen && self.rig.policy.mercury_keyed() {
            tracing::info!("Mercury's PTT state is unknown ({state:?}): no longer held as keyed");
            self.on_mercury_ptt(false);
        }
    }

    pub(super) fn on_mercury_ptt(&mut self, on: bool) {
        let actions = self.rig.policy.on_mercury_ptt(on, Instant::now());
        self.rig_actions(actions);
        self.rig.dirty = true;
    }

    fn rig_done(&mut self, id: u64, result: Result<RigReply, String>, now: Instant) {
        if self.rig.ptt_off == Some(id) {
            self.rig.ptt_off = None;
            if let Err(e) = &result {
                let line =
                    self.discovery.note("rig", format!("the rig did not take PTT off ({e}): unkey the radio by hand"));
                self.emit(line);
            }
            return;
        }
        self.qsy_rig_done(id, result.is_ok());
        let Some(i) = self.rig.in_flight.iter().position(|(want, _)| *want == id) else { return };
        let (_, change) = self.rig.in_flight.remove(i);
        match result {
            Ok(_) => {
                // The operator's own choice is the "last frequency", stored at once.
                let v = self.rig.policy.view(now);
                let chosen = match &change {
                    RigChange::Frequency { hz } => {
                        Some(LastTuning { freq_hz: *hz, mode: v.mode, passband_hz: v.passband_hz })
                    }
                    RigChange::Mode { mode, passband_hz } => v.frequency.map(|f| LastTuning {
                        freq_hz: f.value,
                        mode: Some(mode.clone()),
                        passband_hz: Some(*passband_hz),
                    }),
                    RigChange::RfPower { level } => {
                        self.rig.policy.set_rf_power(*level, now);
                        None
                    }
                    _ => None,
                };
                if let Some(last) = chosen {
                    self.store_last(last, now);
                }
            }
            Err(e) => {
                let line = self.discovery.note("rig", format!("the rig did not take the change ({e})"));
                self.emit(line);
                // A timed-out change may still land: never call after it.
                self.rig.in_flight.clear();
                self.release_held_call(Some(&e));
                self.release_held_tx(Some(&e));
                return;
            }
        }
        if self.rig.in_flight.is_empty() {
            self.release_held_call(None);
            self.release_held_tx(None);
        }
    }

    fn rig_actions(&mut self, actions: Vec<RigAction>) {
        for a in actions {
            let text = match a {
                RigAction::TxLimit { attempt } => {
                    self.rig.ptt_off = self.rig_request(RigRequest::PttOff);
                    let secs = super::super::rig::TX_LIMIT.as_secs();
                    match (attempt, self.rig.ptt_off.is_some()) {
                        (1, true) => format!("Mercury kept the radio keyed for over {secs} s: sent PTT off"),
                        (2, _) => "the radio is still keyed: PTT off is sent again until it unkeys; unkey it by hand if it does not".to_string(),
                        (1, false) => format!("Mercury kept the radio keyed for over {secs} s and PTT off could not be sent: unkey the radio by hand"),
                        // Later tries are not noted again.
                        _ => continue,
                    }
                }
                RigAction::SendPttOff => {
                    self.rig.ptt_off = self.rig_request(RigRequest::PttOff);
                    if self.rig.ptt_off.is_some() {
                        "the rig link is back: sent PTT off once".to_string()
                    } else {
                        "the rig link is back, but PTT off could not be sent: unkey the radio by hand".to_string()
                    }
                }
                RigAction::Banner(RigBanner::PttNotFollowing) => {
                    self.stop_tune_unchecked("the rig's PTT does not follow the modem");
                    "the rig's PTT does not follow the modem: check the radio and its CAT link".into()
                }
                RigAction::Banner(RigBanner::LostWhileKeyed) => {
                    "rig link lost while transmitting: unkey the radio by hand".into()
                }
                RigAction::Banner(RigBanner::RestartModem) => {
                    "Mercury reports PTT on but the rig is not keyed: restart the modem to key again".into()
                }
                RigAction::Banner(RigBanner::TxLimitStopped) => {
                    self.stop_tune_unchecked("the transmit time limit was reached");
                    "IonHamChat sent the radio its stop command after 60 seconds: check that it has stopped \
                     transmitting, and what was keying it"
                        .into()
                }
                RigAction::Banner(RigBanner::TxLimitStopFailed) => {
                    self.stop_tune_unchecked("the transmit time limit was reached");
                    "the radio has been transmitting for more than 60 seconds and IonHamChat cannot stop it: \
                     switch the radio off or unkey it by hand"
                        .into()
                }
            };
            let line = self.discovery.note("rig", text);
            self.emit(line);
        }
    }

    fn restore_last(&mut self) {
        let Some(id) = self.rig.profile_id.clone() else { return };
        let Some(last) = self
            .store
            .setting(&rig_key(&id, "last"))
            .ok()
            .flatten()
            .and_then(|j| serde_json::from_str::<LastTuning>(&j).ok())
        else {
            return;
        };
        let change = RigChange::Frequency { hz: last.freq_hz };
        if rig_gate(self.activity(), &self.rig.policy, &change, self.attached()).is_err() {
            let line = self.discovery.note("rig", "the last frequency was not restored: the station is busy");
            self.emit(line);
            return;
        }
        let Ok(dial) = to_dial(last.freq_hz, self.rig.cfg.offset_hz) else { return };
        if let Some(id) = self.rig_request(RigRequest::SetFreq(dial)) {
            self.rig.in_flight.push((id, change));
        }
        if let (Some(mode), Some(pb)) = (last.mode, last.passband_hz) {
            let change = RigChange::Mode { mode: mode.clone(), passband_hz: pb };
            if let Some(id) = self.rig_request(RigRequest::SetMode { mode, passband_hz: pb }) {
                self.rig.in_flight.push((id, change));
            }
        }
        let line = self.discovery.note("rig", format!("restored the last frequency, {} Hz", last.freq_hz));
        self.emit(line);
    }

    fn save_last(&mut self, now: Instant) {
        let v = self.rig.policy.view(now);
        let Some(f) = v.frequency else { return };
        let last = LastTuning { freq_hz: f.value, mode: v.mode, passband_hz: v.passband_hz };
        if self.rig.last_saved.as_ref() == Some(&last)
            || self.rig.last_saved_at.is_some_and(|t| now.saturating_duration_since(t) < LAST_SAVE_GAP)
        {
            return;
        }
        self.store_last(last, now);
    }

    fn store_last(&mut self, last: LastTuning, now: Instant) {
        let Some(id) = self.rig.profile_id.clone() else { return };
        if let Ok(json) = serde_json::to_string(&last) {
            if let Err(e) = self.store.set_setting(&rig_key(&id, "last"), &json).map_err(storage) {
                tracing::warn!("could not store the last frequency: {e}");
            }
        }
        self.rig.last_saved = Some(last);
        self.rig.last_saved_at = Some(now);
    }

    /// The frequency (and offset) to record with a heard station or a QSO:
    /// the rig's, when fresh and its link is up; else Mercury's telemetry.
    pub(super) fn tuning(&self, now: Instant) -> Tuning {
        let mut t = self.telemetry.tuning(now);
        if self.rig.policy.link_up() {
            if let Some((hz, at)) = self.rig.policy.frequency() {
                let age = now.saturating_duration_since(at);
                if age <= RIG_FRESH {
                    t.freq = Some(Reading {
                        value: hz,
                        source: RIG_SOURCE.into(),
                        at_utc: now_utc(),
                        age_ms: Some(age.as_millis() as u64),
                    });
                }
            }
        }
        t
    }

    /// After every turn of the loop: the activity and poll rate, a held
    /// call's deadline, and the throttled rig event.
    pub(super) fn sync_rig(&mut self) {
        let now = Instant::now();
        if self.rig.held_call.as_ref().is_some_and(|h| now >= h.until) {
            self.rig.in_flight.clear();
            self.release_held_call(Some("no answer within 1 s"));
        }
        if self.rig.held_tx.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.rig.in_flight.clear();
            self.release_held_tx(Some("no answer within 3 s"));
        }
        self.sync_tx_level(now);
        self.sync_tune(now);
        let ptt_retry = self.ptt_retry_at().is_some_and(|at| now >= at);
        if ptt_retry || (self.rig.ptt_deferred && self.activity() == Activity::Idle && !self.rig.tune.active) {
            self.push_mercury_ptt();
        }
        self.emit_tune();
        self.sync_schedule(now);
        let activity = self.activity();
        self.rig.policy.set_activity(activity);
        let rate = self.rig.policy.poll_rate(activity);
        if self.rig.rate != Some(rate) {
            if let Some(tx) = &self.rig.tx {
                if tx.try_send(RigClientCmd::Rate(rate)).is_ok() {
                    self.rig.rate = Some(rate);
                }
            }
        }
        if self.rig.dirty && self.rig.emitted_at.is_none_or(|t| now.saturating_duration_since(t) >= RIG_EVENT_GAP) {
            self.rig.dirty = false;
            self.rig.emitted_at = Some(now);
            let rig = self.rig.policy.view(now);
            self.emit(AppEvent::Rig { rig });
        }
    }

    /// When the loop must next wake for the rig: a throttled event, a held
    /// call or a TX level awaiting confirmation.
    pub(super) fn rig_wake(&self) -> Option<Instant> {
        let event = self.rig.dirty.then(|| self.rig.emitted_at.map(|t| t + RIG_EVENT_GAP)).flatten();
        let held = self.rig.held_call.as_ref().map(|h| h.until);
        let held_tx = self.rig.held_tx.as_ref().map(|(_, until)| *until);
        let tx = self.rig.tx_wait.as_ref().map(|w| w.2);
        let tune = self.rig.tune.until.as_ref().filter(|_| !self.rig.tune.off_sent).map(|u| u.0);
        let tune = [tune, self.rig.tune.off_retry].into_iter().flatten().min();
        let ptt = self.ptt_retry_at();
        [event, held, held_tx, tx, tune, ptt, self.freq.wake(), self.audio.wake()].into_iter().flatten().min()
    }

    /// When Mercury's PTT setting, sent and not yet echoed in its radio_list,
    /// is due again: the second try, or the note that it gave up. A change
    /// Mercury refused may bring no radio_list, so this does not wait for
    /// one (audit L5). `None` once it matches or
    /// has been given up on.
    fn ptt_retry_at(&self) -> Option<Instant> {
        let (want, at) = self.rig.ptt_sent.as_ref()?;
        self.rig.tele_tx.as_ref()?; // no telemetry link: nothing to send it on
                                    // Deferred while busy: the idle station sends it (`sync_rig`).
        if self.rig.ptt_tries == 0 || self.rig.ptt_tries > PTT_TRIES || self.rig.ptt_deferred {
            return None;
        }
        if mercury_ptt_for(&self.rig.cfg, self.rig.listen()).as_ref() != Some(want) {
            return None; // the settings changed: the next push starts afresh
        }
        if self.ptt_taken(want) {
            return None;
        }
        Some(*at + PTT_RESEND_GAP)
    }

    /// The settings the rig link runs on, when they are not the stored ones
    /// (the simulator's own rig).
    pub(super) fn rig_config_override(&self) -> Option<RigConfig> {
        self.rig.sim.map(|_| self.rig.cfg.clone())
    }

    /// The simulator's rig is up: link to it, with Mercury keying through it
    /// as the simulator's PTT does (Hamlib model 2 at its address).
    pub(super) fn rig_sim(&mut self, addr: std::net::SocketAddr) {
        self.rig.sim = Some(addr);
        self.rig.radio_list = Some(RadioList {
            ptt_method: "hamlib".into(),
            selected_model: Some(2),
            device_path: addr.to_string(),
            ..RadioList::default()
        });
        let id = self.rig.profile_id.clone();
        self.start_rig(id.as_deref());
    }

    /// A new modem (or none): its telemetry client, and what it said, are gone.
    pub(super) fn rig_modem_changed(&mut self) {
        self.mercury_ptt_unseen(ModemState::Unavailable);
        self.audio.reset();
        self.rig.sim = None;
        self.rig.tele_tx = None;
        self.rig.radio_list = None;
        self.rig.tx_wait = None;
        self.rig.tx_pending = None;
        self.rig.band = None;
        self.rig.policy.set_tx_level(None);
        // The new modem is asked again; the old one's Tune ends with it
        // (and Mercury stops it by itself after 60 s regardless).
        self.rig.tune.supported = None;
        self.rig.tune.stopped(); // published at the end of the turn, after the state
    }

    /// Calls and broadcasts wait while Tune is on.
    pub(super) fn refuse_if_tuning(&self) -> Result<(), AppError> {
        if self.rig.tune.active {
            return Err(refused(RigRefusal::Tuning));
        }
        Ok(())
    }

    /// Tune keys a carrier only while the cross-check can watch it: a lost
    /// rig link or a PTT fault stops it.
    fn stop_tune_unchecked(&mut self, why: &str) {
        if self.rig.tune.active && self.tune(false).is_ok() {
            let line = self.discovery.note("rig", format!("Tune stopped: {why}"));
            self.emit(line);
        }
    }

    /// Abort also stops Tune, or one still waiting for data mode. True if it did.
    pub(super) fn stop_tune_for_abort(&mut self) -> bool {
        let held = matches!(self.rig.held_tx, Some((HeldTx::Tune, _)));
        (self.rig.tune.active || held) && self.tune(false).is_ok()
    }

    /// Publish the Tune state if it changed.
    fn emit_tune(&mut self) {
        let tune = self.rig.tune.view();
        if self.rig.tune.shown.as_ref() != Some(&tune) {
            self.rig.tune.shown = Some(tune.clone());
            self.emit(AppEvent::Tune { tune });
        }
    }

    /// The tune level for the band the rig is on, or the default.
    fn band_tune_level(&self) -> (Option<String>, f32) {
        let band = self.tuning(Instant::now()).freq.and_then(|f| band_for(f.value)).map(String::from);
        let level = match (self.rig.profile_id.as_deref(), band.as_deref()) {
            (Some(id), Some(b)) => BandLevels::for_band(&self.store, id, b).tune_dbfs,
            _ => BandLevels::default().tune_dbfs,
        };
        (band, level)
    }

    pub(super) fn tune(&mut self, on: bool) -> Result<CommandOk, AppError> {
        if !on {
            // A Tune waiting for a clear channel, or for the radio's data
            // mode, never starts (audit 2 M3).
            self.cancel_waiting_tune();
            if matches!(self.rig.held_tx, Some((HeldTx::Tune, _))) {
                self.rig.held_tx = None;
                self.rig.dirty = true;
            }
            // Always allowed, and sent even if IonHamChat thinks it is off.
            let sent = self.command_modem(ModemCmd::Tune(TuneArg::Off));
            if self.rig.tune.active {
                if sent.is_ok() {
                    self.rig.tune.off_sent = true;
                    self.rig.tune.off_retry = None;
                } else {
                    // Not even queued: the tick tries again (audit 2 A2-10).
                    self.rig.tune.off_retry = Some(Instant::now() + TUNE_OFF_RETRY);
                }
            }
            sent?;
            return Ok(CommandOk::Done);
        }
        if self.rig.tune.active {
            return Err(conflict("Tune is already on".into()));
        }
        self.tune_checks()?;
        if self.rig.held_tx.is_some() {
            return Err(conflict("Tune is starting: the radio is being set to data mode".into()));
        }
        if let Some(why) = self.waiting_refusal() {
            return Err(conflict(why));
        }
        if self.ensure_data_mode() {
            self.rig.held_tx = Some((HeldTx::Tune, Instant::now() + DATA_MODE_HOLD));
            return Ok(CommandOk::Done);
        }
        // Then the channel: with it busy, Tune waits.
        self.send_when_clear(Waiting::Tune).map(|_| CommandOk::Done)
    }

    /// What stops Tune now, if anything: the rig gate, and whether this
    /// modem can tune at all.
    pub(super) fn tune_checks(&self) -> Result<(), AppError> {
        rig_gate(self.activity(), &self.rig.policy, &RigChange::Tune, self.attached()).map_err(refused)?;
        match self.rig.tune.supported {
            Some(true) => Ok(()),
            Some(false) => Err(conflict(match self.active_profile().map(|p| p.modem.driver()) {
                Some(d) if !d.adapter().capabilities().tune => {
                    format!("{} has no command to tune with: use the radio's own tune function", d.adapter().name())
                }
                _ => "this Mercury has no TUNE: update Mercury to tune from IonHamChat".into(),
            })),
            None => Err(conflict("not yet: the modem has not said whether it can tune".into())),
        }
    }

    /// How long Tune lasts: our limit, or the modem's own if that is shorter.
    fn tune_limit(&self) -> Duration {
        let own = self.active_profile().and_then(|p| p.modem.driver().adapter().tune_max());
        own.map_or(self.rig.tune_limit, |max| max.min(self.rig.tune_limit))
    }

    /// Key the modem's tuning carrier, its checks passed.
    pub(super) fn start_tune(&mut self) -> Result<CommandOk, AppError> {
        let (_, level) = self.band_tune_level();
        self.command_modem(ModemCmd::Tune(TuneArg::Level(level)))?;
        let limit = self.tune_limit();
        let ahead = chrono::Duration::from_std(limit).unwrap_or_default();
        let ends = (chrono::Utc::now() + ahead).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        let t = &mut self.rig.tune;
        t.active = true;
        t.level = Some(level);
        t.until = Some((Instant::now() + limit, ends));
        t.off_sent = false;
        t.off_retry = None;
        self.emit_tune();
        Ok(CommandOk::Done)
    }

    pub(super) fn set_tune_level(&mut self, dbfs: f32) -> Result<CommandOk, AppError> {
        if !self.rig.tune.active {
            return Err(conflict("Tune is not on".into()));
        }
        if self.active_profile().is_some_and(|p| !p.modem.capabilities().tune_level) {
            return Err(conflict("this modem tunes at its own transmit level: change it in the modem".into()));
        }
        if !dbfs.is_finite() || !(TUNE_RANGE.0..=TUNE_RANGE.1).contains(&dbfs) {
            let m = format!("Tune level must be {} to {} dBFS", TUNE_RANGE.0, TUNE_RANGE.1);
            return Err(invalid("dbfs", &m));
        }
        self.command_modem(ModemCmd::Tune(TuneArg::Level(dbfs)))?;
        self.rig.tune.level = Some(dbfs);
        // Remembered for the band, as the Settings levels table shows.
        if let (Some(id), (Some(band), _)) = (self.rig.profile_id.clone(), self.band_tune_level()) {
            let levels = BandLevels { tune_dbfs: dbfs, ..BandLevels::for_band(&self.store, &id, &band) };
            BandLevels::save(&mut self.store, &id, &band, levels).map_err(|message| AppError::Storage { message })?;
        }
        self.emit_tune();
        Ok(CommandOk::Done)
    }

    /// What became of a TUNE command, or the probe.
    pub(super) fn tune_report(&mut self, result: TuneResult) {
        match result {
            TuneResult::Supported(s) => self.rig.tune.supported = Some(s),
            TuneResult::Started => {}
            TuneResult::Stopped => self.rig.tune.stopped(),
            TuneResult::Refused { off, why } => {
                let line = self.discovery.note("rig", format!("Tune refused: {why}"));
                self.emit(line);
                if off {
                    // The carrier may still be on: keep Tune shown on and
                    // send the Off again until Mercury takes it (audit 2 H3).
                    if self.rig.tune.active {
                        self.rig.tune.off_sent = false;
                        self.rig.tune.off_retry = Some(Instant::now() + TUNE_OFF_RETRY);
                    }
                } else {
                    if self.rig.tune.active && !self.rig.tune.off_sent {
                        // It may still be on at the old level: never leave it.
                        let _ = self.command_modem(ModemCmd::Tune(TuneArg::Off));
                    }
                    self.rig.tune.stopped();
                }
            }
        }
        self.emit_tune();
    }

    /// Stop Tune once its time is up.
    fn sync_tune(&mut self, now: Instant) {
        if self.rig.tune.active && self.rig.tune.off_retry.is_some_and(|at| now >= at) {
            if self.command_modem(ModemCmd::Tune(TuneArg::Off)).is_ok() {
                self.rig.tune.off_sent = true;
                self.rig.tune.off_retry = None;
            } else {
                self.rig.tune.off_retry = Some(now + TUNE_OFF_RETRY);
            }
            return;
        }
        let t = &self.rig.tune;
        if !t.active || t.off_sent || t.until.as_ref().is_none_or(|u| now < u.0) {
            return;
        }
        let secs = self.tune_limit().as_secs_f32();
        let sent = self.command_modem(ModemCmd::Tune(TuneArg::Off)).is_ok();
        if !sent && self.task.is_some() {
            // The modem's queue is full: the next tick tries again, rather
            // than calling Tune stopped while it may still be on (audit L4).
            return;
        }
        let line = self.discovery.note("rig", format!("Tune stopped after {secs:.0} s"));
        self.emit(line);
        if sent {
            self.rig.tune.off_sent = true;
        } else {
            self.rig.tune.stopped();
            self.emit_tune();
        }
    }

    /// Mercury has taken this PTT setting: its radio_list says so, and it did
    /// not refuse it.
    fn ptt_taken(&self, want: &TelemetryCmd) -> bool {
        self.rig.ptt_refused.as_ref().is_none_or(|(c, _)| c != want)
            && self.rig.radio_list.as_ref().is_some_and(|rl| ptt_echo_matches(rl, want))
    }

    /// Mercury's answer to the PTT setting last sent. The radio_list may come
    /// before or after it.
    fn ptt_answered(&mut self, ok: bool) {
        let Some((sent, _)) = &self.rig.ptt_sent else { return };
        if ok {
            self.rig.ptt_refused = None;
            self.push_mercury_ptt();
            return;
        }
        let before = self.rig.ptt_refused.as_ref().filter(|(c, _)| c == sent).map_or(0, |(_, n)| *n);
        let times = before.saturating_add(1);
        self.rig.ptt_refused = Some((sent.clone(), times));
        // A radio_list that came first has cleared the count.
        self.rig.ptt_tries = self.rig.ptt_tries.max(times);
    }

    /// Set Mercury's PTT to match the rig settings (M3b.1 §5.2), once its
    /// radio_list is known and differs; while the station is busy, later.
    pub(super) fn push_mercury_ptt(&mut self) {
        let Some(want) = mercury_ptt_for(&self.rig.cfg, self.rig.listen()) else {
            self.rig.ptt_deferred = false;
            return;
        };
        if self.rig.radio_list.is_none() {
            return;
        }
        if self.ptt_taken(&want) {
            self.rig.ptt_deferred = false;
            self.rig.ptt_tries = 0;
            return;
        }
        let now = Instant::now();
        let same = self.rig.ptt_sent.as_ref().filter(|(c, _)| *c == want).map(|(_, at)| *at);
        if same.is_some_and(|at| now.saturating_duration_since(at) < PTT_RESEND_GAP) {
            return;
        }
        if same.is_none() {
            self.rig.ptt_tries = 0;
        }
        if self.rig.ptt_tries >= PTT_TRIES {
            if self.rig.ptt_tries == PTT_TRIES {
                self.rig.ptt_tries += 1;
                self.rig.ptt_deferred = false;
                let line = self.discovery.note("rig", PTT_GAVE_UP);
                self.emit(line);
            }
            return;
        }
        if self.activity() != Activity::Idle || self.rig.tune.active {
            self.rig.ptt_deferred = true;
            return;
        }
        let Some(tx) = &self.rig.tele_tx else { return };
        if tx.try_send(want.clone()).is_ok() {
            self.rig.ptt_deferred = false;
            self.rig.ptt_sent = Some((want, now));
            self.rig.ptt_tries += 1;
            let line = self.discovery.note("rig", "set Mercury's PTT to match the rig settings");
            self.emit(line);
        } else if self.rig.ptt_tries > 0 {
            // The queue is full: not a try. The retry timer waits another gap.
            self.rig.ptt_sent = Some((want, now));
        }
    }

    /// The modem's telemetry client takes commands here.
    pub(super) fn rig_telemetry(&mut self, tx: mpsc::Sender<TelemetryCmd>) {
        self.rig.tele_tx = Some(tx);
    }

    /// What the rig side reads from Mercury's telemetry.
    pub(super) fn rig_telemetry_msg(&mut self, msg: &TelemetryMsg) {
        match msg {
            TelemetryMsg::RadioList(rl) => {
                let before = self.rig.policy.owner_check().clone();
                let moved = self.rig.mercurys_port() != Some(rl.device_path.as_str());
                self.rig.radio_list = Some(rl.clone());
                if moved {
                    self.check_gps_port();
                }
                self.push_mercury_ptt();
                let after = owner_check(&self.rig.cfg, Some(rl), self.rig.listen());
                if after != before {
                    let was_refused = matches!(before, OwnerCheck::Refused { .. });
                    let refused = matches!(after, OwnerCheck::Refused { .. });
                    if let OwnerCheck::Refused { reason } | OwnerCheck::Warn { reason } = &after {
                        let line = self.discovery.note("rig", reason.clone());
                        self.emit(line);
                    }
                    if refused != was_refused {
                        // Stop the link, or start it again now that Mercury has changed.
                        let id = self.rig.profile_id.clone();
                        self.start_rig(id.as_deref());
                    } else {
                        self.rig.policy.set_owner_check(after);
                    }
                    self.rig.dirty = true;
                }
            }
            TelemetryMsg::Status(st) => {
                if let (Some((band, db, _)), Some(now)) = (&self.rig.tx_wait, st.tx_gain_db) {
                    if (now - db).abs() <= TX_LEVEL_TOLERANCE {
                        let result = TxLevelResult::Applied { band: band.clone(), db: *db };
                        self.rig.tx_wait = None;
                        self.tx_level_done(result);
                    }
                }
            }
            TelemetryMsg::CommandFailed { reason } => {
                if let Some((band, _, _)) = self.rig.tx_wait.take() {
                    self.tx_level_done(TxLevelResult::NotApplied { band, reason: reason.clone() });
                }
            }
            TelemetryMsg::PttAnswer { ok } => self.ptt_answered(*ok),
            TelemetryMsg::Link(_) | TelemetryMsg::Audio(_) => {}
        }
    }

    fn tx_level_done(&mut self, result: TxLevelResult) {
        let text = match &result {
            TxLevelResult::Applied { band, db } => format!("TX level for {band} applied: {db:+.1} dB"),
            TxLevelResult::NotApplied { band, reason } => format!("TX level for {band} not applied: {reason}"),
            TxLevelResult::Pending { .. } => return,
        };
        let line = self.discovery.note("rig", text);
        self.emit(line);
        self.rig.policy.set_tx_level(Some(result));
        self.rig.dirty = true;
    }

    pub(super) fn band_levels(&self) -> Result<CommandOk, AppError> {
        let id = self.active_profile().map(|p| p.id).ok_or_else(|| conflict("no station is selected".into()))?;
        Ok(CommandOk::BandLevels { levels: BandLevels::load_all(&self.store, &id) })
    }

    pub(super) fn set_band_levels(&mut self, band: String, levels: BandLevels) -> Result<CommandOk, AppError> {
        let Some(id) = self.active_profile().map(|p| p.id) else {
            return Err(conflict("no station is selected".into()));
        };
        if !BANDS.iter().any(|(_, _, b)| *b == band) {
            return Err(invalid("band", "Choose an amateur band, e.g. 40m"));
        }
        levels.validate().map_err(|m| invalid("levels", &m))?;
        BandLevels::save(&mut self.store, &id, &band, levels).map_err(|message| AppError::Storage { message })?;
        if self.rig.band.as_deref() == Some(band.as_str()) {
            self.rig.tx_pending = Some((band, levels.tx_gain_db));
        }
        Ok(CommandOk::Done)
    }

    /// Follow the band, and apply a stored TX level once the station is idle.
    fn sync_tx_level(&mut self, now: Instant) {
        if let Some((band, _, deadline)) = &self.rig.tx_wait {
            if now >= *deadline {
                let band = band.clone();
                self.rig.tx_wait = None;
                let reason = format!("Mercury did not confirm the new level within {} s", TX_LEVEL_CONFIRM.as_secs());
                self.tx_level_done(TxLevelResult::NotApplied { band, reason });
            }
        }
        let band = self.tuning(now).freq.and_then(|f| band_for(f.value)).map(String::from);
        if band.is_some() && band != self.rig.band {
            self.rig.band = band.clone();
            let stored = match (self.rig.profile_id.as_deref(), band.as_deref()) {
                (Some(id), Some(b)) => BandLevels::load_all(&self.store, id).get(b).copied(),
                _ => None,
            };
            // A band without stored levels leaves Mercury's own level alone.
            self.rig.tx_pending = stored.map(|l| (band.clone().unwrap_or_default(), l.tx_gain_db));
        }
        let Some((band, db)) = self.rig.tx_pending.clone() else { return };
        if self.rig.tx_wait.is_some()
            || rig_gate(self.activity(), &self.rig.policy, &RigChange::TxLevel, self.attached()).is_err()
        {
            return; // waits until the station is idle
        }
        self.rig.tx_pending = None;
        let sent = self.rig.tele_tx.as_ref().is_some_and(|t| t.try_send(TelemetryCmd::SetTxGain(db)).is_ok());
        if sent {
            self.rig.tx_wait = Some((band.clone(), db, now + TX_LEVEL_CONFIRM));
            self.rig.policy.set_tx_level(Some(TxLevelResult::Pending { band, db }));
            self.rig.dirty = true;
        } else {
            let reason = "no telemetry connection to Mercury".to_string();
            self.tx_level_done(TxLevelResult::NotApplied { band, reason });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dial_stays_inside_the_radio_range_after_the_offset() {
        assert_eq!(to_dial(14_105_000, -1_000).unwrap(), 14_106_000);
        assert!(to_dial(MAX_FREQ_HZ, -1).is_err(), "above 60 MHz on the dial");
        assert!(to_dial(1_000, 2_000).is_err(), "below 0 Hz on the dial");
    }

    #[tokio::test]
    async fn tx_limit_events_reach_the_rig_channel() {
        let (events, from_engine) = tokio::sync::mpsc::unbounded_channel();
        let (out, mut inbox) = mpsc::channel(8);
        let forward = tokio::spawn(forward_tx_limit(from_engine, out));
        for e in [TxLimitEvent::StopFailed, TxLimitEvent::Stopped] {
            events.send(e).unwrap();
            let got = tokio::time::timeout(Duration::from_secs(2), inbox.recv()).await.expect("forwarded");
            assert_eq!(got, Some(RigMsg::TxLimit(e)));
        }
        drop(events);
        tokio::time::timeout(Duration::from_secs(2), forward).await.expect("ends with the engine").unwrap();
    }
}
