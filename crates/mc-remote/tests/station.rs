//! The station service end to end: a real app behind it, on the fake Mercury
//! or a scripted modem of each other kind, and devices over real sockets.

#[path = "../../mc-core/tests/common/mod.rs"]
mod common;
#[path = "../../mc-core/tests/common/modems.rs"]
mod modems;

use mc_core::app::files::{TransferState, TransferView};
use mc_core::app::{
    spawn_app, AppCommand, AppHandle, AppOptions, AppSnapshot, ChannelState, CommandOk, ModemState, NetAction,
    NetTraffic, RigConfig, RigLinkView, RigPttView, WaitKind, WaitTiming,
};
use mc_core::files::PhotoSize;
use mc_core::profile::{ModemTarget, StationProfile};
use mc_remote::client::{new_id, pair, CallError, Client, ClientEvent, ConnectError, KnownStation};
use mc_remote::host::{Host, HostError, Settings};
use mc_remote::keys::{device_tls, Identity};
use mc_remote::pairing::Code;
use mc_remote::policy::Role;
use mc_remote::server::{Station, StationOptions, Timing};
use mc_remote::viewer::{Link, Trouble, Viewer, ViewerError, ViewerView};
use mc_remote::wire::{self, Down, Fetch, Frame, FrameReader, Goodbye, Up};
use mc_storage::Store;
use mercury_adapter::fake::FakeNet;
use mercury_adapter::fake_rig::FakeRigctld;
use mercury_adapter::fake_ws::FakeWs;
use mercury_adapter::ModemDriver;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep, Instant};

const US: &str = "ZS6ABC";
const PEER: &str = "SIM1";
const APP: &str = "0.6.0-test";

/// The rules' waits, short enough to test and stretched on a slow runner.
fn timing() -> Timing {
    let ms = |n| common::secs(1) * n / 1000;
    Timing { beat: ms(400), tune: ms(1000), gone: ms(3000), unattended: ms(5000), late: ms(2000), watch: ms(2000) }
}

fn options(root: &Path) -> AppOptions {
    AppOptions {
        sim_root: Some(root.to_path_buf()),
        stations_root: Some(root.join("stations")),
        wait_timing: Some(WaitTiming {
            settle: Duration::from_millis(300),
            beacon_clear: Duration::from_secs(60),
            limit: Duration::from_secs(60),
            ignore_for: Duration::from_secs(2),
        }),
        ..AppOptions::default()
    }
}

/// An app on `modem`, listening.
async fn app(root: &Path, call: &str, modem: ModemTarget) -> AppHandle {
    let h = spawn_app(Store::open_in_memory().unwrap(), options(root));
    let mut profile = StationProfile::new_existing(call);
    profile.modem = modem;
    let id = match h.call(AppCommand::SaveProfile { profile }).await.unwrap() {
        CommandOk::Profile(p) => p.id,
        other => panic!("{other:?}"),
    };
    h.call(AppCommand::SelectProfile { id: Some(id) }).await.unwrap();
    wait(&h, 15, "Listening", |s| s.modem == ModemState::Listening).await;
    h
}

async fn snapshot(h: &AppHandle) -> AppSnapshot {
    match h.call(AppCommand::Snapshot).await.unwrap() {
        CommandOk::Snapshot(s) => s,
        other => panic!("{other:?}"),
    }
}

async fn wait(h: &AppHandle, secs: u64, what: &str, pred: impl Fn(&AppSnapshot) -> bool) -> AppSnapshot {
    let end = Instant::now() + common::secs(secs);
    loop {
        let s = snapshot(h).await;
        if pred(&s) {
            return s;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}: {:?} {:?}", s.modem, s.tx_wait);
        sleep(Duration::from_millis(25)).await;
    }
}

/// A station service in front of an app on side A of a fake Mercury pair.
struct Bench {
    station: Station,
    app: AppHandle,
    net: Arc<FakeNet>,
    dir: tempfile::TempDir,
}

async fn serve(app: &AppHandle, dir: &Path) -> Station {
    serve_as(app, dir, false).await
}

async fn serve_as(app: &AppHandle, dir: &Path, needs_operator: bool) -> Station {
    Station::start(StationOptions {
        app: app.clone(),
        dir: dir.join("remote"),
        listen: "127.0.0.1:0".parse().unwrap(),
        allow_internet: false,
        app_version: APP.into(),
        started_utc: "2026-12-26T12:00:00Z".into(),
        needs_operator,
        timing: timing(),
    })
    .await
    .unwrap()
}

async fn bench() -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let net = FakeNet::start().await;
    let mut modem = modems::target(ModemDriver::Mercury, net.a_base);
    if let ModemTarget::Existing { broadcast_port, .. } = &mut modem {
        *broadcast_port = Some(net.a_bcast);
    }
    let app = app(dir.path(), US, modem).await;
    let station = serve(&app, dir.path()).await;
    Bench { station, app, net, dir }
}

struct Paired {
    key: Identity,
    known: KnownStation,
}

/// Pair a new device; the operator says yes.
async fn paired(station: &Station, name: &str, role: Role) -> Paired {
    let key = Identity::generate().unwrap();
    let code = station.open_pairing(role, vec!["127.0.0.1".into()]);
    let mut view = station.view();
    let operator = async {
        let id = view.wait_for(|v| v.asking.is_some()).await.unwrap().asking.clone().unwrap().id;
        assert!(station.answer(&id, Some(role)));
    };
    let (r, ()) = tokio::join!(pair(&key, &code, name, APP), operator);
    let (known, got) = r.unwrap();
    assert_eq!(got, role);
    Paired { key, known }
}

impl Paired {
    async fn connect(&self) -> (Client, mpsc::Receiver<ClientEvent>) {
        Client::connect(&self.key, &self.known, APP).await.unwrap()
    }

    /// The same station by way of `line`.
    async fn connect_by(&self, line: &Line) -> (Client, mpsc::Receiver<ClientEvent>) {
        let known = KnownStation { port: line.port, ..self.known.clone() };
        Client::connect(&self.key, &known, APP).await.unwrap()
    }

    /// Refused: why.
    async fn refused(&self) -> ConnectError {
        match Client::connect(&self.key, &self.known, APP).await {
            Err(e) => e,
            Ok((c, _)) => panic!("let in: {:?}", c.welcome),
        }
    }
}

/// A network between a device and the station that can stop carrying anything
/// without closing the connection, as Wi-Fi out of range does.
struct Line {
    port: u16,
    up: watch::Sender<bool>,
}

impl Line {
    async fn to(station: &Station) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (up, carries) = watch::channel(true);
        let to = station.addr();
        tokio::spawn(async move {
            while let Ok((a, _)) = listener.accept().await {
                let b = tokio::net::TcpStream::connect(to).await.unwrap();
                let ((ar, aw), (br, bw)) = (a.into_split(), b.into_split());
                tokio::spawn(carry(ar, bw, carries.clone()));
                tokio::spawn(carry(br, aw, carries.clone()));
            }
        });
        Line { port, up }
    }
}

