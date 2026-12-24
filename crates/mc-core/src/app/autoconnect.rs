//! Calling a station by itself when it is next heard, to deliver what is
//! queued for it (24 Dec 2026). The operator arms it for one station at a
//! time. As with beacons, it is armed for this run only: a start, another
//! station or a recovery leaves it off (RF-02).
//!
//! This holds what is armed and when the next step is due; the actor's side,
//! which knows the modem and the queue, is in `service/autoconnect.rs`.

use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Duration;
use tokio::time::Instant;
use ts_rs::TS;

/// Calls made by itself to one station before it stops trying. What is heard
/// from the air starts them, and that cannot be trusted, so they are few.
pub const MAX_CALLS: u32 = 3;

/// Its waits. Tests shorten them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoConnectTiming {
    /// After hearing the station, before calling it: it has to finish
    /// sending, and ...
    pub delay: Duration,
    /// ... up to this much more, at random, so that several stations that
    /// heard it do not all call at once.
    pub spread: Duration,
    /// The least time between two calls to the same station.
    pub retry: Duration,
    /// A link it made is ended once nothing has passed on it for this long.
    pub quiet: Duration,
}

impl Default for AutoConnectTiming {
    fn default() -> Self {
        AutoConnectTiming {
            delay: Duration::from_secs(3),
            spread: Duration::from_secs(7),
            retry: Duration::from_secs(10 * 60),
            quiet: Duration::from_secs(2 * 60),
        }
    }
}

/// A station to call when it is heard, as the window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AutoConnectStation {
    pub peer: String,
    /// Calls made to it by itself since it was armed.
    pub calls: u32,
    /// It stops after this many.
    pub max_calls: u32,
    /// That many calls did not deliver what is queued: it is off again.
    pub gave_up: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct Armed {
    calls: u32,
    last_call: Option<Instant>,
    gave_up: bool,
}

/// A link this made, until the operator joins in.
#[derive(Debug, Clone, Copy)]
struct OwnLink {
    last_traffic: Instant,
}

#[derive(Debug, Default)]
pub struct AutoConnect {
    timing: AutoConnectTiming,
    stations: BTreeMap<String, Armed>,
    /// The station heard, and when to call it.
    due: Option<(String, Instant)>,
    /// The station being called by itself.
    calling: Option<String>,
    link: Option<OwnLink>,
}

impl AutoConnect {
    pub fn new(timing: AutoConnectTiming) -> AutoConnect {
        AutoConnect { timing, ..AutoConnect::default() }
    }

    pub fn view(&self) -> Vec<AutoConnectStation> {
        let one = |(peer, a): (&String, &Armed)| AutoConnectStation {
            peer: peer.clone(),
            calls: a.calls,
            max_calls: MAX_CALLS,
            gave_up: a.gave_up,
        };
        self.stations.iter().map(one).collect()
    }

    pub fn armed(&self, peer: &str) -> bool {
        self.stations.get(peer).is_some_and(|a| !a.gave_up)
    }

    /// Arm `peer`, afresh if it had given up; one already armed keeps its count.
    pub fn arm(&mut self, peer: &str) {
        if !self.armed(peer) {
            self.stations.insert(peer.to_string(), Armed::default());
        }
    }

    pub fn disarm(&mut self, peer: &str) {
        self.stations.remove(peer);
        if self.due.as_ref().is_some_and(|(p, _)| p == peer) {
            self.due = None;
        }
    }

    /// Everything off. True if anything was armed.
    pub fn clear(&mut self) -> bool {
        let any = self.stations.values().any(|a| !a.gave_up);
        *self = AutoConnect::new(self.timing);
        any
    }

    /// `peer` was heard: call it soon, if it is armed, was not called just
    /// before, and no other station is to be called. `u`, in [0, 1), places
    /// the call within the spread. True if a call is now due.
    pub fn heard(&mut self, peer: &str, now: Instant, u: f64) -> bool {
        let Some(a) = self.stations.get(peer).filter(|a| !a.gave_up) else { return false };
        if self.due.is_some() || a.last_call.is_some_and(|at| now < at + self.timing.retry) {
            return false;
        }
        let wait = self.timing.delay + self.timing.spread.mul_f64(u.clamp(0.0, 1.0));
        self.due = Some((peer.to_string(), now + wait));
        true
    }

    /// The station to call, once its time has come.
    pub fn take_due(&mut self, now: Instant) -> Option<String> {
        self.due.take_if(|(_, at)| *at <= now).map(|(peer, _)| peer)
    }

    /// A call to `peer` was started by itself.
    pub fn call_started(&mut self, peer: &str, now: Instant) {
        self.calling = Some(peer.to_string());
        if let Some(a) = self.stations.get_mut(peer) {
            a.last_call = Some(now);
        }
    }

    /// The modem took the call. One that never got a clear channel does not count.
    pub fn call_taken(&mut self) {
        if let Some(a) = self.calling.as_ref().and_then(|p| self.stations.get_mut(p)) {
            a.calls += 1;
        }
    }

    pub fn calling(&self) -> Option<&str> {
        self.calling.as_deref()
    }

    /// The modem is idle again: a call that made no link is over. The station
    /// it gave up on, if this was the last call.
    pub fn call_over(&mut self) -> Option<String> {
        let peer = self.calling.take()?;
        self.give_up_if_spent(&peer).then_some(peer)
    }

