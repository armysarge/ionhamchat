//! XARA's own spectrum and link details, from the WebSocket behind its web
//! page (`--ui-port`, 8080 in its Windows and Linux apps). Read only: the one
//! thing sent is `WATERFALL ON`, which any viewer of the page may ask for.
//! XARA's controls (tune, drive, abort, settings) are never used.
//!
//! Like Mercury's telemetry it is optional, and everything in it comes from
//! another process: sizes and scales are checked before they are used.

use crate::sound::MERCURY_SCALE_DB;
use crate::telemetry::{dial_ws, jitter, run, Frame, Heard, HeardConn, Outbox, Side, Spectrum, Status, TelemetryMsg};
use crate::telemetry::{DIAL_TIMEOUT, MAX_TEXT_FRAME};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

const SIDE: Side = Side { name: "XARA", sends: "status" };
/// Where XARA's Windows and Linux apps serve their page.
pub const PORT: u16 = 8080;
/// What a bin at XARA's floor reads: it holds nothing XARA could measure, so
/// it counts as no sound.
const EMPTY_DB: f32 = -232.0;
/// The longest mode name kept.
const MODE_MAX: usize = 48;

/// How to read a waterfall row, as XARA describes it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Scale {
    row: u8,
    bins: u16,
    /// Twice the audio the bins span.
    sample_rate: u16,
    floor_db: f64,
    step_db: f64,
}

impl Scale {
    fn parse(v: &Value) -> Option<Scale> {
        let num = |k: &str| v.get(k).and_then(Value::as_f64).filter(|n| n.is_finite());
        let bins = v.get("bins").and_then(Value::as_u64).filter(|n| (64..=8192).contains(n))?;
        Some(Scale {
            row: u8::try_from(v.get("row")?.as_u64()?).ok()?,
            bins: bins as u16,
            sample_rate: (2.0 * num("span").filter(|s| (1000.0..=24_000.0).contains(s))?).round() as u16,
            floor_db: num("floor").filter(|f| (-300.0..=0.0).contains(f))?,
            step_db: num("step").filter(|s| *s > 0.0 && *s <= 10.0)?,
        })
    }

    /// One row: its kind, a spare byte, the bin count, then a byte a bin.
    fn read(&self, b: &[u8]) -> Option<Spectrum> {
        let (head, bins) = b.split_at_checked(4)?;
        let told = u16::from_le_bytes([head[2], head[3]]);
        if head[0] != self.row || told != self.bins || bins.len() != usize::from(self.bins) {
            return None;
        }
        let db = |v: &u8| match v {
            0 => EMPTY_DB,
            v => (self.floor_db + f64::from(*v) * self.step_db + MERCURY_SCALE_DB) as f32,
        };
        Some(Spectrum { fft_size: self.bins, sample_rate: self.sample_rate, bins: bins.iter().map(db).collect() })
    }
}

/// What one connection has said so far.
#[derive(Debug, Default)]
struct Page {
    scale: Option<Scale>,
    /// The modes of the link now up, ours and the other station's.
    tx_mode: Option<String>,
    rx_mode: Option<String>,
    told: bool,
}

impl Page {
    fn read(&mut self, frame: Frame) -> Heard {
        match frame {
            Frame::Binary(b) => Heard { spectrum: self.scale.and_then(|s| s.read(&b)), ..Heard::default() },
            Frame::Text(t) if t.len() <= MAX_TEXT_FRAME => match serde_json::from_str::<Value>(&t) {
                Ok(v) => self.text(&v),
                Err(_) => Heard::default(),
            },
            Frame::Text(_) => Heard::default(),
        }
    }

    fn text(&mut self, v: &Value) -> Heard {
        match v.get("t").and_then(Value::as_str) {
            Some("waterfall") => {
                self.scale = Scale::parse(v);
                Heard::default()
            }
            // Ten a second: only a change is passed on.
            Some("status") => Heard { alive: true, msg: self.modes(v).then(|| self.status()), spectrum: None },
            _ => Heard::default(),
        }
    }

    /// Follow the link's modes; true when there is something to pass on.
    fn modes(&mut self, v: &Value) -> bool {
        let before = (self.tx_mode.clone(), self.rx_mode.clone());
        let linked = v.get("peer").and_then(Value::as_str).is_some_and(|p| !p.is_empty());
        if !linked {
            (self.tx_mode, self.rx_mode) = (None, None);
        } else if let Some((tx, mode)) = v.get("bitrate").and_then(mode) {
            *(if tx { &mut self.tx_mode } else { &mut self.rx_mode }) = Some(mode);
        }
        !std::mem::replace(&mut self.told, true) || before != (self.tx_mode.clone(), self.rx_mode.clone())
    }

    fn status(&self) -> TelemetryMsg {
        TelemetryMsg::Status(Status {
            arq_tx_mode: self.tx_mode.clone(),
            arq_rx_mode: self.rx_mode.clone(),
            ..Status::default()
        })
    }
}

/// Whether we sent it, and the waveform's name made safe to show.
fn mode(b: &Value) -> Option<(bool, String)> {
    let name: String = b.get("modulation")?.as_str()?.chars().filter(|c| !c.is_control()).take(MODE_MAX).collect();
    Some((b.get("tx")?.as_bool()?, name)).filter(|(_, name)| !name.is_empty())
}

