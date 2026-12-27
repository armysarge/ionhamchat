//! Link encryption by the app, for the modems with none of their own: two
//! apps on scripted VARA HF, XARA HF, Data2G and Aether HF modems, with everything that
//! crosses between them heard by the test. Nothing the operator wrote may be
//! readable there unless they chose "Send unencrypted".
#![cfg(feature = "sim")]

mod common;
#[path = "common/modems.rs"]
mod modems;

use mc_core::app::{
    encryption, spawn_app, AppCommand, AppEvent, AppHandle, AppOptions, AppSnapshot, CommandOk, EventEnvelope,
    HoldReason, LinkState, ModemState,
};
use mc_core::crypto::keys;
use mc_core::files::PhotoSize;
use mc_core::profile::StationProfile;
use mc_storage::Store;
use mercury_adapter::ModemDriver;
use modems::{linked_through, target, Meddle, Tap};
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

const A: &str = "ZS6ABC";
const B: &str = "SIM1";
const DRIVERS: [ModemDriver; 4] = [ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Data2g, ModemDriver::Aether];

struct App {
    h: AppHandle,
    rx: Receiver<EventEnvelope>,
    dir: tempfile::TempDir,
    peer: &'static str,
    /// How long anything may take, in seconds.
    patience: u64,
}

/// What a station has set up: the switch, and whose public key it trusts for
/// the other one.
#[derive(Clone, Copy)]
struct Setup {
    on: bool,
    trusts: Option<[u8; 32]>,
}

impl App {
    async fn start(call: &str, peer: &'static str, driver: ModemDriver, port: u16, key: &[u8; 32], s: Setup) -> App {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("stations");
        let db = dir.path().join("app.db");
        let opts = AppOptions { stations_root: Some(root.clone()), ..AppOptions::default() };
        let h = spawn_app(Store::open(&db).unwrap(), opts);
        let mut p = StationProfile::new_existing(call);
        p.modem = target(driver, port);
        let id = match h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() {
            CommandOk::Profile(p) => p.id,
            other => panic!("{other:?}"),
        };
        encryption::write_private_key(&encryption::private_key_file(&root, &id), key).unwrap();
        if let Some(public) = s.trusts {
            std::fs::create_dir_all(encryption::trusted_dir(&root)).unwrap();
            std::fs::write(encryption::trusted_file(&root, peer), public).unwrap();
        }
        if s.on {
            let mut store = Store::open(&db).unwrap();
            store.set_setting(&encryption::ack_setting(&id), "2026-12-26T00:00:00Z").unwrap();
            store.set_setting(&encryption::on_setting(&id), "true").unwrap();
        }
        let rx = h.subscribe();
        h.call(AppCommand::SelectProfile { id: Some(id) }).await.unwrap();
        let mut app = App { h, rx, dir, peer, patience: 20 };
        app.until(ModemState::Listening).await;
        app
    }

    async fn event<T>(&mut self, what: &str, mut want: impl FnMut(&AppEvent) -> Option<T>) -> T {
        let end = tokio::time::Instant::now() + common::secs(self.patience);
        loop {
            let e = tokio::time::timeout_at(end, self.rx.recv()).await.unwrap_or_else(|_| panic!("no {what}"));
            if let Some(t) = want(&e.unwrap().event) {
                return t;
            }
        }
    }

    async fn until(&mut self, want: ModemState) {
        self.event(&format!("{want:?}"), |e| {
            matches!(e, AppEvent::ModemState { state, .. } if *state == want).then_some(())
        })
        .await
    }

    async fn snapshot(&self) -> AppSnapshot {
        match self.h.call(AppCommand::Snapshot).await.unwrap() {
            CommandOk::Snapshot(s) => s,
            other => panic!("{other:?}"),
        }
    }

