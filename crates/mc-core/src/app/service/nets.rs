//! The actor's side of nets: the operator's steps, what the net's broadcasts
//! change, and the two things that go out by themselves once the operator has
//! asked for them: a check-in after a random wait, and the report written for
//! their turn. The app never moves a net on by itself.

use super::{conflict, parse_peer, storage, App};
use crate::app::broadcast::BroadcastKind;
use crate::app::chat;
use crate::app::contract::{AppError, CommandOk};
use crate::app::events::AppEvent;
use crate::app::nets::{self, NetAction, NetMe, NetMsg, NetNews, NetView};
use crate::app::plans::{self, MAX_OFFERS};
use chrono::Utc;
use mc_storage::{NetRow, PlanState, MAX_OPEN_PLANS};
use std::time::Duration;
use tokio::time::Instant;

/// A check-in waits a random time of up to this long, so that the stations
/// that heard the net open do not all send at once.
const CHECK_IN_WAIT: Duration = Duration::from_secs(90);
/// A check-in that cannot go for this long after that is given up.
const CHECK_IN_GIVES_UP: Duration = Duration::from_secs(5 * 60);
/// How soon to look again when something else is on the air.
const AGAIN: Duration = Duration::from_secs(1);
/// How often to look for a net that has gone quiet.
const LOOK: Duration = Duration::from_secs(60);
/// The most nets of other stations offered at once.
const MAX_ANNOUNCED: usize = 10;
/// An announcement names the day of the month, not the month.
const ANNOUNCE_AHEAD: chrono::Duration = chrono::Duration::days(28);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Auto {
    CheckIn,
    Report,
}

pub(super) struct NetsSide {
    check_in_wait: Duration,
    /// The net on the screen: running, or ended and not yet put aside.
    current: Option<NetView>,
    /// What is to go out by itself, from when and until when.
    due: Option<(Auto, Instant, Option<Instant>)>,
    /// What was handed to the modem and has not been seen to go out.
    sending: Option<Auto>,
    look: Instant,
}

impl NetsSide {
    pub(super) fn new(check_in_wait: Option<Duration>) -> Self {
        NetsSide {
            check_in_wait: check_in_wait.unwrap_or(CHECK_IN_WAIT),
            current: None,
            due: None,
            sending: None,
            look: Instant::now(),
        }
    }
    pub(super) fn wake(&self) -> Instant {
        self.due.map_or(self.look, |(_, at, _)| at.min(self.look))
    }
    /// Another station's modem and store.
    pub(super) fn forget(&mut self) {
        (self.current, self.due, self.sending) = (None, None, None);
    }
}

fn refused(reason: &'static str, message: &str) -> AppError {
    AppError::Refused { reason, message: message.into() }
}

fn gone() -> AppError {
    refused("nets.refused.gone", "that has changed meanwhile")
}

fn too_long() -> AppError {
    refused("nets.refused.tooLong", "not sent: it does not fit in one broadcast of this modem")
}

/// Worth keeping once it is over: this operator had a part in it. One that is
/// kept already goes on being written, or it would never end there.
fn kept(n: &NetView) -> bool {
    n.mine || n.id != 0 || matches!(n.me, NetMe::Sent | NetMe::In | NetMe::Left)
}

impl App {
    fn net_station(&self) -> Result<String, AppError> {
        Ok(self
            .active_profile()
            .ok_or_else(|| conflict("no station is selected".into()))?
            .callsign
            .to_ascii_uppercase())
    }

    /// The bytes a net message may have after `CALL: `.
    fn net_room(&self, me: &str) -> usize {
        self.broadcast_capacity().map_or(usize::MAX, |c| c.saturating_sub(me.len() + 2))
    }

    fn net_send(&mut self, me: &str, msg: &NetMsg) -> Result<(), AppError> {
        let text = msg.text(self.net_room(me)).ok_or_else(too_long)?;
        self.send_broadcast_message(&text)
    }

    /// Read the net that was running when the app was closed.
    pub(super) fn nets_opened(&mut self) {
        let Some(Ok(rows)) = self.chat.as_ref().map(|c| c.nets()) else { return };
        let me = self.net_station().unwrap_or_default();
        let now = Utc::now();
        for row in rows.into_iter().filter(|r| r.closed_utc.is_none()) {
            let Ok(mut n) = serde_json::from_str::<NetView>(&row.data) else { continue };
            n.id = row.id;
            // Nothing goes out for an operator who has not been back yet.
            n.report_on_turn = false;
            n.take_back_check_in(&me);
            if self.nets.current.is_some() || n.run_out(now) {
                n.end(if n.mine { "ended" } else { "silent" }, now);
                self.net_keep(&mut n);
            } else {
                self.nets.current = Some(n);
            }
        }
    }

