//! General broadcasts heard (`CALL: message`), through the service against the
//! FakeNet modem pair. Side A is the app's station; side B is on the air.
#![cfg(feature = "sim")]

mod common;

use mc_core::app::{
    spawn_app, AppCommand, AppEvent, AppHandle, AppOptions, CommandOk, EventEnvelope, HeardBroadcast, ModemState,
};
use mc_core::profile::{ModemTarget, StationProfile};
use mc_storage::Store;
use mch_protocol::beacon::{Beacon, CAP_CHAT};
use mercury_adapter::fake::FakeNet;
use std::path::Path;
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;
use tokio::time::Instant;

fn opts(root: &Path) -> AppOptions {
    AppOptions {
        sim_root: Some(root.to_path_buf()),
        stations_root: Some(root.join("stations")),
        ..AppOptions::default()
    }
}

/// A station on side A of `net`, with its broadcast port.
fn existing(net: &FakeNet) -> StationProfile {
    let mut p = StationProfile::new_existing("ZS6ABC");
    p.modem = ModemTarget::Existing {
        host: "127.0.0.1".into(),
        control_port: net.a_base,
        data_port: net.a_base + 1,
        broadcast_port: Some(net.a_bcast),
        telemetry_url: None,
    };
    p
}

async fn wait_for<T>(rx: &mut Receiver<EventEnvelope>, secs: u64, mut want: impl FnMut(&AppEvent) -> Option<T>) -> T {
    let deadline = Instant::now() + common::secs(secs);
    loop {
        let ev = match tokio::time::timeout_at(deadline, rx.recv()).await {
            Err(_) => panic!("no matching event within {secs} s"),
            Ok(Err(RecvError::Lagged(_))) => continue,
            Ok(Err(RecvError::Closed)) => panic!("the event stream closed"),
            Ok(Ok(env)) => env.event,
        };
        if let AppEvent::ModemState { state: ModemState::Faulted, detail } = &ev {
            panic!("faulted: {detail:?}");
        }
        if let Some(t) = want(&ev) {
            return t;
        }
    }
}

async fn until_ready(rx: &mut Receiver<EventEnvelope>) {
    wait_for(rx, 15, |e| matches!(e, AppEvent::ModemState { state: ModemState::Ready, .. }).then_some(())).await
}

async fn save(h: &AppHandle, profile: StationProfile) -> String {
    match h.call(AppCommand::SaveProfile { profile }).await.unwrap() {
        CommandOk::Profile(p) => p.id,
        other => panic!("{other:?}"),
    }
}

async fn select(h: &AppHandle, rx: &mut Receiver<EventEnvelope>, id: &str) {
    h.call(AppCommand::SelectProfile { id: Some(id.to_string()) }).await.unwrap();
    until_ready(rx).await;
}

/// An app on side A of `net`, Ready.
async fn ready(root: &Path, net: &FakeNet) -> (AppHandle, Receiver<EventEnvelope>, String) {
    let h = spawn_app(Store::open_in_memory().unwrap(), opts(root));
    let id = save(&h, existing(net)).await;
    let mut rx = h.subscribe();
    select(&h, &mut rx, &id).await;
    (h, rx, id)
}

/// Put `payload` on the air from side B. The modem may still be settling its
/// listen mode, so a frame sent on another mode is sent again.
fn air(net: &FakeNet, payload: &[u8]) {
    assert!(net.air_broadcast(1, payload.to_vec()), "no session is up");
}

async fn broadcast_event(rx: &mut Receiver<EventEnvelope>, secs: u64) -> HeardBroadcast {
    wait_for(rx, secs, |e| match e {
        AppEvent::BroadcastHeard { broadcast } => Some(broadcast.clone()),
        _ => None,
    })
    .await
}

async fn activity_line(rx: &mut Receiver<EventEnvelope>, kind: &str, secs: u64) -> String {
    wait_for(rx, secs, |e| match e {
        AppEvent::Activity { entry } if entry.kind == kind => Some(entry.text.clone()),
        _ => None,
    })
    .await
}

/// No `BroadcastHeard` for `secs`: long enough for every window to close.
async fn no_more_broadcast_events(rx: &mut Receiver<EventEnvelope>, secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while let Ok(got) = tokio::time::timeout_at(deadline, rx.recv()).await {
        match got {
            Ok(env) => assert!(!matches!(env.event, AppEvent::BroadcastHeard { .. }), "{:?}", env.event),
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => panic!("the event stream closed"),
        }
    }
}

