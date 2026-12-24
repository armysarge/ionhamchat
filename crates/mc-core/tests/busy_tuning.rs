//! The busy detector's settings and calibration, against a fake Mercury with
//! the commands of Rhizomatica/mercury#781 and a fake telemetry WebSocket.

mod common;

use mc_core::app::{
    spawn_app, AppCommand, AppError, AppEvent, AppHandle, AppOptions, BusyCalFailure, BusyCalTiming, BusyCalibration,
    BusyTuningView, ChannelState, CommandOk, EventEnvelope, ModemState,
};
use mc_core::profile::{ModemTarget, StationProfile};
use mc_storage::Store;
use mercury_adapter::fake::FakeNet;
use mercury_adapter::fake_ws::FakeWs;
use mercury_adapter::telemetry::Spectrum;
use mercury_adapter::BusySettings;
use std::path::Path;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

const STATUS: &str = r#"{"type":"status","bitrate":0,"snr":0.0,"direction":"rx","audio_ok":true}"#;

fn start(root: &Path) -> AppHandle {
    let timing = BusyCalTiming {
        settle: Duration::from_millis(300),
        measure: Duration::from_millis(1200),
        stall: Duration::from_secs(1),
    };
    let opts =
        AppOptions { stations_root: Some(root.join("stations")), busy_cal_timing: Some(timing), ..Default::default() };
    spawn_app(Store::open_in_memory().unwrap(), opts)
}

fn profile(net: &FakeNet, telemetry_url: Option<String>) -> StationProfile {
    let mut p = StationProfile::new_existing("ZS6ABC");
    p.modem = ModemTarget::Existing {
        host: "127.0.0.1".into(),
        control_port: net.a_base,
        data_port: net.a_base + 1,
        broadcast_port: None,
        telemetry_url,
    };
    p
}

async fn wait_for<T>(rx: &mut Receiver<EventEnvelope>, mut want: impl FnMut(&AppEvent) -> Option<T>) -> T {
    let end = tokio::time::Instant::now() + common::secs(30);
    loop {
        match tokio::time::timeout_at(end, rx.recv()).await.expect("the event in time") {
            Ok(env) => {
                if let Some(t) = want(&env.event) {
                    return t;
                }
            }
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => panic!("the event stream closed"),
        }
    }
}

async fn until(rx: &mut Receiver<EventEnvelope>, want: ModemState) {
    wait_for(rx, |e| matches!(e, AppEvent::ModemState { state, .. } if *state == want).then_some(())).await
}

async fn view(rx: &mut Receiver<EventEnvelope>, want: impl Fn(&BusyTuningView) -> bool) -> BusyTuningView {
    wait_for(rx, |e| match e {
        AppEvent::BusyTuning { view } if want(view) => Some(view.clone()),
        _ => None,
    })
    .await
}

async fn select(h: &AppHandle, p: StationProfile) -> (Receiver<EventEnvelope>, String) {
    let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() else { panic!() };
    let mut rx = h.subscribe();
    h.call(AppCommand::SelectProfile { id: Some(p.id.clone()) }).await.unwrap();
    until(&mut rx, ModemState::Listening).await;
    (rx, p.id)
}

async fn snapshot(h: &AppHandle) -> BusyTuningView {
    match h.call(AppCommand::Snapshot).await.unwrap() {
        CommandOk::Snapshot(s) => *s.busy_tuning,
        other => panic!("{other:?}"),
    }
}

fn busy_lines(net: &FakeNet) -> Vec<String> {
    let words = ["BUSYTHRESHOLD", "BUSYHYSTERESIS", "BUSYDEBOUNCE", "BUSYHANG"];
    net.log()
        .iter()
        .filter_map(|l| l.strip_prefix("A> "))
        .filter(|l| words.iter().any(|w| l.starts_with(w)))
        .map(String::from)
        .collect()
}

fn settings(threshold_db: u8, hysteresis_db: u8) -> BusySettings {
    BusySettings { threshold_db, hysteresis_db, debounce_ms: 400, hang_ms: 2500 }
}