    fn net_keep(&mut self, n: &mut NetView) {
        if !kept(n) {
            return;
        }
        let Some(store) = self.chat.as_mut() else { return };
        let saved = serde_json::to_string(n).map_err(|e| e.to_string()).and_then(|data| {
            let row = NetRow { id: n.id, opened_utc: n.opened_utc.clone(), closed_utc: n.closed_utc.clone(), data };
            store.net_save(&row).map_err(|e| e.to_string())
        });
        match saved {
            Ok(id) => n.id = id,
            Err(e) => tracing::warn!("could not keep a net: {e}"),
        }
    }

    /// Show `n` as the net on the screen, and keep it.
    fn net_set(&mut self, mut n: NetView) {
        self.net_keep(&mut n);
        self.nets.current = Some(n);
        self.emit(AppEvent::NetsChanged);
    }

    fn net_notice(&mut self, kind: &str, n: &NetView) {
        if !n.hidden {
            self.emit(AppEvent::NetNotice { kind: kind.into(), net_call: n.net_call.clone(), name: n.name.clone() });
        }
    }

    pub(super) fn nets(&mut self) -> Result<CommandOk, AppError> {
        let current = self.nets.current.clone();
        let mut past = Vec::new();
        for row in self.chat_store()?.nets().map_err(storage)? {
            if row.closed_utc.is_none() || current.as_ref().is_some_and(|c| c.id == row.id) {
                continue;
            }
            if let Ok(n) = serde_json::from_str::<NetView>(&row.data) {
                past.push(NetView { id: row.id, lines: Vec::new(), ..n });
            }
        }
        Ok(CommandOk::Nets { current: current.filter(|n| !n.hidden).map(Box::new), past })
    }

    pub(super) fn export_net(&mut self, id: i64, path: String) -> Result<CommandOk, AppError> {
        let net = match self.nets.current.as_ref().filter(|n| n.id == id) {
            Some(n) => n.clone(),
            None => {
                let row = self.chat_store()?.net(id).map_err(storage)?;
                let row = row.ok_or_else(|| AppError::NotFound { id: id.to_string() })?;
                serde_json::from_str(&row.data).map_err(|e| AppError::Internal { message: e.to_string() })?
            }
        };
        super::write_export(&path, &nets::csv(&net))?;
        Ok(CommandOk::Exported { count: net.stations.len() as u32, path })
    }

    /// The running net, if this station runs it.
    fn net_mine(&self) -> Result<NetView, AppError> {
        self.nets.current.clone().filter(|n| n.mine && n.running()).ok_or_else(gone)
    }

    fn net_other(&self) -> Result<NetView, AppError> {
        self.nets.current.clone().filter(|n| !n.mine && n.running()).ok_or_else(gone)
    }

