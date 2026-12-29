//! CQ, beacons and broadcasts on Data2G, VARA HF, XARA and Aether HF: one test for
//! all four, against a modem that answers and reports as each of them does.
use super::vara_hf::snapshot;
use super::*;
use mc_core::app::{BroadcastKind, BroadcastOutcome, HeardStation};
use mc_core::profile::SpectrumSource;
use mercury_adapter::kiss::{encode, Decoder, KissFrame};
use mercury_adapter::sound::SoundInputs;
use mercury_adapter::ModemDriver;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

const MODEMS: [ModemDriver; 4] = [ModemDriver::Data2g, ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Aether];

/// The transmit level set in the modem, which nothing may change.
const OWN_LEVEL: &str = "-7";

/// The KISS command for a payload to everyone. Data2G's names the port it
/// opened for us, here 3.
fn kiss_command(driver: ModemDriver) -> u8 {
    if driver == ModemDriver::Data2g {
        0x30
    } else {
        0x02
    }
}

/// How the modem shows a transmission nobody called for: VARA HF and XARA say
/// PENDING around a CQ, Data2G and Aether HF do not.
fn cq_sent(driver: ModemDriver) -> &'static str {
    if matches!(driver, ModemDriver::Data2g | ModemDriver::Aether) {
        "PTT ON\rPTT OFF\r"
    } else {
        "PENDING\rPTT ON\rPTT OFF\rCANCELPENDING\r"
    }
}

/// A modem's three ports.
pub(super) struct Modem {
    pub(super) app: App,
    /// Lines the modem says on its control port, unasked.
    says: mpsc::Sender<String>,
    commands: mpsc::UnboundedReceiver<String>,
    /// Frames the modem heard, and frames the app gave it to send.
    hears: mpsc::Sender<KissFrame>,
    sent: mpsc::UnboundedReceiver<KissFrame>,
    _root: tempfile::TempDir,
}

async fn control(
    listener: TcpListener,
    driver: ModemDriver,
    bcast_open: &'static str,
    log: mpsc::UnboundedSender<String>,
    mut says: mpsc::Receiver<String>,
) {
    let (read, mut write) = listener.accept().await.unwrap().0.into_split();
    let mut lines = BufReader::new(read).split(b'\r');
    loop {
        let line = tokio::select! {
            said = says.recv() => {
                let Some(said) = said else { return };
                write.write_all(said.as_bytes()).await.unwrap();
                continue;
            }
            line = lines.next_segment() => line.unwrap(),
        };
        let Some(line) = line else { return };
        let cmd = String::from_utf8(line).unwrap();
        let answer = match cmd.as_str() {
            "ABORT" if driver == ModemDriver::Data2g => "DISCONNECTED ABORT\rOK\r".to_string(),
            "BCAST OPEN IONHAMCHAT" if driver == ModemDriver::Data2g => bcast_open.into(),
            "BUFFER" => "BUFFER 0\r".into(),
            _ if cmd.starts_with("BCAST") => "WRONG\r".into(),
            // Aether HF says REGISTERED only once a link is up.
            _ if cmd.starts_with("MYCALL ") && driver == ModemDriver::Aether => "OK\r".into(),
            _ if cmd.starts_with("MYCALL ") => format!("OK\rREGISTERED {}\r", &cmd[7..]),
            _ if cmd.starts_with("CQFRAME ") => format!("OK\r{}", cq_sent(driver)),
            "TUNE ?" if driver != ModemDriver::Data2g => format!("TUNE {OWN_LEVEL}\r"),
            "TUNE OFF" => "OK\rPTT OFF\r".into(),
            _ if cmd.starts_with("TUNE ") => "OK\rPTT ON\r".into(),
            _ => "OK\r".into(),
        };
        let _ = log.send(cmd);
        write.write_all(answer.as_bytes()).await.unwrap();
    }
}

