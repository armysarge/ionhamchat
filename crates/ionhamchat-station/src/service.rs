//! `ionhamchat-station run`: the station and its network service, until the
//! system says stop. Started by systemd (packaging/station).

use crate::control;
use mc_core::app::{spawn_app, AppCommand, AppOptions};
use mc_core::bundle::Bundle;
use mc_core::startup::{self, Prepared};
use mc_remote::host::{Host, Settings};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::signal::unix::{signal, SignalKind};

/// The desktop app's folder: its endpoint locks are shared, so that both on
/// one computer never use the same modem.
const DESKTOP: &str = "org.mercurychat.desktop";
const MODEM_DIR: &str = "/usr/lib/ionhamchat-station";
/// How long the end waits for the station to stop what it started.
const SHUTDOWN_WITHIN: Duration = Duration::from_secs(10);

pub type Outcome = Result<(), String>;

fn user_data() -> Result<PathBuf, String> {
    let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_DATA_HOME")
        .or_else(|| absolute("HOME").map(|h| h.join(".local/share")))
        .ok_or_else(|| "HOME is not set, so there is no place for the station's data".into())
}

/// Where the station's data is. `MC_DATA_DIR` gives a test its own, as in the
/// desktop app.
pub fn data_root() -> Result<PathBuf, String> {
    match std::env::var_os("MC_DATA_DIR") {
        Some(d) => Ok(d.into()),
        None => Ok(user_data()?.join("ionhamchat-station")),
    }
}

/// The built-in modem's programs, checked against the manifest compiled in. A
/// debug build may use a lab bundle named by `MC_BUNDLE_DIR`.
pub fn bundle() -> Option<Bundle> {
    let manifest = include_str!(concat!(env!("OUT_DIR"), "/bundle-manifest.txt"));
    let build = include_str!(concat!(env!("OUT_DIR"), "/bundle-build.txt"));
    Bundle::shipped(MODEM_DIR.into(), manifest, build).or_else(|| {
        let lab = std::env::var_os("MC_BUNDLE_DIR").filter(|_| cfg!(debug_assertions))?;
        Bundle::from_dir(lab.into()).map_err(|e| eprintln!("MC_BUNDLE_DIR: {e}")).ok()
    })
}

fn options(root: &Path, locks: PathBuf) -> AppOptions {
    AppOptions {
        bundle: bundle(),
        sim_root: Some(root.to_path_buf()),
        stations_root: Some(root.join("stations")),
        logs_dir: Some(root.join("logs")),
        locks_dir: Some(locks),
        sim_peer_broadcasts: true,
        sim_rig: true,
        sound_inputs: Some(mc_sound::inputs()),
        psk_endpoint: mc_core::psk::endpoint(),
        // Until a device that may operate is there, or the owner allows it.
        unattended: true,
        ..AppOptions::default()
    }
}

pub async fn run() -> Outcome {
    let root = data_root()?;
    let Prepared { root, store, log: _log, lock: _lock, .. } = startup::prepare(&root).map_err(|e| e.to_string())?;
    let locks = user_data()?.join(DESKTOP).join("locks");
    std::fs::create_dir_all(&locks).map_err(|e| format!("{}: {e}", locks.display()))?;
    let core = spawn_app(store, options(&root, locks));
    let host = Host::new(core.clone(), root.join("remote"), env!("CARGO_PKG_VERSION").into()).windowless();
    let host = Arc::new(host);
    // The network service is the only way in, so it is always on.
    let settings = Settings { on: true, ..host.settings().await };
    host.set(settings).await.map_err(|e| e.to_string())?;
    let shown = host.view().borrow().clone();
    match &shown.error {
        // Still running: `ionhamchat-station port` can choose another one.
        Some(e) => eprintln!("the network service did not start: {e}"),
        None => println!("The station answers on port {}. To add a device: ionhamchat-station pair", shown.port),
    }
    let control = control::listen(&root, host.clone()).map_err(|e| format!("cannot listen for commands: {e}"))?;

    let mut end = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    tokio::select! {
        _ = end.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    control.stop();
    if tokio::time::timeout(SHUTDOWN_WITHIN, core.call(AppCommand::Shutdown)).await.is_err() {
        return Err(format!("the station did not stop within {} s", SHUTDOWN_WITHIN.as_secs()));
    }
    Ok(())
}
