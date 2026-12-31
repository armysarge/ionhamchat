//! Nets through the service: five stations on one frequency, each with its own
//! modem of the same kind, some of which miss, double or forge a message.
#![cfg(feature = "sim")]

mod common;
#[path = "common/modems.rs"]
mod modems;

use mc_core::app::{
    spawn_app, AppCommand, AppError, AppEvent, AppHandle, AppOptions, CommandOk, EventEnvelope, GapTiming, ModemState,
    NetAction, NetMe, NetTraffic, NetView, PlanDraft, PlanView, WaitTiming,
};
use mc_core::profile::{ModemTarget, StationProfile};
use mc_storage::Store;
use mercury_adapter::kiss::{encode, Decoder};
use mercury_adapter::ModemDriver;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::broadcast::Receiver;
use tokio::sync::mpsc;
use tokio::time::Instant;

const NET: &str = "ZS6NET";
const CALLS: [&str; 5] = [NET, "ZS1ABC", "ZS2DEF", "ZS5GHI", "ZR6JKL"];
const MODEMS: [ModemDriver; 5] =
    [ModemDriver::Mercury, ModemDriver::VaraHf, ModemDriver::Xara, ModemDriver::Data2g, ModemDriver::Aether];

/// The frequency they share: what one modem sends, every other one hears.
#[derive(Clone, Default)]
struct Air {
    /// By station: the frames its modem heard.
    hears: Arc<Mutex<Vec<mpsc::UnboundedSender<Vec<u8>>>>>,
    /// Everything sent, by station.
    log: Arc<Mutex<Vec<(usize, String)>>>,
    /// The station that hears nothing for now.
    deaf: Arc<Mutex<Option<usize>>>,
}

impl Air {
    fn carry(&self, from: usize, payload: &[u8]) {
        let text = String::from_utf8_lossy(payload).to_string();
        self.log.lock().unwrap().push((from, text));
        let deaf = *self.deaf.lock().unwrap();
        for (i, h) in self.hears.lock().unwrap().iter().enumerate() {
            if i != from && Some(i) != deaf {
                let _ = h.send(payload.to_vec());
            }
        }
    }
    /// Somebody else on the frequency, heard by all.
    fn say(&self, text: &str) {
        self.carry(usize::MAX, text.as_bytes());
    }
    fn deaf(&self, station: Option<usize>) {
        *self.deaf.lock().unwrap() = station;
    }
    fn sent(&self) -> Vec<String> {
        self.log.lock().unwrap().iter().filter(|(i, _)| *i != usize::MAX).map(|(_, t)| t.clone()).collect()
    }
}

