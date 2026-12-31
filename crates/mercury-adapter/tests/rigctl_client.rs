//! The rigctld client task against the fake rigctld (M3b Task 2).

use mercury_adapter::fake_rig::FakeRigctld;
use mercury_adapter::rigctl::{
    probe, Level, PollRate, PttReading, RigCaps, RigClient, RigClientCmd, RigLink, RigMsg, RigReply, RigRequest,
};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::{timeout, Instant};

struct Rig {
    fake: FakeRigctld,
    cmds: mpsc::Sender<RigClientCmd>,
    out: mpsc::Receiver<RigMsg>,
    _task: tokio::task::AbortHandle,
}

async fn start_with(fake: FakeRigctld) -> Rig {
    let (cmds, cmd_rx) = mpsc::channel(16);
    let (out_tx, out) = mpsc::channel(256);
    // Reconnect quickly in tests: a fiftieth of the real backoff.
    let task = RigClient::spawn_with(fake.addr.to_string(), cmd_rx, out_tx, |d| d / 50);
    Rig { fake, cmds, out, _task: task }
}

async fn start() -> Rig {
    start_with(FakeRigctld::start().await).await
}

/// The next message matching `pred` within `within`, or panic.
async fn until(rig: &mut Rig, within: Duration, mut pred: impl FnMut(&RigMsg) -> bool) -> RigMsg {
    let end = Instant::now() + within;
    loop {
        match timeout(end.saturating_duration_since(Instant::now()), rig.out.recv()).await {
            Ok(Some(m)) if pred(&m) => return m,
            Ok(Some(_)) => {}
            Ok(None) => panic!("client ended"),
            Err(_) => panic!("nothing matching within {within:?}"),
        }
    }
}

/// Every message for `d`.
async fn collect(rig: &mut Rig, d: Duration) -> Vec<RigMsg> {
    let end = Instant::now() + d;
    let mut v = vec![];
    while let Ok(Some(m)) = timeout(end.saturating_duration_since(Instant::now()), rig.out.recv()).await {
        v.push(m);
    }
    v
}

async fn up(rig: &mut Rig) {
    until(rig, Duration::from_secs(3), |m| matches!(m, RigMsg::Link(RigLink::Up))).await;
}

fn count(log: &[String], prefix: &str) -> usize {
    log.iter().filter(|l| l.starts_with(prefix)).count()
}

