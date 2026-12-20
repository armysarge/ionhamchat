//! Data2G contract and audio tests reuse the same application helpers as Mercury.
use super::*;
use mc_core::app::files::{TransferDirection, TransferState, TransferView};
use mc_core::files::PhotoSize;

// A pair of dedicated Data2G control/data sockets, without audio or RF.
async fn data2g_profile(call: &str) -> (StationProfile, tokio::net::TcpListener, tokio::net::TcpListener) {
    use tokio::net::TcpListener;
    for _ in 0..32 {
        let ctrl = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = ctrl.local_addr().unwrap().port();
        let Some(next) = port.checked_add(1) else { continue };
        if let Ok(data) = TcpListener::bind(("127.0.0.1", next)).await {
            let mut p = StationProfile::new_existing(call);
            p.modem = ModemTarget::Data2g { host: "127.0.0.1".into(), control_port: port };
            return (p, ctrl, data);
        }
    }
    panic!("no adjacent TCP ports");
}

async fn data2g_control(
    listener: tokio::net::TcpListener,
    tx: mpsc::Sender<&'static str>,
    mut rx: mpsc::Receiver<&'static str>,
) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let (socket, _) = listener.accept().await.unwrap();
    let (read, mut write) = socket.into_split();
    let mut lines = BufReader::new(read).split(b'\r');
    let mut init = ["DATA2G ON", "CHAT ON", "ABORT"].into_iter();
    loop {
        let line = tokio::select! {
            event = rx.recv() => {
                let Some(event) = event else { return };
                write.write_all(event.as_bytes()).await.unwrap();
                continue;
            }
            line = lines.next_segment() => line.unwrap(),
        };
        let Some(line) = line else { return };
        let cmd = std::str::from_utf8(&line).unwrap();
        if let Some(expected) = init.next() {
            assert_eq!(cmd, expected);
        }
        let response = match cmd {
            "DATA2G ON" | "CHAT ON" | "LISTEN ON" | "LISTEN OFF" | "BW2300" => "OK\r".to_string(),
            "ABORT" => "DISCONNECTED ABORT\rOK\r".into(),
            "CONNECT ZS6ABC SIM1" => {
                tx.send("CONNECTED ZS6ABC SIM1 2300\r").await.unwrap();
                "OK\rCONNECTED ZS6ABC SIM1 2300\rBUFFER 0\r".into()
            }
            "DISCONNECT" => {
                tx.send("DISCONNECTED NORMAL\r").await.unwrap();
                "OK\rDISCONNECTED NORMAL\r".into()
            }
            _ if cmd.starts_with("MYCALL ") => format!("OK\rREGISTERED {}\r", &cmd[7..]),
            _ => panic!("unexpected command on Data2G: {cmd}"),
        };
        write.write_all(response.as_bytes()).await.unwrap();
    }
}

