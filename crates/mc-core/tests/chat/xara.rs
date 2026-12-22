//! End-to-end chat and files with two real XARA HF hosts on crossed virtual audio.
use super::*;

const LEFT_CALL: &str = "N0AAA";
const RIGHT_CALL: &str = "N0BBB";

fn base_port() -> u16 {
    std::env::var("ION_XARA_LAB_BASE_PORT").map(|value| value.parse().unwrap()).unwrap_or(18500)
}

fn profile(call: &str, control_port: u16) -> StationProfile {
    let mut p = StationProfile::new_existing(call);
    p.modem = ModemTarget::Xara { host: "127.0.0.1".into(), control_port };
    p
}

fn file_directions() -> &'static [bool] {
    match std::env::var("ION_XARA_LAB_FILE_DIRECTION").as_deref() {
        Ok("forward") => &[false],
        Ok("reverse") => &[true],
        Err(std::env::VarError::NotPresent) => &[false, true],
        _ => panic!("ION_XARA_LAB_FILE_DIRECTION must be forward or reverse"),
    }
}

async fn audio_lab() -> (tempfile::TempDir, App, tempfile::TempDir, App) {
    assert_eq!(std::env::var("ION_XARA_LAB").as_deref(), Ok("isolated-audio"));
    let port = base_port();
    let left = tempfile::tempdir().unwrap();
    let right = tempfile::tempdir().unwrap();
    let a = start(&left.path().join("app.db"), left.path(), Some(profile(LEFT_CALL, port))).await;
    let b =
        start(&right.path().join("app.db"), right.path(), Some(profile(RIGHT_CALL, port.checked_add(100).unwrap())))
            .await;
    (left, a, right, b)
}

async fn disconnect(caller: &mut App, listener: &mut App) {
    caller.h.call(AppCommand::Disconnect).await.unwrap();
    tokio::join!(
        until(&mut caller.rx, ModemState::Listening, 120),
        until(&mut listener.rx, ModemState::Listening, 120)
    );
    eprintln!("Both stations listening again");
}

#[tokio::test]
#[ignore = "requires two isolated XARA HF hosts connected by virtual audio"]
async fn xara_audio_loopback() {
    let (_left, mut a, _right, mut b) = audio_lab().await;
    for reverse in [false, true] {
        let (caller, listener, src, dst) =
            if reverse { (&mut b, &mut a, RIGHT_CALL, LEFT_CALL) } else { (&mut a, &mut b, LEFT_CALL, RIGHT_CALL) };
        eprintln!("Calling {src} → {dst}");
        file_lab::actual_call(caller, listener, dst, None).await;
        file_lab::chat_exchange(caller, listener, src, dst).await;
        file_lab::chat_exchange(listener, caller, dst, src).await;
        disconnect(caller, listener).await;
    }
    for (app, peer) in [(&a, RIGHT_CALL), (&b, LEFT_CALL)] {
        let log = history(&app.h, peer).await;
        assert_eq!(log.len(), 4);
        assert_eq!(log.iter().filter(|m| m.direction == "out" && m.state == "delivered").count(), 2);
    }
}

#[tokio::test]
#[ignore = "requires two isolated XARA HF hosts connected by virtual audio"]
async fn xara_file_audio_loopback() {
    let (left, mut a, right, mut b) = audio_lab().await;
    for &reverse in file_directions() {
        let (sender, receiver, source, dest, src, dst) = if reverse {
            (&mut b, &mut a, right.path(), left.path(), RIGHT_CALL, LEFT_CALL)
        } else {
            (&mut a, &mut b, left.path(), right.path(), LEFT_CALL, RIGHT_CALL)
        };
        eprintln!("Calling {src} → {dst}");
        file_lab::actual_call(sender, receiver, dst, None).await;
        // Distinct binary payloads that span multiple file chunks.
        let content = file_lab::binary_payload(1152, if reverse { 0x87654321 } else { 0x12345678 });
        let file = source.join(format!("{src}.bin"));
        std::fs::write(&file, &content).unwrap();
        // At XARA's lower rates a complete file and receipt can take several minutes.
        file_lab::audio_file_with_completion_timeout(sender, receiver, &file, dest, &content, Duration::from_secs(480))
            .await;
        disconnect(sender, receiver).await;
    }
}

#[tokio::test]
#[ignore = "requires two isolated XARA HF hosts connected by virtual audio"]
async fn xara_resume_audio_loopback() {
    recovery_lab(false).await;
}

#[tokio::test]
#[ignore = "requires two isolated XARA HF hosts connected by virtual audio"]
async fn xara_combined_audio_loopback() {
    recovery_lab(true).await;
}

async fn recovery_lab(check_chat_and_file: bool) {
    assert_eq!(std::env::var("ION_XARA_LAB").as_deref(), Ok("isolated-audio"));
    let port = base_port();
    let left = (LEFT_CALL, port);
    let right = (RIGHT_CALL, port.checked_add(100).unwrap());
    for &reverse in file_directions() {
        let (from, to) = if reverse { (right, left) } else { (left, right) };
        file_lab::resume_after_host_loss(from, to, profile, 768, check_chat_and_file, None).await;
    }
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires native XARA and dedicated VB-Audio Cable A and Cable B"]
async fn xara_autostarts_saved_local_modem() {
    let executable = std::env::var("ION_XARA_EXE").expect("absolute path to XARA");
    let root = tempfile::tempdir().unwrap();
    let db = root.path().join("app.db");
    let (control, data) = bind_host_ports().await;
    let port = control.local_addr().unwrap().port();
    drop((control, data));
    let config = root.path().join("xara.conf");
    std::fs::write(&config, "# Dedicated virtual audio lab\n").unwrap();

    let h = spawn_app(Store::open(&db).unwrap(), opts(root.path()));
    let draft = profile(LEFT_CALL, port);
    let CommandOk::Profile(saved) = h.call(AppCommand::SaveProfile { profile: draft }).await.unwrap() else {
        panic!("expected saved profile")
    };
    h.call(AppCommand::SelectProfile { id: Some(saved.id.clone()) }).await.unwrap();
    let args = [
        "--config",
        config.to_str().unwrap(),
        "--call",
        LEFT_CALL,
        "--hf",
        "2300",
        "--audio",
        "wasapi",
        "--capture",
        "CABLE-B Output",
        "--playback",
        "CABLE-A Input",
        "--addr",
        "127.0.0.1",
        "--port",
        &port.to_string(),
        "--kiss-port",
        "off",
    ];
    let launch = mc_core::app::ModemLaunch { executable, args: args.map(String::from).to_vec() };
    h.call(AppCommand::SetModemLaunch {
        id: saved.id.clone(),
        modem: saved.modem.clone(),
        launch: Some(launch.clone()),
    })
    .await
    .unwrap();
    h.call(AppCommand::Shutdown).await.unwrap();
    drop(h);

    let app = start(&db, root.path(), None).await;
    assert_eq!(app.id, saved.id);
    assert!(matches!(
        app.h.call(AppCommand::GetModemLaunch { id: app.id.clone(), modem: saved.modem }).await.unwrap(),
        CommandOk::ModemLaunch { available: true, launch: Some(config) } if config == launch
    ));
    assert!(std::net::TcpListener::bind(("127.0.0.1", port)).is_err());
    app.h.call(AppCommand::Shutdown).await.unwrap();
    drop(app);
    tokio::time::timeout(Duration::from_secs(5), async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the owned XARA process stopped");
}