#[tokio::test]
async fn connect_reads_caps_then_reports_up() {
    let mut rig = start().await;
    let first = collect(&mut rig, Duration::from_millis(400)).await;
    let kinds: Vec<&str> = first
        .iter()
        .filter_map(|m| match m {
            RigMsg::Link(RigLink::Connecting) => Some("connecting"),
            RigMsg::Caps(_) => Some("caps"),
            RigMsg::Link(RigLink::Up) => Some("up"),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, ["connecting", "caps", "up"]);
    assert_eq!(rig.fake.log().first().map(String::as_str), Some("+\\dump_caps"));
}

#[tokio::test]
async fn external_hamlib_in_vfo_mode_accepts_reads_and_writes() {
    let Some(program) = std::env::var_os("MC_RIGCTLD").filter(|v| !v.is_empty()) else {
        eprintln!("SKIP: set MC_RIGCTLD to run the VFO mode test");
        return;
    };
    let addr = mercury_adapter::fake_rig::listen_addr();
    let _daemon = tokio::process::Command::new(program)
        .args(["-m", "1", "-P", "RIG", "-o", "-T", "127.0.0.1", "-t", &addr.port().to_string()])
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let addr = addr.to_string();
    let (cmds, cmd_rx) = mpsc::channel(16);
    let (out_tx, mut out) = mpsc::channel(16);
    let client = RigClient::spawn_with(addr.clone(), cmd_rx, out_tx, |d| d / 4);
    timeout(Duration::from_secs(8), async {
        let mut readings = (false, false, false);
        while readings != (true, true, true) {
            match out.recv().await.expect("rig client stopped") {
                RigMsg::Freq(hz) if hz > 0 => readings.0 = true,
                RigMsg::Mode { .. } => readings.1 = true,
                RigMsg::Ptt(PttReading::Off) => readings.2 = true,
                _ => {}
            }
        }
    })
    .await
    .expect("VFO mode should report frequency, mode and PTT");

    let steps = probe(&addr, Duration::from_secs(2)).await;
    assert!(steps.iter().all(|step| step.ok == Some(true)), "{steps:?}");

    cmds.send(RigClientCmd::Request { id: 1, req: RigRequest::SetFreq(7_105_000) }).await.unwrap();
    timeout(Duration::from_secs(4), async {
        while let Some(msg) = out.recv().await {
            if let RigMsg::Done { id: 1, result } = msg {
                assert_eq!(result, Ok(RigReply::Ok));
                return;
            }
        }
        panic!("rig client stopped");
    })
    .await
    .expect("the set-frequency command should complete");
    client.abort();
}

/// A radio that stays silent is explained in words, with the code kept.
#[tokio::test]
async fn probe_explains_a_radio_that_does_not_answer() {
    use mercury_adapter::cat::{file::builtin, server::CatServer, server::Engine, server::Port, server::Reply};
    struct Silent;
    impl Port for Silent {
        fn transact(&mut self, _: &[u8], reply: Reply) -> std::io::Result<Vec<u8>> {
            match reply {
                Reply::None => Ok(vec![]),
                Reply::Bytes(_) => Err(std::io::ErrorKind::TimedOut.into()),
            }
        }
    }
    let radio = builtin().into_iter().find(|r| r.name == "Xiegu G90").unwrap();
    let any = "127.0.0.1:0".parse().unwrap();
    let server = CatServer::start(any, Engine::new(radio, Box::new(Silent))).await.unwrap();
    let steps = probe(&server.addr.to_string(), Duration::from_secs(2)).await;
    assert_eq!((steps[2].name, steps[2].ok), ("frequency", Some(false)));
    assert!(steps[2].detail.starts_with("the radio did not answer (RPRT -6)"), "{steps:?}");
}

/// One missed command, as just after the port was opened, is not a silent radio.
#[tokio::test]
async fn probe_asks_a_radio_that_missed_a_command_again() {
    use mercury_adapter::cat::server::{fake::FakeRadio, CatServer, Engine, Port, Reply};
    struct Misses(u32, FakeRadio);
    impl Port for Misses {
        fn transact(&mut self, cmd: &[u8], reply: Reply) -> std::io::Result<Vec<u8>> {
            if reply != Reply::None && self.0 > 0 {
                self.0 -= 1;
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.1.transact(cmd, reply)
        }
    }
    let radio = mercury_adapter::cat::file::builtin().into_iter().find(|r| r.name == "Xiegu G90").unwrap();
    let (fake, _log) = FakeRadio::new(radio.clone(), "FEFEE0A403", "FD", true);
    let any = "127.0.0.1:0".parse().unwrap();
    let server = CatServer::start(any, Engine::new(radio, Box::new(Misses(2, fake)))).await.unwrap();
    let steps = probe(&server.addr.to_string(), Duration::from_secs(2)).await;
    assert_eq!((steps[2].name, steps[2].ok), ("frequency", Some(true)), "{steps:?}");
}

/// Built-in radio control does not ask the radio for its mode, which is no
/// fault: the test says so instead of showing its error code.
#[tokio::test]
async fn probe_of_built_in_control_skips_a_mode_it_cannot_read() {
    use mercury_adapter::cat::{file::builtin, server::fake::FakeRadio, server::CatServer, server::Engine};
    let engine = || {
        let radio = builtin().into_iter().find(|r| r.name == "Xiegu G90").unwrap();
        let (fake, _log) = FakeRadio::new(radio.clone(), "FEFEE0A403", "FD", true);
        Engine::new(radio, Box::new(fake))
    };
    let any = "127.0.0.1:0".parse().unwrap();
    let yes = Some(true);

    let server = CatServer::start(any, engine()).await.unwrap();
    let steps = probe(&server.addr.to_string(), Duration::from_secs(2)).await;
    let got: Vec<_> = steps.iter().map(|s| (s.name, s.ok)).collect();
    assert_eq!(got, [("connect", yes), ("caps", yes), ("frequency", yes), ("mode", None), ("ptt", yes)], "{steps:?}");
    assert!(!steps[3].detail.contains("RPRT"), "{steps:?}");

    // Once a mode has been set, that one is shown.
    let mut set = engine();
    assert_eq!(set.answer("M PKTUSB 3000").unwrap(), "RPRT 0\n");
    let server = CatServer::start(any, set).await.unwrap();
    let steps = probe(&server.addr.to_string(), Duration::from_secs(2)).await;
    assert_eq!((steps[3].ok, steps[3].detail.as_str()), (yes, "PKTUSB, 3000 Hz"));
}

#[tokio::test]
async fn idle_polls_t_every_second_and_active_every_250ms() {
    let mut rig = start().await;
    up(&mut rig).await;
    let before = count(&rig.fake.log(), "+t");
    collect(&mut rig, Duration::from_millis(2000)).await;
    let idle = count(&rig.fake.log(), "+t") - before;
    assert!((1..=3).contains(&idle), "idle: {idle} polls in 2 s");
    rig.cmds.send(RigClientCmd::Rate(PollRate::Active)).await.unwrap();
    collect(&mut rig, Duration::from_millis(100)).await;
    let before = count(&rig.fake.log(), "+t");
    collect(&mut rig, Duration::from_millis(1000)).await;
    let active = count(&rig.fake.log(), "+t") - before;
    assert!((3..=5).contains(&active), "active: {active} polls in 1 s");
}

#[tokio::test]
async fn a_slow_reply_is_unknown_not_off() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.fake.delay(Duration::from_millis(300));
    rig.cmds.send(RigClientCmd::Rate(PollRate::Active)).await.unwrap();
    // Let anything sent before the switch (idle timeout 500 ms) finish.
    collect(&mut rig, Duration::from_millis(1200)).await;
    let msgs = collect(&mut rig, Duration::from_millis(1200)).await;
    let ptt: Vec<&PttReading> =
        msgs.iter().filter_map(|m| if let RigMsg::Ptt(p) = m { Some(p) } else { None }).collect();
    assert!(ptt.iter().any(|p| matches!(p, PttReading::Unknown { .. })), "{ptt:?}");
    assert!(!ptt.iter().any(|p| matches!(p, PttReading::Off)), "a late reply must never read as off: {ptt:?}");
}

#[tokio::test]
async fn a_slow_rigctld_is_never_overloaded_into_a_lost_link() {
    // Final review #4: one request in flight per client (design §5). A
    // rigctld answering in 300 ms during activity must not build a backlog
    // until the link is taken as lost.
    let mut rig = start().await;
    up(&mut rig).await;
    rig.fake.delay(Duration::from_millis(300));
    rig.cmds.send(RigClientCmd::Rate(PollRate::Active)).await.unwrap();
    let msgs = collect(&mut rig, Duration::from_secs(10)).await;
    assert!(!msgs.iter().any(|m| matches!(m, RigMsg::Link(RigLink::Lost { .. }))), "{msgs:?}");
    // No backlog: a request now is answered within its own timeout.
    rig.cmds.send(RigClientCmd::Request { id: 99, req: RigRequest::GetFreq }).await.unwrap();
    let done = until(&mut rig, Duration::from_secs(2), |m| matches!(m, RigMsg::Done { id: 99, .. })).await;
    assert!(matches!(done, RigMsg::Done { result: Ok(RigReply::Freq(_)), .. }), "{done:?}");
}

/// While transmitting a slow radio is asked for more than it can answer. That
/// must not leave a queue of old polls that keeps the radio busy afterwards.
#[tokio::test]
async fn a_slow_radio_is_left_alone_once_the_transmission_ends() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.fake.delay(Duration::from_millis(150));
    rig.cmds.send(RigClientCmd::Rate(PollRate::Active)).await.unwrap();
    rig.fake.set_ptt(true);
    collect(&mut rig, Duration::from_secs(8)).await;
    rig.fake.set_ptt(false);
    rig.cmds.send(RigClientCmd::Rate(PollRate::Idle)).await.unwrap();
    collect(&mut rig, Duration::from_millis(1500)).await;
    let before = rig.fake.log().len();
    collect(&mut rig, Duration::from_secs(2)).await;
    let asked = rig.fake.log().len() - before;
    assert!(asked <= 9, "PTT, frequency and mode once a second, but {asked} requests in 2 s");
}

