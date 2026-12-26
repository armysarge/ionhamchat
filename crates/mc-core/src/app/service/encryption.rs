//! The actor's side of encryption: the notice, the switch, the station's own
//! key and the trusted list. No private key leaves this file's functions, and
//! no error text carries a key.

use super::{chat, storage, App, ACTIVE_PROFILE};
use crate::app::builtin::ini::MercuryCrypto;
use crate::app::contract::{AppError, CommandOk};
use crate::app::encryption::{self, EncryptionState};
use crate::app::events::LinkState;
use crate::app::modem::ModemCmd;
use crate::app::Activity;
use crate::crypto::keys;
use crate::crypto::sign::SignatureCheck;
use crate::profile::{ModemTarget, StationProfile};
use crate::signing::SigningSource;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

fn refused(reason: &'static str, message: impl Into<String>) -> AppError {
    AppError::Refused { reason, message: message.into() }
}

/// A peer's key is found by file name, so a callsign no file can be named
/// after (one with "/") has no use for a key.
fn require_key_callsign(p: &StationProfile) -> Result<(), AppError> {
    match keys::file_callsign(&p.callsign) {
        Ok(_) => Ok(()),
        Err(_) => Err(refused(
            "encryption.refused.callsign",
            format!("{} cannot use encryption: keys are found by file name", p.callsign),
        )),
    }
}

fn invalid(field: &str, message: impl Into<String>) -> AppError {
    AppError::Validation { errors: chat::field(field, message.into()) }
}

fn failed(what: &str, e: std::io::Error) -> AppError {
    AppError::Conflict { message: format!("could not {what}: {e}") }
}

fn revoke(root: &Path, call: &str) -> Result<(), AppError> {
    encryption::revoke_peer(root, call).map_err(|e| failed(&format!("take {call}'s key away from the modem"), e))
}

/// Encryption's keys are set up in the app for a modem the app configures,
/// and wherever the app does the encrypting. Your own Mercury has its own.
fn keys_here(p: &StationProfile) -> bool {
    !matches!(p.modem, ModemTarget::Existing { .. })
}

fn callsign(call: &str) -> Result<String, AppError> {
    keys::file_callsign(call)
        .map_err(|_| invalid("callsign", "use a callsign of letters, digits and -, such as ZS6ABC or ZS6ABC-7"))
}

/// A public key file the operator picked.
fn peer_key(path: &str) -> Result<[u8; 32], AppError> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(invalid("path", "choose the key file"));
    }
    encryption::read_key_file(p)
        .map_err(|e| invalid("path", format!("could not read the file: {e}")))?
        .ok_or_else(|| invalid("path", "this is not a public key file: one is exactly 32 bytes"))
}

impl App {
    /// The selected profile, which owns the notice, the switch and the key.
    pub(super) fn encryption_profile(&self) -> Result<StationProfile, AppError> {
        self.active_profile().ok_or_else(|| invalid("profile", "select a station first"))
    }

    fn data_folder(&self) -> Result<PathBuf, AppError> {
        self.modem_opts
            .stations_root
            .clone()
            .ok_or_else(|| AppError::Conflict { message: "there is no data folder for keys".into() })
    }

    /// The selected station's private key file. Every station may have one:
    /// it signs (signed messages), and on the built-in modem it also encrypts.
    fn own_key_file(&self) -> Result<(StationProfile, PathBuf), AppError> {
        let p = self.encryption_profile()?;
        let file = encryption::private_key_file(&self.data_folder()?, &p.id);
        Ok((p, file))
    }

    fn acknowledged(&self, profile_id: &str) -> Result<bool, AppError> {
        Ok(self.store.setting(&encryption::ack_setting(profile_id)).map_err(storage)?.is_some())
    }

    fn require_notice(&self, profile_id: &str) -> Result<(), AppError> {
        if self.acknowledged(profile_id)? {
            Ok(())
        } else {
            Err(refused("encryption.refused.notice", "read the notice about encryption and acknowledge it first"))
        }
    }

    /// A change of key restarts the built-in modem, so it waits for a modem
    /// with nothing on the air and no link.
    fn require_idle_for_key(&self, p: &StationProfile) -> Result<(), AppError> {
        if matches!(p.modem, ModemTarget::BuiltIn { .. }) && self.busy_refusal().is_some() {
            return Err(AppError::Busy { message: "the modem is busy: change the key when it is idle".into() });
        }
        Ok(())
    }

