//! M3c Task 6 (B1): MCH/1 minor 1 capabilities. A new frame type goes on the
//! wire only when both HELLOs list its capability; an old peer never sees one.
#![cfg(feature = "sim")]

use mc_core::session::{default_capabilities, PeerMsg};
use mc_core::station::{Station, StationConfig};
use mc_core::{SessionCommand, SessionEnd, SessionEvent};
use mch_protocol::payload::*;
use mch_protocol::{encode, Decoder, FrameType, ObjectId};
use mercury_adapter::fake::FakeNet;
use mercury_adapter::{Callsign, Endpoint};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const A: &str = "ZS6AAA";
const B: &str = "ZS6BBB";

/// One side of a running session, driven by the test.
struct Side {
    cmds: mpsc::Sender<SessionCommand>,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    end: JoinHandle<SessionEnd>,
}

impl Side {
    async fn next(&mut self, what: &str, pred: impl Fn(&SessionEvent) -> bool) -> SessionEvent {
        let end = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match tokio::time::timeout_at(end, self.events.recv()).await {
                Ok(Some(e)) if pred(&e) => return e,
                Ok(Some(_)) => {}
                Ok(None) => panic!("waiting for {what}: the session ended"),
                Err(_) => panic!("no {what} within 10 s"),
            }
        }
    }

    async fn negotiated(&mut self) -> (u8, Vec<String>) {
        match self.next("Negotiated", |e| matches!(e, SessionEvent::Negotiated { .. })).await {
            SessionEvent::Negotiated { minor, caps, .. } => (minor, caps),
            _ => unreachable!(),
        }
    }

    async fn send(&self, m: PeerMsg) {
        self.cmds.send(SessionCommand::Peer(m)).await.unwrap();
    }
}

fn station(net: &FakeNet, call: &str, base: u16, dir: &Path, minor: u8, caps: &[&str]) -> Station {
    let mut cfg = StationConfig::defaults(Callsign::parse(call).unwrap(), Endpoint::base("127.0.0.1", base), dir);
    cfg.proto_minor = minor;
    cfg.capabilities = caps.iter().map(|c| c.to_string()).collect();
    let _ = net;
    Station::open(cfg).unwrap()
}

fn run(mut st: Station, info: mc_core::ConnectInfo) -> Side {
    let (cmds, mut cmd_rx) = mpsc::channel(32);
    let (ev_tx, events) = mpsc::unbounded_channel();
    let end = tokio::spawn(async move {
        let (_req_tx, mut req_rx) = mpsc::channel(4);
        st.run_session(&info, &mut cmd_rx, &mut req_rx, ev_tx).await
    });
    Side { cmds, events, end }
}

/// A calls B, which listens; both sessions run. B speaks `b_minor` with `b_caps`.
async fn pair(dir: &Path, b_minor: u8, b_caps: &[&str]) -> (Arc<FakeNet>, Side, Side) {
    pair_ping(dir, b_minor, b_caps, false).await
}

/// As `pair`; with `ping`, A's call is a ping (it lists the ping marker).
async fn pair_ping(dir: &Path, b_minor: u8, b_caps: &[&str], ping: bool) -> (Arc<FakeNet>, Side, Side) {
    let net = FakeNet::start().await;
    let defaults = default_capabilities();
    let a_caps: Vec<&str> = defaults.iter().map(String::as_str).collect();
    let mut a = station(&net, A, net.a_base, &dir.join("a"), mch_protocol::MINOR, &a_caps);
    let mut b = station(&net, B, net.b_base, &dir.join("b"), b_minor, b_caps);
    a.attach().await.unwrap();
    b.attach().await.unwrap();
    b.set_listen(true).await.unwrap();
    let callee = Callsign::parse(B).unwrap();
    let (ia, ib) = tokio::join!(a.call(&callee, Duration::from_secs(10)), b.wait_incoming(Duration::from_secs(10)));
    let mut ia = ia.unwrap();
    ia.ping = ping;
    (net, run(a, ia), run(b, ib.unwrap()))
}

