//! Pairing a heard broadcast signature (MCB/1 kind 4) with the `CALL: message`
//! it signs (signed messages, design 12 Dec 2026). The signature follows its
//! text, so it is matched to a text from the same callsign heard within the
//! last minute; the check uses the key held when the signature arrives.

use crate::crypto::sign::{self, SignatureCheck};
use crate::signing::TrustedKeys;
use mch_protocol::beacon::BroadcastSignature;
use mch_protocol::signed::broadcast_message;
use std::collections::VecDeque;
use tokio::time::{Duration, Instant};

/// How long after its text a signature may arrive (two MFSK frames and a
/// clear-channel wait fit well inside).
pub const WINDOW: Duration = Duration::from_secs(60);
/// Texts kept for pairing; older ones go first.
pub const RECENT_MAX: usize = 32;
/// Signatures already applied, so a repeat is ignored.
const APPLIED_MAX: usize = 64;

struct Recent {
    call: String,
    text: String,
    id: i64,
    at: Instant,
}

/// What a heard signature is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pairing {
    /// The text stored as this row, and what the signature shows for it.
    Text(i64, SignatureCheck),
    /// None of that station's recent texts: reported, and no text marked.
    Unmatched,
}

#[derive(Default)]
pub struct SignedBroadcasts {
    recent: VecDeque<Recent>,
    applied: VecDeque<sign::Signature>,
}

impl SignedBroadcasts {
    /// A general broadcast was heard and stored as row `id`.
    pub fn heard(&mut self, call: &str, text: &str, id: i64, now: Instant) {
        self.prune(now);
        if self.recent.len() == RECENT_MAX {
            self.recent.pop_front();
        }
        self.recent.push_back(Recent { call: call.to_string(), text: text.to_string(), id, at: now });
    }

    /// A signature heard at `now`: the row it belongs to and what it shows,
    /// or `None` when no text from that callsign is waiting (or it repeats).
    ///
    /// Only a signature that verifies is trusted to say which text it is for.
    /// One that verifies against none of a trusted station's texts marks
    /// none of them: junk naming a station would otherwise make its genuine
    /// message read "this may not be" it (audit 2 M5). With no key held,
    /// "signed, not imported" goes on the text the signature directly follows.
    pub fn signature(&mut self, s: &BroadcastSignature, now: Instant, keys: &TrustedKeys) -> Option<Pairing> {
        self.prune(now);
        if self.applied.contains(&s.signature) {
            return None;
        }
        if !self.recent.iter().any(|r| r.call == s.callsign) {
            return None;
        }
        let found = match keys.get(&s.callsign) {
            None => match self.recent.back() {
                Some(r) if r.call == s.callsign => Pairing::Text(r.id, SignatureCheck::NoKey),
                _ => Pairing::Unmatched,
            },
            Some(k) => self
                .recent
                .iter()
                .rev()
                .filter(|r| r.call == s.callsign)
                .find_map(|r| match sign::check(Some(&k), &[&broadcast_message(&r.call, &r.text)], &s.signature) {
                    v @ SignatureCheck::Verified { .. } => Some(Pairing::Text(r.id, v)),
                    _ => None,
                })
                .unwrap_or(Pairing::Unmatched),
        };
        if self.applied.len() == APPLIED_MAX {
            self.applied.pop_front();
        }
        self.applied.push_back(s.signature);
        // A text is signed once: a verified one leaves the list.
        if let Pairing::Text(id, SignatureCheck::Verified { .. }) = &found {
            let id = *id;
            self.recent.retain(|r| r.id != id);
        }
        Some(found)
    }

    fn prune(&mut self, now: Instant) {
        self.recent.retain(|r| now.saturating_duration_since(r.at) <= WINDOW);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{keys, sign};
    use crate::signing::TrustedKeys;
    use mch_protocol::beacon::BroadcastSignature;
    use mch_protocol::signed::broadcast_message;
    use std::path::Path;

    fn trust(root: &Path, call: &str, public: &[u8; 32]) {
        std::fs::create_dir_all(crate::app::encryption::trusted_dir(root)).unwrap();
        std::fs::write(crate::app::encryption::trusted_file(root, call), public).unwrap();
    }

    fn signed(private: &[u8; 32], call: &str, text: &str) -> BroadcastSignature {
        BroadcastSignature::new(call, sign::sign(private, &[&broadcast_message(call, text)])).unwrap()
    }

    struct World {
        dir: tempfile::TempDir,
        private: keys::PrivateKey,
        public: [u8; 32],
        t0: Instant,
    }

    fn world() -> World {
        let (private, public) = keys::generate();
        World { dir: tempfile::tempdir().unwrap(), private, public, t0: Instant::now() }
    }

    impl World {
        fn keys(&self) -> TrustedKeys {
            TrustedKeys::new(Some(self.dir.path()))
        }
        fn at(&self, s: u64) -> Instant {
            self.t0 + Duration::from_secs(s)
        }
    }

    #[test]
    fn verified_when_the_key_is_held_and_within_the_window() {
        let w = world();
        trust(w.dir.path(), "ZS6PEER", &w.public);
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "QRV 40m", 7, w.at(0));
        let got = p.signature(&signed(&w.private, "ZS6PEER", "QRV 40m"), w.at(59), &w.keys());
        assert_eq!(got, Some(Pairing::Text(7, SignatureCheck::Verified { fingerprint: keys::fingerprint(&w.public) })));
    }

