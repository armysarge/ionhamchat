//! Relay (relay/1) as the window sees it: the marks on a message that went
//! through another station, and the messages carried for others.

use crate::crypto::sign;
use crate::signing::TrustedKeys;
use mc_storage::{MessageRow, RelayRow, RelayState};
use mch_protocol::relay::Sealed;
use mch_protocol::ObjectId;
use serde::Serialize;
use ts_rs::TS;

/// The settings key of a profile's relay settings.
pub fn settings_key(profile: &str) -> String {
    format!("relay.settings:{profile}")
}

/// The carried messages one list returns.
pub const LISTED: u32 = 200;
/// How long the record of a relayed message is kept once it is done.
pub const RECORD_DAYS: i64 = 90;
/// How long a relay keeps trying to say what became of a message.
pub const STATUS_DAYS: i64 = 14;

/// A message that goes, or came, through another station.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayMark {
    /// The station that passes it on, or did; `null` when the direct copy
    /// took its place.
    pub via: Option<String>,
    /// `verified`, `noKey` or `mismatch`: the writer's signature on a message
    /// received, the receiver's on our delivery notice; `null` is unsigned.
    pub signature: Option<String>,
    /// When its writer says it was written.
    pub written_utc: Option<String>,
    /// The relay's last answer or why it ended (`relay.detail.*`).
    pub detail: Option<String>,
}

impl RelayMark {
    pub fn of(r: &MessageRow) -> Option<RelayMark> {
        (r.relay_via.is_some() || r.relay_detail.is_some()).then(|| RelayMark {
            via: r.relay_via.clone(),
            signature: r.relay_signature.clone(),
            written_utc: r.relay_written_utc.clone(),
            detail: r.relay_detail.clone(),
        })
    }
}

/// A message this station carries, or carried, for others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RelayItem {
    /// 32 hex digits; unique together with `origin`.
    pub id: String,
    pub origin: String,
    pub destination: String,
    /// The station that handed it over, and the one it goes to next.
    pub from: String,
    pub next: String,
    /// `null` once it is handed over, refused or expired.
    pub text: Option<String>,
    /// The writer's signature: `verified`, `noKey`, `mismatch`; `null` when
    /// unsigned, or the text is gone.
    pub signature: Option<String>,
    /// `review`, `waiting`, `handed`, `delivered`, `refused` or `expired`.
    pub state: String,
    pub detail: Option<String>,
    pub written_utc: String,
    pub received_utc: String,
    pub expires_utc: String,
}

impl RelayItem {
    pub fn of(r: &RelayRow, trusted: &TrustedKeys) -> RelayItem {
        let sealed = r.sealed.as_deref().and_then(|b| Sealed::decode(b).ok());
        let signature = sealed.as_ref().and_then(|s| {
            let sig = s.signature.as_ref()?;
            let message = s.signed_message(&ObjectId(r.wire_id));
            Some(sign::check(trusted.get(&s.origin).as_ref(), &[&message], sig).as_str().to_string())
        });
        RelayItem {
            id: hex::encode(r.wire_id),
            origin: r.origin.clone(),
            destination: r.destination.clone(),
            from: r.prev.clone().unwrap_or_default(),
            next: r.next.clone().unwrap_or_default(),
            text: sealed.map(|s| s.text),
            signature,
            state: RelayState::as_str(r.state).into(),
            detail: r.detail.clone(),
            written_utc: r.written_utc.clone(),
            received_utc: r.created_utc.clone(),
            expires_utc: r.expires_utc.clone(),
        }
    }
}
