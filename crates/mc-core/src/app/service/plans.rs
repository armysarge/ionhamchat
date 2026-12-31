//! The actor's side of planned contacts (plan/1): proposing and answering
//! them, and what is done when their time comes. Nothing here places a call.
//!
//! A proposal goes out again on each link until it is answered, and a repeat
//! is answered again, so a lost frame costs a link and nothing else.

use super::{conflict, parse_peer, storage, App};
use crate::app::chat;
use crate::app::contract::{AppError, CommandOk};
use crate::app::events::{AppEvent, SessionInfo};
use crate::app::modem::ModemCmd;
use crate::app::plans::{
    self, PlanDraft, PlanView, MAX_AHEAD, MAX_OFFERS, MOVE_BEFORE, MOVE_UNTIL, SENT, UNTOLD, WINDOW,
};
use crate::app::qsy::Tuning;
use crate::app::rig::RigChange;
use crate::session::{unix_now, PeerMsg};
use chrono::{DateTime, Utc};
use mc_storage::{PlanMoved, PlanRow, PlanState, MAX_OPEN_PLANS};
use mch_protocol::plan::{Answer, AnswerCode, Proposal};
use mch_protocol::{ObjectId, CAP_PLAN};
use std::time::Duration;
use tokio::time::Instant;

/// How often the plans are looked at.
const TICK: Duration = Duration::from_secs(5);
const TIDY_EVERY: Duration = Duration::from_secs(3600);
/// How long a station that never comes back is still to be told.
const TELL_DAYS: i64 = 30;

pub(super) struct PlansSide {
    clock: fn() -> DateTime<Utc>,
    tick: Duration,
    next: Instant,
    tidy: Instant,
}

impl PlansSide {
    pub(super) fn new(clock: Option<fn() -> DateTime<Utc>>, tick: Option<Duration>) -> Self {
        let now = Instant::now();
        PlansSide { clock: clock.unwrap_or(Utc::now), tick: tick.unwrap_or(TICK), next: now, tidy: now }
    }
    pub(super) fn wake(&self) -> Instant {
        self.next
    }
    pub(super) fn look_now(&mut self) {
        self.next = Instant::now();
    }
}

fn refused(reason: &'static str, message: &str) -> AppError {
    AppError::Refused { reason, message: message.into() }
}

fn invalid(field: &str, message: impl Into<String>) -> AppError {
    AppError::Validation { errors: chat::field(field, message) }
}

fn gone() -> AppError {
    refused("plans.refused.gone", "that has changed meanwhile")
}

fn tuning(r: &PlanRow) -> Tuning {
    Tuning { freq_hz: r.freq_hz, mode: r.mode.clone(), passband_hz: None }
}

impl App {
    fn plans_now(&self) -> DateTime<Utc> {
        (self.plans.clock)()
    }

    pub(super) fn plan_row(&mut self, peer: &str, id: &str) -> Result<PlanRow, AppError> {
        let oid = ObjectId::from_hex(id).ok_or_else(|| invalid("id", "not a plan's id"))?;
        self.chat_store()?.plan(peer, &oid.0).map_err(storage)?.ok_or_else(|| AppError::NotFound { id: id.into() })
    }

    fn save_plan(&mut self, r: &PlanRow) -> Result<(), AppError> {
        self.chat_store()?.plan_save(r).map_err(storage)?;
        self.emit(AppEvent::PlansChanged);
        Ok(())
    }

    /// As `save_plan`, where nobody waits for an answer.
    fn keep(&mut self, r: &PlanRow) -> bool {
        self.save_plan(r).inspect_err(|e| tracing::warn!("could not keep a planned contact: {e}")).is_ok()
    }