/// A call that comes in just as the last link ends: the clearing out of that
/// link's late bytes leaves the new link's HELLO alone. Without it both
/// stations waited for each other until the HELLO wait ran out.
#[tokio::test(flavor = "multi_thread")]
async fn clearing_stale_data_keeps_a_new_links_hello() {
    let dir = tempfile::tempdir().unwrap();
    let net = FakeNet::start().await;
    let defaults = default_capabilities();
    let caps: Vec<&str> = defaults.iter().map(String::as_str).collect();
    let mut a = station(&net, A, net.a_base, &dir.path().join("a"), mch_protocol::MINOR, &caps);
    let mut b = station(&net, B, net.b_base, &dir.path().join("b"), mch_protocol::MINOR, &caps);
    a.attach().await.unwrap();
    b.attach().await.unwrap();
    b.set_listen(true).await.unwrap();
    // With no link up, late bytes still go.
    net.inject(0, b"late bytes".to_vec());
    assert_eq!(b.discard_stale_data(Duration::from_millis(100)).await, 10);

    let before = net.delivered();
    let ia = a.call(&Callsign::parse(B).unwrap(), Duration::from_secs(10)).await.unwrap();
    let mut a = run(a, ia);
    tokio::time::timeout(Duration::from_secs(10), async {
        while net.delivered() == before {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("A's HELLO is on its way");
    // B is still busy with the end of its last link, twice over.
    for _ in 0..2 {
        assert_eq!(b.discard_stale_data(Duration::from_millis(100)).await, 0);
    }
    let ib = b.wait_incoming(Duration::from_secs(10)).await.unwrap();
    let mut b = run(b, ib);
    a.negotiated().await;
    b.negotiated().await;
}

fn every_peer_msg(id: ObjectId) -> Vec<PeerMsg> {
    let cand = QsyCandidate { freq_hz: 7_105_000, mode: "USB".into(), passband_hz: 0, name: "40m".into() };
    vec![
        PeerMsg::QsyPropose(id, QsyPropose { candidates: vec![cand], note: None }),
        PeerMsg::QsyAnswer(id, QsyAnswer::Decline { reason: Some("busy".into()) }),
        PeerMsg::InfoRequest(id, InfoRequest { what: InfoWhat::Snr }),
        PeerMsg::InfoResponse(
            id,
            Box::new(InfoResponse {
                snr: Some(SnrReport { db: 4.5, age_s: 3, source: "telemetry".into() }),
                station: None,
                reason: None,
            }),
        ),
        // The chat extras (extras/1, minor 3).
        PeerMsg::Typing,
        PeerMsg::Reaction(id, Reaction { emoji: Some("😎".into()) }),
        PeerMsg::Away(Away { text: "Out walking the dog".into() }),
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn old_peer_never_receives_new_frames() {
    let dir = tempfile::tempdir().unwrap();
    let (net, mut a, mut b) = pair(dir.path(), 0, &["chat", "file"]).await;
    let (minor, caps) = a.negotiated().await;
    assert_eq!(minor, 0, "the peer's minor is recorded, not ours");
    // M4: the old "file" is not ours any more (file/2 is).
    assert_eq!(caps, ["chat"]);
    b.negotiated().await;

    net.set_hold_from(0, true);
    for m in every_peer_msg(ObjectId([3; 16])) {
        a.send(m).await;
        let refused = a.next("PeerSendRefused", |e| matches!(e, SessionEvent::PeerSendRefused { .. })).await;
        let SessionEvent::PeerSendRefused { reason, .. } = refused else { unreachable!() };
        assert_eq!(reason, "not supported by this station");
    }
    a.cmds.send(SessionCommand::SendChat { id: ObjectId([4; 16]), text: "still chatting".into() }).await.unwrap();
    a.next("ChatSubmitted", |e| matches!(e, SessionEvent::ChatSubmitted { .. })).await;

    // Everything A put on the wire after negotiation, decoded: no minor-1 type.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while net.held_len() == 0 {
        assert!(tokio::time::Instant::now() < deadline, "A sent nothing");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let held = net.take_held();
    let bytes: Vec<u8> = held.iter().flat_map(|(_, b)| b.clone()).collect();
    let mut d = Decoder::new();
    d.push(&bytes);
    let mut types = Vec::new();
    while let Some(f) = d.next_frame().unwrap() {
        types.push(f.ftype as u8);
    }
    assert!(
        types.iter().all(|t| !(0x30..=0x41).contains(t) && !(0x12..=0x14).contains(t)),
        "a new frame type reached the old peer: {types:x?}"
    );
    assert!(types.contains(&(FrameType::Chat as u8)), "{types:x?}");
    net.set_hold_from(0, false);
    net.inject(0, bytes);
    b.next("the chat on B", |e| matches!(e, SessionEvent::ChatReceived { .. })).await;
    assert!(!b.end.is_finished(), "the old peer's session is still up");
}

#[tokio::test(flavor = "multi_thread")]
async fn negotiated_caps_are_the_intersection() {
    let dir = tempfile::tempdir().unwrap();
    let (_net, mut a, mut b) = pair(dir.path(), 1, &["chat", "file", "info/1", "future/9"]).await;
    let (minor, caps) = a.negotiated().await;
    assert_eq!((minor, caps), (1, vec!["chat".to_string(), "info/1".into()]));
    let (_, caps) = b.negotiated().await;
    assert_eq!(caps, ["chat", "info/1"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn new_peer_exchanges_qsy_and_info() {
    let dir = tempfile::tempdir().unwrap();
    let defaults = default_capabilities();
    let caps: Vec<&str> = defaults.iter().map(String::as_str).collect();
    let (_net, mut a, mut b) = pair(dir.path(), mch_protocol::MINOR, &caps).await;
    a.negotiated().await;
    b.negotiated().await;
    for (n, m) in every_peer_msg(ObjectId([9; 16])).into_iter().enumerate() {
        let (from, to) = if n % 2 == 0 { (&a, &mut b) } else { (&b, &mut a) };
        from.send(m.clone()).await;
        let got = to.next("the peer message", |e| matches!(e, SessionEvent::Peer(_))).await;
        assert_eq!(got, SessionEvent::Peer(m));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn unnegotiated_frame_ends_session() {
    let dir = tempfile::tempdir().unwrap();
    let (net, mut a, mut b) = pair(dir.path(), 0, &["chat", "file"]).await;
    a.negotiated().await;
    b.negotiated().await;
    let cand = QsyCandidate { freq_hz: 7_105_000, mode: "".into(), passband_hz: 0, name: "".into() };
    let raw = QsyPropose { candidates: vec![cand], note: None }.to_frame(ObjectId([1; 16])).unwrap();
    net.inject(0, encode(&raw).unwrap());
    let end = tokio::time::timeout(Duration::from_secs(10), b.end).await.expect("B's session ended").unwrap();
    assert!(matches!(end, SessionEnd::Protocol(_)), "{end:?}");
}

/// M4 C1: a minor-1 peer (no file/2) is refused before the wire and never
/// receives 0x20..=0x26.
#[tokio::test(flavor = "multi_thread")]
async fn minor1_peer_never_receives_file_frames() {
    let dir = tempfile::tempdir().unwrap();
    let (net, mut a, mut b) = pair(dir.path(), 1, &["chat", "file", "qsy/1", "info/1"]).await;
    a.negotiated().await;
    b.negotiated().await;
    let src = dir.path().join("note.txt");
    std::fs::write(&src, b"hello over the air").unwrap();
    net.set_hold_from(0, true);
    let prepared =
        mc_core::files::prepare(&src, mc_core::files::PhotoSize::Original, &dir.path().join("tmp"), 1 << 20).unwrap();
    a.cmds.send(SessionCommand::SendFile { id: ObjectId::random(), prepared }).await.unwrap();
    let r = a
        .next("FileRejected", |e| matches!(e, SessionEvent::FileRejected { .. } | SessionEvent::FileFailed { .. }))
        .await;
    assert!(
        matches!(&r, SessionEvent::FileRejected { reason, .. } if reason == "not supported by this station"),
        "{r:?}"
    );
    a.cmds.send(SessionCommand::SendChat { id: ObjectId([5; 16]), text: "chat still goes".into() }).await.unwrap();
    a.next("ChatSubmitted", |e| matches!(e, SessionEvent::ChatSubmitted { .. })).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while net.held_len() == 0 {
        assert!(tokio::time::Instant::now() < deadline, "A sent nothing");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let bytes: Vec<u8> = net.take_held().iter().flat_map(|(_, b)| b.clone()).collect();
    let mut d = Decoder::new();
    d.push(&bytes);
    while let Some(f) = d.next_frame().unwrap() {
        assert!(!(0x20..=0x26).contains(&(f.ftype as u8)), "a file frame reached the minor-1 peer: {:?}", f.ftype);
    }
}

/// Chat extras: a peer that lists everything but extras/1 never gets TYPING,
/// and a TYPING it is sent anyway ends its session.
#[tokio::test(flavor = "multi_thread")]
async fn extras_frame_without_capability_ends_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let (net, mut a, mut b) = pair(dir.path(), 2, &["chat", "file/2", "qsy/1", "info/1"]).await;
    let (_, caps) = a.negotiated().await;
    assert!(!caps.iter().any(|c| c == mch_protocol::CAP_EXTRAS), "{caps:?}");
    b.negotiated().await;
    net.inject(0, encode(&typing_frame()).unwrap());
    let end = tokio::time::timeout(Duration::from_secs(10), b.end).await.expect("B's session ended").unwrap();
    assert!(matches!(end, SessionEnd::Protocol(_)), "{end:?}");
}

/// Chat extras: a ping is marked in the caller's HELLO; both sides learn it,
/// and the marker is never part of the negotiated set.
#[tokio::test(flavor = "multi_thread")]
async fn ping_marker_is_sent_and_reported() {
    let dir = tempfile::tempdir().unwrap();
    let defaults = default_capabilities();
    let caps: Vec<&str> = defaults.iter().map(String::as_str).collect();
    let (_net, mut a, mut b) = pair_ping(dir.path(), mch_protocol::MINOR, &caps, true).await;
    for side in [&mut a, &mut b] {
        match side.next("Negotiated", |e| matches!(e, SessionEvent::Negotiated { .. })).await {
            SessionEvent::Negotiated { ping, caps, .. } => {
                assert!(ping, "both sides know it is a ping");
                assert!(!caps.iter().any(|c| c == mch_protocol::PING_MARK), "{caps:?}");
            }
            _ => unreachable!(),
        }
    }
}

/// An ordinary call is not a ping on either side.
#[tokio::test(flavor = "multi_thread")]
async fn an_ordinary_call_is_not_a_ping() {
    let dir = tempfile::tempdir().unwrap();
    let defaults = default_capabilities();
    let caps: Vec<&str> = defaults.iter().map(String::as_str).collect();
    let (_net, mut a, mut b) = pair(dir.path(), mch_protocol::MINOR, &caps).await;
    for side in [&mut a, &mut b] {
        match side.next("Negotiated", |e| matches!(e, SessionEvent::Negotiated { .. })).await {
            SessionEvent::Negotiated { ping, .. } => assert!(!ping),
            _ => unreachable!(),
        }
    }
}

/// Only a caller may mark a ping: an answering station that lists the marker
/// ends the caller's session.
#[tokio::test(flavor = "multi_thread")]
async fn ping_marker_from_the_answerer_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (_net, a, _b) = pair(dir.path(), mch_protocol::MINOR, &["chat", "extras/1", "ping"]).await;
    let end = tokio::time::timeout(Duration::from_secs(10), a.end).await.expect("A's session ended").unwrap();
    assert!(matches!(&end, SessionEnd::Protocol(m) if m.contains("ping")), "{end:?}");
}

// ---- signed links (sign/1, minor 4)

use mc_core::app::encryption;
use mc_core::crypto::{keys, sign};
use mc_core::session::LinkSigning;
use mc_core::signing::SigningSource;
use std::sync::atomic::AtomicBool;

/// A station profile's keys under `root`: its private key, and the trusted
/// public keys of the others.
fn keys_at(root: &Path, profile: &str, private: &[u8; 32], trusted: &[(&str, [u8; 32])]) -> SigningSource {
    encryption::write_private_key(&encryption::private_key_file(root, profile), private).unwrap();
    std::fs::create_dir_all(encryption::trusted_dir(root)).unwrap();
    for (call, public) in trusted {
        std::fs::write(encryption::trusted_file(root, call), public).unwrap();
    }
    SigningSource { stations: root.to_path_buf(), profile_id: profile.into(), on: Arc::new(AtomicBool::new(false)) }
}

fn on(s: &SigningSource) -> SigningSource {
    s.on.store(true, std::sync::atomic::Ordering::SeqCst);
    s.clone()
}

/// A (signing source `sa`) calls B (`sb`, speaking `b_minor` with `b_caps`).
async fn signed_pair(
    dir: &Path,
    sa: Option<SigningSource>,
    sb: Option<SigningSource>,
    b_minor: u8,
    b_caps: &[&str],
) -> (Arc<FakeNet>, Side, Side) {
    let net = FakeNet::start().await;
    let defaults = default_capabilities();
    let a_caps: Vec<&str> = defaults.iter().map(String::as_str).collect();
    let mut cfg_a =
        StationConfig::defaults(Callsign::parse(A).unwrap(), Endpoint::base("127.0.0.1", net.a_base), &dir.join("a"));
    cfg_a.capabilities = a_caps.iter().map(|c| c.to_string()).collect();
    cfg_a.signing = sa;
    let mut cfg_b =
        StationConfig::defaults(Callsign::parse(B).unwrap(), Endpoint::base("127.0.0.1", net.b_base), &dir.join("b"));
    cfg_b.proto_minor = b_minor;
    cfg_b.capabilities = b_caps.iter().map(|c| c.to_string()).collect();
    cfg_b.signing = sb;
    let (mut a, mut b) = (Station::open(cfg_a).unwrap(), Station::open(cfg_b).unwrap());
    a.attach().await.unwrap();
    b.attach().await.unwrap();
    b.set_listen(true).await.unwrap();
    let callee = Callsign::parse(B).unwrap();
    let (ia, ib) = tokio::join!(a.call(&callee, Duration::from_secs(10)), b.wait_incoming(Duration::from_secs(10)));
    (net, run(a, ia.unwrap()), run(b, ib.unwrap()))
}

struct Keys {
    a_private: keys::PrivateKey,
    a_public: [u8; 32],
    b_private: keys::PrivateKey,
    b_public: [u8; 32],
}

fn two_keys() -> Keys {
    let (a_private, a_public) = keys::generate();
    let (b_private, b_public) = keys::generate();
    Keys { a_private, a_public, b_private, b_public }
}

fn all_caps() -> Vec<String> {
    default_capabilities()
}

async fn signed(side: &mut Side) -> sign::SignatureCheck {
    match side.next("LinkSigned", |e| matches!(e, SessionEvent::LinkSigned(_))).await {
        SessionEvent::LinkSigned(c) => c,
        _ => unreachable!(),
    }
}

/// No LinkSigned arrives while a chat crosses, and the session stays up.
async fn chat_crosses_unsigned(a: &Side, b: &mut Side) {
    a.cmds.send(SessionCommand::SendChat { id: ObjectId([6; 16]), text: "73".into() }).await.unwrap();
    let e = b
        .next("the chat or a signature", |e| {
            matches!(e, SessionEvent::ChatReceived { .. } | SessionEvent::LinkSigned(_))
        })
        .await;
    assert!(matches!(e, SessionEvent::ChatReceived { .. }), "{e:?}");
    assert!(!b.end.is_finished());
}

#[tokio::test(flavor = "multi_thread")]
async fn verified_with_the_trusted_key() {
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let sa = keys_at(&dir.path().join("ra"), "pa", &k.a_private, &[(B, k.b_public)]);
    let sb = keys_at(&dir.path().join("rb"), "pb", &k.b_private, &[(A, k.a_public)]);
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (_net, mut a, mut b) = signed_pair(dir.path(), Some(on(&sa)), Some(sb), mch_protocol::MINOR, &caps).await;
    let (_, negotiated) = a.negotiated().await;
    assert!(negotiated.iter().any(|c| c == mch_protocol::CAP_SIGN), "{negotiated:?}");
    assert_eq!(signed(&mut b).await, sign::SignatureCheck::Verified { fingerprint: keys::fingerprint(&k.a_public) });
}

#[tokio::test(flavor = "multi_thread")]
async fn link_signature_sent_when_on_and_negotiated() {
    // Both sign: each sees the other verified, once.
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let sa = keys_at(&dir.path().join("ra"), "pa", &k.a_private, &[(B, k.b_public)]);
    let sb = keys_at(&dir.path().join("rb"), "pb", &k.b_private, &[(A, k.a_public)]);
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (_net, mut a, mut b) = signed_pair(dir.path(), Some(on(&sa)), Some(on(&sb)), mch_protocol::MINOR, &caps).await;
    assert_eq!(signed(&mut a).await, sign::SignatureCheck::Verified { fingerprint: keys::fingerprint(&k.b_public) });
    assert_eq!(signed(&mut b).await, sign::SignatureCheck::Verified { fingerprint: keys::fingerprint(&k.a_public) });
    chat_crosses_unsigned(&a, &mut b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_link_signature_without_a_key() {
    // A's switch is off: nothing is signed, nothing is claimed.
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let sa = keys_at(&dir.path().join("ra"), "pa", &k.a_private, &[]);
    let sb = keys_at(&dir.path().join("rb"), "pb", &k.b_private, &[(A, k.a_public)]);
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (_net, a, mut b) = signed_pair(dir.path(), Some(sa), Some(sb), mch_protocol::MINOR, &caps).await;
    b.negotiated().await;
    chat_crosses_unsigned(&a, &mut b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_link_signature_to_a_minor3_peer() {
    // A signature sent to a peer without sign/1 would end its session.
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let sa = keys_at(&dir.path().join("ra"), "pa", &k.a_private, &[]);
    let (_net, a, mut b) =
        signed_pair(dir.path(), Some(on(&sa)), None, 3, &["chat", "file/2", "qsy/1", "info/1", "extras/1"]).await;
    let (_, caps) = b.negotiated().await;
    assert!(!caps.iter().any(|c| c == mch_protocol::CAP_SIGN), "{caps:?}");
    chat_crosses_unsigned(&a, &mut b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_key_held() {
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let sa = keys_at(&dir.path().join("ra"), "pa", &k.a_private, &[]);
    let sb = keys_at(&dir.path().join("rb"), "pb", &k.b_private, &[]);
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (_net, _a, mut b) = signed_pair(dir.path(), Some(on(&sa)), Some(sb), mch_protocol::MINOR, &caps).await;
    assert_eq!(signed(&mut b).await, sign::SignatureCheck::NoKey);
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_key_is_a_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let (_, someone_else) = keys::generate();
    let sa = keys_at(&dir.path().join("ra"), "pa", &k.a_private, &[]);
    let sb = keys_at(&dir.path().join("rb"), "pb", &k.b_private, &[(A, someone_else)]);
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (_net, a, mut b) = signed_pair(dir.path(), Some(on(&sa)), Some(sb), mch_protocol::MINOR, &caps).await;
    assert_eq!(signed(&mut b).await, sign::SignatureCheck::Mismatch);
    // The link stays up: the operator decides.
    a.cmds.send(SessionCommand::SendChat { id: ObjectId([7; 16]), text: "still here".into() }).await.unwrap();
    b.next("the chat", |e| matches!(e, SessionEvent::ChatReceived { .. })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn replayed_signature_from_another_link_is_a_mismatch() {
    // A real signature by A's key, but over another link's nonces.
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let sb = keys_at(&dir.path().join("rb"), "pb", &k.b_private, &[(A, k.a_public)]);
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (net, _a, mut b) = signed_pair(dir.path(), None, Some(sb), mch_protocol::MINOR, &caps).await;
    b.negotiated().await;
    let old = mch_protocol::signed::link_message(&ObjectId::random(), &ObjectId::random(), A, B);
    let sig = sign::sign(&k.a_private, &[&old]);
    net.inject(0, encode(&link_signature_frame(&sig)).unwrap());
    assert_eq!(signed(&mut b).await, sign::SignatureCheck::Mismatch);
}

#[tokio::test(flavor = "multi_thread")]
async fn duplicate_link_signature_ends_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let k = two_keys();
    let sa = keys_at(&dir.path().join("ra"), "pa", &k.a_private, &[]);
    let sb = keys_at(&dir.path().join("rb"), "pb", &k.b_private, &[(A, k.a_public)]);
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (net, _a, mut b) = signed_pair(dir.path(), Some(on(&sa)), Some(sb), mch_protocol::MINOR, &caps).await;
    signed(&mut b).await;
    net.inject(0, encode(&link_signature_frame(&[1; 64])).unwrap());
    let end = tokio::time::timeout(Duration::from_secs(10), b.end).await.expect("B's session ended").unwrap();
    assert!(matches!(&end, SessionEnd::Protocol(m) if m.contains("duplicate LINK_SIGNATURE")), "{end:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_size_link_signature_ends_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let caps = all_caps();
    let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
    let (net, _a, mut b) = signed_pair(dir.path(), None, None, mch_protocol::MINOR, &caps).await;
    b.negotiated().await;
    let short = mch_protocol::Frame::new(FrameType::LinkSignature, ObjectId::ZERO, vec![0; 63]);
    net.inject(0, encode(&short).unwrap());
    let end = tokio::time::timeout(Duration::from_secs(10), b.end).await.expect("B's session ended").unwrap();
    assert!(matches!(end, SessionEnd::Protocol(_)), "{end:?}");
}

#[test]
fn link_signing_debug_never_shows_the_key() {
    let (private, public) = keys::generate();
    let s = LinkSigning { key: Some(private.clone()), peer_key: Some(public) };
    let shown = format!("{s:?}");
    assert!(!shown.contains(&hex::encode(*private)), "{shown}");
    assert!(!shown.contains(&format!("{:?}", *private)), "{shown}");
    assert!(shown.contains(&keys::fingerprint(&public)), "{shown}");
}
