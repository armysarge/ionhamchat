//! Messages passed on by another station (relay/1, minor 5).
//!
//! The sender names the whole route. What it writes is sealed: every station
//! passes the same bytes on, so the signature inside covers all of them.
//!
//! ```text
//! RELAY_MESSAGE (0x50): minutes left (u16), then the sealed message:
//!   version (1) · kind (1 = chat) · written (u32, Unix s) · lifetime (u16, min)
//!   origin · number of relays (1..=3) · each relay · destination
//!   text length (u16) · text (UTF-8) · signature length (0 or 64) · signature
//! RELAY_ANSWER (0x51): what is answered (1 message, 2 status) · code
//! RELAY_STATUS (0x52): code · when (u32, Unix s) · by · signature length · signature
//! ```
//!
//! A callsign is a length byte and that many bytes. The frame's object id is
//! the message's own id in all three. Integers are big-endian.

use crate::beacon::valid_call;
use crate::signed::push_short;
use crate::{Frame, FrameType, ObjectId, ProtocolError};

pub const VERSION: u8 = 1;
pub const KIND_CHAT: u8 = 1;
pub const MAX_CALL: usize = 15;
pub const MAX_RELAYS: usize = 3;
pub const MAX_TEXT: usize = 1000;
/// Lifetimes in minutes: 1 to 72 hours.
pub const MIN_LIFETIME: u16 = 60;
pub const MAX_LIFETIME: u16 = 72 * 60;
pub const SIGNATURE_LEN: usize = 64;
/// The largest sealed message.
pub const MAX_SEALED: usize = 1
    + 1
    + 4
    + 2
    + (1 + MAX_CALL)
    + 1
    + MAX_RELAYS * (1 + MAX_CALL)
    + (1 + MAX_CALL)
    + 2
    + MAX_TEXT
    + 1
    + SIGNATURE_LEN;
pub const MAX_MESSAGE_FRAME: usize = 2 + MAX_SEALED;
pub const ANSWER_LEN: usize = 2;
pub const MAX_STATUS: usize = 1 + 4 + (1 + MAX_CALL) + 1 + SIGNATURE_LEN;

pub const MESSAGE_LABEL: &[u8] = b"IonHamChat relay v1";
pub const STATUS_LABEL: &[u8] = b"IonHamChat relay status v1";

fn bad(msg: impl Into<String>) -> ProtocolError {
    ProtocolError::BadPayload(msg.into())
}

/// Reads fields off the front of a payload; never past its end.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], ProtocolError> {
        if self.0.len() < n {
            return Err(bad("relay payload cut short"));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, ProtocolError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, ProtocolError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn call(&mut self) -> Result<String, ProtocolError> {
        let n = self.u8()? as usize;
        let c = std::str::from_utf8(self.take(n)?).map_err(|_| bad("relay callsign is not text"))?;
        if !valid_call(c) {
            return Err(bad("invalid callsign in a relay payload"));
        }
        Ok(c.to_string())
    }
    fn signature(&mut self) -> Result<Option<[u8; SIGNATURE_LEN]>, ProtocolError> {
        match self.u8()? as usize {
            0 => Ok(None),
            SIGNATURE_LEN => Ok(Some(self.take(SIGNATURE_LEN)?.try_into().expect("64 bytes"))),
            n => Err(bad(format!("relay signature of {n} bytes"))),
        }
    }
    fn end(&self) -> Result<(), ProtocolError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(bad("bytes after a relay payload"))
        }
    }
}

fn push_signature(v: &mut Vec<u8>, sig: Option<&[u8; SIGNATURE_LEN]>) {
    match sig {
        Some(s) => {
            v.push(SIGNATURE_LEN as u8);
            v.extend_from_slice(s);
        }
        None => v.push(0),
    }
}

/// A sealed message, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sealed {
    /// When the origin wrote it, by its own clock (Unix seconds).
    pub written: u32,
    /// Minutes, [`MIN_LIFETIME`] to [`MAX_LIFETIME`].
    pub lifetime: u16,
    pub origin: String,
    /// The stations that pass it on, in order.
    pub relays: Vec<String>,
    pub destination: String,
    pub text: String,
    pub signature: Option<[u8; SIGNATURE_LEN]>,
}

