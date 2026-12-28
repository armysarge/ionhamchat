//! Files between a device and the station. A device names no path: it sends a
//! file's contents into a folder of its own here, or fetches the contents of
//! something the station has by what it is.

use super::Inner;
use crate::wire::{Fetch, Piece, CHUNK};
use mc_core::app::{AppCommand, AppError, CommandOk};
use mc_core::files::{sanitize_name, PhotoSize};
use mc_core::session::MAX_FILE_CEILING;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

/// Files a device may have open at once.
const MAX_OPEN: usize = 4;

/// A folder that goes when it is dropped, with what is in it.
struct Folder(PathBuf);

impl Folder {
    fn new(dir: &Path) -> std::io::Result<Self> {
        let path = dir.join("tmp").join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&path)?;
        Ok(Folder(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// What a crash left behind.
pub(super) fn clear(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir.join("tmp"));
}

enum Open {
    Upload { folder: Folder, path: PathBuf, file: File, size: u64, got: u64 },
    Fetch { _folder: Option<Folder>, file: File },
}

/// One connection's files; they go with the connection.
#[derive(Default)]
pub(super) struct Files {
    open: HashMap<u64, Open>,
    last: u64,
}

pub(super) struct Opened {
    pub handle: u64,
    pub name: String,
    pub size: u64,
    /// Of an export: how many records or messages are in it.
    pub count: Option<u32>,
}

fn refused(reason: &'static str, message: &str) -> AppError {
    AppError::Refused { reason, message: message.into() }
}

fn io(e: std::io::Error) -> AppError {
    AppError::Internal { message: format!("the station could not handle the file: {e}") }
}

fn no_handle() -> AppError {
    AppError::Conflict { message: "that file is not open".into() }
}

fn exported(done: &CommandOk) -> Option<u32> {
    match done {
        CommandOk::Exported { count, .. } => Some(*count),
        _ => None,
    }
}

impl Files {
    fn add(&mut self, open: Open) -> u64 {
        self.last += 1;
        self.open.insert(self.last, open);
        self.last
    }

    fn room(&self) -> Result<(), AppError> {
        if self.open.len() >= MAX_OPEN {
            return Err(AppError::Busy { message: "too many files at once".into() });
        }
        Ok(())
    }

    pub async fn upload(&mut self, inner: &Inner, name: &str, size: u64) -> Result<Opened, AppError> {
        self.room()?;
        if size > MAX_FILE_CEILING {
            return Err(refused("files.refused.tooLarge", "the file is too large to send"));
        }
        let folder = Folder::new(&inner.dir).map_err(io)?;
        let name = sanitize_name(name);
        let path = folder.0.join(&name);
        let file = File::create(&path).await.map_err(io)?;
        Ok(Opened { handle: self.add(Open::Upload { folder, path, file, size, got: 0 }), name, size, count: None })
    }

    /// The next piece of an upload. One that does not follow on, or goes past
    /// the size announced, ends the upload.
    pub async fn piece(&mut self, p: Piece) {
        let Some(Open::Upload { file, size, got, .. }) = self.open.get_mut(&p.id) else { return };
        let fits = p.offset == *got && *got + p.bytes.len() as u64 <= *size;
        if fits && file.write_all(&p.bytes).await.is_ok() {
            *got += p.bytes.len() as u64;
        } else {
            self.open.remove(&p.id);
        }
    }

    /// An upload that has come whole is made ready to send on the air.
    pub async fn prepare(&mut self, inner: &Inner, handle: u64, photo: PhotoSize) -> Result<CommandOk, AppError> {
        let Some(Open::Upload { folder, path, mut file, size, got }) = self.open.remove(&handle) else {
            return Err(no_handle());
        };
        if got != size {
            return Err(refused("remote.uploadIncomplete", "the file did not arrive whole"));
        }
        file.flush().await.map_err(io)?;
        drop(file);
        let done = inner.app.call(AppCommand::PrepareFile { path: path.to_string_lossy().into_owned(), photo }).await;
        // Prepared files are the app's own copy.
        drop(folder);
        done
    }

    pub async fn fetch(&mut self, inner: &Inner, what: Fetch) -> Result<Opened, AppError> {
        self.room()?;
        let export = |folder: &Folder, name: &str| folder.0.join(name).to_string_lossy().into_owned();
        let (folder, path, name, count) = match what {
            Fetch::Received { id } => {
                let path = inner.app.received_file(&id).await?;
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                (None, path, name, None)
            }
            Fetch::Logbook { format, finalised_only } => {
                let folder = Folder::new(&inner.dir).map_err(io)?;
                let path = export(&folder, "logbook");
                let done =
                    inner.app.call(AppCommand::ExportLogbook { format, finalised_only, path: path.clone() }).await?;
                (Some(folder), path.into(), "logbook".into(), exported(&done))
            }
            Fetch::Conversation { peer } => {
                let folder = Folder::new(&inner.dir).map_err(io)?;
                let path = export(&folder, "conversation");
                let done = inner.app.call(AppCommand::ExportConversation { peer, path: path.clone() }).await?;
                (Some(folder), path.into(), "conversation".into(), exported(&done))
            }
            Fetch::Net { id } => {
                let folder = Folder::new(&inner.dir).map_err(io)?;
                let path = export(&folder, "net");
                let done = inner.app.call(AppCommand::ExportNet { id, path: path.clone() }).await?;
                (Some(folder), path.into(), "net".into(), exported(&done))
            }
        };
        let file = File::open(&path).await.map_err(io)?;
        let size = file.metadata().await.map_err(io)?.len();
        Ok(Opened { handle: self.add(Open::Fetch { _folder: folder, file }), name, size, count })
    }

    /// The piece at `offset`; empty at the end.
    pub async fn read(&mut self, handle: u64, offset: u64) -> Result<Vec<u8>, AppError> {
        let Some(Open::Fetch { file, .. }) = self.open.get_mut(&handle) else { return Err(no_handle()) };
        file.seek(std::io::SeekFrom::Start(offset)).await.map_err(io)?;
        let mut bytes = Vec::with_capacity(CHUNK);
        file.take(CHUNK as u64).read_to_end(&mut bytes).await.map_err(io)?;
        Ok(bytes)
    }

    pub fn close(&mut self, handle: u64) {
        self.open.remove(&handle);
    }
}
