//! The radio's own spectrum: the scope data some Icom radios send over their USB
//! cable, on the same line as the commands that tune and key it.
//!
//! The radio sends each picture (a sweep) in 11 or 15 pieces, as CI-V frames of
//! command `27 00`. [`Sweeps`] puts them together again. [`ScopeLink`] is what
//! the app holds: who is watching, the state, and the newest sweep. It outlives
//! the engine, which starts again whenever the rig settings change.

use std::sync::Arc;
use tokio::sync::watch;

/// Our own address on the CI-V line.
pub(super) const CONTROLLER: u8 = 0xE0;
/// The most points in a sweep that is believed (the IC-7300 sends 475).
const MAX_POINTS: usize = 1024;
/// The widths the radio can show, each side of its frequency.
pub const SPANS_HZ: [u32; 8] = [2_500, 5_000, 10_000, 25_000, 50_000, 100_000, 250_000, 500_000];
/// Most radios send their scope data at this speed only.
pub const SCOPE_BAUD: u32 = 115_200;
/// The points go from 0 to this, whatever the radio's own scale is.
pub const POINT_MAX: u8 = 160;

/// A radio that sends its scope data, from Icom's manuals and wfview's radio
/// files. Only the IC-7300 is here to be tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    name: &'static str,
    /// The strongest point on the radio's own scale.
    full: u8,
    /// Its USB port has no speed of its own; the others send only at 115200.
    pub any_speed: bool,
}

const fn model(name: &'static str, full: u8, any_speed: bool) -> Model {
    Model { name, full, any_speed }
}

/// The IC-7300MK2 goes by the IC-7300's name. The IC-9700 and IC-905 send it
/// too, but only on bands the app does not tune to.
const MODELS: [Model; 6] = [
    model("IC-7300", 160, false),
    model("IC-705", 160, true),
    model("IC-7610", 200, false),
    model("IC-7760", 200, false),
    model("IC-7850", 200, false),
    model("IC-7851", 200, false),
];

impl Model {
    /// The one a radio of this name is, if its spectrum can be shown.
    pub fn of(radio: &str) -> Option<Model> {
        MODELS.into_iter().find(|m| radio.contains(m.name))
    }
}

/// One picture of the band.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sweep {
    /// The first and the last point's frequency. Near 0 Hz the first may be negative.
    pub low_hz: i64,
    pub high_hz: i64,
    /// The picture follows the radio's frequency (its Center mode).
    pub centred: bool,
    /// 0 to [`POINT_MAX`], on the radio's own scale. Empty: the radio is tuned
    /// outside what its scope can show.
    pub points: Vec<u8>,
}

/// How the radio's spectrum is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScopeState {
    #[default]
    Off,
    /// Being asked for, or the radio does not answer yet.
    Starting,
    On,
    /// The radio refused: its USB port is linked to REMOTE, or not at 115200.
    Refused,
    /// The radio agreed, but nothing came.
    NoData,
    /// Switched off by the app, as the radio's answers to its commands were lost.
    Stopped,
}

/// What the app asks of the radio's scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Want {
    /// How many are watching.
    pub viewers: usize,
    /// Counts up with each new viewer: a scope that gave up is tried again.
    pub attempt: u64,
    /// The width last asked for, and how often one was asked for.
    pub span_hz: u32,
    pub span_seq: u64,
}

#[derive(Debug)]
struct Shared {
    want: watch::Sender<Want>,
    state: watch::Sender<ScopeState>,
    sweep: watch::Sender<Option<Arc<Sweep>>>,
}

/// The app's end of the radio's spectrum.
#[derive(Debug, Clone)]
pub struct ScopeLink(Arc<Shared>);

impl Default for ScopeLink {
    fn default() -> Self {
        ScopeLink(Arc::new(Shared {
            want: watch::channel(Want::default()).0,
            state: watch::channel(ScopeState::Off).0,
            sweep: watch::channel(None).0,
        }))
    }
}

/// Someone looks at the radio's spectrum: the radio sends it until the last
/// of these is dropped.
#[derive(Debug)]
pub struct ScopeViewer(ScopeLink);

