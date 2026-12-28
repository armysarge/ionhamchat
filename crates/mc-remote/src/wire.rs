//! NSP/1 on the wire. Every frame is a length (4 bytes, big endian, of what
//! follows), a kind (1 byte) and a payload: JSON, a piece of a file, or a
//! spectrum. A length over the limit ends the connection before any memory is
//! set aside for it.
//!
//! Changes are additive: a field or message a side does not know is ignored.
//! Anything else needs a new [`PROTOCOL`].

use crate::policy::Role;
use mc_core::app::export::ExportFormat;
use mc_core::files::PhotoSize;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};

pub const PROTOCOL: u16 = 1;
/// The TLS protocol name (ALPN): nothing else speaks on this port.
pub const ALPN: &[u8] = b"ionhamchat-nsp/1";

/// The most a device may send in a frame before it is recognised.
pub const MAX_FIRST: usize = 4 * 1024;
/// The most a recognised device may send in a frame.
pub const MAX_UP: usize = 1024 * 1024;
/// The most a station may send in a frame (a long history or map).
pub const MAX_DOWN: usize = 16 * 1024 * 1024;
/// A piece of a file.
pub const CHUNK: usize = 32 * 1024;
/// The most points of a spectrum sent to a device.
pub const MAX_BINS: usize = 512;

const JSON: u8 = 1;
const PIECE: u8 = 2;
const SPECTRUM: u8 = 3;

/// What a device can fetch as a file. It never names a path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "what", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Fetch {
    /// A file received from another station, by its transfer id.
    Received {
        id: String,
    },
    Logbook {
        format: ExportFormat,
        finalised_only: bool,
    },
    Conversation {
        peer: String,
    },
    /// A net's list of stations.
    Net {
        id: i64,
    },
}

/// Device to station.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Up {
    /// The first message of a paired device.
    Hello {
        protocol: u16,
        app: String,
        /// It only watches from the start: see [`Up::Watch`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        watch: bool,
    },
    /// The first message of a new device: the pairing code's secret.
    Pair {
        protocol: u16,
        app: String,
        secret: String,
        name: String,
    },
    /// Still here.
    Beat,
    /// The device was put away and only watches, or its operator is back. Only
    /// for a station whose welcome has a `watch_ms`.
    Watch {
        id: u64,
        on: bool,
    },
    /// One of the app's commands. `id` is random; the station carries out an
    /// id once and answers a repeat with the first answer. `beat` is the
    /// station's last beat the device has seen.
    Command {
        id: u64,
        beat: u64,
        cmd: Value,
    },
    Since {
        id: u64,
        seq: u64,
    },
    /// Send the spectrum while it is on the screen, at most one each `every_ms`.
    Spectrum {
        on: bool,
        every_ms: u32,
    },
    /// Send the radio's own spectrum while the Band page is on the screen, at
    /// most one picture each `every_ms`. Only for a station whose welcome has
    /// `band`.
    Band {
        on: bool,
        every_ms: u32,
    },
    /// Start sending a file; answered with a handle.
    Upload {
        id: u64,
        name: String,
        size: u64,
    },
    /// Make an uploaded file ready to send on the air, as `prepareFile` does.
    PrepareUpload {
        id: u64,
        handle: u64,
        photo: PhotoSize,
    },
    /// Open something to fetch; answered with a handle, name and size.
    Open {
        id: u64,
        fetch: Fetch,
    },
    /// Ask for the piece at `offset`; answered with a piece, empty at the end.
    Read {
        id: u64,
        handle: u64,
        offset: u64,
    },
    Close {
        handle: u64,
    },
    Devices {
        id: u64,
    },
    RemoveDevice {
        id: u64,
        device: String,
    },
}

/// Why a station turned a device away, before or during a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Goodbye {
    /// The station speaks an older protocol than the device.
    UpdateStation,
    /// The device speaks an older protocol than the station.
    UpdateDevice,
    /// The pairing code is wrong, used or out of date.
    BadCode,
    /// The operator said no, or did not answer.
    NotAllowed,
    /// This device connected again elsewhere.
    Replaced,
    /// The operator removed this device or changed what it may do.
    Changed,
    /// The station has too many devices or connections.
    Full,
    /// The device sent something this protocol does not allow.
    Protocol,
    #[serde(other)]
    Unknown,
}

/// Station to device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Down {
    Welcome {
        protocol: u16,
        app: String,
        role: Role,
        /// The commands this device may use here, by name.
        commands: Vec<String>,
        /// When the app at the station started, by its clock: a screen lists
        /// what was heard since then, as the station's own does.
        started_utc: String,
        /// The number of the beat now, and how often one comes; the device
        /// sends its own as often.
        beat: u64,
        beat_ms: u32,
        /// How often a beat comes, both ways, while the device only watches.
        /// Missing: this station does not know watching.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        watch_ms: Option<u32>,
        /// This station knows [`Up::Band`].
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        band: bool,
    },
    /// The operator allowed the new device; it connects again to begin.
    Paired {
        role: Role,
    },
    /// The code was right; the operator is being asked.
    Asking,
    Goodbye {
        reason: Goodbye,
    },
    /// Still here, and which beat this is.
    Beat {
        n: u64,
    },
    Answer {
        id: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ok: Option<Value>,
        /// An `AppError`, as the window gets it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<Value>,
    },
    /// One of the app's events, in its envelope.
    Event {
        envelope: Value,
    },
    /// The radio's own spectrum, or why there is none: an app `BandPicture`.
    Band {
        picture: Value,
    },
    /// Events were dropped for this device: ask with `since`.
    Missed,
}

