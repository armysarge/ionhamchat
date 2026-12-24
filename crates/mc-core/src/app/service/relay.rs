//! The actor's side of relay (relay/1): writing a message to go through
//! another station, the messages carried for others, and what runs out. The
//! session does the sending; nothing here places a call.

use super::{conflict, parse_peer, storage, App};
use crate::app::chat;
use crate::app::contract::{AppError, CommandOk};
use crate::app::events::AppEvent;
use crate::app::modem::ModemCmd;
use crate::app::relay::{settings_key, RelayItem, LISTED, RECORD_DAYS, STATUS_DAYS};
use crate::crypto::keys::PrivateKey;
use crate::session::relay::{self, RelayError, RelayEvent, RelayPolicy, RelaySource, MAX_HELD};
use crate::signing::TrustedKeys;
use mc_storage::{OutState, RelayState};
use mch_protocol::relay::{MAX_LIFETIME, MAX_TEXT};
use mch_protocol::ObjectId;
use std::time::Duration;
use tokio::time::Instant;

/// How often what has run out is looked for.
const EXPIRE_EVERY: Duration = Duration::from_secs(60);

fn refused(reason: &'static str, message: &str) -> AppError {
    AppError::Refused { reason, message: message.into() }
}

fn invalid(field: &str, message: impl Into<String>) -> AppError {
    AppError::Validation { errors: chat::field(field, message) }
}

fn message_id(id: &str) -> Result<ObjectId, AppError> {
    ObjectId::from_hex(id).ok_or_else(|| invalid("id", "not a message id"))
}

impl App {
    fn trusted_keys(&self) -> TrustedKeys {
        TrustedKeys::new(self.modem_opts.stations_root.as_deref())
    }

