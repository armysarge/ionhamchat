//! Calling a station by itself when it is next heard, to deliver what is
//! queued for it: through the service, against the FakeNet modem pair. Side A
//! is the app's station; side B is the station it waits for.
#![cfg(feature = "sim")]

mod common;

use mc_core::app::{
    spawn_app, AppCommand, AppError, AppEvent, AppHandle, AppOptions, AppSnapshot, AutoConnectStation,
    AutoConnectTiming, CommandOk, EventEnvelope, ModemState, WaitTiming,
};
use mc_core::profile::{ModemTarget, StationProfile};
use mc_core::sim::serve_peer;
use mc_core::station::{Station, StationConfig};
use mc_storage::Store;
use mch_protocol::beacon::{Beacon, CAP_CHAT};
use mercury_adapter::fake::FakeNet;
use mercury_adapter::{Callsign, Endpoint};
use std::path::Path;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;
use tokio::time::Instant;

const ME: &str = "ZS6ABC";
const PEER: &str = "ZS6PEER";

fn short() -> AutoConnectTiming {
    AutoConnectTiming {
        delay: Duration::from_millis(200),
        spread: Duration::ZERO,
        retry: Duration::ZERO,
        quiet: Duration::from_secs(2),
    }
}

struct App {
    h: AppHandle,
    rx: Receiver<EventEnvelope>,
    net: std::sync::Arc<FakeNet>,
}

impl App {
    async fn start(root: &Path, timing: AutoConnectTiming) -> App {
        let net = FakeNet::start().await;
        let mut p = StationProfile::new_existing(ME);
        p.modem = ModemTarget::Existing {
            host: "127.0.0.1".into(),
            control_port: net.a_base,
            data_port: net.a_base + 1,
            broadcast_port: Some(net.a_bcast),
            telemetry_url: None,
        };
        App::with(root, net, p, timing).await
    }

    async fn with(root: &Path, net: std::sync::Arc<FakeNet>, p: StationProfile, timing: AutoConnectTiming) -> App {
        let opts = AppOptions {
            sim_root: Some(root.to_path_buf()),
            stations_root: Some(root.join("stations")),
            wait_timing: Some(WaitTiming { settle: Duration::ZERO, ..WaitTiming::default() }),
            auto_connect_timing: Some(timing),
            ..AppOptions::default()
        };
        let h = spawn_app(Store::open_in_memory().unwrap(), opts);
        let id = match h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() {
            CommandOk::Profile(p) => p.id,
            other => panic!("{other:?}"),
        };
        let rx = h.subscribe();
        h.call(AppCommand::SelectProfile { id: Some(id) }).await.unwrap();
        let mut app = App { h, rx, net };
        app.event("listening", |e| {
            matches!(e, AppEvent::ModemState { state: ModemState::Listening, .. }).then_some(())
        })
        .await;
        app
    }

    async fn event<T>(&mut self, what: &str, want: impl Fn(&AppEvent) -> Option<T>) -> T {
        let end = Instant::now() + common::secs(20);
        loop {
            match tokio::time::timeout_at(end, self.rx.recv()).await {
                Err(_) => panic!("timed out waiting for {what}"),
                Ok(Err(RecvError::Lagged(_))) => continue,
                Ok(Err(e)) => panic!("{e}"),
                Ok(Ok(env)) => {
                    if let Some(t) = want(&env.event) {
                        return t;
                    }
                }
            }
        }
    }

    /// The next line of the activity log that contains `part`.
    async fn line(&mut self, part: &str) -> String {
        self.event(part, |e| match e {
            AppEvent::Activity { entry } if entry.text.contains(part) => Some(entry.text.clone()),
            _ => None,
        })
        .await
    }

    async fn auto(&self, on: bool) -> Result<CommandOk, AppError> {
        self.h.call(AppCommand::SetAutoConnect { peer: PEER.into(), on }).await
    }

    async fn queue(&self, text: &str) {
        self.h.call(AppCommand::SendChat { peer: PEER.into(), text: text.into() }).await.unwrap();
    }

    async fn snapshot(&self) -> AppSnapshot {
        match self.h.call(AppCommand::Snapshot).await.unwrap() {
            CommandOk::Snapshot(s) => s,
            other => panic!("{other:?}"),
        }
    }

    async fn armed(&self) -> Vec<AutoConnectStation> {
        self.snapshot().await.auto_connect.into_vec()
    }

    async fn delivered(&mut self, text: &str) {
        self.event("the message delivered", |e| match e {
            AppEvent::MessageChanged { message } if message.body == text && message.state == "delivered" => Some(()),
            _ => None,
        })
        .await
    }

