//! VARA HF startup contract and end-to-end tests over crossed virtual audio.
use super::*;

const LEFT_CALL: &str = "N0AAA";
const RIGHT_CALL: &str = "N0BBB";

fn profile(call: &str, control_port: u16) -> StationProfile {
    let mut p = StationProfile::new_existing(call);
    p.modem = ModemTarget::VaraHf { host: "127.0.0.1".into(), control_port };
    p
}

#[tokio::test]
async fn vara_hf_connects_without_a_registered_callsign_event() {
    test_vara_hf_startup(false).await;
}

#[tokio::test]
async fn vara_hf_waits_for_an_active_link_to_end_during_reattach() {
    test_vara_hf_startup(true).await;
}

async fn test_vara_hf_startup(old_link: bool) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let (control, data) = bind_host_ports().await;
    let port = control.local_addr().unwrap().port();
    let (shutdown, hold) = tokio::sync::oneshot::channel();
    let contract = tokio::spawn(async move {
        let (control, _) = control.accept().await.unwrap();
        let (_data, _) = data.accept().await.unwrap();
        let (read, mut write) = control.into_split();
        let mut lines = BufReader::new(read).split(b'\r');
        let mut commands = vec![("ABORT", "OK\r")];
        if old_link {
            commands.push(("MYCALL N0AAA", "WRONG\r"));
        }
        commands.extend([
            ("MYCALL N0AAA", "OK\r"),
            ("CHAT ON", "BUSY ON\rOK\rBUSY OFF\r"),
            ("LISTEN OFF", "OK\r"),
            ("BW2300", "OK\r"),
            ("LISTEN ON", "OK\r"),
        ]);
        for (command, response) in commands {
            let line = lines.next_segment().await.unwrap().unwrap();
            assert_eq!(line, command.as_bytes());
            write.write_all(response.as_bytes()).await.unwrap();
            if response == "WRONG\r" {
                // The radio link is still ending after ABORT's immediate OK.
                assert!(tokio::time::timeout(Duration::from_millis(100), lines.next_segment()).await.is_err());
                write.write_all(b"DISCONNECTED\r").await.unwrap();
            }
        }
        hold.await.unwrap();
    });

    let root = tempfile::tempdir().unwrap();
    let app = start(&root.path().join("app.db"), root.path(), Some(profile("N0AAA", port))).await;
    let CommandOk::Snapshot(snapshot) = app.h.call(AppCommand::Snapshot).await.unwrap() else {
        panic!("expected snapshot")
    };
    let caps = snapshot.modem_capabilities[&app.id];
    assert!(caps.connected_chat && caps.files);
    assert!(!caps.broadcast && !caps.tune && !caps.telemetry && !caps.encryption && !caps.busy_control);
    shutdown.send(()).unwrap();
    contract.await.unwrap();
}

async fn audio_lab() -> (tempfile::TempDir, App, tempfile::TempDir, App) {
    assert_eq!(std::env::var("ION_VARA_HF_LAB").as_deref(), Ok("isolated-audio"));
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let left_app = start(&left.path().join("app.db"), left.path(), Some(profile(LEFT_CALL, 18300))).await;
    let right_app = start(&right.path().join("app.db"), right.path(), Some(profile(RIGHT_CALL, 18400))).await;
    (left, left_app, right, right_app)
}

#[tokio::test]
#[ignore = "requires two isolated VARA HF hosts connected by virtual audio"]
async fn vara_hf_audio_loopback() {
    let (_left, mut left_app, _right, mut right_app) = audio_lab().await;
    for reverse in [false, true] {
        let (caller, listener, src, dst) = if reverse {
            (&mut right_app, &mut left_app, RIGHT_CALL, LEFT_CALL)
        } else {
            (&mut left_app, &mut right_app, LEFT_CALL, RIGHT_CALL)
        };
        eprintln!("Calling {src} → {dst}");
        caller.h.call(AppCommand::Call { peer: dst.into() }).await.unwrap();
        until(&mut caller.rx, ModemState::Connected, 120).await;
        until(&mut listener.rx, ModemState::Connected, 120).await;
        exchange(caller, listener, src, dst).await;
        exchange(listener, caller, dst, src).await;
        caller.h.call(AppCommand::Disconnect).await.unwrap();
        until(&mut caller.rx, ModemState::Listening, 120).await;
        until(&mut listener.rx, ModemState::Listening, 120).await;
    }
    for (app, peer) in [(&left_app, RIGHT_CALL), (&right_app, LEFT_CALL)] {
        let log = history(&app.h, peer).await;
        assert_eq!(log.len(), 4);
        assert_eq!(log.iter().filter(|m| m.direction == "out" && m.state == "delivered").count(), 2);
    }
}

#[tokio::test]
#[ignore = "requires two isolated VARA HF hosts connected by virtual audio"]
async fn vara_hf_file_audio_loopback() {
    let (left, mut left_app, right, mut right_app) = audio_lab().await;
    for reverse in [false, true] {
        let (caller, listener, source, dest, src, dst) = if reverse {
            (&mut right_app, &mut left_app, right.path(), left.path(), RIGHT_CALL, LEFT_CALL)
        } else {
            (&mut left_app, &mut right_app, left.path(), right.path(), LEFT_CALL, RIGHT_CALL)
        };
        eprintln!("Calling {src} → {dst}");
        caller.h.call(AppCommand::Call { peer: dst.into() }).await.unwrap();
        until(&mut caller.rx, ModemState::Connected, 120).await;
        until(&mut listener.rx, ModemState::Connected, 120).await;

        // Use distinct incompressible payloads spanning multiple file chunks.
        let mut word = if reverse { 0x87654321_u32 } else { 0x12345678 };
        let content: Vec<u8> = (0..1152)
            .map(|_| {
                word ^= word << 13;
                word ^= word >> 17;
                word ^= word << 5;
                word as u8
            })
            .collect();
        let file = source.join(format!("{src}.bin"));
        std::fs::write(&file, &content).unwrap();
        audio_file(caller, listener, &file, dest, &content).await;
        caller.h.call(AppCommand::Disconnect).await.unwrap();
        until(&mut caller.rx, ModemState::Listening, 120).await;
        until(&mut listener.rx, ModemState::Listening, 120).await;
        eprintln!("Both stations listening again");
    }
}

#[tokio::test]
#[ignore = "requires two isolated VARA HF hosts connected by virtual audio"]
async fn vara_hf_resume_audio_loopback() {
    assert_eq!(std::env::var("ION_VARA_HF_LAB").as_deref(), Ok("isolated-audio"));
    let (left, right) = ((LEFT_CALL, 18300), (RIGHT_CALL, 18400));
    for (from, to) in [(left, right), (right, left)] {
        file_lab::resume_after_host_loss(from, to, profile, 1152).await;
    }
}

async fn exchange(from: &mut App, to: &mut App, sender: &str, recipient: &str) {
    let text = format!("VARA HF from {sender} to {recipient}\n73 · café");
    let sent = send(&from.h, recipient, &text).await.unwrap();
    let received = message(&mut to.rx, None, 120).await;
    assert_eq!(received.body, text);
    assert_eq!(received.id, sent.id);
    let states = states_of(&mut from.rx, &sent.id, "delivered", 120).await;
    eprintln!("{sender} → {recipient} {}: {states:?}", sent.id);
}