#[tokio::test]
async fn rprt_to_t_is_unknown() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.fake.ptt_error(Some(-11));
    let m = until(&mut rig, Duration::from_secs(3), |m| matches!(m, RigMsg::Ptt(PttReading::Unknown { .. }))).await;
    let RigMsg::Ptt(PttReading::Unknown { reason }) = m else { unreachable!() };
    assert!(reason.contains("-11"), "{reason}");
}

#[tokio::test]
async fn requests_queue_and_complete() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.cmds.send(RigClientCmd::Request { id: 7, req: RigRequest::SetFreq(7_105_000) }).await.unwrap();
    rig.cmds.send(RigClientCmd::Request { id: 8, req: RigRequest::GetFreq }).await.unwrap();
    let done = until(&mut rig, Duration::from_secs(2), |m| matches!(m, RigMsg::Done { id: 7, .. })).await;
    assert!(matches!(done, RigMsg::Done { result: Ok(RigReply::Ok), .. }), "{done:?}");
    let done = until(&mut rig, Duration::from_secs(2), |m| matches!(m, RigMsg::Done { id: 8, .. })).await;
    assert!(matches!(done, RigMsg::Done { result: Ok(RigReply::Freq(7_105_000)), .. }), "{done:?}");
    assert_eq!(rig.fake.freq(), 7_105_000);
    // A successful set is followed by a fresh reading.
    until(&mut rig, Duration::from_secs(2), |m| matches!(m, RigMsg::Freq(7_105_000))).await;
}