#[tokio::test]
async fn data2g_connected_chat_in_both_directions() {
    let (pa, ca, da) = data2g_profile("ZS6ABC").await;
    let (pb, cb, db) = data2g_profile(PEER).await;
    let ModemTarget::Data2g { control_port, .. } = &pa.modem else { panic!() };
    let overlap = ModemTarget::Existing {
        host: "localhost".into(),
        control_port: *control_port,
        data_port: *control_port + 1,
        broadcast_port: None,
        telemetry_url: None,
    };
    let (ta, ra) = mpsc::channel(8);
    let (tb, rb) = mpsc::channel(8);
    let a = tokio::spawn(data2g_control(ca, tb, ra));
    let b = tokio::spawn(data2g_control(cb, ta, rb));
    let bridge = tokio::spawn(async move {
        let (mut a, _) = da.accept().await.unwrap();
        let (mut b, _) = db.accept().await.unwrap();
        tokio::io::copy_bidirectional(&mut a, &mut b).await.unwrap();
    });
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let mut alice = start(&left.path().join("app.db"), left.path(), Some(pa)).await;
    let mut bob = start(&right.path().join("app.db"), right.path(), Some(pb)).await;
    let CommandOk::Endpoints { results } = alice.h.call(AppCommand::CheckEndpoints { modem: overlap }).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|r| !r.ok && r.detail.contains("Skipped")));
    connect(&mut alice).await;
    until(&mut bob.rx, ModemState::Connected, 15).await;
    let CommandOk::Snapshot(snapshot) = alice.h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
    let caps = snapshot.modem_capabilities[&alice.id];
    assert!(caps.connected_chat && caps.files && !caps.broadcast && !caps.encryption && !caps.tune);
    assert!(snapshot.session.unwrap().files);
    let net = FakeNet::start().await;
    let target = existing(net.a_base).modem;
    let mut edited = snapshot.profiles[0].clone();
    let original = edited.modem.clone();
    edited.modem = target.clone();
    for cmd in [
        AppCommand::SwitchModem { profile_id: alice.id.clone(), modem: target.clone() },
        AppCommand::SaveProfile { profile: edited },
        AppCommand::DeleteProfile { id: alice.id.clone() },
        AppCommand::SelectProfile { id: None },
    ] {
        assert!(matches!(alice.h.call(cmd).await, Err(AppError::Conflict { .. })));
    }
    assert!(alice.h.call(AppCommand::SetBusyDetect { on: true }).await.is_err());
    let m = send(&alice.h, PEER, "Hello via Data2G").await.unwrap();
    assert_eq!(message(&mut bob.rx, None, 15).await.body, "Hello via Data2G");
    states_of(&mut alice.rx, &m.id, "delivered", 15).await;
    let m = send(&bob.h, "ZS6ABC", "73").await.unwrap();
    assert_eq!(message(&mut alice.rx, None, 15).await.body, "73");
    states_of(&mut bob.rx, &m.id, "delivered", 15).await;
    alice.h.call(AppCommand::Disconnect).await.unwrap();
    until(&mut alice.rx, ModemState::Listening, 15).await;
    until(&mut bob.rx, ModemState::Listening, 15).await;
    assert!(!a.is_finished() && !b.is_finished() && !bridge.is_finished());

    // A modem change keeps the station and all its conversation data.
    let queued = send(&alice.h, PEER, "later").await.unwrap();
    alice.h.call(AppCommand::SaveDraft { peer: PEER.into(), text: "draft".into() }).await.unwrap();
    let before = history(&alice.h, PEER).await;
    assert_eq!(before.len(), 3);
    assert_eq!(before.last().unwrap().id, queued.id);
    alice.h.call(AppCommand::SwitchModem { profile_id: alice.id.clone(), modem: target.clone() }).await.unwrap();
    until(&mut alice.rx, ModemState::Listening, 15).await;
    let CommandOk::Snapshot(s) = alice.h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
    assert_eq!(s.active_profile_id.as_ref(), Some(&alice.id));
    assert_eq!(s.station_modems.as_ref(), [target, original]);
    assert!(s.modem_capabilities[&alice.id].files);
    assert_eq!(history(&alice.h, PEER).await, before);
    let CommandOk::Conversations { conversations } = alice.h.call(AppCommand::Conversations).await.unwrap() else {
        panic!()
    };
    assert_eq!(conversations[0].draft.as_deref(), Some("draft"));
}