/// None are sent until the operator sets some; then all four are, now and
/// after every attach (Mercury does not save them), and they outlive a restart
/// of the modem, but belong to the one station.
#[tokio::test(flavor = "multi_thread")]
async fn settings_are_sent_when_set_and_after_every_attach() {
    let (dir, net) = (tempfile::tempdir().unwrap(), FakeNet::start().await);
    let h = start(dir.path());
    let (mut rx, id) = select(&h, profile(&net, None)).await;
    assert_eq!(snapshot(&h).await, BusyTuningView::default());
    assert!(busy_lines(&net).is_empty(), "Mercury keeps its own");

    let want = settings(16, 5);
    h.call(AppCommand::SetBusySettings { settings: want }).await.unwrap();
    let v = view(&mut rx, |v| v.taken.is_some()).await;
    assert_eq!(v, BusyTuningView { settings: want, saved: true, taken: Some(true), calibration: None });
    assert_eq!(busy_lines(&net), ["BUSYTHRESHOLD 16", "BUSYHYSTERESIS 5", "BUSYDEBOUNCE 400", "BUSYHANG 2500"]);
    assert_eq!(net.busy_settings(0), want);

    // Mercury restarts on its own settings.
    net.set_busy_settings(0, BusySettings::default());
    net.kill_client(0);
    view(&mut rx, |v| v.taken.is_none()).await;
    view(&mut rx, |v| v.taken == Some(true)).await;
    assert_eq!(net.busy_settings(0), want);

    // Another station has none of its own; the first gets its own back.
    let (_, other) = select(&h, StationProfile { callsign: "ZS6XYZ".into(), ..profile(&net, None) }).await;
    assert_ne!(id, other);
    assert!(!snapshot(&h).await.saved);
    let mut rx = h.subscribe();
    h.call(AppCommand::SelectProfile { id: Some(id) }).await.unwrap();
    view(&mut rx, |v| v.saved && v.taken == Some(true)).await;
}

/// The two levels in whatever order Mercury allows, also from an ini pair it
/// would itself refuse.
#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_order_is_tried_the_other_way() {
    let (dir, net) = (tempfile::tempdir().unwrap(), FakeNet::start().await);
    let h = start(dir.path());
    let (mut rx, _) = select(&h, profile(&net, None)).await;

    // Down from 10 and 3: threshold first is WRONG.
    h.call(AppCommand::SetBusySettings { settings: settings(8, 2) }).await.unwrap();
    view(&mut rx, |v| v.taken == Some(true)).await;
    assert_eq!(busy_lines(&net)[..3], ["BUSYTHRESHOLD 8", "BUSYHYSTERESIS 2", "BUSYTHRESHOLD 8"]);
    assert_eq!(net.busy_settings(0), settings(8, 2));

    net.set_busy_settings(0, settings(3, 20));
    h.call(AppCommand::SetBusySettings { settings: settings(12, 3) }).await.unwrap();
    view(&mut rx, |v| v.settings == settings(12, 3) && v.taken == Some(true)).await;
    assert_eq!(net.busy_settings(0), settings(12, 3));
}

