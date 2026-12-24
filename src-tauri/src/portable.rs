//! The portable copy for Windows: a folder with the app, the modem and
//! `portable.txt` in it. With that file beside the program, everything is
//! kept in `data` in the same folder and an installed copy's data is never
//! read or written. The same program without it is the installed app.
//!
//! What cannot be shown in a window of the app (it would need the data folder
//! or the single-instance guard first) is said in a plain message box.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The file that makes a folder a portable copy (lab/windows/make-portable.ps1).
pub const MARKER: &str = "portable.txt";
/// The program's name in the zip. Under this name without [`MARKER`] it was
/// taken out of its folder, or started from inside the zip.
const EXE_STEM: &str = "IonHamChat-Portable";

#[derive(Clone, Debug, PartialEq)]
pub enum Copy {
    Installed,
    /// Portable: everything is kept in this folder.
    Portable(PathBuf),
    /// The portable program without the rest of its folder.
    Incomplete,
}

/// What kind of copy the program at `exe` is.
pub fn kind_of(exe: &Path) -> Copy {
    let Some(dir) = exe.parent() else { return Copy::Installed };
    if dir.join(MARKER).is_file() {
        return Copy::Portable(dir.join("data"));
    }
    match exe.file_stem().and_then(|s| s.to_str()) {
        Some(s) if s.eq_ignore_ascii_case(EXE_STEM) => Copy::Incomplete,
        _ => Copy::Installed,
    }
}

/// This copy, looked up once.
pub fn this_copy() -> &'static Copy {
    static COPY: OnceLock<Copy> = OnceLock::new();
    COPY.get_or_init(|| match std::env::current_exe() {
        Ok(exe) if cfg!(windows) => kind_of(&exe),
        _ => Copy::Installed,
    })
}

/// The portable copy's data folder; `None` when installed.
pub fn data_dir() -> Option<&'static Path> {
    match this_copy() {
        Copy::Portable(dir) => Some(dir),
        _ => None,
    }
}

/// Whether files can be kept in `dir` (a zip on a read-only drive, or a
/// folder under Program Files, cannot hold the station's data).
fn check_writable(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(".write-test");
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(probe)
}

/// Why this copy must not start, in words for the operator; `None`: go on.
/// `id` is the app's identifier; `guard`: only one copy may run (not the lab).
pub fn refusal(id: &str, guard: bool) -> Option<String> {
    match this_copy() {
        Copy::Incomplete => {
            return Some(
                "This is the portable IonHamChat, but the rest of its folder is missing.\n\n\
                 Extract the whole zip file first, then start IonHamChat-Portable from the extracted folder."
                    .into(),
            )
        }
        Copy::Portable(dir) => {
            if let Err(e) = check_writable(dir) {
                return Some(format!(
                    "The portable IonHamChat keeps your data in its own folder, but it cannot write there:\n{}\n({e})\n\n\
                     Move the whole IonHamChat folder somewhere you can save files, then start it again.",
                    dir.display()
                ));
            }
        }
        Copy::Installed => {}
    }
    let other = guard.then(|| other_copy(id)).flatten()?;
    Some(format!(
        "Another copy of IonHamChat is already running:\n{}\n\n\
         Two copies cannot share the modem and the radio. Quit that one first (its icon may be in the tray), \
         then start this one again.",
        other.display()
    ))
}

/// The folder of a running copy that is not this one. Only the
/// single-instance guard's window is looked at, so older versions count too.
#[cfg(windows)]
fn other_copy(id: &str) -> Option<PathBuf> {
    let running = win::guard_holder(id)?;
    let here = std::env::current_exe().ok()?;
    let real = |p: &Path| p.parent().and_then(|d| d.canonicalize().ok());
    // Unknown is not another: the guard itself still keeps it to one copy.
    let (theirs, ours) = (real(&running)?, real(&here)?);
    (theirs != ours).then(|| running.parent().map(Path::to_path_buf)).flatten()
}

#[cfg(not(windows))]
fn other_copy(_id: &str) -> Option<PathBuf> {
    None
}

/// Say `text` in a message box (Windows), or on stderr.
pub fn tell(text: &str) {
    eprintln!("IonHamChat: {text}");
    #[cfg(windows)]
    win::message(text);
}