    fn give_up_if_spent(&mut self, peer: &str) -> bool {
        match self.stations.get_mut(peer) {
            Some(a) if !a.gave_up && a.calls >= MAX_CALLS => {
                a.gave_up = true;
                true
            }
            _ => false,
        }
    }

    /// A session with `peer` began.
    pub fn linked(&mut self, peer: &str, outgoing: bool, now: Instant) {
        self.due = None;
        let own = self.calling.take().is_some_and(|p| outgoing && p == peer);
        self.link = own.then_some(OwnLink { last_traffic: now });
    }

    /// The session with `peer` ended, with `queued` messages still not sent.
    /// The station it gave up on, if any.
    pub fn unlinked(&mut self, peer: &str, queued: bool) -> Option<String> {
        self.link = None;
        if !queued {
            self.disarm(peer);
            return None;
        }
        self.give_up_if_spent(peer).then(|| peer.to_string())
    }

    /// Something passed on the link.
    pub fn traffic(&mut self, now: Instant) {
        if let Some(l) = &mut self.link {
            l.last_traffic = now;
        }
    }

    /// The operator wrote or sent something: the link is theirs to end.
    pub fn operator_joined(&mut self) {
        self.link = None;
    }

    /// Whether the link it made has been quiet long enough to end.
    pub fn quiet(&self, now: Instant) -> bool {
        self.link.is_some_and(|l| l.last_traffic + self.timing.quiet <= now)
    }

    /// When there is something to do next.
    pub fn wake(&self) -> Option<Instant> {
        let due = self.due.as_ref().map(|(_, at)| *at);
        let quiet = self.link.map(|l| l.last_traffic + self.timing.quiet);
        [due, quiet].into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: &str = "ZS6PEER";

    fn armed() -> (AutoConnect, Instant) {
        let mut a = AutoConnect::default();
        let now = Instant::now();
        a.arm(PEER);
        (a, now)
    }

    #[test]
    fn only_an_armed_station_is_called_and_not_at_once() {
        let (mut a, now) = armed();
        assert!(!a.heard("ZS1ABC", now, 0.0));
        assert!(a.heard(PEER, now, 0.0));
        assert_eq!(a.take_due(now), None, "it is still sending");
        assert_eq!(a.take_due(now + Duration::from_secs(3)).as_deref(), Some(PEER));
        assert_eq!(a.take_due(now + Duration::from_secs(60)), None, "once");
    }

    #[test]
    fn the_random_part_stays_within_the_spread() {
        for (u, secs) in [(0.0, 3), (1.0, 10), (7.0, 10)] {
            let (mut a, now) = armed();
            a.heard(PEER, now, u);
            assert_eq!(a.wake(), Some(now + Duration::from_secs(secs)), "{u}");
        }
    }

    #[test]
    fn calls_are_spaced_and_stop_after_the_last() {
        let (mut a, mut now) = armed();
        for n in 1..=MAX_CALLS {
            assert!(a.heard(PEER, now, 0.0), "call {n}");
            now += Duration::from_secs(3);
            assert!(a.take_due(now).is_some());
            a.call_started(PEER, now);
            a.call_taken();
            assert_eq!(a.call_over().is_some(), n == MAX_CALLS);
            assert!(!a.heard(PEER, now + Duration::from_secs(599), 0.0), "too soon after call {n}");
            now += Duration::from_secs(600);
        }
        assert!(!a.armed(PEER) && !a.heard(PEER, now, 0.0));
        let v = &a.view()[0];
        assert_eq!((v.calls, v.max_calls, v.gave_up), (3, 3, true));
        a.arm(PEER);
        assert!(a.heard(PEER, now, 0.0), "armed again, it starts afresh");
    }

    #[test]
    fn a_call_that_never_went_out_does_not_count() {
        let (mut a, now) = armed();
        a.call_started(PEER, now);
        assert_eq!(a.call_over(), None);
        assert_eq!(a.view()[0].calls, 0);
    }

    #[test]
    fn it_ends_once_everything_went_and_not_before() {
        let (mut a, now) = armed();
        a.linked(PEER, false, now);
        a.unlinked(PEER, true);
        assert!(a.armed(PEER), "some are still queued");
        a.linked(PEER, false, now);
        a.unlinked(PEER, false);
        assert!(a.view().is_empty());
    }

    #[test]
    fn only_its_own_quiet_link_is_ended() {
        let two = Duration::from_secs(120);
        let (mut a, now) = armed();
        a.linked(PEER, true, now);
        assert!(!a.quiet(now + two), "the operator's own call");

        a.call_started(PEER, now);
        a.linked(PEER, true, now);
        a.traffic(now + Duration::from_secs(60));
        assert!(!a.quiet(now + two));
        assert!(a.quiet(now + Duration::from_secs(180)));
        a.operator_joined();
        assert!(!a.quiet(now + Duration::from_secs(600)));
    }

    #[test]
    fn disarming_drops_a_call_that_is_due() {
        let (mut a, now) = armed();
        a.heard(PEER, now, 0.0);
        a.disarm(PEER);
        assert_eq!(a.wake(), None);
        a.arm(PEER);
        a.heard(PEER, now, 0.0);
        assert!(a.clear());
        assert_eq!((a.wake(), a.view().len()), (None, 0));
        assert!(!a.clear());
    }
}
