//! Busy detector calibration: how loud this station's noise gets, and the
//! busy settings that suit it.
//!
//! Mercury reports only BUSY ON and OFF, not the levels behind them, so
//! [`Meter`] measures the spectrum Mercury publishes for the waterfall the way
//! Mercury's detector does (modem/channel_busy.c: 150 Hz bands over 300 to
//! 2700 Hz, a noise floor tracked from the lower-quartile band). [`suggest`]
//! then plays the measured noise back against the detector's rules and picks
//! the lowest settings under which it neither reads busy nor holds a busy
//! channel. Both are pure; [`run`] feeds them from the live spectrum.

use mercury_adapter::telemetry::Spectrum;
use mercury_adapter::BusySettings;
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use ts_rs::TS;

const PASSBAND_HZ: (i32, i32) = (300, 2700);
const BAND_HZ: f32 = 150.0;
/// Quieter than this is no audio at all, never a noise floor.
const SILENCE_DB: f32 = -180.0;
/// The floor follows a lower reading fast and a higher one slowly.
const FLOOR_FALL: f32 = 0.20;
const FLOOR_RISE: f32 = 0.003;

/// Mercury's default release level: never suggested lower.
const RELEASE_MIN: u8 = 7;
/// The least hysteresis suggested, Mercury's default.
const HYSTERESIS_MIN: u8 = 3;
/// Noise alone must let a busy channel clear within this long.
const CLEARS_WITHIN_MS: u64 = 5000;
/// The hang times tried, Mercury's default first. A shorter one is taken only
/// where it lowers the release level by [`HANG_GAIN`] dB: noise that crashes
/// too often to be quiet for the whole of a longer one.
const HANGS_MS: [u16; 3] = [1500, 1000, 500];
const HANG_GAIN: u8 = 3;
/// Something this far over the noise for this long was probably a signal.
const STEADY: (f32, u64) = (10.0, 2000);

/// One look at the channel: when (ms), and how far its loudest band was over the floor (dB).
type Sample = (u64, f32);

/// The passband's mean level in each [`BAND_HZ`] band (dB), quietest first;
/// `None` for a spectrum without a usable passband.
fn bands(s: &Spectrum) -> Option<Vec<f32>> {
    let bins = &s.bins;
    let hz_per_bin = f32::from(s.sample_rate / 2) / bins.len() as f32;
    if bins.is_empty() || hz_per_bin <= 0.0 {
        return None;
    }
    let bin = |hz: i32| ((hz as f32 / hz_per_bin) as usize).min(bins.len() - 1);
    let (lo, hi) = (bin(PASSBAND_HZ.0), bin(PASSBAND_HZ.1));
    if hi <= lo {
        return None;
    }
    let width = ((BAND_HZ / hz_per_bin + 0.5) as usize).max(1);
    let mut bands: Vec<f32> = bins[lo..=hi]
        .chunks(width)
        .map(|b| {
            let power: f64 = b.iter().map(|db| 10f64.powf(f64::from(*db) / 10.0)).sum();
            (10.0 * (power / b.len() as f64 + 1e-30).log10()) as f32
        })
        .collect();
    bands.sort_by(f32::total_cmp);
    Some(bands)
}

/// Whether a spectrum holds no sound at all; an unusable one does not say.
pub(super) fn is_silent(s: &Spectrum) -> bool {
    bands(s).and_then(|b| b.last().copied()).is_some_and(|peak| peak < SILENCE_DB)
}

/// The passband's level over its noise floor, as Mercury's detector sees it.
#[derive(Debug, Default)]
pub struct Meter {
    floor: Option<f32>,
}