impl Sealed {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        if !(MIN_LIFETIME..=MAX_LIFETIME).contains(&self.lifetime) {
            return Err(bad(format!("relay lifetime of {} minutes", self.lifetime)));
        }
        if !(1..=MAX_RELAYS).contains(&self.relays.len()) {
            return Err(bad(format!("{} relays in a route", self.relays.len())));
        }
        let chain = self.chain();
        if chain.iter().any(|c| !valid_call(c)) {
            return Err(bad("invalid callsign in a relay route"));
        }
        if chain.iter().enumerate().any(|(i, c)| chain[..i].contains(c)) {
            return Err(bad("a callsign is in the relay route twice"));
        }
        if self.text.trim().is_empty() {
            return Err(bad("empty relay message"));
        }
        if self.text.len() > MAX_TEXT {
            return Err(bad(format!("relay text longer than {MAX_TEXT} bytes")));
        }
        Ok(())
    }

    /// Origin, relays, destination.
    pub fn chain(&self) -> Vec<&str> {
        let mut v = vec![self.origin.as_str()];
        v.extend(self.relays.iter().map(String::as_str));
        v.push(&self.destination);
        v
    }

    /// The stations before and after `call` in the route.
    pub fn neighbours(&self, call: &str) -> Option<(Option<&str>, Option<&str>)> {
        let chain = self.chain();
        let i = chain.iter().position(|c| *c == call)?;
        Some((i.checked_sub(1).map(|p| chain[p]), chain.get(i + 1).copied()))
    }

    fn body(&self) -> Vec<u8> {
        let mut v = vec![VERSION, KIND_CHAT];
        v.extend_from_slice(&self.written.to_be_bytes());
        v.extend_from_slice(&self.lifetime.to_be_bytes());
        push_short(&mut v, self.origin.as_bytes());
        v.push(self.relays.len() as u8);
        for r in &self.relays {
            push_short(&mut v, r.as_bytes());
        }
        push_short(&mut v, self.destination.as_bytes());
        v.extend_from_slice(&(self.text.len() as u16).to_be_bytes());
        v.extend_from_slice(self.text.as_bytes());
        v
    }

    /// What the origin signs: the label, the message id and every field but
    /// the signature.
    pub fn signed_message(&self, id: &ObjectId) -> Vec<u8> {
        let mut v = Vec::new();
        push_short(&mut v, MESSAGE_LABEL);
        v.extend_from_slice(&id.0);
        v.extend_from_slice(&self.body());
        v
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        self.validate()?;
        let mut v = self.body();
        push_signature(&mut v, self.signature.as_ref());
        Ok(v)
    }

    pub fn decode(b: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader(b);
        let (version, kind) = (r.u8()?, r.u8()?);
        if (version, kind) != (VERSION, KIND_CHAT) {
            return Err(bad(format!("relay version {version}, kind {kind}")));
        }
        let (written, lifetime, origin) = (r.u32()?, r.u16()?, r.call()?);
        let n = r.u8()? as usize;
        if n > MAX_RELAYS {
            return Err(bad(format!("{n} relays in a route")));
        }
        let relays = (0..n).map(|_| r.call()).collect::<Result<_, _>>()?;
        let destination = r.call()?;
        let len = r.u16()? as usize;
        let text = std::str::from_utf8(r.take(len)?).map_err(|_| bad("relay text is not UTF-8"))?.to_string();
        let signature = r.signature()?;
        r.end()?;
        let s = Sealed { written, lifetime, origin, relays, destination, text, signature };
        s.validate()?;
        Ok(s)
    }
}

/// RELAY_MESSAGE: the sealed bytes exactly as they came, and the minutes left.
pub fn message_frame(id: ObjectId, minutes_left: u16, sealed: &[u8]) -> Result<Frame, ProtocolError> {
    if sealed.len() > MAX_SEALED {
        return Err(bad("sealed relay message too long"));
    }
    let mut p = minutes_left.to_be_bytes().to_vec();
    p.extend_from_slice(sealed);
    Ok(Frame::new(FrameType::RelayMessage, id, p))
}

/// The minutes left and the sealed bytes of a RELAY_MESSAGE.
pub fn parse_message(f: &Frame) -> Result<(u16, &[u8]), ProtocolError> {
    let mut r = Reader(&f.payload);
    Ok((r.u16()?, r.0))
}

/// What a RELAY_ANSWER answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Answered {
    Message = 1,
    Status = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AnswerCode {
    /// Saved: the station that sent it need not keep it.
    Accepted = 0,
    /// Saved, and waiting for the relay's operator.
    AcceptedForReview = 1,
    NotRelaying = 2,
    SenderNotAllowed = 3,
    Full = 4,
    Expired = 5,
    /// The route does not lead from this link's station through us.
    BadRoute = 6,
}

