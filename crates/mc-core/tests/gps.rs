//! The GPS receiver: what it says becomes the station's locator, from a
//! pretend phone over TCP, a pretend serial port and (when it is installed)
//! the real gpsd. No receiver was at hand.
#![cfg(feature = "sim")]

mod common;

use mc_core::app::{
    spawn_app, AppCommand, AppError, AppEvent, AppHandle, AppOptions, AppSnapshot, CommandOk, EventEnvelope,
    GpsProblem, GpsSource, GpsState, GpsView, ModemState,
};
use mc_core::profile::StationProfile;
use mc_storage::Store;
use mch_protocol::beacon::Beacon;
use mercury_adapter::fake::FakeNet;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast::Receiver;

/// Pretoria, and a place some squares away.
const PRETORIA: (&str, &str) = ("2544.8740,S,02813.7580,E", "KG44cg");
const CENTURION: (&str, &str) = ("2551.6000,S,02811.3000,E", "KG44cd");

fn sentence(body: &str) -> String {
    format!("${body}*{:02X}\r\n", body.bytes().fold(0, |a, b| a ^ b))
}

/// What a receiver says each second at `place`, as recorded from one.
fn second(place: &str) -> String {
    [
        format!("GNRMC,081836.00,A,{place},0.013,,281226,,,A,V"),
        "GNVTG,,T,,M,0.013,N,0.024,K,A".into(),
        format!("GNGGA,081836.00,{place},1,09,0.98,1339.2,M,23.4,M,,"),
        "GPGSV,3,1,09,02,11,140,21,05,59,232,33,07,40,062,29,13,30,247,30,1".into(),
    ]
    .iter()
    .map(|b| sentence(b))
    .collect()
}

fn no_signal() -> String {
    sentence("GNRMC,081900.00,V,,,,,,,281226,,,N,V") + &sentence("GNGGA,081900.00,,,,,0,00,99.99,,,,,,")
}

struct Station {
    h: AppHandle,
    rx: Receiver<EventEnvelope>,
    _dir: tempfile::TempDir,
}

/// A station whose typed locator is JF96, on `modem` or on one that is not there.
async fn station(modem: Option<&FakeNet>) -> Station {
    let ports = modem.map(|n| (n.a_base, n.a_bcast));
    station_at("ZS6ABC", ports).await
}

async fn station_at(call: &str, ports: Option<(u16, u16)>) -> Station {
    let dir = tempfile::tempdir().unwrap();
    let h = spawn_app(
        Store::open_in_memory().unwrap(),
        AppOptions {
            stations_root: Some(dir.path().join("stations")),
            gps_settle: Some(Duration::from_millis(300)),
            ..AppOptions::default()
        },
    );
    let mut rx = h.subscribe();
    let mut profile = StationProfile::new_existing(call);
    profile.grid = Some("JF96".into());
    if let mc_core::profile::ModemTarget::Existing { control_port, data_port, broadcast_port, telemetry_url, .. } =
        &mut profile.modem
    {
        *telemetry_url = None;
        (*control_port, *data_port, *broadcast_port) =
            ports.map_or((1, 2, None), |(base, bcast)| (base, base + 1, Some(bcast)));
    }
    let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile }).await.unwrap() else { panic!() };
    h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
    if ports.is_some() {
        let ready = |e: &AppEvent| matches!(e, AppEvent::ModemState { state: ModemState::Listening, .. }).then_some(());
        event(&mut rx, "a modem that listens", ready).await;
    }
    Station { h, rx, _dir: dir }
}

async fn event<T>(rx: &mut Receiver<EventEnvelope>, what: &str, want: impl Fn(&AppEvent) -> Option<T>) -> T {
    let look = async {
        loop {
            if let Some(found) = want(&rx.recv().await.unwrap().event) {
                return found;
            }
        }
    };
    tokio::time::timeout(common::secs(25), look).await.unwrap_or_else(|_| panic!("never: {what}"))
}

impl Station {
    async fn gps(&mut self, what: &str, want: impl Fn(&GpsView) -> bool) -> GpsView {
        event(&mut self.rx, what, |e| match e {
            AppEvent::Gps { gps } if want(gps) => Some(gps.clone()),
            _ => None,
        })
        .await
    }

