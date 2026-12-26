//! The radio's sound, listened to beside the modem for a spectrum and
//! waterfall when the modem sends none (VARA HF, Data2G, XARA HF without its
//! web page). It is the input the modem itself uses (modem_input.rs), or the
//! one the operator picks; it is opened only while such a station is connected, nothing is recorded, and nothing is played.
//!
//! The input is shared with the modem: Windows shares it in WASAPI's shared
//! mode, Linux through PulseAudio or PipeWire. ALSA alone cannot, so on a
//! Linux without either the modem's input is reported busy.

mod modem_input;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, Sample, SampleFormat, SizedSample};
use mercury_adapter::sound::{SoundInputs, SoundStream};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

/// Blocks kept while the core is busy; a full queue drops the newest.
const QUEUE: usize = 64;
/// The longest the sound system may take to start an input. The core stops
/// waiting a little later (its dial limit is 5 s), so no attempt is left behind.
const OPEN_WITHIN: Duration = Duration::from_secs(4);
/// Never start more channels than a sound card has.
const MAX_CHANNELS: u16 = 64;

/// Two inputs can have one name (two radios with the same USB chip): the
/// second is "name (2)", in the list and when it is opened.
fn numbered(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let mut unique = name.clone();
        let mut n = 2;
        while out.contains(&unique) {
            unique = format!("{name} ({n})");
            n += 1;
        }
        out.push(unique);
    }
    out
}

fn devices() -> Result<Vec<(String, cpal::Device)>, String> {
    let found = cpal::default_host().input_devices().map_err(|e| e.to_string())?;
    let (names, devices): (Vec<_>, Vec<_>) =
        found.filter_map(|d| Some((d.description().ok()?.name().trim().to_string(), d))).unzip();
    Ok(numbered(names.into_iter()).into_iter().zip(devices).collect())
}

/// The sound inputs' names. Opens none.
pub fn names() -> Result<Vec<String>, String> {
    Ok(devices()?.into_iter().map(|(name, _)| name).collect())
}

/// What the core opens an input with, and finds the modem's own with.
pub fn inputs() -> SoundInputs {
    SoundInputs { open: Arc::new(open), used_by: Arc::new(used_by) }
}

/// The name of the input that the modem behind TCP `port` is using.
fn used_by(port: u16) -> Result<String, String> {
    let id = modem_input::used_by(port)?;
    let is_it = |d: &cpal::Device| d.id().is_ok_and(|i| i.id() == id);
    let found = devices()?.into_iter().find(|(_, d)| is_it(d));
    found.map(|(name, _)| name).ok_or_else(|| "the modem uses a sound input that this app cannot open".into())
}

/// Every channel mixed into one, as the system does for a modem that asks
/// for one channel.
fn mono<T: Sample>(data: &[T], channels: usize) -> Vec<f32>
where
    f32: FromSample<T>,
{
    let mix = |frame: &[T]| frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / frame.len() as f32;
    data.chunks_exact(channels.max(1)).map(mix).collect()
}

/// Errors that the stream survives.
fn passing(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged)
}

fn words(e: &cpal::Error, name: &str) -> String {
    match e.kind() {
        ErrorKind::DeviceBusy => format!("{name} is in use by another program that does not share it"),
        ErrorKind::DeviceNotAvailable => format!("{name} is not connected"),
        ErrorKind::PermissionDenied => format!("this computer does not let apps use {name}"),
        _ => format!("{name}: {e}"),
    }
}

type Blocks = mpsc::Sender<Result<Vec<f32>, String>>;

fn build<T: SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    name: &str,
    blocks: Blocks,
) -> Result<cpal::Stream, String>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let (errors, whose) = (blocks.clone(), name.to_string());
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let _ = blocks.try_send(Ok(mono(data, channels)));
            },
            move |e| {
                if passing(e.kind()) {
                    tracing::debug!("sound input: {e}");
                } else {
                    let _ = errors.try_send(Err(words(&e, &whose)));
                }
            },
            Some(OPEN_WITHIN),
        )
        .map_err(|e| words(&e, name))
}

fn start(name: &str, blocks: Blocks) -> Result<(cpal::Stream, u32), String> {
    let (_, device) =
        devices()?.into_iter().find(|(n, _)| n == name).ok_or_else(|| format!("{name} is not connected"))?;
    let config = device.default_input_config().map_err(|e| words(&e, name))?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    if !(1..=MAX_CHANNELS).contains(&config.channels) {
        return Err(format!("{name}: {} channels", config.channels));
    }
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, name, blocks),
        SampleFormat::F64 => build::<f64>(&device, config, name, blocks),
        SampleFormat::I16 => build::<i16>(&device, config, name, blocks),
        SampleFormat::I24 => build::<cpal::I24>(&device, config, name, blocks),
        SampleFormat::I32 => build::<i32>(&device, config, name, blocks),
        SampleFormat::U8 => build::<u8>(&device, config, name, blocks),
        SampleFormat::U16 => build::<u16>(&device, config, name, blocks),
        other => return Err(format!("{name}: unsupported sample format {other}")),
    }?;
    stream.play().map_err(|e| words(&e, name))?;
    Ok((stream, config.sample_rate))
}