#[tokio::test]
async fn request_while_down_fails_fast() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.fake.kill();
    until(&mut rig, Duration::from_secs(3), |m| matches!(m, RigMsg::Link(RigLink::Lost { .. }))).await;
    let sent = Instant::now();
    rig.cmds.send(RigClientCmd::Request { id: 1, req: RigRequest::SetFreq(7_000_000) }).await.unwrap();
    let done = until(&mut rig, Duration::from_secs(1), |m| matches!(m, RigMsg::Done { id: 1, .. })).await;
    assert!(sent.elapsed() < Duration::from_millis(50), "{:?}", sent.elapsed());
    assert!(matches!(&done, RigMsg::Done { result: Err(e), .. } if e == "rig link down"), "{done:?}");
}

#[tokio::test]
async fn restart_reconnects_on_backoff() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.fake.kill();
    until(&mut rig, Duration::from_secs(3), |m| matches!(m, RigMsg::Link(RigLink::Lost { .. }))).await;
    // Several retries fail while it is down: still only one Lost.
    let down = collect(&mut rig, Duration::from_millis(700)).await;
    assert!(!down.iter().any(|m| matches!(m, RigMsg::Link(RigLink::Lost { .. }))), "{down:?}");
    rig.fake.restart().await;
    up(&mut rig).await;
}

#[tokio::test]
async fn meters_poll_only_while_keyed() {
    let caps = RigCaps {
        model: "Fake".into(),
        can_set_freq: true,
        can_set_mode: true,
        can_get_mode: true,
        can_get_ptt: true,
        get_levels: vec![Level::RfPower, Level::Swr],
        set_levels: vec![Level::RfPower],
        ..RigCaps::default()
    };
    let fake = FakeRigctld::start().await;
    fake.caps(caps);
    let mut rig = start_with(fake).await;
    up(&mut rig).await;
    rig.cmds.send(RigClientCmd::Rate(PollRate::Active)).await.unwrap();
    rig.fake.set_ptt(true);
    until(&mut rig, Duration::from_secs(2), |m| matches!(m, RigMsg::Meter(Level::Swr, _))).await;
    assert_eq!(count(&rig.fake.log(), "+l ALC"), 0, "ALC is not in the caps");
    rig.fake.set_ptt(false);
    until(&mut rig, Duration::from_secs(2), |m| matches!(m, RigMsg::Ptt(PttReading::Off))).await;
    collect(&mut rig, Duration::from_millis(100)).await;
    let swr = count(&rig.fake.log(), "+l SWR");
    collect(&mut rig, Duration::from_millis(800)).await;
    assert_eq!(count(&rig.fake.log(), "+l SWR"), swr, "no meter polls while unkeyed");
}