/// Windows shows notifications only from an app it knows. The installer's
/// Start menu entry does that for an installed copy; a portable one gives its
/// name in the user's registry.
pub fn register_notifications(id: &str) {
    if data_dir().is_none() {
        return;
    }
    #[cfg(windows)]
    if let Err(e) = win::register_app_id(id) {
        eprintln!("IonHamChat: notifications may not show: {e}");
    }
    #[cfg(not(windows))]
    let _ = id;
}

#[cfg(windows)]
mod win {
    use std::path::PathBuf;
    use std::time::Duration;
    use windows::core::{w, HSTRING, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};
    use windows::Win32::System::Threading::{
        OpenMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        SYNCHRONIZATION_SYNCHRONIZE,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, MessageBoxW, MB_ICONWARNING, MB_OK, MB_SETFOREGROUND,
    };

    /// The program that holds the single-instance guard, by the names
    /// tauri-plugin-single-instance (pinned) gives its mutex and window.
    pub fn guard_holder(id: &str) -> Option<PathBuf> {
        // SAFETY: plain Win32 calls; the strings outlive them and each handle is closed once.
        unsafe {
            let mutex = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(format!("{id}-sim"))).ok()?;
            let _ = CloseHandle(mutex);
            // The window comes just after the mutex: wait a little, as the plugin does.
            let window = (0..40).find_map(|_| {
                find_window(id).or_else(|| {
                    std::thread::sleep(Duration::from_millis(25));
                    None
                })
            })?;
            let mut pid = 0;
            GetWindowThreadProcessId(window, Some(&mut pid));
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut path = vec![0u16; 32768];
            let mut len = path.len() as u32;
            let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
            let _ = CloseHandle(process);
            read.ok()?;
            Some(PathBuf::from(String::from_utf16(&path[..len as usize]).ok()?))
        }
    }

    fn find_window(id: &str) -> Option<HWND> {
        // SAFETY: both strings live until the call returns.
        unsafe { FindWindowW(&HSTRING::from(format!("{id}-sic")), &HSTRING::from(format!("{id}-siw"))) }.ok()
    }

    pub fn message(text: &str) {
        // SAFETY: the text lives until the box is closed; there is no owner window.
        unsafe {
            MessageBoxW(None, &HSTRING::from(text), w!("IonHamChat"), MB_OK | MB_ICONWARNING | MB_SETFOREGROUND);
        }
    }

    pub fn register_app_id(id: &str) -> windows::core::Result<()> {
        let key = HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{id}"));
        let name: Vec<u16> = "IonHamChat\0".encode_utf16().collect();
        let bytes = std::mem::size_of_val(name.as_slice()) as u32;
        // SAFETY: `name` is NUL-terminated and `bytes` long; the key is created when missing.
        unsafe {
            RegSetKeyValueW(HKEY_CURRENT_USER, &key, w!("DisplayName"), REG_SZ.0, Some(name.as_ptr().cast()), bytes)
        }
        .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_makes_a_copy_portable_whatever_the_program_is_called() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MARKER), "").unwrap();
        for name in ["IonHamChat-Portable.exe", "mercurychat.exe"] {
            assert_eq!(kind_of(&dir.path().join(name)), Copy::Portable(dir.path().join("data")), "{name}");
        }
    }

    #[test]
    fn without_the_marker_it_is_the_installed_app() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(kind_of(&dir.path().join("mercurychat.exe")), Copy::Installed);
    }

    /// Started from inside the zip, Windows unpacks only the program: it must
    /// not take the installed copy's data for its own.
    #[test]
    fn the_portable_program_alone_is_incomplete_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(kind_of(&dir.path().join("ionhamchat-portable.exe")), Copy::Incomplete);
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_not_writable() {
        let dir = tempfile::tempdir().unwrap();
        assert!(check_writable(&dir.path().join("data")).is_ok());
        assert_eq!(std::fs::read_dir(dir.path().join("data")).unwrap().count(), 0, "the test file is gone");
        std::fs::write(dir.path().join("file"), "").unwrap();
        assert!(check_writable(&dir.path().join("file").join("data")).is_err());
    }
}
