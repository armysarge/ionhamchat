//! Relay in a session (relay/1): what this station takes from the linked
//! station to pass on, and what it hands over to it.
//!
//! Everything is read from and written to the station's store, so a message
//! survives a dropped link or a restart. One relay frame at a time waits for
//! its answer: a slow link carries at most one message nobody has confirmed.

use super::{proto_err, LinkState, Session, SessionEnd, SessionEvent};
use crate::crypto::sign::{self, SignatureCheck};
use crate::signing::TrustedKeys;
use mc_storage::{OutState, RelayRole, RelayRow, RelayState};
use mch_protocol::relay::{self, AnswerCode, Answered, Sealed, Status, StatusCode};
use mch_protocol::{Frame, FrameType, ObjectId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncWrite;
use ts_rs::TS;

/// The most messages a relay holds for others.
pub const MAX_HELD: u32 = 50;
/// ...and of those, the most that one station wrote.
pub const MAX_PER_ORIGIN: u32 = 10;

/// Whose messages this station takes to pass on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum RelayWho {
    #[default]
    Favourites,
    /// Stations whose link signature checks against the key held for them.
    Trusted,
    Anyone,
}

/// The operator's relay settings. Off until they turn it on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayPolicy {
    pub on: bool,
    pub who: RelayWho,
    /// Each message waits for the operator's yes before it is passed on.
    pub ask: bool,
    pub max_held: u32,
}

impl Default for RelayPolicy {
    fn default() -> Self {
        RelayPolicy { on: false, who: RelayWho::Favourites, ask: true, max_held: MAX_HELD }
    }
}

/// The policy as the app last set it, shared with a running session so that
/// a change applies at once, and the keys signatures are checked against.
#[derive(Debug, Clone, Default)]
pub struct RelaySource {
    policy: Arc<Mutex<RelayPolicy>>,
    pub trusted: TrustedKeys,
}