impl Drop for ScopeViewer {
    fn drop(&mut self) {
        self.0 .0.want.send_modify(|w| w.viewers = w.viewers.saturating_sub(1));
    }
}

impl ScopeLink {
    #[must_use = "the spectrum stops when this is dropped"]
    pub fn view(&self) -> ScopeViewer {
        self.0.want.send_modify(|w| {
            w.viewers += 1;
            w.attempt += 1;
        });
        ScopeViewer(self.clone())
    }

    /// Show `hz` each side of the radio's frequency, on the radio too. False:
    /// the radio has no such width.
    pub fn set_span(&self, hz: u32) -> bool {
        if !SPANS_HZ.contains(&hz) {
            return false;
        }
        self.0.want.send_modify(|w| {
            w.span_hz = hz;
            w.span_seq += 1;
        });
        true
    }

    pub fn state(&self) -> watch::Receiver<ScopeState> {
        self.0.state.subscribe()
    }

    /// The newest sweep; `None` while there is none.
    pub fn sweeps(&self) -> watch::Receiver<Option<Arc<Sweep>>> {
        self.0.sweep.subscribe()
    }

    pub(super) fn want(&self) -> Want {
        *self.0.want.borrow()
    }

    /// Nobody looks, and nothing is left to switch off.
    pub(super) fn idle(&self) -> bool {
        self.want().viewers == 0 && *self.0.state.borrow() == ScopeState::Off
    }

    pub(super) fn set_state(&self, state: ScopeState) {
        self.0.state.send_if_modified(|s| std::mem::replace(s, state) != state);
        if state != ScopeState::On {
            self.0.sweep.send_if_modified(|s| s.take().is_some());
        }
    }

    pub(super) fn publish(&self, sweep: Sweep) {
        self.0.sweep.send_replace(Some(Arc::new(sweep)));
    }
}

/// A frame to the radio at `addr`.
pub(super) fn frame(addr: u8, body: &[u8]) -> Vec<u8> {
    [&[0xFE, 0xFE, addr, CONTROLLER], body, &[0xFD]].concat()
}

/// `27 15`: the width each side, as 5 bytes of BCD, the smallest digits first.
pub(super) fn span_body(hz: u32) -> Vec<u8> {
    let mut body = vec![0x27, 0x15, 0x00];
    let mut left = hz;
    for _ in 0..5 {
        let two = (left % 100) as u8;
        body.push(((two / 10) << 4) | (two % 10));
        left /= 100;
    }
    body
}

fn bcd(b: u8) -> Option<u8> {
    (b >> 4 < 10 && b & 15 < 10).then_some((b >> 4) * 10 + (b & 15))
}

/// 5 bytes of BCD, the smallest digits first; an F in front means below 0 Hz.
fn hz(bytes: &[u8]) -> Option<i64> {
    let (&top, rest) = bytes.split_last()?;
    let (negative, top) = if top >> 4 == 0xF { (true, top & 15) } else { (false, top) };
    let mut n = i64::from(bcd(top)?);
    for b in rest.iter().rev() {
        n = n * 100 + i64::from(bcd(*b)?);
    }
    Some(if negative { -n } else { n })
}

/// Puts the pieces of a sweep together. A sweep with a piece missing is
/// dropped whole: nothing is drawn that was not received.
#[derive(Debug)]
pub(super) struct Sweeps {
    /// The strongest point the radio sends.
    full: u8,
    sweep: Option<Sweep>,
    next: u8,
}

impl Sweeps {
    pub fn of(model: Model) -> Sweeps {
        Sweeps { full: model.full, sweep: None, next: 0 }
    }

    fn points(&self, raw: &[u8]) -> Vec<u8> {
        let full = u16::from(self.full);
        raw.iter().map(|p| (u16::from(*p).min(full) * u16::from(POINT_MAX) / full) as u8).collect()
    }

