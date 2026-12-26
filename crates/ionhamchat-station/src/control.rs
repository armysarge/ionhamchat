//! How a command in a terminal reaches the running station: a socket in the
//! station's data folder that only its own user can open. One request a line,
//! one answer a line, both JSON.

use mc_remote::host::{Host, HostError, Settings};
use mc_remote::policy::Role;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// More than any request or answer: a list of devices and a pairing code.
const MAX_LINE: u64 = 256 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "camelCase")]
pub enum Request {
    Status,
    /// Show a pairing code; put away when this connection ends.
    Pair,
    Answer {
        id: String,
        role: Option<Role>,
    },
    Remove {
        id: String,
    },
    Level {
        id: String,
        role: Role,
    },
    ByItself {
        on: bool,
    },
    Port {
        port: u16,
    },
}

pub fn path(root: &Path) -> PathBuf {
    root.join("remote").join("control.sock")
}

pub struct Control {
    task: tokio::task::JoinHandle<()>,
    path: PathBuf,
}

impl Control {
    pub fn stop(&self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The data folder is locked by this process, so a socket that is there was
/// left by one that ended.
pub fn listen(root: &Path, host: Arc<Host>) -> io::Result<Control> {
    let path = path(root);
    let dir = path.parent().expect("in a folder");
    std::fs::create_dir_all(dir)?;
    // Before the socket is there: nobody else gets at it, not for a moment.
    std::fs::set_permissions(dir, Permissions::from_mode(0o700))?;
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, Permissions::from_mode(0o600))?;
    let task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((socket, _)) => {
                    tokio::spawn(answer(socket, host.clone()));
                }
                Err(e) => {
                    tracing::warn!("terminal commands: {e}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
    });
    Ok(Control { task, path })
}

async fn answer(socket: UnixStream, host: Arc<Host>) {
    let (read, mut write) = socket.into_split();
    let mut read = BufReader::new(read);
    let mut pairing = false;
    while let Ok(Some(line)) = next_line(&mut read).await {
        let reply = match serde_json::from_str(&line) {
            Ok(request) => {
                pairing |= matches!(request, Request::Pair);
                match carry_out(&host, request).await {
                    Ok(()) => state(&host).await,
                    Err(e) => json!({ "error": e }),
                }
            }
            Err(e) => json!({ "error": format!("not understood: {e}") }),
        };
        if write.write_all(format!("{reply}\n").as_bytes()).await.is_err() {
            break;
        }
    }
    if pairing {
        // Nobody is left to say yes.
        host.stop_pairing().await;
    }
}

pub async fn next_line(read: &mut (impl AsyncBufReadExt + Unpin)) -> io::Result<Option<String>> {
    let mut line = String::new();
    let n = read.take(MAX_LINE).read_line(&mut line).await?;
    Ok((n > 0).then_some(line))
}

async fn state(host: &Host) -> Value {
    let mut v = serde_json::to_value(host.view().borrow().clone()).unwrap_or_default();
    v["byItself"] = host.settings().await.by_itself.into();
    v
}

async fn carry_out(host: &Host, request: Request) -> Result<(), String> {
    let words = |e: HostError| e.to_string();
    let there = |found: bool| if found { Ok(()) } else { Err("that device is no longer there".to_string()) };
    match request {
        Request::Status => Ok(()),
        Request::Pair => host.pair().await.map_err(words),
        Request::Answer { id, role } => there(host.answer(&id, role).await),
        Request::Remove { id } => there(host.remove(&id).await.map_err(words)?),
        Request::Level { id, role } => there(host.set_role(&id, role).await.map_err(words)?),
        Request::ByItself { on } => {
            let now = host.settings().await;
            host.set(Settings { by_itself: on, ..now }).await.map_err(words)
        }
        Request::Port { port } => {
            let now = host.settings().await;
            host.set(Settings { port, ..now }).await.map_err(words)
        }
    }
}
