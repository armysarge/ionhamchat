//! Planned contacts (plan/1): one row per plan, whichever side made it. The
//! row's `start_utc` is the next time it takes place; the marks beside it say
//! what was already done about that time, so a restart repeats nothing.

use crate::{now_utc, Result, Store};
use rusqlite::{params, OptionalExtension, Row};

/// The most plans that may be open at once.
pub const MAX_OPEN_PLANS: u32 = 100;
/// The most closed plans kept, newest first.
const KEEP_CLOSED: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanState {
    /// Ours, waiting for the other station's answer.
    Proposed,
    /// Theirs, waiting for ours.
    Offered,
    Agreed,
    /// A note for this operator only.
    Own,
    Declined,
    Cancelled,
    /// Another time was suggested in its place.
    Replaced,
    /// Its start passed with no answer.
    Expired,
    Done,
    /// It took place while the app was closed.
    Missed,
}

impl PlanState {
    const ALL: [PlanState; 10] = {
        use PlanState::*;
        [Proposed, Offered, Agreed, Own, Declined, Cancelled, Replaced, Expired, Done, Missed]
    };
    pub fn as_str(self) -> &'static str {
        match self {
            PlanState::Proposed => "proposed",
            PlanState::Offered => "offered",
            PlanState::Agreed => "agreed",
            PlanState::Own => "own",
            PlanState::Declined => "declined",
            PlanState::Cancelled => "cancelled",
            PlanState::Replaced => "replaced",
            PlanState::Expired => "expired",
            PlanState::Done => "done",
            PlanState::Missed => "missed",
        }
    }
    fn parse(s: &str) -> PlanState {
        PlanState::ALL.into_iter().find(|x| x.as_str() == s).unwrap_or(PlanState::Expired)
    }
    /// Still to take place, or to be answered.
    pub fn open(self) -> bool {
        self.stands() || matches!(self, PlanState::Proposed | PlanState::Offered)
    }
    /// It takes place: agreed, or our own note.
    pub fn stands(self) -> bool {
        matches!(self, PlanState::Agreed | PlanState::Own)
    }
}

/// What became of moving the radio for the plan's next time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanMoved {
    No,
    Yes,
    /// Given up: the radio was busy too long.
    Failed,
}