impl RelaySource {
    pub fn new(policy: RelayPolicy, trusted: TrustedKeys) -> Self {
        RelaySource { policy: Arc::new(Mutex::new(policy)), trusted }
    }
    pub fn policy(&self) -> RelayPolicy {
        self.policy.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    pub fn set_policy(&self, p: RelayPolicy) {
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = p;
    }
}

/// What a session tells the app about relayed messages.
#[derive(Debug, Clone, PartialEq)]
pub enum RelayEvent {
    /// A message from `origin` came through the linked station.
    Received { origin: String, id: ObjectId },
    /// Our own message to `peer` moved on.
    Message { peer: String, id: ObjectId },
    /// The list of messages carried for others changed.
    Carried,
    /// A relay frame waits for its answer (true), or has it.
    Awaiting(bool),
}

#[derive(Default)]
pub(super) struct RelaySide {
    /// The peer's HELLO said it passes messages on.
    pub(super) peer_relays: bool,
    /// The peer's link signature checked against the key held for it.
    pub(super) peer_verified: bool,
    /// Something may have to go: look in the store at the next flush.
    pub(super) check: bool,
    /// The link is being disconnected: nothing more is started.
    pub(super) stopped: bool,
    /// The frame that waits for its answer.
    out: Option<(String, ObjectId, Answered)>,
    /// Tried on this link: not again until the next one.
    tried: HashSet<(String, [u8; 16], bool)>,
}

/// Now plus `minutes`, in the store's form.
pub fn utc_in(minutes: i64) -> String {
    utc_text(chrono::Utc::now() + chrono::Duration::minutes(minutes))
}

fn utc_text(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// A time off the air (Unix seconds), in the store's form.
pub fn utc_of(unix: u32) -> String {
    chrono::DateTime::from_timestamp(unix.into(), 0).map(utc_text).unwrap_or_default()
}

/// Whole minutes until `expires`, rounded up; 0 when it has passed.
fn minutes_until(expires: &str) -> u16 {
    let Ok(t) = chrono::DateTime::parse_from_rfc3339(expires) else { return 0 };
    let s = (t.to_utc() - chrono::Utc::now()).num_seconds();
    if s <= 0 {
        0
    } else {
        ((s + 59) / 60).min(relay::MAX_LIFETIME.into()) as u16
    }
}

fn storage(e: mc_storage::StorageError) -> SessionEnd {
    SessionEnd::Protocol(format!("storage failed, no answer: {e}"))
}

fn digest(sealed: &[u8]) -> [u8; 32] {
    Sha256::digest(sealed).into()
}

/// The status `by` gives now on message `id` from `origin`, signed if it has a key.
fn make_status(
    code: StatusCode,
    by: &str,
    id: &ObjectId,
    origin: &str,
    key: Option<&crate::crypto::keys::PrivateKey>,
) -> Vec<u8> {
    let at = chrono::Utc::now().timestamp().clamp(0, u32::MAX.into()) as u32;
    let mut s = Status { code, at, by: by.into(), signature: None };
    s.signature = key.map(|k| sign::sign(k, &[&s.signed_message(id, origin)]));
    s.encode().unwrap_or_default()
}

/// Why a message cannot be sent through a relay as asked.
#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("{0}")]
    Invalid(#[from] mch_protocol::ProtocolError),
    #[error("storage: {0}")]
    Storage(#[from] mc_storage::StorageError),
}

/// Our own message for `peer`, to go through `via` within `hours`: sealed,
/// signed if there is a key, and stored to wait for a link with either.
pub fn send_via(
    store: &mut mc_storage::Store,
    local: &str,
    key: Option<&crate::crypto::keys::PrivateKey>,
    peer: &str,
    via: &str,
    text: &str,
    hours: u16,
) -> Result<ObjectId, RelayError> {
    let id = ObjectId::random();
    let written = chrono::Utc::now().timestamp().clamp(0, u32::MAX.into()) as u32;
    let mut sealed = Sealed {
        written,
        lifetime: hours.saturating_mul(60),
        origin: local.to_ascii_uppercase(),
        relays: vec![via.to_ascii_uppercase()],
        destination: peer.to_ascii_uppercase(),
        text: text.into(),
        signature: None,
    };
    sealed.signature = key.map(|k| sign::sign(k, &[&sealed.signed_message(&id)]));
    let bytes = sealed.encode()?;
    store.relay_send(
        &RelayRow {
            digest: digest(&bytes),
            sealed: Some(bytes),
            origin: sealed.origin,
            wire_id: id.0,
            role: RelayRole::Origin,
            destination: sealed.destination,
            prev: None,
            next: sealed.relays.pop(),
            state: RelayState::Waiting,
            detail: None,
            written_utc: utc_of(written),
            created_utc: mc_storage::now_utc(),
            expires_utc: utc_in(sealed.lifetime.into()),
            status: None,
            status_due: false,
        },
        text,
    )?;
    Ok(id)
}

/// The relay's operator will not pass this one on: its text goes, and the
/// station it came from is told on the next link. False if it is not waiting.
pub fn refuse(
    store: &mut mc_storage::Store,
    local: &str,
    key: Option<&crate::crypto::keys::PrivateKey>,
    origin: &str,
    id: &ObjectId,
) -> Result<bool, mc_storage::StorageError> {
    if !is_held(store, origin, id)? {
        return Ok(false);
    }
    let status = make_status(StatusCode::Refused, &local.to_ascii_uppercase(), id, origin, key);
    store.relay_set_status(origin, &id.0, &status, true)?;
    store.relay_set_state(origin, &id.0, RelayState::Refused, Some("operator"))?;
    Ok(true)
}

/// The relay's operator lets this one go on. False if it is not waiting.
pub fn approve(store: &mut mc_storage::Store, origin: &str, id: &ObjectId) -> Result<bool, mc_storage::StorageError> {
    let held = is_held(store, origin, id)?;
    if held {
        store.relay_set_state(origin, &id.0, RelayState::Waiting, None)?;
    }
    Ok(held)
}

fn is_held(store: &mc_storage::Store, origin: &str, id: &ObjectId) -> Result<bool, mc_storage::StorageError> {
    Ok(store
        .relay_item(origin, &id.0)?
        .is_some_and(|r| r.role == RelayRole::Relay && matches!(r.state, RelayState::Review | RelayState::Waiting)))
}

impl Session<'_> {
    fn relay_emit(&self, e: RelayEvent) {
        self.emit(SessionEvent::Relay(e));
    }

    /// The link is negotiated: what waited for a relay to this very station
    /// goes to it directly.
    pub(super) fn relay_started(&mut self) {
        if self.ping {
            return;
        }
        self.relay.check = true;
        let peer = self.cfg.peer_call.clone();
        if let Err(e) = self.store.relay_go_direct(&peer) {
            tracing::warn!("could not send relayed messages directly: {e}");
        }
    }

    /// Start the next status or message for the linked station, if none waits.
    pub(super) async fn flush_relay<S: AsyncWrite + Unpin>(&mut self, data: &mut S) -> Result<(), SessionEnd> {
        if !self.relay.check
            || self.relay.stopped
            || self.relay.out.is_some()
            || self.ping
            || !self.negotiated(FrameType::RelayMessage)
            || self.halted.load(Ordering::SeqCst)
        {
            return Ok(());
        }
        self.relay.check = false;
        let Some((origin, what, frame)) = self.next_relay() else { return Ok(()) };
        self.relay.tried.insert((origin.clone(), frame.id.0, what == Answered::Status));
        self.write_frame(data, &frame).await?;
        self.relay.out = Some((origin, frame.id, what));
        self.relay_emit(RelayEvent::Awaiting(true));
        Ok(())
    }

    fn next_relay(&mut self) -> Option<(String, Answered, Frame)> {
        let peer = self.cfg.peer_call.clone();
        for row in self.store.relay_statuses_for(&peer).unwrap_or_default() {
            if self.relay.tried.contains(&(row.origin.clone(), row.wire_id, true)) {
                continue;
            }
            if let Some(status) = row.status {
                let f = Frame::new(FrameType::RelayStatus, ObjectId(row.wire_id), status);
                return Some((row.origin, Answered::Status, f));
            }
        }
        let relaying = self.cfg.relay.policy().on;
        for row in self.store.relay_waiting_for(&peer, &mc_storage::now_utc()).unwrap_or_default() {
            let key = (row.origin.clone(), row.wire_id, false);
            if self.relay.tried.contains(&key) {
                continue;
            }
            // The next station relays it too, unless it is for that station.
            let refused = if row.destination != peer && !self.relay.peer_relays {
                Some(AnswerCode::NotRelaying.as_str())
            } else if row.role == RelayRole::Origin && !matches!(self.link, LinkState::Plain | LinkState::ReleasedClear)
            {
                // The relay reads it: it would not be private, whatever this link is.
                Some("encrypted")
            } else {
                None
            };
            if let Some(why) = refused {
                self.relay.tried.insert(key);
                self.relay_kept(&row, why);
                continue;
            }
            if row.role == RelayRole::Relay && !relaying {
                continue;
            }
            let Some(sealed) = &row.sealed else { continue };
            match relay::message_frame(ObjectId(row.wire_id), minutes_until(&row.expires_utc).max(1), sealed) {
                Ok(f) => return Some((row.origin, Answered::Message, f)),
                Err(e) => tracing::warn!("a relayed message cannot be sent: {e}"),
            }
        }
        None
    }

    /// Not taken this time: it stays here, with the reason.
    fn relay_kept(&mut self, row: &RelayRow, why: &str) {
        let _ = self.store.relay_set_state(&row.origin, &row.wire_id, RelayState::Waiting, Some(why));
        self.relay_moved(row, OutState::RelayWaiting, Some(why), None);
    }

    /// Say that `row` moved on: our own message in its conversation, or the
    /// list of what is carried.
    fn relay_moved(&mut self, row: &RelayRow, st: OutState, detail: Option<&str>, signature: Option<&str>) {
        match row.role {
            RelayRole::Origin => {
                let _ = self.store.relay_mark_message(&row.destination, &row.wire_id, st, detail, signature);
                self.relay_emit(RelayEvent::Message { peer: row.destination.clone(), id: ObjectId(row.wire_id) });
            }
            RelayRole::Relay => self.relay_emit(RelayEvent::Carried),
            RelayRole::Destination => {}
        }
    }

    pub(super) fn on_relay_message(&mut self, f: &Frame) -> Result<(), SessionEnd> {
        let (minutes, bytes) = relay::parse_message(f).map_err(proto_err)?;
        let sealed = Sealed::decode(bytes).map_err(proto_err)?;
        let code = self.take_relay_message(f.id, minutes, bytes, &sealed)?;
        self.q_proto.push_back(relay::answer_frame(f.id, Answered::Message, code));
        Ok(())
    }

    /// Store it, or say why not. What is accepted is in the store before the answer goes.
    fn take_relay_message(
        &mut self,
        id: ObjectId,
        minutes: u16,
        bytes: &[u8],
        sealed: &Sealed,
    ) -> Result<AnswerCode, SessionEnd> {
        let peer = self.cfg.peer_call.clone();
        let local = self.cfg.local_call.to_ascii_uppercase();
        let next = match sealed.neighbours(&local) {
            Some((Some(prev), next)) if prev.eq_ignore_ascii_case(&peer) => next.map(str::to_string),
            _ => return Ok(AnswerCode::BadRoute),
        };
        let digest = digest(bytes);
        if let Some(had) = self.store.relay_item(&sealed.origin, &id.0).map_err(storage)? {
            // The answer was lost last time: say it again. Another text under
            // the same id is not a repeat.
            return Ok(if had.digest != digest || had.prev.as_deref() != Some(peer.as_str()) {
                AnswerCode::BadRoute
            } else if had.state == RelayState::Expired {
                AnswerCode::Expired
            } else if had.state == RelayState::Review {
                AnswerCode::AcceptedForReview
            } else {
                AnswerCode::Accepted
            });
        }
        let minutes = minutes.min(sealed.lifetime);
        if minutes == 0 {
            return Ok(AnswerCode::Expired);
        }
        let mut row = RelayRow {
            origin: sealed.origin.clone(),
            wire_id: id.0,
            role: RelayRole::Destination,
            destination: sealed.destination.clone(),
            prev: Some(peer),
            next,
            sealed: None,
            digest,
            state: RelayState::Delivered,
            detail: None,
            written_utc: utc_of(sealed.written),
            created_utc: mc_storage::now_utc(),
            expires_utc: utc_in(minutes.into()),
            status: None,
            status_due: false,
        };
        if row.next.is_none() {
            let signature = sealed.signature.as_ref().map(|s| {
                let key = self.cfg.relay.trusted.get(&sealed.origin);
                sign::check(key.as_ref(), &[&sealed.signed_message(&id)], s)
            });
            let key = self.cfg.signing.key.as_ref();
            row.status = Some(make_status(StatusCode::Delivered, &local, &id, &sealed.origin, key));
            row.status_due = true;
            let signature = signature.as_ref().map(SignatureCheck::as_str);
            self.store.relay_deliver(&row, &sealed.text, signature).map_err(storage)?;
            self.relay.check = true;
            self.relay_emit(RelayEvent::Received { origin: row.origin, id });
            return Ok(AnswerCode::Accepted);
        }
        let policy = self.cfg.relay.policy();
        if !policy.on {
            return Ok(AnswerCode::NotRelaying);
        }
        let allowed = match policy.who {
            RelayWho::Anyone => true,
            RelayWho::Trusted => self.relay.peer_verified,
            RelayWho::Favourites => self.store.is_favourite(&self.cfg.peer_call).map_err(storage)?,
        };
        if !allowed {
            return Ok(AnswerCode::SenderNotAllowed);
        }
        let (held, from_origin) = self.store.relay_held(&sealed.origin).map_err(storage)?;
        if held >= policy.max_held.min(MAX_HELD) || from_origin >= MAX_PER_ORIGIN {
            return Ok(AnswerCode::Full);
        }
        row.role = RelayRole::Relay;
        row.sealed = Some(bytes.to_vec());
        row.state = if policy.ask { RelayState::Review } else { RelayState::Waiting };
        self.store.relay_carry(&row).map_err(storage)?;
        self.relay_emit(RelayEvent::Carried);
        Ok(if policy.ask { AnswerCode::AcceptedForReview } else { AnswerCode::Accepted })
    }

    pub(super) fn on_relay_answer(&mut self, f: &Frame) -> Result<(), SessionEnd> {
        let (what, code) = relay::parse_answer(f).map_err(proto_err)?;
        let Some((origin, id, _)) = self.relay.out.take_if(|(_, id, w)| *id == f.id && *w == what) else {
            let _ = self.store.log_event("protocol", &format!("unexpected RELAY_ANSWER {}", f.id));
            return Ok(());
        };
        self.relay.check = true;
        if what == Answered::Status {
            let _ = self.store.relay_status_sent(&origin, &id.0, &self.cfg.peer_call);
        } else if let Some(row) = self.store.relay_item(&origin, &id.0).map_err(storage)? {
            self.relay_answered(&row, code)?;
        }
        self.relay_emit(RelayEvent::Awaiting(false));
        Ok(())
    }

    fn relay_answered(&mut self, row: &RelayRow, code: AnswerCode) -> Result<(), SessionEnd> {
        if matches!(row.state, RelayState::Delivered | RelayState::Refused) {
            return Ok(()); // its status came first
        }
        let why = Some(code.as_str());
        let (state, message) = match code {
            AnswerCode::Accepted | AnswerCode::AcceptedForReview => (RelayState::Handed, OutState::WithRelay),
            AnswerCode::NotRelaying | AnswerCode::Full => {
                self.relay_kept(row, code.as_str());
                return Ok(());
            }
            AnswerCode::SenderNotAllowed | AnswerCode::BadRoute => (RelayState::Refused, OutState::Failed),
            AnswerCode::Expired => (RelayState::Expired, OutState::Failed),
        };
        self.store.relay_set_state(&row.origin, &row.wire_id, state, why).map_err(storage)?;
        if state == RelayState::Refused && row.role == RelayRole::Relay {
            let id = ObjectId(row.wire_id);
            let by = self.cfg.local_call.to_ascii_uppercase();
            let status = make_status(StatusCode::Refused, &by, &id, &row.origin, self.cfg.signing.key.as_ref());
            self.store.relay_set_status(&row.origin, &row.wire_id, &status, true).map_err(storage)?;
        }
        self.relay_moved(row, message, why, None);
        Ok(())
    }

    /// Always answered, also when it is not about anything here: the station
    /// that sent it need not try again.
    pub(super) fn on_relay_status(&mut self, f: &Frame) -> Result<(), SessionEnd> {
        let status = Status::decode(&f.payload).map_err(proto_err)?;
        let peer = self.cfg.peer_call.clone();
        match self.store.relay_status_target(&f.id.0, &peer).map_err(storage)? {
            Some(row) => self.take_relay_status(&row, &status, &f.payload)?,
            None => {
                let _ = self.store.log_event("protocol", &format!("status for unknown relayed message {}", f.id));
            }
        }
        self.q_proto.push_back(relay::answer_frame(f.id, Answered::Status, AnswerCode::Accepted));
        Ok(())
    }

    fn take_relay_status(&mut self, row: &RelayRow, s: &Status, bytes: &[u8]) -> Result<(), SessionEnd> {
        let open = matches!(row.state, RelayState::Waiting | RelayState::Handed);
        let (state, message) = match s.code {
            StatusCode::Delivered if row.state != RelayState::Delivered => (RelayState::Delivered, OutState::Delivered),
            StatusCode::Refused if open => (RelayState::Refused, OutState::Failed),
            _ => return Ok(()),
        };
        // Only the station it is for can say it has it.
        if s.code == StatusCode::Delivered && s.by != row.destination {
            let _ = self.store.log_event("relay", &format!("ignored a delivery notice by {}", s.by));
            return Ok(());
        }
        let id = ObjectId(row.wire_id);
        if row.role == RelayRole::Relay {
            self.store.relay_set_status(&row.origin, &row.wire_id, bytes, true).map_err(storage)?;
            self.store.relay_set_state(&row.origin, &row.wire_id, state, None).map_err(storage)?;
            self.relay_moved(row, message, None, None);
            return Ok(());
        }
        let check = s.signature.as_ref().map(|sig| {
            let key = self.cfg.relay.trusted.get(&s.by);
            sign::check(key.as_ref(), &[&s.signed_message(&id, &row.origin)], sig)
        });
        if check == Some(SignatureCheck::Mismatch) {
            // Not that station's: the message stays where it was.
            let now = if row.state == RelayState::Handed { OutState::WithRelay } else { OutState::RelayWaiting };
            if open {
                self.relay_moved(row, now, Some("badReceipt"), Some("mismatch"));
            }
            return Ok(());
        }
        self.store.relay_set_state(&row.origin, &row.wire_id, state, None).map_err(storage)?;
        let detail = (s.code == StatusCode::Refused).then_some("refused");
        self.relay_moved(row, message, detail, check.as_ref().map(SignatureCheck::as_str));
        Ok(())
    }
}
