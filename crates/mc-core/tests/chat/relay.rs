//! Relay (relay/1) in the app, over every supported modem: a message to go
//! through the linked station, one carried for it, the operator's answers,
//! the settings, and what is refused.
use super::*;
use mc_core::app::RelayItem;
use mc_core::session::relay::{RelayPolicy, RelayWho};
use mercury_adapter::ModemDriver;
use modems::target;

const US: &str = "ZS6ABC";
const FAR: &str = "ZS5FAR";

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
        (modems::linked(driver).await, None)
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
    // Both logbooks name the modem of the contact, for the export.
    for app in [&p.alice, &p.bob] {
        let CommandOk::Qsos { qsos } = app.h.call(AppCommand::Qsos { limit: 5 }).await.unwrap() else { panic!() };
        assert_eq!(qsos[0].modem.as_deref(), Some(driver.adapter().name()));
    }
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
async fn relay_works_over_aether() {
    over(ModemDriver::Aether).await;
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