    pub(super) fn net_do(&mut self, action: NetAction) -> Result<CommandOk, AppError> {
        let me = self.net_station()?;
        match action {
            NetAction::Open { name } => {
                let name =
                    nets::name_ok(&name).map_err(|why| AppError::Validation { errors: chat::field("name", why) })?;
                if self.nets.current.as_ref().is_some_and(|n| n.running() && !n.mine && n.joined()) {
                    return Err(refused("nets.refused.inAnother", "leave the net you are in first"));
                }
                // Once it is on the air it is the net on the screen (`net_sent`).
                self.net_send(&me, &NetMsg::Open { name })?;
            }
            NetAction::Confirm => {
                let msg = self.net_mine()?.next_confirm().ok_or_else(gone)?;
                self.net_send(&me, &msg)?;
            }
            NetAction::Next { call } => {
                let msg = self.net_mine()?.next_turn(call.as_deref()).ok_or_else(gone)?;
                self.net_send(&me, &msg)?;
            }
            NetAction::Add { call, traffic } => {
                let mut n = self.net_mine()?;
                let call = parse_peer(&call)?;
                if crate::app::broadcast_text::callsign(&call).is_none() || call == me {
                    let why = "A callsign with a letter and a digit, not your own";
                    return Err(AppError::Validation { errors: chat::field("call", why) });
                }
                if n.stations.len() >= nets::MAX_STATIONS {
                    return Err(refused("nets.refused.full", "at most 200 stations"));
                }
                n.check_in(&call, traffic, true, Utc::now());
                self.net_set(n);
            }
            NetAction::Remove { call } => {
                let mut n = self.net_mine()?;
                n.leave(&call, Utc::now());
                self.net_set(n);
            }
            NetAction::Close { silently } => {
                let mut n = self.net_mine()?;
                if silently {
                    n.end("ended", Utc::now());
                    self.net_set(n);
                } else {
                    self.net_send(&me, &NetMsg::Close)?;
                }
            }
            NetAction::CheckIn { traffic } => {
                let mut n = self.net_other()?;
                n.traffic = traffic;
                if n.me != NetMe::Waiting {
                    n.me = NetMe::Waiting;
                    let at = Instant::now() + self.nets.check_in_wait.mul_f64(rand::random::<f64>());
                    self.nets.due = Some((Auto::CheckIn, at, Some(at + CHECK_IN_GIVES_UP)));
                }
                self.net_set(n);
            }
            NetAction::Leave => {
                let mut n = self.net_other()?;
                match n.me {
                    NetMe::Waiting => {
                        self.net_stop_waiting(Auto::CheckIn);
                        n.take_back_check_in(&me);
                        self.net_set(n);
                    }
                    NetMe::Sent | NetMe::In => {
                        self.net_stop_waiting(Auto::Report);
                        self.net_send(&me, &NetMsg::Out { net: n.net_call })?;
                    }
                    NetMe::No | NetMe::Left => return Err(gone()),
                }
            }
            NetAction::Report { text, on_turn } => {
                let mut n = self.net_other()?;
                let text = text.trim().to_string();
                if on_turn {
                    let fits = crate::app::broadcast_text::compose(&me, &text, self.broadcast_capacity());
                    fits.map_err(|why| AppError::Validation { errors: chat::field("text", why) })?;
                    if NetMsg::parse(&text).is_some() {
                        let why = "That is a message of the net itself";
                        return Err(AppError::Validation { errors: chat::field("text", why) });
                    }
                }
                (n.report, n.report_on_turn) = (text.chars().take(nets::MAX_REPORT).collect(), on_turn);
                let turn = n.me == NetMe::In && n.turn.as_deref() == Some(&me);
                self.net_set(n);
                if !on_turn {
                    self.net_stop_waiting(Auto::Report);
                } else if turn && self.nets.sending.is_none() {
                    self.nets.due = Some((Auto::Report, Instant::now(), None));
                }
            }
            NetAction::Dismiss { id } => match self.nets.current.clone().filter(|n| n.id == id) {
                Some(n) if n.running() && n.mine => return Err(gone()),
                Some(mut n) if n.running() => {
                    self.net_stop_waiting(Auto::CheckIn);
                    self.net_stop_waiting(Auto::Report);
                    n.me = if kept(&n) { NetMe::Left } else { NetMe::No };
                    (n.hidden, n.report_on_turn) = (true, false);
                    self.net_set(n);
                }
                Some(_) => {
                    self.nets.current = None;
                    self.emit(AppEvent::NetsChanged);
                }
                None => {
                    self.chat_store()?.net_delete(id).map_err(storage)?;
                    self.emit(AppEvent::NetsChanged);
                }
            },
            NetAction::Announce { peer, id } => {
                let r = self.plan_row(&peer, &id)?;
                let at = plans::time(&r.start_utc).filter(|_| r.kind == "net" && r.i_call && r.state == PlanState::Own);
                let at = at.ok_or_else(gone)?;
                if at > Utc::now() + ANNOUNCE_AHEAD {
                    return Err(refused("nets.refused.tooFar", "a net can be announced at most 28 days ahead"));
                }
                self.net_send(&me, &NetMsg::at(at, r.freq_hz, &r.note))?;
            }
        }
        self.nets()
    }

    /// `what` is not to go out any more, whether it is due or waits for the channel.
    fn net_stop_waiting(&mut self, what: Auto) {
        if self.nets.due.is_some_and(|(k, ..)| k == what) {
            self.nets.due = None;
        }
        if self.nets.sending.take_if(|k| *k == what).is_some() {
            self.cancel_waiting_message();
        }
    }

