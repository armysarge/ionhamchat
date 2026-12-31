//! Planned contacts (plan/1), through the service: two apps over the fake
//! Mercury pair or two scripted modems, and one app whose clock the test moves.
#![cfg(feature = "sim")]

mod common;
#[path = "common/modems.rs"]
mod modems;

use chrono::{DateTime, Duration as Span, Utc};
use mc_core::app::{
    spawn_app, AppCommand, AppError, AppEvent, AppHandle, AppOptions, AppSnapshot, CommandOk, EventEnvelope,
    FrequencyEntry, ModemState, PlanDraft, PlanView, RigConfig, RigLinkView, RigPttView, Schedule, ScheduleSlot,
    WaitTiming,
};
use mc_core::profile::{ModemTarget, StationProfile};
use mc_storage::Store;
use mercury_adapter::fake::FakeNet;
use mercury_adapter::fake_rig::FakeRigctld;
use mercury_adapter::ModemDriver;
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;
use tokio::sync::broadcast::Receiver;
use tokio::time::Instant;

const A: &str = "ZS6ABC";
const B: &str = "ZS6PEER";
const HZ: u64 = 7_105_000;
/// FakeRigctld's starting dial.
const START_HZ: u64 = 14_074_000;

struct App {
    h: AppHandle,
    rx: Receiver<EventEnvelope>,
}

impl App {
    async fn new(root: &Path, call: &str, modem: ModemTarget, opts: AppOptions) -> App {
        let opts = AppOptions {
            sim_root: Some(root.join(call)),
            stations_root: Some(root.join(call).join("stations")),
            plan_tick: Some(Duration::from_millis(30)),
            wait_timing: Some(WaitTiming { settle: Duration::ZERO, ..WaitTiming::default() }),
            ..opts
        };
        let h = spawn_app(Store::open_in_memory().unwrap(), opts);
        let p = StationProfile { modem, ..StationProfile::new_existing(call) };
        let CommandOk::Profile(p) = h.call(AppCommand::SaveProfile { profile: p }).await.unwrap() else { panic!() };
        let rx = h.subscribe();
        h.call(AppCommand::SelectProfile { id: Some(p.id) }).await.unwrap();
        let a = App { h, rx };
        a.until("listening", |s| matches!(s.modem, ModemState::Listening | ModemState::Ready)).await;
        a
    }

    async fn snap(&self) -> AppSnapshot {
        let CommandOk::Snapshot(s) = self.h.call(AppCommand::Snapshot).await.unwrap() else { panic!() };
        s
    }