async fn kiss(listener: TcpListener, sent: mpsc::UnboundedSender<KissFrame>, mut hears: mpsc::Receiver<KissFrame>) {
    let (mut read, mut write) = listener.accept().await.unwrap().0.into_split();
    let mut decoder = Decoder::default();
    let mut buf = [0u8; 1024];
    loop {
        tokio::select! {
            frame = hears.recv() => {
                let Some(f) = frame else { return };
                write.write_all(&encode(f.cmd, &f.payload)).await.unwrap();
            }
            n = read.read(&mut buf) => {
                let n = n.unwrap_or(0);
                if n == 0 {
                    return;
                }
                for f in decoder.push(&buf[..n]) {
                    let _ = sent.send(f);
                }
            }
        }
    }
}

async fn modem_answering(driver: ModemDriver, bcast_open: &'static str) -> Modem {
    modem_showing(driver, bcast_open, SpectrumSource::Off, None).await
}

/// One with its spectrum from `spectrum`, whose sound inputs open as `inputs` says.
pub(super) async fn modem_showing(
    driver: ModemDriver,
    bcast_open: &'static str,
    spectrum: SpectrumSource,
    inputs: Option<SoundInputs>,
) -> Modem {
    let (control_port, data) = bind_host_ports().await;
    let port = control_port.local_addr().unwrap().port();
    let kiss_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let kiss_port = kiss_listener.local_addr().unwrap().port();
    let (says, says_rx) = mpsc::channel(8);
    let (log, commands) = mpsc::unbounded_channel();
    let (hears, hears_rx) = mpsc::channel(8);
    let (sent_tx, sent) = mpsc::unbounded_channel();
    tokio::spawn(control(control_port, driver, bcast_open, log, says_rx));
    tokio::spawn(async move {
        let _data = data.accept().await.unwrap();
        std::future::pending::<()>().await
    });
    tokio::spawn(kiss(kiss_listener, sent_tx, hears_rx));
    let host = "127.0.0.1".to_string();
    let mut p = StationProfile::new_existing("ZS6ABC");
    p.modem = match driver {
        ModemDriver::Data2g => ModemTarget::Data2g { host, control_port: port, kiss_port, spectrum },
        ModemDriver::VaraHf => ModemTarget::VaraHf { host, control_port: port, kiss_port, spectrum },
        ModemDriver::Xara => ModemTarget::Xara { host, control_port: port, kiss_port, spectrum },
        ModemDriver::Aether => ModemTarget::Aether { host, control_port: port, kiss_port, spectrum },
        ModemDriver::Mercury => panic!("Mercury has tests of its own"),
    };
    let root = tempfile::tempdir().unwrap();
    let options = AppOptions { sound_inputs: inputs, ..opts(root.path()) };
    let app = start_with_options(&root.path().join("app.db"), options, Some(p)).await;
    Modem { app, says, commands, hears, sent, _root: root }
}

async fn modem(driver: ModemDriver) -> Modem {
    modem_answering(driver, "BCAST PORT 3\r").await
}

impl Modem {
    async fn wait<T>(&mut self, what: &str, f: impl Fn(&AppEvent) -> Option<T>) -> T {
        let end = tokio::time::Instant::now() + common::secs(10);
        loop {
            let ev = tokio::time::timeout_at(end, self.app.rx.recv()).await.unwrap_or_else(|_| panic!("no {what}"));
            if let Some(found) = f(&ev.unwrap().event) {
                return found;
            }
        }
    }

    async fn outcome(&mut self, want: BroadcastKind) -> BroadcastOutcome {
        self.wait("outcome", |e| match e {
            AppEvent::Broadcast { kind, outcome } if *kind == want && *outcome != BroadcastOutcome::Submitted => {
                Some(outcome.clone())
            }
            _ => None,
        })
        .await
    }

    async fn heard(&mut self) -> HeardStation {
        self.wait("heard station", |e| match e {
            AppEvent::Heard { station } => Some(station.clone()),
            _ => None,
        })
        .await
    }

    async fn say(&self, lines: &str) {
        self.says.send(lines.into()).await.unwrap();
    }

    async fn frame_sent(&mut self) -> KissFrame {
        tokio::time::timeout(common::secs(10), self.sent.recv()).await.expect("a frame in time").unwrap()
    }
}

