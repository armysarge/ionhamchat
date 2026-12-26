//! Remote access: the network station service (crates/mc-remote) as the window
//! switches it on, pairs devices and answers them. What the window sees is a
//! `HostView`, also sent as the `remote-status` event.

use crate::Shell;
use mc_core::app::{AppCommand, AppHandle as Core};
use mc_remote::host::{Host, HostView, Settings};
use mc_remote::policy::Role;
use std::path::Path;
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

pub const EVENT: &str = "remote-status";

pub struct Remote(Arc<Host>);

/// Take up the service as it was left, and keep the window told.
pub fn start(app: &tauri::AppHandle, core: Core, data_root: &Path) {
    let host = Arc::new(Host::new(core, data_root.join("remote"), env!("CARGO_PKG_VERSION").into()));
    app.manage(Remote(host.clone()));
    let (window, mut view) = (app.clone(), host.view());
    tauri::async_runtime::spawn(async move {
        while view.changed().await.is_ok() {
            let now = view.borrow_and_update().clone();
            let _ = window.emit(EVENT, now);
        }
    });
    tauri::async_runtime::spawn(async move { host.resume().await });
}

/// The operator did `cmd` in this window: what a device had started and this
/// takes over is no longer the device's.
pub async fn used_here(app: &tauri::AppHandle, cmd: &AppCommand) {
    if let Some(remote) = app.try_state::<Remote>() {
        let host = remote.0.clone();
        host.used_here(cmd).await;
    }
}

type Answer<T> = Result<T, String>;

/// `None` while there is no service: start-up failed, or is not done.
#[tauri::command]
pub fn remote_status(app: tauri::AppHandle, _shell: State<'_, Shell>) -> Option<HostView> {
    app.try_state::<Remote>().map(|r| r.0.view().borrow().clone())
}

#[tauri::command]
pub async fn remote_set(remote: State<'_, Remote>, on: bool, port: u16) -> Answer<()> {
    remote.0.set(Settings { on, port, by_itself: false }).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remote_pair(remote: State<'_, Remote>) -> Answer<()> {
    remote.0.pair().await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remote_pair_stop(remote: State<'_, Remote>) -> Answer<()> {
    remote.0.stop_pairing().await;
    Ok(())
}

/// Let the asking device in at `role`, or `null` for no.
#[tauri::command]
pub async fn remote_answer(remote: State<'_, Remote>, id: String, role: Option<Role>) -> Answer<bool> {
    Ok(remote.0.answer(&id, role).await)
}

#[tauri::command]
pub async fn remote_remove(remote: State<'_, Remote>, id: String) -> Answer<bool> {
    remote.0.remove(&id).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remote_role(remote: State<'_, Remote>, id: String, role: Role) -> Answer<bool> {
    remote.0.set_role(&id, role).await.map_err(|e| e.to_string())
}
