//! A spectrum made from the radio's sound, for a modem that sends none
//! (VARA HF, Data2G, and XARA HF without its web page). The shell opens the
//! sound input, so this crate has no sound dependency: it takes mono samples,
//! turns them into the same [`Spectrum`] Mercury sends, and reopens the input
//! on the telemetry backoff when it goes away. It only listens.

use crate::telemetry::{jitter, run, Heard, HeardConn, Outbox, Side, Spectrum, TelemetryMsg, DIAL_TIMEOUT};
use futures_util::stream;
use std::any::Any;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

const SIDE: Side = Side { name: "the sound input", sends: "sound" };
/// The audio shown, as the window draws it: 0 to 3 kHz.
const SPAN_HZ: f64 = 3000.0;
/// No bin is wider than this.
const BIN_HZ: f64 = 6.0;
/// Spectra a second: as many as the shell forwards.
const PER_SECOND: u32 = 5;
/// Sample rates taken. Below, 3 kHz does not fit; above, no sound card goes.
const RATES: std::ops::RangeInclusive<u32> = 6000..=384_000;
/// Mercury measures against a scale on which a full-scale tone reads +26 dB.
/// The same sound then looks the same whichever modem is in use.
pub(crate) const MERCURY_SCALE_DB: f64 = 26.0;

/// An open sound input: mono samples from -1 to 1 as they arrive, or why it
/// ended. Dropping it closes the input.
pub struct SoundStream {
    pub rate: u32,
    pub blocks: mpsc::Receiver<Result<Vec<f32>, String>>,
    /// Closes the input when dropped.
    pub keep: Box<dyn Any + Send>,
}

/// Opens a sound input by name, or says why not. It may block.
pub type OpenSound = dyn Fn(&str) -> Result<SoundStream, String> + Send + Sync;

/// How the shell opens a sound input.
#[derive(Clone)]
pub struct SoundInputs(pub Arc<OpenSound>);

impl std::fmt::Debug for SoundInputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SoundInputs")
    }
}

/// Turns samples into spectra: a Hann window over the newest samples, up to
/// 3 kHz, on Mercury's scale.
pub struct Analyser {
    window: Vec<f32>,
    /// `e^(-2πik/n)` for the first half of the circle.
    twiddles: Vec<(f32, f32)>,
    samples: Vec<f32>,
    /// Samples since the last spectrum, and how many make the next one due.
    fresh: usize,
    hop: usize,
    bins: usize,
    /// Twice the audio the bins span, as a [`Spectrum`] gives it.
    sample_rate: u16,
}

impl Analyser {
    /// `None` for a sample rate no spectrum can be made from.
    pub fn new(rate: u32) -> Option<Analyser> {
        if !RATES.contains(&rate) {
            return None;
        }
        let rate_hz = f64::from(rate);
        let n = ((rate_hz / BIN_HZ).ceil() as usize).next_power_of_two();
        let bin_hz = rate_hz / n as f64;
        let bins = ((SPAN_HZ / bin_hz).round() as usize).min(n / 2);
        let turn = |i: usize| TAU * i as f64 / n as f64;
        Some(Analyser {
            window: (0..n).map(|i| (0.5 - 0.5 * turn(i).cos()) as f32).collect(),
            twiddles: (0..n / 2).map(|i| (turn(i).cos() as f32, -turn(i).sin() as f32)).collect(),
            samples: Vec::with_capacity(2 * n),
            fresh: 0,
            hop: (rate / PER_SECOND) as usize,
            bins,
            sample_rate: (2.0 * bin_hz * bins as f64).round() as u16,
        })
    }

    /// Take samples; the newest spectrum, when one is due.
    pub fn feed(&mut self, block: &[f32]) -> Option<Spectrum> {
        let n = self.window.len();
        self.samples.extend(block.iter().map(|x| if x.is_finite() { *x } else { 0.0 }));
        self.samples.drain(..self.samples.len().saturating_sub(n));
        self.fresh = self.fresh.saturating_add(block.len());
        if self.fresh < self.hop || self.samples.len() < n {
            return None;
        }
        self.fresh = 0;
        Some(self.spectrum())
    }

    fn spectrum(&self) -> Spectrum {
        let n = self.window.len();
        let mut x: Vec<(f32, f32)> = self.samples.iter().zip(&self.window).map(|(s, w)| (s * w, 0.0)).collect();
        fft(&mut x, &self.twiddles);
        // A full-scale tone's peak through the window is n/4.
        let full = (n as f64 / 4.0).powi(2);
        let bins = x[..self.bins]
            .iter()
            .map(|(re, im)| {
                let power = f64::from(*re).powi(2) + f64::from(*im).powi(2);
                (10.0 * (power / full + 1e-26).log10() + MERCURY_SCALE_DB) as f32
            })
            .collect();
        Spectrum { fft_size: self.bins as u16, sample_rate: self.sample_rate, bins }
    }
}

/// An in-place radix-2 FFT; `x` is a power of two long, `twiddles` half that.
fn fft(x: &mut [(f32, f32)], twiddles: &[(f32, f32)]) {
    let n = x.len();
    let shift = usize::BITS - n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> shift;
        if i < j {
            x.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        let step = n / (2 * half);
        for group in x.chunks_exact_mut(2 * half) {
            let (low, high) = group.split_at_mut(half);
            for (k, (a, b)) in low.iter_mut().zip(high).enumerate() {
                let (c, s) = twiddles[k * step];
                let t = (b.0 * c - b.1 * s, b.0 * s + b.1 * c);
                *b = (a.0 - t.0, a.1 - t.1);
                *a = (a.0 + t.0, a.1 + t.1);
            }
        }
        half *= 2;
    }
}