    fn relay_policy(&self, profile: &str) -> RelayPolicy {
        let stored = self.store.setting(&settings_key(profile)).ok().flatten();
        stored.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    /// A profile's relay settings, for its modem task.
    pub(super) fn relay_source(&self, profile: Option<&str>) -> RelaySource {
        RelaySource::new(profile.map(|p| self.relay_policy(p)).unwrap_or_default(), self.trusted_keys())
    }

    fn relay_profile(&self) -> Result<crate::profile::StationProfile, AppError> {
        self.active_profile().ok_or_else(|| conflict("no station is selected".into()))
    }

    pub(super) fn relay_settings(&self) -> Result<CommandOk, AppError> {
        Ok(CommandOk::RelaySettings { settings: self.relay_policy(&self.relay_profile()?.id) })
    }

    pub(super) fn set_relay_settings(&mut self, settings: RelayPolicy) -> Result<CommandOk, AppError> {
        if !(1..=MAX_HELD).contains(&settings.max_held) {
            return Err(invalid("maxHeld", format!("1 to {MAX_HELD} messages")));
        }
        let profile = self.relay_profile()?.id;
        let json = serde_json::to_string(&settings).map_err(|e| AppError::Internal { message: e.to_string() })?;
        self.store.set_setting(&settings_key(&profile), &json).map_err(storage)?;
        self.modem_opts.relay.set_policy(settings.clone());
        self.relay_kick();
        Ok(CommandOk::RelaySettings { settings })
    }

    /// This station's key, while "Sign my messages" is on.
    fn relay_key(&self, peer: &str) -> Option<PrivateKey> {
        self.modem_opts.signing.as_ref().and_then(|s| s.for_peer(peer).0.key)
    }

    /// A session that is up looks again at what waits.
    fn relay_kick(&self) {
        if let (Some(t), true) = (&self.task, self.session.is_some()) {
            t.send(ModemCmd::RelayCheck);
        }
    }

    pub(super) fn send_via_relay(
        &mut self,
        peer: &str,
        text: &str,
        via: &str,
        hours: u16,
    ) -> Result<CommandOk, AppError> {
        let peer = parse_peer(peer)?;
        let via = parse_peer(via).map_err(|_| invalid("via", "not a callsign"))?;
        let profile = self.relay_profile()?;
        let local = profile.callsign.to_ascii_uppercase();
        if text.trim().is_empty() {
            return Err(invalid("text", "the message is empty"));
        }
        if text.len() > MAX_TEXT {
            return Err(invalid("text", format!("a relayed message can be at most {MAX_TEXT} bytes")));
        }
        if via == peer || via == local {
            return Err(invalid("via", "the relay is a third station"));
        }
        if peer == local {
            return Err(invalid("peer", "that is this station"));
        }
        if !(1..=MAX_LIFETIME / 60).contains(&hours) {
            return Err(invalid("hours", format!("1 to {} hours", MAX_LIFETIME / 60)));
        }
        // The relay reads it, so it would not be private.
        if profile.modem.capabilities().encryption && self.encryption_on(&profile.id) {
            return Err(refused("relay.refused.encrypted", "a relayed message cannot be encrypted"));
        }
        if self.session.as_ref().is_some_and(|s| s.peer.eq_ignore_ascii_case(&peer)) {
            return Err(refused("relay.refused.linked", "you are linked with that station: send it directly"));
        }
        let key = self.relay_key(&peer);
        let store = self.chat_store()?;
        let (n, _) = store.peer_queue_usage(&peer).map_err(storage)?;
        if n >= chat::QUEUE_MESSAGES {
            return Err(invalid("text", format!("the queue for {peer} is full")));
        }
        let id = relay::send_via(store, &local, key.as_ref(), &peer, &via, text, hours).map_err(|e| match e {
            RelayError::Invalid(e) => invalid("text", e.to_string()),
            RelayError::Storage(e) => storage(e),
        })?;
        let msg = self.changed(&peer, &id.0)?;
        self.relay_kick();
        Ok(CommandOk::Message(msg))
    }

    /// Take back a message no relay has yet.
    pub(super) fn cancel_relay(&mut self, peer: &str, id: &str) -> Result<CommandOk, AppError> {
        let (peer, oid) = (parse_peer(peer)?, message_id(id)?);
        let local = self.relay_profile()?.callsign.to_ascii_uppercase();
        let store = self.chat_store()?;
        let row = store.relay_item(&local, &oid.0).map_err(storage)?;
        if !row.is_some_and(|r| r.destination == peer && r.state == RelayState::Waiting) {
            return Err(refused("relay.refused.gone", "it is no longer waiting for the relay"));
        }
        store.relay_set_state(&local, &oid.0, RelayState::Cancelled, None).map_err(storage)?;
        store.relay_mark_message(&peer, &oid.0, OutState::Failed, Some("cancelled"), None).map_err(storage)?;
        Ok(CommandOk::Message(self.changed(&peer, &oid.0)?))
    }

    pub(super) fn relay_items(&mut self) -> Result<CommandOk, AppError> {
        let trusted = self.trusted_keys();
        let rows = self.chat_store()?.relay_carried(LISTED).map_err(storage)?;
        Ok(CommandOk::RelayItems { items: rows.iter().map(|r| RelayItem::of(r, &trusted)).collect() })
    }

    /// The operator's yes or no to a message held for others.
    pub(super) fn decide_relay(&mut self, origin: &str, id: &str, pass: bool) -> Result<CommandOk, AppError> {
        let oid = message_id(id)?;
        let local = self.relay_profile()?.callsign;
        let key = self.relay_key(origin);
        let store = self.chat_store()?;
        let done = if pass {
            relay::approve(store, origin, &oid)
        } else {
            relay::refuse(store, &local, key.as_ref(), origin, &oid)
        }
        .map_err(storage)?;
        if !done {
            return Err(refused("relay.refused.gone", "it is no longer waiting here"));
        }
        self.emit(AppEvent::RelayChanged);
        self.relay_kick();
        Ok(CommandOk::Done)
    }

    pub(super) fn on_relay(&mut self, ev: RelayEvent) {
        match ev {
            RelayEvent::Received { origin: peer, id } | RelayEvent::Message { peer, id } => {
                if let Err(e) = self.changed(&peer, &id.0) {
                    tracing::warn!("could not show a relayed message: {e}");
                }
            }
            RelayEvent::Carried => self.emit(AppEvent::RelayChanged),
            RelayEvent::Awaiting(_) => {}
        }
    }

    /// End what has run out, and forget records past their keeping.
    pub(super) fn relay_due(&mut self) {
        self.relay_next = Instant::now() + EXPIRE_EVERY;
        let Some(store) = self.chat.as_mut() else { return };
        let ended = store.relay_expire(&mc_storage::now_utc()).and_then(|ended| {
            let days = |n: i64| relay::utc_in(-n * 24 * 60);
            store.relay_tidy(&days(STATUS_DAYS), &days(RECORD_DAYS)).map(|()| ended)
        });
        match ended {
            Ok((ours, any)) => {
                for (peer, id) in ours {
                    let _ = self.changed(&peer, &id);
                }
                if any {
                    self.emit(AppEvent::RelayChanged);
                }
            }
            Err(e) => tracing::warn!("could not look for relayed messages that ran out: {e}"),
        }
    }
}