    fn plan_notice(&mut self, kind: &str, r: &PlanRow) {
        let (peer, at) = (&r.peer, r.start_utc.get(..16).unwrap_or_default().replace('T', " "));
        let where_ = super::qsy::describe(&tuning(r));
        let net = r.kind == "net";
        let what = if net { format!("Net {} of {peer}", r.note) } else { format!("Planned contact with {peer}") };
        let text = match kind {
            "offered" if net => format!("{peer} announces the net {} at {at} UTC on {where_}", r.note),
            "missed" if net => format!("{what} at {at} UTC passed while the app was closed"),
            "moved" if net => format!("Radio moved to {where_}: {what}"),
            "notMoved" if net => format!("The radio was not moved, the station was busy: {what}"),
            "offered" => format!("{peer} proposes a contact at {at} UTC on {where_}"),
            "accepted" => format!("{peer} agreed to the contact at {at} UTC on {where_}"),
            "declined" => format!("{peer} declined the contact at {at} UTC"),
            "full" => format!("{peer} has no room for more planned contacts"),
            "cancelled" => format!("{peer} called off the contact at {at} UTC"),
            "unsupported" => format!("{peer} uses a version without planned contacts"),
            "expired" => format!("The proposed contact with {peer} at {at} UTC was not answered in time"),
            "soon" => format!("{what} at {at} UTC on {where_}"),
            "start" => format!("It is time: {what} on {where_}"),
            "missed" => format!("The planned contact with {peer} at {at} UTC passed while the app was closed"),
            "moved" => format!("Radio moved to {where_} for the planned contact with {peer}"),
            _ => format!("The radio was not moved for the planned contact with {peer}: the station was busy"),
        };
        let line = self.discovery.note("plan", text);
        self.emit(line);
        self.emit(AppEvent::PlanNotice { kind: kind.into(), plan: Box::new(PlanView::of(r)) });
    }

    /// Linked with `peer`, and whether it knows planned contacts.
    fn plan_link(&self, peer: &str) -> Option<bool> {
        let s = self.session.as_ref().filter(|s| !s.ping && s.peer.eq_ignore_ascii_case(peer))?;
        Some(s.caps.iter().any(|c| c == CAP_PLAN))
    }

    /// Hand a message to the link with `peer`, if there is one that takes it.
    fn tell(&self, peer: &str, m: PeerMsg) -> bool {
        self.plan_link(peer) == Some(true) && self.command_modem(ModemCmd::Peer(m)).is_ok()
    }

    /// Send our proposal if it can go now; marked once it has.
    fn send_plan(&self, r: &mut PlanRow) {
        let Some(p) = plans::proposal(r, unix_now()) else {
            tracing::warn!("a planned contact cannot be sent as stored");
            return;
        };
        if self.tell(&r.peer, PeerMsg::PlanPropose(ObjectId(r.wire_id), p)) {
            r.detail = Some(SENT.into());
        }
    }

    fn send_answer(&self, peer: &str, id: ObjectId, code: AnswerCode) -> bool {
        self.tell(peer, PeerMsg::PlanAnswer(id, Answer { code, clock: unix_now() }))
    }

    pub(super) fn plans(&mut self) -> Result<CommandOk, AppError> {
        let store = self.chat_store()?;
        let mut rows = store.plans_open().map_err(storage)?;
        rows.extend(store.plans_closed().map_err(storage)?);
        Ok(CommandOk::Plans { plans: rows.iter().map(PlanView::of).collect() })
    }

