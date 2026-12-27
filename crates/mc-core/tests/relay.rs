//! Relay (relay/1): three stations, two links at a time, no radio. A writes
//! to B through R; every rule about who keeps what is checked at the stores.

use mc_core::crypto::keys::{self, PrivateKey};
use mc_core::crypto::link::SealKeys;
use mc_core::files::{prepare, PhotoSize, Prepared};
use mc_core::session::relay::{self, RelayPolicy, RelaySource, RelayWho};
use mc_core::session::{
    default_capabilities, LinkSigning, LinkState, ModemSignal, Session, SessionCommand, SessionConfig, SessionEnd,
    SessionEvent,
};
use mc_core::signing::TrustedKeys;
use mc_storage::{Direction, RelayState, Store};
use mch_protocol::payload::{Hello, HelloAck};
use mch_protocol::relay::{AnswerCode, Answered, Sealed, Status, StatusCode};
use mch_protocol::{encode, Decoder, Frame, FrameType, ObjectId};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

struct Peer {
    call: &'static str,
    dir: tempfile::TempDir,
    store: Store,
    relay: RelaySource,
    caps: Vec<String>,
    key: Option<PrivateKey>,
    peer_key: Option<[u8; 32]>,
    seal: Option<SealKeys>,
    file: Option<Prepared>,
    link: LinkState,
    ping: bool,
    events: Vec<SessionEvent>,
}

fn station(call: &'static str) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("station.db")).unwrap();
    let relay = RelaySource::new(RelayPolicy::default(), TrustedKeys::new(Some(dir.path())));
    let (key, peer_key, link) = (None, None, LinkState::Plain);
    let caps = default_capabilities();
    Peer { call, dir, store, relay, caps, key, peer_key, seal: None, file: None, link, ping: false, events: vec![] }
}

/// A relay for anyone, that does not ask.
fn open_relay(call: &'static str) -> Peer {
    let p = station(call);
    p.relay.set_policy(RelayPolicy { on: true, who: RelayWho::Anyone, ask: false, max_held: 50 });
    p
}

fn trust(dir: &Path, call: &str, public: &[u8; 32]) {
    std::fs::create_dir_all(dir.join("trusted")).unwrap();
    std::fs::write(mc_core::app::encryption::trusted_file(dir, call), public).unwrap();
}

impl Peer {
    fn cfg(&self, peer: &str, outgoing: bool) -> SessionConfig {
        SessionConfig {
            local_call: self.call.into(),
            peer_call: peer.into(),
            generation: 1,
            files_dir: self.dir.path().join("files"),
            tmp_dir: self.dir.path().join("tmp"),
            max_file: 1 << 20,
            chunk: 1024,
            auto_accept_files: true,
            offer_timeout: Duration::from_secs(120),
            free_space: mc_core::station::FreeSpace::fixed(1 << 30),
            hello_timeout: Duration::from_secs(30),
            nominal_bps: 1e6,
            proto_minor: mch_protocol::MINOR,
            capabilities: self.caps.clone(),
            outgoing,
            ping: self.ping && outgoing,
            link: self.link,
            link_line_wait: Duration::from_secs(60),
            signing: LinkSigning { key: self.key.clone(), peer_key: self.peer_key },
            relay: self.relay.clone(),
            seal: self.seal.clone(),
            hold_reason: None,
        }
    }
    fn send(&mut self, to: &str, via: &str, text: &str) -> ObjectId {
        relay::send_via(&mut self.store, self.call, self.key.as_ref(), to, via, text, 24).unwrap()
    }
    fn state(&self, peer: &str, id: ObjectId) -> String {
        self.store.message(peer, &id.0).unwrap().unwrap().state
    }
    fn item(&self, origin: &str, id: ObjectId) -> mc_storage::RelayRow {
        self.store.relay_item(origin, &id.0).unwrap().unwrap()
    }
    fn restart(&mut self) {
        self.store = Store::open(&self.dir.path().join("station.db")).unwrap();
        self.store.mark_in_flight_uncertain().unwrap();
    }
}