/// `TUNE <dB>` also sets the level of everything VARA HF and XARA send later,
/// so Tune gives them back the level they say they have.
#[tokio::test]
async fn tune_keys_the_modem_at_its_own_level() {
    for driver in [ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Aether] {
        let mut m = modem(driver).await;
        let snap = snapshot(&m.app.h).await;
        assert_eq!(snap.tune.supported, Some(true), "{driver:?}");
        while m.commands.try_recv().is_ok() {}
        m.app.h.call(AppCommand::Tune { on: true }).await.unwrap();
        // It may wait for a clear channel first.
        m.wait("Tune on", |e| matches!(e, AppEvent::Tune { tune } if tune.active).then_some(())).await;
        let err = m.app.h.call(AppCommand::SetTuneLevel { dbfs: -20.0 }).await.unwrap_err();
        assert!(matches!(&err, AppError::Conflict { message } if message.contains("in the modem")), "{err:?}");
        m.app.h.call(AppCommand::Tune { on: false }).await.unwrap();
        m.wait("Tune off", |e| matches!(e, AppEvent::Tune { tune } if !tune.active).then_some(())).await;
        let mut sent = Vec::new();
        while let Ok(c) = m.commands.try_recv() {
            sent.push(c);
        }
        assert_eq!(sent, ["TUNE ?", "TUNE -7", "TUNE OFF"], "{driver:?}");
    }
}

#[tokio::test]
async fn a_modem_without_tune_says_so() {
    let mut m = modem(ModemDriver::Data2g).await;
    assert_eq!(snapshot(&m.app.h).await.tune.supported, Some(false));
    let err = m.app.h.call(AppCommand::Tune { on: true }).await.unwrap_err();
    assert!(matches!(&err, AppError::Conflict { message } if message.contains("Data2G has no command")), "{err:?}");
    while let Ok(c) = m.commands.try_recv() {
        assert!(!c.starts_with("TUNE"), "{c}");
    }
}

#[tokio::test]
async fn a_cq_goes_out_and_is_seen_to_go_out() {
    for driver in MODEMS {
        let mut m = modem(driver).await;
        m.app.h.call(AppCommand::SendCq).await.unwrap();
        assert_eq!(m.outcome(BroadcastKind::Cq).await, BroadcastOutcome::Transmitted, "{driver:?}");
        let mut sent = Vec::new();
        while let Ok(c) = m.commands.try_recv() {
            sent.push(c);
        }
        assert_eq!(sent.last().map(String::as_str), Some("CQFRAME ZS6ABC 2300"), "{driver:?}: {sent:?}");
        // Without CHAT ON, VARA HF and XARA keep the CQs they hear to themselves.
        assert!(sent.iter().any(|c| c == "CHAT ON"), "{driver:?}: {sent:?}");
    }
}

/// The window shows that the radio is on the air from two things, with every
/// modem: the PTT line at once, and the rig view that says the same a moment
/// later. The rig view alone takes it back when the modem is lost.
#[tokio::test]
async fn the_window_learns_when_the_radio_is_keyed() {
    for driver in MODEMS {
        let mut m = modem(driver).await;
        for on in [true, false] {
            m.say(if on { "PTT ON\r" } else { "PTT OFF\r" }).await;
            let line = if on { "PTT on" } else { "PTT off" };
            let what = format!("{line} from {driver:?}");
            m.wait(&what, |e| match e {
                AppEvent::Activity { entry } => (entry.kind == "ptt").then(|| entry.text.clone()),
                _ => None,
            })
            .await
            .eq(line)
            .then_some(())
            .expect(&what);
            m.wait(&what, |e| matches!(e, AppEvent::Rig { rig } if rig.modem_keyed == on).then_some(())).await;
        }
        m.say("PTT ON\r").await;
        m.wait("keyed", |e| matches!(e, AppEvent::Rig { rig } if rig.modem_keyed).then_some(())).await;
        // Its control connection is gone: no PTT OFF can come.
        m.says = mpsc::channel(1).0;
        m.wait("no longer keyed", |e| matches!(e, AppEvent::Rig { rig } if !rig.modem_keyed).then_some(())).await;
    }
}

