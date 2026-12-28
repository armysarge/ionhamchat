//! Planned contacts (plan/1, minor 7): two stations agree a time and a
//! frequency to meet.
//!
//! ```text
//! PLAN_PROPOSE (0x60): start (u32, Unix s) · sender's clock (u32, Unix s)
//!   repeat (0 never, 1 daily, 2 weekly) · who calls (1 the sender, 2 the other)
//!   frequency (u32, Hz) · mode (MCB/1 mode code) · modem (1..=5, 0 not said)
//!   note length (0..=64) · note (UTF-8)
//!   length of the replaced plan's id (0 or 16) · that id
//! PLAN_ANSWER (0x61): code · sender's clock (u32, Unix s)
//! PLAN_CANCEL (0x62): nothing
//! ```
//!
//! The frame's object id names the plan in all three. Integers are big-endian.
//! Nothing confirms a proposal but its answer, so a proposal goes again on
//! each link until it is answered, and a repeat is answered again. A
//! cancellation is answered with [`AnswerCode::Cancelled`].

use crate::beacon::Mode;
use crate::payload::{disguising, MAX_FREQ_HZ};
use crate::signed::push_short;
use crate::{Frame, FrameType, ObjectId, ProtocolError};

/// The longest note, in bytes.
pub const MAX_NOTE: usize = 64;
const ID_LEN: usize = 16;
pub const MAX_PROPOSAL: usize = 4 + 4 + 1 + 1 + 4 + 1 + 1 + (1 + MAX_NOTE) + (1 + ID_LEN);
pub const ANSWER_LEN: usize = 5;

