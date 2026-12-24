//! The chat extras (9 Dec 2026, docs/superpowers/specs/2026-12-09-chat-extras-design.md):
//! the values the window sees. The behaviour is in `service/extras.rs`.

use serde::Serialize;
use std::time::Duration;
use ts_rs::TS;

/// How long a ping waits: for the SNR answer once linked, and in all from the
/// call command. A ping calls on MFSK, 14 s a frame: over real Mercury modems
/// (24 Dec 2026) the report came after 112 to 118 s on a strong signal, and 230
/// to 276 s at −10 to −1 dB, of which up to 57 s after the link came up. The
/// whole also covers the two minutes a call may wait for a clear channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PingWindows {
    pub answer: Duration,
    pub whole: Duration,
}

impl Default for PingWindows {
    fn default() -> Self {
        PingWindows { answer: Duration::from_secs(120), whole: Duration::from_secs(420) }
    }
}

/// A signal-to-noise ratio in dB, as a plain number on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Decibels(pub f32);

// Built only from finite readings and validated reports.
impl Eq for Decibels {}

/// "I'm away" as the header shows it: on, and whether by itself (auto-away).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AwayView {
    pub on: bool,
    pub auto: bool,
}

/// The reactions to one message: ours and the peer's (at most one each).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Reactions {
    pub mine: Option<String>,
    pub theirs: Option<String>,
}

/// Settings keys (app settings, not per profile).
pub const AWAY_TEXT_SETTING: &str = "away.text";
pub const AWAY_MINUTES_SETTING: &str = "away.auto_minutes";
pub const DEFAULT_AWAY_TEXT: &str = "Away from the radio. Leave a message and I'll reply when I'm back.";
/// Auto-away after at most four hours without input; 0 is off.
pub const MAX_AUTO_MINUTES: u32 = 240;
/// Below this SNR (how we hear the peer), "is typing" is not sent: the link is weak.
pub const WEAK_SNR_DB: f32 = 0.0;
