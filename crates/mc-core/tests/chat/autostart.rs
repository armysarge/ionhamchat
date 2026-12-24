use super::*;
use mc_core::app::ModemLaunch;

#[tokio::test]
#[ignore = "requires VARA HF, VB-Audio cables, and the lab's virtual COM7"]
async fn vara_autostarts_saved_local_modem() {
    let source = PathBuf::from(std::env::var_os("ION_VARA_DIR").expect("VARA HF installation directory"));
    let root = tempfile::tempdir().unwrap();
    let modem = root.path().join("vara");
    std::fs::create_dir(&modem).unwrap();
    for file in ["VARA.exe", "Data.dat", "VARAHF500.dat", "VARAHF2300.dat", "VARAHF2750.dat"] {
        std::fs::copy(source.join(file), modem.join(file)).unwrap();
    }
    let port = 18300;
    let control = std::net::TcpListener::bind(("127.0.0.1", port)).expect("VARA lab command port available");
    let data = std::net::TcpListener::bind(("127.0.0.1", port + 1)).expect("VARA lab data port available");
    drop((control, data));
    let ini = format!(
        "[Soundcard]\nInput Device Name=CABLE-B Output (VB-Audio Cable \nOutput Device Name=CABLE Input (VB-Audio Virtual C\nChannel=0\n\
         [PTT]\nRig=0\nPTTPort=COM7\nCATPort=COM7\nRTS=0\nDTR=0\nVia=0\n\
         [Setup]\nTCP Command Port={port}\nRA-Board PTT=0\nUpdates=0\nCW ID=0\nATU=0\nEnable KISS=0\n\
         [Log]\nEnable SysLog=0\nCommandsLog=1\n"
    );
    std::fs::write(modem.join("VARA.ini"), ini).unwrap();
    let mut profile = StationProfile::new_existing("N0AAA");
    profile.modem = ModemTarget::VaraHf {
        host: "127.0.0.1".into(),
        control_port: port,
        kiss_port: 8100,
        spectrum: Default::default(),
    };
    let launch = ModemLaunch { executable: modem.join("VARA.exe").to_str().unwrap().into(), args: vec![] };
    check(root.path(), port, profile, launch).await;
}

#[tokio::test]
#[ignore = "requires native Data2G and VB-Audio cables"]
async fn data2g_autostarts_saved_local_modem() {
    let executable = std::env::var("ION_DATA2G_EXE").expect("absolute path to data2g-host.exe");
    let root = tempfile::tempdir().unwrap();
    let (control, data) = bind_host_ports().await;
    let port = control.local_addr().unwrap().port();
    let kiss = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let kiss_port = kiss.local_addr().unwrap().port();
    drop((control, data, kiss));
    let config = root.path().join("data2g.conf");
    std::fs::write(&config, "").unwrap();
    let args = [
        "--config",
        config.to_str().unwrap(),
        "--mycall",
        "N0AAA",
        "--listen",
        "127.0.0.1",
        "--command-port",
        &port.to_string(),
        "--kiss-port",
        &kiss_port.to_string(),
        "--no-rig",
        "--no-tci",
        "--ptt-method",
        "vox",
        "--input-device",
        "CABLE-B Output",
        "--output-device",
        "CABLE-A Input",
    ];
    let mut profile = StationProfile::new_existing("N0AAA");
    profile.modem = ModemTarget::Data2g {
        host: "127.0.0.1".into(),
        control_port: port,
        kiss_port: 8100,
        spectrum: Default::default(),
    };
    let launch = ModemLaunch { executable, args: args.map(String::from).to_vec() };
    check(root.path(), port, profile, launch).await;
}

pub(super) async fn check(root: &Path, port: u16, draft: StationProfile, launch: ModemLaunch) {
    let db = root.join("app.db");
    let h = spawn_app(Store::open(&db).unwrap(), opts(root));
    let CommandOk::Profile(saved) = h.call(AppCommand::SaveProfile { profile: draft }).await.unwrap() else {
        panic!("expected saved profile")
    };
    h.call(AppCommand::SelectProfile { id: Some(saved.id.clone()) }).await.unwrap();
    h.call(AppCommand::SetModemLaunch {
        id: saved.id.clone(),
        modem: saved.modem.clone(),
        launch: Some(launch.clone()),
    })
    .await
    .unwrap();
    h.call(AppCommand::Shutdown).await.unwrap();
    drop(h);

    let h = spawn_app(Store::open(&db).unwrap(), opts(root));
    let mut rx = h.subscribe();
    let CommandOk::Snapshot(snapshot) = h.call(AppCommand::Snapshot).await.unwrap() else {
        panic!("expected station snapshot")
    };
    assert_eq!(snapshot.active_profile_id.as_ref(), Some(&saved.id));
    until(&mut rx, ModemState::Listening, 35).await;
    assert!(matches!(
        h.call(AppCommand::GetModemLaunch { id: saved.id, modem: saved.modem }).await.unwrap(),
        CommandOk::ModemLaunch { available: true, launch: Some(config) } if config == launch
    ));
    h.call(AppCommand::Shutdown).await.unwrap();
    drop(h);
    tokio::time::timeout(Duration::from_secs(5), async {
        while tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the owned modem process stopped");
}
