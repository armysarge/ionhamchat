//! One paired device's connection: its commands in, answers, events, beats
//! and the spectrum out.

use super::files::{Files, Opened};
use super::{goodbye, Answer, Conn, Inner, ANSWERS_KEPT};
use crate::devices::Device;
use crate::keys::Fingerprint;
use crate::policy::{self, Role};
use crate::wire::{self, Down, Frame, FrameReader, Goodbye, SmallSpectrum, Up, WireError, PROTOCOL};
use mc_core::app::files::{TransferDirection, TransferState};
use mc_core::app::BandFeed;
use mc_core::app::{AppCommand, AppError, AppEvent, AppSnapshot, CommandOk, ModemState};
use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::{broadcast, mpsc, oneshot, watch, Semaphore};
use tokio::task::JoinSet;
use tokio::time::Instant;

/// Frames waiting to go to a slow device, and its commands under way.
const OUT_QUEUE: usize = 64;
const AT_ONCE: usize = 16;
/// A device that takes nothing for this long is not there.
const WRITE_WITHIN: Duration = Duration::from_secs(20);
/// The spectrum goes at most five times a second.
const SPECTRUM_FASTEST: Duration = Duration::from_millis(200);
const SPECTRUM_SLOWEST: Duration = Duration::from_secs(10);

type Out = mpsc::Sender<Vec<u8>>;

/// When each of this connection's beats went.
struct Beats {
    start: Instant,
    every: Duration,
}

impl Beats {
    fn now(&self) -> u64 {
        (self.start.elapsed().as_nanos() / self.every.as_nanos().max(1)) as u64
    }