/// A link until nothing more is said, or until `cut` bytes have crossed.
/// Queued chat goes when the link is negotiated, as the app does.
async fn link_cut(a: &mut Peer, b: &mut Peer, cut: usize) -> usize {
    let (mut a_end, a_wire) = tokio::io::duplex(1 << 16);
    let (mut b_end, b_wire) = tokio::io::duplex(1 << 16);
    let (last, mut quiet) = tokio::sync::watch::channel(0usize);
    let (mut ar, mut aw) = tokio::io::split(a_wire);
    let (mut br, mut bw) = tokio::io::split(b_wire);
    let wire = async {
        let (mut x, mut y) = ([0u8; 512], [0u8; 512]);
        let mut left = cut;
        while left > 0 {
            let (n, buf, w) = tokio::select! {
                n = ar.read(&mut x) => (n, &x, &mut bw),
                n = br.read(&mut y) => (n, &y, &mut aw),
            };
            let Ok(n @ 1..) = n else { break };
            let n = n.min(left);
            left -= n;
            if w.write_all(&buf[..n]).await.is_err() {
                break;
            }
            last.send_modify(|t| *t += n);
        }
    };
    let (ma, mut a_modem) = mpsc::channel(4);
    let (mb, mut b_modem) = mpsc::channel(4);
    let idle = async {
        while tokio::time::timeout(Duration::from_millis(40), quiet.changed()).await.is_ok() {}
        let _ = ma.send(ModemSignal::Disconnected).await;
        let _ = mb.send(ModemSignal::Disconnected).await;
        *quiet.borrow()
    };
    let (ca, cb) = (a.cfg(b.call, true), b.cfg(a.call, false));
    let one = side(a, ca, &mut a_end, &mut a_modem);
    let two = side(b, cb, &mut b_end, &mut b_modem);
    let (ends, crossed) = tokio::join!(
        async {
            let both = async { tokio::join!(one, two) };
            tokio::pin!(both);
            tokio::select! {
                ends = &mut both => ends,
                // The wire is cut: both ends lose their data stream.
                () = wire => both.await,
            }
        },
        idle
    );
    for end in [ends.0, ends.1] {
        assert!(!matches!(end, SessionEnd::Protocol(_)), "{end:?}");
    }
    crossed
}

async fn side(
    p: &mut Peer,
    cfg: SessionConfig,
    data: &mut tokio::io::DuplexStream,
    modem: &mut mpsc::Receiver<ModemSignal>,
) -> SessionEnd {
    let (cmd_tx, mut cmds) = mpsc::channel(64);
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let peer = cfg.peer_call.clone();
    let path = p.dir.path().join("station.db");
    let mut file = p.file.take();
    let feed = async {
        let mut all = vec![];
        while let Some(ev) = ev_rx.recv().await {
            if matches!(ev, SessionEvent::Negotiated { .. }) {
                for m in Store::open(&path).unwrap().queued_for(&peer).unwrap() {
                    let _ = cmd_tx.send(SessionCommand::SendChat { id: ObjectId(m.wire_id), text: m.body }).await;
                }
                if let Some(prepared) = file.take() {
                    let _ = cmd_tx.send(SessionCommand::SendFile { id: ObjectId::random(), prepared }).await;
                }
            }
            all.push(ev);
        }
        all
    };
    let session = Session::new(cfg, &mut p.store, ev_tx);
    let (end, events) = tokio::join!(session.run(data, &mut cmds, modem), feed);
    p.events = events;
    end
}

async fn link(a: &mut Peer, b: &mut Peer) -> usize {
    link_cut(a, b, usize::MAX).await
}

