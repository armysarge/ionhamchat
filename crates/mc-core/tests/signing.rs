//! Signed messages (12 Dec 2026): the "Sign my messages" switch, a key for
//! every station, and each link's signature result in the app, against a
//! Station peer on the fake Mercury pair.
#![cfg(feature = "sim")]

use mc_core::app::encryption;
use mc_core::app::{
    spawn_app, AppCommand, AppError, AppEvent, AppHandle, AppOptions, AppSnapshot, CommandOk, EventEnvelope, ModemState,
};
use mc_core::crypto::{keys, sign::SignatureCheck};
use mc_core::profile::{ModemTarget, StationProfile};
use mc_core::signing::SigningSource;
use mc_core::station::{Station, StationConfig};
use mc_core::{SessionCommand, SessionEvent};
use mc_storage::Store;
use mch_protocol::ObjectId;
use mercury_adapter::fake::FakeNet;
use mercury_adapter::{Callsign, Endpoint};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast::Receiver;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const US: &str = "ZS6ABC";
const PEER: &str = "ZS6PEER";

struct App {
    h: AppHandle,
    rx: Receiver<EventEnvelope>,
    net: Arc<FakeNet>,
    id: String,
    root: PathBuf,
}

struct Peer {
    cmds: mpsc::Sender<SessionCommand>,
    events: mpsc::UnboundedReceiver<SessionEvent>,
    task: JoinHandle<()>,
}

impl App {
    async fn call(&self, c: AppCommand) -> Result<CommandOk, AppError> {
        self.h.call(c).await
    }

    async fn snapshot(&self) -> AppSnapshot {
        match self.call(AppCommand::Snapshot).await.unwrap() {
            CommandOk::Snapshot(s) => s,
            other => panic!("{other:?}"),
        }
    }

    async fn event<T>(&mut self, within: Duration, pick: impl Fn(&AppEvent) -> Option<T>) -> Option<T> {
        let end = tokio::time::Instant::now() + within;
        loop {
            match tokio::time::timeout_at(end, self.rx.recv()).await {
                Ok(Ok(e)) => {
                    if let Some(t) = pick(&e.event) {
                        return Some(t);
                    }
                }
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
                Ok(Err(e)) => panic!("{e}"),
                Err(_) => return None,
            }
        }
    }

