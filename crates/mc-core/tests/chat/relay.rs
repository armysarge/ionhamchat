//! Relay (relay/1) in the app, over every supported modem: a message to go
//! through the linked station, one carried for it, the operator's answers,
//! the settings, and what is refused.
use super::*;
use mc_core::app::RelayItem;
use mc_core::session::relay::{RelayPolicy, RelayWho};
use mercury_adapter::ModemDriver;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const US: &str = "ZS6ABC";
const FAR: &str = "ZS5FAR";

/// One side of a scripted modem: it takes what each kind of modem is sent,
/// and links the two stations.
async fn control(
    listener: tokio::net::TcpListener,
    driver: ModemDriver,
    other: mpsc::Sender<String>,
    mut rx: mpsc::Receiver<String>,
) {
    let data2g = driver == ModemDriver::Data2g;
    let gone = if data2g { "DISCONNECTED NORMAL\r" } else { "DISCONNECTED\r" };
    let (socket, _) = listener.accept().await.unwrap();
    let (read, mut write) = socket.into_split();
    let mut lines = BufReader::new(read).split(b'\r');
    loop {
        let line = tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else { return };
                write.write_all(event.as_bytes()).await.unwrap();
                continue;
            }
            line = lines.next_segment() => line,
        };
        let Ok(Some(line)) = line else { return };
        let cmd = std::str::from_utf8(&line).unwrap();
        let answer = if let Some(calls) = cmd.strip_prefix("CONNECT ") {
            let linked = format!("CONNECTED {calls} 2300\r");
            other.send(linked.clone()).await.unwrap();
            format!("OK\r{linked}BUFFER 0\r")
        } else if cmd == "DISCONNECT" {
            other.send(gone.into()).await.unwrap();
            format!("OK\r{gone}")
        } else if cmd == "ABORT" && data2g {
            "DISCONNECTED ABORT\rOK\r".into()
        } else if let Some(call) = cmd.strip_prefix("MYCALL ").filter(|_| data2g) {
            format!("OK\rREGISTERED {call}\r")
        } else {
            "OK\r".into()
        };
        write.write_all(answer.as_bytes()).await.unwrap();
    }
}

fn target(driver: ModemDriver, port: u16) -> ModemTarget {
    let host = "127.0.0.1".to_string();
    match driver {
        ModemDriver::Mercury => existing(port).modem,
        ModemDriver::Data2g => {
            ModemTarget::Data2g { host, control_port: port, kiss_port: 8100, spectrum: Default::default() }
        }
        ModemDriver::VaraHf => {
            ModemTarget::VaraHf { host, control_port: port, kiss_port: 8100, spectrum: Default::default() }
        }
        ModemDriver::Xara => {
            ModemTarget::Xara { host, control_port: port, kiss_port: 8100, spectrum: Default::default() }
        }
    }
}

struct Pair {
    alice: App,
    bob: App,
    dirs: [tempfile::TempDir; 2],
    _net: Option<std::sync::Arc<FakeNet>>,
}

/// Two apps, ZS6ABC and SIM1, on two linked modems of one kind.
async fn pair(driver: ModemDriver) -> Pair {
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let (ports, net) = if driver == ModemDriver::Mercury {
        let net = FakeNet::start().await;
        ([net.a_base, net.b_base], Some(net))
    } else {
        let ((ca, da), (cb, db)) = (bind_host_ports().await, bind_host_ports().await);
        let ports = [ca.local_addr().unwrap().port(), cb.local_addr().unwrap().port()];
        let ((ta, ra), (tb, rb)) = (mpsc::channel(8), mpsc::channel(8));
        tokio::spawn(control(ca, driver, tb, ra));
        tokio::spawn(control(cb, driver, ta, rb));
        tokio::spawn(async move {
            let ((mut a, _), (mut b, _)) = tokio::try_join!(da.accept(), db.accept()).unwrap();
            let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
        });
        (ports, None)
    };
    let mut profiles = [US, PEER].map(StationProfile::new_existing);
    for (p, port) in profiles.iter_mut().zip(ports) {
        p.modem = target(driver, port);
    }
    let [pa, pb] = profiles;
    let (a, b) = (dirs[0].path(), dirs[1].path());
    let (da, db) = (a.join("app.db"), b.join("app.db"));
    let (alice, bob) = tokio::join!(start(&da, a, Some(pa)), start(&db, b, Some(pb)));
    Pair { alice, bob, dirs, _net: net }
}

async fn items(app: &App) -> Vec<RelayItem> {
    match app.h.call(AppCommand::RelayItems).await.unwrap() {
        CommandOk::RelayItems { items } => items,
        other => panic!("{other:?}"),
    }
}

async fn via(app: &App, peer: &str, via: &str, text: &str) -> Result<ChatMessage, AppError> {
    let cmd = AppCommand::SendViaRelay { peer: peer.into(), text: text.into(), via: via.into(), hours: 24 };
    match app.h.call(cmd).await? {
        CommandOk::Message(m) => Ok(m),
        other => panic!("{other:?}"),
    }
}

/// `FAR` wrote to ZS6ABC and handed it to SIM1 earlier.
fn carried_by(pair: &Pair, text: &str) {
    let db = pair.dirs[1].path().join("stations").join(&pair.bob.id).join("station.db");
    let mut scratch = Store::open_in_memory().unwrap();
    let id = mc_core::session::relay::send_via(&mut scratch, FAR, None, US, PEER, text, 24).unwrap();
    let mut row = scratch.relay_item(FAR, &id.0).unwrap().unwrap();
    row.role = mc_storage::RelayRole::Relay;
    (row.prev, row.next) = (Some(FAR.into()), Some(US.into()));
    Store::open(&db).unwrap().relay_carry(&row).unwrap();
}