    /// Broadcasts heard, as the discovery log took them in.
    pub(super) fn nets_heard(&mut self, events: &[AppEvent]) {
        for e in events {
            if let AppEvent::BroadcastHeard { broadcast } = e {
                self.net_heard(&broadcast.callsign, &broadcast.message);
            }
        }
    }

    fn net_heard(&mut self, from: &str, body: &str) {
        // Our own callsign on the air is an echo, or somebody else: neither runs our net.
        let Ok(me) = self.net_station() else { return };
        if from.eq_ignore_ascii_case(&me) {
            return;
        }
        let (now, msg) = (Utc::now(), NetMsg::parse(body));
        let current = self.nets.current.as_ref();
        match &msg {
            Some(NetMsg::At { day, hour, minute, freq_hz, name }) => {
                if let Some(at) = nets::announced_time(*day, *hour, *minute, now) {
                    self.net_announced(from, at, *freq_hz, name);
                }
            }
            Some(NetMsg::Open { name }) => {
                let another = match current.filter(|n| n.running()) {
                    None => true,
                    Some(n) if n.net_call == from => n.is_another(name, now),
                    Some(n) => !n.joined(),
                };
                if another {
                    self.net_replace("silent");
                    let n = self.net_began(from, name, false);
                    self.net_notice("open", &n);
                    self.nets.current = Some(n);
                }
            }
            // The opening was missed: the net is there all the same.
            Some(NetMsg::Ok { .. } | NetMsg::Next { .. })
                if current.is_none_or(|n| !n.running() && n.net_call != from) =>
            {
                self.net_replace("silent");
                self.nets.current = Some(self.net_began(from, "", false));
            }
            _ => {}
        }
        self.net_apply(from, body, &me);
    }

    fn net_began(&self, net_call: &str, name: &str, mine: bool) -> NetView {
        NetView {
            modem: self.active_profile().map_or(String::new(), |p| plans::modem_name(p.modem.driver()).into()),
            freq_hz: self.qsy_original(Instant::now()).map(|t| t.freq_hz),
            ..NetView::new(net_call, name, mine, Utc::now())
        }
    }

    /// Another net takes the place of the one on the screen.
    fn net_replace(&mut self, how: &str) {
        self.net_stop_waiting(Auto::CheckIn);
        self.net_stop_waiting(Auto::Report);
        if let Some(mut n) = self.nets.current.take().filter(NetView::running) {
            n.end(how, Utc::now());
            self.net_keep(&mut n);
        }
    }

    /// Our own broadcast message was on the air.
    pub(super) fn net_sent(&mut self, body: &str) {
        self.nets.sending = None;
        let Ok(me) = self.net_station() else { return };
        let running = self.nets.current.as_ref().filter(|n| n.running());
        match NetMsg::parse(body) {
            Some(NetMsg::Open { name }) if running.is_none_or(|n| !n.mine || n.is_another(&name, Utc::now())) => {
                self.net_replace("ended");
                self.nets.current = Some(self.net_began(&me, &name, true));
            }
            // Checked in by typing it, to a net whose opening was missed.
            Some(NetMsg::In { net, .. }) if net != me && running.is_none() => {
                self.nets.current = Some(self.net_began(&net, "", false));
            }
            _ => {}
        }
        self.net_apply(&me, body, &me);
    }

    /// Our own broadcast message will not go out, or was not seen to.
    pub(super) fn net_unsent(&mut self) {
        let Some(what) = self.nets.sending.take() else { return };
        let (Some(mut n), Ok(me)) = (self.nets.current.clone(), self.net_station()) else { return };
        match what {
            Auto::CheckIn if n.me == NetMe::Waiting => n.take_back_check_in(&me),
            Auto::Report => n.report_on_turn = false,
            Auto::CheckIn => return,
        }
        self.net_notice("notSent", &n);
        self.net_set(n);
    }

    fn net_apply(&mut self, from: &str, body: &str, me: &str) {
        let Some(mut n) = self.nets.current.clone() else { return };
        let news = n.apply(from, body, me, Utc::now());
        if self.nets.current.as_ref() == Some(&n) {
            return;
        }
        if n.me != NetMe::Waiting && self.nets.due.is_some_and(|(k, ..)| k == Auto::CheckIn) {
            self.nets.due = None;
        }
        self.net_set(n.clone());
        for what in news {
            match what {
                NetNews::Turn => {
                    if n.report_on_turn {
                        self.nets.due = Some((Auto::Report, Instant::now(), None));
                    }
                    self.net_notice("turn", &n);
                }
                NetNews::Next => self.net_notice("next", &n),
                NetNews::Closed => {
                    self.net_stop_waiting(Auto::CheckIn);
                    self.net_stop_waiting(Auto::Report);
                    if !n.mine && n.me == NetMe::In {
                        self.net_notice("closed", &n);
                    }
                }
            }
        }
    }