/// Connecting when a station is next heard, on every modem: its CQ starts the
/// call that delivers what is queued for it.
#[tokio::test]
async fn a_cq_heard_calls_the_station_waited_for() {
    for driver in MODEMS {
        let mut m = modem(driver).await;
        send(&m.app.h, "W1AW", "hello").await.unwrap();
        m.app.h.call(AppCommand::SetAutoConnect { peer: "W1AW".into(), on: true }).await.unwrap();
        m.say("CQFRAME W1AW 500\r").await;
        let call = async {
            loop {
                let c = m.commands.recv().await.unwrap();
                if c.starts_with("CONNECT ") {
                    return c;
                }
            }
        };
        let call = tokio::time::timeout(common::secs(15), call).await;
        assert_eq!(call.as_deref(), Ok("CONNECT ZS6ABC W1AW"), "{driver:?}");
    }
}

#[tokio::test]
async fn a_cq_heard_lists_its_station() {
    for driver in MODEMS {
        let mut m = modem(driver).await;
        if driver == ModemDriver::Data2g {
            m.say("CQFRAME W1AW 500\r").await;
        } else {
            m.say("SN 7.5\rCQFRAME W1AW 500\r").await;
        }
        let s = m.heard().await;
        assert_eq!((s.callsign.as_str(), s.bandwidth.as_deref()), ("W1AW", Some("500")), "{driver:?}");
        if driver != ModemDriver::Data2g {
            let snr = m
                .wait("S/N", |e| match e {
                    AppEvent::HeardUpdated { station } => station.snr.clone(),
                    _ => None,
                })
                .await;
            assert_eq!(snr.value, 7.5, "{driver:?}");
        }
    }
}

#[tokio::test]
async fn a_beacon_goes_out_and_is_heard_by_another_modem_of_the_kind() {
    for driver in MODEMS {
        let mut m = modem(driver).await;
        m.app.h.call(AppCommand::SendBeaconNow).await.unwrap();
        let beacon = m.frame_sent().await;
        assert_eq!(beacon.cmd, kiss_command(driver), "{driver:?}");
        m.say("PTT ON\rPTT OFF\r").await;
        assert_eq!(m.outcome(BroadcastKind::Beacon).await, BroadcastOutcome::Transmitted, "{driver:?}");

        let mut other = modem(driver).await;
        other.hears.send(beacon).await.unwrap();
        let s = other.heard().await;
        assert_eq!(s.callsign, "ZS6ABC", "{driver:?}");
        assert!(matches!(s.source, Some(mc_core::app::HeardSource::Beacon)), "{driver:?}: {:?}", s.source);
    }
}

/// Whatever modem sends it, a beacon carries where the GPS says the station is.
#[tokio::test]
async fn a_beacon_carries_the_locator_of_the_gps() {
    let phone = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let source =
        mc_core::app::GpsSource::Network { host: "127.0.0.1".into(), port: phone.local_addr().unwrap().port() };
    for driver in MODEMS {
        let mut m = modem(driver).await;
        m.app.h.call(AppCommand::SetGps { source: source.clone(), chars: 6 }).await.unwrap();
        m.app.h.call(AppCommand::SetGpsOn { on: true }).await.unwrap();
        let (mut line, _) = phone.accept().await.unwrap();
        line.write_all(b"$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A\r\n").await.unwrap();
        m.wait("a position", |e| matches!(e, AppEvent::Gps { gps } if gps.locator.is_some()).then_some(())).await;
        m.app.h.call(AppCommand::SendBeaconNow).await.unwrap();
        let beacon = m.frame_sent().await;
        let mut other = modem(driver).await;
        other.hears.send(beacon).await.unwrap();
        assert_eq!(other.heard().await.grid.as_deref(), Some("JN58sc"), "{driver:?}");
    }
}