#[tokio::test]
async fn the_client_never_sends_t_1() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.cmds.send(RigClientCmd::Rate(PollRate::Active)).await.unwrap();
    for (id, req) in [
        RigRequest::SetFreq(7_100_000),
        RigRequest::SetMode { mode: "PKTUSB".into(), passband_hz: 3000 },
        RigRequest::SetVfo("VFOB".into()),
        RigRequest::SetSplit { on: true, tx_vfo: "VFOA".into() },
        RigRequest::SetLevel(Level::RfPower, 0.5),
        RigRequest::PttOff,
    ]
    .into_iter()
    .enumerate()
    {
        rig.cmds.send(RigClientCmd::Request { id: id as u64, req }).await.unwrap();
    }
    rig.fake.set_ptt(true);
    collect(&mut rig, Duration::from_millis(1500)).await;
    let log = rig.fake.log();
    assert_eq!(count(&log, "+T 0"), 1);
    assert_eq!(count(&log, "+T 1"), 0, "{log:?}");
    assert_eq!(count(&log, "T 1"), 0);
}

/// Audit M4: when rigctld goes away, the request in flight and those queued
/// behind it are answered (with an error) at once, not left to the app's timeout.
#[tokio::test]
async fn a_lost_link_answers_every_open_request() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.fake.delay(Duration::from_millis(800));
    for id in [41, 42, 43] {
        rig.cmds.send(RigClientCmd::Request { id, req: RigRequest::SetFreq(7_105_000) }).await.unwrap();
    }
    // 41 reaches rigctld (in flight); 42 and 43 wait behind it in the client.
    let end = Instant::now() + Duration::from_secs(5);
    while !rig.fake.log().iter().any(|l| l.starts_with("+F")) {
        assert!(Instant::now() < end, "41 never reached rigctld");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    rig.fake.kill();
    let mut answered = vec![];
    let msgs = collect(&mut rig, Duration::from_secs(2)).await;
    for m in &msgs {
        if let RigMsg::Done { id, result } = m {
            let Err(why) = result else { panic!("{id}: {result:?}") };
            assert!(why.contains("lost"), "{id} answered by the lost link, not later: {why}");
            answered.push(*id);
        }
    }
    answered.sort();
    assert_eq!(answered, [41, 42, 43], "{msgs:?}");
}

/// A radio switched off, with rigctld still there, is lost and not "connected"
/// with its last frequency; it is back by itself. While transmitting, a radio
/// may be silent.
#[tokio::test]
async fn a_radio_that_goes_silent_is_lost_until_it_answers() {
    let mut rig = start().await;
    up(&mut rig).await;
    rig.cmds.send(RigClientCmd::Rate(PollRate::Active)).await.unwrap();
    collect(&mut rig, Duration::from_millis(300)).await;
    rig.fake.silent(true);
    let msgs = collect(&mut rig, Duration::from_millis(4500)).await;
    assert!(!msgs.iter().any(|m| matches!(m, RigMsg::Link(_))), "{msgs:?}");
    rig.cmds.send(RigClientCmd::Rate(PollRate::Idle)).await.unwrap();
    until(
        &mut rig,
        Duration::from_secs(6),
        |m| matches!(m, RigMsg::Link(RigLink::Lost { reason }) if reason.contains("does not answer")),
    )
    .await;
    rig.fake.silent(false);
    up(&mut rig).await;
}