impl AnswerCode {
    pub fn from_u8(v: u8) -> Option<Self> {
        use AnswerCode::*;
        [Accepted, AcceptedForReview, NotRelaying, SenderNotAllowed, Full, Expired, BadRoute]
            .into_iter()
            .find(|c| *c as u8 == v)
    }
    pub fn accepted(self) -> bool {
        matches!(self, AnswerCode::Accepted | AnswerCode::AcceptedForReview)
    }
    /// The stable word stored and shown (`relay.answer.*`).
    pub fn as_str(self) -> &'static str {
        match self {
            AnswerCode::Accepted => "accepted",
            AnswerCode::AcceptedForReview => "review",
            AnswerCode::NotRelaying => "notRelaying",
            AnswerCode::SenderNotAllowed => "notAllowed",
            AnswerCode::Full => "full",
            AnswerCode::Expired => "expired",
            AnswerCode::BadRoute => "badRoute",
        }
    }
}

pub fn answer_frame(id: ObjectId, what: Answered, code: AnswerCode) -> Frame {
    Frame::new(FrameType::RelayAnswer, id, vec![what as u8, code as u8])
}

pub fn parse_answer(f: &Frame) -> Result<(Answered, AnswerCode), ProtocolError> {
    let [what, code] = <[u8; ANSWER_LEN]>::try_from(f.payload.as_slice()).map_err(|_| bad("RELAY_ANSWER length"))?;
    let what = match what {
        1 => Answered::Message,
        2 => Answered::Status,
        n => return Err(bad(format!("RELAY_ANSWER for {n}"))),
    };
    let code = AnswerCode::from_u8(code).ok_or_else(|| bad(format!("RELAY_ANSWER code {code}")))?;
    Ok((what, code))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum StatusCode {
    /// The destination's station has stored it.
    Delivered = 1,
    /// A relay's operator, or a station further on, would not take it.
    Refused = 2,
}

/// What became of a message, on its way back to the origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub code: StatusCode,
    pub at: u32,
    /// The station that says so.
    pub by: String,
    pub signature: Option<[u8; SIGNATURE_LEN]>,
}

impl Status {
    fn body(&self) -> Vec<u8> {
        let mut v = vec![self.code as u8];
        v.extend_from_slice(&self.at.to_be_bytes());
        push_short(&mut v, self.by.as_bytes());
        v
    }

    /// What `by` signs: the label, the message's id, its origin, and the status.
    pub fn signed_message(&self, id: &ObjectId, origin: &str) -> Vec<u8> {
        let mut v = Vec::new();
        push_short(&mut v, STATUS_LABEL);
        v.extend_from_slice(&id.0);
        push_short(&mut v, origin.as_bytes());
        v.extend_from_slice(&self.body());
        v
    }

    pub fn encode(&self) -> Result<Vec<u8>, ProtocolError> {
        if !valid_call(&self.by) {
            return Err(bad("invalid callsign in a relay status"));
        }
        let mut v = self.body();
        push_signature(&mut v, self.signature.as_ref());
        Ok(v)
    }

