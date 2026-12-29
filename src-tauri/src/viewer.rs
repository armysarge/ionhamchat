//! This window as the screen of another station (crates/mc-remote, `viewer`).
//! While it is, the window's commands, events and spectrum are that station's
//! and not this computer's own, which goes on by itself as it does with the
//! window closed. What the window sees of it is a `ViewerView`, also sent as
//! the `viewer-status` event.

use crate::{band, spectrum, Reply, Shell, EVENT_CHANNEL};
use mc_core::app::{AppCommand, AppError, AppHandle as Core, CommandOk};
use mc_remote::client::{CallError, ClientEvent, Fetched};
use mc_remote::viewer::{Viewer, ViewerError, ViewerView};
use mc_remote::wire::Fetch;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{Emitter, Manager, State};
use tokio::sync::broadcast::error::RecvError;

pub const EVENT: &str = "viewer-status";

pub struct Screen(Arc<Viewer>);

/// Take up the station that was on the screen, and keep the window told.
/// Before the window's own events are forwarded: they ask [`other`].
pub fn start(app: &tauri::AppHandle, data_root: &Path) {
    let viewer = Arc::new(Viewer::new(data_root.join("remote"), env!("CARGO_PKG_VERSION").into()));
    app.manage(Screen(viewer.clone()));
    let (window, mut view) = (app.clone(), viewer.view());
    tauri::async_runtime::spawn(async move {
        while view.changed().await.is_ok() {
            let now = view.borrow_and_update().clone();
            let _ = window.emit(EVENT, now);
        }
    });
    let (window, mut events) = (app.clone(), viewer.events());
    tauri::async_runtime::spawn(async move {
        loop {
            let _ = match events.recv().await {
                Ok(ClientEvent::App(envelope)) => window.emit(EVENT_CHANNEL, envelope),
                Ok(ClientEvent::Spectrum(s)) => {
                    let bins = s.bins();
                    let frame = spectrum::Frame { fft_size: bins.len() as u16, sample_rate: s.sample_rate, bins };
                    window.emit(spectrum::CHANNEL, Some(frame).filter(|f| !f.bins.is_empty()))
                }
                Ok(ClientEvent::Band(picture)) => window.emit(band::CHANNEL, picture),
                // A picture that has stopped is not left standing.
                Ok(ClientEvent::Ended(_)) => {
                    let _ = window.emit(band::CHANNEL, None::<Value>);
                    window.emit(spectrum::CHANNEL, None::<spectrum::Frame>)
                }
                // The window sees the gap in the events' numbers and asks.
                Ok(ClientEvent::Missed) | Err(RecvError::Lagged(_)) => Ok(()),
                Err(RecvError::Closed) => return,
            };
        }
    });
    tauri::async_runtime::spawn(async move { viewer.resume() });
}

/// The other station's side, while the window shows one.
pub fn other(app: &tauri::AppHandle) -> Option<Arc<Viewer>> {
    app.try_state::<Screen>().map(|s| s.0.clone()).filter(|v| v.is_on())
}

fn plain(e: &AppError) -> Value {
    serde_json::to_value(e).unwrap_or(Value::Null)
}

fn refused(reason: &'static str, message: &str) -> Value {
    plain(&AppError::Refused { reason, message: message.into() })
}

/// An error in the shape the window knows.
fn shown(e: CallError) -> Value {
    match e {
        CallError::Refused(v) => v,
        CallError::Unknown => refused("remote.unknown", "the station did not answer"),
        CallError::NotConnected => refused("remote.notConnected", "not connected to the station"),
        CallError::File(message) => plain(&AppError::Internal { message }),
    }
}

/// The window's language and notices belong to the computer it is on.
const WINDOWS_OWN: [&str; 2] = ["uiLanguage", "notifyPrefs"];

/// One of the window's commands, for the station on the screen. What names a
/// file means one on this computer: its contents go over instead.
pub async fn call(viewer: &Viewer, own: &Core, cmd: AppCommand) -> Result<Reply<CommandOk>, Value> {
    if matches!(cmd, AppCommand::SetUiLanguage { .. } | AppCommand::SetNotifyPrefs { .. }) {
        return own.call(cmd).await.map(Reply::Own).map_err(|e| plain(&e));
    }
    let client = viewer.client().map_err(shown)?;
    let answer = match cmd {
        AppCommand::PrepareFile { path, photo } => {
            let unread = |e: std::io::Error| shown(CallError::File(e.to_string()));
            let path = PathBuf::from(path);
            let file = tokio::fs::File::open(&path).await.map_err(unread)?;
            let about = file.metadata().await.map_err(unread)?;
            if !about.is_file() {
                return Err(shown(CallError::File("not a file".into())));
            }
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            client.prepare_file(&name, about.len(), file, photo).await
        }
        AppCommand::ExportLogbook { format, finalised_only, path } => {
            return save(viewer, Fetch::Logbook { format, finalised_only }, path).await.map(Reply::Own);
        }
        AppCommand::ExportConversation { peer, path } => {
            return save(viewer, Fetch::Conversation { peer }, path).await.map(Reply::Own);
        }
        AppCommand::ExportNet { id, path } => {
            return save(viewer, Fetch::Net { id }, path).await.map(Reply::Own);
        }
        cmd => {
            let snapshot = matches!(cmd, AppCommand::Snapshot);
            let mut answer = client.call(&cmd).await;
            if let (true, Some(theirs)) = (snapshot, answer.as_mut().ok().and_then(Value::as_object_mut)) {
                let ours = own.call(AppCommand::Snapshot).await.ok().and_then(|s| serde_json::to_value(s).ok());
                for field in WINDOWS_OWN {
                    if let Some(v) = ours.as_ref().and_then(|o| o.get(field)) {
                        theirs.insert(field.into(), v.clone());
                    }
                }
            }
            answer
        }
    };
    answer.map(Reply::Theirs).map_err(shown)
}

