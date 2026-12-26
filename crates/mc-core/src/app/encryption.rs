//! Encryption is Mercury's own (1.9.27) on Mercury, and the app's on every
//! other modem (`crypto::link`). The app keeps, per station profile,
//! the acknowledgement of the legal notice, the switch and the private key
//! (a file in the station's Mercury folder); and one list of trusted stations'
//! public keys for the whole app.

use crate::app::builtin::ini::MercuryCrypto;
use crate::crypto::keys;
use serde::Serialize;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use ts_rs::TS;

/// A station whose public key is held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TrustedStation {
    pub callsign: String,
    pub fingerprint: String,
}

/// What the UI is told. Never a private key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EncryptionState {
    /// This station's keys are set up in the app: it runs the built-in modem
    /// (or the simulator), or a modem whose links the app encrypts. Your own
    /// Mercury is configured by you.
    pub available: bool,
    pub has_key: bool,
    /// Of this station's public key, to compare with the other operator.
    pub fingerprint: Option<String>,
    /// The callsign the public key was last saved under to share.
    pub shared_as: Option<String>,
    /// The legal notice has been acknowledged for this profile.
    pub acknowledged: bool,
    /// The encryption switch of this profile.
    pub on: bool,
    /// "Sign my messages" for this profile (signed messages): only with a key.
    pub signing_on: bool,
    /// Shared by all profiles.
    pub trusted: Vec<TrustedStation>,
}

/// The setting holding when a profile's notice was acknowledged (UTC).
pub fn ack_setting(profile_id: &str) -> String {
    format!("enc.ack.{profile_id}")
}

/// The setting holding a profile's encryption switch (`true` when on).
pub fn on_setting(profile_id: &str) -> String {
    format!("enc.on.{profile_id}")
}

/// The setting holding a profile's "Sign my messages" switch (`true` when on).
pub fn sign_setting(profile_id: &str) -> String {
    format!("sign.on.{profile_id}")
}

/// The setting holding the callsign a profile's public key was shared under.
pub fn shared_setting(profile_id: &str) -> String {
    format!("enc.shared.{profile_id}")
}

/// Earlier builds stored a key derived from a passphrase under this prefix.
/// Nothing uses it any more; it is removed when the station is opened.
pub(crate) const OLD_KEY_PREFIX: &str = "enc.key.";

/// A station profile's key folder, inside its Mercury folder.
pub fn crypto_dir(stations: &Path, profile_id: &str) -> PathBuf {
    stations.join(profile_id).join("mercury").join("crypto")
}

/// A station profile's private key.
pub fn private_key_file(stations: &Path, profile_id: &str) -> PathBuf {
    crypto_dir(stations, profile_id).join("station.key")
}

/// What the built-in Mercury's ini says about those files, relative to the
/// Mercury folder it is started in.
pub fn mercury_crypto() -> MercuryCrypto {
    MercuryCrypto { key_file: "crypto/station.key".into(), peers_dir: "crypto/peers".into() }
}

/// Make a profile's `peers_dir` hold exactly the trusted list. Mercury reads it
/// at each call, so a change needs no restart.
pub fn sync_peers(stations: &Path, profile_id: &str) -> io::Result<()> {
    let peers = crypto_dir(stations, profile_id).join("peers");
    std::fs::create_dir_all(&peers)?;
    let names: Vec<String> = trusted_stations(stations).iter().map(|t| format!("{}.pub", t.callsign)).collect();
    for entry in std::fs::read_dir(&peers)? {
        let entry = entry?;
        let name = entry.file_name();
        if !names.iter().any(|n| name.to_str() == Some(n)) {
            std::fs::remove_file(entry.path())?;
        }
    }
    for name in &names {
        std::fs::copy(trusted_dir(stations).join(name), peers.join(name))?;
    }
    Ok(())
}

/// Take a station's key out of every profile's `peers_dir`. Mercury trusts what
/// is there, so this comes before the trusted list changes: if a copy stays,
/// the list still names the station and the operator can try again.
pub fn revoke_peer(stations: &Path, file_callsign: &str) -> io::Result<()> {
    let profiles = match std::fs::read_dir(stations) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let mut failed = Ok(());
    for profile in profiles {
        let peers = profile?.path().join("mercury").join("crypto").join("peers");
        match std::fs::remove_file(peers.join(format!("{file_callsign}.pub"))) {
            // A file among the station folders has no folder under it.
            Err(e) if !matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => failed = Err(e),
            _ => {}
        }
    }
    failed
}

/// The trusted stations' public keys, one `<CALLSIGN>.pub` each.
pub fn trusted_dir(stations: &Path) -> PathBuf {
    stations.join("trusted")
}

pub fn trusted_file(stations: &Path, file_callsign: &str) -> PathBuf {
    trusted_dir(stations).join(format!("{file_callsign}.pub"))
}