impl Meter {
    /// The loudest band's height over the noise floor; `None` for a spectrum
    /// that holds no audio.
    pub fn excess(&mut self, s: &Spectrum) -> Option<f32> {
        let bands = bands(s)?;
        let (peak, quartile) = (*bands.last()?, bands[bands.len() / 4]);
        if !peak.is_finite() || peak < SILENCE_DB {
            return None;
        }
        let floor = match self.floor {
            None => quartile,
            Some(f) if quartile < f => f + FLOOR_FALL * (quartile - f),
            Some(f) => f + FLOOR_RISE * (quartile - f),
        };
        self.floor = Some(floor);
        Some(peak - floor)
    }
}

/// Whether a channel reading busy at any of these moments would clear in time
/// under `release` dB held for `hang` ms.
fn clears(noise: &[Sample], release: u8, hang: u16) -> bool {
    let end = noise.last().map_or(0, |s| s.0);
    // Backwards: `quiet_end` is the end of the quiet run a sample is in, and
    // `next` the moment a hang starting there or later is over.
    let (mut quiet_end, mut next) = (None, None);
    let mut judged = false;
    for &(t, excess) in noise.iter().rev() {
        if excess < f32::from(release) {
            let until = *quiet_end.get_or_insert(t);
            if until - t >= u64::from(hang) {
                next = Some(t + u64::from(hang));
            }
        } else {
            quiet_end = None;
        }
        // Too near the end of the measurement to tell.
        if t + CLEARS_WITHIN_MS <= end {
            judged = true;
            if next.is_none_or(|n| n - t > CLEARS_WITHIN_MS) {
                return false;
            }
        }
    }
    judged || noise.iter().all(|s| s.1 < f32::from(release))
}

/// How long the level stayed at `db` or more, at its longest (ms); `None` if
/// it never reached it.
fn longest_at(noise: &[Sample], db: f32) -> Option<u64> {
    let (mut since, mut longest) = (None, None);
    for &(t, excess) in noise {
        if excess >= db {
            longest = longest.max(Some(t - *since.get_or_insert(t)));
        } else {
            since = None;
        }
    }
    longest
}

/// The settings for the noise measured, `debounce_ms` as the operator has it.
fn suggest(noise: &[Sample], debounce_ms: u16) -> BusySettings {
    let (max_t, max_h) = (*BusySettings::THRESHOLD_DB.end(), *BusySettings::HYSTERESIS_DB.end());
    let highest = max_t - HYSTERESIS_MIN;
    // One dB of margin: the measurement is only a minute of the channel.
    let release = |hang| (RELEASE_MIN..highest).find(|r| clears(noise, r - 1, hang)).unwrap_or(highest);
    let (mut hang_ms, mut release_db) = (HANGS_MS[0], release(HANGS_MS[0]));
    for h in &HANGS_MS[1..] {
        let r = release(*h);
        if r + HANG_GAIN <= release_db {
            (hang_ms, release_db) = (*h, r);
        }
    }
    let reads_busy = |t: u8| longest_at(noise, f32::from(t)).is_some_and(|ms| ms >= u64::from(debounce_ms));
    let quiet_at = (release_db..max_t).find(|t| !reads_busy(*t)).unwrap_or(max_t);
    let threshold_db = (quiet_at + 1).max(release_db + HYSTERESIS_MIN).min(max_t);
    let hysteresis_db = (threshold_db - release_db).min(max_h);
    BusySettings { threshold_db, hysteresis_db, debounce_ms, hang_ms }
}

/// How long a calibration takes. Tests shorten it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusyCalTiming {
    /// The noise floor settles first.
    pub settle: Duration,
    pub measure: Duration,
    /// Without a usable spectrum for this long, it gives up.
    pub stall: Duration,
}

impl Default for BusyCalTiming {
    fn default() -> Self {
        BusyCalTiming {
            settle: Duration::from_secs(10),
            measure: Duration::from_secs(50),
            stall: Duration::from_secs(5),
        }
    }
}

/// Why a calibration gave no suggestion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BusyCalFailure {
    /// Mercury sends no spectrum (its UI link is off, or was lost).
    NoSpectrum,
    /// The spectrum holds no sound at all.
    NoAudio,
    /// This station transmitted, called or was called meanwhile.
    Interrupted,
}