    async fn until(&self, what: &str, pred: impl Fn(&AppSnapshot) -> bool) {
        let end = Instant::now() + common::secs(15);
        while !pred(&self.snap().await) {
            assert!(Instant::now() < end, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn plans(&self) -> Vec<PlanView> {
        let CommandOk::Plans { plans } = self.h.call(AppCommand::Plans).await.unwrap() else { panic!() };
        plans
    }

    /// The one plan there is, once `pred` holds for it.
    async fn plan(&self, what: &str, pred: impl Fn(&PlanView) -> bool) -> PlanView {
        let end = Instant::now() + common::secs(15);
        loop {
            let plans = self.plans().await;
            if let Some(p) = plans.iter().find(|p| pred(p)) {
                return p.clone();
            }
            assert!(Instant::now() < end, "timed out waiting for {what}: {plans:?}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn state(&self, state: &str) -> PlanView {
        self.plan(state, |p| p.state == state).await
    }

    /// The next notice of a planned contact.
    async fn notice(&mut self) -> (String, PlanView) {
        let end = Instant::now() + common::secs(15);
        loop {
            let e = tokio::time::timeout_at(end, self.rx.recv()).await.expect("a notice").unwrap();
            if let AppEvent::PlanNotice { kind, plan } = e.event {
                return (kind, *plan);
            }
        }
    }

    /// The notices so far, by kind.
    async fn notices(&mut self) -> Vec<String> {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let mut kinds = Vec::new();
        while let Ok(e) = self.rx.try_recv() {
            if let AppEvent::PlanNotice { kind, .. } = e.event {
                kinds.push(kind);
            }
        }
        kinds
    }

    async fn propose(&self, d: PlanDraft) -> PlanView {
        let before: Vec<String> = self.plans().await.into_iter().map(|p| p.id).collect();
        let CommandOk::Plans { plans } = self.h.call(AppCommand::ProposePlan { plan: d }).await.unwrap() else {
            panic!()
        };
        plans.into_iter().find(|p| !before.contains(&p.id)).expect("the new plan")
    }

    async fn answer(&self, p: &PlanView, accept: bool) {
        let cmd = AppCommand::AnswerPlan { peer: p.peer.clone(), id: p.id.clone(), accept, move_radio: false };
        self.h.call(cmd).await.unwrap();
    }

    async fn cancel(&self, p: &PlanView) {
        self.h.call(AppCommand::CancelPlan { peer: p.peer.clone(), id: p.id.clone() }).await.unwrap();
    }

    async fn finish(&self, p: &PlanView, go_back: bool) -> Result<CommandOk, AppError> {
        self.h.call(AppCommand::FinishPlan { peer: p.peer.clone(), id: p.id.clone(), go_back }).await
    }

    async fn rig(&self, rig: &FakeRigctld) {
        let config = RigConfig::external("127.0.0.1", rig.addr.port());
        self.h.call(AppCommand::SetRigConfig { config }).await.unwrap();
        self.until("the rig", |s| s.rig.link == RigLinkView::Up && s.rig.ptt != RigPttView::Unknown).await;
        self.until("its frequency", |s| s.rig.frequency.is_some()).await;
    }
}

fn utc(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

fn draft(peer: &str, start: DateTime<Utc>) -> PlanDraft {
    PlanDraft {
        kind: "contact".into(),
        peer: peer.into(),
        start_utc: utc(start),
        freq_hz: HZ,
        mode: "USB".into(),
        modem: "mercury".into(),
        i_call: true,
        repeat: "never".into(),
        note: "héllo again".into(),
        move_radio: false,
        share: true,
        replaces: None,
    }
}

fn in_an_hour() -> DateTime<Utc> {
    DateTime::from_timestamp(Utc::now().timestamp() + 3600, 0).unwrap()
}

async fn mercuries(root: &Path) -> (std::sync::Arc<FakeNet>, App, App) {
    let net = FakeNet::start().await;
    let target = |base: u16, bcast: u16| ModemTarget::Existing {
        host: "127.0.0.1".into(),
        control_port: base,
        data_port: base + 1,
        broadcast_port: Some(bcast),
        telemetry_url: None,
    };
    let a = App::new(root, A, target(net.a_base, net.a_bcast), AppOptions::default()).await;
    let b = App::new(root, B, target(net.b_base, net.b_bcast), AppOptions::default()).await;
    (net, a, b)
}

async fn link(a: &App, b: &App) {
    a.h.call(AppCommand::Call { peer: B.into() }).await.unwrap();
    a.until("A's session", |s| s.session.is_some()).await;
    b.until("B's session", |s| s.session.is_some()).await;
}

async fn unlinked(a: &App, b: &App) {
    let idle = |s: &AppSnapshot| s.session.is_none() && matches!(s.modem, ModemState::Listening | ModemState::Ready);
    a.until("A idle", idle).await;
    b.until("B idle", idle).await;
}

async fn hang_up(a: &App, b: &App) {
    a.h.call(AppCommand::Disconnect).await.unwrap();
    unlinked(a, b).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_contact_is_agreed_and_called_off_with_every_modem() {
    use ModemDriver::*;
    let one = |driver: ModemDriver| async move {
        let dir = tempfile::tempdir().unwrap();
        let (_net, mut a, mut b) = if driver == Mercury {
            let (net, a, b) = mercuries(dir.path()).await;
            (Some(net), a, b)
        } else {
            let ports = modems::linked(driver).await;
            let a = App::new(dir.path(), A, modems::target(driver, ports[0]), AppOptions::default()).await;
            let b = App::new(dir.path(), B, modems::target(driver, ports[1]), AppOptions::default()).await;
            (None, a, b)
        };
        // Made with no link: it goes out on the next one.
        let start = in_an_hour();
        let modem = mc_core::app::plans::modem_name(driver).to_string();
        let mine = a.propose(PlanDraft { modem: modem.clone(), repeat: "weekly".into(), ..draft(B, start) }).await;
        assert_eq!((mine.state.as_str(), mine.untold), ("proposed", true));
        link(&a, &b).await;
        let (kind, theirs) = b.notice().await;
        assert_eq!((kind.as_str(), theirs.peer.as_str(), theirs.i_call), ("offered", A, false));
        assert_eq!((theirs.start_utc.as_str(), theirs.freq_hz), (utc(start).as_str(), HZ));
        assert_eq!((theirs.mode.as_str(), &theirs.modem, theirs.note.as_str()), ("USB", &modem, "héllo again"));
        assert_eq!((theirs.repeat.as_str(), theirs.clock_off_s, &theirs.id), ("weekly", None, &mine.id));
        b.answer(&theirs, true).await;
        assert_eq!(a.notice().await.0, "accepted");
        assert!(!b.state("agreed").await.untold);
        a.cancel(&mine).await;
        assert_eq!(b.notice().await.0, "cancelled");
        let mine = a.plan("the confirmation", |p| p.state == "cancelled" && !p.untold).await;
        assert_eq!(mine.detail.as_deref(), Some("me"));
        assert_eq!(b.state("cancelled").await.detail.as_deref(), Some("them"));
    };
    tokio::join!(one(Mercury), one(VaraHf), one(Xara), one(Data2g), one(Aether));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_drops_at_any_step_only_delays() {
    let dir = tempfile::tempdir().unwrap();
    let (net, mut a, mut b) = mercuries(dir.path()).await;
    // Everything A or B says from here on is lost with the link.
    let lose = |from: usize| net.set_hold_from(from, true);
    let drop_it = || async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        net.take_held();
        net.drop_link();
        net.set_hold_from(0, false);
        net.set_hold_from(1, false);
        unlinked(&a, &b).await;
    };
    // The proposal is lost.
    link(&a, &b).await;
    lose(0);
    let mine = a.propose(draft(B, in_an_hour())).await;
    drop_it().await;
    assert!(b.plans().await.is_empty());
    link(&a, &b).await;
    let theirs = b.state("offered").await;
    // The answer is lost: A asks again, and B's operator is not asked twice.
    lose(1);
    b.answer(&theirs, true).await;
    drop_it().await;
    assert_eq!(a.state("proposed").await.id, mine.id);
    link(&a, &b).await;
    a.state("agreed").await;
    assert_eq!(b.plans().await.len(), 1);
    // The cancellation is lost, then its confirmation.
    lose(0);
    a.cancel(&mine).await;
    drop_it().await;
    assert!(a.state("cancelled").await.untold && b.state("agreed").await.id == mine.id);
    link(&a, &b).await;
    b.state("cancelled").await;
    a.plan("the confirmation", |p| !p.untold).await;
    assert_eq!(b.notices().await, ["offered", "cancelled"], "a repeat says nothing new");
    assert_eq!(a.notices().await, ["accepted"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_given_without_a_link_goes_on_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let (_net, a, b) = mercuries(dir.path()).await;
    let (yes, no) = (a.propose(draft(B, in_an_hour())).await, a.propose(draft(B, in_an_hour() + Span::hours(1))).await);
    link(&a, &b).await;
    b.plan("both", |p| p.id == no.id).await;
    hang_up(&a, &b).await;
    let get = |app: &App, id: String| {
        let h = app.h.clone();
        async move {
            let CommandOk::Plans { plans } = h.call(AppCommand::Plans).await.unwrap() else { panic!() };
            plans.into_iter().find(|p| p.id == id).unwrap()
        }
    };
    b.answer(&get(&b, yes.id.clone()).await, true).await;
    b.answer(&get(&b, no.id.clone()).await, false).await;
    assert!(get(&b, yes.id.clone()).await.untold && get(&b, no.id.clone()).await.untold);
    link(&a, &b).await;
    a.state("agreed").await;
    assert_eq!(a.state("declined").await.detail.as_deref(), Some("them"));
    assert!(!get(&b, yes.id).await.untold && !get(&b, no.id).await.untold);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_time_takes_the_place_of_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let (_net, mut a, b) = mercuries(dir.path()).await;
    link(&a, &b).await;
    let first = a.propose(draft(B, in_an_hour())).await;
    let theirs = b.state("offered").await;
    let later = in_an_hour() + Span::hours(3);
    let d = PlanDraft { replaces: Some(theirs.id.clone()), i_call: false, ..draft(A, later) };
    let second = b.propose(d.clone()).await;
    let (kind, offered) = a.notice().await;
    assert_eq!((kind.as_str(), &offered.id, offered.i_call), ("offered", &second.id, true));
    assert_eq!(a.state("replaced").await.id, first.id);
    assert_eq!(b.state("replaced").await.id, first.id);
    // Answered already: it cannot be replaced again.
    let again = b.h.call(AppCommand::ProposePlan { plan: d }).await;
    assert!(matches!(again, Err(AppError::Refused { reason: "plans.refused.gone", .. })), "{again:?}");
    a.answer(&offered, true).await;
    assert_eq!(b.state("agreed").await.start_utc, utc(later));
}

/// "Only for me", then cancelled, both without a link: the other station has
/// the proposal, and is still to be told.
#[tokio::test(flavor = "multi_thread")]
async fn a_proposal_kept_as_a_note_and_cancelled_is_still_called_off() {
    let dir = tempfile::tempdir().unwrap();
    let (_net, a, b) = mercuries(dir.path()).await;
    link(&a, &b).await;
    let mine = a.propose(draft(B, in_an_hour())).await;
    b.state("offered").await;
    hang_up(&a, &b).await;
    a.h.call(AppCommand::KeepPlan { peer: mine.peer.clone(), id: mine.id.clone() }).await.unwrap();
    a.cancel(&mine).await;
    assert!(a.state("cancelled").await.untold);
    link(&a, &b).await;
    assert_eq!(b.state("cancelled").await.detail.as_deref(), Some("them"));
    a.plan("the confirmation", |p| !p.untold).await;
}

/// With five of their proposals waiting, another time for one of ours still
/// arrives: ours has ended, and both would be lost.
#[tokio::test(flavor = "multi_thread")]
async fn another_time_for_our_proposal_always_has_room() {
    let dir = tempfile::tempdir().unwrap();
    let (_net, a, b) = mercuries(dir.path()).await;
    link(&a, &b).await;
    a.propose(draft(B, in_an_hour())).await;
    let theirs = b.state("offered").await;
    for n in 1..=5 {
        b.propose(draft(A, in_an_hour() + Span::minutes(n))).await;
    }
    let later = in_an_hour() + Span::hours(3);
    b.propose(PlanDraft { replaces: Some(theirs.id), ..draft(A, later) }).await;
    a.plan("the other time", |p| p.state == "offered" && p.start_utc == utc(later)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn no_more_than_five_proposals_wait_from_one_station() {
    let dir = tempfile::tempdir().unwrap();
    let (_net, a, b) = mercuries(dir.path()).await;
    link(&a, &b).await;
    for n in 0..6 {
        a.propose(draft(B, in_an_hour() + Span::minutes(n))).await;
    }
    assert_eq!(a.state("declined").await.detail.as_deref(), Some("full"));
    assert_eq!(b.plans().await.len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_cannot_be_planned_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let a = App::new(dir.path(), A, ModemTarget::Simulator, AppOptions::default()).await;
    let ok = draft(B, in_an_hour());
    let cases = [
        ("peer", PlanDraft { peer: A.into(), ..ok.clone() }),
        ("startUtc", PlanDraft { start_utc: "tomorrow".into(), ..ok.clone() }),
        ("startUtc", draft(B, Utc::now() - Span::seconds(1))),
        ("startUtc", draft(B, Utc::now() + Span::days(400))),
        ("freqHz", PlanDraft { freq_hz: 0, ..ok.clone() }),
        ("freqHz", PlanDraft { freq_hz: 60_000_001, ..ok.clone() }),
        ("freqHz", PlanDraft { mode: "CW".into(), ..ok.clone() }),
        ("note", PlanDraft { note: "x".repeat(65), ..ok.clone() }),
        ("note", PlanDraft { note: "a\u{202e}b".into(), ..ok }),
    ];
    for (field, d) in cases {
        match a.h.call(AppCommand::ProposePlan { plan: d.clone() }).await {
            Err(AppError::Validation { errors }) => assert_eq!(errors[0].field, field, "{d:?}"),
            other => panic!("{d:?}: {other:?}"),
        }
    }
    assert!(a.plans().await.is_empty());
}

/// An app of its own whose clock is `$clock`.
macro_rules! clocked {
    ($dir:expr, $clock:ident) => {{
        static T: AtomicI64 = AtomicI64::new(0);
        fn $clock() -> DateTime<Utc> {
            DateTime::from_timestamp(T.load(Ordering::SeqCst), 0).unwrap()
        }
        set(&T, "2026-12-31T23:00:00Z");
        let opts = AppOptions { plan_clock: Some($clock), ..AppOptions::default() };
        (App::new($dir, A, ModemTarget::Simulator, opts).await, &T)
    }};
}

fn at(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s).unwrap().to_utc()
}

fn set(clock: &AtomicI64, s: &str) {
    clock.store(at(s).timestamp(), Ordering::SeqCst);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeating_plan_reminds_starts_and_goes_on_past_midnight() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, clock) = clocked!(dir.path(), t1);
    let d = PlanDraft { share: false, repeat: "daily".into(), ..draft(B, at("2026-12-31T23:50:00Z")) };
    let p = a.propose(d).await;
    assert_eq!((p.state.as_str(), p.untold, p.active), ("own", false, false));
    set(clock, "2026-12-31T23:39:59Z");
    assert!(a.notices().await.is_empty());
    set(clock, "2026-12-31T23:40:00Z");
    assert_eq!(a.notices().await, ["soon"], "once");
    set(clock, "2026-12-31T23:50:00Z");
    assert_eq!(a.notices().await, ["start"]);
    assert!(a.state("own").await.active);
    set(clock, "2027-01-01T00:20:00Z");
    let p = a.plan("the next time", |p| p.start_utc.starts_with("2027-01-01T23:50")).await;
    assert!(!p.active && p.missed_utc.is_none());
    // Over early: on to the next, and not the same again.
    set(clock, "2027-01-01T23:51:00Z");
    assert_eq!(a.notice().await.0, "start", "no reminder for what has started");
    a.finish(&p, false).await.unwrap();
    assert!(a.state("own").await.start_utc.starts_with("2027-01-02T23:50"));
    // Two days pass with the app closed.
    set(clock, "2027-01-04T12:00:00Z");
    let (kind, missed) = a.notice().await;
    assert_eq!((kind.as_str(), &missed.start_utc[..10]), ("missed", "2027-01-02"));
    let p = a.state("own").await;
    assert_eq!((&p.start_utc[..10], p.missed_utc.as_deref().map(|m| &m[..10])), ("2027-01-04", Some("2027-01-02")));
    a.h.call(AppCommand::DismissPlan { peer: p.peer, id: p.id }).await.unwrap();
    assert!(a.state("own").await.missed_utc.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_proposal_runs_out_at_its_start() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, clock) = clocked!(dir.path(), t2);
    a.propose(draft(B, at("2026-12-31T23:50:00Z"))).await;
    set(clock, "2026-12-31T23:45:00Z");
    assert!(a.notices().await.is_empty(), "nothing is agreed: no reminder");
    set(clock, "2026-12-31T23:50:00Z");
    assert_eq!(a.notice().await.0, "expired");
    let p = a.state("expired").await;
    assert!(!p.untold);
    a.h.call(AppCommand::DismissPlan { peer: p.peer, id: p.id }).await.unwrap();
    assert!(a.plans().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clock_that_is_far_off_is_pointed_out() {
    let dir = tempfile::tempdir().unwrap();
    // SIM1 answers by the real clock; this station's is a week ahead of it.
    fn ahead() -> DateTime<Utc> {
        Utc::now() + Span::days(7)
    }
    let opts = AppOptions { plan_clock: Some(ahead), ..AppOptions::default() };
    let a = App::new(dir.path(), A, ModemTarget::Simulator, opts).await;
    a.propose(draft("SIM1", ahead() + Span::hours(1))).await;
    a.h.call(AppCommand::Call { peer: "SIM1".into() }).await.unwrap();
    let off = a.state("agreed").await.clock_off_s.expect("far off");
    assert!((off + 7 * 86_400).abs() < 60, "{off}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_radio_is_moved_once_the_station_is_free_and_back_again() {
    let dir = tempfile::tempdir().unwrap();
    let rig = FakeRigctld::start().await;
    let (mut a, clock) = clocked!(dir.path(), t3);
    a.rig(&rig).await;
    let d = PlanDraft { share: false, move_radio: true, ..draft(B, at("2026-12-31T23:50:00Z")) };
    let p = a.propose(d).await;
    set(clock, "2026-12-31T23:48:59Z");
    assert_eq!(a.notices().await, ["soon"]);
    assert_eq!(rig.freq(), START_HZ);
    // In a contact with another station when the time comes: the radio stays.
    a.h.call(AppCommand::Call { peer: "SIM1".into() }).await.unwrap();
    a.until("the link", |s| s.modem == ModemState::Connected).await;
    set(clock, "2026-12-31T23:51:00Z");
    assert_eq!(a.notices().await, ["start"]);
    assert_eq!((rig.freq(), a.state("own").await.moved.as_str()), (START_HZ, "no"));
    a.h.call(AppCommand::Disconnect).await.unwrap();
    let (kind, moved) = a.notice().await;
    assert_eq!((kind.as_str(), moved.moved.as_str(), moved.from_hz), ("moved", "yes", Some(START_HZ)));
    a.until("the radio there", |s| s.rig.frequency.as_ref().is_some_and(|f| f.value == HZ)).await;
    a.finish(&p, true).await.unwrap();
    a.until("the radio back", |_| rig.freq() == START_HZ).await;
    assert!(!a.state("done").await.active);
    assert!(a.finish(&p, false).await.is_err(), "over is over");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_radio_that_cannot_be_moved_is_given_up_ten_minutes_on() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, clock) = clocked!(dir.path(), t4);
    a.propose(PlanDraft { share: false, move_radio: true, ..draft(B, at("2026-12-31T23:50:00Z")) }).await;
    set(clock, "2026-12-31T23:59:00Z");
    assert_eq!(a.notices().await, ["start"]);
    set(clock, "2027-01-01T00:00:00Z");
    assert_eq!(a.notices().await, ["notMoved"]);
    assert_eq!(a.state("own").await.moved, "failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_frequency_schedule_waits_while_a_plan_has_the_radio() {
    let dir = tempfile::tempdir().unwrap();
    let rig = FakeRigctld::start().await;
    static T: AtomicI64 = AtomicI64::new(0);
    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(T.load(Ordering::SeqCst), 0).unwrap()
    }
    set(&T, "2026-12-31T09:00:00Z");
    let opts = AppOptions {
        plan_clock: Some(now),
        schedule_clock: Some(|| now().time()),
        schedule_tick: Some(Duration::from_millis(30)),
        ..AppOptions::default()
    };
    let a = App::new(dir.path(), A, ModemTarget::Simulator, opts).await;
    a.rig(&rig).await;
    let entry = FrequencyEntry { name: "20m".into(), freq_hz: 14_105_000, mode: "USB".into(), ..Default::default() };
    let CommandOk::Frequencies { entries } = a.h.call(AppCommand::SaveFrequency { entry }).await.unwrap() else {
        panic!()
    };
    let entry_id = entries.into_iter().find(|e| e.name == "20m").unwrap().id;
    let slot = |t: &str| ScheduleSlot { start_utc: t.into(), entry_id: entry_id.clone() };
    let schedule = Schedule { enabled: true, slots: vec![slot("08:00"), slot("10:05")] };
    a.h.call(AppCommand::SetSchedule { schedule }).await.unwrap();
    a.propose(PlanDraft { share: false, move_radio: true, ..draft(B, at("2026-12-31T10:00:00Z")) }).await;
    set(&T, "2026-12-31T10:00:00Z");
    a.until("the plan's frequency", |_| rig.freq() == HZ).await;
    set(&T, "2026-12-31T10:06:00Z");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(rig.freq(), HZ, "the slot of 10:05 waits");
    set(&T, "2026-12-31T10:30:00Z");
    a.until("the slot", |_| rig.freq() == 14_105_000).await;
}