    /// Start the built-in modem again, so it reads its new crypto settings.
    fn restart_for_key(&mut self, p: StationProfile) {
        if matches!(p.modem, ModemTarget::BuiltIn { .. }) {
            self.log.bump_generation();
            self.pending = Some(Some(p));
        }
    }

    /// What a built-in start writes about encryption: on with the notice
    /// acknowledged and a readable key, with the trusted list put in place.
    pub(super) fn mercury_crypto(&self, p: &StationProfile) -> Option<MercuryCrypto> {
        let root = self.modem_opts.stations_root.as_deref()?;
        let key = encryption::read_private_key_file(&encryption::private_key_file(root, &p.id)).ok().flatten();
        if key.is_none() || !self.acknowledged(&p.id).unwrap_or(false) {
            return None;
        }
        self.sync_peers(&p.id);
        Some(encryption::mercury_crypto())
    }

    /// A list that could not be copied leaves calls in the clear, which the
    /// chat then says; it is no reason to keep the modem down.
    fn sync_peers(&self, profile_id: &str) {
        if let Some(root) = &self.modem_opts.stations_root {
            if let Err(e) = encryption::sync_peers(root, profile_id) {
                tracing::warn!("could not give the modem the trusted list: {e}");
            }
        }
    }

    fn sync_active_peers(&self) {
        if let Some(p) = self.active_profile().filter(|p| matches!(p.modem, ModemTarget::BuiltIn { .. })) {
            self.sync_peers(&p.id);
        }
    }

    pub(super) fn acknowledge_notice(&mut self) -> Result<CommandOk, AppError> {
        let p = self.encryption_profile()?;
        let now = mc_storage::now_utc();
        self.store.set_setting(&encryption::ack_setting(&p.id), &now).map_err(storage)?;
        Ok(CommandOk::Done)
    }

    pub(super) fn create_station_key(&mut self) -> Result<CommandOk, AppError> {
        let (p, file) = self.own_key_file()?;
        // A key alone turns nothing on: Mercury is given it only with the
        // notice acknowledged (`mercury_crypto`), and signing has its switch.
        require_key_callsign(&p)?;
        self.require_idle_for_key(&p)?;
        let (private, _) = keys::generate();
        match encryption::write_private_key(&file, &private) {
            Ok(()) => {
                self.restart_for_key(p);
                Ok(CommandOk::Done)
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Err(refused("encryption.refused.keyExists", "this station already has a key"))
            }
            Err(e) => Err(failed("save the key", e)),
        }
    }

    fn own_public_key(&self) -> Result<[u8; 32], AppError> {
        let (_, file) = self.own_key_file()?;
        match encryption::read_private_key_file(&file) {
            Ok(Some(private)) => Ok(keys::public_of(&private)),
            Ok(None) => Err(refused("encryption.refused.noKey", "the station's key file is damaged: delete it")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(refused("encryption.refused.noKey", "this station has no key yet"))
            }
            Err(e) => Err(failed("read the key", e)),
        }
    }

    pub(super) fn export_public_key(&mut self, path: &str) -> Result<CommandOk, AppError> {
        let public = self.own_public_key()?;
        let p = self.encryption_profile()?;
        require_key_callsign(&p)?;
        if !Path::new(path).is_absolute() {
            return Err(invalid("path", "choose where to save the file"));
        }
        std::fs::write(path, public).map_err(|e| failed("save the public key", e))?;
        self.store.set_setting(&encryption::shared_setting(&p.id), &p.callsign).map_err(storage)?;
        Ok(CommandOk::Done)
    }

