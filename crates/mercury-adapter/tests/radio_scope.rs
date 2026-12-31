//! The IC-7300's own spectrum on the line that also tunes and keys it, against
//! a stand-in radio that streams all the while.
#![cfg(unix)]

use mercury_adapter::cat::fake_icom::{power_on, Icom, Power};
use mercury_adapter::cat::file::builtin;
use mercury_adapter::cat::scope::{ScopeLink, ScopeState};
use mercury_adapter::cat::serial::SerialRadio;
use mercury_adapter::cat::server::{CatServer, Engine};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::time::Instant;

struct Station {
    server: CatServer,
    link: ScopeLink,
    radio: Arc<Mutex<Icom>>,
    power: Power,
}

impl Station {
    async fn with(radio: Icom) -> Station {
        Station::of("Icom IC-7300", radio).await
    }

    async fn of(name: &str, radio: Icom) -> Station {
        let (path, radio, power) = power_on(radio).unwrap();
        let link = ScopeLink::default();
        let file = builtin().into_iter().find(|r| r.name == name).unwrap();
        let line = SerialRadio::open(&path, 115_200).unwrap();
        let engine = Engine::new(file, Box::new(line)).with_scope(link.clone());
        let server = CatServer::start("127.0.0.1:0".parse().unwrap(), engine).await.unwrap();
        Station { server, link, radio, power }
    }

    fn radio(&self) -> Icom {
        self.radio.lock().unwrap().clone()
    }

    async fn reaches(&self, state: ScopeState) {
        let mut s = self.link.state();
        let seen = tokio::time::timeout(Duration::from_secs(10), s.wait_for(|s| *s == state)).await;
        assert!(seen.is_ok(), "never {state:?}: {:?}", *self.link.state().borrow());
    }

    async fn client(&self) -> Rigctl {
        let (r, w) = TcpStream::connect(self.server.addr).await.unwrap().into_split();
        Rigctl(BufReader::new(r), w)
    }
}

struct Rigctl(BufReader<tokio::net::tcp::OwnedReadHalf>, tokio::net::tcp::OwnedWriteHalf);

impl Rigctl {
    async fn ask(&mut self, line: &str) -> String {
        self.1.write_all(format!("{line}\n").as_bytes()).await.unwrap();
        let mut got = String::new();
        self.0.read_line(&mut got).await.unwrap();
        got.trim().to_string()
    }
}