    async fn use_source(&self, source: GpsSource) {
        self.h.call(AppCommand::SetGps { source, chars: 6 }).await.unwrap();
        self.h.call(AppCommand::SetGpsOn { on: true }).await.unwrap();
    }

    async fn snapshot(&self) -> AppSnapshot {
        let CommandOk::Snapshot(s) = self.h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
        s
    }

    /// The locator a macro writes: the one that the station uses.
    async fn locator(&self) -> String {
        let mut def =
            mc_core::app::MacroDef { id: String::new(), name: "loc".into(), body: "<LOC>".into(), quick: false };
        let CommandOk::Macros { macros } = self.h.call(AppCommand::Macros).await.unwrap() else { panic!() };
        def.id = macros.iter().find(|m| m.name == "loc").map(|m| m.id.clone()).unwrap_or_default();
        let CommandOk::Macro(m) = self.h.call(AppCommand::SaveMacro { macro_: Box::new(def) }).await.unwrap() else {
            panic!()
        };
        let expand = AppCommand::ExpandMacro { id: m.id, peer: None, allow_email: false };
        let CommandOk::Expanded { text, .. } = self.h.call(expand).await.unwrap() else { panic!() };
        text
    }
}

/// A phone that serves its position; the app's connection to it.
struct Phone {
    listener: TcpListener,
}