    pub(super) fn propose_plan(&mut self, mut d: PlanDraft) -> Result<CommandOk, AppError> {
        let local = self.active_profile().ok_or_else(|| conflict("no station is selected".into()))?.callsign;
        let net = d.kind == "net";
        let peer = if net && d.peer.trim().is_empty() { local.clone() } else { parse_peer(&d.peer)? };
        let me = peer.eq_ignore_ascii_case(&local);
        if net {
            // Told to everyone, when the operator announces it; never proposed.
            (d.i_call, d.share, d.replaces) = (me, false, None);
            d.note = super::super::nets::name_ok(&d.note).map_err(|why| invalid("note", why))?;
        } else if me {
            return Err(invalid("peer", "that is this station"));
        }
        let now = self.plans_now();
        let start = plans::time(&d.start_utc).ok_or_else(|| invalid("startUtc", "Give a date and a time"))?;
        if start <= now {
            return Err(invalid("startUtc", "That time has passed"));
        }
        if start > now + MAX_AHEAD {
            return Err(invalid("startUtc", "At most a year ahead"));
        }
        let mut row = PlanRow {
            peer: peer.clone(),
            wire_id: ObjectId::random().0,
            kind: if net { "net" } else { "contact" }.into(),
            state: if d.share { PlanState::Proposed } else { PlanState::Own },
            detail: None,
            start_utc: plans::text(start),
            repeat: d.repeat,
            i_call: d.i_call,
            freq_hz: d.freq_hz,
            mode: d.mode,
            modem: d.modem,
            note: d.note.trim().into(),
            replaces: None,
            cancel_due: false,
            clock_diff_s: None,
            move_radio: d.move_radio,
            reminded: false,
            started: false,
            moved: PlanMoved::No,
            from_hz: None,
            from_mode: None,
            missed_utc: None,
            created_utc: mc_storage::now_utc(),
            updated_utc: String::new(),
        };
        let p = plans::proposal(&row, 0).ok_or_else(|| invalid("freqHz", "That can't be planned"))?;
        p.validate().map_err(|e| {
            let field = if p.freq_hz == 0 || u64::from(p.freq_hz) > mch_protocol::payload::MAX_FREQ_HZ {
                "freqHz"
            } else {
                "note"
            };
            invalid(field, e.to_string())
        })?;
        if d.share && self.plan_link(&peer) == Some(false) {
            return Err(refused("plans.refused.unsupported", "that station's version has no planned contacts"));
        }
        let old = match &d.replaces {
            Some(id) => {
                let old = self.plan_row(&peer, id)?;
                if old.state != PlanState::Offered {
                    return Err(gone());
                }
                Some(old)
            }
            None => None,
        };
        let open = self.chat_store()?.plans_open().map_err(storage)?.len() as u32;
        if open >= MAX_OPEN_PLANS + u32::from(old.is_some()) {
            return Err(refused("plans.refused.full", "at most 100 contacts can be planned"));
        }
        self.remind_no_more_than_once(&mut row);
        if let Some(mut old) = old {
            (old.state, old.detail) = (PlanState::Replaced, Some("me".into()));
            // Only a proposal takes its place at the other station.
            if d.share {
                row.replaces = Some(old.wire_id);
            } else {
                old.state = PlanState::Declined;
                if !self.send_answer(&peer, ObjectId(old.wire_id), AnswerCode::Declined) {
                    old.detail = Some(UNTOLD.into());
                }
            }
            self.chat_store()?.plan_save(&old).map_err(storage)?;
        }
        if d.share {
            self.send_plan(&mut row);
        }
        self.save_plan(&row)?;
        self.plans()
    }

    /// Already within the reminder's time: the operator is at the station now.
    fn remind_no_more_than_once(&self, r: &mut PlanRow) {
        let lead = chrono::Duration::minutes(self.notify_prefs().plan_minutes.into());
        r.reminded = plans::time(&r.start_utc).is_some_and(|t| t - lead <= self.plans_now());
    }

    /// `accept`: whether the radio is to be moved; `None` declines.
    pub(super) fn answer_plan(&mut self, peer: &str, id: &str, accept: Option<bool>) -> Result<CommandOk, AppError> {
        let mut r = self.plan_row(&parse_peer(peer)?, id)?;
        let net = r.kind == "net";
        let passed = plans::time(&r.start_utc).is_none_or(|t| t <= self.plans_now());
        if r.state != PlanState::Offered || passed {
            return Err(gone());
        }
        let code = match accept {
            Some(move_radio) => {
                (r.state, r.move_radio) = (PlanState::Agreed, move_radio);
                self.remind_no_more_than_once(&mut r);
                AnswerCode::Accepted
            }
            None => {
                r.state = PlanState::Declined;
                AnswerCode::Declined
            }
        };
        if net && accept.is_some() {
            r.state = PlanState::Own; // it takes place whoever comes
        }
        let told = net || self.send_answer(&r.peer, ObjectId(r.wire_id), code);
        r.detail = match (told, accept) {
            (false, _) => Some(UNTOLD.into()),
            (true, Some(_)) => None,
            (true, None) => Some("me".into()),
        };
        self.save_plan(&r)?;
        self.plans()
    }

    /// A net another station announced.
    pub(super) fn plan_offered(&mut self, r: PlanRow) {
        if self.keep(&r) {
            self.plan_notice("offered", &r);
        }
    }