/// A Mercury without the commands: said, kept for a newer one, and harmless.
#[tokio::test(flavor = "multi_thread")]
async fn a_mercury_without_the_commands_is_said() {
    let (dir, net) = (tempfile::tempdir().unwrap(), FakeNet::start().await);
    net.set_no_busy_settings(0, true);
    let h = start(dir.path());
    let (mut rx, _) = select(&h, profile(&net, None)).await;
    h.call(AppCommand::SetBusySettings { settings: settings(16, 5) }).await.unwrap();
    let v = view(&mut rx, |v| v.taken.is_some()).await;
    assert_eq!((v.taken, v.saved), (Some(false), true));
    let sent = busy_lines(&net).len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(busy_lines(&net).len(), sent, "not asked again until it is attached again");
    let CommandOk::Snapshot(s) = h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
    assert_eq!(s.modem, ModemState::Listening);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_mercury_would_refuse_are_refused_here() {
    let (dir, net) = (tempfile::tempdir().unwrap(), FakeNet::start().await);
    let h = start(dir.path());
    let none = h.call(AppCommand::SetBusySettings { settings: settings(16, 5) }).await;
    assert!(matches!(none, Err(AppError::Conflict { .. })), "no station: {none:?}");
    select(&h, profile(&net, None)).await;
    for bad in [settings(8, 3), settings(41, 3), BusySettings { hang_ms: 10_001, ..Default::default() }] {
        let r = h.call(AppCommand::SetBusySettings { settings: bad }).await;
        assert!(matches!(r, Err(AppError::Validation { .. })), "{bad:?}: {r:?}");
    }
    assert!(busy_lines(&net).is_empty() && !snapshot(&h).await.saved);
}

/// Mercury's spectrum, 20 a second, until the task is dropped.
fn publish(ws: &std::sync::Arc<FakeWs>, level: f32) -> tokio::task::JoinHandle<()> {
    let ws = ws.clone();
    tokio::spawn(async move {
        for n in (0..200usize).cycle() {
            let mut bins = vec![level; 512];
            bins[100 + (n * 37) % 200] += 15.0;
            ws.send_binary(Spectrum { fft_size: 512, sample_rate: 8000, bins }.encode());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_calibration_measures_and_changes_nothing() {
    let (dir, net) = (tempfile::tempdir().unwrap(), FakeNet::start().await);
    let ws = std::sync::Arc::new(FakeWs::start().await);
    ws.set_status(Some(STATUS));
    let h = start(dir.path());
    let (mut rx, _) = select(&h, profile(&net, Some(ws.url.clone()))).await;
    let feed = publish(&ws, -110.0);
    h.call(AppCommand::StartBusyCalibration).await.unwrap();
    view(&mut rx, |v| matches!(v.calibration, Some(BusyCalibration::Measuring { percent: 1.. }))).await;
    let done = view(&mut rx, |v| !matches!(v.calibration, Some(BusyCalibration::Measuring { .. }))).await;
    let Some(BusyCalibration::Done { suggestion, steady: false, .. }) = done.calibration else { panic!("{done:?}") };
    assert_eq!(suggestion.problem(), None);
    assert!(busy_lines(&net).is_empty() && !done.saved, "a suggestion only");

    h.call(AppCommand::ClearBusyCalibration).await.unwrap();
    assert_eq!(snapshot(&h).await, BusyTuningView::default());
    feed.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_calibration_fails_without_a_spectrum_and_when_we_transmit() {
    let (dir, net) = (tempfile::tempdir().unwrap(), FakeNet::start().await);
    let ws = std::sync::Arc::new(FakeWs::start().await);
    ws.set_status(Some(STATUS));
    let h = start(dir.path());
    let none = h.call(AppCommand::StartBusyCalibration).await;
    assert!(matches!(none, Err(AppError::Conflict { .. })), "{none:?}");
    let (mut rx, _) = select(&h, profile(&net, Some(ws.url.clone()))).await;

    let failed = |reason| Some(BusyCalibration::Failed { reason });
    h.call(AppCommand::StartBusyCalibration).await.unwrap();
    view(&mut rx, |v| v.calibration == failed(BusyCalFailure::NoSpectrum)).await;

    let feed = publish(&ws, -110.0);
    h.call(AppCommand::StartBusyCalibration).await.unwrap();
    net.send_control(0, "PTT ON");
    view(&mut rx, |v| v.calibration == failed(BusyCalFailure::Interrupted)).await;
    feed.abort();
}

/// A sound input that gives nothing: the channel says so instead of clear.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_input_is_said_on_the_channel() {
    let (dir, net) = (tempfile::tempdir().unwrap(), FakeNet::start().await);
    let ws = std::sync::Arc::new(FakeWs::start().await);
    ws.set_status(Some(STATUS));
    let h = start(dir.path());
    let (mut rx, _) = select(&h, profile(&net, Some(ws.url.clone()))).await;
    let silent = publish(&ws, -300.0);
    let channel = |want: ChannelState| {
        move |e: &AppEvent| matches!(e, AppEvent::Beacon { status } if status.channel == want).then_some(())
    };
    wait_for(&mut rx, channel(ChannelState::NoAudio)).await;
    silent.abort();
    let noise = publish(&ws, -110.0);
    wait_for(&mut rx, channel(ChannelState::Quiet)).await;
    noise.abort();
}