#[tokio::test]
async fn switching_stations_keeps_the_original_outbox_and_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = sim(temp.path()).await;
    let queued = send(&app.h, PEER, "keep with Mercury").await.unwrap();
    let (profile, control, data) = data2g_profile("ZS6ABC").await;
    let (tx, rx) = mpsc::channel(1);
    let host = tokio::spawn(data2g_control(control, tx, rx));
    let CommandOk::Profile(p) = app.h.call(AppCommand::SaveProfile { profile }).await.unwrap() else { panic!() };
    app.h.call(AppCommand::SelectProfile { id: Some(p.id.clone()) }).await.unwrap();
    let (_socket, _) = tokio::time::timeout(common::secs(10), data.accept()).await.unwrap().unwrap();
    until(&mut app.rx, ModemState::Listening, 15).await;
    assert!(history(&app.h, PEER).await.is_empty());
    let CommandOk::Snapshot(s) = app.h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
    assert_eq!(s.active_profile_id.as_ref(), Some(&p.id));
    assert!(s.modem_capabilities[&p.id].files);
    assert!(!s.modem_capabilities[&p.id].broadcast);
    assert!(s.modem_capabilities[&app.id].files);
    app.h.call(AppCommand::SelectProfile { id: Some(app.id.clone()) }).await.unwrap();
    until(&mut app.rx, ModemState::Listening, 15).await;
    tokio::time::timeout(common::secs(10), host).await.unwrap().unwrap();
    let messages = history(&app.h, PEER).await;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].id, queued.id);
    assert_eq!(messages[0].state, "queued");
}

struct AudioLab {
    alice: App,
    bob: App,
    left: tempfile::TempDir,
    right: tempfile::TempDir,
}

async fn audio_lab() -> AudioLab {
    assert_eq!(std::env::var("ION_DATA2G_LAB").as_deref(), Ok("isolated-audio"));
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let profile = |call: &str, port: u16| {
        let mut p = StationProfile::new_existing(call);
        p.modem = ModemTarget::Data2g { host: "127.0.0.1".into(), control_port: port };
        p
    };
    let alice = start(&left.path().join("app.db"), left.path(), Some(profile("K1ABC", 18300))).await;
    let bob = start(&right.path().join("app.db"), right.path(), Some(profile("W2XYZ", 18400))).await;
    AudioLab { alice, bob, left, right }
}

/// Only run with two isolated lab modems on the loopback ports. Each app
/// gets a fresh station database. No test code relays data between them.
#[tokio::test]
#[ignore = "requires two Data2G hosts connected by virtual audio"]
async fn data2g_audio_loopback() {
    let AudioLab { mut alice, mut bob, left: _left, right: _right } = audio_lab().await;
    eprintln!("Both stations listening");
    for reverse in [false, true] {
        let (caller, listener, src, dst) =
            if reverse { (&mut bob, &mut alice, "W2XYZ", "K1ABC") } else { (&mut alice, &mut bob, "K1ABC", "W2XYZ") };
        eprintln!("Calling {src} -> {dst}");
        caller.h.call(AppCommand::Call { peer: dst.into() }).await.unwrap();
        until(&mut caller.rx, ModemState::Connected, 120).await;
        until(&mut listener.rx, ModemState::Connected, 120).await;
        eprintln!("Connected {src} -> {dst}");
        for reply in [false, true] {
            let (from, to, peer) =
                if reply { (&mut *listener, &mut *caller, src) } else { (&mut *caller, &mut *listener, dst) };
            let text = format!("{src} calling {dst}\nReply {reply} · 73");
            let m = send(&from.h, peer, &text).await.unwrap();
            let received = message(&mut to.rx, None, 120).await;
            assert_eq!(received.body, text);
            assert_eq!(received.id, m.id);
            eprintln!("Received {} at {peer}: {text:?}", m.id);
            let states = states_of(&mut from.rx, &m.id, "delivered", 120).await;
            eprintln!("Receipt {}: {states:?}", m.id);
        }
        caller.h.call(AppCommand::Disconnect).await.unwrap();
        until(&mut caller.rx, ModemState::Listening, 120).await;
        until(&mut listener.rx, ModemState::Listening, 120).await;
        eprintln!("Both stations listening again");
    }
    for (app, peer) in [(&alice, "W2XYZ"), (&bob, "K1ABC")] {
        let log = history(&app.h, peer).await;
        assert_eq!(log.len(), 4);
        assert_eq!(log.iter().filter(|m| m.direction == "out" && m.state == "delivered").count(), 2);
    }
}