    /// The other station hears of it now, or on the next link.
    fn call_off(&self, r: &mut PlanRow) {
        // A proposal that never went out, and a note of our own, are nobody's
        // business; one that was kept as a note may still have to be told.
        r.cancel_due = r.cancel_due
            || r.state == PlanState::Agreed
            || (r.state == PlanState::Proposed && r.detail.as_deref() == Some(SENT));
        if r.cancel_due {
            self.tell(&r.peer, PeerMsg::PlanCancel(ObjectId(r.wire_id)));
        }
    }

    pub(super) fn cancel_plan(&mut self, peer: &str, id: &str) -> Result<CommandOk, AppError> {
        let mut r = self.plan_row(&parse_peer(peer)?, id)?;
        if r.state == PlanState::Offered {
            return self.answer_plan(peer, id, None);
        }
        if !r.state.open() {
            return Err(gone());
        }
        self.call_off(&mut r);
        (r.state, r.detail) = (PlanState::Cancelled, Some("me".into()));
        self.save_plan(&r)?;
        self.plans()
    }

    pub(super) fn keep_plan(&mut self, peer: &str, id: &str) -> Result<CommandOk, AppError> {
        let mut r = self.plan_row(&parse_peer(peer)?, id)?;
        if r.state != PlanState::Proposed {
            return Err(gone());
        }
        self.call_off(&mut r);
        (r.state, r.detail) = (PlanState::Own, None);
        self.save_plan(&r)?;
        self.plans()
    }

    pub(super) fn set_plan_radio(&mut self, peer: &str, id: &str, on: bool) -> Result<CommandOk, AppError> {
        let mut r = self.plan_row(&parse_peer(peer)?, id)?;
        if !r.state.open() {
            return Err(gone());
        }
        r.move_radio = on;
        self.save_plan(&r)?;
        self.plans()
    }

    pub(super) fn dismiss_plan(&mut self, peer: &str, id: &str) -> Result<CommandOk, AppError> {
        let mut r = self.plan_row(&parse_peer(peer)?, id)?;
        if r.missed_utc.take().is_some() {
            self.save_plan(&r)?;
        } else if r.state.open() {
            return Err(gone());
        } else if r.cancel_due || r.detail.as_deref() == Some(UNTOLD) {
            return Err(refused("plans.refused.untold", "the other station has still to be told"));
        } else {
            self.chat_store()?.plan_delete(&r.peer, &r.wire_id).map_err(storage)?;
            self.emit(AppEvent::PlansChanged);
        }
        self.plans()
    }

    pub(super) fn finish_plan(&mut self, peer: &str, id: &str, go_back: bool) -> Result<CommandOk, AppError> {
        let mut r = self.plan_row(&parse_peer(peer)?, id)?;
        if !r.state.stands() {
            return Err(gone());
        }
        if go_back {
            let hz = r.from_hz.ok_or_else(gone)?;
            self.qsy_owns_rig()?;
            self.tune_for_plan(hz, r.from_mode.as_deref().unwrap_or_default())?;
        }
        plans::finish(&mut r, self.plans_now(), false);
        self.save_plan(&r)?;
        self.plans()
    }

    fn tune_for_plan(&mut self, hz: u64, mode: &str) -> Result<(), AppError> {
        let mut changes = vec![RigChange::Frequency { hz }];
        if !mode.is_empty() {
            changes.push(RigChange::Mode { mode: mode.into(), passband_hz: 0 });
        }
        self.rig_set_all(&changes).map(|_| ())
    }

    /// Whether a plan has the radio now, so that the frequency schedule waits.
    pub(super) fn plan_holds_radio(&self) -> bool {
        let now = self.plans_now();
        let Some(rows) = self.chat.as_ref().and_then(|c| c.plans_open().ok()) else { return false };
        rows.iter()
            .filter(|r| r.state.stands() && r.move_radio)
            .any(|r| plans::time(&r.start_utc).is_some_and(|t| now >= t - MOVE_BEFORE && now < t + WINDOW))
    }