async fn dial(inputs: SoundInputs, name: String) -> Result<(HeardConn, Option<Outbox>), String> {
    let open = tokio::task::spawn_blocking(move || (inputs.0)(&name));
    let sound = match tokio::time::timeout(DIAL_TIMEOUT, open).await {
        Err(_) => return Err(format!("the sound input did not open within {} s", DIAL_TIMEOUT.as_secs())),
        Ok(Err(_)) => return Err("the sound input could not be opened".into()),
        Ok(Ok(opened)) => opened?,
    };
    let analyser = Analyser::new(sound.rate).ok_or_else(|| format!("{} samples a second is not usable", sound.rate))?;
    let conn = stream::unfold((sound, analyser), |(mut sound, mut analyser)| async move {
        let heard = match sound.blocks.recv().await? {
            Ok(block) => Ok(Heard { msg: None, spectrum: analyser.feed(&block), alive: !block.is_empty() }),
            Err(why) => Err(why),
        };
        Some((heard, (sound, analyser)))
    });
    Ok((Box::pin(conn), None))
}

/// Listen to the sound input `name` until aborted. Link changes go to `out`;
/// each spectrum replaces the one in `spectrum`, which is cleared whenever
/// the input is lost.
pub fn spawn(
    inputs: SoundInputs,
    name: String,
    out: mpsc::Sender<TelemetryMsg>,
    spectrum: watch::Sender<Option<Arc<Spectrum>>>,
) -> AbortHandle {
    let dial = move || dial(inputs.clone(), name.clone());
    tokio::spawn(run(SIDE, dial, None, out, spectrum, jitter)).abort_handle()
}

/// A steady tone, for fakes and tests.
#[cfg(any(test, feature = "fake"))]
pub fn tone(hz: f64, level: f64, rate: u32, samples: usize) -> Vec<f32> {
    (0..samples).map(|i| (level * (2.0 * PI * hz * i as f64 / f64::from(rate)).sin()) as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peak(s: &Spectrum) -> (f64, f32) {
        let (i, db) = s.bins.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        (i as f64 * f64::from(s.sample_rate) / 2.0 / s.bins.len() as f64, *db)
    }

    #[test]
    fn a_tone_is_shown_at_its_own_pitch_and_level_at_every_sample_rate() {
        for rate in [8000, 11_025, 16_000, 44_100, 48_000, 96_000, 192_000] {
            for hz in [400.0, 1500.0, 2600.0] {
                let mut a = Analyser::new(rate).unwrap();
                let s = a.feed(&tone(hz, 0.1, rate, rate as usize)).expect("a second is enough");
                let (at, db) = peak(&s);
                assert!((at - hz).abs() < 8.0, "{rate}: {hz} Hz shown at {at}");
                // -20 dBFS on Mercury's scale is +6; the window loses up to 1.5 dB between bins.
                assert!((4.4..=6.1).contains(&db), "{rate}: {db} dB");
                let span = f64::from(s.sample_rate) / 2.0;
                assert!((span - 3000.0).abs() < 10.0, "{rate}: 0 to {span} Hz");
                assert_eq!(usize::from(s.fft_size), s.bins.len());
                assert!(s.bins.iter().all(|b| b.is_finite()));
            }
        }
    }

    #[test]
    fn the_whole_transform_is_right() {
        // Against the sum it stands for, on a signal with no symmetry to hide behind.
        let n = 64;
        let x: Vec<(f32, f32)> = (0..n).map(|i| (((i * i * 7 + 3) % 31) as f32 / 31.0, 0.0)).collect();
        let tw: Vec<(f32, f32)> =
            (0..n / 2).map(|i| (TAU * i as f64 / n as f64).sin_cos()).map(|(s, c)| (c as f32, -s as f32)).collect();
        let mut got = x.clone();
        fft(&mut got, &tw);
        for (k, g) in got.iter().enumerate() {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, v) in x.iter().enumerate() {
                let a = -TAU * (k * i % n) as f64 / n as f64;
                re += f64::from(v.0) * a.cos();
                im += f64::from(v.0) * a.sin();
            }
            assert!((f64::from(g.0) - re).abs() < 1e-4 && (f64::from(g.1) - im).abs() < 1e-4, "bin {k}");
        }
    }

    #[test]
    fn five_spectra_a_second_whatever_the_block_size() {
        for block in [64, 480, 1024, 4800] {
            let mut a = Analyser::new(48_000).unwrap();
            let sound = tone(1000.0, 0.5, 48_000, 48_000 * 4);
            let n = sound.chunks(block).filter_map(|b| a.feed(b)).count();
            assert!((17..=20).contains(&n), "{n} in 4 s from blocks of {block}");
        }
    }

    #[test]
    fn silence_reads_as_no_sound_and_broken_samples_do_no_harm() {
        let mut a = Analyser::new(48_000).unwrap();
        let s = a.feed(&vec![0.0; 48_000]).unwrap();
        // The core takes everything under -180 dB for no sound at all.
        assert!(s.bins.iter().all(|b| *b < -200.0));
        let s = a.feed(&vec![f32::NAN; 48_000]).unwrap();
        assert!(s.bins.iter().all(|b| b.is_finite()));
    }

    #[test]
    fn a_rate_that_cannot_hold_the_passband_is_refused() {
        for rate in [0, 1, 5999, 384_001, u32::MAX] {
            assert!(Analyser::new(rate).is_none(), "{rate}");
        }
    }
}