async fn listed(h: &AppHandle) -> Vec<HeardBroadcast> {
    match h.call(AppCommand::HeardBroadcasts).await.unwrap() {
        CommandOk::HeardBroadcasts { broadcasts } => broadcasts,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_general_broadcast_is_listed() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, _) = ready(dir.path(), &net).await;

    air(&net, b"ZS6PEER: net tonight 7.105");
    let first = broadcast_event(&mut rx, 5).await;
    assert_eq!((first.callsign.as_str(), first.message.as_str()), ("ZS6PEER", "net tonight 7.105"));
    assert_eq!((first.snr.clone(), first.mode.clone()), (None, None));

    let settled = broadcast_event(&mut rx, 5).await;
    assert_eq!(settled.id, first.id);
    let snr = settled.snr.clone().expect("the S/N arrives with the second event");
    assert_eq!((snr.value, snr.source.as_str(), snr.at_utc.as_str()), (7.5, "modem monitor", first.at_utc.as_str()));
    assert_eq!(settled.mode.as_deref(), Some("MFSK"), "the listen mode it was heard on");
    assert_eq!(listed(&h).await, vec![settled]);
}

#[tokio::test]
async fn the_latest_ten_are_listed_newest_first() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    for n in 0..11 {
        air(&net, format!("ZS6PEER: number {n}").as_bytes());
        broadcast_event(&mut rx, 5).await;
    }
    let got: Vec<String> = listed(&h).await.into_iter().map(|b| b.message).collect();
    let want: Vec<String> = (1..11).rev().map(|n| format!("number {n}")).collect();
    assert_eq!(got, want);
}

#[tokio::test]
async fn it_does_not_join_the_heard_list() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, b"ZS6PEER: hello all");
    broadcast_event(&mut rx, 5).await;
    assert!(activity_line(&mut rx, "broadcast", 5).await.contains("ZS6PEER"));
    match h.call(AppCommand::Heard).await.unwrap() {
        CommandOk::Heard { stations } => assert!(stations.is_empty(), "{stations:?}"),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_beacon_is_not_a_general_broadcast() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, &Beacon::new(7, "ZS6PEER", None, CAP_CHAT).unwrap().encode());
    wait_for(&mut rx, 5, |e| matches!(e, AppEvent::Heard { station } if station.callsign == "ZS6PEER").then_some(()))
        .await;
    assert_eq!(listed(&h).await, vec![]);
}

#[tokio::test]
async fn other_broadcasts_are_only_logged() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, &[0x01, 0xff, 0x00, 0x42]);
    assert!(activity_line(&mut rx, "unsupported", 5).await.contains("another application"));
    assert_eq!(listed(&h).await, vec![]);
    match h.call(AppCommand::Snapshot).await.unwrap() {
        CommandOk::Snapshot(s) => assert_eq!(s.discovery.unsupported, 1),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn no_monitor_report_leaves_snr_blank() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    net.set_mute_reports(0, true);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, b"ZS6PEER: quiet");
    broadcast_event(&mut rx, 5).await;
    no_more_broadcast_events(&mut rx, 5).await;
    let list = listed(&h).await;
    assert_eq!((list.len(), list[0].snr.clone(), list[0].mode.clone()), (1, None, None));
}

#[tokio::test]
async fn two_at_once_are_both_blank() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, b"ZS6PEER: first");
    air(&net, b"ZS1XYZ: second");
    broadcast_event(&mut rx, 5).await;
    broadcast_event(&mut rx, 5).await;
    no_more_broadcast_events(&mut rx, 6).await;
    let list = listed(&h).await;
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|b| b.snr.is_none()), "{list:?}");
}

#[tokio::test]
async fn survives_a_restart() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let app_db = dir.path().join("app.db");
    let h = spawn_app(Store::open(&app_db).unwrap(), opts(dir.path()));
    let id = save(&h, existing(&net)).await;
    let mut rx = h.subscribe();
    select(&h, &mut rx, &id).await;
    air(&net, b"ZS6PEER: remember me");
    broadcast_event(&mut rx, 5).await;
    let settled = broadcast_event(&mut rx, 5).await;
    h.call(AppCommand::Shutdown).await.unwrap();
    drop(h);

    // The saved selection opens its station store again.
    let h = spawn_app(Store::open(&app_db).unwrap(), opts(dir.path()));
    assert_eq!(listed(&h).await, vec![settled]);
}

#[tokio::test]
async fn without_a_station_nothing_happens() {
    let dir = tempfile::tempdir().unwrap();
    let h = spawn_app(Store::open_in_memory().unwrap(), opts(dir.path()));
    let err = h.call(AppCommand::HeardBroadcasts).await.unwrap_err();
    assert!(format!("{err:?}").contains("no station is selected"), "{err:?}");
}