/// A piece of a file. From a device, `id` is the upload's handle; from a
/// station it is the id of the `read` it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub id: u64,
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// A spectrum made small: one byte a point, from `low` to `high` dB. No points
/// means that there is no spectrum now.
#[derive(Debug, Clone, PartialEq)]
pub struct SmallSpectrum {
    pub sample_rate: u16,
    pub low: f32,
    pub high: f32,
    pub points: Vec<u8>,
}

impl SmallSpectrum {
    pub fn none() -> Self {
        SmallSpectrum { sample_rate: 0, low: 0.0, high: 0.0, points: Vec::new() }
    }

    /// At most [`MAX_BINS`] points; each keeps the loudest of those it stands for.
    pub fn from_bins(sample_rate: u16, bins: &[f32]) -> Self {
        if bins.is_empty() {
            return Self::none();
        }
        let group = bins.len().div_ceil(MAX_BINS);
        let loud: Vec<f32> = bins.chunks(group).map(|g| g.iter().copied().fold(f32::MIN, f32::max)).collect();
        let low = loud.iter().copied().fold(f32::MAX, f32::min);
        let high = loud.iter().copied().fold(f32::MIN, f32::max);
        let span = (high - low).max(f32::MIN_POSITIVE);
        let points = loud.iter().map(|v| ((v - low) / span * 255.0).round().clamp(0.0, 255.0) as u8).collect();
        SmallSpectrum { sample_rate, low, high, points }
    }

    pub fn bins(&self) -> Vec<f32> {
        self.points.iter().map(|p| self.low + (self.high - self.low) * f32::from(*p) / 255.0).collect()
    }
}

/// One frame, taken apart.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame<T> {
    Message(T),
    Piece(Piece),
    Spectrum(SmallSpectrum),
}

#[derive(Debug, thiserror::Error)]
pub enum WireError {
    #[error("a frame of {len} bytes; at most {max} are allowed")]
    TooLong { len: usize, max: usize },
    #[error("a frame that is not NSP/1")]
    Malformed,
    #[error("the connection ended")]
    Ended,
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn frame(kind: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len = 1 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = Vec::with_capacity(4 + len);
    out.extend_from_slice(&(len as u32).to_be_bytes());
    out.push(kind);
    parts.iter().for_each(|p| out.extend_from_slice(p));
    out
}

pub fn message<T: Serialize>(m: &T) -> Vec<u8> {
    let json = serde_json::to_vec(m).expect("our own messages are plain JSON");
    frame(JSON, &[&json])
}

pub fn piece(id: u64, offset: u64, bytes: &[u8]) -> Vec<u8> {
    frame(PIECE, &[&id.to_be_bytes(), &offset.to_be_bytes(), bytes])
}

pub fn spectrum(s: &SmallSpectrum) -> Vec<u8> {
    frame(SPECTRUM, &[&s.sample_rate.to_be_bytes(), &s.low.to_be_bytes(), &s.high.to_be_bytes(), &s.points])
}

fn parse<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<Frame<T>, WireError> {
    let (&kind, rest) = body.split_first().ok_or(WireError::Malformed)?;
    match kind {
        JSON => serde_json::from_slice(rest).map(Frame::Message).map_err(|_| WireError::Malformed),
        PIECE if rest.len() >= 16 && rest.len() <= 16 + CHUNK => {
            let num = |r: &[u8]| u64::from_be_bytes(r.try_into().expect("eight bytes"));
            Ok(Frame::Piece(Piece { id: num(&rest[..8]), offset: num(&rest[8..16]), bytes: rest[16..].to_vec() }))
        }
        SPECTRUM if rest.len() >= 10 && rest.len() <= 10 + MAX_BINS => {
            let num = |r: &[u8]| f32::from_be_bytes(r.try_into().expect("four bytes"));
            let (low, high) = (num(&rest[2..6]), num(&rest[6..10]));
            if !low.is_finite() || !high.is_finite() {
                return Err(WireError::Malformed);
            }
            let sample_rate = u16::from_be_bytes([rest[0], rest[1]]);
            Ok(Frame::Spectrum(SmallSpectrum { sample_rate, low, high, points: rest[10..].to_vec() }))
        }
        _ => Err(WireError::Malformed),
    }
}

/// Reads frames, and says when any bytes came: a long frame on a slow
/// connection is a sign of life too.
pub struct FrameReader<R> {
    io: R,
    buf: Vec<u8>,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub fn new(io: R) -> Self {
        FrameReader { io, buf: Vec::new() }
    }