    async fn idle(&mut self) {
        let end = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let s = self.snapshot().await;
            if s.session.is_none() && matches!(s.modem, ModemState::Listening | ModemState::Ready) {
                return;
            }
            assert!(tokio::time::Instant::now() < end, "the app did not go idle: {:?}", s.modem);
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The data folder that holds the profiles and `trusted/`.
    fn stations(&self) -> PathBuf {
        self.root.join("stations")
    }

    fn make_key(&self) -> [u8; 32] {
        let (private, public) = keys::generate();
        encryption::write_private_key(&encryption::private_key_file(&self.stations(), &self.id), &private).unwrap();
        public
    }

    fn trust(&self, call: &str, public: &[u8; 32]) {
        std::fs::create_dir_all(encryption::trusted_dir(&self.stations())).unwrap();
        std::fs::write(encryption::trusted_file(&self.stations(), call), public).unwrap();
    }

    /// The `signature` and `signature_fp` of the newest session row.
    fn stored_signature(&self) -> (Option<String>, Option<String>) {
        let db = self.stations().join(&self.id).join("station.db");
        let conn = rusqlite::Connection::open(db).unwrap();
        conn.query_row("SELECT signature, signature_fp FROM sessions ORDER BY started_utc DESC LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    }
}

impl Peer {
    /// The app's link signature as this peer checked it, if one comes.
    async fn signed(&mut self, within: Duration) -> Option<SignatureCheck> {
        let end = tokio::time::Instant::now() + within;
        loop {
            match tokio::time::timeout_at(end, self.events.recv()).await {
                Ok(Some(SessionEvent::LinkSigned(c))) => return Some(c),
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => return None,
            }
        }
    }

    async fn negotiated(&mut self) {
        loop {
            match tokio::time::timeout(Duration::from_secs(10), self.events.recv()).await.expect("negotiated") {
                Some(SessionEvent::Negotiated { .. }) => return,
                Some(_) => {}
                None => panic!("the peer's session ended"),
            }
        }
    }
}

/// The app (ZS6ABC, answering calls) on its own Mercury, with a data folder.
async fn app(root: &Path) -> App {
    let net = FakeNet::start().await;
    let mut p = StationProfile::new_existing(US);
    p.modem = ModemTarget::Existing {
        host: "127.0.0.1".into(),
        control_port: net.a_base,
        data_port: net.a_base + 1,
        broadcast_port: None,
        telemetry_url: None,
    };
    let opts = AppOptions {
        sim_root: Some(root.to_path_buf()),
        stations_root: Some(root.join("stations")),
        ..AppOptions::default()
    };
    let h = spawn_app(Store::open_in_memory().unwrap(), opts);
    let id = match h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() {
        CommandOk::Profile(p) => p.id,
        other => panic!("{other:?}"),
    };
    let mut rx = h.subscribe();
    h.call(AppCommand::SelectProfile { id: Some(id.clone()) }).await.unwrap();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(15), rx.recv()).await.expect("listening").unwrap();
        if let AppEvent::ModemState { state: ModemState::Listening, .. } = ev.event {
            break;
        }
    }
    App { h, rx, net, id, root: root.to_path_buf() }
}

/// The peer's signing: its own key and the trusted list in `root/peer-keys`.
fn peer_keys(root: &Path, trusted: &[(&str, [u8; 32])], on: bool) -> (SigningSource, [u8; 32]) {
    let stations = root.join("peer-keys");
    let (private, public) = keys::generate();
    encryption::write_private_key(&encryption::private_key_file(&stations, "peer"), &private).unwrap();
    std::fs::create_dir_all(encryption::trusted_dir(&stations)).unwrap();
    for (call, k) in trusted {
        std::fs::write(encryption::trusted_file(&stations, call), k).unwrap();
    }
    (SigningSource { stations, profile_id: "peer".into(), on: Arc::new(AtomicBool::new(on)) }, public)
}

fn peer_station(app: &App, root: &Path, signing: Option<SigningSource>) -> Station {
    let mut cfg = StationConfig::defaults(
        Callsign::parse(PEER).unwrap(),
        Endpoint::base("127.0.0.1", app.net.b_base),
        &root.join("peer"),
    );
    cfg.signing = signing;
    Station::open(cfg).unwrap()
}

fn run_peer(mut st: Station, info: mc_core::ConnectInfo) -> Peer {
    let (cmds, mut cmd_rx) = mpsc::channel(16);
    let (ev_tx, events) = mpsc::unbounded_channel();
    let task = tokio::spawn(async move {
        let (_req_tx, mut req_rx) = mpsc::channel(4);
        st.run_session(&info, &mut cmd_rx, &mut req_rx, ev_tx).await;
    });
    Peer { cmds, events, task }
}

/// The peer calls the app; both sessions negotiated.
async fn peer_calls(app: &mut App, root: &Path, signing: Option<SigningSource>) -> Peer {
    let mut st = peer_station(app, root, signing);
    st.attach().await.unwrap();
    let info = st.call(&Callsign::parse(US).unwrap(), Duration::from_secs(10)).await.unwrap();
    let mut peer = run_peer(st, info);
    peer.negotiated().await;
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while app.snapshot().await.session.is_none() {
        assert!(tokio::time::Instant::now() < end, "no session on the app");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    peer
}

/// The session's signature once the app shows one.
async fn shown_signature(app: &mut App) -> SignatureCheck {
    app.event(Duration::from_secs(10), |e| match e {
        AppEvent::Session { session: Some(s) } => s.signature.clone(),
        _ => None,
    })
    .await
    .expect("the session shows a signature")
}

fn activity(kind: &'static str) -> impl Fn(&AppEvent) -> Option<String> {
    move |e| match e {
        AppEvent::Activity { entry } if entry.kind == kind => Some(entry.text.clone()),
        _ => None,
    }
}

async fn hang_up(app: &mut App) {
    app.call(AppCommand::Disconnect).await.unwrap();
    app.idle().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_link_shows_verified_on_the_other_station() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path()).await;
    let (signing, peer_public) = peer_keys(dir.path(), &[], true);
    app.trust(PEER, &peer_public);
    let _peer = peer_calls(&mut app, dir.path(), Some(signing)).await;
    let want = SignatureCheck::Verified { fingerprint: keys::fingerprint(&peer_public) };
    assert_eq!(shown_signature(&mut app).await, want);
    let line = app.event(Duration::from_secs(5), activity("signing")).await.expect("an activity line");
    assert!(line.contains(&format!("link signed by {PEER}")), "{line}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_result_is_stored_with_the_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path()).await;
    let (signing, peer_public) = peer_keys(dir.path(), &[], true);
    app.trust(PEER, &peer_public);
    let _peer = peer_calls(&mut app, dir.path(), Some(signing)).await;
    shown_signature(&mut app).await;
    let fp = keys::fingerprint(&peer_public);
    assert_eq!(app.stored_signature(), (Some("verified".into()), Some(fp)));
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_off_sends_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path()).await;
    let app_public = app.make_key();
    let (signing, _) = peer_keys(dir.path(), &[(US, app_public)], false);
    let mut peer = peer_calls(&mut app, dir.path(), Some(signing)).await;
    assert!(!app.snapshot().await.encryption.signing_on, "off by default");
    assert_eq!(peer.signed(Duration::from_secs(2)).await, None);
    assert_eq!(app.snapshot().await.session.unwrap().signature, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn switch_applies_from_the_next_link() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path()).await;
    let app_public = app.make_key();
    let (signing, _) = peer_keys(dir.path(), &[(US, app_public)], false);
    let mut peer = peer_calls(&mut app, dir.path(), Some(signing.clone())).await;
    app.call(AppCommand::SetSigningOn { on: true }).await.unwrap();
    assert!(app.snapshot().await.encryption.signing_on);
    assert_eq!(peer.signed(Duration::from_secs(2)).await, None, "nothing is signed late");
    hang_up(&mut app).await;
    // The app can return to Listening before the peer releases its data root.
    tokio::time::timeout(Duration::from_secs(10), peer.task).await.expect("peer finished").unwrap();
    let mut peer = peer_calls(&mut app, dir.path(), Some(signing)).await;
    let want = SignatureCheck::Verified { fingerprint: keys::fingerprint(&app_public) };
    assert_eq!(peer.signed(Duration::from_secs(10)).await, Some(want));
}

#[tokio::test(flavor = "multi_thread")]
async fn unreadable_key_sends_unsigned_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path()).await;
    let app_public = app.make_key();
    app.call(AppCommand::SetSigningOn { on: true }).await.unwrap();
    std::fs::write(encryption::private_key_file(&app.stations(), &app.id), [9u8; 31]).unwrap();
    let (signing, _) = peer_keys(dir.path(), &[(US, app_public)], false);
    let mut peer = peer_calls(&mut app, dir.path(), Some(signing)).await;
    let line = app.event(Duration::from_secs(5), activity("signing")).await.expect("a warning");
    assert!(line.contains("not signed"), "{line}");
    assert_eq!(peer.signed(Duration::from_secs(2)).await, None);
    assert!(app.snapshot().await.session.is_some(), "the link is up");
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_needs_a_key() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path()).await;
    match app.call(AppCommand::SetSigningOn { on: true }).await.unwrap_err() {
        AppError::Refused { reason, .. } => assert_eq!(reason, "signing.refused.noKey"),
        other => panic!("{other:?}"),
    }
    assert!(!app.snapshot().await.encryption.signing_on);
    // Off needs nothing.
    app.call(AppCommand::SetSigningOn { on: false }).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mismatch_is_logged_and_the_link_stays_up() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path()).await;
    let (_, someone_else) = keys::generate();
    app.trust(PEER, &someone_else);
    let (signing, _) = peer_keys(dir.path(), &[], true);
    let peer = peer_calls(&mut app, dir.path(), Some(signing)).await;
    assert_eq!(shown_signature(&mut app).await, SignatureCheck::Mismatch);
    let line = app.event(Duration::from_secs(5), activity("signing")).await.expect("an activity line");
    assert!(line.contains("may not be") && line.contains(PEER), "{line}");
    peer.cmds.send(SessionCommand::SendChat { id: ObjectId([8; 16]), text: "still here".into() }).await.unwrap();
    let got = app
        .event(Duration::from_secs(10), |e| match e {
            AppEvent::MessageChanged { message } if message.body == "still here" => Some(()),
            _ => None,
        })
        .await;
    assert!(got.is_some(), "the chat after a mismatch arrived");
}

/// Audit 2 L4: with "Sign my messages" on, a link to a station that does not
/// sign links (no sign/1) is unsigned, and the activity log says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_peer_without_signing_gets_an_unsigned_link_with_a_note() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app(dir.path()).await;
    app.make_key();
    app.call(AppCommand::SetSigningOn { on: true }).await.unwrap();
    let mut cfg_caps = mc_core::session::default_capabilities();
    cfg_caps.retain(|c| c != mch_protocol::CAP_SIGN);
    let mut cfg = StationConfig::defaults(
        Callsign::parse(PEER).unwrap(),
        Endpoint::base("127.0.0.1", app.net.b_base),
        &dir.path().join("peer"),
    );
    cfg.capabilities = cfg_caps;
    let mut st = Station::open(cfg).unwrap();
    st.attach().await.unwrap();
    let info = st.call(&Callsign::parse(US).unwrap(), Duration::from_secs(10)).await.unwrap();
    let mut peer = run_peer(st, info);
    peer.negotiated().await;
    let line = app.event(Duration::from_secs(10), activity("signing")).await.expect("a note");
    assert!(line.contains("not signed") && line.contains(PEER), "{line}");
}