async fn dial(url: String) -> Result<(HeardConn, Option<Outbox>), String> {
    let (conn, outbox) = dial_ws(url, "XARA").await?;
    let mut outbox = outbox.ok_or("this connection cannot send")?;
    match tokio::time::timeout(DIAL_TIMEOUT, outbox.send("WATERFALL ON".into())).await {
        Err(_) => return Err("XARA's page did not take the request for its spectrum".into()),
        Ok(sent) => sent?,
    }
    let mut page = Page::default();
    Ok((Box::pin(conn.map(move |f| f.map(|f| page.read(f)))), Some(outbox)))
}

/// Follow XARA's page at `host` and `port` until aborted, as
/// [`crate::telemetry::TelemetryClient::spawn`] follows Mercury's telemetry.
pub fn spawn(
    host: &str,
    port: u16,
    out: mpsc::Sender<TelemetryMsg>,
    spectrum: watch::Sender<Option<Arc<Spectrum>>>,
) -> AbortHandle {
    let v6 = host.contains(':') && !host.starts_with('[');
    let url = if v6 { format!("ws://[{host}]:{port}/ws") } else { format!("ws://{host}:{port}/ws") };
    tokio::spawn(run(SIDE, move || dial(url.clone()), None, out, spectrum, jitter)).abort_handle()
}

#[cfg(test)]
mod tests {
    use super::*;

    const WATERFALL: &str =
        r#"{"t":"waterfall","row":1,"span":3000,"bins":512,"floor":-130,"step":0.5,"rate":11.71875}"#;

    fn text(p: &mut Page, t: &str) -> Heard {
        p.read(Frame::Text(t.into()))
    }

    fn row(kind: u8, bins: &[u8]) -> Frame {
        let mut b = vec![kind, 0];
        b.extend_from_slice(&(bins.len() as u16).to_le_bytes());
        b.extend_from_slice(bins);
        Frame::Binary(b)
    }

    #[test]
    fn a_row_is_read_on_the_scale_xara_gives() {
        let mut p = Page::default();
        assert!(p.read(row(1, &[9; 512])).spectrum.is_none(), "no scale yet");
        text(&mut p, WATERFALL);
        let mut bins = [0u8; 512];
        bins[256] = 200;
        let s = p.read(row(1, &bins)).spectrum.expect("a row");
        assert_eq!((s.fft_size, s.sample_rate, s.bins.len()), (512, 6000, 512));
        // -130 + 200/2 dBFS, 26 up onto Mercury's scale; and 1500 Hz.
        assert_eq!(s.bins[256], -4.0);
        assert!(s.bins[0] < -180.0, "an empty bin is no sound");
    }

    #[test]
    fn rows_that_do_not_fit_are_dropped() {
        let mut p = Page::default();
        text(&mut p, WATERFALL);
        for bad in [row(2, &[9; 512]), row(1, &[9; 511]), row(1, &[]), Frame::Binary(vec![1, 0]), {
            // Says 512, holds 10.
            Frame::Binary([&[1u8, 0, 0, 2][..], &[9; 10]].concat())
        }] {
            assert!(p.read(bad.clone()).spectrum.is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_scale_out_of_range_is_not_used() {
        for (from, to) in [
            ("\"bins\":512", "\"bins\":0"),
            ("\"bins\":512", "\"bins\":100000"),
            ("\"span\":3000", "\"span\":0"),
            ("\"span\":3000", "\"span\":1e9"),
            ("\"step\":0.5", "\"step\":-1"),
            ("\"floor\":-130", "\"floor\":\"x\""),
            ("\"row\":1", "\"row\":999"),
        ] {
            let mut p = Page::default();
            text(&mut p, WATERFALL);
            text(&mut p, &WATERFALL.replace(from, to));
            assert!(p.scale.is_none(), "{to}");
        }
    }

    #[test]
    fn the_links_modes_are_told_once_and_forgotten_after_it() {
        let status = |peer: &str, bitrate: &str| format!(r#"{{"t":"status","peer":"{peer}","bitrate":{bitrate}}}"#);
        let sent = |tx: bool, m: &str| format!(r#"{{"level":7,"bps":2412,"tx":{tx},"modulation":"{m}"}}"#);
        let mut p = Page::default();
        let modes = |h: Heard| {
            assert!(h.alive);
            h.msg.map(|m| match m {
                TelemetryMsg::Status(s) => (s.arq_tx_mode, s.arq_rx_mode),
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(modes(text(&mut p, &status("", "null"))), Some((None, None)));
        assert_eq!(modes(text(&mut p, &status("", "null"))), None, "nothing new");
        let (tx, rx) = (Some("OFDM · QPSK".to_string()), Some("4FSK".to_string()));
        let up = status("N0CALL", &sent(true, "OFDM · QPSK"));
        assert_eq!(modes(text(&mut p, &up)), Some((tx.clone(), None)));
        assert_eq!(modes(text(&mut p, &status("N0CALL", &sent(false, "4FSK\\u0007")))), Some((tx, rx)));
        // XARA keeps the last bit rate after the link: it is not this link's.
        assert_eq!(modes(text(&mut p, &status("", &sent(true, "OFDM · QPSK")))), Some((None, None)));
    }

    #[test]
    fn garbage_is_not_a_healthy_link() {
        let mut p = Page::default();
        for t in ["", "{", "[]", r#"{"t":5}"#, r#"{"t":"hello","v":1}"#, &"x".repeat(MAX_TEXT_FRAME + 1)] {
            let h = text(&mut p, t);
            assert!(!h.alive && h.msg.is_none() && h.spectrum.is_none(), "{t:.20}");
        }
    }
}
