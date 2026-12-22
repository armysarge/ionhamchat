//! The busy detector's settings, as Mercury takes them while running
//! (TNC.md `BUSYTHRESHOLD`, `BUSYHYSTERESIS`, `BUSYDEBOUNCE`, `BUSYHANG`;
//! Rhizomatica/mercury#781). Mercury does not save them: they are sent again
//! after every attach.

use crate::Command;
use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;
use ts_rs::TS;

/// When a channel reads busy, and when it reads clear again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BusySettings {
    /// Busy once the loudest part of the passband is this far over the noise floor.
    pub threshold_db: u8,
    /// Clear only once it has fallen this far under the threshold.
    pub hysteresis_db: u8,
    /// Over the threshold for this long before it reads busy.
    pub debounce_ms: u16,
    /// Under the release level for this long before it reads clear.
    pub hang_ms: u16,
}

/// Mercury's own defaults.
impl Default for BusySettings {
    fn default() -> Self {
        BusySettings { threshold_db: 10, hysteresis_db: 3, debounce_ms: 300, hang_ms: 1500 }
    }
}

impl BusySettings {
    pub const THRESHOLD_DB: RangeInclusive<u8> = 3..=40;
    pub const HYSTERESIS_DB: RangeInclusive<u8> = 0..=20;
    pub const DEBOUNCE_MS: RangeInclusive<u16> = 0..=5000;
    pub const HANG_MS: RangeInclusive<u16> = 0..=10_000;
    /// Mercury refuses a pair whose threshold less hysteresis is under this:
    /// plain noise could then hold BUSY for good.
    pub const RELEASE_MIN_DB: u8 = 6;

    /// The level the channel must fall under to read clear.
    pub fn release_db(&self) -> u8 {
        self.threshold_db.saturating_sub(self.hysteresis_db)
    }

    /// The field Mercury would refuse (its name in the UI contract), and why.
    pub fn problem(&self) -> Option<(&'static str, String)> {
        fn outside<T: PartialOrd + std::fmt::Display>(v: T, r: RangeInclusive<T>, unit: &str) -> Option<String> {
            (!r.contains(&v)).then(|| format!("must be {} to {} {unit}", r.start(), r.end()))
        }
        None.or_else(|| outside(self.threshold_db, Self::THRESHOLD_DB, "dB").map(|e| ("thresholdDb", e)))
            .or_else(|| outside(self.hysteresis_db, Self::HYSTERESIS_DB, "dB").map(|e| ("hysteresisDb", e)))
            .or_else(|| outside(self.debounce_ms, Self::DEBOUNCE_MS, "ms").map(|e| ("debounceMs", e)))
            .or_else(|| outside(self.hang_ms, Self::HANG_MS, "ms").map(|e| ("hangMs", e)))
            .or_else(|| {
                (self.release_db() < Self::RELEASE_MIN_DB).then(|| {
                    ("hysteresisDb", format!("must leave the threshold {} dB or more above it", Self::RELEASE_MIN_DB))
                })
            })
    }

    /// The orders to try the threshold and the hysteresis in, one after the
    /// other until Mercury takes every command of one. It checks each of the
    /// two against the other's present value, which is not known here (an ini
    /// can set any), and a refused command changes nothing:
    ///
    /// 1. the threshold first: right whenever the threshold rises;
    /// 2. the hysteresis first: right whenever it falls;
    /// 3. by way of the highest threshold, which every hysteresis allows: for
    ///    an ini pair that is itself under the release floor.
    pub fn level_orders(&self) -> [Vec<Command>; 3] {
        let (t, h) = (Command::BusyThreshold(self.threshold_db), Command::BusyHysteresis(self.hysteresis_db));
        [
            vec![t.clone(), h.clone()],
            vec![h.clone(), t.clone()],
            vec![Command::BusyThreshold(*Self::THRESHOLD_DB.end()), h, t],
        ]
    }

    /// The two times, which Mercury checks only against their ranges.
    pub fn times(&self) -> [Command; 2] {
        [Command::BusyDebounce(self.debounce_ms), Command::BusyHang(self.hang_ms)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(threshold_db: u8, hysteresis_db: u8) -> BusySettings {
        BusySettings { threshold_db, hysteresis_db, ..Default::default() }
    }

    #[test]
    fn what_mercury_refuses_is_refused_here() {
        assert_eq!(BusySettings::default().problem(), None);
        for ok in [levels(6, 0), levels(9, 3), levels(40, 20), levels(26, 20)] {
            assert_eq!(ok.problem(), None, "{ok:?}");
        }
        for (bad, field) in [
            (levels(2, 0), "thresholdDb"),
            (levels(41, 3), "thresholdDb"),
            (levels(40, 21), "hysteresisDb"),
            (levels(8, 3), "hysteresisDb"),
            (levels(5, 0), "hysteresisDb"),
            (BusySettings { debounce_ms: 5001, ..Default::default() }, "debounceMs"),
            (BusySettings { hang_ms: 10_001, ..Default::default() }, "hangMs"),
        ] {
            assert_eq!(bad.problem().map(|p| p.0), Some(field), "{bad:?}");
        }
    }

    /// Every pair Mercury can hold, to every pair it takes: one of the orders
    /// always arrives, by Mercury's own rule.
    #[test]
    fn the_levels_arrive_from_any_pair() {
        let release_ok = |t: u8, h: u8| i16::from(t) - i16::from(h) >= 6;
        for (t0, h0) in (3..=40).flat_map(|t| (0..=20).map(move |h| (t, h))) {
            for want in (3..=40).flat_map(|t| (0..=20).map(move |h| levels(t, h))).filter(|s| s.problem().is_none()) {
                let (mut t, mut h) = (t0, h0);
                let arrived = want.level_orders().iter().any(|order| {
                    order.iter().all(|c| match *c {
                        Command::BusyThreshold(v) if release_ok(v, h) => {
                            t = v;
                            true
                        }
                        Command::BusyHysteresis(v) if release_ok(t, v) => {
                            h = v;
                            true
                        }
                        _ => false,
                    })
                });
                assert!(arrived && (t, h) == (want.threshold_db, want.hysteresis_db), "{t0}/{h0} to {want:?}");
            }
        }
    }
}