/// A modem on `air` with the ports each kind has; what the app is told of it.
async fn modem(driver: ModemDriver, air: &Air) -> ModemTarget {
    let (control, data) = modems::bind_host_ports().await;
    let port = control.local_addr().unwrap().port();
    let kiss = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let kiss_at = kiss.local_addr().unwrap().port();
    let (keyed, mut keyed_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (hears, mut hears_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let me = {
        let mut all = air.hears.lock().unwrap();
        all.push(hears);
        all.len() - 1
    };
    let on_air = air.clone();
    tokio::spawn(async move {
        let (read, mut write) = control.accept().await.unwrap().0.into_split();
        let mut lines = BufReader::new(read).split(b'\r');
        loop {
            let line = tokio::select! {
                Some(payload) = keyed_rx.recv() => {
                    // Nobody can answer before the sender has let go of the key.
                    write.write_all(b"PTT ON\rPTT OFF\r").await.unwrap();
                    on_air.carry(me, &payload);
                    continue;
                }
                line = lines.next_segment() => line,
            };
            let Ok(Some(line)) = line else { return };
            let cmd = String::from_utf8(line).unwrap();
            let answer = match cmd.as_str() {
                "ABORT" if driver == ModemDriver::Data2g => "DISCONNECTED ABORT\rOK\r".to_string(),
                "BCAST OPEN IONHAMCHAT" if driver == ModemDriver::Data2g => "BCAST PORT 3\r".into(),
                "LISTEN ON" if driver == ModemDriver::Mercury => "OK\rLISTEN MODE DATAC3\r".into(),
                "BUFFER" => "BUFFER 0\r".into(),
                c if c.starts_with("MYCALL ") => format!("OK\rREGISTERED {}\r", &c[7..]),
                _ => "OK\r".into(),
            };
            if write.write_all(answer.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    tokio::spawn(async move {
        let _data = data.accept().await.unwrap();
        std::future::pending::<()>().await
    });
    tokio::spawn(async move {
        let cmd = match driver {
            ModemDriver::Mercury => 0,
            ModemDriver::Data2g => 0x30,
            _ => 2,
        };
        let (mut read, mut write) = kiss.accept().await.unwrap().0.into_split();
        let (mut decoder, mut buf) = (Decoder::default(), [0u8; 1024]);
        loop {
            tokio::select! {
                Some(payload) = hears_rx.recv() => {
                    if write.write_all(&encode(cmd, &payload)).await.is_err() {
                        return;
                    }
                }
                n = read.read(&mut buf) => {
                    let Ok(n @ 1..) = n else { return };
                    for f in decoder.push(&buf[..n]) {
                        let _ = keyed.send(f.payload);
                    }
                }
            }
        }
    });
    let host = "127.0.0.1".to_string();
    match (modems::target(driver, port), kiss_at) {
        (ModemTarget::Existing { control_port, data_port, .. }, at) => {
            ModemTarget::Existing { host, control_port, data_port, broadcast_port: Some(at), telemetry_url: None }
        }
        (ModemTarget::Data2g { control_port, spectrum, .. }, kiss_port) => {
            ModemTarget::Data2g { host, control_port, kiss_port, spectrum }
        }
        (ModemTarget::VaraHf { control_port, spectrum, .. }, kiss_port) => {
            ModemTarget::VaraHf { host, control_port, kiss_port, spectrum }
        }
        (ModemTarget::Xara { control_port, spectrum, .. }, kiss_port) => {
            ModemTarget::Xara { host, control_port, kiss_port, spectrum }
        }
        (ModemTarget::Aether { control_port, spectrum, .. }, kiss_port) => {
            ModemTarget::Aether { host, control_port, kiss_port, spectrum }
        }
        (other, _) => panic!("{other:?}"),
    }
}

struct App {
    h: AppHandle,
    rx: Receiver<EventEnvelope>,
}

fn quick(root: &Path, call: &str) -> AppOptions {
    AppOptions {
        sim_root: Some(root.join(call)),
        stations_root: Some(root.join(call).join("stations")),
        wait_timing: Some(WaitTiming { settle: Duration::ZERO, ..WaitTiming::default() }),
        gap_timing: Some(GapTiming::OFF),
        net_check_in_wait: Some(Duration::ZERO),
        ..AppOptions::default()
    }
}

impl App {
    async fn new(root: &Path, call: &str, modem: ModemTarget, opts: AppOptions) -> App {
        std::fs::create_dir_all(root.join(call)).unwrap();
        let h = spawn_app(Store::open(&root.join(call).join("app.db")).unwrap(), opts);
        let p = StationProfile { modem, ..StationProfile::new_existing(call) };
        let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() else { panic!() };
        let rx = h.subscribe();
        h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
        let a = App { h, rx };
        let end = Instant::now() + common::secs(15);
        loop {
            let CommandOk::Snapshot(s) = a.h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
            if matches!(s.modem, ModemState::Listening | ModemState::Ready) {
                return a;
            }
            assert!(Instant::now() < end, "the modem of {call} is {:?}: {:?}", s.modem, s.modem_detail);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn nets(&self) -> (Option<NetView>, Vec<NetView>) {
        let CommandOk::Nets { current, past } = self.h.call(AppCommand::Nets).await.unwrap() else { panic!() };
        (current.map(|n| *n), past)
    }

    /// The net on the screen, once `pred` holds for it.
    async fn net(&self, what: &str, pred: impl Fn(&NetView) -> bool) -> NetView {
        let end = Instant::now() + common::secs(15);
        loop {
            let (n, _) = self.nets().await;
            if let Some(n) = n.as_ref().filter(|n| pred(n)) {
                return n.clone();
            }
            assert!(Instant::now() < end, "timed out waiting for {what}: {n:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn act(&self, action: NetAction) -> Result<CommandOk, AppError> {
        self.h.call(AppCommand::NetDo { action }).await
    }

    /// A step that sends something, tried again while the one before it is
    /// still on the air.
    async fn step(&self, action: NetAction) {
        let end = Instant::now() + common::secs(15);
        while let Err(e) = self.act(action.clone()).await {
            assert!(matches!(&e, AppError::Conflict { message } if message.contains("still being sent")), "{e:?}");
            assert!(Instant::now() < end);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The notices so far, by kind.
    fn notices(&mut self) -> Vec<String> {
        let mut kinds = Vec::new();
        while let Ok(e) = self.rx.try_recv() {
            if let AppEvent::NetNotice { kind, .. } = e.event {
                kinds.push(kind);
            }
        }
        kinds
    }

    async fn plans(&self) -> Vec<PlanView> {
        let CommandOk::Plans { plans } = self.h.call(AppCommand::Plans).await.unwrap() else { panic!() };
        plans
    }
}

async fn stations(driver: ModemDriver, root: &Path, air: &Air, n: usize) -> Vec<App> {
    let mut out = Vec::new();
    for call in &CALLS[..n] {
        out.push(App::new(root, call, modem(driver, air).await, quick(root, call)).await);
    }
    out
}

fn list(n: &NetView) -> Vec<(Option<u32>, &str)> {
    n.stations.iter().map(|s| (s.no, s.call.as_str())).collect()
}

fn has(n: &NetView, call: &str) -> bool {
    n.stations.iter().any(|s| s.call == call)
}

fn open() -> NetAction {
    NetAction::Open { name: " Sunday  Net ".into() }
}

fn check_in(traffic: NetTraffic) -> NetAction {
    NetAction::CheckIn { traffic }
}

fn refusal(r: Result<CommandOk, AppError>) -> &'static str {
    match r.unwrap_err() {
        AppError::Refused { reason, .. } => reason,
        e => panic!("{e:?}"),
    }
}

/// A whole net: one station misses its confirmation, one check-in is heard
/// twice, a stranger forges the operator's steps, and a report goes by itself.
async fn a_whole_net(driver: ModemDriver) {
    let dir = tempfile::tempdir().unwrap();
    let air = Air::default();
    let mut s = stations(driver, dir.path(), &air, 5).await;
    let what = |x: &str| format!("{x} with {driver:?}");

    s[0].step(open()).await;
    let n = s[0].net(&what("our net"), |n| n.mine).await;
    assert_eq!((n.name.as_str(), n.net_call.as_str()), ("Sunday Net", NET));
    assert_eq!(n.modem, mc_core::app::plans::modem_name(driver));
    for m in &s[1..] {
        let n = m.net(&what("the opening"), |n| n.name == "Sunday Net").await;
        assert!(!n.mine && n.net_call == NET && n.me == NetMe::No);
    }

    // They check in one after the other here, so that the numbers are known.
    for (i, traffic) in [(1, NetTraffic::Traffic), (2, NetTraffic::None), (3, NetTraffic::None)] {
        s[i].act(check_in(traffic)).await.unwrap();
        s[0].net(&what("a check-in"), |n| has(n, CALLS[i])).await;
        s[i].net(&what("our check-in"), |n| n.me == NetMe::Sent).await;
    }
    air.say(&format!("{}: NET IN {NET}", CALLS[2])); // the same one heard twice

    // Another station's idea of who runs this net.
    air.say("ZS9BAD: NET OK 1 ZS9BAD");
    air.say("ZS9BAD: NET CLOSE");
    air.say("ZS9BAD: NET OPEN Other Net");
    air.say(&format!("{NET}: NET CLOSE x"));
    // Heard after the confirmation it would mean that this was missed.
    s[0].net(&what("it twice"), |n| n.lines.iter().filter(|l| l.call == CALLS[2]).count() == 2).await;

    // The third misses the confirmation, and checks in again.
    air.deaf(Some(3));
    s[0].step(NetAction::Confirm).await;
    s[2].net(&what("the confirmation"), |n| n.me == NetMe::In).await;
    s[0].net(&what("the list as sent"), |n| n.stations.iter().all(|s| s.confirmed)).await;
    air.deaf(None);
    assert_eq!(s[3].net("", |_| true).await.me, NetMe::Sent);
    s[3].act(check_in(NetTraffic::Priority)).await.unwrap();
    s[0].net(&what("the second check-in"), |n| n.stations.iter().any(|s| !s.confirmed)).await;
    s[0].step(NetAction::Confirm).await;
    let n = s[3].net(&what("the confirmation"), |n| n.me == NetMe::In).await;
    assert!(n.stations.iter().any(|x| x.no == Some(3) && x.call == CALLS[3]), "{:?}", list(&n));

    // One that checked in by voice.
    s[0].act(NetAction::Add { call: "zr6mno".into(), traffic: NetTraffic::None }).await.unwrap();
    s[0].step(NetAction::Confirm).await;
    let whole = [(Some(1), CALLS[1]), (Some(2), CALLS[2]), (Some(3), CALLS[3]), (Some(4), "ZR6MNO")];
    for x in &s[..3] {
        let n = x.net(&what("the whole list"), |n| n.stations.iter().filter(|s| s.confirmed).count() == 4).await;
        assert_eq!((list(&n), n.name.as_str()), (whole.to_vec(), "Sunday Net"), "{driver:?}");
    }

    // Written beforehand; it goes by itself, once, when the turn comes.
    s[3].act(NetAction::Report { text: "All well here".into(), on_turn: true }).await.unwrap();
    s[3].notices();
    s[0].step(NetAction::Next { call: None }).await;
    let n = s[0].net(&what("the report"), |n| n.stations.iter().any(|s| s.spoke_utc.is_some())).await;
    assert_eq!((n.turn.as_deref(), n.then.as_deref()), (None, Some(CALLS[1])), "priority first, then by number");
    assert_eq!(n.lines.last().unwrap().text, "All well here");
    assert!(!s[3].net(&what("our report"), |n| n.turn.is_none()).await.report_on_turn);
    assert_eq!(s[3].notices(), ["turn"]);

    // The next one writes when asked, as any broadcast.
    s[0].step(NetAction::Next { call: None }).await;
    s[1].net(&what("our turn"), |n| n.turn.as_deref() == Some(CALLS[1])).await;
    air.say("ZS9BAD: out of turn");
    s[1].h.call(AppCommand::SendBroadcastMessage { text: "Rain 12 mm".into() }).await.unwrap();
    s[0].net(&what("the second report"), |n| n.stations.iter().filter(|s| s.spoke_utc.is_some()).count() == 2).await;

    // One leaves, and the net is closed.
    s[2].step(NetAction::Leave).await;
    s[0].net(&what("the leaving"), |n| n.stations[1].left_utc.is_some()).await;
    s[0].step(NetAction::Close { silently: false }).await;
    s[3].net(&what("the closing"), |n| n.closed_utc.is_some()).await;
    let n = s[0].net(&what("the end"), |n| n.closed_utc.is_some()).await;
    let csv = dir.path().join("net.csv");
    s[0].h.call(AppCommand::ExportNet { id: n.id, path: csv.to_string_lossy().into() }).await.unwrap();
    let csv = std::fs::read_to_string(csv).unwrap();
    assert!(csv.contains(&format!("Sunday Net,{NET},3,{},priority,", CALLS[3])), "{csv}");
    // Put aside, it is among the past ones.
    for i in [0, 3] {
        let n = s[i].net(&what("the end"), |n| n.closed_utc.is_some()).await;
        s[i].act(NetAction::Dismiss { id: n.id }).await.unwrap();
        let (current, past) = s[i].nets().await;
        assert!(current.is_none());
        assert_eq!(past.len(), 1, "{driver:?}, station {i}");
    }
    // One that only listened was shown the net opened last, and keeps none.
    let (current, past) = s[4].nets().await;
    assert_eq!((current.unwrap().name.as_str(), past.len()), ("Other Net", 0), "{driver:?}");

    let sent = air.sent();
    assert_eq!(sent.iter().filter(|t| t.ends_with("All well here")).count(), 1);
    let from_net: Vec<_> = sent.iter().filter_map(|t| t.strip_prefix("ZS6NET: ")).collect();
    assert_eq!(
        from_net,
        [
            "NET OPEN Sunday Net",
            "NET OK 1 ZS1ABC ZS2DEF ZS5GHI",
            "NET OK 3 ZS5GHI",
            "NET OK 4 ZR6MNO",
            "NET NEXT 3 ZS5GHI ZS1ABC",
            "NET NEXT 1 ZS1ABC ZS2DEF",
            "NET CLOSE"
        ],
        "{driver:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_net_of_five_stations_with_every_modem() {
    let mut all = tokio::task::JoinSet::new();
    for driver in MODEMS {
        all.spawn(a_whole_net(driver));
    }
    while let Some(done) = all.join_next().await {
        done.unwrap();
    }
}

#[tokio::test]
async fn a_check_in_waits_its_time_and_can_be_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let air = Air::default();
    let opts = AppOptions { net_check_in_wait: Some(Duration::from_secs(3600)), ..quick(dir.path(), CALLS[1]) };
    let mut a = App::new(dir.path(), CALLS[1], modem(ModemDriver::VaraHf, &air).await, opts).await;
    assert_eq!(refusal(a.act(check_in(NetTraffic::None)).await), "nets.refused.gone", "no net to check in to");
    air.say(&format!("{NET}: NET OPEN Sunday Net"));
    a.net("the opening", |n| n.name == "Sunday Net").await;
    a.act(check_in(NetTraffic::None)).await.unwrap();
    assert_eq!(a.net("", |_| true).await.me, NetMe::Waiting);
    a.act(NetAction::Leave).await.unwrap();
    assert_eq!(a.net("", |_| true).await.me, NetMe::No);
    // The net closes while a check-in waits: it never goes.
    a.act(check_in(NetTraffic::None)).await.unwrap();
    air.say(&format!("{NET}: NET CLOSE"));
    let n = a.net("the closing", |n| n.closed_utc.is_some()).await;
    assert_eq!((n.me, n.id), (NetMe::No, 0));
    assert!(air.sent().is_empty(), "{:?}", air.sent());
    assert_eq!(a.notices(), ["open"]);
}

#[tokio::test]
async fn a_check_in_waits_for_the_minute_between_broadcasts() {
    let dir = tempfile::tempdir().unwrap();
    let air = Air::default();
    let gap = GapTiming { broadcast: Duration::from_secs(2), beacon: None };
    let opts = AppOptions { gap_timing: Some(gap), ..quick(dir.path(), CALLS[1]) };
    let a = App::new(dir.path(), CALLS[1], modem(ModemDriver::VaraHf, &air).await, opts).await;
    air.say(&format!("{NET}: NET OPEN Sunday Net"));
    a.net("the opening", |_| true).await;
    a.h.call(AppCommand::SendBroadcastMessage { text: "hello".into() }).await.unwrap();
    let from = Instant::now();
    a.act(check_in(NetTraffic::Priority)).await.unwrap();
    a.net("the check-in", |n| n.me == NetMe::Sent).await;
    assert!(from.elapsed() > Duration::from_millis(1500));
    assert_eq!(air.sent(), ["ZS1ABC: hello", "ZS1ABC: NET IN ZS6NET PRI"]);
}

#[tokio::test]
async fn a_net_is_still_there_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let air = Air::default();
    let a = App::new(dir.path(), NET, modem(ModemDriver::Xara, &air).await, quick(dir.path(), NET)).await;
    a.step(open()).await;
    a.net("our net", |n| n.mine).await;
    a.act(NetAction::Add { call: CALLS[1].into(), traffic: NetTraffic::Traffic }).await.unwrap();
    for bad in [NET, "HELLO", "x y"] {
        assert!(a.act(NetAction::Add { call: bad.into(), traffic: NetTraffic::None }).await.is_err(), "{bad}");
    }
    let CommandOk::Snapshot(snap) = a.h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
    let id = snap.active_profile_id;
    a.h.call(AppCommand::SelectProfile { id: None }).await.unwrap();
    assert!(a.h.call(AppCommand::Nets).await.is_err(), "no station, no nets");
    a.h.call(AppCommand::SelectProfile { id }).await.unwrap();
    let n = a.net("the net again", |n| n.mine).await;
    assert_eq!(list(&n), [(None, CALLS[1])]);
    // With no modem to say so, it is closed here only.
    a.act(NetAction::Close { silently: true }).await.unwrap();
    assert_eq!(a.net("the end", |n| n.closed_utc.is_some()).await.ended.as_deref(), Some("ended"));
    a.act(NetAction::Dismiss { id: n.id }).await.unwrap();
    a.act(NetAction::Dismiss { id: n.id }).await.unwrap();
    assert_eq!(a.nets().await, (None, vec![]), "put aside, then deleted");
}

/// A station that left and checks in again: the net is kept with its end, and
/// does not come back when the app starts.
#[tokio::test]
async fn a_net_that_ends_while_a_station_checks_in_again_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let air = Air::default();
    let gap = GapTiming { broadcast: Duration::from_secs(2), beacon: None };
    let opts = AppOptions { gap_timing: Some(gap), ..quick(dir.path(), CALLS[1]) };
    let a = App::new(dir.path(), CALLS[1], modem(ModemDriver::VaraHf, &air).await, opts).await;
    air.say(&format!("{NET}: NET OPEN Sunday Net"));
    a.net("the opening", |_| true).await;
    a.act(check_in(NetTraffic::None)).await.unwrap();
    a.net("the check-in", |n| n.me == NetMe::Sent).await;
    air.say(&format!("{NET}: NET OK 1 ZS1ABC"));
    a.net("the confirmation", |n| n.me == NetMe::In).await;
    tokio::time::sleep(Duration::from_millis(2100)).await;
    a.act(NetAction::Leave).await.unwrap();
    a.net("leaving", |n| n.me == NetMe::Left).await;
    a.act(check_in(NetTraffic::None)).await.unwrap();
    assert_eq!(a.net("", |_| true).await.me, NetMe::Waiting);
    // Taken back: it is where it was before, not a station that only listens.
    a.act(NetAction::Leave).await.unwrap();
    assert_eq!(a.net("", |_| true).await.me, NetMe::Left);
    a.act(check_in(NetTraffic::None)).await.unwrap();
    air.say(&format!("{NET}: NET CLOSE"));
    let n = a.net("the closing", |n| n.closed_utc.is_some()).await;
    a.act(NetAction::Dismiss { id: n.id }).await.unwrap();
    let (now, past) = a.nets().await;
    assert_eq!((now, past.len()), (None, 1));
    assert_eq!(past[0].ended.as_deref(), Some("closed"));
}

#[tokio::test]
async fn a_net_whose_opening_was_missed_is_joined_and_put_aside() {
    let dir = tempfile::tempdir().unwrap();
    let air = Air::default();
    let a = App::new(dir.path(), CALLS[1], modem(ModemDriver::Aether, &air).await, quick(dir.path(), CALLS[1])).await;
    air.say(&format!("{NET}: NET NEXT 2 ZS2DEF ZS5GHI"));
    let n = a.net("the net", |n| n.turn.is_some()).await;
    assert_eq!((n.name.as_str(), list(&n)), ("", vec![(Some(2), "ZS2DEF")]));
    a.act(check_in(NetTraffic::None)).await.unwrap();
    a.net("the check-in", |n| n.me == NetMe::Sent).await;
    // In a net, another one can't be opened.
    assert_eq!(refusal(a.act(open()).await), "nets.refused.inAnother");
    let id = a.net("", |_| true).await.id;
    a.act(NetAction::Dismiss { id }).await.unwrap();
    air.say(&format!("{NET}: NET NEXT 3 ZS5GHI"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(a.nets().await.0, None, "it does not come back by itself");
}

#[tokio::test]
async fn a_net_is_planned_announced_and_added() {
    let dir = tempfile::tempdir().unwrap();
    let air = Air::default();
    let s = stations(ModemDriver::Data2g, dir.path(), &air, 2).await;
    let start = chrono::Utc::now() + chrono::Duration::days(3);
    let d = PlanDraft {
        kind: "net".into(),
        peer: String::new(),
        start_utc: start.format("%Y-%m-%dT%H:%M:00.000Z").to_string(),
        freq_hz: 7_110_000,
        mode: "USB".into(),
        modem: "data2g".into(),
        i_call: false,
        repeat: "weekly".into(),
        note: "Sunday Net".into(),
        move_radio: false,
        share: true,
        replaces: None,
    };
    let plan = |d| s[0].h.call(AppCommand::ProposePlan { plan: d });
    for bad in ["", "x".repeat(25).as_str()] {
        assert!(matches!(plan(PlanDraft { note: bad.into(), ..d.clone() }).await, Err(AppError::Validation { .. })));
    }
    plan(d.clone()).await.unwrap();
    let mine = s[0].plans().await.remove(0);
    assert_eq!((mine.peer.as_str(), mine.state.as_str(), mine.i_call, mine.untold), (NET, "own", true, false));
    let announce = |p: &PlanView| NetAction::Announce { peer: p.peer.clone(), id: p.id.clone() };
    s[0].step(announce(&mine)).await;
    s[0].step(announce(&mine)).await;
    let end = Instant::now() + common::secs(15);
    while s[1].plans().await.is_empty() || air.sent().len() < 2 {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let theirs = s[1].plans().await;
    assert_eq!(theirs.len(), 1, "said twice, offered once");
    let p = &theirs[0];
    assert_eq!((p.kind.as_str(), p.state.as_str(), p.note.as_str()), ("net", "offered", "Sunday Net"));
    assert_eq!((p.freq_hz, &p.start_utc, p.modem.as_str()), (7_110_000, &d.start_utc, "data2g"));
    let accept = AppCommand::AnswerPlan { peer: p.peer.clone(), id: p.id.clone(), accept: true, move_radio: false };
    s[1].h.call(accept).await.unwrap();
    let p = s[1].plans().await.remove(0);
    assert_eq!((p.state.as_str(), p.i_call, p.untold), ("own", false, false));
    assert_eq!(refusal(s[1].act(announce(&p)).await), "nets.refused.gone", "it is not this station's net");
    // A flood of announcements stays bounded.
    for day in 1..=28 {
        air.say(&format!("ZS9BAD: NET AT {day:02}0000Z 7110.0"));
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(s[1].plans().await.len(), 6);
}