impl Phone {
    async fn new() -> (Phone, GpsSource) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        (Phone { listener }, GpsSource::Network { host: "127.0.0.1".into(), port })
    }

    async fn connected(&self) -> TcpStream {
        tokio::time::timeout(common::secs(10), self.listener.accept()).await.expect("nobody connected").unwrap().0
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gps_locator_is_used_until_it_is_switched_off() {
    let mut s = station(None).await;
    let (phone, source) = Phone::new().await;
    assert_eq!(s.snapshot().await.gps.state, GpsState::Off, "off until it is turned on");
    s.use_source(source).await;
    let mut line = phone.connected().await;
    assert_eq!(s.locator().await, "JF96", "the typed one until there is a position");

    // It starts in the middle of a line.
    line.write_all(&second(PRETORIA.0).as_bytes()[17..]).await.unwrap();
    let v = s.gps("a position", |g| g.locator.is_some()).await;
    assert_eq!((v.state, v.locator.as_deref()), (GpsState::Fix, Some(PRETORIA.1)));
    assert!((v.lat.unwrap() + 25.7479).abs() < 1e-4 && (v.lon.unwrap() - 28.2293).abs() < 1e-4, "{v:?}");
    assert_eq!(s.locator().await, PRETORIA.1);
    assert_eq!(s.snapshot().await.profiles[0].grid.as_deref(), Some("JF96"), "the typed one is kept");

    // Elsewhere: not at once, but once it has been there for a while.
    tokio::time::sleep(Duration::from_secs(1)).await;
    line.write_all(second(CENTURION.0).as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(s.locator().await, PRETORIA.1);
    line.write_all(second(CENTURION.0).as_bytes()).await.unwrap();
    s.gps("the next square", |g| g.locator.as_deref() == Some(CENTURION.1)).await;

    // The signal goes: the last place stays, with its time.
    line.write_all(no_signal().as_bytes()).await.unwrap();
    let mut feed = tokio::time::interval(Duration::from_secs(1));
    let lost = loop {
        tokio::select! {
            _ = feed.tick() => line.write_all(no_signal().as_bytes()).await.unwrap(),
            v = s.gps("no signal", |g| g.state == GpsState::Searching) => break v,
        }
    };
    assert!(lost.lat.is_some() && lost.at_utc.is_some());
    assert_eq!(lost.locator.as_deref(), Some(CENTURION.1));

    // The phone goes, and comes back.
    drop(line);
    let gone = s.gps("the phone is gone", |g| g.state == GpsState::Problem).await;
    assert_eq!((gone.problem, gone.locator.as_deref()), (Some(GpsProblem::Lost), Some(CENTURION.1)));
    let mut line = phone.connected().await;
    line.write_all(second(CENTURION.0).as_bytes()).await.unwrap();
    s.gps("a position again", |g| g.state == GpsState::Fix).await;

    s.h.call(AppCommand::SetGpsOn { on: false }).await.unwrap();
    let off = *s.snapshot().await.gps;
    assert_eq!((off.state, off.lat, off.locator), (GpsState::Off, None, None));
    assert_eq!(s.locator().await, "JF96");
}

#[tokio::test(flavor = "multi_thread")]
async fn beacons_and_the_logbook_get_the_gps_locator() {
    let net = FakeNet::start().await;
    let mut s = station(Some(&net)).await;
    let (phone, source) = Phone::new().await;
    s.use_source(source).await;
    phone.connected().await.write_all(second(PRETORIA.0).as_bytes()).await.unwrap();
    s.gps("a position", |g| g.locator.is_some()).await;
    s.h.call(AppCommand::SendBeaconNow).await.unwrap();
    let sent = async {
        loop {
            let mut grids = net.broadcast_log().into_iter().filter_map(|(_, p)| Beacon::decode(&p).ok()?.grid);
            if let Some(grid) = grids.next_back() {
                return grid;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    assert_eq!(tokio::time::timeout(common::secs(10), sent).await.expect("no beacon"), PRETORIA.1);

    let _peer = station_at("ZS6PEER", Some((net.b_base, net.b_bcast))).await;
    s.h.call(AppCommand::Call { peer: "ZS6PEER".into() }).await.unwrap();
    let qso = event(&mut s.rx, "a record", |e| match e {
        AppEvent::Qso { qso } => Some(qso.clone()),
        _ => None,
    });
    assert_eq!(qso.await.my_grid.as_deref(), Some(PRETORIA.1));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_not_a_gps_is_named() {
    let mut s = station(None).await;
    let (phone, source) = Phone::new().await;
    s.use_source(source.clone()).await;
    let mut line = phone.connected().await;
    line.write_all("FA00014074000;IF000140740000;\r\n".repeat(20).as_bytes()).await.unwrap();
    s.gps("not a GPS", |g| g.problem == Some(GpsProblem::NotGps)).await;
    drop((line, phone));
    s.gps("gone", |g| g.problem == Some(GpsProblem::Lost)).await;
    s.gps("nobody there", |g| g.problem == Some(GpsProblem::NotReached)).await;

    let bad = |source, chars| s.h.call(AppCommand::SetGps { source, chars });
    let far = GpsSource::Network { host: "8.8.8.8".into(), port: 10110 };
    assert!(matches!(bad(far, 6).await, Err(AppError::Validation { .. })), "never the internet");
    assert!(matches!(bad(source, 5).await, Err(AppError::Validation { .. })));
    let slow = GpsSource::Serial { port: "/dev/ttyUSB9".into(), baud: 300 };
    assert!(matches!(bad(slow, 6).await, Err(AppError::Validation { .. })));
}

/// Opening the radio's port can key the radio.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_radios_port_is_never_opened() {
    let mut s = station(None).await;
    let dir = tempfile::tempdir().unwrap();
    // A file in place of the port: its name is all that counts.
    let radio = dir.path().join("ttyUSB0");
    std::fs::write(&radio, "").unwrap();
    let link = dir.path().join("usb-radio-by-id");
    std::os::unix::fs::symlink(&radio, &link).unwrap();
    let port = |p: &std::path::Path| p.to_str().unwrap().to_string();
    let serial = |p| GpsSource::Serial { port: p, baud: 9600 };
    let h = s.h.clone();
    let on = || h.call(AppCommand::SetGpsOn { on: true });
    let refused = |r: Result<CommandOk, AppError>, want: &str| {
        assert!(matches!(&r, Err(AppError::Refused { reason, .. }) if *reason == want), "{want}: {r:?}");
    };
    refused(on().await, "gps.noPort");

    let mut rig = mc_core::app::RigConfig::default();
    rig.cat.serial_port = port(&radio);
    s.h.call(AppCommand::SetRigConfig { config: rig.clone() }).await.unwrap();
    for name in [&radio, &link] {
        refused(s.h.call(AppCommand::SetGps { source: serial(port(name)), chars: 6 }).await, "gps.radioPort");
    }
    // The port for keying alone counts as well.
    (rig.cat.serial_port, rig.ptt.ptt_port) = (String::new(), port(&link));
    s.h.call(AppCommand::SetRigConfig { config: rig.clone() }).await.unwrap();
    refused(s.h.call(AppCommand::SetGps { source: serial(port(&radio)), chars: 6 }).await, "gps.radioPort");

    // The radio is set to the receiver's port afterwards: the receiver yields.
    rig.ptt.ptt_port = String::new();
    s.h.call(AppCommand::SetRigConfig { config: rig.clone() }).await.unwrap();
    s.use_source(serial(port(&radio))).await;
    s.gps("no real port", |g| g.problem == Some(GpsProblem::PortFailed)).await;
    rig.cat.serial_port = port(&radio);
    s.h.call(AppCommand::SetRigConfig { config: rig.clone() }).await.unwrap();
    s.gps("the radio's port", |g| g.problem == Some(GpsProblem::RadioPort)).await;
    refused(on().await, "gps.radioPort");
    rig.cat.serial_port = String::new();
    s.h.call(AppCommand::SetRigConfig { config: rig }).await.unwrap();
    s.gps("read again", |g| g.problem == Some(GpsProblem::PortFailed)).await;
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::io::Write;
    use std::os::fd::AsRawFd;

    /// A pretend receiver on a serial port: what it writes, and the port's name.
    fn receiver() -> (serialport::TTYPort, String, std::fs::File) {
        use serialport::SerialPort;
        let (receiver, app) = serialport::TTYPort::pair().unwrap();
        let name = app.name().unwrap();
        // The app opens it by its name. Held here too, without the lock, so
        // that it does not go when the app lets go; programs started by a test
        // must not hold it.
        let held = std::fs::File::open(&name).unwrap();
        for fd in [receiver.as_raw_fd(), held.as_raw_fd()] {
            // SAFETY: a flag on a descriptor that is open.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        (receiver, name, held)
    }

    /// Say `what` twice a second until the test is over.
    fn keep_saying(mut port: serialport::TTYPort, what: String) {
        std::thread::spawn(move || {
            while port.write_all(what.as_bytes()).is_ok() {
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_serial_receiver_is_read() {
        let mut s = station(None).await;
        let (port, name, _held) = receiver();
        keep_saying(port, second(PRETORIA.0));
        s.use_source(GpsSource::Serial { port: name.clone(), baud: 9600 }).await;
        s.gps("a position", |g| g.locator.as_deref() == Some(PRETORIA.1)).await;
        // Other settings on the same port, which the old reader still holds.
        let source = GpsSource::Serial { port: name, baud: 4800 };
        s.h.call(AppCommand::SetGps { source, chars: 8 }).await.unwrap();
        let v = s.gps("a position again", |g| g.locator.is_some() || g.problem.is_some()).await;
        assert_eq!(v.locator.as_deref(), Some("KG44cg70"), "{v:?}");
    }

    /// The real gpsd, reading the same pretend receiver.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs gpsd installed"]
    async fn the_real_gpsd_is_read() {
        let mut s = station(None).await;
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let source = GpsSource::Gpsd { host: "127.0.0.1".into(), port };
        s.use_source(source).await;
        s.gps("not started", |g| g.problem == Some(GpsProblem::NotReached)).await;

        let (tty, name, _held) = receiver();
        keep_saying(tty, second(PRETORIA.0));
        let socket = s._dir.path().join("gpsd.sock");
        let gpsd = |device: Option<&str>| {
            let mut c = tokio::process::Command::new("gpsd");
            c.args(["-N", "-n", "-S", &port.to_string(), "-F"]).arg(&socket).args(device).kill_on_drop(true);
            c.spawn().expect("gpsd")
        };
        let mut empty = gpsd(None);
        s.gps("no receiver", |g| g.problem == Some(GpsProblem::NoReceiver)).await;
        empty.kill().await.unwrap();
        s.gps("gone", |g| g.problem == Some(GpsProblem::Lost)).await;
        let _running = gpsd(Some(&name));
        let v = s.gps("a position", |g| g.state == GpsState::Fix).await;
        assert_eq!(v.locator.as_deref(), Some(PRETORIA.1));
    }
}