/// A calibration, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum BusyCalibration {
    Measuring {
        percent: u8,
    },
    /// Nothing is changed until the operator takes the suggestion.
    Done {
        suggestion: BusySettings,
        /// What the noise stayed under 99% of the time, dB over its floor.
        noise_db: u8,
        /// Something stayed well over the noise: perhaps a station, whose
        /// signal the suggestion then takes for noise.
        steady: bool,
    },
    Failed {
        reason: BusyCalFailure,
    },
}

/// The busy detector's settings and calibration, as the UI shows them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BusyTuningView {
    /// The active profile's settings; Mercury's defaults while it has none.
    pub settings: BusySettings,
    /// The profile has settings of its own. Without, none are sent and the
    /// modem keeps those it started with.
    pub saved: bool,
    /// Whether the modem took them; `null` until it has answered.
    pub taken: Option<bool>,
    /// The calibration under way or last made; `null` for none.
    pub calibration: Option<BusyCalibration>,
}

fn result(noise: &[Sample], debounce_ms: u16) -> BusyCalibration {
    let mut levels: Vec<f32> = noise.iter().map(|s| s.1).collect();
    levels.sort_by(f32::total_cmp);
    let p99 = levels.get((levels.len() * 99 / 100).min(levels.len().saturating_sub(1))).copied().unwrap_or(0.0);
    BusyCalibration::Done {
        suggestion: suggest(noise, debounce_ms),
        noise_db: p99.ceil().clamp(0.0, 99.0) as u8,
        steady: longest_at(noise, STEADY.0).is_some_and(|ms| ms >= STEADY.1),
    }
}

