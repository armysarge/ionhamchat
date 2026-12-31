//! The actor's side of calling a station when it is next heard, to deliver
//! what is queued for it (see `app/autoconnect.rs`). The call itself is an
//! ordinary one: the same checks, data mode and wait for a clear channel.

use super::{conflict, parse_peer, App};
use crate::app::contract::{AppCommand, AppError, CommandOk};
use crate::app::discovery::HeardSource;
use crate::app::events::{AppEvent, ModemState, SessionDirection, SessionInfo};
use crate::app::modem::ModemCmd;
use mercury_adapter::Callsign;
use tokio::time::Instant;

/// Commands that show the operator is at a link that was made by itself.
fn joins_in(cmd: &AppCommand) -> bool {
    matches!(
        cmd,
        AppCommand::SendChat { .. }
            | AppCommand::RetryChat { .. }
            | AppCommand::SendViaRelay { .. }
            | AppCommand::Typing { .. }
            | AppCommand::React { .. }
            | AppCommand::SendFile { .. }
            | AppCommand::AcceptFile { .. }
            | AppCommand::RequestInfo { .. }
            | AppCommand::SendEmail
            | AppCommand::SendUnencrypted { .. }
            | AppCommand::ProposeQsy { .. }
            | AppCommand::AnswerQsy { .. }
            | AppCommand::ProposePlan { .. }
            | AppCommand::AnswerPlan { .. }
            | AppCommand::CancelPlan { .. }
    )
}

impl App {
    pub(super) fn set_auto_connect(&mut self, peer: &str, on: bool) -> Result<CommandOk, AppError> {
        let peer = parse_peer(peer)?;
        if !on {
            self.auto.disarm(&peer);
            return Ok(CommandOk::Done);
        }
        let Some(p) = self.active_profile() else { return Err(conflict("no station is selected".into())) };
        // Without broadcasts no station is heard outside a link: nothing would ever start the call.
        if !p.modem.capabilities().broadcast {
            return Err(conflict("this modem does not hear stations outside a link".into()));
        }
        if !Callsign::parse(&p.callsign).is_ok_and(|c| c.can_call()) {
            return Err(conflict(format!("calls cannot be placed from {}", p.callsign)));
        }
        if !self.attached() {
            return Err(conflict("the modem is not ready".into()));
        }
        self.auto.arm(&peer);
        Ok(CommandOk::Done)
    }

    /// Before a command: whether it is the operator joining a link.
    pub(super) fn auto_command(&mut self, cmd: &AppCommand) {
        if joins_in(cmd) {
            self.auto.operator_joined();
        }
    }

    /// The operator stopped a call it was making to `peer`: it does not try again.
    pub(super) fn auto_call_stopped(&mut self, peer: &str) {
        self.auto.disarm(peer);
        self.auto_note(format!("{peer} will not be called by itself any more: its call was stopped"));
    }

    fn auto_note(&mut self, text: String) {
        let line = self.discovery.note("call", text);
        self.emit(line);
    }

    /// Whether messages wait for `peer` that no link has taken.
    fn has_queued(&self, peer: &str) -> bool {
        self.chat.as_ref().and_then(|c| c.queued_for(peer).ok()).is_some_and(|q| !q.is_empty())
    }

    /// What the air just brought: a CQ, beacon or station ID may be the one
    /// waited for. A session is no such sign.
    pub(super) fn auto_heard(&mut self, events: &[AppEvent]) {
        for e in events {
            let AppEvent::Heard { station } = e else { continue };
            let on_air = matches!(station.source, Some(HeardSource::Cq | HeardSource::Beacon | HeardSource::Id));
            if !on_air || !self.auto.armed(&station.callsign) || !self.has_queued(&station.callsign) {
                continue;
            }
            self.auto.heard(&station.callsign, Instant::now(), rand::random());
        }
    }

    /// Whether a call may start by itself: idle, and nothing else about to send.
    fn auto_may_call(&self) -> bool {
        matches!(self.modem, ModemState::Ready | ModemState::Listening)
            && self.session.is_none()
            && self.wait.is_none()
            && !self.update_hold
            && !self.broadcasts.busy()
            && !self.tx_held()
            && !self.qsy_pending()
    }

    /// Make the call that is due, end a link that has gone quiet, and publish
    /// what changed.
    pub(super) fn sync_auto(&mut self) {
        let now = Instant::now();
        if let Some(peer) = self.auto.take_due(now).filter(|p| self.has_queued(p)) {
            if self.receive_only_shown.0 {
                self.auto_note(format!("{peer} not called: Receive only is on"));
            } else if self.unattended {
                self.auto_note(format!("{peer} not called: nobody is there"));
            } else if self.auto_may_call() {
                self.auto_call(&peer, now);
            } else {
                self.auto_note(format!("{peer} not called: the station was busy"));
            }
        }
        if self.auto.quiet(now) {
            self.auto_hang_up(now);
        }
        let view = self.auto.view();
        if view != self.auto_shown {
            self.auto_shown = view.clone();
            self.emit(AppEvent::AutoConnect { stations: view });
        }
    }

    fn auto_call(&mut self, peer: &str, now: Instant) {
        self.auto_note(format!("calling {peer} by itself: messages are queued for it"));
        match self.place_call(peer.to_string()) {
            Ok(_) => self.auto.call_started(peer, now),
            Err(e) => self.auto_note(format!("{peer} not called: {e}")),
        }
    }

    fn auto_hang_up(&mut self, now: Instant) {
        let Some(s) = self.session.clone() else { return self.auto.operator_joined() };
        // Still being sent (a slow link says nothing for minutes), unless the
        // link's encryption holds it back: it will not go on this one.
        let sending = self.chat.as_ref().and_then(|c| c.peer_queue_usage(&s.peer).ok()).is_some_and(|(n, _)| n > 0);
        if (sending && !s.security.holds()) || self.qsy_pending() || self.modem != ModemState::Connected {
            return self.auto.traffic(now);
        }
        self.auto.operator_joined();
        self.auto_note(format!("disconnecting from {}: nothing more to send", s.peer));
        if let Err(e) = self.command_modem(ModemCmd::Disconnect) {
            tracing::warn!("could not end a quiet link: {e}");
        }
    }

    pub(super) fn auto_session_started(&mut self, s: &SessionInfo) {
        self.auto.linked(&s.peer, s.direction == SessionDirection::Outgoing, Instant::now());
    }

    pub(super) fn auto_session_ended(&mut self) {
        // A ping is a report only: it says nothing of what is queued.
        let Some(s) = self.session.as_ref().filter(|s| !s.ping) else { return };
        let peer = s.peer.clone();
        let queued = self.has_queued(&peer);
        if let Some(peer) = self.auto.unlinked(&peer, queued) {
            self.auto_gave_up(&peer);
        }
    }

    fn auto_gave_up(&mut self, peer: &str) {
        self.auto_note(format!("{peer} will not be called by itself any more: its messages are still queued"));
    }

    /// The modem's state changed.
    pub(super) fn auto_state(&mut self, state: ModemState) {
        match state {
            ModemState::Calling | ModemState::Negotiating | ModemState::Connected | ModemState::Draining => {}
            ModemState::Ready | ModemState::Listening => {
                if let Some(peer) = self.auto.call_over() {
                    self.auto_gave_up(&peer);
                }
            }
            // Armed for one run of the modem, as beacons are (RF-02).
            _ => {
                if self.auto.clear() {
                    self.auto_note("stations are no longer called by themselves: the modem stopped".into());
                }
            }
        }
    }
}