#[tokio::test]
async fn a_message_to_everyone_goes_out_and_is_listed() {
    for driver in MODEMS {
        let mut m = modem(driver).await;
        m.app.h.call(AppCommand::SendBroadcastMessage { text: "net at 18:00".into() }).await.unwrap();
        let mut frame = m.frame_sent().await;
        assert_eq!((frame.cmd, frame.payload.as_slice()), (kiss_command(driver), &b"ZS6ABC: net at 18:00"[..]));
        m.say("PTT ON\rPTT OFF\r").await;
        assert_eq!(m.outcome(BroadcastKind::Message).await, BroadcastOutcome::Transmitted, "{driver:?}");

        // Another program's KISS port is not ours to read.
        let foreign = KissFrame { cmd: 0x50, payload: b"W1AW: not for us".to_vec() };
        m.hears.send(foreign).await.unwrap();
        frame.payload = b"W1AW: hello all".to_vec();
        m.hears.send(frame).await.unwrap();
        let (call, text) = m
            .wait("broadcast", |e| match e {
                AppEvent::BroadcastHeard { broadcast: b } => Some((b.callsign.clone(), b.message.clone())),
                _ => None,
            })
            .await;
        assert_eq!((call.as_str(), text.as_str()), ("W1AW", "hello all"), "{driver:?}");
    }
}

/// Data2G names the S/N of a broadcast on its control port, before the frame.
#[tokio::test]
async fn data2g_gives_a_broadcast_its_snr() {
    let mut m = modem(ModemDriver::Data2g).await;
    m.say("BCAST 3 HEARD -2.5\r").await;
    m.hears.send(KissFrame { cmd: 0x30, payload: b"W1AW: hello all".to_vec() }).await.unwrap();
    let (snr, mode) = m
        .wait("S/N", |e| match e {
            AppEvent::BroadcastHeard { broadcast: b } => b.snr.as_ref().map(|s| (s.value, b.mode.clone())),
            _ => None,
        })
        .await;
    assert_eq!((snr, mode.as_deref()), (-2.5, Some("Data2G")));
}

/// An older Data2G, or one with every port taken: calls and CQ still work.
#[tokio::test]
async fn data2g_without_a_broadcast_port_still_calls_cq() {
    let mut m = modem_answering(ModemDriver::Data2g, "WRONG\r").await;
    let e = m.app.h.call(AppCommand::SendBeaconNow).await;
    let why = match e {
        Err(AppError::Conflict { message }) => message,
        Ok(_) => match m.outcome(BroadcastKind::Beacon).await {
            BroadcastOutcome::Refused { reason } => reason,
            other => panic!("{other:?}"),
        },
        other => panic!("{other:?}"),
    };
    assert!(why.contains("broadcast port is not open"), "{why}");
    m.app.h.call(AppCommand::SendCq).await.unwrap();
    assert_eq!(m.outcome(BroadcastKind::Cq).await, BroadcastOutcome::Transmitted);
}