async fn over(driver: ModemDriver) {
    let mut p = pair(driver).await;
    let policy = RelayPolicy { on: true, who: RelayWho::Favourites, ask: true, max_held: 5 };
    p.bob.h.call(AppCommand::SetRelaySettings { settings: policy }).await.unwrap();
    p.bob.h.call(AppCommand::SetFavourite { callsign: US.into(), on: true }).await.unwrap();
    carried_by(&p, "from far away");
    let m = via(&p.alice, FAR, PEER, "please pass on").await.unwrap();
    assert_eq!(m.state, "relay_waiting", "{driver:?}");
    assert_eq!(m.relay.as_ref().unwrap().via.as_deref(), Some(PEER));

    connect(&mut p.alice).await;
    let last = states_of(&mut p.alice.rx, &m.id, "with_relay", 20).await;
    assert!(!last.contains(&"queued".to_string()), "{driver:?}: {last:?}");
    let got = history(&p.alice.h, FAR).await;
    let got = got.iter().find(|m| m.direction == "in").cloned();
    let got = match got {
        Some(m) => m,
        None => message(&mut p.alice.rx, None, 20).await,
    };
    assert_eq!((got.peer.as_str(), got.body.as_str()), (FAR, "from far away"), "{driver:?}");
    assert_eq!(got.relay.unwrap().via.as_deref(), Some(PEER));
    // The relay's list: one to decide on, one delivered.
    let list = items(&p.bob).await;
    assert_eq!(list.len(), 2);
    let held = list.iter().find(|i| i.origin == US).unwrap();
    assert_eq!((held.state.as_str(), held.text.as_deref()), ("review", Some("please pass on")));
    let refuse = AppCommand::DecideRelay { origin: US.into(), id: held.id.clone(), pass: false };
    p.bob.h.call(refuse.clone()).await.unwrap();
    // Told at once, on the link that is up.
    states_of(&mut p.alice.rx, &m.id, "failed", 20).await;
    assert!(matches!(p.bob.h.call(refuse).await, Err(AppError::Refused { reason: "relay.refused.gone", .. })));
    wait_for("the receipt to reach the relay", || {
        let db = p.dirs[1].path().join("stations").join(&p.bob.id).join("station.db");
        Store::open(&db).unwrap().relay_carried(9).unwrap().iter().any(|r| r.state.as_str() == "delivered")
    })
    .await;
    p.alice.h.call(AppCommand::Disconnect).await.unwrap();
    until(&mut p.alice.rx, ModemState::Listening, 20).await;
}

#[tokio::test]
async fn relay_works_over_mercury() {
    over(ModemDriver::Mercury).await;
}

#[tokio::test]
async fn relay_works_over_vara_hf() {
    over(ModemDriver::VaraHf).await;
}

#[tokio::test]
async fn relay_works_over_xara() {
    over(ModemDriver::Xara).await;
}

#[tokio::test]
async fn relay_works_over_data2g() {
    over(ModemDriver::Data2g).await;
}

#[tokio::test]
async fn what_cannot_go_through_a_relay_is_refused() {
    let mut p = pair(ModemDriver::Mercury).await;
    for (peer, by, text) in [
        (PEER, PEER, "hi"),
        (PEER, US, "hi"),
        (US, PEER, "hi"),
        (FAR, "not a call", "hi"),
        (FAR, PEER, "  "),
        (FAR, PEER, &"x".repeat(1001)),
    ] {
        assert!(matches!(via(&p.alice, peer, by, text).await, Err(AppError::Validation { .. })), "{peer} {by}");
    }
    let bad = RelayPolicy { max_held: 51, ..RelayPolicy::default() };
    assert!(p.alice.h.call(AppCommand::SetRelaySettings { settings: bad }).await.is_err());
    match p.alice.h.call(AppCommand::RelaySettings).await.unwrap() {
        CommandOk::RelaySettings { settings } => assert!(!settings.on && settings.ask, "off, and asking, by default"),
        other => panic!("{other:?}"),
    }
    // Taken back before anyone has it; then sent again directly, as any failed message.
    let m = via(&p.alice, PEER, FAR, "hello").await.unwrap();
    let cancel = AppCommand::CancelRelay { peer: PEER.into(), id: m.id.clone() };
    p.alice.h.call(cancel.clone()).await.unwrap();
    assert!(matches!(p.alice.h.call(cancel).await, Err(AppError::Refused { reason: "relay.refused.gone", .. })));
    let m = &history(&p.alice.h, PEER).await[0];
    assert_eq!((m.state.as_str(), m.relay.as_ref().unwrap().detail.as_deref()), ("failed", Some("cancelled")));
    // One still waiting goes directly once a link with the station itself is up.
    let direct = via(&p.alice, PEER, FAR, "either way").await.unwrap();
    connect(&mut p.alice).await;
    states_of(&mut p.alice.rx, &direct.id, "delivered", 20).await;
    assert!(history(&p.alice.h, PEER).await[1].relay.is_none(), "it did not go through the relay");
    assert!(matches!(
        via(&p.alice, PEER, FAR, "hi").await,
        Err(AppError::Refused { reason: "relay.refused.linked", .. })
    ));
}