    #[test]
    fn a_late_signature_matches_nothing() {
        let w = world();
        trust(w.dir.path(), "ZS6PEER", &w.public);
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "QRV 40m", 7, w.at(0));
        assert_eq!(p.signature(&signed(&w.private, "ZS6PEER", "QRV 40m"), w.at(61), &w.keys()), None);
    }

    #[test]
    fn no_key_marks_the_newest_text_from_that_call() {
        let w = world();
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "first", 1, w.at(0));
        p.heard("ZS6PEER", "second", 2, w.at(1));
        let got = p.signature(&signed(&w.private, "ZS6PEER", "first"), w.at(2), &w.keys());
        assert_eq!(got, Some(Pairing::Text(2, SignatureCheck::NoKey)));
    }

    /// Audit 2 M5: a signature that verifies against none of a trusted
    /// station's recent texts marks none of them: anyone on the frequency
    /// could send 64 junk bytes naming it, and make its genuine message read
    /// "this may not be" that station. It is reported, unpinned.
    #[test]
    fn a_signature_for_other_words_marks_no_text() {
        let w = world();
        trust(w.dir.path(), "ZS6PEER", &w.public);
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "QRV 40m", 3, w.at(0));
        let got = p.signature(&signed(&w.private, "ZS6PEER", "QRV 20m"), w.at(1), &w.keys());
        assert_eq!(got, Some(Pairing::Unmatched));
        // The real signature, after the junk, still verifies the text.
        let got = p.signature(&signed(&w.private, "ZS6PEER", "QRV 40m"), w.at(2), &w.keys());
        assert_eq!(got, Some(Pairing::Text(3, SignatureCheck::Verified { fingerprint: keys::fingerprint(&w.public) })));
    }

    #[test]
    fn junk_naming_a_trusted_station_marks_no_text() {
        let w = world();
        trust(w.dir.path(), "ZS6PEER", &w.public);
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "net at 18:00", 4, w.at(0));
        let junk = BroadcastSignature::new("ZS6PEER", [7u8; 64]).unwrap();
        assert_eq!(p.signature(&junk, w.at(1), &w.keys()), Some(Pairing::Unmatched));
    }

    /// With no key held, "signed, not imported" goes only on a text the
    /// signature directly follows: not on an older one, with another
    /// station's broadcast heard in between.
    #[test]
    fn no_key_only_on_the_text_just_before() {
        let w = world();
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "QRV", 1, w.at(0));
        p.heard("ZS6OTHER", "CQ", 2, w.at(1));
        let got = p.signature(&signed(&w.private, "ZS6PEER", "QRV"), w.at(2), &w.keys());
        assert_eq!(got, Some(Pairing::Unmatched));
    }

    #[test]
    fn a_signature_from_another_call_matches_nothing() {
        let w = world();
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "QRV 40m", 3, w.at(0));
        assert_eq!(p.signature(&signed(&w.private, "ZS6OTHER", "QRV 40m"), w.at(1), &w.keys()), None);
    }

    #[test]
    fn two_texts_then_one_signature_finds_its_own() {
        let w = world();
        trust(w.dir.path(), "ZS6PEER", &w.public);
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "T1", 1, w.at(0));
        p.heard("ZS6PEER", "T2", 2, w.at(1));
        let got = p.signature(&signed(&w.private, "ZS6PEER", "T1"), w.at(2), &w.keys());
        assert_eq!(got, Some(Pairing::Text(1, SignatureCheck::Verified { fingerprint: keys::fingerprint(&w.public) })));
    }

    #[test]
    fn a_repeated_signature_is_applied_once() {
        let w = world();
        trust(w.dir.path(), "ZS6PEER", &w.public);
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "QRV", 1, w.at(0));
        let s = signed(&w.private, "ZS6PEER", "QRV");
        assert!(p.signature(&s, w.at(1), &w.keys()).is_some());
        assert_eq!(p.signature(&s, w.at(2), &w.keys()), None);
    }

    #[test]
    fn key_removed_before_the_signature_shows_no_key() {
        let w = world();
        trust(w.dir.path(), "ZS6PEER", &w.public);
        let mut p = SignedBroadcasts::default();
        p.heard("ZS6PEER", "QRV", 1, w.at(0));
        std::fs::remove_file(crate::app::encryption::trusted_file(w.dir.path(), "ZS6PEER")).unwrap();
        let got = p.signature(&signed(&w.private, "ZS6PEER", "QRV"), w.at(1), &w.keys());
        assert_eq!(got, Some(Pairing::Text(1, SignatureCheck::NoKey)));
    }

    #[test]
    fn the_list_stays_small() {
        let w = world();
        let mut p = SignedBroadcasts::default();
        for i in 0..100 {
            p.heard("ZS6PEER", &format!("m{i}"), i, w.at(0));
        }
        assert!(p.recent.len() <= RECENT_MAX);
    }
}