impl PlanMoved {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanMoved::No => "no",
            PlanMoved::Yes => "yes",
            PlanMoved::Failed => "failed",
        }
    }
    fn parse(s: &str) -> PlanMoved {
        match s {
            "yes" => PlanMoved::Yes,
            "failed" => PlanMoved::Failed,
            _ => PlanMoved::No,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRow {
    /// The other station; for a net, the one that runs it.
    pub peer: String,
    pub wire_id: [u8; 16],
    /// `contact` or `net`. A net's name is its `note`.
    pub kind: String,
    pub state: PlanState,
    /// Why it ended: `me` or `them`, or `full`.
    pub detail: Option<String>,
    pub start_utc: String,
    /// `never`, `daily` or `weekly`.
    pub repeat: String,
    pub i_call: bool,
    /// The displayed frequency.
    pub freq_hz: u64,
    /// "" when not said, as `modem`.
    pub mode: String,
    pub modem: String,
    pub note: String,
    pub replaces: Option<[u8; 16]>,
    /// The other station still has to be told that it is cancelled.
    pub cancel_due: bool,
    /// Their clock less ours, when last known.
    pub clock_diff_s: Option<i64>,
    pub move_radio: bool,
    /// The reminder for this time was given; it started.
    pub reminded: bool,
    pub started: bool,
    pub moved: PlanMoved,
    /// Where the radio was before it was moved.
    pub from_hz: Option<u64>,
    pub from_mode: Option<String>,
    /// A time that passed while the app was closed, until the operator has seen it.
    pub missed_utc: Option<String>,
    pub created_utc: String,
    pub updated_utc: String,
}

const COLUMNS: &str = "peer, wire_id, state, detail, start_utc, repeat, i_call, freq_hz, mode, modem, note, replaces, \
                       cancel_due, clock_diff_s, move_radio, reminded, started, moved, from_hz, from_mode, \
                       missed_utc, created_utc, updated_utc, kind";
const OPEN: &str = "state IN ('proposed', 'offered', 'agreed', 'own')";

fn row(r: &Row<'_>) -> rusqlite::Result<PlanRow> {
    Ok(PlanRow {
        peer: r.get(0)?,
        wire_id: r.get(1)?,
        state: PlanState::parse(&r.get::<_, String>(2)?),
        detail: r.get(3)?,
        start_utc: r.get(4)?,
        repeat: r.get(5)?,
        i_call: r.get(6)?,
        freq_hz: r.get::<_, i64>(7)? as u64,
        mode: r.get(8)?,
        modem: r.get(9)?,
        note: r.get(10)?,
        replaces: r.get(11)?,
        cancel_due: r.get(12)?,
        clock_diff_s: r.get(13)?,
        move_radio: r.get(14)?,
        reminded: r.get(15)?,
        started: r.get(16)?,
        moved: PlanMoved::parse(&r.get::<_, String>(17)?),
        from_hz: r.get::<_, Option<i64>>(18)?.map(|hz| hz as u64),
        from_mode: r.get(19)?,
        missed_utc: r.get(20)?,
        created_utc: r.get(21)?,
        updated_utc: r.get(22)?,
        kind: r.get(23)?,
    })
}

impl Store {
    /// Write the whole plan, new or changed. `created_utc` stays as first written.
    pub fn plan_save(&mut self, p: &PlanRow) -> Result<()> {
        self.conn.execute(
            &format!(
                "INSERT INTO plans ({COLUMNS})
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)
                 ON CONFLICT (peer, wire_id) DO UPDATE SET
                   state = excluded.state, detail = excluded.detail, start_utc = excluded.start_utc,
                   repeat = excluded.repeat, i_call = excluded.i_call, freq_hz = excluded.freq_hz,
                   mode = excluded.mode, modem = excluded.modem, note = excluded.note, replaces = excluded.replaces,
                   cancel_due = excluded.cancel_due, clock_diff_s = excluded.clock_diff_s,
                   move_radio = excluded.move_radio, reminded = excluded.reminded, started = excluded.started,
                   moved = excluded.moved, from_hz = excluded.from_hz, from_mode = excluded.from_mode,
                   missed_utc = excluded.missed_utc, updated_utc = excluded.updated_utc"
            ),
            params![
                p.peer,
                &p.wire_id[..],
                p.state.as_str(),
                p.detail,
                p.start_utc,
                p.repeat,
                p.i_call,
                p.freq_hz as i64,
                p.mode,
                p.modem,
                p.note,
                p.replaces.as_ref().map(|r| &r[..]),
                p.cancel_due,
                p.clock_diff_s,
                p.move_radio,
                p.reminded,
                p.started,
                p.moved.as_str(),
                p.from_hz.map(|hz| hz as i64),
                p.from_mode,
                p.missed_utc,
                p.created_utc,
                now_utc(),
                p.kind,
            ],
        )?;
        Ok(())
    }

    pub fn plan(&self, peer: &str, id: &[u8; 16]) -> Result<Option<PlanRow>> {
        let q = format!("SELECT {COLUMNS} FROM plans WHERE peer = ?1 AND wire_id = ?2");
        Ok(self.conn.query_row(&q, params![peer, &id[..]], row).optional()?)
    }

    fn plan_rows(&self, filter: &str, p: impl rusqlite::Params) -> Result<Vec<PlanRow>> {
        let mut st = self.conn.prepare(&format!("SELECT {COLUMNS} FROM plans WHERE {filter}"))?;
        let rows = st.query_map(p, row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The open plans, soonest first.
    pub fn plans_open(&self) -> Result<Vec<PlanRow>> {
        self.plan_rows(&format!("{OPEN} ORDER BY start_utc, rowid"), [])
    }

    /// The closed plans, latest first.
    pub fn plans_closed(&self) -> Result<Vec<PlanRow>> {
        self.plan_rows(&format!("NOT {OPEN} ORDER BY updated_utc DESC, rowid DESC LIMIT ?1"), [KEEP_CLOSED])
    }

    /// What `peer` has not confirmed: our proposals without an answer, and
    /// cancellations.
    pub fn plans_to_tell(&self, peer: &str) -> Result<Vec<PlanRow>> {
        self.plan_rows("peer = ?1 AND (state = 'proposed' OR cancel_due) ORDER BY rowid", [peer])
    }

    pub fn plan_delete(&mut self, peer: &str, id: &[u8; 16]) -> Result<bool> {
        Ok(self.conn.execute("DELETE FROM plans WHERE peer = ?1 AND wire_id = ?2", params![peer, &id[..]])? > 0)
    }

    /// Drop closed plans beyond the newest, keeping those with something still
    /// to tell; cancellations unconfirmed since `before` are given up first,
    /// and answers to proposals whose start has passed at `now`: nobody asks
    /// for those any more. True: something was given up.
    pub fn plans_tidy(&mut self, before: &str, now: &str) -> Result<bool> {
        let given_up =
            self.conn.execute("UPDATE plans SET cancel_due = 0 WHERE cancel_due AND updated_utc < ?1", [before])?
                + self.conn.execute(
                    &format!(
                        "UPDATE plans SET detail = CASE state WHEN 'declined' THEN 'me' END
                     WHERE NOT {OPEN} AND detail = 'untold' AND start_utc <= ?1"
                    ),
                    [now],
                )?;
        self.conn.execute(
            &format!(
                "DELETE FROM plans WHERE NOT cancel_due AND NOT {OPEN} AND rowid NOT IN
                 (SELECT rowid FROM plans WHERE NOT {OPEN}
                  ORDER BY updated_utc DESC, rowid DESC LIMIT ?1)"
            ),
            [KEEP_CLOSED],
        )?;
        Ok(given_up > 0)
    }
}