    /// Another station's next net, offered on the Planned page.
    fn net_announced(&mut self, from: &str, at: chrono::DateTime<Utc>, freq_hz: u64, name: &str) {
        let now = Utc::now();
        let Some(Ok(open)) = self.chat.as_ref().map(|c| c.plans_open()) else { return };
        let Some(Ok(closed)) = self.chat.as_ref().map(|c| c.plans_closed()) else { return };
        let start = plans::text(at);
        let known = |r: &&mc_storage::PlanRow| r.kind == "net" && r.peer == from && r.start_utc == start;
        // Said again: it is on the page already, or the operator did not want it.
        if at <= now || open.iter().chain(&closed).any(|r| known(&r)) {
            return;
        }
        let offers = || open.iter().filter(|r| r.kind == "net" && r.state == PlanState::Offered);
        if open.len() >= MAX_OPEN_PLANS as usize
            || offers().count() >= MAX_ANNOUNCED
            || offers().filter(|r| r.peer == from).count() >= MAX_OFFERS
        {
            return;
        }
        let modem = self.active_profile().map_or("", |p| plans::modem_name(p.modem.driver()));
        self.plan_offered(plans::announced(from, at, freq_hz, modem, name));
    }

    /// Why a broadcast message cannot go this moment, without telling anyone.
    fn net_must_wait(&self) -> bool {
        let gap = self.gaps.ends(BroadcastKind::Message, self.beacon_every());
        gap.is_some_and(|at| at > Instant::now())
            || self.update_hold
            || self.unattended
            || self.broadcast_silent
            || self.qsy_pending()
            || self.waiting_refusal().is_some()
            || self.broadcast_checks(Some(0)).is_err()
    }

    /// What is due by itself, and nets that nobody closed.
    pub(super) fn nets_due(&mut self) {
        let now = Instant::now();
        if now >= self.nets.look {
            self.nets.look = now + LOOK;
            if let Some(mut n) = self.nets.current.clone().filter(|n| n.run_out(Utc::now())) {
                self.net_stop_waiting(Auto::CheckIn);
                self.net_stop_waiting(Auto::Report);
                n.end(if n.mine { "ended" } else { "silent" }, Utc::now());
                self.net_set(n);
            }
        }
        let Some((what, at, until)) = self.nets.due.filter(|(_, at, _)| *at <= now) else { return };
        let (Ok(me), Some(n)) = (self.net_station(), self.nets.current.clone()) else {
            self.nets.due = None;
            return;
        };
        let wanted = match what {
            Auto::CheckIn => n.running() && n.me == NetMe::Waiting,
            Auto::Report => n.running() && n.report_on_turn && n.turn.as_deref() == Some(&me),
        };
        if !wanted {
            self.nets.due = None;
            return;
        }
        if self.net_must_wait() {
            if until.is_some_and(|u| now >= u) {
                (self.nets.due, self.nets.sending) = (None, Some(what));
                self.net_unsent();
            } else {
                let _ = at;
                self.nets.due = Some((what, now + AGAIN, until));
            }
            return;
        }
        (self.nets.due, self.nets.sending) = (None, Some(what));
        let sent = match what {
            Auto::CheckIn => self.net_send(&me, &NetMsg::In { net: n.net_call.clone(), traffic: n.traffic }),
            Auto::Report => self.send_broadcast_message(&n.report),
        };
        if sent.is_err() {
            self.net_unsent();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_net_only_heard_is_not_kept() {
        let mut n = NetView::new("ZS6NET", "x", false, Utc::now());
        assert!(!kept(&n));
        n.me = NetMe::Waiting;
        assert!(!kept(&n));
        n.me = NetMe::Sent;
        assert!(kept(&n));
        // Checking in again, or given up: what was written of it is kept up to date.
        n.id = 7;
        for me in [NetMe::Waiting, NetMe::No] {
            n.me = me;
            assert!(kept(&n), "{me:?}");
        }
    }
}