    /// Look at every open plan: what is to be said, moved or ended now.
    pub(super) fn plans_due(&mut self) {
        let wake = Instant::now();
        self.plans.next = wake + self.plans.tick;
        let now = self.plans_now();
        let rows = match self.chat.as_ref().map(|c| c.plans_open()) {
            Some(Ok(rows)) => rows,
            Some(Err(e)) => return tracing::warn!("could not read the planned contacts: {e}"),
            None => return,
        };
        for r in rows {
            self.plan_due(r, now);
        }
        if wake >= self.plans.tidy {
            self.plans.tidy = wake + TIDY_EVERY;
            let before = plans::text(Utc::now() - chrono::Duration::days(TELL_DAYS));
            match self.chat.as_mut().map(|c| c.plans_tidy(&before, &plans::text(now))) {
                Some(Ok(true)) => self.emit(AppEvent::PlansChanged),
                Some(Err(e)) => tracing::warn!("could not tidy the planned contacts: {e}"),
                Some(Ok(false)) | None => {}
            }
        }
    }

    fn plan_due(&mut self, mut r: PlanRow, now: DateTime<Utc>) {
        let Some(start) = plans::time(&r.start_utc) else { return };
        let before = r.clone();
        if !r.state.stands() {
            if now >= start {
                r.state = PlanState::Expired;
                if self.keep(&r) && r.kind != "net" {
                    self.plan_notice("expired", &r);
                }
            }
            return;
        }
        if now >= start + WINDOW {
            let missed = !r.started;
            plans::finish(&mut r, now, missed);
            if self.keep(&r) && missed {
                self.plan_notice("missed", &before);
            }
            return;
        }
        let mut say = Vec::new();
        let lead = i64::from(self.notify_prefs().plan_minutes);
        if lead > 0 && !r.reminded && now < start && now >= start - chrono::Duration::minutes(lead) {
            r.reminded = true;
            say.push("soon");
        }
        if r.move_radio && r.moved == PlanMoved::No && now >= start - MOVE_BEFORE {
            if self.move_for_plan(&mut r) {
                r.moved = PlanMoved::Yes;
                say.push("moved");
            } else if now >= start + MOVE_UNTIL {
                r.moved = PlanMoved::Failed;
                say.push("notMoved");
            }
        }
        if !r.started && now >= start {
            r.started = true;
            say.push("start");
        }
        // Said only once it is written: otherwise it would be said every time.
        if r != before && self.keep(&r) {
            for kind in say {
                self.plan_notice(kind, &r);
            }
        }
    }

    /// Move the radio if nothing speaks against it now.
    fn move_for_plan(&mut self, r: &mut PlanRow) -> bool {
        // What waits for a clear channel was meant for the frequency it is on.
        if self.qsy_pending() || self.wait.is_some() || self.update_hold || !self.retune_clear() {
            return false;
        }
        let from = self.qsy_original(Instant::now());
        if let Some(f) = &from {
            if f.freq_hz == r.freq_hz && (r.mode.is_empty() || f.mode == r.mode) {
                return true; // there already
            }
        }
        if self.tune_for_plan(r.freq_hz, &r.mode).is_err() {
            return false;
        }
        (r.from_hz, r.from_mode) = from.map_or((None, None), |f| (Some(f.freq_hz), Some(f.mode)));
        true
    }

    /// A link is up: what the other station has not confirmed goes again.
    pub(super) fn plans_session_started(&mut self, s: &SessionInfo) {
        if s.ping {
            return;
        }
        let supported = self.plan_link(&s.peer) == Some(true);
        let Some(Ok(rows)) = self.chat.as_ref().map(|c| c.plans_to_tell(&s.peer)) else { return };
        for mut r in rows {
            let detail = r.detail.clone();
            if r.cancel_due {
                self.tell(&r.peer, PeerMsg::PlanCancel(ObjectId(r.wire_id)));
            } else if supported {
                self.send_plan(&mut r);
            } else {
                r.detail = Some("unsupported".into());
            }
            if r.detail != detail && self.keep(&r) && !supported {
                self.plan_notice("unsupported", &r);
            }
        }
    }