    /// Take one `27 00` frame; the sweep it completes, if it does.
    pub fn take(&mut self, frame: &[u8]) -> Option<Sweep> {
        // The second receiver's picture may come between the pieces of the first's.
        if let [0xFE, 0xFE, _, _, 0x27, 0x00, 0x01, ..] = frame {
            return None;
        }
        let [0xFE, 0xFE, _, _, 0x27, 0x00, 0x00, piece, last, data @ .., 0xFD] = frame else {
            self.sweep = None;
            return None;
        };
        let (piece, last) = (bcd(*piece)?, bcd(*last)?);
        if piece == 1 {
            self.sweep = self.first(data);
            self.next = 2;
        } else {
            if piece != self.next {
                self.sweep = None;
            }
            let points = self.points(data);
            let s = self.sweep.as_mut()?;
            if s.points.len() + data.len() > MAX_POINTS {
                self.sweep = None;
                return None;
            }
            s.points.extend(points);
            self.next += 1;
        }
        // Out of range: the first piece is all there is to say.
        let whole = piece == last || matches!((&self.sweep, data.get(11)), (Some(_), Some(1)) if piece == 1);
        if whole {
            self.sweep.take()
        } else {
            None
        }
    }

    fn first(&self, data: &[u8]) -> Option<Sweep> {
        let mode = *data.first()?;
        let (a, b) = (hz(data.get(1..6)?)?, hz(data.get(6..11)?)?);
        let centred = mode == 0;
        // Center mode gives the middle and the width each side; the others the two edges.
        let (low_hz, high_hz) = if centred { (a - b, a + b) } else { (a, b) };
        // Some firmware sends the points with the first piece (one-piece sweeps over LAN).
        let points = self.points(data.get(12..).unwrap_or_default());
        (low_hz < high_hz).then_some(Sweep { low_hz, high_hz, centred, points })
    }
}

#[cfg(any(test, feature = "fake"))]
pub mod fake {
    /// The 11 frames of one sweep, as an IC-7300 in Center mode sends them.
    pub fn sweep(centre_hz: u64, span_hz: u32, points: &[u8]) -> Vec<Vec<u8>> {
        pieces(0x94, 11, centre_hz, span_hz, points)
    }

