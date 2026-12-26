//! The paired devices, kept in `devices.json` beside the station's key for
//! them. Removing one here is what revokes it.

use crate::keys::Fingerprint;
use crate::policy::Role;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const MAX_DEVICES: usize = 32;
const MAX_NAME: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// The fingerprint of its key, in hex.
    pub id: String,
    pub name: String,
    pub role: Role,
    pub added_utc: String,
    /// When it last connected; `null` if it never has.
    pub last_utc: Option<String>,
}

pub fn now_utc() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// A device's own name for itself, as shown at the station: one short line.
pub fn clean_name(name: &str) -> String {
    let shown = mc_core::files::display_name(name.trim());
    let short: String = shown.chars().take(MAX_NAME).collect();
    if short.trim().is_empty() {
        "?".into()
    } else {
        short
    }
}

#[derive(Debug)]
pub struct Devices {
    path: PathBuf,
    list: Vec<Device>,
}

impl Devices {
    /// A file that cannot be read is an error, not an empty list: the next
    /// save would otherwise throw the pairings away.
    pub fn load(path: &Path) -> io::Result<Self> {
        let list = match std::fs::read(path) {
            Ok(json) => serde_json::from_slice(&json)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        Ok(Devices { path: path.to_path_buf(), list })
    }

    pub fn list(&self) -> &[Device] {
        &self.list
    }

    pub fn get(&self, id: &Fingerprint) -> Option<&Device> {
        let id = id.hex();
        self.list.iter().find(|d| d.id == id)
    }

    /// Change the list, and keep the change only if it reached the disk.
    fn change<T>(&mut self, f: impl FnOnce(&mut Vec<Device>) -> T) -> io::Result<T> {
        let mut list = self.list.clone();
        let out = f(&mut list);
        if list != self.list {
            let tmp = self.path.with_extension("tmp");
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&tmp, serde_json::to_vec_pretty(&list)?)?;
            std::fs::rename(&tmp, &self.path)?;
            self.list = list;
        }
        Ok(out)
    }

    /// Add a device, or give one that pairs again its new name and level.
    pub fn add(&mut self, id: &Fingerprint, name: &str, role: Role) -> io::Result<()> {
        let device = Device { id: id.hex(), name: clean_name(name), role, added_utc: now_utc(), last_utc: None };
        self.change(|l| {
            l.retain(|d| d.id != device.id);
            l.push(device);
        })
    }

    pub fn full(&self) -> bool {
        self.list.len() >= MAX_DEVICES
    }

    /// `false`: there is no such device.
    pub fn remove(&mut self, id: &str) -> io::Result<bool> {
        self.change(|l| {
            let before = l.len();
            l.retain(|d| d.id != id);
            l.len() != before
        })
    }

    pub fn set_role(&mut self, id: &str, role: Role) -> io::Result<bool> {
        self.change(|l| l.iter_mut().find(|d| d.id == id).map(|d| d.role = role).is_some())
    }

    pub fn connected(&mut self, id: &Fingerprint) -> io::Result<()> {
        let id = id.hex();
        self.change(|l| l.iter_mut().filter(|d| d.id == id).for_each(|d| d.last_utc = Some(now_utc())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_are_kept_changed_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote").join("devices.json");
        let (a, b) = (Fingerprint([1; 32]), Fingerprint([2; 32]));
        let mut d = Devices::load(&path).unwrap();
        d.add(&a, " Shack\u{202e} laptop\n", Role::Operate).unwrap();
        d.add(&b, "", Role::View).unwrap();
        d.add(&a, "Laptop", Role::Settings).unwrap();
        assert!(d.set_role(&b.hex(), Role::Operate).unwrap());
        d.connected(&a).unwrap();

        let mut d = Devices::load(&path).unwrap();
        assert_eq!(d.list().len(), 2, "pairing again replaces");
        assert_eq!((d.get(&a).unwrap().name.as_str(), d.get(&a).unwrap().role), ("Laptop", Role::Settings));
        assert!(d.get(&a).unwrap().last_utc.is_some());
        assert_eq!((d.get(&b).unwrap().name.as_str(), d.get(&b).unwrap().role), ("?", Role::Operate));
        assert!(d.remove(&a.hex()).unwrap() && !d.remove(&a.hex()).unwrap());
        assert!(Devices::load(&path).unwrap().get(&a).is_none());
    }

    #[test]
    fn a_damaged_list_is_an_error_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("devices.json");
        std::fs::write(&path, b"[{").unwrap();
        assert!(Devices::load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"[{");
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(clean_name(" Shack\u{202e} laptop\n"), "Shack_ laptop");
        assert_eq!(clean_name(&"x".repeat(200)).len(), 40);
    }
}