    pub(super) fn delete_station_key(&mut self) -> Result<CommandOk, AppError> {
        let (p, file) = self.own_key_file()?;
        self.require_idle_for_key(&p)?;
        // The switches go first: a key that cannot be removed is not used.
        self.store.delete_setting(&encryption::on_setting(&p.id)).map_err(storage)?;
        self.tell_modem_switch(false);
        self.store.delete_setting(&encryption::sign_setting(&p.id)).map_err(storage)?;
        self.tell_signing(&p.id, false);
        self.store.delete_setting(&encryption::shared_setting(&p.id)).map_err(storage)?;
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(failed("delete the key", e)),
            _ => {
                self.restart_for_key(p);
                Ok(CommandOk::Done)
            }
        }
    }

    /// A profile's switch, as stored.
    pub(super) fn encryption_on(&self, profile_id: &str) -> bool {
        matches!(self.store.setting(&encryption::on_setting(profile_id)), Ok(Some(v)) if v == "true")
    }

    /// A profile's "Sign my messages" switch, as stored.
    pub(super) fn signing_on(&self, profile_id: &str) -> bool {
        matches!(self.store.setting(&encryption::sign_setting(profile_id)), Ok(Some(v)) if v == "true")
    }

    /// Where a profile's links get their signing key and trusted keys. The
    /// switch is shared with the modem task, so a change applies from the
    /// next link.
    pub(super) fn signing_source(&self, p: &StationProfile) -> Option<SigningSource> {
        let stations = self.modem_opts.stations_root.clone()?;
        let on = Arc::new(AtomicBool::new(self.signing_on(&p.id)));
        Some(SigningSource { stations, profile_id: p.id.clone(), on })
    }

    fn tell_signing(&self, profile_id: &str, on: bool) {
        if let Some(s) = self.modem_opts.signing.as_ref().filter(|s| s.profile_id == profile_id) {
            s.on.store(on, Ordering::SeqCst);
        }
    }

    pub(super) fn set_signing_on(&mut self, on: bool) -> Result<CommandOk, AppError> {
        let p = self.encryption_profile()?;
        let setting = encryption::sign_setting(&p.id);
        if on {
            self.own_public_key().map_err(|_| refused("signing.refused.noKey", "make a station key first"))?;
            self.store.set_setting(&setting, "true").map_err(storage)?;
        } else {
            self.store.delete_setting(&setting).map_err(storage)?;
        }
        self.tell_signing(&p.id, on);
        Ok(CommandOk::Done)
    }

    /// The peer's link signature: shown with the session, and in the log.
    pub(super) fn link_signed(&mut self, check: SignatureCheck) {
        let Some(mut s) = self.session.clone() else { return };
        let peer = s.peer.clone();
        let text = match &check {
            SignatureCheck::Verified { .. } => format!("{peer}: link signed by {peer}"),
            SignatureCheck::NoKey => format!("{peer}: link signed, not checked: you have not imported its key"),
            SignatureCheck::Mismatch => {
                format!("{peer}: the link signature does not match {peer}'s key: this may not be {peer}")
            }
        };
        s.signature = Some(check);
        self.set_session(Some(s));
        let note = self.discovery.note("signing", text);
        self.emit_all(vec![note]);
    }

    pub(super) fn set_encryption_on(&mut self, on: bool) -> Result<CommandOk, AppError> {
        let p = self.encryption_profile()?;
        if matches!(self.activity(), Activity::Calling | Activity::Connected | Activity::Draining) {
            return Err(refused("encryption.refused.busy", "end the call or session before changing the switch"));
        }
        let setting = encryption::on_setting(&p.id);
        if on && !p.modem.capabilities().encryption {
            return Err(refused("encryption.refused.unsupported", "This modem does not support link encryption"));
        }
        if on {
            self.require_notice(&p.id)?;
            if keys_here(&p) {
                self.own_public_key()?;
            }
            self.store.set_setting(&setting, "true").map_err(storage)?;
        } else {
            self.store.delete_setting(&setting).map_err(storage)?;
        }
        self.tell_modem_switch(on);
        Ok(CommandOk::Done)
    }

    fn tell_modem_switch(&self, on: bool) {
        if let Some(task) = &self.task {
            task.set_encryption(on);
        }
    }

    pub(super) fn send_unencrypted(&mut self, session_id: String) -> Result<CommandOk, AppError> {
        let held =
            self.session.as_ref().is_some_and(|s| s.security == LinkState::HeldClear && s.session_id == session_id);
        if !held {
            return Err(refused("encryption.refused.notHeld", "there is no unencrypted link waiting for you"));
        }
        self.command_modem(ModemCmd::SendUnencrypted(session_id))?;
        Ok(CommandOk::Done)
    }

    pub(super) fn read_public_key(&self, path: &str) -> Result<CommandOk, AppError> {
        let key = peer_key(path)?;
        let named = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        // A file named after no callsign leaves the box for the operator.
        let callsign = match keys::file_callsign(named) {
            Ok(c) if c.bytes().any(|b| b.is_ascii_digit()) => c,
            _ => String::new(),
        };
        let existing = match (&self.modem_opts.stations_root, callsign.is_empty()) {
            (Some(root), false) => encryption::read_key_file(&encryption::trusted_file(root, &callsign))
                .ok()
                .flatten()
                .map(|k| keys::fingerprint(&k)),
            _ => None,
        };
        Ok(CommandOk::PeerKey { callsign, fingerprint: keys::fingerprint(&key), existing })
    }

    pub(super) fn add_trusted_station(
        &mut self,
        path: &str,
        call: &str,
        fingerprint: &str,
        replace: bool,
    ) -> Result<CommandOk, AppError> {
        let call = callsign(call)?;
        let key = peer_key(path)?;
        if !keys::fingerprint(&key).eq_ignore_ascii_case(fingerprint.trim()) {
            return Err(refused(
                "encryption.refused.changed",
                "the key file is not the one you checked: it has changed. Choose it again and compare the fingerprint",
            ));
        }
        let root = self.data_folder()?;
        let file = encryption::trusted_file(&root, &call);
        match encryption::read_key_file(&file) {
            Ok(Some(held)) if held == key => return Ok(CommandOk::Done),
            Ok(held) if !replace => {
                let held = held.map_or_else(|| "a damaged file".into(), |k| keys::fingerprint(&k));
                let new = keys::fingerprint(&key);
                return Err(refused(
                    "encryption.refused.exists",
                    format!("{call} is already trusted with {held}; this file is {new}"),
                ));
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed("read the trusted list", e)),
            _ => {}
        }
        revoke(&root, &call)?;
        std::fs::create_dir_all(encryption::trusted_dir(&root))
            .and_then(|()| std::fs::write(&file, key))
            .map_err(|e| failed("save the trusted station", e))?;
        self.sync_active_peers();
        Ok(CommandOk::Done)
    }

    pub(super) fn remove_trusted_station(&mut self, call: &str) -> Result<CommandOk, AppError> {
        let call = callsign(call)?;
        let root = self.data_folder()?;
        let file = encryption::trusted_file(&root, &call);
        if !file.exists() {
            return Err(AppError::NotFound { id: call });
        }
        revoke(&root, &call)?;
        match std::fs::remove_file(file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(AppError::NotFound { id: call }),
            Err(e) => Err(failed("remove the trusted station", e)),
            Ok(()) => {
                self.sync_active_peers();
                Ok(CommandOk::Done)
            }
        }
    }

    /// A deleted profile takes its notice, switch and private key with it. The
    /// trusted list belongs to the app and stays.
    pub(super) fn forget_encryption(&mut self, profile_id: &str) {
        let settings =
            [encryption::ack_setting, encryption::on_setting, encryption::shared_setting, encryption::sign_setting];
        for setting in settings.map(|name| name(profile_id)) {
            if let Err(e) = self.store.delete_setting(&setting) {
                tracing::warn!("could not remove an encryption setting: {e}");
            }
        }
        if let Some(root) = &self.modem_opts.stations_root {
            match std::fs::remove_dir_all(encryption::crypto_dir(root, profile_id)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    tracing::warn!("could not remove a deleted station's key: {e}")
                }
                _ => {}
            }
        }
    }

    pub(super) fn encryption_state(&self) -> EncryptionState {
        let Ok(Some(id)) = self.store.setting(ACTIVE_PROFILE) else { return EncryptionState::default() };
        let Some(p) = self.active_profile().filter(|p| p.id == id) else { return EncryptionState::default() };
        let root = self.modem_opts.stations_root.as_deref();
        let available = keys_here(&p) && root.is_some();
        let public = root
            .and_then(|r| encryption::read_private_key_file(&encryption::private_key_file(r, &p.id)).ok().flatten())
            .map(|private| keys::public_of(&private));
        EncryptionState {
            available,
            has_key: public.is_some(),
            fingerprint: public.map(|k| keys::fingerprint(&k)),
            acknowledged: self.acknowledged(&p.id).unwrap_or(false),
            shared_as: public.and_then(|_| self.store.setting(&encryption::shared_setting(&p.id)).ok().flatten()),
            on: self.encryption_on(&p.id),
            signing_on: self.signing_on(&p.id),
            trusted: root.map(encryption::trusted_stations).unwrap_or_default(),
        }
    }
}