#[tokio::test]
async fn each_station_has_its_own_list() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, first) = ready(dir.path(), &net).await;
    air(&net, b"ZS6PEER: for the first station");
    broadcast_event(&mut rx, 5).await;

    // The second station has a modem of its own: a fake modem refuses a new
    // client until it has noticed the old one leaving.
    let other = FakeNet::start().await;
    let second = save(&h, existing(&other)).await;
    let mut rx = h.subscribe();
    select(&h, &mut rx, &second).await;
    assert_eq!(listed(&h).await, vec![]);

    let end = Instant::now() + Duration::from_secs(10);
    while net.has_client(0) {
        assert!(Instant::now() < end, "the first modem still has the old client");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut rx = h.subscribe();
    select(&h, &mut rx, &first).await;
    assert_eq!(listed(&h).await.len(), 1);
}

// ---- signed broadcasts (signed messages, 12 Dec 2026)

use mc_core::app::encryption;
use mc_core::crypto::{keys, sign};
use mch_protocol::beacon::{classify, BroadcastSignature, Received};
use mch_protocol::signed::broadcast_message;

fn trust(root: &Path, call: &str, public: &[u8; 32]) {
    let stations = root.join("stations");
    std::fs::create_dir_all(encryption::trusted_dir(&stations)).unwrap();
    std::fs::write(encryption::trusted_file(&stations, call), public).unwrap();
}

fn kind4(private: &[u8; 32], call: &str, text: &str) -> Vec<u8> {
    BroadcastSignature::new(call, sign::sign(private, &[&broadcast_message(call, text)])).unwrap().encode()
}

async fn signed_event(rx: &mut Receiver<EventEnvelope>, secs: u64) -> (i64, sign::SignatureCheck) {
    wait_for(rx, secs, |e| match e {
        AppEvent::BroadcastSigned { id, signature } => Some((*id, signature.clone())),
        _ => None,
    })
    .await
}

#[tokio::test]
async fn a_heard_signed_broadcast_is_verified() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (private, public) = keys::generate();
    trust(dir.path(), "ZS6PEER", &public);
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, b"ZS6PEER: net tonight 7.105");
    let text = broadcast_event(&mut rx, 5).await;
    assert_eq!(text.signature, None, "unsigned until its signature comes");
    air(&net, &kind4(&private, "ZS6PEER", "net tonight 7.105"));
    let want = sign::SignatureCheck::Verified { fingerprint: keys::fingerprint(&public) };
    assert_eq!(signed_event(&mut rx, 10).await, (text.id, want.clone()));
    let row = listed(&h).await.into_iter().find(|b| b.id == text.id).unwrap();
    assert_eq!(row.signature, Some(want));
}

#[tokio::test]
async fn no_key_and_a_signature_by_another_key() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (private, _) = keys::generate();
    let (h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, b"ZS6PEER: one");
    let one = broadcast_event(&mut rx, 5).await;
    air(&net, &kind4(&private, "ZS6PEER", "one"));
    assert_eq!(signed_event(&mut rx, 10).await, (one.id, sign::SignatureCheck::NoKey));
    let (_, someone_else) = keys::generate();
    trust(dir.path(), "ZS6PEER", &someone_else);
    air(&net, b"ZS6PEER: two");
    let two = loop {
        let b = broadcast_event(&mut rx, 5).await;
        if b.message == "two" {
            break b;
        }
    };
    // A signature by another key marks no message (audit 2 M5: junk naming
    // a station must not make its genuine message look forged); it is logged.
    air(&net, &kind4(&private, "ZS6PEER", "two"));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let rows = listed(&h).await;
    assert_eq!(rows.iter().find(|b| b.id == two.id).unwrap().signature, None);
    assert_eq!(rows.iter().find(|b| b.id == one.id).unwrap().signature, Some(sign::SignatureCheck::NoKey));
    let CommandOk::Activity { entries } = h.call(AppCommand::Activity).await.unwrap() else { panic!() };
    assert!(
        entries
            .iter()
            .any(|e| e.text.contains("broadcast signature naming \"ZS6PEER\" matches none of its recent broadcasts")),
        "{entries:?}"
    );
}