    async fn security(&self, want: LinkState) -> Option<HoldReason> {
        let end = tokio::time::Instant::now() + common::secs(self.patience);
        loop {
            let s = self.snapshot().await.session;
            if let Some(s) = s.as_ref().filter(|s| s.security == want) {
                return s.hold_reason;
            }
            assert!(tokio::time::Instant::now() < end, "wanted {want:?}, have {s:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn call(&self) {
        self.h.call(AppCommand::Call { peer: self.peer.into() }).await.unwrap();
    }

    async fn say(&self, text: &str) {
        self.h.call(AppCommand::SendChat { peer: self.peer.into(), text: text.into() }).await.unwrap();
    }

    /// The state of our message reading `text`, once it is `want`.
    async fn sent(&self, text: &str, want: &str) {
        let end = tokio::time::Instant::now() + common::secs(self.patience);
        loop {
            let ask = AppCommand::History { peer: self.peer.into(), before_seq: None, limit: 50 };
            let CommandOk::History { messages } = self.h.call(ask).await.unwrap() else { panic!() };
            let have = messages.iter().find(|m| m.body == text).map(|m| m.state.clone());
            if have.as_deref() == Some(want) {
                return;
            }
            assert!(tokio::time::Instant::now() < end, "{text:?} is {have:?}, not {want}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn gets(&mut self, text: &str) {
        self.event(text, |e| match e {
            AppEvent::MessageChanged { message } => (message.direction == "in" && message.body == text).then_some(()),
            _ => None,
        })
        .await
    }

    async fn offer(&self, name: &str, body: &[u8]) {
        let file = self.dir.path().join(name);
        std::fs::write(&file, body).unwrap();
        let path = file.to_string_lossy().into_owned();
        let ask = AppCommand::PrepareFile { path, photo: PhotoSize::Original };
        let CommandOk::Prepared(p) = self.h.call(ask).await.unwrap() else { panic!() };
        self.h.call(AppCommand::SendFile { prep_id: p.prep_id }).await.unwrap();
    }
}

fn heard(tap: &Tap, what: &str) -> bool {
    tap.lock().unwrap().windows(what.len()).any(|w| w == what.as_bytes())
}

struct Keys {
    a: keys::PrivateKey,
    a_pub: [u8; 32],
    b: keys::PrivateKey,
    b_pub: [u8; 32],
}

fn make_keys() -> Keys {
    let ((a, a_pub), (b, b_pub)) = (keys::generate(), keys::generate());
    Keys { a, a_pub, b, b_pub }
}

async fn pair(driver: ModemDriver, k: &Keys, a: Setup, b: Setup, meddle: Meddle) -> (App, App, Tap) {
    let tap = Tap::default();
    let [pa, pb] = linked_through(driver, tap.clone(), meddle).await;
    let (a, b) = tokio::join!(App::start(A, B, driver, pa, &k.a, a), App::start(B, A, driver, pb, &k.b, b));
    (a, b, tap)
}

fn both(k: &Keys) -> (Setup, Setup) {
    (Setup { on: true, trusts: Some(k.b_pub) }, Setup { on: true, trusts: Some(k.a_pub) })
}

#[tokio::test(flavor = "multi_thread")]
async fn chat_and_files_are_encrypted_on_every_modem() {
    for driver in DRIVERS {
        let k = make_keys();
        let (sa, sb) = both(&k);
        let (mut a, mut b, tap) = pair(driver, &k, sa, sb, |_| {}).await;
        assert!(a.snapshot().await.encryption.available, "{driver:?}: its keys are set up in the app");
        a.say("queued before the call").await;
        a.call().await;
        assert_eq!(a.security(LinkState::Encrypted).await, None);
        b.security(LinkState::Encrypted).await;
        b.gets("queued before the call").await;
        b.say("typed by the station that answered").await;
        a.gets("typed by the station that answered").await;
        a.sent("queued before the call", "delivered").await;
        b.sent("typed by the station that answered", "delivered").await;

        a.offer("private-name.txt", &b"private contents ".repeat(200)).await;
        let id = b
            .event("an offer", |e| match e {
                AppEvent::Transfer { transfer } => {
                    assert_eq!(transfer.original_name, "private-name.txt");
                    Some(transfer.id.clone())
                }
                _ => None,
            })
            .await;
        b.h.call(AppCommand::AcceptFile { id }).await.unwrap();
        a.event("the file's receipt", |e| match e {
            AppEvent::Transfer { transfer } => (format!("{:?}", transfer.state) == "Complete").then_some(()),
            _ => None,
        })
        .await;
        a.h.call(AppCommand::Disconnect).await.unwrap();
        a.until(ModemState::Listening).await;

        assert!(heard(&tap, "\"callsign\":\"ZS6ABC\""), "{driver:?}: the greeting names the station");
        for secret in ["queued before", "typed by", "private-name", "private contents"] {
            assert!(!heard(&tap, secret), "{driver:?}: {secret:?} went in the clear");
        }
        // HELLO, HELLO_ACK and LINK_KEY each way: no other frame can be seen.
        let seen = tap.lock().unwrap().windows(4).filter(|w| *w == b"MCH1").count();
        assert_eq!(seen, 6, "{driver:?}");
    }
}

/// One station cannot offer it: the other's messages wait, and it is told why.
#[tokio::test(flavor = "multi_thread")]
async fn a_link_one_side_cannot_encrypt_is_held_until_released() {
    let k = make_keys();
    let (sa, sb) = both(&k);
    let off = Setup { on: false, ..sb };
    let no_key = Setup { trusts: None, ..sb };
    for (driver, a_has, b_has, why) in [
        (ModemDriver::VaraHf, sa, off, HoldReason::NotOffered),
        (ModemDriver::Xara, sa, no_key, HoldReason::NotOffered),
        (ModemDriver::Data2g, Setup { trusts: None, ..sa }, sb, HoldReason::NoKey),
    ] {
        let (mut a, mut b, tap) = pair(driver, &k, a_has, b_has, |_| {}).await;
        a.say("queued secret").await;
        a.call().await;
        assert_eq!(a.security(LinkState::HeldClear).await, Some(why), "{driver:?}");
        a.say("typed secret").await;
        a.offer("held.txt", b"held").await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        for secret in ["queued secret", "typed secret", "held.txt"] {
            assert!(!heard(&tap, secret), "{driver:?}: {secret:?} went on a held link");
        }
        let session_id = a.snapshot().await.session.unwrap().session_id;
        a.h.call(AppCommand::SendUnencrypted { session_id }).await.unwrap();
        a.security(LinkState::ReleasedClear).await;
        b.gets("queued secret").await;
        b.gets("typed secret").await;
        a.until(ModemState::Connected).await;
    }
}

/// With the switch off on both sides nothing is offered and nothing changes.
#[tokio::test(flavor = "multi_thread")]
async fn off_on_both_sides_is_a_plain_link() {
    let k = make_keys();
    let (sa, sb) = both(&k);
    let (a, mut b, tap) =
        pair(ModemDriver::VaraHf, &k, Setup { on: false, ..sa }, Setup { on: false, ..sb }, |_| {}).await;
    a.call().await;
    a.security(LinkState::Plain).await;
    a.say("readable").await;
    b.gets("readable").await;
    assert!(heard(&tap, "readable") && !heard(&tap, "seal/1"));
}

async fn refused_link(driver: ModemDriver, k: &Keys, a: Setup, b: Setup, meddle: Meddle) {
    let (mut a, _b, tap) = pair(driver, k, a, b, meddle).await;
    a.say("kept back").await;
    a.call().await;
    let reason = a
        .event("a failed call", |e| match e {
            AppEvent::CallFailed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .await;
    assert!(reason.contains("keys of the two stations do not match"), "{reason}");
    a.sent("kept back", "queued").await;
    assert!(!heard(&tap, "kept back"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_key_at_either_station_ends_the_link() {
    let k = make_keys();
    let (sa, sb) = both(&k);
    let wrong = Some(keys::generate().1);
    refused_link(ModemDriver::VaraHf, &k, Setup { trusts: wrong, ..sa }, sb, |_| {}).await;
    refused_link(ModemDriver::Data2g, &k, sa, Setup { trusts: wrong, ..sb }, |_| {}).await;
}

/// The hang-up goes by the control port, so it can be seen before the reason
/// that was sent ahead of it: the operator is still told of the keys.
#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_key_is_named_when_the_hang_up_is_seen_first() {
    let k = make_keys();
    let (sa, sb) = both(&k);
    let wrong = Setup { trusts: Some(keys::generate().1), ..sb };
    refused_link(ModemDriver::VaraHf, &k, sa, wrong, |bytes| {
        if bytes.windows(6).any(|w| w == b"\"keys\"") {
            std::thread::sleep(Duration::from_millis(60));
        }
    })
    .await;
}

fn swap(bytes: &mut [u8], from: &[u8], to: &[u8]) {
    assert_eq!(from.len(), to.len());
    if let Some(at) = bytes.windows(from.len()).position(|w| w == from) {
        bytes[at..at + to.len()].copy_from_slice(to);
    }
}

/// Anything changed in the greeting is found out, though it is in the clear.
#[tokio::test(flavor = "multi_thread")]
async fn a_greeting_changed_on_the_way_ends_the_link() {
    let k = make_keys();
    let (sa, sb) = both(&k);
    refused_link(ModemDriver::Xara, &k, sa, sb, |b| swap(b, b"IonHamChat", b"IonHamChaT")).await;
    refused_link(ModemDriver::Xara, &k, sa, sb, |b| swap(b, b"file/2", b"file/9")).await;
}

/// Taking the offer out of the greeting holds the link: never silently clear.
#[tokio::test(flavor = "multi_thread")]
async fn an_offer_removed_on_the_way_holds_both_sides() {
    let k = make_keys();
    let (sa, sb) = both(&k);
    let (a, b, tap) = pair(ModemDriver::VaraHf, &k, sa, sb, |b| swap(b, b"seal/1", b"seal/0")).await;
    a.say("not sent").await;
    a.call().await;
    assert_eq!(a.security(LinkState::HeldClear).await, Some(HoldReason::NotOffered));
    assert_eq!(b.security(LinkState::HeldClear).await, Some(HoldReason::NotOffered));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!heard(&tap, "not sent"));
    a.sent("not sent", "queued").await;
}

/// Once encrypted, a frame put on the link in the clear is not taken: the
/// link ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_in_the_clear_on_an_encrypted_link_ends_it() {
    let k = make_keys();
    let (sa, sb) = both(&k);
    let inject: Meddle = |b| {
        // The first record longer than a typing notice becomes a chat frame.
        if b.len() > 200 && !b.starts_with(b"MCH1") {
            let id = mch_protocol::ObjectId([9; 16]);
            let f = mch_protocol::payload::chat_frame(id, "forged").unwrap();
            *b = mch_protocol::encode(&f).unwrap();
        }
    };
    let (mut a, mut b, _tap) = pair(ModemDriver::VaraHf, &k, sa, sb, inject).await;
    a.call().await;
    b.security(LinkState::Encrypted).await;
    a.security(LinkState::Encrypted).await;
    a.say(&"x".repeat(300)).await;
    b.until(ModemState::Listening).await;
    let ask = AppCommand::History { peer: A.into(), before_seq: None, limit: 50 };
    let CommandOk::History { messages } = b.h.call(ask).await.unwrap() else { panic!() };
    assert!(messages.iter().all(|m| m.body != "forged"), "{messages:?}");
    a.until(ModemState::Listening).await;
}

/// Two real modems of one kind on crossed virtual audio, never on the air.
/// `ION_ENCRYPT_LAB` names the modem (data2g, varaHf, xara or aether) and
/// `ION_ENCRYPT_PORTS` the two control ports; `ION_ENCRYPT_OFF` leaves the
/// switch off, to compare the times.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires two isolated hosts of one modem connected by virtual audio"]
async fn encrypted_audio_loopback() {
    let driver = match std::env::var("ION_ENCRYPT_LAB").as_deref() {
        Ok("data2g") => ModemDriver::Data2g,
        Ok("varaHf") => ModemDriver::VaraHf,
        Ok("xara") => ModemDriver::Xara,
        Ok("aether") => ModemDriver::Aether,
        other => panic!("ION_ENCRYPT_LAB must be data2g, varaHf, xara or aether, not {other:?}"),
    };
    let ports = std::env::var("ION_ENCRYPT_PORTS").unwrap_or("18300,18400".into());
    let (pa, pb) = ports.split_once(',').expect("two control ports");
    let on = std::env::var_os("ION_ENCRYPT_OFF").is_none();
    let want = if on { LinkState::Encrypted } else { LinkState::Plain };
    let k = make_keys();
    let (sa, sb) = both(&k);
    let mut a = App::start("K1ABC", "W2XYZ", driver, pa.parse().unwrap(), &k.a, Setup { on, ..sa }).await;
    let mut b = App::start("W2XYZ", "K1ABC", driver, pb.parse().unwrap(), &k.b, Setup { on, ..sb }).await;
    (a.patience, b.patience) = (240, 240);
    for reverse in [false, true] {
        let (from, to) = if reverse { (&mut b, &mut a) } else { (&mut a, &mut b) };
        let began = tokio::time::Instant::now();
        let at = |what: &str| eprintln!("{driver:?} reverse {reverse} {:6.1} s: {what}", began.elapsed().as_secs_f32());
        from.call().await;
        from.until(ModemState::Negotiating).await;
        at("the modems are linked");
        from.until(ModemState::Connected).await;
        from.security(want).await;
        to.security(want).await;
        at(if on { "encrypted at both stations" } else { "greeted in the clear" });
        let (one, two) = (format!("first, reverse {reverse}"), format!("answer, reverse {reverse}"));
        from.say(&one).await;
        to.gets(&one).await;
        from.sent(&one, "delivered").await;
        at("a message and its receipt");
        to.say(&two).await;
        from.gets(&two).await;
        to.sent(&two, "delivered").await;
        at("an answer and its receipt");
        let body: Vec<u8> = (0..40).flat_map(|_| mch_protocol::ObjectId::random().0).collect();
        from.offer(&format!("lab-{reverse}.bin"), &body).await;
        let id = to
            .event("an offer", |e| match e {
                AppEvent::Transfer { transfer } => Some(transfer.id.clone()),
                _ => None,
            })
            .await;
        to.h.call(AppCommand::AcceptFile { id: id.clone() }).await.unwrap();
        from.event("the file's receipt", |e| match e {
            AppEvent::Transfer { transfer } => {
                (transfer.id == id && format!("{:?}", transfer.state) == "Complete").then_some(())
            }
            _ => None,
        })
        .await;
        at("a file of 640 bytes and its receipt");
        from.h.call(AppCommand::Disconnect).await.unwrap();
        from.until(ModemState::Listening).await;
        to.until(ModemState::Listening).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
