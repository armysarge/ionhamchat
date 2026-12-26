//! Where a link's signing key and the other station's trusted key come from
//! (signed messages, design 12 Dec 2026). Both are read at each link start,
//! so a change of key or of the trusted list needs no restart.

use crate::app::encryption;
use crate::crypto::keys;
use crate::crypto::link::SealKeys;
use crate::session::LinkSigning;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A station profile's signing: its key in the data folder, the trusted list
/// shared by all profiles, and the "Sign my messages" switch (shared with the
/// app, so a change applies from the next link).
#[derive(Clone, Debug)]
pub struct SigningSource {
    /// The data folder that holds the profiles and `trusted/`.
    pub stations: PathBuf,
    pub profile_id: String,
    pub on: Arc<AtomicBool>,
}

impl SigningSource {
    /// What a link with `peer` signs with and checks against, and a warning
    /// for the activity log when signing is on but there is no usable key.
    pub fn for_peer(&self, peer: &str) -> (LinkSigning, Option<String>) {
        let peer_key = TrustedKeys::new(Some(&self.stations)).get(peer);
        if !self.on.load(Ordering::SeqCst) {
            return (LinkSigning { key: None, peer_key }, None);
        }
        let file = encryption::private_key_file(&self.stations, &self.profile_id);
        match encryption::read_private_key_file(&file) {
            Ok(Some(key)) => (LinkSigning { key: Some(key), peer_key }, None),
            Ok(None) => (
                LinkSigning { key: None, peer_key },
                Some("link not signed: the station key file is not a key (32 bytes)".into()),
            ),
            Err(e) => (LinkSigning { key: None, peer_key }, Some(format!("link not signed: no station key ({e})"))),
        }
    }
}

impl SigningSource {
    /// What the app encrypts a link with `peer` with: both keys, or `None`
    /// when either is missing. The same keys as signing, whatever its switch.
    pub fn seal_keys(&self, peer: &str) -> Option<SealKeys> {
        let peer = TrustedKeys::new(Some(&self.stations)).get(peer)?;
        let file = encryption::private_key_file(&self.stations, &self.profile_id);
        let own = encryption::read_private_key_file(&file).ok().flatten()?;
        Some(SealKeys { own, peer })
    }
}

/// The trusted stations' public keys, read afresh at each look-up.
#[derive(Clone, Debug, Default)]
pub struct TrustedKeys {
    dir: Option<PathBuf>,
}

impl TrustedKeys {
    /// `stations` is the data folder; `None` holds no keys.
    pub fn new(stations: Option<&Path>) -> Self {
        TrustedKeys { dir: stations.map(Path::to_path_buf) }
    }

    /// The key held for `call` (any case; the SSID must match exactly).
    pub fn get(&self, call: &str) -> Option<[u8; 32]> {
        let dir = self.dir.as_ref()?;
        let name = keys::file_callsign(call).ok()?;
        encryption::read_key_file(&encryption::trusted_file(dir, &name)).ok().flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(root: &Path, on: bool) -> SigningSource {
        SigningSource { stations: root.to_path_buf(), profile_id: "p1".into(), on: Arc::new(AtomicBool::new(on)) }
    }

    fn trust(root: &Path, call: &str, public: &[u8; 32]) {
        std::fs::create_dir_all(encryption::trusted_dir(root)).unwrap();
        std::fs::write(encryption::trusted_file(root, call), public).unwrap();
    }

    #[test]
    fn callsign_case_matches_but_ssid_is_exact() {
        let dir = tempfile::tempdir().unwrap();
        let (_, public) = keys::generate();
        trust(dir.path(), "ZS6ABC", &public);
        let s = source(dir.path(), false);
        assert_eq!(s.for_peer("zs6abc").0.peer_key, Some(public));
        assert_eq!(s.for_peer("ZS6ABC-7").0.peer_key, None);
        trust(dir.path(), "ZS6ABC-7", &public);
        assert_eq!(s.for_peer("zs6abc-7").0.peer_key, Some(public));
    }

    #[test]
    fn the_key_is_read_only_when_signing_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let (private, _) = keys::generate();
        encryption::write_private_key(&encryption::private_key_file(dir.path(), "p1"), &private).unwrap();
        let s = source(dir.path(), false);
        let (off, warning) = s.for_peer("ZS6ABC");
        assert!(off.key.is_none() && warning.is_none());
        s.on.store(true, Ordering::SeqCst);
        let (on, warning) = s.for_peer("ZS6ABC");
        assert_eq!(on.key.as_deref(), Some(&*private));
        assert!(warning.is_none());
    }

    #[test]
    fn unreadable_key_signs_nothing_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let s = source(dir.path(), true);
        let (none, warning) = s.for_peer("ZS6ABC");
        assert!(none.key.is_none());
        assert!(warning.unwrap().contains("not signed"));
        let file = encryption::private_key_file(dir.path(), "p1");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, [7u8; 31]).unwrap();
        let (short, warning) = s.for_peer("ZS6ABC");
        assert!(short.key.is_none());
        assert!(warning.unwrap().contains("not signed"));
    }

    #[test]
    fn trusted_keys_are_read_afresh() {
        let dir = tempfile::tempdir().unwrap();
        let keys_held = TrustedKeys::new(Some(dir.path()));
        assert_eq!(keys_held.get("ZS6ABC"), None);
        let (_, public) = keys::generate();
        trust(dir.path(), "ZS6ABC", &public);
        assert_eq!(keys_held.get("zs6abc"), Some(public));
        std::fs::remove_file(encryption::trusted_file(dir.path(), "ZS6ABC")).unwrap();
        assert_eq!(keys_held.get("ZS6ABC"), None);
        assert_eq!(TrustedKeys::new(None).get("ZS6ABC"), None);
        assert_eq!(keys_held.get("ZS6/ABC"), None, "no file is named after a callsign with /");
    }
}