    /// The same from the radio at `addr`, in `last` pieces.
    pub fn pieces(addr: u8, last: u8, centre_hz: u64, span_hz: u32, points: &[u8]) -> Vec<Vec<u8>> {
        let digits = |hz: u64| {
            let mut left = hz;
            (0..5).map(move |_| {
                let two = (left % 100) as u8;
                left /= 100;
                ((two / 10) << 4) | (two % 10)
            })
        };
        let piece = |n: u8, data: &[u8]| {
            let two = |n: u8| ((n / 10) << 4) | (n % 10);
            [&[0xFE, 0xFE, 0xE0, addr, 0x27, 0x00, 0x00, two(n), two(last)], data, &[0xFD]].concat()
        };
        let mut info = vec![0];
        info.extend(digits(centre_hz).chain(digits(span_hz.into())));
        info.push(0);
        let mut out = vec![piece(1, &info)];
        let mut chunks = points.chunks(50);
        for n in 2..=last {
            out.push(piece(n, chunks.next().unwrap_or_default()));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ic7300() -> Sweeps {
        Sweeps::of(Model::of("Icom IC-7300").unwrap())
    }

    #[test]
    fn a_finer_picture_on_another_scale_is_drawn_on_ours() {
        let raw: Vec<u8> = (0..689u32).map(|i| (i % 201) as u8).collect();
        let mut frames = fake::pieces(0x98, 15, 14_106_500, 25_000, &raw);
        // The second receiver's picture lies between the pieces.
        let mut sub = fake::pieces(0x98, 15, 7_100_000, 25_000, &raw);
        for f in &mut sub {
            f[6] = 1;
        }
        for i in (1..frames.len()).rev() {
            frames.insert(i, sub[i].clone());
        }
        let got = all(&mut Sweeps::of(Model::of("Icom IC-7610").unwrap()), &frames);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].low_hz, got[0].points.len()), (14_081_500, 689));
        assert_eq!((got[0].points[100], got[0].points[200]), (80, POINT_MAX));
    }

    #[test]
    fn the_radios_whose_spectrum_can_be_shown() {
        let shown: Vec<String> = super::super::file::builtin()
            .into_iter()
            .filter(|r| Model::of(&r.name).is_some())
            .map(|r| r.name)
            .collect();
        let want = ["705", "7300", "7300MK2", "7610", "7760", "7850/7851"].map(|n| format!("Icom IC-{n}"));
        assert_eq!(shown, want);
    }

    fn points() -> Vec<u8> {
        (0..475u32).map(|i| (i % 161) as u8).collect()
    }

    fn all(s: &mut Sweeps, frames: &[Vec<u8>]) -> Vec<Sweep> {
        frames.iter().filter_map(|f| s.take(f)).collect()
    }

    #[test]
    fn eleven_pieces_make_one_sweep() {
        let got = all(&mut ic7300(), &fake::sweep(14_106_500, 25_000, &points()));
        let want = Sweep { low_hz: 14_081_500, high_hz: 14_131_500, centred: true, points: points() };
        assert_eq!(got, [want]);
    }

    #[test]
    fn a_sweep_with_a_piece_missing_is_dropped_and_the_next_one_is_whole() {
        let mut s = ic7300();
        for lost in 0..11 {
            let mut frames = fake::sweep(7_100_000, 50_000, &points());
            frames.remove(lost);
            assert!(all(&mut s, &frames).is_empty(), "piece {lost} was lost");
            assert_eq!(all(&mut s, &fake::sweep(7_100_000, 50_000, &points())).len(), 1);
        }
    }

    #[test]
    fn the_edges_come_as_they_are_in_fixed_mode() {
        let mut frames = fake::sweep(0, 0, &points());
        frames[0] =
            [&[0xFE, 0xFE, 0xE0, 0x94, 0x27, 0, 0, 1, 0x11, 1][..], &[0, 0, 0, 0x14, 0, 0, 0, 0x35, 0x14, 0, 0, 0xFD]]
                .concat();
        let got = all(&mut ic7300(), &frames).remove(0);
        assert_eq!((got.low_hz, got.high_hz, got.centred), (14_000_000, 14_350_000, false));
    }

    #[test]
    fn out_of_range_has_no_points_and_a_low_edge_may_be_below_zero() {
        let mut first = fake::sweep(7_100_000, 50_000, &[]).remove(0);
        let at = first.len() - 2;
        first[at] = 1;
        assert!(ic7300().take(&first).unwrap().points.is_empty());
        assert_eq!(hz(&[0, 0, 0x47, 0, 0xF0]), Some(-470_000));
    }

    #[test]
    fn what_is_not_scope_data_is_never_a_sweep() {
        let mut s = ic7300();
        for f in [&[][..], &[0xFE, 0xFE, 0xE0, 0x94, 0x27, 0xFD], &[0xFE; 40], &[0xFF; 40]] {
            assert_eq!(s.take(f), None);
        }
        // Digits that are no digits.
        let mut frames = fake::sweep(7_100_000, 50_000, &points());
        frames[0][11] = 0xAB;
        assert!(all(&mut s, &frames).is_empty());
        // More points than any radio sends.
        s.take(&fake::sweep(7_100_000, 50_000, &[])[0]);
        let huge = [&[0xFE, 0xFE, 0xE0, 0x94, 0x27, 0, 0, 2, 0x11][..], &[1; 2000], &[0xFD]].concat();
        assert_eq!(s.take(&huge), None);
    }

    #[test]
    fn the_width_is_written_as_the_radio_reads_it() {
        assert_eq!(span_body(2_500), [0x27, 0x15, 0, 0x00, 0x25, 0, 0, 0]);
        assert_eq!(span_body(250_000), [0x27, 0x15, 0, 0, 0, 0x25, 0, 0]);
        assert!(!ScopeLink::default().set_span(3_000));
    }

    #[test]
    fn the_last_viewer_to_go_ends_it() {
        let link = ScopeLink::default();
        let (a, b) = (link.view(), link.view());
        drop(a);
        assert_eq!(link.want().viewers, 1);
        drop(b);
        assert_eq!(link.want().viewers, 0);
    }
}