/// Its events after `seq`, for a window that saw a gap.
pub async fn since(viewer: &Viewer, seq: u64) -> Result<Value, Value> {
    viewer.client().map_err(shown)?.since(seq).await.map_err(shown)
}

/// Fetch something of the station's into the file `path` here, which appears
/// only once it is whole.
async fn save(viewer: &Viewer, what: Fetch, path: String) -> Result<CommandOk, Value> {
    let client = viewer.client().map_err(shown)?;
    let mut part = PathBuf::from(&path).into_os_string();
    part.push(".part");
    let done = async {
        let file = tokio::fs::File::create(&part).await.map_err(|e| CallError::File(e.to_string()))?;
        let Fetched { count, .. } = client.fetch(what, file).await?;
        tokio::fs::rename(&part, &path).await.map_err(|e| CallError::File(e.to_string()))?;
        Ok(count.unwrap_or(0))
    }
    .await;
    match done {
        Ok(count) => Ok(CommandOk::Exported { count, path }),
        Err(e) => {
            let _ = tokio::fs::remove_file(&part).await;
            Err(shown(e))
        }
    }
}

type Answer<T> = Result<T, Value>;

/// Refusals as the reason's key, like the app's own.
fn why(e: ViewerError) -> Value {
    match e {
        ViewerError::BadAddress => refused("viewer.badAddress", "that is not an address"),
        ViewerError::Pairing(t) => {
            let key = serde_json::to_value(t).ok();
            let key = key.as_ref().and_then(Value::as_str).unwrap_or("other");
            let mut v = refused("viewer.trouble.other", "pairing did not work");
            v["reason"] = format!("viewer.trouble.{key}").into();
            v
        }
        e => plain(&AppError::Internal { message: e.to_string() }),
    }
}

/// `None` when start-up failed.
#[tauri::command]
pub fn viewer_status(app: tauri::AppHandle, _shell: State<'_, Shell>) -> Option<ViewerView> {
    app.try_state::<Screen>().map(|s| s.0.view().borrow().clone())
}

/// Pair with the station whose code this is. Answers once its operator has.
#[tauri::command]
pub async fn viewer_pair(screen: State<'_, Screen>, code: String, name: String) -> Answer<String> {
    screen.0.pair(&code, &name).await.map_err(why)
}

#[tauri::command]
pub fn viewer_pair_stop(screen: State<'_, Screen>) {
    screen.0.stop_pairing();
}

/// Show a station, or this computer's own (`null`). The window loads its page
/// anew after it, so that nothing of the one before is left on the screen.
#[tauri::command]
pub async fn viewer_show(shell: State<'_, Shell>, screen: State<'_, Screen>, id: Option<String>) -> Answer<()> {
    if let Shell::Running(r) = shell.inner() {
        r.waterfall.send_replace(false);
        r.band.send_replace(false);
    }
    screen.0.spectrum(false).await;
    screen.0.band(false).await;
    screen.0.show(id.as_deref()).map_err(why)
}

#[tauri::command]
pub async fn viewer_forget(screen: State<'_, Screen>, id: String) -> Answer<()> {
    screen.0.forget(&id).map_err(why)
}

#[tauri::command]
pub async fn viewer_address(screen: State<'_, Screen>, id: String, address: String) -> Answer<()> {
    screen.0.set_address(&id, &address).map_err(why)
}

/// Save a copy of a file the station received, here.
#[tauri::command]
pub async fn viewer_save_received(screen: State<'_, Screen>, id: String, path: String) -> Answer<()> {
    save(&screen.0, Fetch::Received { id }, path).await.map(|_| ())
}

/// The devices paired with the station on the screen.
#[tauri::command]
pub async fn viewer_devices(screen: State<'_, Screen>) -> Answer<Value> {
    screen.0.client().map_err(shown)?.devices().await.map_err(shown)
}

#[tauri::command]
pub async fn viewer_remove_device(screen: State<'_, Screen>, id: String) -> Answer<Value> {
    screen.0.client().map_err(shown)?.remove_device(&id).await.map_err(shown)
}