/// Open the input called `name`. A thread of its own holds the stream: some
/// sound systems want it closed where it was opened, and closing can block.
fn open(name: &str) -> Result<SoundStream, String> {
    let (tx, blocks) = mpsc::channel(QUEUE);
    let (keep, closed) = std::sync::mpsc::channel::<()>();
    let (opened, wait) = std::sync::mpsc::channel();
    let name = name.to_string();
    std::thread::Builder::new()
        .name("sound-input".into())
        .spawn(move || match start(&name, tx) {
            Err(e) => drop(opened.send(Err(e))),
            Ok((stream, rate)) => {
                if opened.send(Ok(rate)).is_ok() {
                    // Ends when `keep` is dropped.
                    let _ = closed.recv();
                }
                drop(stream);
            }
        })
        .map_err(|e| e.to_string())?;
    let rate = wait.recv().map_err(|_| "the sound input could not be opened".to_string())??;
    Ok(SoundStream { rate, blocks, keep: Box::new(keep) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inputs_with_one_name_are_told_apart() {
        let names = ["USB Audio CODEC", "Mic", "USB Audio CODEC", "USB Audio CODEC (2)", "USB Audio CODEC"];
        let got = numbered(names.into_iter().map(String::from));
        assert_eq!(got[..3], ["USB Audio CODEC", "Mic", "USB Audio CODEC (2)"]);
        let unique: std::collections::HashSet<_> = got.iter().collect();
        assert_eq!(unique.len(), got.len(), "{got:?}");
    }

    #[test]
    fn channels_are_mixed_into_one() {
        assert_eq!(mono(&[0.5f32, 0.0, -0.5, -0.5], 2), [0.25, -0.5]);
        assert_eq!(mono(&[i16::MIN, 0], 1), [-1.0, 0.0]);
        // A broken last frame is left out.
        assert_eq!(mono(&[0.5f32, 0.5, 0.5], 2), [0.5]);
    }

    #[test]
    fn an_input_that_is_not_there_says_so() {
        assert!(open("No such radio").is_err());
    }

    /// Needs a modem that uses a sound input: run with its control port in
    /// `ION_MODEM_PORT` and that input's name in `ION_SOUND_INPUT`.
    #[test]
    #[ignore = "needs a modem"]
    fn a_real_modems_input_is_found() {
        let port = std::env::var("ION_MODEM_PORT").expect("ION_MODEM_PORT").parse().unwrap();
        let started = std::time::Instant::now();
        let found = inputs().of_modem("127.0.0.1", port);
        println!("{found:?} in {:?}", started.elapsed());
        assert_eq!(found.unwrap(), std::env::var("ION_SOUND_INPUT").expect("ION_SOUND_INPUT"));
    }

    /// Needs a sound system: run with an input's name in `ION_SOUND_INPUT`,
    /// and a tone of `ION_SOUND_TONE` Hz playing into it, while a modem uses it.
    #[tokio::test]
    #[ignore = "needs a sound input"]
    async fn a_real_input_gives_a_spectrum() {
        let name = std::env::var("ION_SOUND_INPUT").expect("ION_SOUND_INPUT");
        println!("inputs: {:#?}", names().unwrap());
        let mut sound = open(&name).unwrap();
        println!("{} samples a second", sound.rate);
        let mut analyser = mercury_adapter::sound::Analyser::new(sound.rate).unwrap();
        let mut seen = Vec::new();
        while seen.len() < 10 {
            let next = tokio::time::timeout(std::time::Duration::from_secs(5), sound.blocks.recv()).await;
            let block = next.expect("sound within 5 s").expect("still open").unwrap();
            seen.extend(analyser.feed(&block));
        }
        let last = seen.last().unwrap();
        let (bin, db) = last.bins.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
        let hz = bin as f32 * f32::from(last.sample_rate) / 2.0 / last.bins.len() as f32;
        println!("loudest: {hz:.0} Hz at {db:.1} dB");
        if let Ok(tone) = std::env::var("ION_SOUND_TONE") {
            assert!((hz - tone.parse::<f32>().unwrap()).abs() < 10.0);
        }
    }
}