/// Measure the live spectrum and report progress, then the outcome (the last
/// message). `out` is for this run alone.
pub(super) async fn run(
    mut spectra: watch::Receiver<Option<Arc<Spectrum>>>,
    timing: BusyCalTiming,
    debounce_ms: u16,
    out: mpsc::Sender<BusyCalibration>,
) {
    let mut meter = Meter::default();
    let mut noise: Vec<Sample> = Vec::new();
    let mut started: Option<Instant> = None;
    let mut silent = false;
    let mut shown = 0;
    let mut stalls = Instant::now() + timing.stall;
    // The picture held from before may be old: only new ones count.
    spectra.borrow_and_update();
    let outcome = loop {
        let failed = |silent| BusyCalibration::Failed {
            reason: if silent { BusyCalFailure::NoAudio } else { BusyCalFailure::NoSpectrum },
        };
        match tokio::time::timeout_at(stalls, spectra.changed()).await {
            Err(_) => break failed(silent),
            Ok(Err(_)) => break failed(false),
            Ok(Ok(())) => {}
        }
        let Some(frame) = spectra.borrow_and_update().clone() else {
            silent = false;
            continue;
        };
        let Some(excess) = meter.excess(&frame) else {
            silent = true;
            continue;
        };
        let now = Instant::now();
        stalls = now + timing.stall;
        silent = false;
        let elapsed = now - *started.get_or_insert(now);
        if elapsed >= timing.settle {
            noise.push(((elapsed - timing.settle).as_millis() as u64, excess));
        }
        let total = timing.settle + timing.measure;
        if elapsed >= total {
            break result(&noise, debounce_ms);
        }
        let percent = (elapsed.as_secs_f64() / total.as_secs_f64() * 100.0) as u8;
        if percent >= shown + 2 {
            shown = percent;
            let _ = out.try_send(BusyCalibration::Measuring { percent });
        }
    };
    let _ = out.send(outcome).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::StdRng;
    use rand::{Rng, SeedableRng};

    const FRAME_MS: u64 = 50;

    /// Mercury's own test noise (tests/modem/test_channel_busy.c): each
    /// 150 Hz band wanders around -100 dB with a 1.5 dB spread.
    fn noise_frame(rng: &mut StdRng) -> Spectrum {
        let mut bins = vec![-100.0f32; 512];
        for band in bins[38..].chunks_mut(19) {
            let (u, v): (f64, f64) = (rng.random_range(1e-9..1.0), rng.random());
            let g = (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos();
            band.fill(-100.0 + (1.5 * g) as f32);
        }
        Spectrum { fft_size: 512, sample_rate: 8000, bins }
    }

    /// `secs` of noise after 10 s to settle; `add` may put something on each frame.
    fn measured(seed: u64, secs: u64, mut add: impl FnMut(u64, &mut Spectrum)) -> Vec<Sample> {
        let mut rng = StdRng::seed_from_u64(seed);
        let mut m = Meter::default();
        let mut out = vec![];
        for t in (0..(secs + 10) * 1000).step_by(FRAME_MS as usize) {
            let mut f = noise_frame(&mut rng);
            add(t, &mut f);
            let e = m.excess(&f).unwrap();
            if t >= 10_000 {
                out.push((t - 10_000, e));
            }
        }
        out
    }

    /// Mercury's state machine (channel_busy_update) over measured noise,
    /// forced busy at the start or not: (went busy, last moment it was busy).
    fn detector(noise: &[Sample], s: &BusySettings, mut busy: bool) -> (bool, Option<u64>) {
        let (mut above, mut below, mut went, mut last) = (None, None, false, None);
        for &(t, e) in noise {
            if !busy {
                if e >= f32::from(s.threshold_db) {
                    if t - *above.get_or_insert(t) >= u64::from(s.debounce_ms) {
                        (busy, went, below) = (true, true, None);
                    }
                } else {
                    above = None;
                }
            } else if e < f32::from(s.release_db()) {
                if t - *below.get_or_insert(t) >= u64::from(s.hang_ms) {
                    (busy, above) = (false, None);
                }
            } else {
                below = None;
            }
            if busy {
                last = Some(t);
            }
        }
        (went, last)
    }

    fn raise(f: &mut Spectrum, db: f32) {
        f.bins[150..170].fill(-100.0 + db);
    }

    #[test]
    fn plain_noise_peaks_where_mercury_measures_it() {
        for seed in 1..=8 {
            let n = measured(seed, 50, |_, _| {});
            let mean = n.iter().map(|s| s.1).sum::<f32>() / n.len() as f32;
            assert!((3.0..=5.0).contains(&mean), "seed {seed}: {mean}");
        }
    }

    #[test]
    fn silence_and_an_unusable_spectrum_are_no_reading() {
        let mut m = Meter::default();
        let f = |level: f32, rate| Spectrum { fft_size: 64, sample_rate: rate, bins: vec![level; 64] };
        assert_eq!(m.excess(&f(-232.0, 8000)), None);
        assert_eq!(m.excess(&f(-100.0, 0)), None);
        assert_eq!(m.excess(&f(f32::MAX, 8000)), None);
        assert!(m.excess(&f(-100.0, 8000)).unwrap().abs() < 0.01, "the silence never reached the floor");
    }

    /// Plain noise needs no more than Mercury's defaults, give or take a dB,
    /// and other noise of the same kind then behaves: never busy, and clear
    /// again soon after a signal.
    #[test]
    fn plain_noise_suggests_about_the_defaults() {
        for seed in 1..=8 {
            let s = suggest(&measured(seed, 50, |_, _| {}), 300);
            assert_eq!(s.problem(), None);
            assert!((10..=12).contains(&s.threshold_db) && s.hysteresis_db == 3 && s.hang_ms == 1500, "{s:?}");
            let other = measured(seed + 100, 120, |_, _| {});
            assert!(!detector(&other, &s, false).0, "{s:?} reads plain noise as busy");
            assert!(detector(&other, &s, true).1.unwrap() <= 10_000, "{s:?} holds busy");
        }
    }

    /// A carrier that is always there: over it, not deaf to all else.
    #[test]
    fn a_constant_carrier_is_cleared_by_the_threshold() {
        let n = measured(3, 50, |_, f| raise(f, 15.0));
        let s = suggest(&n, 300);
        assert!((18..=24).contains(&s.threshold_db), "{s:?}");
        assert_eq!(s.problem(), None);
        assert!(!detector(&n, &s, false).0);
        assert!(detector(&n, &s, true).1.unwrap() <= 5000);
        assert!(matches!(result(&n, 300), BusyCalibration::Done { steady: true, .. }));
    }

    /// Static crashes each 1.2 s: too short to read busy, but never quiet for
    /// Mercury's default hang. A shorter hang, not a deaf threshold.
    #[test]
    fn frequent_crashes_shorten_the_hang() {
        let n = measured(4, 50, |t, f| {
            if t % 1200 < 100 {
                raise(f, 25.0)
            }
        });
        let defaults = BusySettings::default();
        assert_eq!(detector(&n, &defaults, true).1, n.last().map(|s| s.0), "the defaults hold busy for good");
        let s = suggest(&n, 300);
        assert!(s.hang_ms < 1500 && s.threshold_db <= 13, "{s:?}");
        assert!(detector(&n, &s, true).1.unwrap() <= 5000, "{s:?}");
        assert!(matches!(result(&n, 300), BusyCalibration::Done { steady: false, noise_db: 20.., .. }));
    }

    /// Whatever is measured, Mercury takes the suggestion.
    #[test]
    fn a_suggestion_is_always_one_mercury_takes() {
        let mut rng = StdRng::seed_from_u64(9);
        for n in 0..300 {
            let top: f32 = rng.random_range(0.0..120.0);
            let noise: Vec<Sample> = (0..n * 4).map(|i| (i * 50, rng.random_range(-5.0..=top))).collect();
            for debounce in [0, 300, 5000] {
                let s = suggest(&noise, debounce);
                assert_eq!(s.problem(), None, "{s:?}");
                result(&noise, debounce);
            }
        }
    }

    fn quick() -> BusyCalTiming {
        BusyCalTiming { settle: Duration::from_secs(1), measure: Duration::from_secs(9), stall: Duration::from_secs(5) }
    }

    async fn run_on(frames: impl Fn(u64) -> Option<Spectrum>) -> Vec<BusyCalibration> {
        let (feed, spectra) = watch::channel(None);
        let (tx, mut rx) = mpsc::channel(128);
        let task = tokio::spawn(run(spectra, quick(), 300, tx));
        let mut n = 0;
        while !task.is_finished() {
            if let Some(f) = frames(n) {
                feed.send_replace(Some(Arc::new(f)));
            }
            n += 1;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let mut said = vec![];
        while let Some(m) = rx.recv().await {
            said.push(m);
        }
        said
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_reports_progress_then_its_result() {
        let said = run_on(|n| Some(noise_frame(&mut StdRng::seed_from_u64(n)))).await;
        assert!(said.len() > 20, "{said:?}");
        let (last, progress) = said.split_last().unwrap();
        assert!(progress.iter().all(|m| matches!(m, BusyCalibration::Measuring { percent } if *percent < 100)));
        assert!(matches!(last, BusyCalibration::Done { steady: false, .. }), "{last:?}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_without_a_spectrum_or_sound_says_so() {
        let none = run_on(|_| None).await;
        assert_eq!(none, [BusyCalibration::Failed { reason: BusyCalFailure::NoSpectrum }]);
        let silent = run_on(|_| Some(Spectrum { fft_size: 64, sample_rate: 8000, bins: vec![-232.0; 64] })).await;
        assert_eq!(silent, [BusyCalibration::Failed { reason: BusyCalFailure::NoAudio }]);
        let stops = run_on(|n| (n < 60).then(|| noise_frame(&mut StdRng::seed_from_u64(n)))).await;
        assert_eq!(stops.last(), Some(&BusyCalibration::Failed { reason: BusyCalFailure::NoSpectrum }));
    }
}
