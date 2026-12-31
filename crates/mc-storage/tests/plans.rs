//! Planned contacts (plan/1) in the station's store.

use mc_storage::{PlanMoved, PlanRow, PlanState, Store};

fn plan(peer: &str, n: u8, state: PlanState, start: &str) -> PlanRow {
    PlanRow {
        peer: peer.into(),
        wire_id: [n; 16],
        kind: if n.is_multiple_of(2) { "net" } else { "contact" }.into(),
        state,
        detail: None,
        start_utc: start.into(),
        repeat: "weekly".into(),
        i_call: true,
        freq_hz: 7_105_000,
        mode: "USB".into(),
        modem: "mercury".into(),
        note: "after the net".into(),
        replaces: None,
        cancel_due: false,
        clock_diff_s: None,
        move_radio: false,
        reminded: false,
        started: false,
        moved: PlanMoved::No,
        from_hz: None,
        from_mode: None,
        missed_utc: None,
        created_utc: "2026-12-28T10:00:00.000Z".into(),
        updated_utc: String::new(),
    }
}

#[test]
fn a_plan_keeps_every_field() {
    let mut s = Store::open_in_memory().unwrap();
    let mut p = plan("ZS6ABC", 1, PlanState::Proposed, "2027-01-03T06:30:00.000Z");
    s.plan_save(&p).unwrap();
    p = PlanRow {
        state: PlanState::Agreed,
        detail: Some("them".into()),
        start_utc: "2027-01-10T06:30:00.000Z".into(),
        replaces: Some([9; 16]),
        cancel_due: true,
        clock_diff_s: Some(-400),
        move_radio: true,
        reminded: true,
        started: true,
        moved: PlanMoved::Yes,
        from_hz: Some(14_105_000),
        from_mode: Some("LSB".into()),
        missed_utc: Some("2027-01-03T06:30:00.000Z".into()),
        ..p
    };
    s.plan_save(&p).unwrap();
    let got = s.plan("ZS6ABC", &[1; 16]).unwrap().unwrap();
    assert!(!got.updated_utc.is_empty());
    assert_eq!(PlanRow { updated_utc: String::new(), ..got }, p);
    assert!(s.plan("ZS6ABD", &[1; 16]).unwrap().is_none(), "the id is the other station's: it names nothing here");
    assert!(s.plan_delete("ZS6ABC", &[1; 16]).unwrap());
    assert!(!s.plan_delete("ZS6ABC", &[1; 16]).unwrap());
}

#[test]
fn open_plans_come_soonest_first_and_what_is_untold_is_found() {
    let mut s = Store::open_in_memory().unwrap();
    use PlanState::*;
    let rows = [
        ("A1A", 1, Agreed, "2027-01-03"),
        ("A1A", 2, Proposed, "2027-01-02"),
        ("B1B", 3, Offered, "2027-01-01"),
        ("A1A", 4, Declined, "2027-01-01"),
        ("B1B", 5, Own, "2027-01-04"),
    ];
    for (peer, n, st, start) in rows {
        s.plan_save(&plan(peer, n, st, start)).unwrap();
    }
    s.plan_save(&PlanRow { cancel_due: true, ..plan("A1A", 6, Cancelled, "2027-01-05") }).unwrap();
    let ids = |v: Vec<PlanRow>| v.iter().map(|p| p.wire_id[0]).collect::<Vec<_>>();
    assert_eq!(ids(s.plans_open().unwrap()), [3, 2, 1, 5]);
    let mut closed = ids(s.plans_closed().unwrap());
    closed.sort();
    assert_eq!(closed, [4, 6]);
    assert_eq!(ids(s.plans_to_tell("A1A").unwrap()), [2, 6]);
    assert!(s.plans_to_tell("B1B").unwrap().is_empty());
}

#[test]
fn only_the_newest_closed_plans_are_kept() {
    let mut s = Store::open_in_memory().unwrap();
    for n in 0..=109 {
        s.plan_save(&PlanRow { cancel_due: n == 0, ..plan("A1A", n, PlanState::Cancelled, "2027-01-01") }).unwrap();
    }
    s.plan_save(&plan("A1A", 200, PlanState::Agreed, "2027-01-01")).unwrap();
    s.plans_tidy("2020-01-01", "2020-01-01").unwrap();
    let kept = |s: &Store, n: u8| s.plan("A1A", &[n; 16]).unwrap().is_some();
    assert!(kept(&s, 0), "its cancellation has still to be told");
    assert!(!kept(&s, 9) && kept(&s, 10) && kept(&s, 109) && kept(&s, 200));
    // Nobody confirmed it for too long: given up.
    s.plans_tidy("9999-01-01", "2020-01-01").unwrap();
    assert!(s.plans_to_tell("A1A").unwrap().is_empty());
    assert!(!kept(&s, 0));
}

#[test]
fn an_answer_nobody_asks_for_any_more_is_given_up() {
    let mut s = Store::open_in_memory().unwrap();
    let start = "2027-01-01T10:00:00.000Z";
    for (n, state) in [(1, PlanState::Declined), (2, PlanState::Done), (3, PlanState::Agreed)] {
        s.plan_save(&PlanRow { detail: Some("untold".into()), ..plan("ZS6ABC", n, state, start) }).unwrap();
    }
    let details = |s: &Store| [1u8, 2, 3].map(|n| s.plan("ZS6ABC", &[n; 16]).unwrap().unwrap().detail);
    let untold = Some("untold".to_string());
    // They may still ask until its start.
    assert!(!s.plans_tidy("2020-01-01", "2027-01-01T09:59:59.000Z").unwrap());
    assert_eq!(details(&s), [untold.clone(), untold.clone(), untold.clone()]);
    assert!(s.plans_tidy("2020-01-01", start).unwrap());
    assert_eq!(details(&s), [Some("me".into()), None, untold]);
}