fn bad(msg: impl Into<String>) -> ProtocolError {
    ProtocolError::BadPayload(msg.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Repeat {
    Never = 0,
    Daily = 1,
    Weekly = 2,
}

impl Repeat {
    fn from_u8(v: u8) -> Option<Self> {
        [Repeat::Never, Repeat::Daily, Repeat::Weekly].into_iter().find(|r| *r as u8 == v)
    }
}

/// The modem both stations are to use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PlanModem {
    Unspecified = 0,
    Mercury = 1,
    VaraHf = 2,
    Xara = 3,
    Data2g = 4,
    Aether = 5,
}

impl PlanModem {
    /// A modem this version does not know reads as not said.
    fn from_u8(v: u8) -> Self {
        use PlanModem::*;
        [Mercury, VaraHf, Xara, Data2g, Aether].into_iter().find(|m| *m as u8 == v).unwrap_or(Unspecified)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    /// When it starts (Unix seconds); for a repeating plan, the first time.
    pub start: u32,
    /// The sender's clock when the proposal went out.
    pub clock: u32,
    pub repeat: Repeat,
    /// The station that proposes is the one that calls.
    pub sender_calls: bool,
    pub freq_hz: u32,
    pub mode: Mode,
    pub modem: PlanModem,
    pub note: String,
    /// The plan this one takes the place of, if any.
    pub replaces: Option<ObjectId>,
}

impl Proposal {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(1..=MAX_FREQ_HZ).contains(&self.freq_hz.into()) {
            return Err(bad(format!("plan frequency of {} Hz", self.freq_hz)));
        }
        if self.note.len() > MAX_NOTE {
            return Err(bad(format!("plan note longer than {MAX_NOTE} bytes")));
        }
        if self.note.chars().any(disguising) {
            return Err(bad("plan note has a control, zero-width or bidirectional character"));
        }
        Ok(())
    }

    pub fn to_frame(&self, id: ObjectId) -> Result<Frame, ProtocolError> {
        self.validate()?;
        let mut v = Vec::with_capacity(MAX_PROPOSAL);
        v.extend_from_slice(&self.start.to_be_bytes());
        v.extend_from_slice(&self.clock.to_be_bytes());
        v.push(self.repeat as u8);
        v.push(if self.sender_calls { 1 } else { 2 });
        v.extend_from_slice(&self.freq_hz.to_be_bytes());
        v.push(self.mode.code());
        v.push(self.modem as u8);
        push_short(&mut v, self.note.as_bytes());
        push_short(&mut v, self.replaces.as_ref().map_or(&[], |r| &r.0));
        Ok(Frame::new(FrameType::PlanPropose, id, v))
    }

    pub fn from_frame(f: &Frame) -> Result<Self, ProtocolError> {
        let mut rest = f.payload.as_slice();
        let mut take = |n: usize| {
            let (head, tail) = rest.split_at_checked(n).ok_or_else(|| bad("plan cut short"))?;
            rest = tail;
            Ok::<&[u8], ProtocolError>(head)
        };
        let u32_of = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
        let start = u32_of(take(4)?);
        let clock = u32_of(take(4)?);
        let repeat = take(1)?[0];
        let repeat = Repeat::from_u8(repeat).ok_or_else(|| bad(format!("plan repeat {repeat}")))?;
        let sender_calls = match take(1)?[0] {
            1 => true,
            2 => false,
            n => return Err(bad(format!("plan caller {n}"))),
        };
        let freq_hz = u32_of(take(4)?);
        let mode = take(1)?[0];
        let mode = Mode::from_code(mode).ok_or_else(|| bad(format!("plan mode {mode}")))?;
        let modem = PlanModem::from_u8(take(1)?[0]);
        let n = take(1)?[0] as usize;
        let note = std::str::from_utf8(take(n)?).map_err(|_| bad("plan note is not UTF-8"))?.to_string();
        let replaces = match take(1)?[0] as usize {
            0 => None,
            ID_LEN => Some(ObjectId(take(ID_LEN)?.try_into().expect("16 bytes"))),
            n => return Err(bad(format!("replaced plan id of {n} bytes"))),
        };
        if !rest.is_empty() {
            return Err(bad("bytes after a plan"));
        }
        let p = Proposal { start, clock, repeat, sender_calls, freq_hz, mode, modem, note, replaces };
        p.validate()?;
        Ok(p)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AnswerCode {
    Accepted = 1,
    Declined = 2,
    /// The other station's cancellation is noted.
    Cancelled = 3,
    /// Declined by the app: too many plans are waiting there.
    Full = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub code: AnswerCode,
    /// The answering station's clock when the answer went out.
    pub clock: u32,
}

impl Answer {
    pub fn to_frame(&self, id: ObjectId) -> Frame {
        let mut v = vec![self.code as u8];
        v.extend_from_slice(&self.clock.to_be_bytes());
        Frame::new(FrameType::PlanAnswer, id, v)
    }

    pub fn from_frame(f: &Frame) -> Result<Self, ProtocolError> {
        let [code, clock @ ..] =
            <[u8; ANSWER_LEN]>::try_from(f.payload.as_slice()).map_err(|_| bad("PLAN_ANSWER length"))?;
        use AnswerCode::*;
        let code = [Accepted, Declined, Cancelled, Full]
            .into_iter()
            .find(|c| *c as u8 == code)
            .ok_or_else(|| bad(format!("PLAN_ANSWER code {code}")))?;
        Ok(Answer { code, clock: u32::from_be_bytes(clock) })
    }
}

/// Put `clock` into a proposal or an answer that is about to go out: it may
/// have waited since it was made. Any other frame is left alone.
pub fn stamp(f: &mut Frame, clock: u32) {
    let at = match f.ftype {
        FrameType::PlanPropose => 4..8,
        FrameType::PlanAnswer => 1..5,
        _ => return,
    };
    if let Some(b) = f.payload.get_mut(at) {
        b.copy_from_slice(&clock.to_be_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: ObjectId = ObjectId([9; 16]);

    fn plan() -> Proposal {
        Proposal {
            start: 0x0102_0304,
            clock: 0x0A0B_0C0D,
            repeat: Repeat::Weekly,
            sender_calls: true,
            freq_hz: 7_105_000,
            mode: Mode::PktUsb,
            modem: PlanModem::VaraHf,
            note: "Hé".into(),
            replaces: None,
        }
    }

    #[test]
    fn the_layout_is_fixed() {
        let mut want = vec![1u8, 2, 3, 4, 10, 11, 12, 13, 2, 1, 0x00, 0x6C, 0x69, 0xE8, 3, 2, 3];
        want.extend("Hé".as_bytes());
        want.push(0);
        let f = plan().to_frame(ID).unwrap();
        assert_eq!((f.ftype, f.id, &f.payload), (FrameType::PlanPropose, ID, &want));
        assert_eq!(Proposal::from_frame(&f).unwrap(), plan());

        let other = Proposal { sender_calls: false, replaces: Some(ObjectId([5; 16])), ..plan() };
        let f = other.to_frame(ID).unwrap();
        *want.last_mut().unwrap() = 16;
        want[9] = 2;
        want.extend([5; 16]);
        assert_eq!(f.payload, want);
        assert_eq!(Proposal::from_frame(&f).unwrap(), other);

        let a = Answer { code: AnswerCode::Declined, clock: 0x0102_0304 };
        assert_eq!(a.to_frame(ID).payload, [2, 1, 2, 3, 4]);
    }

    #[test]
    fn a_plan_is_small_and_the_largest_fits_its_frame() {
        let on_air = |p: &Proposal| crate::encode(&p.to_frame(ID).unwrap()).unwrap().len();
        assert_eq!(on_air(&Proposal { note: "x".repeat(20), ..plan() }), 66);
        let largest = Proposal { note: "x".repeat(MAX_NOTE), replaces: Some(ID), ..plan() };
        assert_eq!(largest.to_frame(ID).unwrap().payload.len(), MAX_PROPOSAL);
        assert!(crate::encode(&largest.to_frame(ID).unwrap()).is_ok());
        assert!(Proposal { note: "x".repeat(MAX_NOTE + 1), ..plan() }.to_frame(ID).is_err());
    }

    #[test]
    fn every_cut_and_every_extra_byte_is_refused() {
        for p in [plan(), Proposal { replaces: Some(ID), ..plan() }] {
            let b = p.to_frame(ID).unwrap().payload;
            let read = |b: &[u8]| Proposal::from_frame(&Frame::new(FrameType::PlanPropose, ID, b.to_vec()));
            for n in 0..b.len() {
                assert!(read(&b[..n]).is_err(), "{n} bytes");
            }
            assert!(read(&[b.as_slice(), &[0]].concat()).is_err());
        }
    }

    #[test]
    fn values_that_mean_nothing_are_refused() {
        let with = |at: usize, v: u8| {
            let mut f = plan().to_frame(ID).unwrap();
            f.payload[at] = v;
            Proposal::from_frame(&f)
        };
        for (at, v) in [(8, 3), (9, 0), (9, 3), (14, 7), (16, 2), (10, 0xFF), (17, b'\n'), (18, 0xFF)] {
            assert!(with(at, v).is_err(), "byte {at} = {v}");
        }
        assert_eq!(with(15, 6).unwrap().modem, PlanModem::Unspecified, "a later version's modem");
        assert!(Proposal { freq_hz: 0, ..plan() }.to_frame(ID).is_err());
        assert!(Proposal { note: "a\u{202e}b".into(), ..plan() }.to_frame(ID).is_err());
    }

    #[test]
    fn answers_round_trip_and_unknown_codes_are_refused() {
        use AnswerCode::*;
        for code in [Accepted, Declined, Cancelled, Full] {
            let a = Answer { code, clock: 7 };
            assert_eq!(Answer::from_frame(&a.to_frame(ID)).unwrap(), a);
        }
        for p in [&[][..], &[1], &[0, 0, 0, 0, 0], &[5, 0, 0, 0, 0], &[1, 0, 0, 0, 0, 0]] {
            assert!(Answer::from_frame(&Frame::new(FrameType::PlanAnswer, ID, p.to_vec())).is_err(), "{p:?}");
        }
    }

    #[test]
    fn the_clock_is_set_as_a_frame_goes_out() {
        let mut f = plan().to_frame(ID).unwrap();
        stamp(&mut f, 77);
        assert_eq!(Proposal::from_frame(&f).unwrap(), Proposal { clock: 77, ..plan() });
        let mut f = Answer { code: AnswerCode::Accepted, clock: 0 }.to_frame(ID);
        stamp(&mut f, 77);
        assert_eq!(Answer::from_frame(&f).unwrap().clock, 77);
        let mut f = Frame::empty(FrameType::PlanCancel, ID);
        stamp(&mut f, 77);
        assert!(f.payload.is_empty());
    }
}