#[tokio::test]
async fn signed_broadcast_with_accents_and_padding_verifies() {
    let net = FakeNet::start().await;
    net.set_listen_mode(1, mercury_adapter::kiss::BROADCAST_MODE);
    let dir = tempfile::tempdir().unwrap();
    let (private, public) = keys::generate();
    trust(dir.path(), "ZS6PEER", &public);
    let (_h, mut rx, _) = ready(dir.path(), &net).await;
    air(&net, "ZS6PEER: 73 de José\r\n\0".as_bytes());
    let text = broadcast_event(&mut rx, 5).await;
    assert_eq!(text.message, "73 de José");
    air(&net, &kind4(&private, "ZS6PEER", "73 de José"));
    let want = sign::SignatureCheck::Verified { fingerprint: keys::fingerprint(&public) };
    assert_eq!(signed_event(&mut rx, 10).await, (text.id, want));
}

/// The app's own station key, made in its data folder.
fn own_key(root: &Path, id: &str) -> [u8; 32] {
    let (private, public) = keys::generate();
    encryption::write_private_key(&encryption::private_key_file(&root.join("stations"), id), &private).unwrap();
    public
}

/// What station `from` put on the air, decoded: text broadcasts as text,
/// MCB/1 kind 4 as a signature.
fn sent(net: &FakeNet, from: usize) -> Vec<Result<String, BroadcastSignature>> {
    net.broadcast_log()
        .into_iter()
        .filter(|(f, _)| *f == from)
        .filter_map(|(_, p)| match classify(&p) {
            Received::Signature(s) => Some(Err(s)),
            Received::Foreign => String::from_utf8(p).ok().map(Ok),
            _ => None,
        })
        .collect()
}

async fn message_transmitted(rx: &mut Receiver<EventEnvelope>) {
    wait_for(rx, 20, |e| {
        matches!(
            e,
            AppEvent::Broadcast {
                kind: mc_core::app::BroadcastKind::Message,
                outcome: mc_core::app::BroadcastOutcome::Transmitted
            }
        )
        .then_some(())
    })
    .await
}

#[tokio::test]
async fn a_signed_broadcast_sends_text_then_signature() {
    let net = FakeNet::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, id) = ready(dir.path(), &net).await;
    let public = own_key(dir.path(), &id);
    h.call(AppCommand::SetSigningOn { on: true }).await.unwrap();
    h.call(AppCommand::SendBroadcastMessage { text: "QRV 40m".into() }).await.unwrap();
    message_transmitted(&mut rx).await;
    wait_for(&mut rx, 20, |e| {
        matches!(
            e,
            AppEvent::Broadcast {
                kind: mc_core::app::BroadcastKind::Signature,
                outcome: mc_core::app::BroadcastOutcome::Transmitted
            }
        )
        .then_some(())
    })
    .await;
    let got = sent(&net, 0);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0].as_ref().unwrap(), "ZS6ABC: QRV 40m");
    let s = got[1].as_ref().unwrap_err();
    assert_eq!(s.callsign, "ZS6ABC");
    assert!(sign::verify(&public, &[&broadcast_message("ZS6ABC", "QRV 40m")], &s.signature));
}

#[tokio::test]
async fn unsigned_when_the_switch_is_off() {
    let net = FakeNet::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, id) = ready(dir.path(), &net).await;
    own_key(dir.path(), &id);
    h.call(AppCommand::SendBroadcastMessage { text: "QRV 40m".into() }).await.unwrap();
    message_transmitted(&mut rx).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(sent(&net, 0), vec![Ok("ZS6ABC: QRV 40m".to_string())]);
}

#[tokio::test]
async fn signature_frame_waits_for_the_text_to_be_transmitted() {
    let net = FakeNet::start().await;
    let dir = tempfile::tempdir().unwrap();
    let (h, mut rx, id) = ready(dir.path(), &net).await;
    own_key(dir.path(), &id);
    h.call(AppCommand::SetSigningOn { on: true }).await.unwrap();
    h.call(AppCommand::SendBroadcastMessage { text: "QRV".into() }).await.unwrap();
    // Every broadcast event in order: the signature is submitted only after
    // the text's Transmitted.
    let mut order = Vec::new();
    while order.last() != Some(&("signature", "transmitted")) {
        let e = wait_for(&mut rx, 20, |e| match e {
            AppEvent::Broadcast { kind, outcome } => Some((*kind, outcome.clone())),
            _ => None,
        })
        .await;
        let k = match e.0 {
            mc_core::app::BroadcastKind::Message => "message",
            mc_core::app::BroadcastKind::Signature => "signature",
            _ => "other",
        };
        let o = match e.1 {
            mc_core::app::BroadcastOutcome::Submitted => "submitted",
            mc_core::app::BroadcastOutcome::Transmitted => "transmitted",
            _ => "other",
        };
        order.push((k, o));
    }
    assert_eq!(
        order,
        [
            ("message", "submitted"),
            ("message", "transmitted"),
            ("signature", "submitted"),
            ("signature", "transmitted")
        ]
    );
}