    pub fn decode(b: &[u8]) -> Result<Self, ProtocolError> {
        let mut r = Reader(b);
        let code = match r.u8()? {
            1 => StatusCode::Delivered,
            2 => StatusCode::Refused,
            n => return Err(bad(format!("relay status {n}"))),
        };
        let s = Status { code, at: r.u32()?, by: r.call()?, signature: r.signature()? };
        r.end()?;
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sealed() -> Sealed {
        Sealed {
            written: 0x0102_0304,
            lifetime: 1440,
            origin: "ZS6ABC".into(),
            relays: vec!["ZS5R".into()],
            destination: "ZS1B-7".into(),
            text: "Hé".into(),
            signature: None,
        }
    }

    #[test]
    fn the_sealed_layout_is_fixed() {
        let mut want = vec![1u8, 1, 1, 2, 3, 4, 0x05, 0xA0, 6];
        want.extend(b"ZS6ABC");
        want.extend([1, 4]);
        want.extend(b"ZS5R");
        want.push(6);
        want.extend(b"ZS1B-7");
        want.extend([0, 3]);
        want.extend("Hé".as_bytes());
        want.push(0);
        assert_eq!(sealed().encode().unwrap(), want);
        assert_eq!(Sealed::decode(&want).unwrap(), sealed());
        let f = message_frame(ObjectId([9; 16]), 60, &want).unwrap();
        assert_eq!(&f.payload[..2], [0, 60]);
        assert_eq!(parse_message(&f).unwrap(), (60, want.as_slice()));
    }

    #[test]
    fn the_largest_message_fits_its_frame() {
        let call = |c: char| format!("{c}{}", "A".repeat(14));
        let s = Sealed {
            origin: call('A'),
            relays: vec![call('B'), call('C'), call('D')],
            destination: call('E'),
            text: "x".repeat(MAX_TEXT),
            signature: Some([7; 64]),
            ..sealed()
        };
        let b = s.encode().unwrap();
        assert_eq!((b.len(), MAX_SEALED), (1156, 1156));
        assert_eq!(Sealed::decode(&b).unwrap(), s);
        assert!(crate::encode(&message_frame(ObjectId::ZERO, 1, &b).unwrap()).is_ok());
        assert!(Sealed { text: "x".repeat(MAX_TEXT + 1), ..s }.encode().is_err());
    }

    #[test]
    fn every_cut_and_every_extra_byte_is_refused() {
        let signed = Sealed { signature: Some([3; 64]), ..sealed() }.encode().unwrap();
        for b in [sealed().encode().unwrap(), signed] {
            for n in 0..b.len() {
                assert!(Sealed::decode(&b[..n]).is_err(), "{n} bytes");
            }
            assert!(Sealed::decode(&[b.as_slice(), &[0]].concat()).is_err());
        }
        let st = Status { code: StatusCode::Delivered, at: 5, by: "ZS1B".into(), signature: Some([1; 64]) };
        let b = st.encode().unwrap();
        for n in 0..b.len() {
            assert!(Status::decode(&b[..n]).is_err(), "{n} bytes");
        }
        assert!(Status::decode(&[b.as_slice(), &[0]].concat()).is_err());
        assert_eq!(Status::decode(&b).unwrap(), st);
    }

    #[test]
    fn a_route_must_be_whole_and_without_repeats() {
        let with = |relays: &[&str]| Sealed { relays: relays.iter().map(|r| r.to_string()).collect(), ..sealed() };
        assert!(with(&[]).encode().is_err());
        assert!(with(&["A1A", "B1B", "C1C"]).encode().is_ok());
        assert!(with(&["A1A", "B1B", "C1C", "D1D"]).encode().is_err());
        for twice in [&["ZS6ABC"][..], &["ZS1B-7"], &["A1A", "A1A"]] {
            assert!(with(twice).encode().is_err(), "{twice:?}");
        }
        assert!(with(&["zs5r"]).encode().is_err(), "callsigns are upper case on the air");
        for lifetime in [0, 59, 4321] {
            assert!(Sealed { lifetime, ..sealed() }.encode().is_err());
        }
        assert!(Sealed { text: "  ".into(), ..sealed() }.encode().is_err());
    }

    #[test]
    fn neighbours_follow_the_route() {
        let s = Sealed { relays: vec!["R1A".into(), "R2A".into()], ..sealed() };
        assert_eq!(s.neighbours("ZS6ABC"), Some((None, Some("R1A"))));
        assert_eq!(s.neighbours("R2A"), Some((Some("R1A"), Some("ZS1B-7"))));
        assert_eq!(s.neighbours("ZS1B-7"), Some((Some("R2A"), None)));
        assert_eq!(s.neighbours("ZS1B"), None, "an SSID is another station");
    }

    #[test]
    fn answers_round_trip_and_unknown_codes_are_refused() {
        for v in 0..=6 {
            let code = AnswerCode::from_u8(v).unwrap();
            for what in [Answered::Message, Answered::Status] {
                assert_eq!(parse_answer(&answer_frame(ObjectId::ZERO, what, code)).unwrap(), (what, code));
            }
        }
        for p in [&[1u8][..], &[1, 7], &[3, 0], &[1, 0, 0]] {
            let f = Frame::new(FrameType::RelayAnswer, ObjectId::ZERO, p.to_vec());
            assert!(parse_answer(&f).is_err(), "{p:?}");
        }
    }

    #[test]
    fn signatures_cover_the_id_and_cannot_cross() {
        let (a, b) = (ObjectId([1; 16]), ObjectId([2; 16]));
        let s = sealed();
        assert_ne!(s.signed_message(&a), s.signed_message(&b));
        assert_ne!(s.signed_message(&a), Sealed { text: "Hi".into(), ..s.clone() }.signed_message(&a));
        let st = Status { code: StatusCode::Delivered, at: 5, by: "ZS1B".into(), signature: None };
        assert_ne!(st.signed_message(&a, "ZS6ABC"), st.signed_message(&a, "ZS6ABD"));
        assert_ne!(MESSAGE_LABEL.len(), STATUS_LABEL.len());
    }
}