/// Tuned, read and keyed over and over while the picture keeps coming: every
/// answer is the right one, and the radio is unkeyed at once each time.
#[tokio::test(flavor = "multi_thread")]
async fn the_radio_is_tuned_and_keyed_while_it_streams() {
    let st = Station::with(Icom::default()).await;
    let view = st.link.view();
    st.reaches(ScopeState::On).await;
    let mut sweeps = st.link.sweeps();
    let mut rig = st.client().await;
    let (mut slowest, mut pictures) = (Duration::ZERO, 0);
    for i in 0..50u64 {
        let hz = 14_000_000 + i * 1_000;
        assert_eq!(rig.ask(&format!("F {hz}")).await, "RPRT 0");
        assert_eq!(rig.ask("f").await, hz.to_string());
        assert_eq!(rig.ask("T 1").await, "RPRT 0");
        assert!(st.radio().keyed);
        let sent = Instant::now();
        assert_eq!(rig.ask("T 0").await, "RPRT 0");
        slowest = slowest.max(sent.elapsed());
        assert!(!st.radio().keyed);
        pictures += usize::from(sweeps.has_changed().unwrap());
        sweeps.borrow_and_update();
    }
    println!("slowest release {slowest:?}, {pictures} rounds with a new picture");
    assert!(slowest < Duration::from_millis(150), "the release took {slowest:?}");
    assert!(pictures >= 5, "{pictures}");
    assert_eq!(st.radio().keyings.iter().filter(|k| k.1).count(), 50);
    assert_eq!(*st.link.state().borrow(), ScopeState::On);
    let s = sweeps.borrow().clone().unwrap();
    assert_eq!(s.points.len(), 475);
    assert_eq!(s.high_hz - s.low_hz, 200_000);
    drop(view);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_data_flows_only_while_someone_looks_and_the_radio_is_left_as_found() {
    let st = Station::with(Icom { sending: true, ..Icom::default() }).await;
    assert!(!st.radio().sending, "left on by a crash: off at the start");
    let first = st.link.view();
    let second = st.link.view();
    st.reaches(ScopeState::On).await;
    assert!(st.radio().scope_on && st.radio().sending);
    assert!(st.link.set_span(25_000));
    let mut sweeps = st.link.sweeps();
    let narrow = sweeps.wait_for(|s| s.as_ref().is_some_and(|s| s.high_hz - s.low_hz == 50_000));
    tokio::time::timeout(Duration::from_secs(5), narrow).await.unwrap().unwrap();
    drop(first);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(st.radio().sending, "one still looks");
    drop(second);
    st.reaches(ScopeState::Off).await;
    let r = st.radio();
    assert!(!r.sending && !r.scope_on);
    assert_eq!((r.mode, r.span_hz), (1, 100_000), "as it was found");
    assert!(st.link.sweeps().borrow().is_none());
}

/// A radio with more points, in more pieces, on a taller scale.
#[tokio::test(flavor = "multi_thread")]
async fn a_larger_icom_streams_and_obeys_too() {
    let big = Icom { addr: 0x98, pieces: 15, points: 689, ..Icom::default() };
    let st = Station::of("Icom IC-7610", big).await;
    let view = st.link.view();
    st.reaches(ScopeState::On).await;
    let mut sweeps = st.link.sweeps();
    let seen = tokio::time::timeout(Duration::from_secs(5), sweeps.wait_for(|s| s.is_some())).await;
    let s = seen.unwrap().unwrap().clone().unwrap();
    assert_eq!((s.points.len(), s.points[0], s.points[344]), (689, 16, 96));
    let mut rig = st.client().await;
    for _ in 0..10 {
        assert_eq!(rig.ask("T 1").await, "RPRT 0");
        assert!(st.radio().keyed);
        assert_eq!(rig.ask("T 0").await, "RPRT 0");
        assert!(!st.radio().keyed);
    }
    drop(view);
    st.reaches(ScopeState::Off).await;
    assert!(!st.radio().sending);
}

/// A width set on the radio by hand is not undone when the page closes.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_operator_changed_on_the_radio_stays() {
    let st = Station::with(Icom { scope_on: true, ..Icom::default() }).await;
    let view = st.link.view();
    st.reaches(ScopeState::On).await;
    st.radio.lock().unwrap().mode = 0;
    st.radio.lock().unwrap().span_hz = 5_000;
    drop(view);
    st.reaches(ScopeState::Off).await;
    let r = st.radio();
    assert_eq!((r.scope_on, r.mode, r.span_hz), (true, 0, 5_000));
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_app_leaves_the_radio_quiet_and_unkeyed() {
    let st = Station::with(Icom::default()).await;
    let _view = st.link.view();
    st.reaches(ScopeState::On).await;
    let mut rig = st.client().await;
    rig.ask("T 1").await;
    let (radio, _power) = (st.radio, st.power);
    st.server.shutdown().await;
    let r = radio.lock().unwrap().clone();
    assert!(!r.keyed && !r.sending && !r.scope_on);
    // Unkeyed first, before anything about the scope.
    let off = r.heard.iter().rposition(|c| c.ends_with(&[0x27, 0x11, 0, 0xFD])).unwrap();
    let unkeyed = r.heard.iter().rposition(|c| c.ends_with(&[0x1C, 0, 0, 0xFD])).unwrap();
    assert!(unkeyed < off);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_radio_that_refuses_says_so_and_still_works() {
    let st = Station::with(Icom { refuses: true, ..Icom::default() }).await;
    let first = st.link.view();
    st.reaches(ScopeState::Refused).await;
    let mut rig = st.client().await;
    assert_eq!(rig.ask("f").await, "14105000");
    // Set right on the radio: the page opened again gets it.
    st.radio.lock().unwrap().refuses = false;
    drop(first);
    let _again = st.link.view();
    st.reaches(ScopeState::On).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_radio_that_agrees_and_sends_nothing_is_not_waited_for() {
    let st = Station::with(Icom { empty: true, ..Icom::default() }).await;
    let _view = st.link.view();
    st.reaches(ScopeState::NoData).await;
    assert!(!st.radio().sending);
}

/// The data gets in the way of the answers: the data goes, control stays.
#[tokio::test(flavor = "multi_thread")]
async fn scope_data_in_the_way_of_commands_is_switched_off() {
    let st = Station::with(Icom { deaf_while_sending: true, ..Icom::default() }).await;
    let _view = st.link.view();
    let mut rig = st.client().await;
    let mut s = st.link.state();
    // The switch-on itself is answered by silence, or two commands after it are.
    let asked = Instant::now();
    while *s.borrow_and_update() != ScopeState::Stopped && asked.elapsed() < Duration::from_secs(8) {
        rig.ask("f").await;
    }
    println!("{:?} after {:?}", *s.borrow(), asked.elapsed());
    assert_eq!(rig.ask("T 1").await, "RPRT 0");
    assert!(st.radio().keyed);
    assert_eq!(rig.ask("T 0").await, "RPRT 0");
    assert!(!st.radio().keyed);
    assert!(!st.radio().sending, "{:?}", st.radio().heard.last());
    assert_eq!(rig.ask("f").await, "14105000");
}

/// Opened while transmitting: nothing about the scope is sent until the end.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_asked_of_the_scope_during_a_transmission() {
    let st = Station::with(Icom::default()).await;
    let mut rig = st.client().await;
    rig.ask("T 1").await;
    let before = st.radio().heard.len();
    let _view = st.link.view();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(st.radio().heard.len(), before);
    rig.ask("T 0").await;
    st.reaches(ScopeState::On).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_command_lost_among_the_data_is_sent_again() {
    let st = Station::with(Icom::default()).await;
    let _view = st.link.view();
    st.reaches(ScopeState::On).await;
    let mut rig = st.client().await;
    rig.ask("T 1").await;
    st.radio.lock().unwrap().lose = 1;
    assert_eq!(rig.ask("T 0").await, "RPRT 0");
    assert!(!st.radio().keyed);
    assert_eq!(*st.link.state().borrow(), ScopeState::On);
}
