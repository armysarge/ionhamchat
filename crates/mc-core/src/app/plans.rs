//! Planned contacts (plan/1) as the window sees them, and the times they take
//! place. Everything is in UTC; a day is always 24 hours.

use chrono::{DateTime, Duration, Utc};
use mc_storage::{PlanMoved, PlanRow, PlanState};
use mch_protocol::beacon::Mode;
use mch_protocol::plan::{PlanModem, Proposal, Repeat};
use mch_protocol::ObjectId;
use mercury_adapter::ModemDriver;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// How long a plan counts as taking place, and the frequency schedule waits.
pub const WINDOW: Duration = Duration::minutes(30);
/// The radio is moved this long before the start...
pub const MOVE_BEFORE: Duration = Duration::minutes(1);
/// ...or, if the station is busy, up to this long after it.
pub const MOVE_UNTIL: Duration = Duration::minutes(10);
/// Two clocks further apart than this are pointed out.
pub const CLOCKS_DIFFER_S: i64 = 5 * 60;
/// The most unanswered proposals kept from one station.
pub const MAX_OFFERS: usize = 5;
/// How far ahead a contact can be planned.
pub const MAX_AHEAD: Duration = Duration::days(366);

const REPEATS: [(&str, Repeat); 3] = [("never", Repeat::Never), ("daily", Repeat::Daily), ("weekly", Repeat::Weekly)];
const MODEMS: [(&str, PlanModem); 6] = [
    ("", PlanModem::Unspecified),
    ("mercury", PlanModem::Mercury),
    ("varaHf", PlanModem::VaraHf),
    ("xara", PlanModem::Xara),
    ("data2g", PlanModem::Data2g),
    ("aether", PlanModem::Aether),
];

/// The name plans give a modem.
pub fn modem_name(d: ModemDriver) -> &'static str {
    match d {
        ModemDriver::Mercury => "mercury",
        ModemDriver::VaraHf => "varaHf",
        ModemDriver::Xara => "xara",
        ModemDriver::Data2g => "data2g",
        ModemDriver::Aether => "aether",
    }
}

/// What the operator fills in to plan a contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlanDraft {
    /// `contact` or `net`. A net's name goes in `note`; it is never proposed.
    pub kind: String,
    /// The other station; for a net, the one that runs it ("" for this one).
    pub peer: String,
    /// ISO 8601, UTC.
    pub start_utc: String,
    /// The displayed frequency.
    #[ts(type = "number")]
    pub freq_hz: u64,
    /// As a QSY's: `USB`, `PKTUSB`...; "" to leave the mode alone.
    pub mode: String,
    /// `mercury`, `varaHf`, `xara`, `data2g`, `aether`, or "" when not said.
    pub modem: String,
    pub i_call: bool,
    /// `never`, `daily` or `weekly`.
    pub repeat: String,
    pub note: String,
    pub move_radio: bool,
    /// Proposed to the other station; otherwise only noted here.
    pub share: bool,
    /// Their proposal that this one answers with another time.
    pub replaces: Option<String>,
}

/// A planned contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlanView {
    /// 32 hex digits; unique together with `peer`.
    pub id: String,
    /// `contact` or `net`: then `peer` runs it, `iCall` says that this station
    /// does, and `note` is its name.
    pub kind: String,
    pub peer: String,
    /// `proposed` (ours, unanswered), `offered` (theirs, unanswered), `agreed`
    /// or `own`; closed: `declined`, `cancelled`, `replaced`, `expired`,
    /// `done` or `missed`.
    pub state: String,
    /// Who ended it (`me`, `them`), or `full` or `unsupported`.
    pub detail: Option<String>,
    /// The next time it takes place.
    pub start_utc: String,
    pub repeat: String,
    pub i_call: bool,
    #[ts(type = "number")]
    pub freq_hz: u64,
    pub mode: String,
    pub modem: String,
    pub note: String,
    /// The other station will hear of our side of it on the next link.
    pub untold: bool,
    /// Their clock less ours in seconds, when more than five minutes.
    #[ts(type = "number | null")]
    pub clock_off_s: Option<i64>,
    pub move_radio: bool,
    /// Its time has come: from the start until it is finished, or 30 minutes on.
    pub active: bool,
    /// `no`, `yes` or `failed`: the radio, for this time.
    pub moved: String,
    /// Where the radio was before it was moved.
    #[ts(type = "number | null")]
    pub from_hz: Option<u64>,
    /// A time that passed while the app was closed, until dismissed.
    pub missed_utc: Option<String>,
}

/// `detail` of a proposal that has gone out at least once.
pub(super) const SENT: &str = "sent";
/// `detail` of an answer that has not gone out.
pub(super) const UNTOLD: &str = "untold";

