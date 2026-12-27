//! What Aether HF does unlike VARA HF, whose commands it takes. What the two
//! share is tested with the other modems (everyone.rs, relay.rs, spectrum.rs).
use super::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// An Aether that answers `WRONG` to commands starting with one of `refused`.
async fn aether(refused: &'static [&'static str]) -> StationProfile {
    let (control, data) = bind_host_ports().await;
    let control_port = control.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (read, mut write) = control.accept().await.unwrap().0.into_split();
        let _data = data.accept().await.unwrap();
        write.write_all(b"BUFFER 0\r").await.unwrap();
        let mut lines = BufReader::new(read).split(b'\r');
        while let Ok(Some(line)) = lines.next_segment().await {
            let cmd = String::from_utf8(line).unwrap();
            let answer = match cmd.as_str() {
                c if refused.iter().any(|r| c.starts_with(r)) => "WRONG\r",
                "TUNE ?" => "TUNE -6\r",
                _ => "OK\r",
            };
            write.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    let mut p = StationProfile::new_existing("ZS6ABC");
    p.modem = ModemTarget::Aether {
        host: "127.0.0.1".into(),
        control_port,
        kiss_port: 8100,
        spectrum: mc_core::profile::SpectrumSource::Off,
    };
    p
}

/// Aether FM has no bandwidth to set and refuses the command.
#[tokio::test]
async fn aether_fm_is_refused_with_a_reason() {
    let p = aether(&["BW"]).await;
    let root = tempfile::tempdir().unwrap();
    let h = spawn_app(Store::open(&root.path().join("app.db")).unwrap(), opts(root.path()));
    let mut rx = h.subscribe();
    let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() else { panic!() };
    h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
    let why = loop {
        if let AppEvent::ModemState { state: ModemState::Faulted, detail } = next(&mut rx, 15).await {
            break format!("{detail:?}");
        }
    };
    assert!(why.contains("not yet with Aether FM") && why.contains("Retry"), "{why}");
}

/// A callsign Aether cannot put on the air is named as the reason.
#[tokio::test]
async fn a_call_to_a_long_callsign_says_why_it_failed() {
    let p = aether(&["CONNECT ZS6ABC VK2/ZS6ABC"]).await;
    let root = tempfile::tempdir().unwrap();
    let mut app = start(&root.path().join("app.db"), root.path(), Some(p)).await;
    app.h.call(AppCommand::Call { peer: "VK2/ZS6ABC".into() }).await.unwrap();
    let why = loop {
        if let AppEvent::CallFailed { reason, .. } = next(&mut app.rx, 15).await {
            break reason;
        }
    };
    assert!(why.contains("Aether HF cannot call VK2/ZS6ABC") && why.contains("at most 9 characters"), "{why}");
}

/// Aether stops its carrier after 10 seconds, so Tune is not shown on for longer.
#[tokio::test]
async fn tune_ends_when_aethers_carrier_does() {
    let p = aether(&[]).await;
    let root = tempfile::tempdir().unwrap();
    let mut app = start(&root.path().join("app.db"), root.path(), Some(p)).await;
    app.h.call(AppCommand::Tune { on: true }).await.unwrap();
    let ends = loop {
        if let AppEvent::Tune { tune } = next(&mut app.rx, 15).await {
            if tune.active {
                break tune.ends_utc.unwrap();
            }
        }
    };
    let left = chrono::DateTime::parse_from_rfc3339(&ends).unwrap().to_utc() - chrono::Utc::now();
    assert!(left <= chrono::Duration::seconds(10), "{left}");
    app.h.call(AppCommand::Tune { on: false }).await.unwrap();
}

/// The control ports of two real Aether programs joined by Aether's own
/// simulated channel, each with its KISS port 10 above.
fn sim_ports() -> (u16, u16) {
    let ports = std::env::var("ION_EVERYONE_PORTS").unwrap_or("18300,18400".into());
    let (a, b) = ports.split_once(',').expect("two control ports");
    (a.parse().unwrap(), b.parse().unwrap())
}

fn profile(call: &str, control_port: u16) -> StationProfile {
    let mut p = StationProfile::new_existing(call);
    p.modem = ModemTarget::Aether {
        host: "127.0.0.1".into(),
        control_port,
        kiss_port: control_port + 10,
        spectrum: Default::default(),
    };
    p
}

/// Calls, chat and files both ways, and Tune.
#[tokio::test]
#[ignore = "requires two isolated Aether HF hosts joined by its simulated channel"]
async fn aether_sim_loopback() {
    let (a_port, b_port) = sim_ports();
    let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut a = start(&left.path().join("app.db"), left.path(), Some(profile("K1ABC", a_port))).await;
    let mut b = start(&right.path().join("app.db"), right.path(), Some(profile("W2XYZ", b_port))).await;
    for reverse in [false, true] {
        let (from, to, src, dst, source, dest) = if reverse {
            (&mut b, &mut a, "W2XYZ", "K1ABC", right.path(), left.path())
        } else {
            (&mut a, &mut b, "K1ABC", "W2XYZ", left.path(), right.path())
        };
        eprintln!("Calling {src} → {dst}");
        file_lab::actual_call(from, to, dst, None).await;
        file_lab::chat_exchange(from, to, src, dst).await;
        file_lab::chat_exchange(to, from, dst, src).await;
        let content = file_lab::binary_payload(4096, if reverse { 0x87654321 } else { 0x12345678 });
        let file = source.join(format!("{src}.bin"));
        std::fs::write(&file, &content).unwrap();
        file_lab::audio_file(from, to, &file, dest, &content).await;
        from.h.call(AppCommand::Disconnect).await.unwrap();
        tokio::join!(until(&mut from.rx, ModemState::Listening, 120), until(&mut to.rx, ModemState::Listening, 120));
    }
    a.h.call(AppCommand::Tune { on: true }).await.unwrap();
    let mut on_air = tokio::time::Instant::now();
    for on in [true, false] {
        // It waits for a clear channel first.
        while !matches!(next(&mut a.rx, 40).await, AppEvent::Tune { tune } if tune.active == on) {}
        if on {
            on_air = tokio::time::Instant::now();
        }
    }
    let lasted = on_air.elapsed();
    eprintln!("Tune ended by itself after {:.1} s", lasted.as_secs_f32());
    assert!(lasted <= Duration::from_secs(12), "{lasted:?}");
}

/// A file goes on from its saved offset after both programs lost their modem.
#[tokio::test]
#[ignore = "requires two isolated Aether HF hosts joined by its simulated channel"]
async fn aether_sim_resume() {
    let (a, b) = sim_ports();
    file_lab::resume_after_host_loss(("K1ABC", a), ("W2XYZ", b), profile, 16384, false, None).await;
}
