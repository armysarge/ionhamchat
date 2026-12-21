//! Shared assertions for file transfer over a real modem link.
use super::*;
use mc_core::app::files::{TransferDirection, TransferState, TransferView};
use mc_core::files::PhotoSize;

pub(super) fn binary_payload(size: usize, mut seed: u32) -> Vec<u8> {
    (0..size)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect()
}

pub(super) async fn chat_exchange(from: &mut App, to: &mut App, sender: &str, recipient: &str) {
    let text = format!("HF from {sender} to {recipient}\n73 · café");
    let sent = send(&from.h, recipient, &text).await.unwrap();
    let received = message(&mut to.rx, None, 120).await;
    assert_eq!(received.body, text);
    assert_eq!(received.id, sent.id);
    let states = states_of(&mut from.rx, &sent.id, "delivered", 120).await;
    eprintln!("{sender} → {recipient} {}: {states:?}", sent.id);
}

const FILE_WAIT: Duration = Duration::from_secs(240);

async fn transfer_event(
    app: &mut App,
    id: Option<&str>,
    direction: TransferDirection,
    want: TransferState,
    timeout: Duration,
) -> TransferView {
    tokio::time::timeout(timeout, async {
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

pub(super) async fn audio_file(sender: &mut App, receiver: &mut App, src: &Path, dst: &Path, content: &[u8]) {
    audio_file_with_completion_timeout(sender, receiver, src, dst, content, FILE_WAIT).await;
}

pub(super) async fn audio_file_with_completion_timeout(
    sender: &mut App,
    receiver: &mut App,
    src: &Path,
    dst: &Path,
    content: &[u8],
    completion_timeout: Duration,
) {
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
    let offer = transfer_event(receiver, None, TransferDirection::In, TransferState::Offered, FILE_WAIT).await;
    assert_eq!(offer.original_name, prepared.name);
    assert_eq!(offer.size, prepared.size);
    receiver.h.call(AppCommand::AcceptFile { id: offer.id.clone() }).await.unwrap();
    let (received, confirmed) = tokio::join!(
        transfer_event(receiver, Some(&offer.id), TransferDirection::In, TransferState::Complete, completion_timeout),
        transfer_event(sender, Some(&offer.id), TransferDirection::Out, TransferState::Complete, completion_timeout),
    );
    let saved = dst.join("stations").join(&receiver.id).join("files").join(received.saved_name.unwrap());
    assert_eq!(std::fs::read(saved).unwrap(), content);
    assert_eq!(received.id, confirmed.id);
    eprintln!("File verified and acknowledged: {} ({} bytes), {}", offer.original_name, offer.size, offer.id);
}

/// A pair of TCP forwarders per station. Aborting the forwarders drops both
/// app sockets without sending any commands. The modems and audio pipes stay up.
struct CuttableHost {
    target: StationProfile,
    sockets: [std::sync::Arc<tokio::net::TcpListener>; 2],
    modem_control: u16,
}

impl CuttableHost {
    async fn new(call: &str, modem_control: u16, profile: impl FnOnce(&str, u16) -> StationProfile) -> Self {
        let (control, data) = bind_host_ports().await;
        let target = profile(call, control.local_addr().unwrap().port());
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

pub(super) async fn actual_call(sender: &mut App, receiver: &mut App, peer: &str, hello_timeout: Option<Duration>) {
    let began = std::time::Instant::now();
    sender.h.call(AppCommand::Call { peer: peer.into() }).await.unwrap();
    let deadline = 120 + hello_timeout.map_or(120, |time| time.as_secs());
    tokio::time::timeout(common::secs(deadline), async {
        tokio::join!(
            until(&mut sender.rx, ModemState::Connected, deadline),
            until(&mut receiver.rx, ModemState::Connected, deadline),
        );
    })
    .await
    .unwrap_or_else(|_| panic!("call to {peer} did not complete IonHamChat negotiation"));
    eprintln!("Call to {peer} negotiated in {:.1}s", began.elapsed().as_secs_f64());
}

pub(super) async fn resume_after_host_loss(
    (from, from_port): (&str, u16),
    (to, to_port): (&str, u16),
    profile: impl Fn(&str, u16) -> StationProfile,
    size: usize,
    check_chat_and_file: bool,
    hello_timeout: Option<Duration>,
) {
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let a_host = CuttableHost::new(from, from_port, &profile).await;
    let b_host = CuttableHost::new(to, to_port, &profile).await;
    eprintln!("Resume test {from} to {to}");
    let mut a_pipes = a_host.forward();
    let mut b_pipes = b_host.forward();
    let mut a_opts = opts(left.path());
    let mut b_opts = opts(right.path());
    a_opts.radio_hello_timeout = hello_timeout;
    b_opts.radio_hello_timeout = hello_timeout;
    let mut a = start_with_options(&left.path().join("app.db"), a_opts, Some(a_host.target.clone())).await;
    let mut b = start_with_options(&right.path().join("app.db"), b_opts, Some(b_host.target.clone())).await;

    actual_call(&mut a, &mut b, to, hello_timeout).await;
    let content = binary_payload(size, 0x4e91492d);
    if check_chat_and_file {
        chat_exchange(&mut a, &mut b, from, to).await;
        chat_exchange(&mut b, &mut a, to, from).await;
        let complete = left.path().join(format!("{from}.bin"));
        let bytes = &content[..576];
        std::fs::write(&complete, bytes).unwrap();
        audio_file(&mut a, &mut b, &complete, right.path(), bytes).await;
    }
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
    let offer = transfer_event(&mut b, None, TransferDirection::In, TransferState::Offered, FILE_WAIT).await;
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
    actual_call(&mut b, &mut a, from, hello_timeout).await;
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
        transfer_event(&mut a, Some(&offer.id), TransferDirection::Out, TransferState::Complete, FILE_WAIT),
        transfer_event(&mut b, Some(&offer.id), TransferDirection::In, TransferState::Complete, FILE_WAIT),
    );
    let saved = right.path().join("stations").join(&b.id).join("files");
    assert_eq!(std::fs::read(saved.join(received.saved_name.unwrap())).unwrap(), content);
    assert_eq!(sent.id, offer.id);
    assert_eq!(
        std::fs::read_dir(&saved).unwrap().flatten().filter(|e| e.path().is_file()).count(),
        1 + usize::from(check_chat_and_file)
    );
    for (root, app) in [(left.path(), &a), (right.path(), &b)] {
        let parked = root.join("stations").join(&app.id).join("file-resume");
        assert_eq!(std::fs::read_dir(parked).unwrap().count(), 0);
    }
    eprintln!("Resumed file verified and acknowledged: {}/{} bytes", sent.bytes_done, p.wire_size);
    a.h.call(AppCommand::Disconnect).await.unwrap();
    tokio::join!(until(&mut a.rx, ModemState::Listening, 120), until(&mut b.rx, ModemState::Listening, 120),);
    eprintln!("Both stations listening again");
}
