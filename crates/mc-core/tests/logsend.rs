//! Finished contacts to logging programs: what goes out, to whom, and what is
//! kept of it. The logging programs are pretend ones; the modem is the
//! FakeNet pair.
#![cfg(feature = "sim")]

mod common;
#[path = "common/modems.rs"]
mod modems;

use mc_core::app::export::DEFAULT_ADIF_MODE;
use mc_core::app::logsend::{self, local_address};
use mc_core::app::{
    spawn_app, AppCommand, AppError, AppEvent, AppHandle, AppOptions, CommandOk, EventEnvelope, LogFailure, LogFormat,
    LogTarget, ModemState, Qso, QsoEdit,
};
use mc_core::profile::{ModemTarget, StationProfile};
use mc_storage::{QsoRow, Store};
use mercury_adapter::fake::FakeNet;
use mercury_adapter::ModemDriver;
use std::path::Path;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::broadcast::Receiver;

fn contact(id: &str, state: &str, band: Option<&str>, freq: Option<i64>) -> QsoRow {
    QsoRow {
        id: id.into(),
        session_id: None,
        peer: "ZS6PEER".into(),
        start_utc: "2026-12-28T10:15:30.500Z".into(),
        end_utc: Some("2026-12-28T10:42:05.000Z".into()),
        grid: Some("KG33xi".into()),
        band: band.map(Into::into),
        freq_hz: freq,
        freq_source: freq.map(|_| "operator".into()),
        freq_age_ms: None,
        bandwidth: None,
        tx_modes: None,
        rx_modes: None,
        rst_sent: Some("-5".into()),
        rst_rcvd: Some("+2".into()),
        name: Some("José".into()),
        qth: None,
        my_power: Some("50 W".into()),
        notes: None,
        state: state.into(),
        rst_rcvd_source: None,
        name_source: None,
        qth_source: None,
        modem: Some("VARA HF".into()),
        my_call: Some("ZS6ABC".into()),
        my_grid: Some("KG44bb".into()),
        log_sent: None,
    }
}

/// The app with a station in use, whose logbook holds `rows`.
async fn app(root: &Path, modem: ModemTarget, rows: &[QsoRow]) -> AppHandle {
    let h = spawn_app(
        Store::open_in_memory().unwrap(),
        AppOptions { sim_root: Some(root.into()), stations_root: Some(root.join("stations")), ..AppOptions::default() },
    );
    let mut profile = StationProfile::new_existing("ZS6ABC");
    profile.modem = modem;
    let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile }).await.unwrap() else { panic!() };
    let dir = root.join("stations").join(&p.id);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Store::open(&dir.join("station.db")).unwrap();
    rows.iter().for_each(|r| s.create_qso(r).unwrap());
    h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
    h
}

/// Nobody answers on this port: the logbook does not need the modem.
fn nobody() -> ModemTarget {
    let mut p = StationProfile::new_existing("ZS6ABC").modem;
    if let ModemTarget::Existing { control_port, data_port, broadcast_port, telemetry_url, .. } = &mut p {
        (*control_port, *data_port, *broadcast_port, *telemetry_url) = (1, 2, None, None);
    }
    p
}

async fn targets(h: &AppHandle) -> Vec<LogTarget> {
    match h.call(AppCommand::Snapshot).await.unwrap() {
        CommandOk::Snapshot(s) => s.log_targets.into(),
        other => panic!("{other:?}"),
    }
}

async fn add_program(h: &AppHandle, format: LogFormat, port: u16) -> Result<CommandOk, AppError> {
    h.call(AppCommand::SaveLogProgram { id: None, format, host: "127.0.0.1".into(), port }).await
}

async fn qso(h: &AppHandle, id: &str) -> Qso {
    match h.call(AppCommand::Qsos { limit: 50 }).await.unwrap() {
        CommandOk::Qsos { qsos } => qsos.into_iter().find(|q| q.id == id).unwrap(),
        other => panic!("{other:?}"),
    }
}

