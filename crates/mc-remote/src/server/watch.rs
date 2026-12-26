//! What a device leaves running when it goes silent, and when it stops.

use super::{Inner, Left};
use crate::keys::Fingerprint;
use crate::policy::Role;
use mc_core::app::{AppCommand, AppSnapshot, CommandOk, ModemState, SessionDirection};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

async fn snapshot(inner: &Inner) -> Option<Box<AppSnapshot>> {
    match inner.app.call(AppCommand::Snapshot).await {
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
        let wait = s.left.wait.as_ref().is_some_and(|w| silent(&w.0, inner.timing.gone));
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
        let Left { tune: t, wait: w, .. } = &mut s.left;
        if tune.is_some() {
            *t = None;
        }
        (tune, if wait { w.take() } else { None }, link)
    };
    if tune.is_some() {
        // Off is always allowed, and does nothing when Tune has ended.
        stop(inner, AppCommand::Tune { on: false }, "Tune").await;
    }
    if let Some((_, what, peer)) = wait {
        // Only if what waits is still what the device left there.
        let waits = snapshot(inner).await.and_then(|s| s.tx_wait);
        if waits.is_some_and(|w| w.what == what && w.peer == peer) {
            stop(inner, AppCommand::CancelWait, "what waited for a clear channel").await;
        }
    }
    if let Some(owned) = link {
        let Some(snap) = snapshot(inner).await else { return };
        let ours = |s: &mc_core::app::SessionInfo| s.peer == owned.1 && s.direction == SessionDirection::Outgoing;
        // Still being answered or negotiated: look again.
        if matches!(snap.modem, ModemState::Calling | ModemState::Negotiating) && snap.session.is_none() {
            return;
        }
        if snap.session.as_ref().is_some_and(ours) && snap.modem == ModemState::Connected {
            // The modem sends what it already holds, then ends the link.
            stop(inner, AppCommand::Disconnect, "the link").await;
        }
        let mut s = inner.lock();
        if s.left.link.as_ref() == Some(&owned) {
            s.left.link = None;
        }
    }
}

async fn stop(inner: &Inner, cmd: AppCommand, what: &str) {
    match inner.app.call(cmd).await {
        Ok(_) => inner.note(format!("stopped {what}: the device that started it is gone")),
        Err(e) => tracing::warn!("station service: could not stop {what}: {e}"),
    }
}
