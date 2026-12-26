//! What a device leaves running when it goes silent, and when it stops.

use super::{Handover, Inner, Wait};
use crate::keys::Fingerprint;
use crate::policy::Role;
use mc_core::app::{AppCommand, AppHandle, AppSnapshot, CommandOk, ModemState, SessionDirection};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

async fn snapshot(app: &AppHandle) -> Option<Box<AppSnapshot>> {
    match app.call(AppCommand::Snapshot).await {
        Ok(CommandOk::Snapshot(s)) => Some(Box::new(s)),
        _ => None,
    }
}

/// Look every quarter of a beat, for as long as the service runs.
pub(super) async fn watch(inner: Arc<Inner>) {
    let every = (inner.timing.beat / 4).max(Duration::from_millis(10));
    loop {
        tokio::time::sleep(every).await;
        look(&inner).await;
    }
}

/// Tell the app when the last device that may operate has been gone for as
/// long as a link would be left up, and when one is there again.
fn mind_the_operator(inner: &Inner) {
    let mut s = inner.lock();
    let now = Instant::now();
    let there = s
        .devices
        .list()
        .iter()
        .filter(|d| d.role >= Role::Operate)
        .any(|d| Fingerprint::from_hex(&d.id).is_some_and(|id| s.silent(&id, now) < inner.timing.unattended));
    if s.unattended == Some(!there) || inner.app.set_unattended(!there).is_err() {
        return;
    }
    let before = s.unattended.replace(!there);
    drop(s);
    match (before, there) {
        (_, true) => inner.note("somebody is there: answering calls and beacons as set".into()),
        (Some(_), false) => inner.note("nobody is there: answers no calls and sends no beacons".into()),
        (None, false) => {}
    }
}

async fn look(inner: &Inner) {
    if inner.needs_operator {
        mind_the_operator(inner);
    }
    let (tune, wait, link) = {
        let mut s = inner.lock();
        let now = Instant::now();
        // The pairing code runs out by itself: the screen says so.
        inner.publish(&s);
        let silent = |id: &Fingerprint, limit| s.silent(id, now) >= limit;
        let tune = s.left.tune.filter(|d| silent(d, inner.timing.tune));
        let wait = s.left.wait.clone().filter(|w| silent(&w.0, inner.timing.gone));
        let link = s.left.link.as_ref().is_some_and(|l| silent(&l.0, inner.timing.gone));
        // Another device that may operate is there: the link is its now.
        let heir = link.then(|| {
            s.devices
                .list()
                .iter()
                .filter(|d| d.role >= Role::Operate)
                .filter_map(|d| Fingerprint::from_hex(&d.id))
                .find(|d| s.conns.contains_key(d) && !silent(d, inner.timing.gone))
        });
        let link = match heir.flatten() {
            Some(heir) => {
                if let Some(l) = s.left.link.as_mut() {
                    l.0 = heir;
                }
                None
            }
            None => s.left.link.clone().filter(|l| s.silent(&l.0, now) >= inner.timing.unattended),
        };
        (tune, wait, link)
    };
    // Each is forgotten only once it has stopped: otherwise the next look tries
    // again. A device that came back meanwhile keeps what it started.
    if let Some(d) = tune {
        if stop_tune(&inner.app).await {
            let mut s = inner.lock();
            if s.left.tune == Some(d) && s.silent(&d, Instant::now()) >= inner.timing.tune {
                s.left.tune = None;
            }
        }
    }
    if let Some(w) = wait {
        if stop_wait(&inner.app, &w).await {
            let mut s = inner.lock();
            if s.left.wait.as_ref() == Some(&w) && s.silent(&w.0, Instant::now()) >= inner.timing.gone {
                s.left.wait = None;
            }
        }
    }
    if let Some(owned) = link {
        if stop_link(&inner.app, &owned.1).await {
            let mut s = inner.lock();
            if s.left.link.as_ref() == Some(&owned) {
                s.left.link = None;
            }
        }
    }
}

/// Stop Tune. `false`: it may still be on.
async fn stop_tune(app: &AppHandle) -> bool {
    // Off is always allowed, and does nothing when Tune has ended.
    stop(app, AppCommand::Tune { on: false }, "Tune").await || snapshot(app).await.is_some_and(|s| !s.tune.active)
}

/// Drop what a device left waiting, if that is still what waits. `false`: it
/// may still go out.
async fn stop_wait(app: &AppHandle, (_, what, peer): &Wait) -> bool {
    let Some(snap) = snapshot(app).await else { return false };
    if !snap.tx_wait.is_some_and(|w| w.what == *what && w.peer == *peer) {
        return true;
    }
    stop(app, AppCommand::CancelWait, "what waited for a clear channel").await
}

/// End the link to `peer` that a device started, if it is still up. `false`:
/// it is, or is still being made.
async fn stop_link(app: &AppHandle, peer: &str) -> bool {
    let Some(snap) = snapshot(app).await else { return false };
    if matches!(snap.modem, ModemState::Calling | ModemState::Negotiating) && snap.session.is_none() {
        return false;
    }
    let ours = |s: &mc_core::app::SessionInfo| s.peer == peer && s.direction == SessionDirection::Outgoing;
    if !snap.session.as_ref().is_some_and(ours) || snap.modem != ModemState::Connected {
        return true;
    }
    // The modem sends what it already holds, then ends the link.
    stop(app, AppCommand::Disconnect, "the link").await
}

async fn stop(app: &AppHandle, cmd: AppCommand, what: &str) -> bool {
    match app.call(cmd).await {
        Ok(_) => {
            if let Err(e) = app.note_remote(format!("stopped {what}: the device that started it is gone")) {
                tracing::warn!("activity log: {e}");
            }
            true
        }
        Err(e) => {
            tracing::warn!("station service: could not stop {what}: {e}");
            false
        }
    }
}

impl Handover {
    /// Remote access has been switched off: stop Tune and what waits. A link
    /// or a call ends too when nobody is at the station to take it over.
    pub async fn stop(self, attended: bool) {
        if self.left.tune.is_some() {
            stop_tune(&self.app).await;
        }
        if let Some(w) = &self.left.wait {
            stop_wait(&self.app, w).await;
        }
        if let Some((_, peer)) = self.left.link.filter(|_| !attended) {
            if !stop_link(&self.app, &peer).await {
                stop(&self.app, AppCommand::Abort, "the call").await;
            }
        }
    }
}