/// Two real modems of one kind on crossed virtual audio, each with its KISS
/// port 10 above its control port: every kind of broadcast, both ways.
/// `ION_EVERYONE_LAB` names the modem, `ION_EVERYONE_PORTS` the two control
/// ports (`18300,18400` when absent).
/// Against one real host: Tune starts and stops. Its log shows the PTT, and
/// `TUNE ?` afterwards the transmit level it was started with.
#[tokio::test]
#[ignore = "requires a VARA HF or XARA host whose transmitter may be keyed"]
async fn tune_on_a_real_modem() {
    let port = std::env::var("ION_TUNE_PORT").expect("ION_TUNE_PORT: the control port").parse().unwrap();
    let (host, kiss_port) = ("127.0.0.1".to_string(), port + 10);
    let mut p = StationProfile::new_existing("K1ABC");
    p.modem = ModemTarget::Xara { host, control_port: port, kiss_port, spectrum: Default::default() };
    let root = tempfile::tempdir().unwrap();
    let mut a = start(&root.path().join("app.db"), root.path(), Some(p)).await;
    assert_eq!(snapshot(&a.h).await.tune.supported, Some(true));
    for on in [true, false] {
        a.h.call(AppCommand::Tune { on }).await.unwrap();
        while !matches!(next(&mut a.rx, 20).await, AppEvent::Tune { tune } if tune.active == on) {}
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

#[tokio::test]
#[ignore = "requires two isolated hosts of one modem connected by virtual audio"]
async fn everyone_audio_loopback() {
    let ports = std::env::var("ION_EVERYONE_PORTS").unwrap_or("18300,18400".into());
    let (a_port, b_port) = ports.split_once(',').expect("two control ports");
    let target = |port: &str| {
        let (host, control_port) = ("127.0.0.1".to_string(), port.parse::<u16>().unwrap());
        let kiss_port = control_port + 10;
        match std::env::var("ION_EVERYONE_LAB").as_deref() {
            Ok("data2g") => ModemTarget::Data2g { host, control_port, kiss_port, spectrum: Default::default() },
            Ok("varaHf") => ModemTarget::VaraHf { host, control_port, kiss_port, spectrum: Default::default() },
            Ok("xara") => ModemTarget::Xara { host, control_port, kiss_port, spectrum: Default::default() },
            Ok("aether") => ModemTarget::Aether { host, control_port, kiss_port, spectrum: Default::default() },
            other => panic!("ION_EVERYONE_LAB must be data2g, varaHf, xara or aether, not {other:?}"),
        }
    };
    let (left, right) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut apps = Vec::new();
    for (root, call, port) in [(&left, "K1ABC", a_port), (&right, "W2XYZ", b_port)] {
        let mut p = StationProfile::new_existing(call);
        p.grid = Some("FN31pr".into());
        p.modem = target(port);
        apps.push(start(&root.path().join("app.db"), root.path(), Some(p)).await);
    }
    let mut b = apps.pop().unwrap();
    let mut a = apps.pop().unwrap();
    for reverse in [false, true] {
        let (from, to, call) = if reverse { (&mut b, &mut a, "W2XYZ") } else { (&mut a, &mut b, "K1ABC") };
        for (kind, cmd) in [
            (BroadcastKind::Cq, AppCommand::SendCq),
            (BroadcastKind::Beacon, AppCommand::SendBeaconNow),
            (BroadcastKind::Message, AppCommand::SendBroadcastMessage { text: "net at 18:00".into() }),
        ] {
            let began = tokio::time::Instant::now();
            from.h.call(cmd).await.unwrap();
            loop {
                if let AppEvent::Broadcast { kind: k, outcome } = next(&mut from.rx, 90).await {
                    if k == kind && outcome != BroadcastOutcome::Submitted {
                        assert_eq!(outcome, BroadcastOutcome::Transmitted, "{kind:?} from {call}");
                        break;
                    }
                }
            }
            let what = loop {
                match next(&mut to.rx, 60).await {
                    AppEvent::Heard { station } if kind != BroadcastKind::Message => {
                        assert_eq!(station.callsign, call);
                        break format!("{:?} {:?} grid {:?}", station.source, station.bandwidth, station.grid);
                    }
                    AppEvent::BroadcastHeard { broadcast } if kind == BroadcastKind::Message => {
                        assert_eq!((broadcast.callsign.as_str(), broadcast.message.as_str()), (call, "net at 18:00"));
                        break broadcast.message;
                    }
                    _ => {}
                }
            };
            eprintln!("{kind:?} from {call} heard after {:.1} s: {what}", began.elapsed().as_secs_f32());
            // The last frame's tail, and the S/N that may follow it.
            tokio::time::sleep(Duration::from_secs(6)).await;
        }
        let CommandOk::Heard { stations } = to.h.call(AppCommand::Heard).await.unwrap() else { panic!() };
        let CommandOk::HeardBroadcasts { broadcasts } = to.h.call(AppCommand::HeardBroadcasts).await.unwrap() else {
            panic!()
        };
        eprintln!("S/N of {call}: {:?}, of its message: {:?}", stations[0].snr, broadcasts[0].snr);
    }
}