impl PlanView {
    pub fn of(r: &PlanRow) -> PlanView {
        let detail = r.detail.as_deref();
        PlanView {
            id: hex::encode(r.wire_id),
            kind: r.kind.clone(),
            peer: r.peer.clone(),
            state: r.state.as_str().into(),
            untold: r.cancel_due || detail == Some(UNTOLD) || (r.state == PlanState::Proposed && detail.is_none()),
            detail: detail.filter(|d| ![SENT, UNTOLD].contains(d)).map(str::to_string),
            start_utc: r.start_utc.clone(),
            repeat: r.repeat.clone(),
            i_call: r.i_call,
            freq_hz: r.freq_hz,
            mode: r.mode.clone(),
            modem: r.modem.clone(),
            note: r.note.clone(),
            clock_off_s: r.clock_diff_s.filter(|d| d.abs() > CLOCKS_DIFFER_S),
            move_radio: r.move_radio,
            active: r.state.stands() && (r.started || r.moved == PlanMoved::Yes),
            moved: r.moved.as_str().into(),
            from_hz: r.from_hz,
            missed_utc: r.missed_utc.clone(),
        }
    }
}

pub(super) fn text(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub(super) fn time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s).ok().map(|t| t.to_utc())
}

/// The first time of a repeating plan after `now` and after `start` itself;
/// `None` for one that does not repeat.
pub fn next_time(start: DateTime<Utc>, repeat: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let step = match repeat {
        "daily" => Duration::days(1),
        "weekly" => Duration::days(7),
        _ => return None,
    };
    let passed = (now - start).num_seconds().max(0) / step.num_seconds();
    start.checked_add_signed(step.checked_mul(i32::try_from(passed + 1).ok()?)?)
}

/// A plan as proposed to the other station; `None` if one of its words is not known.
pub(super) fn proposal(r: &PlanRow, clock: u32) -> Option<Proposal> {
    Some(Proposal {
        start: u32::try_from(time(&r.start_utc)?.timestamp()).ok()?,
        clock,
        repeat: REPEATS.iter().find(|(n, _)| *n == r.repeat)?.1,
        sender_calls: r.i_call,
        freq_hz: u32::try_from(r.freq_hz).ok()?,
        mode: Mode::from_name(&r.mode)?,
        modem: MODEMS.iter().find(|(n, _)| *n == r.modem)?.1,
        note: r.note.clone(),
        replaces: r.replaces.map(ObjectId),
    })
}

/// A plan the other station proposed, as it is kept here.
pub(super) fn offered(peer: &str, id: ObjectId, p: &Proposal, now: DateTime<Utc>) -> PlanRow {
    PlanRow {
        peer: peer.into(),
        wire_id: id.0,
        kind: "contact".into(),
        state: PlanState::Offered,
        detail: None,
        start_utc: text(DateTime::from_timestamp(p.start.into(), 0).unwrap_or_default()),
        repeat: REPEATS.iter().find(|(_, r)| *r == p.repeat).map_or("never", |(n, _)| n).into(),
        i_call: !p.sender_calls,
        freq_hz: p.freq_hz.into(),
        mode: p.mode.name().into(),
        modem: MODEMS.iter().find(|(_, m)| *m == p.modem).map_or("", |(n, _)| n).into(),
        note: p.note.clone(),
        replaces: p.replaces.map(|r| r.0),
        cancel_due: false,
        clock_diff_s: Some(i64::from(p.clock) - now.timestamp()),
        move_radio: false,
        reminded: false,
        started: false,
        moved: PlanMoved::No,
        from_hz: None,
        from_mode: None,
        missed_utc: None,
        created_utc: mc_storage::now_utc(),
        updated_utc: String::new(),
    }
}

/// A net that another station announced, as it is offered to the operator.
pub(super) fn announced(peer: &str, start: DateTime<Utc>, freq_hz: u64, modem: &str, name: &str) -> PlanRow {
    PlanRow {
        peer: peer.into(),
        wire_id: ObjectId::random().0,
        kind: "net".into(),
        state: PlanState::Offered,
        detail: None,
        start_utc: text(start),
        repeat: "never".into(),
        i_call: false,
        freq_hz,
        mode: String::new(),
        modem: modem.into(),
        note: name.into(),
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
        created_utc: mc_storage::now_utc(),
        updated_utc: String::new(),
    }
}

