//! Shared assertions for file transfer over a real modem link.
use super::*;
use mc_core::app::files::{TransferDirection, TransferState, TransferView};
use mc_core::files::PhotoSize;

pub(super) async fn transfer_event(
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

pub(super) async fn audio_file(sender: &mut App, receiver: &mut App, src: &Path, dst: &Path, content: &[u8]) {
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
