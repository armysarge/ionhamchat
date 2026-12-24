//! A spectrum made from the radio's sound, for a modem that sends none
//! (VARA HF, Data2G, and XARA HF without its web page). The shell opens the
//! sound input, so this crate has no sound dependency: it takes mono samples,
//! turns them into the same [`Spectrum`] Mercury sends, and reopens the input
//! on the telemetry backoff when it goes away. It only listens. The input is
//! the one chosen, or the one the modem is found to be using.

use crate::telemetry::{jitter, run, Heard, HeardConn, Outbox, Side, Spectrum, TelemetryMsg, DIAL_TIMEOUT};
use futures_util::stream;
use std::any::Any;
use std::f64::consts::TAU;
use std::net::{ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::Duration;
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
/// How often the modem's own input is looked up again while it is listened to.
const LOOK_AGAIN: Duration = Duration::from_secs(10);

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

/// The sound input in use by the program on this computer that listens on a
/// TCP port, or why it is not known. It may block.
pub type FindSound = dyn Fn(u16) -> Result<String, String> + Send + Sync;

/// How the shell opens sound inputs, and finds the one a modem uses.
#[derive(Clone)]
pub struct SoundInputs {
    pub open: Arc<OpenSound>,
    pub used_by: Arc<FindSound>,
}

impl SoundInputs {
    /// The sound input used by the modem with this control port. Blocks.
    pub fn of_modem(&self, host: &str, control_port: u16) -> Result<String, String> {
        if !this_computer(host) {
            return Err("the modem runs on another computer".into());
        }
        (self.used_by)(control_port)
    }
}

/// Only an address of this computer can be bound.
fn this_computer(host: &str) -> bool {
    (host, 0).to_socket_addrs().is_ok_and(|mut found| found.any(|a| UdpSocket::bind(a).is_ok()))
}

/// Which sound input to listen to.
#[derive(Debug, Clone)]
pub enum SoundSource {
    /// The one of this name.
    Named(String),
    /// The one the modem with this control port is using.
    OfModem { host: String, control_port: u16 },
}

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

/// Resolves once the modem is found to use another input than `name`. While
/// its input is not known (it may close it to transmit), nothing changes.
async fn moved(inputs: SoundInputs, source: SoundSource, name: String) -> String {
    let SoundSource::OfModem { host, control_port } = source else { return std::future::pending().await };
    loop {
        tokio::time::sleep(LOOK_AGAIN).await;
        let (inputs, host) = (inputs.clone(), host.clone());
        let now = tokio::task::spawn_blocking(move || inputs.of_modem(&host, control_port)).await;
        if now.is_ok_and(|n| n.is_ok_and(|n| n != name)) {
            return "the modem changed its sound input".into();
        }
    }
}

async fn dial(inputs: SoundInputs, source: SoundSource) -> Result<(HeardConn, Option<Outbox>), String> {
    let (with, which) = (inputs.clone(), source.clone());
    let open = tokio::task::spawn_blocking(move || {
        let name = match which {
            SoundSource::Named(name) => name,
            SoundSource::OfModem { host, control_port } => with.of_modem(&host, control_port)?,
        };
        (with.open)(&name).map(|sound| (sound, name))
    });
    let (sound, name) = match tokio::time::timeout(DIAL_TIMEOUT, open).await {
        Err(_) => return Err(format!("the sound input did not open within {} s", DIAL_TIMEOUT.as_secs())),
        Ok(Err(_)) => return Err("the sound input could not be opened".into()),
        Ok(Ok(opened)) => opened?,
    };
    let analyser = Analyser::new(sound.rate).ok_or_else(|| format!("{} samples a second is not usable", sound.rate))?;
    let moved = Box::pin(moved(inputs, source, name));
    let conn = stream::unfold((sound, analyser, moved), |(mut sound, mut analyser, mut moved)| async move {
        let heard = tokio::select! {
            block = sound.blocks.recv() => match block? {
                Ok(block) => Ok(Heard { msg: None, spectrum: analyser.feed(&block), alive: !block.is_empty() }),
                Err(why) => Err(why),
            },
            why = &mut moved => Err(why),
        };
        Some((heard, (sound, analyser, moved)))
    });
    Ok((Box::pin(conn), None))
}

/// Listen to the sound input until aborted. Link changes go to `out`; each
/// spectrum replaces the one in `spectrum`, which is cleared whenever the
/// input is lost.
pub fn spawn(
    inputs: SoundInputs,
    source: SoundSource,
    out: mpsc::Sender<TelemetryMsg>,
    spectrum: watch::Sender<Option<Arc<Spectrum>>>,
) -> AbortHandle {
    let dial = move || dial(inputs.clone(), source.clone());
    tokio::spawn(run(SIDE, dial, None, out, spectrum, jitter)).abort_handle()
}

/// A steady tone, for fakes and tests.
#[cfg(any(test, feature = "fake"))]
pub fn tone(hz: f64, level: f64, rate: u32, samples: usize) -> Vec<f32> {
    (0..samples).map(|i| (level * (TAU * hz * i as f64 / f64::from(rate)).sin()) as f32).collect()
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
    fn only_this_computers_addresses_are_its_own() {
        for host in ["127.0.0.1", "localhost", "::1"] {
            assert!(this_computer(host) || host == "::1", "{host}");
        }
        for host in ["192.0.2.1", "2001:db8::1", ""] {
            assert!(!this_computer(host), "{host}");
        }
    }

    /// The next thing heard within `secs` of the (paused) clock.
    async fn next(conn: &mut HeardConn, secs: u64) -> Option<Result<Heard, String>> {
        use futures_util::StreamExt;
        tokio::time::timeout(Duration::from_secs(secs), conn.next()).await.ok()?
    }

    #[tokio::test(start_paused = true)]
    async fn the_modems_own_input_is_followed_when_it_changes() {
        use std::sync::Mutex;
        type Used = Result<&'static str, &'static str>;
        let used: Arc<Mutex<Used>> = Arc::new(Mutex::new(Ok("Radio 1")));
        let opened = Arc::new(Mutex::new(Vec::new()));
        let (now, log) = (used.clone(), opened.clone());
        let inputs = SoundInputs {
            open: Arc::new(move |name| {
                log.lock().unwrap().push(name.to_string());
                let (tx, blocks) = mpsc::channel(4);
                Ok(SoundStream { rate: 48_000, blocks, keep: Box::new(tx) })
            }),
            used_by: Arc::new(move |port| {
                assert_eq!(port, 8300);
                now.lock().unwrap().map(String::from).map_err(String::from)
            }),
        };
        let modem = |host: &str| SoundSource::OfModem { host: host.into(), control_port: 8300 };
        let (mut conn, _) = dial(inputs.clone(), modem("127.0.0.1")).await.unwrap();
        assert!(next(&mut conn, 60).await.is_none(), "the same input is left alone");
        *used.lock().unwrap() = Err("not known now");
        assert!(next(&mut conn, 60).await.is_none(), "nor is it given up while the modem's is not known");
        *used.lock().unwrap() = Ok("Radio 2");
        let ended = next(&mut conn, 60).await.expect("ends").expect_err("a reason");
        assert!(ended.contains("changed"), "{ended}");
        let _again = dial(inputs.clone(), modem("127.0.0.1")).await.unwrap();
        assert_eq!(*opened.lock().unwrap(), ["Radio 1", "Radio 2"]);

        // One picked by name stays, whatever the modem uses.
        let (mut conn, _) = dial(inputs.clone(), SoundSource::Named("Radio 1".into())).await.unwrap();
        assert!(next(&mut conn, 60).await.is_none());
        // Another computer's sound cannot be heard: nothing is opened.
        let refused = dial(inputs, modem("192.0.2.1")).await.err().expect("refused");
        assert!(refused.contains("another computer"), "{refused}");
        assert_eq!(opened.lock().unwrap().len(), 3);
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