/// Move a plan on once its time is over: a repeating one to its next time.
/// A yes that never reached the other station is worth nothing after the
/// start: that station has given its proposal up, and does not come again.
pub(super) fn finish(r: &mut PlanRow, now: DateTime<Utc>, missed: bool) {
    if missed {
        r.missed_utc = Some(r.start_utc.clone());
    }
    let untold = r.detail.as_deref() == Some(UNTOLD);
    let start = time(&r.start_utc).filter(|t| !untold || now < *t);
    match start.and_then(|t| next_time(t, &r.repeat, now)) {
        Some(next) => {
            r.start_utc = text(next);
            (r.reminded, r.started, r.moved) = (false, false, PlanMoved::No);
        }
        None => {
            r.state = if missed { PlanState::Missed } else { PlanState::Done };
            r.detail = r.detail.take().filter(|_| !untold);
        }
    }
    (r.from_hz, r.from_mode) = (None, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> DateTime<Utc> {
        time(s).unwrap()
    }

    #[test]
    fn a_repeating_plan_goes_on_across_midnight_months_and_weeks_away() {
        let start = t("2026-12-31T23:50:00Z");
        let next = |repeat, now| next_time(start, repeat, t(now)).map(text);
        assert_eq!(next("never", "2027-01-01T00:20:00Z"), None);
        assert_eq!(next("daily", "2027-01-01T00:20:00Z").unwrap(), "2027-01-01T23:50:00.000Z");
        assert_eq!(next("weekly", "2027-01-01T00:20:00Z").unwrap(), "2027-01-07T23:50:00.000Z");
        // The app was closed for weeks: the next one still to come.
        assert_eq!(next("weekly", "2027-02-01T12:00:00Z").unwrap(), "2027-02-04T23:50:00.000Z");
        // Exactly at a time of it: the one after.
        assert_eq!(next("daily", "2027-01-02T23:50:00Z").unwrap(), "2027-01-03T23:50:00.000Z");
        // Skipped beforehand: not the same one again.
        assert_eq!(next("weekly", "2026-12-20T00:00:00Z").unwrap(), "2027-01-07T23:50:00.000Z");
        // A start of 1970 off the air does not overflow.
        assert!(next_time(DateTime::UNIX_EPOCH, "daily", start).unwrap() > start);
    }

    #[test]
    fn a_yes_that_was_never_heard_does_not_repeat_after_the_start() {
        let p = Proposal {
            start: 1_798_790_400,
            clock: 0,
            repeat: Repeat::Weekly,
            sender_calls: true,
            freq_hz: 7_105_000,
            mode: Mode::PktUsb,
            modem: PlanModem::Unspecified,
            note: String::new(),
            replaces: None,
        };
        let start = DateTime::from_timestamp(p.start.into(), 0).unwrap();
        let after = |detail: Option<&str>, now| {
            let mut r = offered("ZS6ABC", ObjectId([1; 16]), &p, now);
            (r.state, r.detail) = (PlanState::Agreed, detail.map(str::to_string));
            finish(&mut r, now, false);
            (r.state, r.detail, time(&r.start_utc).unwrap())
        };
        assert_eq!(after(Some(UNTOLD), start + WINDOW), (PlanState::Done, None, start));
        // Before the start they still ask, and are told.
        let next = start + Duration::days(7);
        assert_eq!(after(Some(UNTOLD), start - WINDOW), (PlanState::Agreed, Some(UNTOLD.into()), next));
        assert_eq!(after(None, start + WINDOW), (PlanState::Agreed, None, next));
    }

    #[test]
    fn a_plan_is_the_same_at_both_ends_but_for_who_calls() {
        let now = t("2027-01-01T00:00:00Z");
        for (repeat, _) in REPEATS {
            for (modem, _) in MODEMS {
                let p = Proposal {
                    start: 1_798_790_400,
                    clock: now.timestamp() as u32 + 400,
                    repeat: REPEATS.iter().find(|(n, _)| *n == repeat).unwrap().1,
                    sender_calls: true,
                    freq_hz: 7_105_000,
                    mode: Mode::PktUsb,
                    modem: MODEMS.iter().find(|(n, _)| *n == modem).unwrap().1,
                    note: "hi".into(),
                    replaces: Some(ObjectId([3; 16])),
                };
                let row = offered("ZS6ABC", ObjectId([1; 16]), &p, now);
                assert!(!row.i_call);
                assert_eq!(proposal(&row, p.clock).unwrap(), Proposal { sender_calls: false, ..p });
                assert_eq!(PlanView::of(&row).clock_off_s, Some(400));
            }
        }
    }

    #[test]
    fn every_modem_has_a_name() {
        use ModemDriver::*;
        for d in [Mercury, Data2g, VaraHf, Xara, Aether] {
            assert!(MODEMS.iter().any(|(n, _)| *n == modem_name(d)));
        }
    }
}