    async fn idle(&mut self) {
        let end = Instant::now() + common::secs(20);
        while self.snapshot().await.modem != ModemState::Listening {
            assert!(Instant::now() < end, "the app did not go idle");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn cq(&self) {
        self.net.air_cq(1, PEER, "2300");
    }

    /// Calls this station has made.
    fn calls(&self) -> usize {
        self.net.log().iter().filter(|l| l.starts_with("A> CONNECT")).count()
    }
}

/// The other station, answering calls and taking what is sent.
async fn peer(app: &App, root: &Path) -> tokio::task::JoinHandle<()> {
    let cfg = StationConfig::defaults(
        Callsign::parse(PEER).unwrap(),
        Endpoint::base("127.0.0.1", app.net.b_base),
        &root.join("peer"),
    );
    let mut st = Station::open(cfg).unwrap();
    st.attach().await.unwrap();
    st.set_listen(true).await.unwrap();
    let task = tokio::spawn(serve_peer(st, false, None));
    while !app.net.listening(1) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    task
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cq_brings_the_queued_messages_and_the_link_ends_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::start(dir.path(), short()).await;
    let _peer = peer(&app, dir.path()).await;
    app.queue("waiting for you").await;
    app.auto(true).await.unwrap();
    assert_eq!(app.armed().await.len(), 1);
    app.cq();
    app.delivered("waiting for you").await;
    app.line("nothing more to send").await;
    app.idle().await;
    assert!(app.armed().await.is_empty(), "off again once everything went");
    assert_eq!(app.calls(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_beacon_counts_as_heard() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::start(dir.path(), short()).await;
    let _peer = peer(&app, dir.path()).await;
    app.queue("hello").await;
    app.auto(true).await.unwrap();
    app.net.air_broadcast(1, Beacon::new(1, PEER, None, CAP_CHAT).unwrap().encode());
    app.delivered("hello").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_the_operator_joins_stays_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::start(dir.path(), short()).await;
    let _peer = peer(&app, dir.path()).await;
    app.queue("first").await;
    app.auto(true).await.unwrap();
    app.cq();
    app.delivered("first").await;
    app.queue("second").await;
    app.delivered("second").await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(app.snapshot().await.modem, ModemState::Connected);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_called_unless_armed_with_something_queued() {
    let dir = tempfile::tempdir().unwrap();
    let app = App::start(dir.path(), short()).await;
    app.queue("hello").await;
    app.cq(); // not armed
    tokio::time::sleep(Duration::from_millis(800)).await;
    app.auto(true).await.unwrap();
    app.net.air_cq(1, "ZS1OTHER", "2300"); // another station
    tokio::time::sleep(Duration::from_millis(800)).await;
    app.auto(false).await.unwrap();
    app.cq(); // off again
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(app.calls(), 0);

    let dir = tempfile::tempdir().unwrap();
    let app = App::start(dir.path(), short()).await;
    app.auto(true).await.unwrap();
    app.cq(); // nothing queued
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!((app.calls(), app.armed().await.len()), (0, 1), "it stays armed");
}

#[tokio::test(flavor = "multi_thread")]
async fn receive_only_never_calls_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::start(dir.path(), short()).await;
    app.queue("hello").await;
    app.auto(true).await.unwrap();
    app.h.call(AppCommand::SetReceiveOnly { on: true }).await.unwrap();
    app.cq();
    app.line("not called: Receive only is on").await;
    assert_eq!(app.calls(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_stopped_by_the_operator_is_not_tried_again() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::start(dir.path(), short()).await;
    app.net.set_unanswered_calls(true);
    app.queue("hello").await;
    app.auto(true).await.unwrap();
    app.cq();
    app.line("calling ZS6PEER by itself").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.h.call(AppCommand::CancelCall).await.unwrap();
    app.idle().await;
    assert!(app.armed().await.is_empty());
}

/// Heard is nothing a stranger may use to key this radio for ever.
#[tokio::test(flavor = "multi_thread")]
async fn it_gives_up_after_three_calls() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::start(dir.path(), short()).await; // nobody answers
    app.queue("hello").await;
    app.auto(true).await.unwrap();
    for n in 1..=3 {
        app.cq();
        app.event("a failed call", |e| matches!(e, AppEvent::CallFailed { .. }).then_some(())).await;
        app.idle().await;
        let a = app.armed().await;
        assert_eq!((a[0].calls, a[0].gave_up), (n, n == 3));
    }
    app.cq();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(app.armed().await[0].calls, 3);
}

/// RF-02: like beacons, never on by itself after a change of station.
#[tokio::test(flavor = "multi_thread")]
async fn another_station_starts_with_it_off() {
    let dir = tempfile::tempdir().unwrap();
    let app = App::start(dir.path(), short()).await;
    app.auto(true).await.unwrap();
    app.h.call(AppCommand::SelectProfile { id: None }).await.unwrap();
    assert!(app.armed().await.is_empty());
    assert!(matches!(app.auto(true).await, Err(AppError::Conflict { .. })), "no station");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_modem_that_hears_nobody_refuses_it() {
    let dir = tempfile::tempdir().unwrap();
    let net = FakeNet::start().await;
    let mut p = StationProfile::new_existing(ME);
    p.modem = ModemTarget::VaraHf { host: "127.0.0.1".into(), control_port: net.a_base };
    let h = spawn_app(
        Store::open_in_memory().unwrap(),
        AppOptions { stations_root: Some(dir.path().join("stations")), ..AppOptions::default() },
    );
    let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() else { panic!() };
    h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
    match h.call(AppCommand::SetAutoConnect { peer: PEER.into(), on: true }).await {
        Err(AppError::Conflict { message }) => assert!(message.contains("does not hear"), "{message}"),
        other => panic!("{other:?}"),
    }
}