    /// The next frame, at most `max` bytes long. May be dropped while it
    /// waits: what was read is kept.
    pub async fn next<T: for<'de> Deserialize<'de>>(
        &mut self,
        max: usize,
        mut alive: impl FnMut(),
    ) -> Result<Frame<T>, WireError> {
        loop {
            if let Some(head) = self.buf.first_chunk::<4>() {
                let len = u32::from_be_bytes(*head) as usize;
                if len > max {
                    return Err(WireError::TooLong { len, max });
                }
                if self.buf.len() >= 4 + len {
                    let parsed = parse(&self.buf[4..4 + len]);
                    self.buf.drain(..4 + len);
                    return parsed;
                }
            }
            // The buffer grows with what has come, never with what was announced.
            let mut chunk = [0u8; 8 * 1024];
            let n = self.io.read(&mut chunk).await?;
            if n == 0 {
                return Err(WireError::Ended);
            }
            alive();
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read_up(bytes: &[u8], max: usize) -> Result<Frame<Up>, WireError> {
        FrameReader::new(bytes).next(max, || {}).await
    }

    #[tokio::test]
    async fn every_kind_of_frame_comes_back_as_sent() {
        let up = Up::Command { id: u64::MAX, beat: 3, cmd: serde_json::json!({"type": "sendCq"}) };
        assert_eq!(read_up(&message(&up), MAX_UP).await.unwrap(), Frame::Message(up));
        let p = Piece { id: 7, offset: 9, bytes: vec![1, 2, 3] };
        assert_eq!(read_up(&piece(7, 9, &[1, 2, 3]), MAX_UP).await.unwrap(), Frame::Piece(p));
        let s = SmallSpectrum::from_bins(8000, &[-90.0, -10.0, -50.0]);
        assert_eq!(read_up(&spectrum(&s), MAX_UP).await.unwrap(), Frame::Spectrum(s));
    }

    /// The JSON is the contract with a phone of another version.
    #[test]
    fn the_messages_keep_their_words() {
        let json = |m: &Up| serde_json::to_string(m).unwrap();
        assert_eq!(
            json(&Up::Hello { protocol: 1, app: "0.6.0".into(), watch: false }),
            r#"{"type":"hello","protocol":1,"app":"0.6.0"}"#
        );
        assert_eq!(json(&Up::Spectrum { on: true, every_ms: 200 }), r#"{"type":"spectrum","on":true,"everyMs":200}"#);
        assert_eq!(
            json(&Up::Open { id: 1, fetch: Fetch::Received { id: "ab".into() } }),
            r#"{"type":"open","id":1,"fetch":{"what":"received","id":"ab"}}"#
        );
        let bye = serde_json::to_string(&Down::Goodbye { reason: Goodbye::UpdateStation }).unwrap();
        assert_eq!(bye, r#"{"type":"goodbye","reason":"updateStation"}"#);
        // A later station's reason or field does not break this device.
        let later = r#"{"type":"goodbye","reason":"onHoliday","until":"Monday"}"#;
        assert_eq!(serde_json::from_str::<Down>(later).unwrap(), Down::Goodbye { reason: Goodbye::Unknown });
    }

    #[tokio::test]
    async fn a_long_or_broken_frame_is_refused() {
        // Announced as 4 GiB: refused on the length alone.
        assert!(matches!(read_up(&[0xff; 4], MAX_UP).await, Err(WireError::TooLong { .. })));
        let hello = message(&Up::Hello { protocol: 1, app: "x".repeat(MAX_FIRST), watch: false });
        assert!(matches!(read_up(&hello, MAX_FIRST).await, Err(WireError::TooLong { .. })));
        for bad in [&frame(JSON, &[b"{"])[..], &frame(9, &[b"x"]), &frame(PIECE, &[b"short"]), &[0, 0, 0, 0]] {
            assert!(matches!(read_up(bad, MAX_UP).await, Err(WireError::Malformed)), "{bad:?}");
        }
        assert!(matches!(read_up(&frame(PIECE, &[&vec![0; 17 + CHUNK]]), MAX_UP).await, Err(WireError::Malformed)));
        assert!(matches!(read_up(&frame(SPECTRUM, &[&[0xff; 12]]), MAX_UP).await, Err(WireError::Malformed)));
        assert!(matches!(read_up(&message(&Up::Beat)[..5], MAX_UP).await, Err(WireError::Ended)));
    }

    #[test]
    fn a_large_spectrum_keeps_its_peak() {
        let mut bins = vec![-100.0f32; 4096];
        bins[2049] = -20.0;
        let s = SmallSpectrum::from_bins(8000, &bins);
        assert_eq!(s.points.len(), MAX_BINS);
        let back = s.bins();
        assert_eq!((back[2049 / 8], back[0]), (-20.0, -100.0));
        assert_eq!(SmallSpectrum::from_bins(8000, &[-50.0; 64]).bins(), vec![-50.0; 64]);
        assert!(SmallSpectrum::from_bins(8000, &[]).points.is_empty());
    }
}
