//! End-to-end chat with two real XARA HF hosts on crossed virtual audio.
use super::*;

#[tokio::test]
#[ignore = "requires two isolated XARA HF hosts connected by virtual audio"]
async fn xara_audio_loopback() {
    assert_eq!(std::env::var("ION_XARA_LAB").as_deref(), Ok("isolated-audio"));
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let profile = |call, control_port| {
        let mut p = StationProfile::new_existing(call);
        p.modem = ModemTarget::Xara { host: "127.0.0.1".into(), control_port };
        p
    };
    let mut a = start(&left.path().join("app.db"), left.path(), Some(profile("N0AAA", 18500))).await;
    let mut b = start(&right.path().join("app.db"), right.path(), Some(profile("N0BBB", 18600))).await;
    for reverse in [false, true] {
        let (caller, listener, src, dst) =
            if reverse { (&mut b, &mut a, "N0BBB", "N0AAA") } else { (&mut a, &mut b, "N0AAA", "N0BBB") };
        eprintln!("Calling {src} → {dst}");
        file_lab::actual_call(caller, listener, dst, None).await;
        file_lab::chat_exchange(caller, listener, src, dst).await;
        file_lab::chat_exchange(listener, caller, dst, src).await;
        caller.h.call(AppCommand::Disconnect).await.unwrap();
        tokio::join!(
            until(&mut caller.rx, ModemState::Listening, 120),
            until(&mut listener.rx, ModemState::Listening, 120)
        );
        eprintln!("Both stations listening again");
    }
    for (app, peer) in [(&a, "N0BBB"), (&b, "N0AAA")] {
        let log = history(&app.h, peer).await;
        assert_eq!(log.len(), 4);
        assert_eq!(log.iter().filter(|m| m.direction == "out" && m.state == "delivered").count(), 2);
    }
}