    pub(super) fn on_peer_plan(&mut self, m: PeerMsg) {
        let Some(peer) = self.session.as_ref().map(|s| s.peer.to_ascii_uppercase()) else { return };
        let id = match &m {
            PeerMsg::PlanPropose(id, _) | PeerMsg::PlanAnswer(id, _) | PeerMsg::PlanCancel(id) => *id,
            _ => return,
        };
        let row = match self.chat.as_ref().map(|c| c.plan(&peer, &id.0)) {
            Some(Ok(row)) => row,
            Some(Err(e)) => return tracing::warn!("could not read a planned contact: {e}"),
            None => return,
        };
        match m {
            PeerMsg::PlanPropose(_, p) => self.on_proposal(&peer, id, &p, row),
            PeerMsg::PlanAnswer(_, a) => match row {
                Some(r) => self.on_plan_answer(r, a),
                None => tracing::debug!("an answer to a planned contact we do not have ({id})"),
            },
            _ => self.on_plan_cancel(&peer, id, row),
        }
    }

    fn on_proposal(&mut self, peer: &str, id: ObjectId, p: &Proposal, row: Option<PlanRow>) {
        if let Some(mut r) = row {
            // A repeat: our answer did not arrive, or was never sent.
            let code = match r.state {
                PlanState::Agreed => AnswerCode::Accepted,
                PlanState::Declined => AnswerCode::Declined,
                _ => return,
            };
            if self.send_answer(peer, id, code) && r.detail.as_deref() == Some(UNTOLD) {
                r.detail = (code == AnswerCode::Declined).then(|| "me".into());
                self.keep(&r);
            }
            return;
        }
        let now = self.plans_now();
        let mut r = plans::offered(peer, id, p, now);
        let Some(store) = self.chat.as_mut() else { return };
        let mut replaced = false;
        if let Some(old) = &p.replaces {
            // Only our own unanswered proposal can be answered this way.
            match store.plan(peer, &old.0) {
                Ok(Some(mut old)) if old.state == PlanState::Proposed => {
                    (old.state, old.detail) = (PlanState::Replaced, Some("them".into()));
                    if let Err(e) = store.plan_save(&old) {
                        return tracing::warn!("could not replace a planned contact: {e}");
                    }
                    self.emit(AppEvent::PlansChanged);
                    replaced = true;
                }
                Ok(_) => {}
                Err(e) => return tracing::warn!("could not read a planned contact: {e}"),
            }
        }
        let Some(Ok(open)) = self.chat.as_ref().map(|c| c.plans_open()) else { return };
        let from_them =
            open.iter().filter(|o| o.kind != "net" && o.state == PlanState::Offered && o.peer == peer).count();
        // The answer to our own proposal always has room: that one has just ended.
        if open.len() >= MAX_OPEN_PLANS as usize || (from_them >= MAX_OFFERS && !replaced) {
            self.send_answer(peer, id, AnswerCode::Full);
            return;
        }
        let kind = if plans::time(&r.start_utc).is_some_and(|t| t > now) {
            "offered"
        } else {
            r.state = PlanState::Expired;
            "expired"
        };
        if self.keep(&r) {
            self.plan_notice(kind, &r);
        }
    }

    fn on_plan_answer(&mut self, mut r: PlanRow, a: Answer) {
        r.clock_diff_s = Some(i64::from(a.clock) - self.plans_now().timestamp());
        let kind = match (a.code, r.state) {
            (AnswerCode::Cancelled, _) if r.cancel_due => {
                r.cancel_due = false;
                self.keep(&r);
                return;
            }
            (AnswerCode::Accepted, PlanState::Proposed) => {
                (r.state, r.detail) = (PlanState::Agreed, None);
                self.remind_no_more_than_once(&mut r);
                "accepted"
            }
            (AnswerCode::Declined, PlanState::Proposed) => {
                (r.state, r.detail) = (PlanState::Declined, Some("them".into()));
                "declined"
            }
            (AnswerCode::Full, PlanState::Proposed) => {
                (r.state, r.detail) = (PlanState::Declined, Some("full".into()));
                "full"
            }
            _ => return,
        };
        if self.keep(&r) {
            self.plan_notice(kind, &r);
        }
    }

    fn on_plan_cancel(&mut self, peer: &str, id: ObjectId, row: Option<PlanRow>) {
        if let Some(mut r) = row.filter(|r| r.state.open() && r.state != PlanState::Own) {
            (r.state, r.detail) = (PlanState::Cancelled, Some("them".into()));
            if !self.keep(&r) {
                return; // not confirmed: it comes again
            }
            self.plan_notice("cancelled", &r);
        }
        self.send_answer(peer, id, AnswerCode::Cancelled);
    }
}