    fn sent(&self, n: u64) -> Instant {
        self.start + self.every * u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// Whether a command that names beat `n` is too old, or names a beat that
    /// was never sent.
    fn late(&self, n: u64, limit: Duration) -> bool {
        n > self.now() || self.sent(n).elapsed() > limit
    }
}

pub(super) async fn run(
    inner: Arc<Inner>,
    key: Fingerprint,
    device: Device,
    watches: bool,
    mut reader: FrameReader<impl AsyncRead + Unpin>,
    mut write: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<(), WireError> {
    // Heard from the event stream before the device takes its first copy.
    let events = inner.app.subscribe();
    let (stop, mut stopped) = oneshot::channel();
    let let_in = {
        let mut s = inner.lock();
        // Looked up again: it may have been removed since the handshake.
        if s.devices.get(&key).is_some_and(|d| d.role == device.role) {
            let replaced = s.conns.contains_key(&key);
            s.hang_up(&key, Goodbye::Replaced);
            s.serial += 1;
            let serial = s.serial;
            s.conns.insert(key, Conn { serial, stop });
            if !watches {
                s.heard.insert(key, Instant::now());
            }
            if let Err(e) = s.devices.connected(&key) {
                tracing::warn!("station service: device list: {e}");
            }
            inner.publish(&s);
            Some((serial, replaced))
        } else {
            None
        }
    };
    let Some((serial, replaced)) = let_in else { return goodbye(&mut write, Goodbye::Changed).await };
    if !replaced {
        inner.note(format!("{} connected", device.name));
    }

    let beats = Arc::new(Beats { start: Instant::now(), every: inner.timing.beat });
    let (out, queue) = mpsc::channel(OUT_QUEUE);
    let welcome = Down::Welcome {
        protocol: PROTOCOL,
        app: inner.app_version.clone(),
        role: device.role,
        commands: policy::allowed(device.role),
        started_utc: inner.started_utc.clone(),
        beat: 0,
        beat_ms: u32::try_from(inner.timing.beat.as_millis()).unwrap_or(u32::MAX),
        watch_ms: u32::try_from(inner.timing.watch.as_millis()).ok(),
        band: true,
    };
    let _ = out.send(wire::message(&welcome)).await;
    let mut writer = tokio::spawn(write_all(write, queue));
    let (spectrum, wanted) = watch::channel(None);
    let (band, band_wanted) = watch::channel(None);
    let watching = watch::channel(watches).0;
    // These end with the connection.
    let mut side = JoinSet::new();
    side.spawn(send_events(events, device.role, watching.subscribe(), out.clone()));
    side.spawn(send_beats(beats.clone(), inner.timing.watch, watching.subscribe(), out.clone()));
    side.spawn(send_spectrum(inner.app.spectrum(), wanted, out.clone()));
    side.spawn(send_band(inner.app.band(), band_wanted, out.clone()));

    let mut conn = Connection {
        inner: inner.clone(),
        key,
        device: device.clone(),
        out: out.clone(),
        beats,
        spectrum,
        band,
        watching: watching.clone(),
        files: Files::default(),
        at_once: Arc::new(Semaphore::new(AT_ONCE)),
    };
    let last = Mutex::new(Instant::now());
    let ended = loop {
        let watches = *watching.borrow();
        let alive = || {
            *last.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
            if !watches {
                inner.lock().heard.insert(key, Instant::now());
            }
        };
        let gone = if watches { inner.timing.watch * 5 / 2 } else { inner.timing.gone };
        // What has come is read first, also after a command that took long.
        let frame = tokio::select! {
            biased;
            why = &mut stopped => break Ok(why.ok()),
            _ = &mut writer => break Err(WireError::Ended),
            f = reader.next::<Up>(wire::MAX_UP, alive) => f,
            () = silence(&last, gone) => break Err(WireError::Io(std::io::ErrorKind::TimedOut.into())),
        };
        let handled = match frame {
            Err(e) => Err(e),
            Ok(f) => conn.handle(f).await,
        };
        match handled {
            Ok(()) => {}
            Err(WireError::Malformed | WireError::TooLong { .. }) => break Ok(Some(Goodbye::Protocol)),
            Err(e) => break Err(e),
        }
    };
    side.shutdown().await;
    let gone = {
        let mut s = inner.lock();
        // A connection that replaced this one, or a removal, has had its say.
        let mine = s.conns.get(&key).is_some_and(|c| c.serial == serial);
        if mine {
            s.conns.remove(&key);
            inner.publish(&s);
        }
        mine
    };
    if gone {
        inner.note(format!("{} disconnected", device.name));
    }
    if let Ok(Some(reason)) = &ended {
        let _ = out.try_send(wire::message(&Down::Goodbye { reason: *reason }));
    }
    drop((conn, out));
    // Commands under way still hold the queue; they finish without this device.
    if !writer.is_finished() {
        let _ = tokio::time::timeout(Duration::from_secs(1), &mut writer).await;
        writer.abort();
    }
    ended.map(|_| ())
}

/// Until the device has been silent so long that it counts as gone.
async fn silence(last: &Mutex<Instant>, gone: Duration) {
    loop {
        let silent = last.lock().unwrap_or_else(PoisonError::into_inner).elapsed();
        match gone.checked_sub(silent) {
            Some(left) if !left.is_zero() => tokio::time::sleep(left).await,
            _ => return,
        }
    }
}

async fn write_all(mut write: impl AsyncWrite + Unpin, mut queue: mpsc::Receiver<Vec<u8>>) {
    while let Some(bytes) = queue.recv().await {
        // A long answer may take long; a device that takes nothing may not.
        for part in bytes.chunks(wire::CHUNK) {
            if !matches!(tokio::time::timeout(WRITE_WITHIN, write.write_all(part)).await, Ok(Ok(()))) {
                return;
            }
        }
        if !matches!(tokio::time::timeout(WRITE_WITHIN, write.flush()).await, Ok(Ok(()))) {
            return;
        }
    }
    let _ = write.shutdown().await;
}

/// Whether an event is something to tell an operator who is not looking.
fn is_news(e: &AppEvent) -> bool {
    match e {
        AppEvent::Session { .. } | AppEvent::CallFailed { .. } | AppEvent::Fault { .. } => true,
        AppEvent::PlanNotice { .. } | AppEvent::NetNotice { .. } => true,
        AppEvent::ModemState { state, .. } => matches!(state, ModemState::Faulted | ModemState::Recovering),
        AppEvent::MessageChanged { message: m } => {
            matches!((m.direction.as_str(), m.state.as_str()), ("in", "received") | ("out", "uncertain" | "failed"))
        }
        AppEvent::Transfer { transfer: t } => {
            t.direction == TransferDirection::In && matches!(t.state, TransferState::Offered | TransferState::Complete)
        }
        AppEvent::Heard { station } => station.favourite,
        _ => false,
    }
}

async fn send_events(
    mut events: broadcast::Receiver<mc_core::app::EventEnvelope>,
    role: Role,
    watching: watch::Receiver<bool>,
    out: Out,
) {
    loop {
        let mut news = true;
        let m = match events.recv().await {
            Ok(env) if *watching.borrow() && !is_news(&env.event) => continue,
            Ok(mut env) => {
                if let (Role::View, AppEvent::Gps { gps }) = (role, &mut env.event) {
                    policy::hide_position(gps);
                }
                news = is_news(&env.event);
                match serde_json::to_value(&env) {
                    Ok(envelope) => Down::Event { envelope },
                    Err(e) => {
                        tracing::warn!("station service: an event could not be sent: {e}");
                        Down::Missed
                    }
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => Down::Missed,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Ok(place) = out.reserve().await else { return };
        // The device may have been put away meanwhile. Held until the event is
        // on its way: nothing but news follows the answer to that.
        let watches = watching.borrow();
        if news || !*watches {
            place.send(wire::message(&m));
        }
    }
}

async fn send_beats(beats: Arc<Beats>, slow: Duration, mut watching: watch::Receiver<bool>, out: Out) {
    // Beats keep their numbers: a device that watches gets one in so many.
    let few = (slow.as_nanos() / beats.every.as_nanos().max(1)).max(1) as u64;
    loop {
        let n = beats.now() + if *watching.borrow_and_update() { few } else { 1 };
        tokio::select! {
            () = tokio::time::sleep_until(beats.sent(n)) => {}
            changed = watching.changed() => match changed {
                Ok(()) => continue,
                Err(_) => return,
            },
        }
        if out.send(wire::message(&Down::Beat { n })).await.is_err() {
            return;
        }
    }
}

/// The spectrum while the device shows it: the newest, at the pace it asked.
async fn send_spectrum(
    mut spectra: watch::Receiver<Option<Arc<mercury_adapter::telemetry::Spectrum>>>,
    mut wanted: watch::Receiver<Option<Duration>>,
    out: Out,
) {
    loop {
        let Ok(every) = wanted.wait_for(Option::is_some).await.map(|w| w.expect("waited for one")) else { return };
        spectra.mark_changed();
        while *wanted.borrow_and_update() == Some(every) {
            tokio::select! {
                changed = wanted.changed() => if changed.is_err() { return },
                changed = spectra.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    let small = match spectra.borrow_and_update().as_deref() {
                        Some(s) => SmallSpectrum::from_bins(s.sample_rate, &s.bins),
                        None => SmallSpectrum::none(),
                    };
                    if out.send(wire::spectrum(&small)).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(every).await;
                }
            }
        }
    }
}

/// The radio's own spectrum while the device shows it. The radio sends it only
/// while someone looks: this device counts from its asking until it stops or
/// its connection ends.
async fn send_band(mut feed: BandFeed, mut wanted: watch::Receiver<Option<Duration>>, out: Out) {
    loop {
        let Ok(every) = wanted.wait_for(Option::is_some).await.map(|w| w.expect("waited for one")) else { return };
        let _looking = feed.view();
        while *wanted.borrow_and_update() == Some(every) {
            if out.send(wire::message(&Down::Band { picture: plain(&feed.picture()) })).await.is_err() {
                return;
            }
            tokio::time::sleep(every).await;
            tokio::select! {
                changed = wanted.changed() => if changed.is_err() { return },
                more = feed.changed() => if !more { return },
            }
        }
    }
}

fn refused(reason: &'static str, message: &str) -> AppError {
    AppError::Refused { reason, message: message.into() }
}

fn plain<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}

struct Connection {
    inner: Arc<Inner>,
    key: Fingerprint,
    device: Device,
    out: Out,
    beats: Arc<Beats>,
    spectrum: watch::Sender<Option<Duration>>,
    band: watch::Sender<Option<Duration>>,
    watching: watch::Sender<bool>,
    files: Files,
    at_once: Arc<Semaphore>,
}

impl Connection {
    async fn answer(&self, id: u64, r: Result<Value, AppError>) {
        reply(&self.out, id, r.map_err(|e| plain(&e))).await;
    }

    fn may_operate(&self) -> Result<(), AppError> {
        if self.device.role < Role::Operate {
            return Err(refused("remote.notAllowed", "this device may only look"));
        }
        Ok(())
    }

    async fn handle(&mut self, frame: Frame<Up>) -> Result<(), WireError> {
        let up = match frame {
            Frame::Message(up) => up,
            Frame::Piece(p) => {
                self.files.piece(p).await;
                return Ok(());
            }
            Frame::Spectrum(_) => return Err(WireError::Malformed),
        };
        let opened =
            |o: Opened| serde_json::json!({ "handle": o.handle, "name": o.name, "size": o.size, "count": o.count });
        match up {
            Up::Beat => {}
            Up::Watch { id, on } => self.watch(id, on).await,
            Up::Command { id, beat, cmd } => self.command(id, beat, cmd).await,
            Up::Since { id, seq } => {
                let r = self.inner.app.events_since(seq).await;
                self.answer(id, r.map(|s| plain(&s))).await;
            }
            Up::Spectrum { on, every_ms } => {
                let every = Duration::from_millis(every_ms.into()).clamp(SPECTRUM_FASTEST, SPECTRUM_SLOWEST);
                self.spectrum.send_replace(on.then_some(every));
            }
            Up::Band { on, every_ms } => {
                let every = Duration::from_millis(every_ms.into()).clamp(SPECTRUM_FASTEST, SPECTRUM_SLOWEST);
                self.band.send_replace(on.then_some(every));
            }
            Up::Upload { id, name, size } => {
                let r = match self.may_operate() {
                    Ok(()) => self.files.upload(&self.inner, &name, size).await,
                    Err(e) => Err(e),
                };
                self.answer(id, r.map(opened)).await;
            }
            Up::PrepareUpload { id, handle, photo } => {
                let r = self.files.prepare(&self.inner, handle, photo).await;
                self.answer(id, r.map(|ok| plain(&ok))).await;
            }
            Up::Open { id, fetch } => {
                let r = self.files.fetch(&self.inner, fetch).await;
                self.answer(id, r.map(opened)).await;
            }
            Up::Read { id, handle, offset } => match self.files.read(handle, offset).await {
                Ok(bytes) => {
                    let _ = self.out.send(wire::piece(id, offset, &bytes)).await;
                }
                Err(e) => self.answer(id, Err(e)).await,
            },
            Up::Close { handle } => self.files.close(handle),
            Up::Devices { id } => {
                let r = self.may_settings().map(|()| plain(&self.inner.lock().devices.list()));
                self.answer(id, r).await;
            }
            Up::RemoveDevice { id, device } => {
                let r = self.may_settings().and_then(|()| {
                    self.inner.remove(&device).map_err(|e| AppError::Storage { message: e.to_string() })
                });
                self.answer(id, r.map(Value::Bool)).await;
            }
            Up::Hello { .. } | Up::Pair { .. } => return Err(WireError::Malformed),
        }
        Ok(())
    }

    /// The device was put away, or its operator is back.
    async fn watch(&self, id: u64, on: bool) {
        if on {
            self.spectrum.send_replace(None);
            self.band.send_replace(None);
        } else {
            self.inner.lock().heard.insert(self.key, Instant::now());
        }
        self.watching.send_replace(on);
        if !on {
            // A beat for its next command to name, before it can give one.
            let _ = self.out.send(wire::message(&Down::Beat { n: self.beats.now() })).await;
            let _ = self.out.send(wire::message(&Down::Missed)).await;
        }
        self.answer(id, Ok(Value::Bool(on))).await;
    }

    fn may_settings(&self) -> Result<(), AppError> {
        if self.device.role < Role::Settings {
            return Err(refused("remote.notAllowed", "this device may not change settings"));
        }
        Ok(())
    }

    async fn command(&mut self, id: u64, beat: u64, cmd: Value) {
        // A later version's command, or not one at all: refused by itself.
        let Ok(cmd) = serde_json::from_value::<AppCommand>(cmd) else {
            let e = refused("remote.unsupported", "this station's version cannot do that");
            return self.answer(id, Err(e)).await;
        };
        if let Err(reason) = policy::may(self.device.role, &cmd) {
            return self.answer(id, Err(refused(reason, "this device may not do that"))).await;
        }
        // Off the reading loop, so a slow command does not hide the device's
        // beats; at most so many at once, or the reading waits.
        let Ok(seat) = self.at_once.clone().acquire_owned().await else { return };
        let (inner, key, name, out) = (self.inner.clone(), self.key, self.device.name.clone(), self.out.clone());
        if policy::reads_only(&cmd) {
            let role = self.device.role;
            tokio::spawn(async move {
                let r = inner.app.call(cmd).await.map(|ok| match ok {
                    CommandOk::Snapshot(s) => plain(&CommandOk::Snapshot(shown(role, s))),
                    ok => plain(&ok),
                });
                reply(&out, id, r.map_err(|e| plain(&e))).await;
                drop(seat);
            });
            return;
        }
        // A repeat gets the first answer, however late it is.
        let (tx, earlier) = {
            let mut s = inner.lock();
            let kept = s.answers.entry(key).or_default();
            match kept.by_id.get(&id) {
                Some(rx) => (None, Some(rx.clone())),
                None => {
                    let late =
                        !policy::stops(&cmd) && (*self.watching.borrow() || self.beats.late(beat, inner.timing.late));
                    if late {
                        (None, None)
                    } else {
                        let (tx, rx) = watch::channel(None);
                        kept.by_id.insert(id, rx);
                        kept.order.push_back(id);
                        if kept.order.len() > ANSWERS_KEPT {
                            let old = kept.order.pop_front().expect("not empty");
                            kept.by_id.remove(&old);
                        }
                        (Some(tx), None)
                    }
                }
            }
        };
        match (tx, earlier) {
            (_, Some(mut rx)) => {
                tokio::spawn(async move {
                    let first = rx.wait_for(Option::is_some).await.ok().and_then(|a| a.clone());
                    if let Some(a) = first {
                        reply(&out, id, (*a).clone()).await;
                    }
                    drop(seat);
                });
            }
            (None, None) => {
                let e = refused("remote.late", "this arrived too late and was not done");
                self.answer(id, Err(e)).await;
            }
            // Its own task: once begun it is finished, and its answer kept,
            // also if the device goes meanwhile.
            (Some(tx), None) => {
                tokio::spawn(async move {
                    let r: Answer = Arc::new(carry_out(&inner, key, &name, cmd).await.map_err(|e| plain(&e)));
                    tx.send_replace(Some(r.clone()));
                    reply(&out, id, (*r).clone()).await;
                    drop(seat);
                });
            }
        }
    }
}

fn shown(role: Role, mut s: AppSnapshot) -> AppSnapshot {
    policy::redact(role, &mut s);
    s
}

async fn reply(out: &Out, id: u64, r: Result<Value, Value>) {
    let (ok, error) = match r {
        Ok(v) => (Some(v), None),
        Err(e) => (None, Some(e)),
    };
    let mut bytes = wire::message(&Down::Answer { id, ok, error });
    if bytes.len() > wire::MAX_DOWN {
        let e = refused("remote.tooLong", "the answer is too long to send; ask for less");
        bytes = wire::message(&Down::Answer { id, ok: None, error: Some(plain(&e)) });
    }
    let _ = out.send(bytes).await;
}

/// Settings that would point the station at another program, file or folder
/// are changed at the station only.
async fn check_paths(inner: &Inner, cmd: &AppCommand) -> Result<(), AppError> {
    let at_station = || refused("remote.stationOnly", "folders and unlisted ports are set at the station");
    match cmd {
        AppCommand::SetRigConfig { .. } | AppCommand::TestRig { .. } | AppCommand::HamlibModels { .. } => {
            let CommandOk::RigSettings { config: now, .. } = inner.app.call(AppCommand::RigSettings).await? else {
                return Err(at_station());
            };
            let CommandOk::SerialPorts { ports } = inner.app.call(AppCommand::SerialPorts).await? else {
                return Err(at_station());
            };
            let fine = match cmd {
                AppCommand::SetRigConfig { config } | AppCommand::TestRig { config } => {
                    policy::rig_config_allowed(config, &now, &ports)
                }
                AppCommand::HamlibModels { hamlib_dir } => *hamlib_dir == now.hamlib_dir,
                _ => false,
            };
            fine.then_some(()).ok_or_else(at_station)
        }
        AppCommand::SetGps { source, .. } => {
            let CommandOk::Snapshot(s) = inner.app.call(AppCommand::Snapshot).await? else {
                return Err(at_station());
            };
            let CommandOk::SerialPorts { ports } = inner.app.call(AppCommand::SerialPorts).await? else {
                return Err(at_station());
            };
            policy::gps_allowed(source, &s.gps.source, &ports).then_some(()).ok_or_else(at_station)
        }
        AppCommand::SetFileSettings { settings } => match inner.app.call(AppCommand::FileSettings).await? {
            CommandOk::FileSettings(now) if now.receive_dir == settings.receive_dir => Ok(()),
            _ => Err(at_station()),
        },
        _ => Ok(()),
    }
}

/// Do it, and remember what it leaves running in the device's name.
async fn carry_out(inner: &Inner, key: Fingerprint, name: &str, cmd: AppCommand) -> Result<Value, AppError> {
    check_paths(inner, &cmd).await?;
    let line = policy::logged(&cmd).then(|| format!("{name}: {}", policy::words(&cmd)));
    let tunes = policy::starts_tune(&cmd);
    let calls = match &cmd {
        AppCommand::Call { peer } | AppCommand::Ping { peer } => Some(peer.trim().to_ascii_uppercase()),
        _ => None,
    };
    let waits = policy::may_wait_as(&cmd);
    // Before it starts: the carrier never runs without someone to stop it.
    let whose = if tunes { inner.lock().left.tune.replace(key) } else { None };
    let done = inner.app.call(cmd).await;
    if tunes && done.is_err() {
        // Refused: one that runs already stays with whoever started it.
        let mut s = inner.lock();
        if s.left.tune == Some(key) {
            s.left.tune = whose;
        }
    }
    if done.is_ok() {
        if tunes {
            // Again: a device removed meanwhile has been forgotten already.
            inner.lock().left.tune = Some(key);
        }
        if let Some(peer) = calls {
            inner.lock().left.link = Some((key, peer));
        }
        if let Some(kind) = waits {
            if let Ok(CommandOk::Snapshot(s)) = inner.app.call(AppCommand::Snapshot).await {
                if let Some(w) = s.tx_wait.filter(|w| w.what == kind) {
                    inner.lock().left.wait = Some((key, w.what, w.peer));
                }
            }
        }
        if let Some(line) = line {
            inner.note(line);
        }
    }
    done.map(|ok| plain(&ok))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_net_that_calls_is_news_to_a_device_that_watches() {
        let turn = AppEvent::NetNotice { kind: "turn".into(), net_call: "N1TEST".into(), name: "Test net".into() };
        assert!(is_news(&turn) && !is_news(&AppEvent::NetsChanged));
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_is_late_by_the_beat_it_names() {
        let b = Beats { start: Instant::now(), every: Duration::from_secs(2) };
        let limit = Duration::from_secs(10);
        assert!(!b.late(0, limit));
        assert!(b.late(1, limit), "a beat not sent yet");
        tokio::time::advance(Duration::from_secs(10)).await;
        assert!(!b.late(0, limit) && !b.late(5, limit));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(b.late(0, limit) && !b.late(1, limit));
        assert!(b.late(u64::MAX, limit));
    }
}