async fn transfer_event(
    app: &mut App,
    id: Option<&str>,
    direction: TransferDirection,
    want: TransferState,
) -> TransferView {
    tokio::time::timeout(Duration::from_secs(240), async {
        loop {
            if let AppEvent::Transfer { transfer } = app.rx.recv().await.unwrap().event {
                if transfer.direction != direction || id.is_some_and(|id| transfer.id != id) {
                    continue;
                }
                if transfer.state == want {
                    return transfer;
                }
                assert!(
                    !matches!(
                        transfer.state,
                        TransferState::Rejected
                            | TransferState::Cancelled
                            | TransferState::Failed
                            | TransferState::Interrupted
                    ),
                    "transfer failed while waiting for {want:?}: {transfer:?}"
                );
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {direction:?} {want:?}, transfer {id:?}"))
}

async fn audio_file(sender: &mut App, receiver: &mut App, src: &Path, dst: &Path, content: &[u8]) {
    let CommandOk::Prepared(prepared) = sender
        .h
        .call(AppCommand::PrepareFile { path: src.to_string_lossy().into_owned(), photo: PhotoSize::Original })
        .await
        .unwrap()
    else {
        panic!("prepare file")
    };
    assert_eq!(prepared.size, content.len() as u64);
    eprintln!("Sending {} ({} bytes, {} on wire)", prepared.name, prepared.size, prepared.wire_size);
    sender.h.call(AppCommand::SendFile { prep_id: prepared.prep_id }).await.unwrap();
    let offer = transfer_event(receiver, None, TransferDirection::In, TransferState::Offered).await;
    assert_eq!(offer.original_name, prepared.name);
    assert_eq!(offer.size, prepared.size);
    receiver.h.call(AppCommand::AcceptFile { id: offer.id.clone() }).await.unwrap();
    let (received, confirmed) = tokio::join!(
        transfer_event(receiver, Some(&offer.id), TransferDirection::In, TransferState::Complete),
        transfer_event(sender, Some(&offer.id), TransferDirection::Out, TransferState::Complete),
    );
    let saved = dst.join("stations").join(&receiver.id).join("files").join(received.saved_name.unwrap());
    assert_eq!(std::fs::read(saved).unwrap(), content);
    assert_eq!(received.id, confirmed.id);
    eprintln!("File verified and acknowledged: {} ({} bytes), {}", offer.original_name, offer.size, offer.id);
}

#[tokio::test]
#[ignore = "requires two Data2G hosts connected by virtual audio"]
async fn data2g_file_audio_loopback() {
    let AudioLab { mut alice, mut bob, left, right } = audio_lab().await;
    for reverse in [false, true] {
        let (caller, listener, source, dest, name, peer) = if reverse {
            (&mut bob, &mut alice, right.path(), left.path(), "w2xyz.bin", "K1ABC")
        } else {
            (&mut alice, &mut bob, left.path(), right.path(), "k1abc.bin", "W2XYZ")
        };
        caller.h.call(AppCommand::Call { peer: peer.into() }).await.unwrap();
        until(&mut caller.rx, ModemState::Connected, 120).await;
        until(&mut listener.rx, ModemState::Connected, 120).await;
        // Deterministic binary data, including 0x00 and 0xFF. At least
        // three file chunks even at the maximum negotiated chunk size.
        let mut word = if reverse { 0x87654321_u32 } else { 0x12345678 };
        let content: Vec<u8> = (0..2304)
            .map(|_| {
                word ^= word << 13;
                word ^= word >> 17;
                word ^= word << 5;
                word as u8
            })
            .collect();
        let file = source.join(name);
        std::fs::write(&file, &content).unwrap();
        audio_file(caller, listener, &file, dest, &content).await;
        caller.h.call(AppCommand::Disconnect).await.unwrap();
        until(&mut caller.rx, ModemState::Listening, 120).await;
        until(&mut listener.rx, ModemState::Listening, 120).await;
        eprintln!("Both stations listening again");
    }
}

/// A pair of TCP forwarders per station. Aborting the forwarders drops both
/// app sockets without sending any commands. The modems and audio pipes stay up.
struct CuttableHost {
    target: StationProfile,
    sockets: [std::sync::Arc<tokio::net::TcpListener>; 2],
    modem_control: u16,
}

impl CuttableHost {
    async fn new(call: &str, modem_control: u16) -> Self {
        let (target, control, data) = data2g_profile(call).await;
        Self { target, sockets: [control.into(), data.into()], modem_control }
    }

    fn forward(&self) -> tokio::task::JoinSet<()> {
        let mut pipes = tokio::task::JoinSet::new();
        for (i, socket) in self.sockets.iter().cloned().enumerate() {
            let modem_port = self.modem_control + i as u16;
            pipes.spawn(async move {
                let (mut client, _) = socket.accept().await.unwrap();
                let mut modem = tokio::net::TcpStream::connect(("127.0.0.1", modem_port)).await.unwrap();
                let _ = tokio::io::copy_bidirectional(&mut client, &mut modem).await;
            });
        }
        pipes
    }
}

async fn transfer_where(app: &mut App, description: &str, matches: impl Fn(&TransferView) -> bool) -> TransferView {
    tokio::time::timeout(Duration::from_secs(150), async {
        loop {
            if let AppEvent::Transfer { transfer } = app.rx.recv().await.unwrap().event {
                if matches(&transfer) {
                    return transfer;
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no transfer event for {description}"))
}

async fn faulted(app: &mut App) {
    tokio::time::timeout(Duration::from_secs(45), async {
        loop {
            if let AppEvent::ModemState { state: ModemState::Faulted, .. } = app.rx.recv().await.unwrap().event {
                break;
            }
        }
    })
    .await
    .expect("host socket loss was reported");
}

async fn actual_call(sender: &mut App, receiver: &mut App, peer: &str) {
    sender.h.call(AppCommand::Call { peer: peer.into() }).await.unwrap();
    tokio::join!(
        until(&mut sender.rx, ModemState::Connected, 120),
        until(&mut receiver.rx, ModemState::Connected, 120),
    );
}

#[tokio::test]
#[ignore = "requires real Data2G hosts and isolated virtual audio"]
async fn data2g_resume_audio_loopback() {
    resume_audio_loopback(false).await;
}

#[tokio::test]
#[ignore = "requires real Data2G hosts and isolated virtual audio"]
async fn data2g_reverse_resume_audio_loopback() {
    resume_audio_loopback(true).await;
}

async fn resume_audio_loopback(reverse: bool) {
    assert_eq!(std::env::var("ION_DATA2G_LAB").as_deref(), Ok("isolated-audio"));
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let (from, from_port, to, to_port) =
        if reverse { ("W2XYZ", 18400, "K1ABC", 18300) } else { ("K1ABC", 18300, "W2XYZ", 18400) };
    let a_host = CuttableHost::new(from, from_port).await;
    let b_host = CuttableHost::new(to, to_port).await;
    eprintln!("Resume test {from} to {to}");
    let mut a_pipes = a_host.forward();
    let mut b_pipes = b_host.forward();
    let mut a = start(&left.path().join("app.db"), left.path(), Some(a_host.target.clone())).await;
    let mut b = start(&right.path().join("app.db"), right.path(), Some(b_host.target.clone())).await;

    actual_call(&mut a, &mut b, to).await;
    let mut seed = 0x4e91492d_u32;
    let content: Vec<u8> = (0..6144)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    let source = left.path().join("resume.bin");
    std::fs::write(&source, &content).unwrap();
    let CommandOk::Prepared(p) =
        a.h.call(AppCommand::PrepareFile { path: source.to_string_lossy().into_owned(), photo: PhotoSize::Original })
            .await
            .unwrap()
    else {
        panic!("prepare file")
    };
    assert_eq!(p.wire_size, content.len() as u64, "exercise binary wire offsets");
    a.h.call(AppCommand::SendFile { prep_id: p.prep_id }).await.unwrap();
    let offer = transfer_event(&mut b, None, TransferDirection::In, TransferState::Offered).await;
    b.h.call(AppCommand::AcceptFile { id: offer.id.clone() }).await.unwrap();
    let partial = transfer_where(&mut b, "first saved bytes", |t| t.id == offer.id && t.bytes_done >= 256).await;
    assert!(partial.bytes_done < p.wire_size);
    eprintln!("Dropping both host connections after {} of {} bytes", partial.bytes_done, p.wire_size);
    tokio::join!(a_pipes.shutdown(), b_pipes.shutdown());

    tokio::join!(faulted(&mut a), faulted(&mut b));
    let CommandOk::Transfers { transfers } = b.h.call(AppCommand::Transfers).await.unwrap() else { panic!() };
    let paused = transfers.iter().find(|t| t.id == offer.id).unwrap();
    assert_eq!(paused.state, TransferState::Interrupted);
    assert_eq!(paused.reason.as_deref(), Some("resume"));
    let offset = paused.bytes_done;
    assert!((partial.bytes_done..p.wire_size).contains(&offset));
    let CommandOk::Transfers { transfers } = a.h.call(AppCommand::Transfers).await.unwrap() else { panic!() };
    assert!(transfers.iter().any(|t| t.id == offer.id && t.reason.as_deref() == Some("resume")));

    let _a_pipes = a_host.forward();
    let _b_pipes = b_host.forward();
    for app in [&mut a, &mut b] {
        app.h.call(AppCommand::SelectProfile { id: Some(app.id.clone()) }).await.unwrap();
        until(&mut app.rx, ModemState::Listening, 30).await;
    }
    // Let the receiver place the new call. Resuming depends on peer identity,
    // independent of which station initiated either call.
    actual_call(&mut b, &mut a, from).await;
    let resumed = transfer_where(&mut a, "nonzero resume offset", |t| {
        t.id == offer.id && t.state == TransferState::Sending && t.bytes_done == offset
    })
    .await;
    eprintln!("Resumed from {} of {} bytes with original transfer ID {}", resumed.bytes_done, p.wire_size, offer.id);
    transfer_where(&mut b, "receiver resumed the original transfer", |t| {
        t.id == offer.id && t.state == TransferState::Receiving && t.bytes_done == offset
    })
    .await;
    let (sent, received) = tokio::join!(
        transfer_event(&mut a, Some(&offer.id), TransferDirection::Out, TransferState::Complete),
        transfer_event(&mut b, Some(&offer.id), TransferDirection::In, TransferState::Complete),
    );
    let saved = right.path().join("stations").join(&b.id).join("files");
    assert_eq!(std::fs::read(saved.join(received.saved_name.unwrap())).unwrap(), content);
    assert_eq!(sent.id, offer.id);
    assert_eq!(std::fs::read_dir(&saved).unwrap().flatten().filter(|e| e.path().is_file()).count(), 1);
    for (root, app) in [(left.path(), &a), (right.path(), &b)] {
        let parked = root.join("stations").join(&app.id).join("file-resume");
        assert_eq!(std::fs::read_dir(parked).unwrap().count(), 0);
    }
    eprintln!("Resumed file verified and acknowledged: {}/{} bytes", sent.bytes_done, p.wire_size);
    a.h.call(AppCommand::Disconnect).await.unwrap();
    tokio::join!(until(&mut a.rx, ModemState::Listening, 120), until(&mut b.rx, ModemState::Listening, 120),);
    eprintln!("Both stations listening again");
}