/// A key file's 32 bytes; `None` when it is any other size. At most one byte
/// more than a key is read, whatever the file is.
pub fn read_key_file(path: &Path) -> io::Result<Option<[u8; 32]>> {
    let mut bytes = Vec::with_capacity(33);
    std::fs::File::open(path)?.take(33).read_to_end(&mut bytes)?;
    Ok(keys::read_public(&bytes).ok())
}

/// This station's private key file: as [`read_key_file`], with every copy of
/// its bytes wiped from memory when dropped (audit L19).
pub fn read_private_key_file(path: &Path) -> io::Result<Option<keys::PrivateKey>> {
    let mut bytes = zeroize::Zeroizing::new(Vec::with_capacity(33));
    std::fs::File::open(path)?.take(33).read_to_end(&mut bytes)?;
    Ok(<[u8; 32]>::try_from(bytes.as_slice()).ok().map(zeroize::Zeroizing::new))
}

/// A new file (never over one) that only its owner can open: a protected
/// access list, so nothing is inherited from the folder, even one other local
/// users may read (audit 2 L13). Made in one step: no moment with wider access.
#[cfg(windows)]
fn create_owner_only(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{LocalFree, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, CREATE_NEW, FILE_ATTRIBUTE_NORMAL};
    // Protected; full access for the file's owner (OWNER RIGHTS) and SYSTEM
    // (as the user's own profile folder allows), no one else.
    let sddl: Vec<u16> = "D:P(A;;FA;;;OW)(A;;FA;;;SY)".encode_utf16().chain([0]).collect();
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: NUL-terminated strings; `sd` is freed with LocalFree once the
    // file is made; the handle is owned by the returned File.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let handle =
            CreateFileW(wide.as_ptr(), GENERIC_WRITE, 0, &sa, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, std::ptr::null_mut());
        let err = io::Error::last_os_error();
        LocalFree(sd);
        if handle == INVALID_HANDLE_VALUE {
            return Err(err);
        }
        Ok(std::fs::File::from_raw_handle(handle))
    }
}

/// Create a private key file that only the user can read; never over an
/// existing one.
pub fn write_private_key(path: &Path, key: &[u8; 32]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(windows)]
    let mut file = create_owner_only(path)?;
    #[cfg(not(windows))]
    let mut file = {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(path)?
    };
    let written = file.write_all(key).and_then(|()| file.sync_all());
    if written.is_err() {
        drop(file);
        let _ = std::fs::remove_file(path);
    }
    written
}

/// The trusted list, by callsign. Files that are not a key named after a
/// callsign are passed over.
pub fn trusted_stations(stations: &Path) -> Vec<TrustedStation> {
    let Ok(entries) = std::fs::read_dir(trusted_dir(stations)) else { return Vec::new() };
    let mut list: Vec<TrustedStation> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let callsign = keys::file_callsign(name.strip_suffix(".pub")?).ok()?;
            let key = read_key_file(&e.path()).ok()??;
            Some(TrustedStation { callsign, fingerprint: keys::fingerprint(&key) })
        })
        .collect();
    list.sort_by(|a, b| a.callsign.cmp(&b.callsign));
    list
}

#[cfg(all(test, windows))]
mod key_file_tests {
    use super::write_private_key;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};

    /// The file's access list in SDDL ("D:P(A;;FA;;;OW)..." and so on).
    fn dacl(path: &std::path::Path) -> String {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: a NUL-terminated path; the out pointers are freed with LocalFree.
        unsafe {
            let r = GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut sd,
            );
            assert_eq!(r, 0, "GetNamedSecurityInfoW");
            let ok = ConvertSecurityDescriptorToStringSecurityDescriptorW(
                sd,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                std::ptr::null_mut(),
            );
            assert_ne!(ok, 0, "ConvertSecurityDescriptorToStringSecurityDescriptorW");
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
            LocalFree(text.cast());
            LocalFree(sd);
            s
        }
    }

    /// Audit 2 L13: in a folder other local users may read, the private key
    /// is still readable by its owner only (a protected list, no inheritance).
    #[test]
    fn the_private_key_is_readable_by_its_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        // BUILTIN\Users (by SID, any language) may read what is made in here.
        let granted = std::process::Command::new("icacls")
            .arg(dir.path())
            .args(["/grant", "*S-1-5-32-545:(OI)(CI)R"])
            .output()
            .unwrap();
        assert!(granted.status.success(), "{granted:?}");
        let key = dir.path().join("station.key");
        write_private_key(&key, &[7u8; 32]).unwrap();
        let list = dacl(&key);
        assert!(list.starts_with("D:P"), "the list must not inherit the folder's: {list}");
        for other in [";BU)", ";WD)", ";AU)"] {
            assert!(!list.contains(other), "{other} may read the key: {list}");
        }
        assert_eq!(std::fs::read(&key).unwrap(), [7u8; 32]);
    }
}