#[tokio::test(start_paused = true)]
async fn a_message_goes_through_a_relay_and_its_receipt_comes_back() {
    let (mut a, mut r, mut b) = (station("ZS6A"), open_relay("ZS6R"), station("ZS6B"));
    let id = a.send("ZS6B", "ZS6R", "see you at 18:00");
    assert_eq!(a.state("ZS6B", id), "relay_waiting");
    link(&mut a, &mut r).await;
    assert_eq!(a.state("ZS6B", id), "with_relay");
    assert!(a.item("ZS6A", id).sealed.is_none());
    assert!(r.store.messages("ZS6A").unwrap().is_empty(), "the relay's own chats stay out of it");
    link(&mut r, &mut b).await;
    let got = b.store.messages("ZS6A").unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].body.as_str(), got[0].relay_via.as_deref()), ("see you at 18:00", Some("ZS6R")));
    assert_eq!(got[0].relay_signature, None);
    assert!(got[0].relay_written_utc.is_some() && got[0].session_gen.is_none());
    let carried = r.item("ZS6A", id);
    assert_eq!((carried.state, carried.sealed, carried.status_due), (RelayState::Delivered, None, true));
    link(&mut r, &mut a).await;
    assert_eq!(a.state("ZS6B", id), "delivered");
    assert!(!r.item("ZS6A", id).status_due);
    // Nothing is said twice.
    link(&mut r, &mut b).await;
    assert_eq!(b.store.messages("ZS6A").unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_drop_at_any_byte_loses_and_doubles_nothing() {
    // The length of each clean link, then a cut at steps through it.
    let mut lengths = [0; 3];
    for which in 0..4 {
        let cuts: Vec<usize> = match which {
            0 => vec![usize::MAX],
            n => (0..24).map(|i| 1 + lengths[n - 1] * i / 24).collect(),
        };
        for cut in cuts {
            let (mut a, mut r, mut b) = (station("ZS6A"), open_relay("ZS6R"), station("ZS6B"));
            let id = a.send("ZS6B", "ZS6R", "once");
            for hop in 1..=3 {
                let (x, y) = match hop {
                    1 => (&mut a, &mut r),
                    2 => (&mut r, &mut b),
                    _ => (&mut r, &mut a),
                };
                if which == 0 {
                    lengths[hop - 1] = link(x, y).await;
                    continue;
                }
                if which == hop {
                    link_cut(x, y, cut).await;
                    x.restart();
                    y.restart();
                }
                link(x, y).await;
            }
            assert_eq!(a.state("ZS6B", id), "delivered", "link {which} cut at {cut}");
            assert_eq!(b.store.messages("ZS6A").unwrap().len(), 1, "link {which} cut at {cut}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_relay_is_off_until_its_operator_turns_it_on() {
    let (mut a, mut r) = (station("ZS6A"), station("ZS6R"));
    let id = a.send("ZS6B", "ZS6R", "hi");
    link(&mut a, &mut r).await;
    let m = a.store.message("ZS6B", &id.0).unwrap().unwrap();
    assert_eq!((m.state.as_str(), m.relay_detail.as_deref()), ("relay_waiting", Some("notRelaying")));
    assert!(r.store.relay_carried(10).unwrap().is_empty());
    // On, but only for favourites.
    r.relay.set_policy(RelayPolicy { on: true, ..RelayPolicy::default() });
    link(&mut a, &mut r).await;
    let m = a.store.message("ZS6B", &id.0).unwrap().unwrap();
    assert_eq!((m.state.as_str(), m.relay_detail.as_deref()), ("failed", Some("notAllowed")));
    let id = a.send("ZS6B", "ZS6R", "again");
    r.store.set_favourite("ZS6A", true).unwrap();
    link(&mut a, &mut r).await;
    assert_eq!(a.state("ZS6B", id), "with_relay");
    assert_eq!(r.item("ZS6A", id).state, RelayState::Review);
}

#[tokio::test(start_paused = true)]
async fn trusted_only_takes_a_signed_link() {
    let (mut a, mut r) = (station("ZS6A"), open_relay("ZS6R"));
    r.relay.set_policy(RelayPolicy { who: RelayWho::Trusted, ..r.relay.policy() });
    let id = a.send("ZS6B", "ZS6R", "hi");
    link(&mut a, &mut r).await;
    assert_eq!(a.state("ZS6B", id), "failed");
    let (key, public) = keys::generate();
    a.key = Some(key);
    r.peer_key = Some(public);
    let id = a.send("ZS6B", "ZS6R", "hi");
    link(&mut a, &mut r).await;
    assert_eq!(a.state("ZS6B", id), "with_relay");
}

#[tokio::test(start_paused = true)]
async fn the_relay_operator_decides() {
    let (mut a, mut r, mut b) = (station("ZS6A"), open_relay("ZS6R"), station("ZS6B"));
    r.relay.set_policy(RelayPolicy { ask: true, ..r.relay.policy() });
    let (yes, no) = (a.send("ZS6B", "ZS6R", "yes"), a.send("ZS6B", "ZS6R", "no"));
    link(&mut a, &mut r).await;
    link(&mut r, &mut b).await;
    assert!(b.store.messages("ZS6A").unwrap().is_empty(), "nothing goes before the operator says so");
    assert!(relay::approve(&mut r.store, "ZS6A", &yes).unwrap());
    assert!(relay::refuse(&mut r.store, "ZS6R", None, "ZS6A", &no).unwrap());
    assert!(!relay::approve(&mut r.store, "ZS6A", &no).unwrap(), "decided once");
    r.restart();
    link(&mut r, &mut b).await;
    assert_eq!(b.store.messages("ZS6A").unwrap().len(), 1);
    link(&mut a, &mut r).await;
    assert_eq!((a.state("ZS6B", yes), a.state("ZS6B", no)), ("delivered".into(), "failed".into()));
    assert_eq!(a.store.message("ZS6B", &no.0).unwrap().unwrap().relay_detail.as_deref(), Some("refused"));
}

#[tokio::test(start_paused = true)]
async fn a_direct_link_overtakes_the_relay() {
    // Before the relay has it: it goes directly, and only so.
    let (mut a, mut r, mut b) = (station("ZS6A"), open_relay("ZS6R"), station("ZS6B"));
    let id = a.send("ZS6B", "ZS6R", "hi");
    link(&mut a, &mut b).await;
    assert_eq!(a.state("ZS6B", id), "delivered");
    link(&mut a, &mut r).await;
    assert!(r.store.relay_carried(10).unwrap().is_empty());
    // A direct link that drops first leaves it waiting for the relay.
    let id = a.send("ZS6B", "ZS6R", "two");
    link_cut(&mut a, &mut b, 300).await;
    assert_eq!(a.state("ZS6B", id), "relay_waiting");
    link(&mut a, &mut r).await;
    assert_eq!(a.state("ZS6B", id), "with_relay");
    // With the relay: B gets it from there, and may tell A itself.
    link(&mut r, &mut b).await;
    link(&mut b, &mut a).await;
    assert_eq!(a.state("ZS6B", id), "delivered");
    assert_eq!(b.store.messages("ZS6A").unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn signatures_say_who_wrote_it_and_who_has_it() {
    let (mut a, mut r, mut b) = (station("ZS6A"), open_relay("ZS6R"), station("ZS6B"));
    let ((ka, pa), (kb, pb)) = (keys::generate(), keys::generate());
    (a.key, b.key) = (Some(ka), Some(kb));
    trust(a.dir.path(), "ZS6B", &pb);
    trust(b.dir.path(), "ZS6A", &pa);
    let id = a.send("ZS6B", "ZS6R", "signed");
    link(&mut a, &mut r).await;
    link(&mut r, &mut b).await;
    assert_eq!(b.store.messages("ZS6A").unwrap()[0].relay_signature.as_deref(), Some("verified"));
    link(&mut r, &mut a).await;
    let m = a.store.message("ZS6B", &id.0).unwrap().unwrap();
    assert_eq!((m.state.as_str(), m.relay_signature.as_deref()), ("delivered", Some("verified")));
}

#[tokio::test(start_paused = true)]
async fn older_stations_are_left_alone() {
    let (mut a, mut old) = (station("ZS6A"), open_relay("ZS6R"));
    old.caps.retain(|c| c != mch_protocol::CAP_RELAY);
    let id = a.send("ZS6B", "ZS6R", "hi");
    link(&mut a, &mut old).await;
    link(&mut old, &mut a).await;
    assert_eq!(a.state("ZS6B", id), "relay_waiting");
    // The other way round: the older station is the one it is for.
    let (mut r, mut b) = (open_relay("ZS6R"), station("ZS6B"));
    b.caps.retain(|c| c != mch_protocol::CAP_RELAY);
    link(&mut a, &mut r).await;
    link(&mut r, &mut b).await;
    assert!(b.store.messages("ZS6A").unwrap().is_empty());
    assert_eq!(r.item("ZS6A", id).state, RelayState::Waiting);
}

#[tokio::test(start_paused = true)]
async fn nothing_is_relayed_on_a_ping_or_an_encrypted_link() {
    let (mut a, mut r) = (station("ZS6A"), open_relay("ZS6R"));
    let id = a.send("ZS6B", "ZS6R", "hi");
    a.ping = true;
    link(&mut a, &mut r).await;
    assert_eq!(a.state("ZS6B", id), "relay_waiting");
    a.ping = false;
    a.link = LinkState::Encrypted;
    link(&mut a, &mut r).await;
    let m = a.store.message("ZS6B", &id.0).unwrap().unwrap();
    assert_eq!((m.state.as_str(), m.relay_detail.as_deref()), ("relay_waiting", Some("encrypted")));
}

#[tokio::test(start_paused = true)]
async fn a_relay_holds_no_more_than_it_allows() {
    let (mut a, mut r) = (station("ZS6A"), open_relay("ZS6R"));
    let ids: Vec<_> = (0..12).map(|i| a.send("ZS6B", "ZS6R", &format!("m{i}"))).collect();
    link(&mut a, &mut r).await;
    assert_eq!(r.store.relay_carried(50).unwrap().len(), 10, "ten from one station");
    let m = a.store.message("ZS6B", &ids[11].0).unwrap().unwrap();
    assert_eq!((m.state.as_str(), m.relay_detail.as_deref()), ("relay_waiting", Some("full")));
}

#[tokio::test(start_paused = true)]
async fn what_runs_out_is_dropped() {
    let (mut a, mut r, mut b) = (station("ZS6A"), open_relay("ZS6R"), station("ZS6B"));
    let (kept, sent) = (a.send("ZS6B", "ZS6X", "never taken"), a.send("ZS6B", "ZS6R", "taken"));
    link(&mut a, &mut r).await;
    let later = relay::utc_in(25 * 60);
    assert_eq!(a.store.relay_expire(&later).unwrap().0.len(), 2);
    assert_eq!((a.state("ZS6B", kept), a.state("ZS6B", sent)), ("failed".into(), "uncertain".into()));
    assert!(a.item("ZS6A", kept).sealed.is_none());
    assert!(r.store.relay_expire(&later).unwrap().1);
    assert_eq!((r.item("ZS6A", sent).state, r.item("ZS6A", sent).sealed), (RelayState::Expired, None));
    link(&mut r, &mut b).await;
    assert!(b.store.messages("ZS6A").unwrap().is_empty());
}

/// A station that speaks frames by hand, linked to `p`: sends `frames` and
/// returns what came back.
async fn by_hand(p: &mut Peer, call: &str, frames: Vec<Frame>) -> (Vec<Frame>, SessionEnd) {
    let (mut mine, mut theirs) = tokio::io::duplex(1 << 16);
    let (m, mut modem) = mpsc::channel(4);
    let cfg = p.cfg(call, false);
    let hand = async {
        let nonce = ObjectId([9; 16]);
        let caps = vec![mch_protocol::CAP_RELAY.to_string(), mch_protocol::RELAY_ON_MARK.to_string()];
        let hello = Hello {
            app: "x".into(),
            app_version: "0".into(),
            proto_minor: mch_protocol::MINOR,
            nonce: nonce.to_hex(),
            callsign: call.into(),
            capabilities: caps,
            max_frame: mch_protocol::MAX_PAYLOAD as u32,
            max_file: 0,
            max_chunk: 1024,
        };
        mine.write_all(&encode(&hello.to_frame().unwrap()).unwrap()).await.unwrap();
        let (mut d, mut got, mut buf) = (Decoder::new(), vec![], [0u8; 4096]);
        while let Ok(Ok(n @ 1..)) = tokio::time::timeout(Duration::from_millis(80), mine.read(&mut buf)).await {
            d.push(&buf[..n]);
            while let Ok(Some(f)) = d.next_frame() {
                if f.ftype == FrameType::Hello {
                    let h = Hello::from_frame(&f).unwrap();
                    let ack = HelloAck { nonce: h.nonce, major: 1, minor: 5, capabilities: vec![] };
                    mine.write_all(&encode(&ack.to_frame().unwrap()).unwrap()).await.unwrap();
                    for f in &frames {
                        mine.write_all(&encode(f).unwrap()).await.unwrap();
                    }
                }
                got.push(f);
            }
        }
        let _ = m.send(ModemSignal::Disconnected).await;
        got
    };
    let (end, got) = tokio::join!(side(p, cfg, &mut theirs, &mut modem), hand);
    (got, end)
}

fn sealed(origin: &str, relays: &[&str], to: &str, text: &str) -> Sealed {
    Sealed {
        written: 1_790_000_000,
        lifetime: 1440,
        origin: origin.into(),
        relays: relays.iter().map(|r| r.to_string()).collect(),
        destination: to.into(),
        text: text.into(),
        signature: None,
    }
}

fn message(id: u8, minutes: u16, s: &Sealed) -> Frame {
    mch_protocol::relay::message_frame(ObjectId([id; 16]), minutes, &s.encode().unwrap()).unwrap()
}

fn answers(got: &[Frame]) -> Vec<AnswerCode> {
    let relayed = got.iter().filter(|f| f.ftype == FrameType::RelayAnswer);
    relayed.map(|f| mch_protocol::relay::parse_answer(f).unwrap()).map(|(_, c)| c).collect()
}

#[tokio::test(start_paused = true)]
async fn a_station_only_takes_what_the_route_brings_it() {
    let mut r = open_relay("ZS6R");
    let good = sealed("ZS6A", &["ZS6R"], "ZS6B", "one");
    let frames = vec![
        message(1, 60, &good),
        message(1, 60, &good), // the answer was lost
        message(1, 60, &sealed("ZS6A", &["ZS6R"], "ZS6B", "another text")),
        message(2, 60, &sealed("ZS6Z", &["ZS6R"], "ZS6B", "not theirs to send")),
        message(3, 60, &sealed("ZS6A", &["ZS6Q"], "ZS6B", "not ours")),
        message(4, 0, &good), // no time left
    ];
    let (got, _) = by_hand(&mut r, "ZS6A", frames).await;
    use AnswerCode::*;
    assert_eq!(answers(&got), [Accepted, Accepted, BadRoute, BadRoute, BadRoute, Expired]);
    assert_eq!(r.store.relay_carried(10).unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_message_through_two_relays_and_the_time_left_only_shrinks() {
    let mut r2 = open_relay("ZS6S");
    let m = sealed("ZS6A", &["ZS6R", "ZS6S"], "ZS6B", "far");
    let (got, _) = by_hand(&mut r2, "ZS6R", vec![message(1, 5000, &m)]).await;
    assert_eq!(answers(&got), [AnswerCode::Accepted]);
    let row = r2.item("ZS6A", ObjectId([1; 16]));
    assert!(row.expires_utc <= relay::utc_in(1440), "never more than the writer gave it");
    assert_eq!(row.sealed.unwrap(), m.encode().unwrap(), "the bytes go on unchanged");
    let mut b = station("ZS6B");
    link(&mut r2, &mut b).await;
    assert_eq!(b.store.messages("ZS6A").unwrap()[0].relay_via.as_deref(), Some("ZS6S"));
    // The status goes back to the relay before, not to the origin.
    assert_eq!(r2.store.relay_statuses_for("ZS6R").unwrap().len(), 1);
    assert!(r2.store.relay_statuses_for("ZS6A").unwrap().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_false_receipt_does_not_make_it_delivered() {
    let (mut a, mut r) = (station("ZS6A"), open_relay("ZS6R"));
    let (kb, pb) = keys::generate();
    trust(a.dir.path(), "ZS6B", &pb);
    let id = a.send("ZS6B", "ZS6R", "hi");
    link(&mut a, &mut r).await;
    let status = |by: &str, signature| {
        let s = Status { code: StatusCode::Delivered, at: 1, by: by.into(), signature };
        Frame::new(FrameType::RelayStatus, id, s.encode().unwrap())
    };
    // By the relay itself; from a station with no part in it; badly signed.
    by_hand(&mut a, "ZS6R", vec![status("ZS6R", None)]).await;
    assert_eq!(a.state("ZS6B", id), "with_relay");
    let (got, _) = by_hand(&mut a, "ZS6Z", vec![status("ZS6B", None)]).await;
    assert_eq!(a.state("ZS6B", id), "with_relay");
    assert_eq!(answers(&got), [AnswerCode::Accepted]);
    by_hand(&mut a, "ZS6R", vec![status("ZS6B", Some([7; 64]))]).await;
    let m = a.store.message("ZS6B", &id.0).unwrap().unwrap();
    assert_eq!((m.state.as_str(), m.relay_detail.as_deref()), ("with_relay", Some("badReceipt")));
    drop(kb);
}

#[tokio::test(start_paused = true)]
async fn a_relayed_copy_gives_way_to_the_direct_one() {
    let mut b = station("ZS6B");
    let forged = message(5, 60, &sealed("ZS6A", &["ZS6R"], "ZS6B", "forged"));
    by_hand(&mut b, "ZS6R", vec![forged]).await;
    let chat = mch_protocol::payload::chat_frame(ObjectId([5; 16]), "what A wrote").unwrap();
    by_hand(&mut b, "ZS6A", vec![chat]).await;
    let got = b.store.messages("ZS6A").unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].body.as_str(), got[0].relay_via.as_deref()), ("what A wrote", None));
    assert_eq!(got[0].relay_detail.as_deref(), Some("differed"));
}

#[tokio::test(start_paused = true)]
async fn an_unasked_answer_or_a_malformed_message_does_no_harm() {
    let mut r = open_relay("ZS6R");
    let stray = mch_protocol::relay::answer_frame(ObjectId([1; 16]), Answered::Message, AnswerCode::Accepted);
    let (_, end) = by_hand(&mut r, "ZS6A", vec![stray]).await;
    assert_eq!(end, SessionEnd::Disconnected);
    let broken = Frame::new(FrameType::RelayMessage, ObjectId([1; 16]), vec![0, 60, 1, 1, 0]);
    let (_, end) = by_hand(&mut r, "ZS6A", vec![broken]).await;
    assert!(matches!(end, SessionEnd::Protocol(_)));
    assert!(r.store.relay_carried(10).unwrap().is_empty());
}

/// Two stations whose modem has no encryption, set up to encrypt their link.
fn sealing_pair() -> (Peer, Peer) {
    let (mut a, mut b) = (station("ZS6A"), station("ZS6B"));
    let ((ka, pa), (kb, pb)) = (mc_core::crypto::keys::generate(), mc_core::crypto::keys::generate());
    for (p, own, peer) in [(&mut a, ka, pb), (&mut b, kb, pa)] {
        std::fs::create_dir_all(p.dir.path().join("files")).unwrap();
        p.seal = Some(SealKeys { own, peer });
        p.caps.extend([mch_protocol::CAP_SEAL.into(), mch_protocol::CAP_FILE_RESUME.into()]);
        p.link = LinkState::Unknown;
    }
    (a, b)
}

fn encrypted(p: &Peer) -> bool {
    p.events.iter().any(|e| matches!(e, SessionEvent::Security(LinkState::Encrypted)))
}

#[tokio::test(start_paused = true)]
async fn nothing_is_relayed_on_a_link_the_app_encrypts() {
    let (mut a, mut b) = sealing_pair();
    b.relay.set_policy(RelayPolicy { on: true, who: RelayWho::Anyone, ask: false, max_held: 50 });
    let id = a.send("ZS6C", "ZS6B", "hi");
    link(&mut a, &mut b).await;
    assert!(encrypted(&a) && encrypted(&b));
    let m = a.store.message("ZS6C", &id.0).unwrap().unwrap();
    assert_eq!((m.state.as_str(), m.relay_detail.as_deref()), ("relay_waiting", Some("encrypted")));
}

#[tokio::test(start_paused = true)]
async fn an_encrypted_file_cut_off_goes_on_with_the_next_link() {
    // Nothing zstd can shrink.
    let body: Vec<u8> = (0..1_875).flat_map(|_| ObjectId::random().0).collect();
    // From inside the greeting and the key exchange to near the end.
    for cut in [1, 300, 600, 700, 5_000, 12_345, 20_001, 29_000] {
        let (mut a, mut b) = sealing_pair();
        let src = a.dir.path().join("log.bin");
        std::fs::write(&src, &body).unwrap();
        a.file = Some(prepare(&src, PhotoSize::Original, &a.dir.path().join("tmp"), 1 << 20).unwrap());
        link_cut(&mut a, &mut b, cut).await;
        let held = b.store.paused_transfer(Direction::In).unwrap().map_or(0, |t| t.bytes_done);
        if cut >= 5_000 {
            assert!(held > 0, "nothing kept of a link cut at {cut}");
        }
        if a.store.paused_transfer(Direction::Out).unwrap().is_none() {
            a.file = Some(prepare(&src, PhotoSize::Original, &a.dir.path().join("tmp"), 1 << 20).unwrap());
        }
        let crossed = link(&mut a, &mut b).await;
        assert!(encrypted(&a) && encrypted(&b), "cut at {cut}");
        let got: Vec<_> = std::fs::read_dir(b.dir.path().join("files"))
            .unwrap()
            .filter_map(|e| Some(e.unwrap().path()).filter(|p| p.is_file()))
            .collect();
        assert_eq!(got.len(), 1, "cut at {cut}: {:?} {:?}", a.events, b.events);
        assert_eq!(std::fs::read(&got[0]).unwrap(), body, "cut at {cut}");
        assert!(crossed < 34_000 - held as usize, "cut at {cut}: {crossed} bytes for what was left");
    }
}