async fn carry(
    mut from: tokio::net::tcp::OwnedReadHalf,
    mut to: tokio::net::tcp::OwnedWriteHalf,
    mut up: watch::Receiver<bool>,
) {
    let mut buf = [0; 4096];
    while let Ok(n) = from.read(&mut buf).await {
        if up.wait_for(|on| *on).await.is_err() || n == 0 || to.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

fn reason(r: Result<Value, CallError>) -> String {
    match r {
        Err(CallError::Refused(e)) => e["reason"].as_str().unwrap_or_else(|| panic!("{e}")).to_string(),
        other => panic!("not refused: {other:?}"),
    }
}

async fn ended(rx: &mut mpsc::Receiver<ClientEvent>) -> Option<Goodbye> {
    let end = async {
        loop {
            if let ClientEvent::Ended(why) = rx.recv().await.expect("the end") {
                return why;
            }
        }
    };
    tokio::time::timeout(common::secs(10), end).await.expect("ended in time")
}

async fn log_texts(app: &AppHandle) -> Vec<String> {
    match app.call(AppCommand::Activity).await.unwrap() {
        CommandOk::Activity { entries } => entries.into_iter().map(|e| e.text).collect(),
        other => panic!("{other:?}"),
    }
}

// ---- Pairing and keys ----

#[tokio::test(flavor = "multi_thread")]
async fn a_device_pairs_connects_and_hears_the_app() {
    let b = bench().await;
    let d = paired(&b.station, "Shack phone", Role::Operate).await;
    let (c, mut rx) = d.connect().await;
    assert_eq!((c.welcome.app.as_str(), c.welcome.role), (APP, Role::Operate));
    assert!(c.welcome.commands.contains(&"sendChat".into()) && !c.welcome.commands.contains(&"deleteProfile".into()));
    let view = b.station.view().borrow().clone();
    assert_eq!((view.devices.len(), view.connected.len(), view.pairing), (1, 1, false));

    let s = c.call(&AppCommand::Snapshot).await.unwrap();
    assert_eq!(s["type"], "snapshot", "{s}");
    let seq = s["seq"].as_u64();
    // What another window does arrives here as the app's own event.
    b.app.call(AppCommand::SetFavourite { callsign: PEER.into(), on: true }).await.unwrap();
    let event = tokio::time::timeout(common::secs(5), async {
        loop {
            match rx.recv().await {
                Some(ClientEvent::App(e)) if seq.is_none_or(|s| e["seq"].as_u64() > Some(s)) => return e,
                Some(_) => {}
                None => panic!("the connection ended"),
            }
        }
    });
    assert!(event.await.unwrap()["event"].is_object());
    assert!(c.since(0).await.unwrap().is_object());
    let log = log_texts(&b.app).await;
    assert!(log.iter().any(|t| t == "paired the device Shack phone"), "{log:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_right_code_pairs_and_only_once() {
    let b = bench().await;
    let key = Identity::generate().unwrap();
    // Nothing is showing: an unknown key does not get past the handshake.
    let code = b.station.open_pairing(Role::View, vec!["127.0.0.1".into()]);
    b.station.close_pairing();
    assert!(matches!(pair(&key, &code, "x", APP).await, Err(ConnectError::NotAccepted)));

    let code = b.station.open_pairing(Role::View, vec!["127.0.0.1".into()]);
    let mut wrong = code.clone();
    wrong.secret[0] ^= 1;
    assert!(matches!(pair(&key, &wrong, "x", APP).await, Err(ConnectError::Goodbye(Goodbye::BadCode))));
    // The key is known for a device only once it has paired.
    let known = KnownStation { hosts: code.hosts.clone(), port: code.port, key: code.station };
    let d = Paired { key, known };
    assert!(matches!(d.refused().await, ConnectError::Goodbye(Goodbye::NotAllowed)));

    // The operator says no: the code is used all the same.
    let mut view = b.station.view();
    let no = async {
        let asking = view.wait_for(|v| v.asking.is_some()).await.unwrap().asking.clone().unwrap();
        assert_eq!((asking.name.as_str(), asking.address.as_str()), ("Phone", "127.0.0.1"));
        assert!(!b.station.answer("someone else", Some(Role::Settings)));
        assert!(b.station.answer(&asking.id, None));
    };
    let (r, ()) = tokio::join!(pair(&d.key, &code, "Phone", APP), no);
    assert!(matches!(r, Err(ConnectError::Goodbye(Goodbye::NotAllowed))), "{r:?}");
    assert!(matches!(pair(&d.key, &code, "Phone", APP).await, Err(ConnectError::NotAccepted)));
    assert!(b.station.view().borrow().devices.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn another_stations_key_is_not_talked_to() {
    let b = bench().await;
    let mut d = paired(&b.station, "Phone", Role::View).await;
    let right = d.known.key;
    d.known.key = Identity::generate().unwrap().fingerprint();
    assert!(matches!(d.refused().await, ConnectError::NotAccepted));
    d.known.key = right;
    // A wrong address before the right one does no harm.
    d.known.hosts.insert(0, "station.invalid".into());
    d.connect().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_is_cut_off_and_stays_out() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    let (_c, mut rx) = d.connect().await;
    let id = b.station.view().borrow().devices[0].id.clone();

    // Another level: told, and has it when it connects again.
    assert!(b.station.set_role(&id, Role::View).unwrap());
    assert_eq!(ended(&mut rx).await, Some(Goodbye::Changed));
    let (c, mut rx) = d.connect().await;
    assert_eq!(c.welcome.role, Role::View);

    assert!(b.station.remove(&id).unwrap());
    assert_eq!(ended(&mut rx).await, Some(Goodbye::Changed));
    assert!(matches!(c.call(&AppCommand::Snapshot).await, Err(CallError::NotConnected)));
    assert!(matches!(d.refused().await, ConnectError::NotAccepted));
    assert!(!b.station.remove(&id).unwrap());

    // Also after a restart, and the station keeps its key.
    let key = d.known.key;
    let known = paired(&b.station, "Tablet", Role::Settings).await;
    assert_eq!(known.known.key, key);
    drop(b.station);
    let again = serve(&b.app, b.dir.path()).await;
    let port = again.addr().port();
    let tablet = Paired { known: KnownStation { port, ..known.known }, key: known.key };
    let (c, _rx) = tablet.connect().await;
    let list = c.devices().await.unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    let d = Paired { known: KnownStation { port, ..d.known }, key: d.key };
    assert!(matches!(d.refused().await, ConnectError::NotAccepted));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_connection_of_a_device_replaces_the_first() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::View).await;
    let (_first, mut rx) = d.connect().await;
    let (second, _rx2) = d.connect().await;
    assert_eq!(ended(&mut rx).await, Some(Goodbye::Replaced));
    second.call(&AppCommand::Snapshot).await.unwrap();
    assert_eq!(b.station.view().borrow().connected.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_access_is_kept_on_and_off() {
    let b = bench().await;
    let dir = b.dir.path().join("host");
    let port = free_port().await;
    let host = || Host::new(b.app.clone(), dir.clone(), APP.into());
    let h = host();
    let view = h.view();
    assert_eq!((view.borrow().on, view.borrow().port), (false, mc_remote::DEFAULT_PORT));
    assert!(matches!(h.pair().await, Err(HostError::Off)));
    assert!(matches!(h.set(Settings { on: true, port: 80, by_itself: false }).await, Err(HostError::BadPort)));

    // The port is taken: on, and it says so.
    let taken = tokio::net::TcpListener::bind(("0.0.0.0", port)).await.unwrap();
    h.set(Settings { on: true, port, by_itself: false }).await.unwrap();
    assert!(view.borrow().error.as_ref().unwrap().contains(&port.to_string()), "{:?}", view.borrow().error);
    drop(taken);
    // The same choice again tries again.
    h.set(Settings { on: true, port, by_itself: false }).await.unwrap();
    assert_eq!(view.borrow().error, None);

    // A device pairs with the code as text, and the code is gone.
    h.pair().await.unwrap();
    let code = view.borrow().code.clone().unwrap();
    let mut code = Code::parse(&code.text.to_lowercase()).unwrap();
    code.hosts.insert(0, "127.0.0.1".into());
    let key = Identity::generate().unwrap();
    let mut asked = h.view();
    let yes = async {
        let v = asked.wait_for(|v| v.station.asking.is_some()).await.unwrap().clone();
        assert_eq!(v.code, None);
        assert!(h.answer(&v.station.asking.unwrap().id, Some(Role::View)).await);
    };
    let (r, ()) = tokio::join!(pair(&key, &code, "Phone", APP), yes);
    let d = Paired { key, known: r.unwrap().0 };
    let (_c, mut rx) = d.connect().await;

    h.set(Settings { on: false, port, by_itself: false }).await.unwrap();
    ended(&mut rx).await;
    assert!(matches!(d.refused().await, ConnectError::Unreachable));
    h.set(Settings { on: true, port, by_itself: false }).await.unwrap();
    assert_eq!(view.borrow().error, None);
    drop(h);
    port_is_free(port).await;

    // After a restart it is on again, and knows its device.
    let h = host();
    h.resume().await;
    assert_eq!(h.view().borrow().error, None);
    d.connect().await;
    let json = serde_json::to_value(h.view().borrow().clone()).unwrap();
    assert_eq!(
        (&json["on"], &json["devices"][0]["name"], &json["devices"][0]["role"]),
        (&json!(true), &json!("Phone"), &json!("view"))
    );
}

/// The port is let go before the next service asks for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_setting_never_finds_its_own_port_taken() {
    let b = bench().await;
    let port = free_port().await;
    let h = Host::new(b.app.clone(), b.dir.path().join("host"), APP.into());
    let view = h.view();
    for n in 0..100 {
        h.set(Settings { on: true, port, by_itself: n % 2 == 0 }).await.unwrap();
        assert_eq!(view.borrow().error, None, "change {n}");
    }
}

async fn sees(v: &Viewer, what: &str, pred: impl Fn(&ViewerView) -> bool) -> ViewerView {
    let mut view = v.view();
    let r = tokio::time::timeout(common::secs(20), view.wait_for(pred)).await;
    match r {
        Ok(v) => v.unwrap().clone(),
        Err(_) => panic!("timed out waiting for {what}: {:?}", v.view().borrow().link),
    }
}

/// The device side as the app runs it: pairs, shows the station, comes back
/// by itself after a restart of either side, and lets go.
#[tokio::test(flavor = "multi_thread")]
async fn a_station_stays_on_the_screen() {
    let b = bench().await;
    let port = b.station.addr().port();
    let screen = tempfile::tempdir().unwrap();
    let start = || Viewer::new(screen.path().into(), APP.into());
    let v = start();
    assert!(!v.is_on());
    assert!(matches!(v.pair("QUATSCH", "x").await, Err(ViewerError::Pairing(Trouble::NotACode))));

    // An address of another network first: it is not waited for.
    let hosts = vec!["192.0.2.1".into(), "127.0.0.1".into()];
    let code = b.station.open_pairing(Role::Operate, hosts.clone()).text();
    let mut asking = b.station.view();
    let operator = async {
        let id = asking.wait_for(|v| v.asking.is_some()).await.unwrap().asking.clone().unwrap().id;
        b.station.answer(&id, Some(Role::Operate));
    };
    let (id, ()) = tokio::join!(v.pair(&code, "Laptop"), operator);
    let id = id.unwrap();
    // On the list, not yet on the screen.
    assert!(!v.is_on() && matches!(v.client(), Err(CallError::NotConnected)));

    let up = |v: &ViewerView| matches!(v.link, Some(Link::Up { role: Role::Operate, .. }));
    v.show(Some(&id)).unwrap();
    let view = sees(&v, "a connection", up).await;
    assert_eq!((view.stations[0].name.as_str(), &view.stations[0].hosts), (US, &hosts));
    let mut events = v.events();
    b.app.call(AppCommand::SetReceiveOnly { on: true }).await.unwrap();
    let heard = async {
        while !matches!(events.recv().await, Ok(ClientEvent::App(e)) if e["event"]["type"] == "receiveOnly") {}
    };
    tokio::time::timeout(common::secs(5), heard).await.unwrap();
    assert_eq!(v.client().unwrap().call(&AppCommand::Snapshot).await.unwrap()["receiveOnly"], true);

    // The app here is started anew: the same station is back on the screen.
    drop(v);
    let v = start();
    assert_eq!(v.view().borrow().link, Some(Link::Connecting));
    v.resume();
    sees(&v, "the same station", up).await;

    // The level changes at the station.
    let device = b.station.view().borrow().devices[0].id.clone();
    b.station.set_role(&device, Role::View).unwrap();
    sees(&v, "the new level", |v| matches!(v.link, Some(Link::Up { role: Role::View, .. }))).await;

    // The station goes and comes back at another port.
    let Bench { station, app, dir, net: _net } = b;
    drop(station);
    sees(&v, "the loss", |v| matches!(v.link, Some(Link::Down { again: true, .. }))).await;
    assert!(v.is_on() && matches!(v.client(), Err(CallError::NotConnected)));
    let station = serve(&app, dir.path()).await;
    assert_ne!(station.addr().port(), port);
    assert!(matches!(v.set_address(&id, "no address"), Err(ViewerError::BadAddress)));
    v.set_address(&id, &station.addr().to_string()).unwrap();
    let view = sees(&v, "the new address", |v| matches!(v.link, Some(Link::Up { .. }))).await;
    assert_eq!((view.stations[0].hosts[0].as_str(), view.stations[0].port), ("127.0.0.1", station.addr().port()));

    // Removed at the station: said, and it stays on the list here.
    station.remove(&device).unwrap();
    let refused = |v: &ViewerView| matches!(v.link, Some(Link::Down { why: Trouble::NotAccepted, .. }));
    sees(&v, "the refusal", refused).await;
    v.show(None).unwrap();
    assert!(!v.is_on() && v.view().borrow().link.is_none() && v.view().borrow().stations.len() == 1);
    v.forget(&id).unwrap();
    assert!(v.view().borrow().stations.is_empty() && start().view().borrow().stations.is_empty());
}

/// A service that was dropped closes its port a moment later.
async fn port_is_free(port: u16) {
    let free = async {
        while tokio::net::TcpListener::bind(("0.0.0.0", port)).await.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(common::secs(20), free).await.expect("the port is still taken");
}

async fn free_port() -> u16 {
    tokio::net::TcpListener::bind("0.0.0.0:0").await.unwrap().local_addr().unwrap().port()
}

// ---- Frames a well-behaved device never sends ----

async fn raw(d: &Paired) -> tokio_rustls::client::TlsStream<tokio::net::TcpStream> {
    let tls = tokio_rustls::TlsConnector::from(device_tls(&d.key, d.known.key).unwrap());
    let socket = tokio::net::TcpStream::connect(("127.0.0.1", d.known.port)).await.unwrap();
    tls.connect("station.invalid".try_into().unwrap(), socket).await.unwrap()
}

/// What the station says to `bytes`, until it closes.
async fn says(d: &Paired, bytes: &[u8]) -> Vec<Down> {
    let mut stream = raw(d).await;
    let _ = stream.write_all(bytes).await;
    let _ = stream.flush().await;
    let mut reader = FrameReader::new(stream);
    let mut out = Vec::new();
    let all = async {
        while let Ok(f) = reader.next::<Down>(wire::MAX_DOWN, || {}).await {
            match f {
                Frame::Message(Down::Beat { .. } | Down::Event { .. }) => {}
                Frame::Message(m) => out.push(m),
                other => panic!("{other:?}"),
            }
        }
    };
    tokio::time::timeout(common::secs(15), all).await.expect("the station closes the connection");
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn broken_frames_end_the_connection_and_nothing_else() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Settings).await;
    let bye = |r: Vec<Down>| match r.last() {
        Some(Down::Goodbye { reason }) => Some(*reason),
        _ => None,
    };
    // Before it is recognised: too long, not a first message, not ours.
    assert_eq!(says(&d, &[0xff; 64]).await, []);
    assert_eq!(bye(says(&d, &wire::message(&Up::Beat)).await), Some(Goodbye::NotAllowed));
    let hello = |protocol| wire::message(&Up::Hello { protocol, app: APP.into(), watch: false });
    assert_eq!(bye(says(&d, &hello(2)).await), Some(Goodbye::UpdateStation));
    assert_eq!(bye(says(&d, &hello(0)).await), Some(Goodbye::UpdateDevice));
    // After it: too long, unknown, and a first message again.
    for bad in [vec![0xff; 64], vec![0, 0, 0, 2, 9, 9], hello(1)] {
        assert_eq!(bye(says(&d, &[hello(1), bad].concat()).await), Some(Goodbye::Protocol));
    }
    // Not TLS at all, and a connection that says nothing.
    let mut plain = tokio::net::TcpStream::connect(b.station.addr()).await.unwrap();
    plain.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    let _silent = tokio::net::TcpStream::connect(b.station.addr()).await.unwrap();
    let (c, _rx) = d.connect().await;
    c.call(&AppCommand::Snapshot).await.unwrap();
}

// ---- What each level may do ----

#[tokio::test(flavor = "multi_thread")]
async fn a_level_is_kept_to_by_the_station() {
    let b = bench().await;
    let send = json!({"type": "sendChat", "peer": PEER, "text": "hello"});
    let view = paired(&b.station, "Viewer", Role::View).await;
    let (c, _rx) = view.connect().await;
    assert_eq!(reason(c.call_as(new_id(), send.clone()).await), "remote.notAllowed");
    assert_eq!(reason(c.call(&AppCommand::Tune { on: true }).await), "remote.notAllowed");
    assert_eq!(reason(c.prepare_file("a.txt", 1, &b"x"[..], PhotoSize::Original).await), "remote.notAllowed");
    assert_eq!(reason(c.devices().await), "remote.notAllowed");
    assert_eq!(reason(c.remove_device("00").await), "remote.notAllowed");

    let operator = paired(&b.station, "Operator", Role::Operate).await;
    let (c, _rx2) = operator.connect().await;
    assert_eq!(c.call_as(new_id(), send).await.unwrap()["type"], "message");
    assert_eq!(reason(c.call(&AppCommand::SerialPorts).await), "remote.notAllowed");

    let all = paired(&b.station, "Laptop", Role::Settings).await;
    let (c, _rx3) = all.connect().await;
    assert_eq!(reason(c.call(&AppCommand::Shutdown).await), "remote.stationOnly");
    let path = AppCommand::PrepareFile { path: "/etc/passwd".into(), photo: PhotoSize::Original };
    assert_eq!(reason(c.call(&path).await), "remote.stationOnly");
    // A command of a later version, and one with a field that is wrong.
    assert_eq!(reason(c.call_as(new_id(), json!({"type": "fly"})).await), "remote.unsupported");
    assert_eq!(reason(c.call_as(new_id(), json!({"type": "tune", "on": 7})).await), "remote.unsupported");

    // Settings that name a program, a folder or an unlisted port.
    let CommandOk::RigSettings { config, .. } = b.app.call(AppCommand::RigSettings).await.unwrap() else { panic!() };
    let mut other = config.clone();
    other.hamlib_dir = "/tmp/evil".into();
    assert_eq!(reason(c.call(&AppCommand::SetRigConfig { config: other }).await), "remote.stationOnly");
    let models = AppCommand::HamlibModels { hamlib_dir: "/tmp/evil".into() };
    assert_eq!(reason(c.call(&models).await), "remote.stationOnly");
    let CommandOk::FileSettings(mut files) = b.app.call(AppCommand::FileSettings).await.unwrap() else { panic!() };
    c.call(&AppCommand::SetFileSettings { settings: files.clone() }).await.unwrap();
    files.receive_dir = Some("/etc".into());
    assert_eq!(reason(c.call(&AppCommand::SetFileSettings { settings: files }).await), "remote.stationOnly");
    let log = log_texts(&b.app).await;
    assert!(log.iter().any(|t| t.starts_with("Laptop: ")), "{log:?}");
}

// ---- Late and repeated commands ----

#[tokio::test(flavor = "multi_thread")]
async fn a_command_is_done_once_however_often_it_comes() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    let (c, _rx) = d.connect().await;
    let send = json!({"type": "sendChat", "peer": PEER, "text": "only once"});
    let id = new_id();
    let first = c.call_as(id, send.clone()).await.unwrap();
    assert_eq!(c.call_as(id, send.clone()).await.unwrap(), first);
    drop(c);
    // Also after it has connected again: it may not know that it was done.
    let (c, _rx) = d.connect().await;
    assert_eq!(c.call_as(id, send).await.unwrap(), first);
    let history = c.call(&AppCommand::History { peer: PEER.into(), before_seq: None, limit: 50 }).await.unwrap();
    assert_eq!(history["messages"].as_array().unwrap().len(), 1, "{history}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_that_was_held_up_is_not_done() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    let line = Line::to(&b.station).await;
    let (c, _rx) = d.connect_by(&line).await;
    c.call(&AppCommand::Snapshot).await.unwrap();
    line.up.send_replace(false);
    // Longer than a command may take, shorter than a device may be silent.
    let again = async {
        sleep((timing().late + timing().gone) / 2).await;
        line.up.send_replace(true);
    };
    let cq = AppCommand::SendCq;
    let (late, stop, ()) = tokio::join!(c.call(&cq), c.call(&AppCommand::CancelWait), again);
    assert_eq!(reason(late), "remote.late");
    // Stopping is done however late it is, whatever the app answers.
    if let Err(CallError::Refused(e)) = stop {
        assert_ne!(e["reason"], "remote.late");
    }
    assert!(!b.net.log().iter().any(|l| l.contains("CQFRAME")), "{:?}", b.net.log());
}

// ---- A device that goes silent ----

/// A radio, and a modem that can tune.
async fn with_rig(b: &Bench) -> FakeRigctld {
    let rig = FakeRigctld::start().await;
    let config = RigConfig::external("127.0.0.1", rig.addr.port());
    b.app.call(AppCommand::SetRigConfig { config }).await.unwrap();
    wait(&b.app, 10, "the rig and TUNE", |s| {
        s.rig.link == RigLinkView::Up && s.rig.ptt != RigPttView::Unknown && s.tune.supported.is_some()
    })
    .await;
    rig
}

/// Pair a device with a service as a program runs it.
async fn paired_with(host: &Host) -> Paired {
    host.pair().await.unwrap();
    let mut code = Code::parse(&host.view().borrow().code.clone().unwrap().text).unwrap();
    code.hosts = vec!["127.0.0.1".into()];
    let (key, mut view) = (Identity::generate().unwrap(), host.view());
    let operator = async {
        let id = view.wait_for(|v| v.station.asking.is_some()).await.unwrap().station.asking.clone().unwrap().id;
        assert!(host.answer(&id, Some(Role::Operate)).await);
    };
    let (r, ()) = tokio::join!(pair(&key, &code, "Phone", APP), operator);
    Paired { key, known: r.unwrap().0 }
}

/// Tune, started from a device; the radio keys with the modem.
async fn tune(b: &Bench, c: &Client, rig: &FakeRigctld) {
    c.call(&AppCommand::Tune { on: true }).await.unwrap();
    wait(&b.app, 10, "Tune", |s| s.tune.active).await;
    rig.set_ptt(true);
}

#[tokio::test(flavor = "multi_thread")]
async fn tune_stops_when_its_device_goes_silent() {
    let b = bench().await;
    let rig = FakeRigctld::start().await;
    b.app.call(AppCommand::SetRigConfig { config: RigConfig::external("127.0.0.1", rig.addr.port()) }).await.unwrap();
    wait(&b.app, 10, "the rig and TUNE", |s| {
        s.rig.link == RigLinkView::Up && s.rig.ptt != RigPttView::Unknown && s.tune.supported.is_some()
    })
    .await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    let line = Line::to(&b.station).await;
    let (c, _rx) = d.connect_by(&line).await;
    tune(&b, &c, &rig).await;
    // It goes on while the device is there.
    sleep(timing().tune * 2).await;
    assert!(b.net.tuning(0).is_some(), "stopped with the device there: {:?}", log_texts(&b.app).await);
    line.up.send_replace(false);
    let began = Instant::now();
    wait(&b.app, 10, "Tune stopped", |s| !s.tune.active).await;
    assert!(b.net.tuning(0).is_none());
    assert!(began.elapsed() < timing().gone + common::secs(1), "{:?}", began.elapsed());
    rig.set_ptt(false);
    wait(&b.app, 10, "the radio's receiving", |s| s.rig.ptt == RigPttView::Off).await;

    // Taken over at the station: not the device's to lose any more.
    line.up.send_replace(true);
    let (c, _rx) = d.connect().await;
    tune(&b, &c, &rig).await;
    let level = AppCommand::SetTuneLevel { dbfs: -25.0 };
    b.station.used_here(&level);
    b.app.call(level).await.unwrap();
    drop(c);
    sleep(timing().tune * 2).await;
    assert!(b.net.tuning(0).is_some(), "stopped what the station's operator runs");
    b.app.call(AppCommand::Tune { on: false }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_tune_does_not_take_over_the_one_running() {
    let b = bench().await;
    let rig = with_rig(&b).await;
    let (first, second) =
        (paired(&b.station, "Phone", Role::Operate).await, paired(&b.station, "Laptop", Role::Operate).await);
    let (c, _rx) = first.connect().await;
    let (c2, _rx2) = second.connect().await;
    tune(&b, &c, &rig).await;
    c2.call(&AppCommand::Tune { on: true }).await.unwrap_err();
    drop(c2);
    sleep(timing().tune * 2).await;
    assert!(b.net.tuning(0).is_some(), "stopped with its own device there: {:?}", log_texts(&b.app).await);
    let (_c2, _rx2) = second.connect().await;
    drop(c);
    wait(&b.app, 10, "Tune stopped", |s| !s.tune.active).await;
}

/// The window at the station sends commands with nobody there: auto-away, and
/// what an open settings page reads. They take nothing over.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_shack_does_not_keep_a_devices_link() {
    let p = two_stations(ModemDriver::Mercury).await;
    let d = paired(&p.station, "Phone", Role::Operate).await;
    let (c, _rx) = d.connect().await;
    c.call(&AppCommand::Call { peer: PEER.into() }).await.unwrap();
    wait(&p.us, 20, "Connected", |s| s.modem == ModemState::Connected).await;
    for by_itself in [AppCommand::SetAway { on: true, auto: true }, AppCommand::CatLog] {
        p.station.used_here(&by_itself);
    }
    drop(c);
    wait(&p.us, 20, "the link ended", |s| s.modem != ModemState::Connected).await;
}

/// Switched off, or on another port: what a device started is not left behind.
#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_stops_leaves_nothing_running() {
    let b = bench().await;
    let rig = with_rig(&b).await;
    let host = Host::new(b.app.clone(), b.dir.path().join("host"), APP.into());
    let (one, two) = (free_port().await, free_port().await);
    host.set(Settings { on: true, port: one, by_itself: false }).await.unwrap();
    let d = paired_with(&host).await;
    let (c, _rx) = d.connect().await;
    tune(&b, &c, &rig).await;
    host.set(Settings { on: true, port: two, by_itself: false }).await.unwrap();
    wait(&b.app, 15, "Tune stopped after a change of port", |s| !s.tune.active).await;
    rig.set_ptt(false);
    wait(&b.app, 10, "the radio's receiving", |s| s.rig.ptt == RigPttView::Off).await;

    let d = Paired { known: KnownStation { port: two, ..d.known }, ..d };
    let (c, _rx) = d.connect().await;
    tune(&b, &c, &rig).await;
    host.set(Settings { on: false, port: two, by_itself: false }).await.unwrap();
    wait(&b.app, 5, "Tune stopped when switched off", |s| !s.tune.active).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_device_stops_its_tune() {
    let b = bench().await;
    let rig = FakeRigctld::start().await;
    let config = RigConfig::external("127.0.0.1", rig.addr.port());
    b.app.call(AppCommand::SetRigConfig { config }).await.unwrap();
    wait(&b.app, 10, "the rig and TUNE", |s| {
        s.rig.link == RigLinkView::Up && s.rig.ptt != RigPttView::Unknown && s.tune.supported.is_some()
    })
    .await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    let (c, _rx) = d.connect().await;
    tune(&b, &c, &rig).await;
    let id = b.station.view().borrow().devices[0].id.clone();
    b.station.remove(&id).unwrap();
    wait(&b.app, 10, "Tune stopped", |s| !s.tune.active).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_waiting_cq_is_dropped_when_its_device_goes_silent() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    b.net.send_control(0, "BUSY ON");
    wait(&b.app, 5, "busy", |s| matches!(s.beacon.channel, ChannelState::Busy { .. })).await;
    let line = Line::to(&b.station).await;
    let (c, mut rx) = d.connect_by(&line).await;
    c.call(&AppCommand::SendCq).await.unwrap();
    sleep(timing().gone * 3 / 2).await;
    assert!(snapshot(&b.app).await.tx_wait.is_some_and(|w| w.what == WaitKind::Cq), "dropped with the device there");
    line.up.send_replace(false);
    wait(&b.app, 10, "the CQ dropped", |s| s.tx_wait.is_none()).await;
    b.net.send_control(0, "BUSY OFF");
    sleep(Duration::from_millis(800)).await;
    assert!(!b.net.log().iter().any(|l| l.contains("CQFRAME")), "{:?}", b.net.log());
    // The device finds out by itself that the station is out of reach.
    assert_eq!(ended(&mut rx).await, None);

    // One that the station's operator started stays.
    b.net.send_control(0, "BUSY ON");
    wait(&b.app, 5, "busy", |s| matches!(s.beacon.channel, ChannelState::Busy { .. })).await;
    let (c, _rx) = d.connect().await;
    c.call(&AppCommand::Snapshot).await.unwrap();
    b.app.call(AppCommand::SendCq).await.unwrap();
    drop(c);
    sleep(timing().gone * 3 / 2).await;
    assert!(snapshot(&b.app).await.tx_wait.is_some());
}

// ---- Nets ----

#[tokio::test(flavor = "multi_thread")]
async fn a_device_runs_a_net_and_fetches_its_list() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    let (c, _rx) = d.connect().await;
    let act = |action| AppCommand::NetDo { action };
    c.call(&act(NetAction::Open { name: "Sunday".into() })).await.unwrap();
    let end = Instant::now() + common::secs(15);
    let id = loop {
        let CommandOk::Nets { current, .. } = b.app.call(AppCommand::Nets).await.unwrap() else { panic!() };
        if let Some(n) = current {
            break n.id;
        }
        assert!(Instant::now() < end, "the net never opened");
        // It opens once its message was on the air.
        if !b.net.broadcast_log().is_empty() {
            b.net.send_control(0, "PTT ON");
            sleep(Duration::from_millis(100)).await;
            b.net.send_control(0, "PTT OFF");
        }
        sleep(Duration::from_millis(50)).await;
    };
    c.call(&act(NetAction::Add { call: PEER.into(), traffic: NetTraffic::None })).await.unwrap();
    c.call(&act(NetAction::Close { silently: true })).await.unwrap();
    let mut list = Vec::new();
    let f = c.fetch(Fetch::Net { id }, &mut list).await.unwrap();
    assert_eq!((f.count, f.size), (Some(1), list.len() as u64));
    assert!(String::from_utf8_lossy(&list).contains(PEER));
}

// ---- A device that only watches ----

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_watches_gets_the_news_and_nothing_else() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    let line = Line::to(&b.station).await;
    let (c, mut rx) = d.connect_by(&line).await;
    assert!(c.welcome.can_watch);
    c.watch(true).await.unwrap();
    while rx.try_recv().is_ok() {}

    // A change of the station's is no news; a session is.
    b.app.call(AppCommand::SetReceiveOnly { on: true }).await.unwrap();
    b.app.call(AppCommand::SetReceiveOnly { on: false }).await.unwrap();
    // Longer than an operator's device may be silent.
    sleep(timing().gone * 3 / 2).await;
    let got = rx.try_recv();
    assert!(got.is_err(), "{got:?}");
    assert_eq!(b.station.view().borrow().connected.len(), 1);

    // It may look and stop, and do nothing else.
    c.call(&AppCommand::Snapshot).await.unwrap();
    assert_eq!(reason(c.call(&AppCommand::SendCq).await), "remote.late");
    if let Err(CallError::Refused(e)) = c.call(&AppCommand::CancelWait).await {
        assert_ne!(e["reason"], "remote.late");
    }

    // Back: told that it missed something, and in charge at once.
    c.watch(false).await.unwrap();
    assert_eq!(rx.recv().await, Some(ClientEvent::Missed));
    c.call(&AppCommand::SetReceiveOnly { on: true }).await.unwrap();

    // Out of reach while it watches: both sides find out.
    c.watch(true).await.unwrap();
    line.up.send_replace(false);
    assert_eq!(ended(&mut rx).await, None);
    let mut view = b.station.view();
    let gone = view.wait_for(|v| v.connected.is_empty());
    tokio::time::timeout(common::secs(10), gone).await.expect("gone in time").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_device_left_running_stops_while_it_watches() {
    let b = bench().await;
    let d = paired(&b.station, "Phone", Role::Operate).await;
    b.net.send_control(0, "BUSY ON");
    wait(&b.app, 5, "busy", |s| matches!(s.beacon.channel, ChannelState::Busy { .. })).await;
    let (c, _rx) = d.connect().await;
    c.call(&AppCommand::SendCq).await.unwrap();
    assert!(snapshot(&b.app).await.tx_wait.is_some());
    c.watch(true).await.unwrap();
    wait(&b.app, 10, "the CQ dropped", |s| s.tx_wait.is_none()).await;
    c.call(&AppCommand::Snapshot).await.unwrap();
}

/// A screen in `dir` that shows `station`, and the station's id there.
async fn screen_on(station: &Station, dir: &Path) -> (Viewer, String) {
    let v = Viewer::new(dir.into(), APP.into());
    let code = station.open_pairing(Role::Operate, vec!["127.0.0.1".into()]).text();
    let mut asking = station.view();
    let operator = async {
        let id = asking.wait_for(|v| v.asking.is_some()).await.unwrap().asking.clone().unwrap().id;
        station.answer(&id, Some(Role::Operate));
    };
    let (id, ()) = tokio::join!(v.pair(&code, "Phone"), operator);
    let id = id.unwrap();
    v.show(Some(&id)).unwrap();
    sees(&v, "a connection", up).await;
    (v, id)
}

fn up(v: &ViewerView) -> bool {
    matches!(v.link, Some(Link::Up { .. }))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_screen_put_away_watches_and_comes_back() {
    let b = bench().await;
    let screen = tempfile::tempdir().unwrap();
    let (v, _) = screen_on(&b.station, screen.path()).await;
    let first = v.client().unwrap();

    assert!(v.watch(true).await);
    assert_eq!(reason(v.client().unwrap().call(&AppCommand::SendCq).await), "remote.late");
    assert!(!v.watch(false).await);
    assert!(Arc::ptr_eq(&first, &v.client().unwrap()), "the same connection");
    v.client().unwrap().call(&AppCommand::SetReceiveOnly { on: true }).await.unwrap();

    // Put away without watching: let go, and taken up again.
    drop(first);
    v.rest();
    let mut view = b.station.view();
    let gone = view.wait_for(|v| v.connected.is_empty());
    tokio::time::timeout(common::secs(10), gone).await.expect("gone in time").unwrap();
    assert!(!v.watch(false).await);
    sees(&v, "the station again", up).await;
}

// ---- Every kind of modem ----

/// A station without a window answers calls only while a device that may
/// operate is there, or was a moment ago.
async fn holds_back(driver: ModemDriver) {
    let p = two_stations(driver).await;
    let dir = p.dir.path().join("windowless");
    let port = free_port().await;
    let host = Host::new(p.us.clone(), dir, APP.into()).windowless();
    let listening = |on: bool| wait(&p.us, 15, "answering calls to change", move |s| s.listening == on);
    host.set(Settings { on: true, port, by_itself: false }).await.unwrap();
    listening(false).await;
    // Allowed to go on by itself.
    host.set(Settings { on: true, port, by_itself: true }).await.unwrap();
    listening(true).await;
    drop(host);

    let station = serve_as(&p.us, &p.dir.path().join("b"), true).await;
    listening(false).await;
    let (looks, operates) =
        (paired(&station, "Phone", Role::View).await, paired(&station, "Laptop", Role::Operate).await);
    let (_a, _rx) = looks.connect().await;
    sleep(timing().beat * 2).await;
    assert!(!snapshot(&p.us).await.listening, "a device that only looks cannot stop the station");
    let (b, _rx) = operates.connect().await;
    let s = listening(true).await;
    assert!(!s.receive_only);
    // Put away, it is no operator, however long it stays connected; nor when
    // it connects anew that way.
    b.watch(true).await.unwrap();
    listening(false).await;
    drop(b);
    let (b, _rx) = Client::connect_as(&operates.key, &operates.known, APP, true).await.unwrap();
    sleep(timing().beat * 3).await;
    assert!(!snapshot(&p.us).await.listening, "a device that only watches cannot stop the station");
    b.watch(false).await.unwrap();
    listening(true).await;
    drop(b);
    sleep(timing().unattended / 2).await;
    assert!(snapshot(&p.us).await.listening, "a short break changes nothing");
    let s = listening(false).await;
    assert!(!s.receive_only, "the station's own choice is as it was");
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_back_mercury() {
    holds_back(ModemDriver::Mercury).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_back_vara_hf() {
    holds_back(ModemDriver::VaraHf).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_back_xara() {
    holds_back(ModemDriver::Xara).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_back_aether() {
    holds_back(ModemDriver::Aether).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_back_data2g() {
    holds_back(ModemDriver::Data2g).await;
}

struct Pair {
    us: AppHandle,
    them: AppHandle,
    station: Station,
    dir: tempfile::TempDir,
    _net: Option<Arc<FakeNet>>,
}

async fn two_stations(driver: ModemDriver) -> Pair {
    let dir = tempfile::tempdir().unwrap();
    let (ports, net) = match driver {
        ModemDriver::Mercury => {
            let net = FakeNet::start().await;
            ([net.a_base, net.b_base], Some(net))
        }
        _ => (modems::linked(driver).await, None),
    };
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    let (us, them) =
        tokio::join!(app(&a, US, modems::target(driver, ports[0])), app(&b, PEER, modems::target(driver, ports[1])));
    let station = serve(&us, &a).await;
    Pair { us, them, station, dir, _net: net }
}

async fn transfer(app: &AppHandle, state: TransferState) -> TransferView {
    let end = Instant::now() + common::secs(30);
    loop {
        let CommandOk::Transfers { transfers } = app.call(AppCommand::Transfers).await.unwrap() else { panic!() };
        if let Some(t) = transfers.iter().find(|t| t.state == state) {
            return t.clone();
        }
        assert!(Instant::now() < end, "no {state:?}: {transfers:?}");
        sleep(Duration::from_millis(50)).await;
    }
}

/// From a device: a call, a chat both ways, a file each way, and then the
/// device goes and the station ends the link.
async fn over(driver: ModemDriver) {
    let p = two_stations(driver).await;
    let d = paired(&p.station, "Phone", Role::Operate).await;
    let other = paired(&p.station, "Tablet", Role::Operate).await;
    let (c, _rx) = d.connect().await;
    c.call(&AppCommand::Call { peer: PEER.into() }).await.unwrap();
    wait(&p.us, 20, "Connected", |s| s.modem == ModemState::Connected).await;
    wait(&p.them, 20, "Connected", |s| s.modem == ModemState::Connected).await;

    let send = json!({"type": "sendChat", "peer": PEER, "text": "from the garden"});
    c.call_as(new_id(), send).await.unwrap();
    p.them.call(AppCommand::SendChat { peer: US.into(), text: "good signal".into() }).await.unwrap();
    let end = Instant::now() + common::secs(20);
    loop {
        let h = c.call(&AppCommand::History { peer: PEER.into(), before_seq: None, limit: 50 }).await.unwrap();
        let h = h["messages"].as_array().unwrap().clone();
        let has = |dir: &str, state: &str| {
            h.iter().any(|m| m["direction"] == dir && (state.is_empty() || m["state"] == state))
        };
        if has("in", "") && has("out", "delivered") {
            break;
        }
        assert!(Instant::now() < end, "{driver:?}: {h:?}");
        sleep(Duration::from_millis(50)).await;
    }

    // A file from the device to the other station.
    let text = "seventy threes ".repeat(300);
    let prepared = c.prepare_file("../../notes.txt", text.len() as u64, text.as_bytes(), PhotoSize::Original).await;
    let prepared = prepared.unwrap();
    assert_eq!(prepared["name"], "notes.txt", "{prepared}");
    let prep_id = prepared["prepId"].as_str().unwrap().to_string();
    c.call(&AppCommand::SendFile { prep_id }).await.unwrap();
    let offer = transfer(&p.them, TransferState::Offered).await;
    p.them.call(AppCommand::AcceptFile { id: offer.id }).await.unwrap();
    transfer(&p.them, TransferState::Complete).await;
    transfer(&p.us, TransferState::Complete).await;

    // One from the other station, fetched to the device.
    let photo = p.dir.path().join("map.bin");
    // More than one piece over Mercury; the scripted modems report no room for
    // more once their buffer has had a few hundred bytes.
    let size = if driver == ModemDriver::Mercury { 60_000u32 } else { 2_000 };
    let bytes: Vec<u8> = (0..size).map(|i| (i / 256) as u8).collect();
    std::fs::write(&photo, &bytes).unwrap();
    let cmd = AppCommand::PrepareFile { path: photo.to_string_lossy().into_owned(), photo: PhotoSize::Original };
    let CommandOk::Prepared(prep) = p.them.call(cmd).await.unwrap() else { panic!() };
    p.them.call(AppCommand::SendFile { prep_id: prep.prep_id }).await.unwrap();
    let offer = transfer(&p.us, TransferState::Offered).await;
    c.call(&AppCommand::AcceptFile { id: offer.id.clone() }).await.unwrap();
    let end = Instant::now() + common::secs(30);
    let got = loop {
        let mut got = Vec::new();
        match c.fetch(Fetch::Received { id: offer.id.clone() }, &mut got).await {
            Ok(f) => {
                assert_eq!((f.name.as_str(), f.size), ("map.bin", bytes.len() as u64));
                break got;
            }
            Err(_) if Instant::now() < end => {}
            Err(e) => panic!("{driver:?}: {e}: {:?}", p.us.call(AppCommand::Transfers).await),
        }
        sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(got, bytes);
    let mut talk = Vec::new();
    let f = c.fetch(Fetch::Conversation { peer: PEER.into() }, &mut talk).await.unwrap();
    assert!(f.count.is_some_and(|n| n > 0) && f.size == talk.len() as u64);
    assert!(String::from_utf8_lossy(&talk).contains("from the garden"));
    let tmp = p.dir.path().join("a/remote/tmp");
    let left = std::fs::read_dir(&tmp).unwrap().count();

    // Another device that may operate keeps the link when this one goes.
    let (c2, _rx2) = other.connect().await;
    drop(c);
    sleep(timing().unattended + timing().beat * 5).await;
    assert_eq!(snapshot(&p.us).await.modem, ModemState::Connected, "{driver:?}: a device is still there");
    drop(c2);
    wait(&p.us, 20, "the link ended", |s| s.modem != ModemState::Connected).await;
    assert!(left <= 1 && std::fs::read_dir(&tmp).unwrap().count() == 0, "files left behind");
}

#[tokio::test(flavor = "multi_thread")]
async fn operates_mercury() {
    over(ModemDriver::Mercury).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn operates_vara_hf() {
    over(ModemDriver::VaraHf).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn operates_xara() {
    over(ModemDriver::Xara).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn operates_aether() {
    over(ModemDriver::Aether).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn operates_data2g() {
    over(ModemDriver::Data2g).await;
}

// ---- The radio's own spectrum ----

/// The radio sends it only while a screen shows it, and a connection that ends
/// counts as no longer showing it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_radios_own_spectrum_goes_to_a_device_that_shows_it() {
    use mc_core::app::{BandPicture, BandState, FreqControl};
    use mercury_adapter::cat::fake_icom::{power_on, Icom};
    let (port, radio, _power) = power_on(Icom::default()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let net = FakeNet::start().await;
    let mut opts = options(dir.path());
    opts.managed_listen = Some(mercury_adapter::fake_rig::listen_addr());
    let app = spawn_app(Store::open_in_memory().unwrap(), opts);
    let mut profile = StationProfile::new_existing(US);
    profile.modem = modems::target(ModemDriver::Mercury, net.a_base);
    let CommandOk::Profile(p) = app.call(AppCommand::SaveProfile { profile }).await.unwrap() else { panic!() };
    app.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
    let mut config = RigConfig { freq_control: FreqControl::CatFile, ..RigConfig::default() };
    config.cat.radio = "Icom IC-7300".into();
    config.cat.serial_port = port;
    config.cat.baud = 115_200;
    app.call(AppCommand::SetRigConfig { config }).await.unwrap();

    let station = serve(&app, dir.path()).await;
    let looks = paired(&station, "Phone", Role::View).await;
    let (c, mut rx) = looks.connect().await;
    assert!(!radio.lock().unwrap().sending, "nobody asked");
    assert!(c.band(true, Duration::ZERO).await.unwrap());
    let picture = async {
        loop {
            if let ClientEvent::Band(v) = rx.recv().await.expect("connected") {
                let p: BandPicture = serde_json::from_value(v).unwrap();
                if p.state == BandState::On && !p.points.is_empty() {
                    return p;
                }
            }
        }
    };
    let p = tokio::time::timeout(common::secs(10), picture).await.expect("a picture");
    assert_eq!((p.low_hz, p.high_hz, p.points.len()), (14_006_500, 14_206_500, 950));
    // A device that only looks changes nothing on the radio.
    assert!(c.call(&AppCommand::SetBandSpan { hz: 25_000 }).await.is_err());
    assert_eq!(radio.lock().unwrap().span_hz, 100_000);
    drop((c, rx));
    let sends = async |on: bool, what: &str| {
        let end = Instant::now() + common::secs(10);
        while radio.lock().unwrap().sending != on {
            assert!(Instant::now() < end, "{what}");
            sleep(Duration::from_millis(50)).await;
        }
    };
    sends(false, "still sent to nobody").await;

    // A phone put away does not ask for it again when its connection is renewed.
    let screen = tempfile::tempdir().unwrap();
    let (v, id) = screen_on(&station, screen.path()).await;
    assert!(v.band(true).await);
    sends(true, "not sent to the screen").await;
    assert!(v.watch(true).await);
    sends(false, "still sent to a phone put away").await;
    v.show(Some(&id)).unwrap();
    sees(&v, "the station again", up).await;
    sleep(Duration::from_millis(1000)).await;
    assert!(!radio.lock().unwrap().sending, "sent to a phone put away");
    v.watch(false).await;
    sends(true, "not sent once the operator is back").await;
}

// ---- The spectrum ----

#[tokio::test(flavor = "multi_thread")]
async fn the_spectrum_comes_small_and_only_while_it_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    let net = FakeNet::start().await;
    let page = FakeWs::start().await;
    page.set_status(Some(r#"{"type":"status","snr":9.5}"#));
    let mut modem = modems::target(ModemDriver::Mercury, net.a_base);
    if let ModemTarget::Existing { telemetry_url, .. } = &mut modem {
        *telemetry_url = Some(page.url.clone());
    }
    let app = app(dir.path(), US, modem).await;
    let station = serve(&app, dir.path()).await;
    let d = paired(&station, "Phone", Role::View).await;
    let (c, mut rx) = d.connect().await;
    // 1024 points as Mercury sends them, the loudest in the middle.
    let mut bins = 0x4D43_5259u32.to_le_bytes().to_vec();
    bins.extend_from_slice(&1024u16.to_le_bytes());
    bins.extend_from_slice(&8000u16.to_le_bytes());
    (0..1024).for_each(|i| bins.extend_from_slice(&(if i == 512 { -20.0f32 } else { -100.0 }).to_le_bytes()));
    let sending = tokio::spawn(async move {
        loop {
            page.send_binary(bins.clone());
            sleep(Duration::from_millis(20)).await;
        }
    });
    let feed = app.spectrum();
    tokio::time::timeout(common::secs(10), feed.clone().wait_for(Option::is_some)).await.unwrap().unwrap();

    let mut count = async |ms| {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut got = Vec::new();
        while let Ok(e) = tokio::time::timeout_at(end, rx.recv()).await {
            if let ClientEvent::Spectrum(s) = e.expect("connected") {
                got.push(s);
            }
        }
        got
    };
    assert!(count(500).await.is_empty(), "nobody asked");
    // Asked for faster than it goes: five a second at most.
    c.spectrum(true, Duration::ZERO).await.unwrap();
    let got = count(2000).await;
    assert!((1..=11).contains(&got.len()), "{}", got.len());
    let s = &got[0];
    assert_eq!((s.sample_rate, s.points.len(), s.points[256]), (8000, 512, 255));
    assert!((s.bins()[256] + 20.0).abs() < 0.5 && (s.bins()[0] + 100.0).abs() < 0.5);
    c.spectrum(false, Duration::ZERO).await.unwrap();
    count(300).await;
    assert!(count(700).await.is_empty(), "still sent when no longer shown");
    sending.abort();
}