/// The record once `n` places have a result for it.
async fn tried(rx: &mut Receiver<EventEnvelope>, id: &str, n: usize) -> Qso {
    tokio::time::timeout(common::secs(10), async {
        loop {
            if let AppEvent::Qso { qso } = rx.recv().await.unwrap().event {
                if qso.id == id && qso.log_sent.len() == n {
                    return qso;
                }
            }
        }
    })
    .await
    .expect("nothing came of the contact")
}

async fn heard(s: &UdpSocket) -> Vec<u8> {
    let mut buf = vec![0; 4096];
    let n = tokio::time::timeout(common::secs(10), s.recv(&mut buf)).await.expect("nothing arrived").unwrap();
    buf.truncate(n);
    buf
}

/// Nothing more arrives. A send is over well within this.
async fn silent(s: &UdpSocket) {
    let mut buf = [0; 16];
    let more = tokio::time::timeout(Duration::from_millis(600), s.recv(&mut buf)).await;
    assert!(more.is_err(), "it was sent twice");
}

async fn listener() -> (UdpSocket, u16) {
    let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let port = s.local_addr().unwrap().port();
    (s, port)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_contact_goes_out_once_with_every_field() {
    let dir = tempfile::tempdir().unwrap();
    let h = app(dir.path(), nobody(), &[contact("q", "draft", Some("20m"), Some(14_105_000))]).await;
    let mut rx = h.subscribe();
    let (log, port) = listener().await;
    add_program(&h, LogFormat::Adif, port).await.unwrap();

    h.call(AppCommand::FinaliseQso { id: "q".into() }).await.unwrap();
    let text = String::from_utf8(heard(&log).await).unwrap();
    for field in [
        "<CALL:7>ZS6PEER",
        "<QSO_DATE:8>20261228",
        "<TIME_ON:6>101530",
        "<TIME_OFF:6>104205",
        "<FREQ:9>14.105000",
        "<BAND:3>20m",
        "<MODE:7>DYNAMIC",
        "<SUBMODE:7>VARA HF",
        "<RST_SENT:2>-5",
        "<NAME:4>Jose",
        "<GRIDSQUARE:6>KG33xi",
        "<STATION_CALLSIGN:6>ZS6ABC",
        "<MY_GRIDSQUARE:6>KG44bb",
    ] {
        assert!(text.contains(field), "no {field} in {text}");
    }
    assert!(text.ends_with("<EOR>"), "{text}");
    let q = tried(&mut rx, "q", 1).await;
    assert_eq!((q.log_sent[0].failure, &q.log_sent[0].target), (None, &targets(&h).await[0].id));

    // Finalised again, or everything asked for: it has been there.
    h.call(AppCommand::FinaliseQso { id: "q".into() }).await.unwrap();
    assert_eq!(h.call(AppCommand::SendQsos { id: None }).await.unwrap(), CommandOk::QsosQueued { count: 0 });
    silent(&log).await;
    // Only the operator sends one again: the program may have lost it.
    let one = h.call(AppCommand::SendQsos { id: Some("q".into()) }).await.unwrap();
    assert_eq!(one, CommandOk::QsosQueued { count: 1 });
    assert_eq!(String::from_utf8(heard(&log).await).unwrap(), text);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_program_is_told_and_only_it_gets_the_contact_later() {
    let dir = tempfile::tempdir().unwrap();
    let h = app(dir.path(), nobody(), &[contact("q", "draft", None, Some(14_105_000))]).await;
    let mut rx = h.subscribe();
    let (open, open_port) = listener().await;
    let (closed, closed_port) = listener().await;
    drop(closed);
    add_program(&h, LogFormat::Adif, open_port).await.unwrap();
    add_program(&h, LogFormat::Adif, closed_port).await.unwrap();

    h.call(AppCommand::FinaliseQso { id: "q".into() }).await.unwrap();
    let q = tried(&mut rx, "q", 2).await;
    let of = |q: &Qso, id: &str| q.log_sent.iter().find(|s| s.target == id).unwrap().failure;
    let ids: Vec<String> = targets(&h).await.into_iter().map(|t| t.id).collect();
    assert_eq!((of(&q, &ids[0]), of(&q, &ids[1])), (None, Some(LogFailure::NobodyListening)));
    heard(&open).await;

    let closed = UdpSocket::bind(("127.0.0.1", closed_port)).await.unwrap();
    assert_eq!(h.call(AppCommand::SendQsos { id: None }).await.unwrap(), CommandOk::QsosQueued { count: 1 });
    heard(&closed).await;
    silent(&open).await;
    assert_eq!(of(&qso(&h, "q").await, &ids[1]), None);
}

/// It is final, so it could never be put right: a frequency may still be added.
#[tokio::test(flavor = "multi_thread")]
async fn a_contact_without_a_band_waits_for_its_frequency() {
    let dir = tempfile::tempdir().unwrap();
    let h = app(dir.path(), nobody(), &[contact("q", "draft", None, None)]).await;
    let (log, port) = listener().await;
    add_program(&h, LogFormat::Adif, port).await.unwrap();
    let CommandOk::Qso(q) = h.call(AppCommand::FinaliseQso { id: "q".into() }).await.unwrap() else { panic!() };
    assert_eq!(q.log_sent[0].failure, Some(LogFailure::NoBand), "the answer says so already");

    let edit = |freq, notes: Option<&str>| AppCommand::UpdateQso {
        id: "q".into(),
        edit: Box::new(QsoEdit { freq_hz: freq, notes: notes.map(Into::into), ..QsoEdit::default() }),
    };
    assert!(h.call(edit(None, Some("late"))).await.is_err(), "nothing else changes any more");
    h.call(edit(Some(7_100_000), Some("late"))).await.unwrap();
    let text = String::from_utf8(heard(&log).await).unwrap();
    assert!(text.contains("<BAND:3>40m") && !text.contains("late"), "{text}");
    assert!(h.call(edit(Some(14_100_000), None)).await.is_err(), "it has one now");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_adif_file_gets_one_header_and_a_line_for_each_contact() {
    let dir = tempfile::tempdir().unwrap();
    let rows = [contact("a", "draft", Some("20m"), None), contact("b", "draft", Some("40m"), None)];
    let h = app(dir.path(), nobody(), &rows).await;
    let mut rx = h.subscribe();
    let file = dir.path().join("log.adi");
    for bad in ["log.adi", "/tmp/.bashrc"] {
        assert!(h.call(AppCommand::SaveLogFile { id: None, path: bad.into() }).await.is_err(), "{bad}");
    }
    let path = file.to_str().unwrap().to_string();
    h.call(AppCommand::SaveLogFile { id: None, path: path.clone() }).await.unwrap();
    assert!(h.call(AppCommand::SaveLogFile { id: None, path }).await.is_err(), "twice in one file");
    let id = targets(&h).await[0].id.clone();
    let ok = CommandOk::LogTest { failure: None, detail: None };
    assert_eq!(h.call(AppCommand::TestLogTarget { id }).await.unwrap(), ok);
    for id in ["a", "b"] {
        h.call(AppCommand::FinaliseQso { id: id.into() }).await.unwrap();
        tried(&mut rx, id, 1).await;
    }
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!((text.matches("<EOH>").count(), text.matches("<EOR>\n").count()), (1, 2), "{text}");
}

/// A test must not end up in anybody's log.
#[tokio::test(flavor = "multi_thread")]
async fn a_test_sends_no_contact() {
    let dir = tempfile::tempdir().unwrap();
    let h = app(dir.path(), nobody(), &[]).await;
    for format in [LogFormat::Adif, LogFormat::Wsjtx] {
        let (log, port) = listener().await;
        add_program(&h, format, port).await.unwrap();
        let id = targets(&h).await.pop().unwrap().id;
        let test = AppCommand::TestLogTarget { id };
        assert_eq!(h.call(test.clone()).await.unwrap(), CommandOk::LogTest { failure: None, detail: None });
        let got = heard(&log).await;
        assert!(!String::from_utf8_lossy(&got).to_uppercase().contains("<CALL"), "{got:?}");
        silent(&log).await;
        drop(log);
        let closed = CommandOk::LogTest { failure: Some(LogFailure::NobodyListening), detail: None };
        assert_eq!(h.call(test).await.unwrap(), closed);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn practice_contacts_and_switched_off_places_get_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (log, port) = listener().await;
    let h = app(&dir.path().join("sim"), ModemTarget::Simulator, &[contact("q", "draft", Some("20m"), None)]).await;
    add_program(&h, LogFormat::Adif, port).await.unwrap();
    h.call(AppCommand::FinaliseQso { id: "q".into() }).await.unwrap();
    assert!(h.call(AppCommand::SendQsos { id: None }).await.is_err());

    let h = app(&dir.path().join("real"), nobody(), &[contact("q", "draft", Some("20m"), None)]).await;
    add_program(&h, LogFormat::Adif, port).await.unwrap();
    let id = targets(&h).await[0].id.clone();
    h.call(AppCommand::SetLogTarget { id: id.clone(), on: false }).await.unwrap();
    h.call(AppCommand::FinaliseQso { id: "q".into() }).await.unwrap();
    assert!(h.call(AppCommand::SendQsos { id: None }).await.is_err());
    silent(&log).await;
    h.call(AppCommand::DeleteLogTarget { id }).await.unwrap();
    assert!(targets(&h).await.is_empty());
}

#[test]
fn contacts_stay_on_the_local_network() {
    for yes in ["localhost", "127.0.0.1", " 192.168.1.20 ", "10.0.0.2", "224.0.0.1", "239.255.0.1", "::1", "fd00::1"] {
        assert!(local_address(yes).is_some(), "{yes}");
    }
    for no in ["", "8.8.8.8", "example.org", "0.0.0.0", "255.255.255.255", "224.0.1.1", "2001:db8::1", "::ffff:8.8.8.8"]
    {
        assert!(local_address(no).is_none(), "{no}");
    }
}

/// Read as a program that knows WSJT-X's messages reads them.
#[test]
fn wsjtx_messages_have_wsjtxs_layout() {
    struct Read<'a>(&'a [u8]);
    impl Read<'_> {
        fn take<const N: usize>(&mut self) -> [u8; N] {
            let (a, b) = self.0.split_at(N);
            self.0 = b;
            a.try_into().unwrap()
        }
        fn u32(&mut self) -> u32 {
            u32::from_be_bytes(self.take())
        }
        fn text(&mut self) -> String {
            let (a, b) = self.0.split_at(u32::from_be_bytes(self.0[..4].try_into().unwrap()) as usize + 4);
            self.0 = b;
            String::from_utf8(a[4..].to_vec()).unwrap()
        }
        fn time(&mut self) -> (i64, u32, u8) {
            (i64::from_be_bytes(self.take()), self.u32(), self.take::<1>()[0])
        }
        fn head(&mut self) -> u32 {
            assert_eq!((self.u32(), self.u32()), (0xadbc_cbda, 2));
            let kind = self.u32();
            assert_eq!(self.text(), "IonHamChat");
            kind
        }
    }
    let q = Qso::from(&contact("q", "final", Some("20m"), Some(14_105_000)));
    let all = logsend::datagrams(LogFormat::Wsjtx, &q, "0.6.0", DEFAULT_ADIF_MODE);
    assert_eq!(all.len(), 3);
    assert_eq!(Read(&all[0]).head(), 0);

    let mut r = Read(&all[1]);
    assert_eq!(r.head(), 5);
    // 28 December 2026 is Julian day 2461403.
    assert_eq!(r.time(), (2_461_403, ((10 * 60 + 42) * 60 + 5) * 1000, 1));
    assert_eq!((r.text(), r.text()), ("ZS6PEER".into(), "KG33xi".into()));
    assert_eq!(u64::from_be_bytes(r.take()), 14_105_000);
    let rest: Vec<String> = (0..6).map(|_| r.text()).collect();
    assert_eq!(rest, ["DYNAMIC", "-5", "+2", "50 W", "", "José"]);
    assert_eq!(r.time(), (2_461_403, ((10 * 60 + 15) * 60 + 30) * 1000 + 500, 1));
    let rest: Vec<String> = (0..6).map(|_| r.text()).collect();
    assert_eq!(rest, ["", "ZS6ABC", "KG44bb", "", "", ""]);
    assert!(r.0.is_empty());

    let mut r = Read(&all[2]);
    assert_eq!(r.head(), 12);
    let adif = r.text();
    assert!(adif.contains("<EOH>") && adif.contains("<CALL:7>ZS6PEER") && r.0.is_empty(), "{adif}");

    // With only a band, the message that has no place for it stays away.
    let band_only = Qso::from(&contact("q", "final", Some("20m"), None));
    assert_eq!(logsend::datagrams(LogFormat::Wsjtx, &band_only, "0.6.0", DEFAULT_ADIF_MODE).len(), 2);
}

/// A real session on each kind of modem: two stations link and part, and the
/// record that is finalised by itself reaches the logging program.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_on_every_modem_reaches_the_logging_program() {
    tokio::join!(
        a_session_reaches_the_logging_program(ModemDriver::Mercury),
        a_session_reaches_the_logging_program(ModemDriver::VaraHf),
        a_session_reaches_the_logging_program(ModemDriver::Xara),
        a_session_reaches_the_logging_program(ModemDriver::Data2g),
        a_session_reaches_the_logging_program(ModemDriver::Aether),
    );
}

async fn a_session_reaches_the_logging_program(driver: ModemDriver) {
    let (ports, _net) = if driver == ModemDriver::Mercury {
        let net = FakeNet::start().await;
        ([net.a_base, net.b_base], Some(net))
    } else {
        (modems::linked(driver).await, None)
    };
    let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let mut stations = Vec::new();
    for (call, (dir, port)) in ["ZS6ABC", "ZS6PEER"].into_iter().zip(dirs.iter().zip(ports)) {
        let opts = AppOptions { stations_root: Some(dir.path().into()), ..AppOptions::default() };
        let h = spawn_app(Store::open_in_memory().unwrap(), opts);
        let mut rx = h.subscribe();
        let mut profile = StationProfile::new_existing(call);
        profile.grid = Some("KG44bb".into());
        profile.modem = modems::target(driver, port);
        let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile }).await.unwrap() else { panic!() };
        h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
        until(&mut rx, |s| *s == ModemState::Listening).await;
        stations.push((h, rx));
    }
    let (h, rx) = &mut stations[0];
    let (log, port) = listener().await;
    add_program(h, LogFormat::Adif, port).await.unwrap();
    h.call(AppCommand::SetFinaliseOnDisconnect { on: true }).await.unwrap();
    h.call(AppCommand::Call { peer: "ZS6PEER".into() }).await.unwrap();
    until(rx, |s| matches!(s, ModemState::Connected)).await;
    let id = tokio::time::timeout(common::secs(20), async {
        loop {
            if let AppEvent::Qso { qso } = rx.recv().await.unwrap().event {
                return qso.id;
            }
        }
    });
    let id = id.await.expect("the session has no record");
    let edit = Box::new(QsoEdit { freq_hz: Some(14_105_000), ..QsoEdit::default() });
    h.call(AppCommand::UpdateQso { id, edit }).await.unwrap();
    h.call(AppCommand::Disconnect).await.unwrap();

    let text = String::from_utf8(heard(&log).await).unwrap();
    for field in
        ["<CALL:7>ZS6PEER", "<BAND:3>20m", "<STATION_CALLSIGN:6>ZS6ABC", "<MY_GRIDSQUARE:6>KG44bb", "<MODE:7>DYNAMIC"]
    {
        assert!(text.contains(field), "{driver:?}: no {field} in {text}");
    }
    assert_eq!(text.contains("VARA HF"), driver == ModemDriver::VaraHf, "{driver:?}: {text}");
    silent(&log).await;
}

async fn until(rx: &mut Receiver<EventEnvelope>, want: impl Fn(&ModemState) -> bool) {
    tokio::time::timeout(common::secs(20), async {
        while !matches!(rx.recv().await.unwrap().event, AppEvent::ModemState { state, .. } if want(&state)) {}
    })
    .await
    .expect("the modem never got there");
}
