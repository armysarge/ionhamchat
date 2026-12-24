//! Control commands with validated arguments. Callsigns cannot carry CR/LF or
//! whitespace into the command line (injection guard, docs/03 §3).

use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Callsign(String);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid callsign {0:?}: 1-15 chars of A-Z, 0-9, '/', '-'")]
pub struct BadCallsign(pub String);

impl Callsign {
    /// Normalise to upper case and validate syntax. Syntax validity is not
    /// licence verification.
    pub fn parse(s: &str) -> Result<Self, BadCallsign> {
        let up = s.trim().to_ascii_uppercase();
        let ok = !up.is_empty()
            && up.len() <= 15
            && up.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/' || b == b'-')
            && up.bytes().any(|b| b.is_ascii_alphanumeric());
        if ok && up == s.trim().to_ascii_uppercase() && !s.contains(['\r', '\n', ' ', '\t']) {
            Ok(Callsign(up))
        } else {
            Err(BadCallsign(s.to_string()))
        }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether Mercury can put this callsign in a CALL, and so place calls
    /// as it: A-Z, 0-9 and '-', at most 14 (1.9.27 `callsign_encodable`,
    /// `CALL_FRAME_MAX_CALLSIGN`). Any callsign can answer: an ACCEPT
    /// carries only CRC16s. With MYCALL set to one that cannot, every
    /// CONNECT is WRONG.
    pub fn can_call(&self) -> bool {
        self.encodable(14)
    }

    /// Whether Mercury can send a CQ from this callsign: as [`Self::can_call`],
    /// at most 15 (`CQ_FRAME_MAX_CALLSIGN`). Otherwise CQFRAME is WRONG.
    pub fn can_cq(&self) -> bool {
        self.encodable(15)
    }

    fn encodable(&self, max: usize) -> bool {
        self.0.len() <= max && self.0.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }
}

impl fmt::Display for Callsign {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bandwidth {
    Bw500,
    Bw2300,
    Bw2750,
}

impl Bandwidth {
    pub fn token(self) -> &'static str {
        match self {
            Bandwidth::Bw500 => "500",
            Bandwidth::Bw2300 => "2300",
            Bandwidth::Bw2750 => "2750",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Data2gOn,
    ChatOn,
    CompressionOff,
    /// `BCAST OPEN <group>`: Data2G answers with the KISS port it gave us.
    BroadcastOpen(&'static str),
    MyCall(Callsign),
    Listen(bool),
    Public(bool),
    Bw(Bandwidth),
    Connect {
        mycall: Callsign,
        theircall: Callsign,
    },
    /// `CONNECT` with every CALL on MFSK, the mode of beacons and broadcasts,
    /// the first one too (Mercury with our 0003 patch; another answers WRONG).
    ConnectMfsk {
        mycall: Callsign,
        theircall: Callsign,
    },
    Disconnect,
    Abort,
    CqFrame {
        source: Callsign,
        bw: Bandwidth,
    },
    /// A CQ on MFSK, as [`Command::ConnectMfsk`]: about 13 s on the air
    /// instead of 3.3 s on DATAC16.
    CqFrameMfsk {
        source: Callsign,
        bw: Bandwidth,
    },
    /// Listen mode index (`MODE n`). Mercury answers a bare `BUSY` while an ARQ
    /// session is up, so only send it while the link is idle.
    Mode(u8),
    BusyDetect(bool),
    /// The busy detector's settings (`BusySettings`), one command each;
    /// Mercury answers WRONG outside the range, or for a threshold and
    /// hysteresis less than 6 dB apart.
    BusyThreshold(u8),
    BusyHysteresis(u8),
    BusyDebounce(u16),
    BusyHang(u16),
    Monitor(bool),
    /// The modem's tuning carrier (Mercury's TNC.md "TUNE"): a steady tone at a
    /// level in dBFS, its query, or off. The modem stops it by itself after 60 s.
    Tune(TuneArg),
    /// `ENCRYPT ON|OFF` (1.9.27): for the sessions this client makes and
    /// answers, until it reconnects.
    Encrypt(bool),
}

/// The argument of `TUNE`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TuneArg {
    /// Key and hold the tone at this level, dBFS at the sound card (-60 to 0).
    Level(f32),
    /// `TUNE ?`: Mercury answers `TUNE <level>`, or WRONG if it has no TUNE.
    Query,
    Off,
}

// Levels are built in range (finite), so equality is total.
impl Eq for TuneArg {}

impl TuneArg {
    /// The tuning levels Mercury accepts, dBFS.
    pub const RANGE: (f32, f32) = (-60.0, 0.0);

    /// A level as a modem reports it; `None` outside [`TuneArg::RANGE`].
    pub fn parse_level(text: &str) -> Option<f32> {
        text.parse().ok().filter(|db| (Self::RANGE.0..=Self::RANGE.1).contains(db))
    }
}

impl Command {
    /// Wire form including the terminating CR.
    pub fn wire(&self) -> String {
        let on = |b: bool| if b { "ON" } else { "OFF" };
        let s = match self {
            Command::Data2gOn => "DATA2G ON".into(),
            Command::ChatOn => "CHAT ON".into(),
            Command::CompressionOff => "COMPRESSION OFF".into(),
            Command::BroadcastOpen(group) => format!("BCAST OPEN {group}"),
            Command::MyCall(c) => format!("MYCALL {c}"),
            Command::Listen(b) => format!("LISTEN {}", on(*b)),
            Command::Public(b) => format!("PUBLIC {}", on(*b)),
            Command::Bw(bw) => format!("BW{}", bw.token()),
            Command::Connect { mycall, theircall } => format!("CONNECT {mycall} {theircall}"),
            Command::ConnectMfsk { mycall, theircall } => format!("CONNECT {mycall} {theircall} MFSK"),
            Command::Disconnect => "DISCONNECT".into(),
            Command::Abort => "ABORT".into(),
            Command::CqFrame { source, bw } => format!("CQFRAME {source} {}", bw.token()),
            Command::CqFrameMfsk { source, bw } => format!("CQFRAME {source} {} MFSK", bw.token()),
            Command::Mode(m) => format!("MODE {m}"),
            Command::BusyDetect(b) => format!("BUSYDETECT {}", on(*b)),
            Command::BusyThreshold(db) => format!("BUSYTHRESHOLD {db}"),
            Command::BusyHysteresis(db) => format!("BUSYHYSTERESIS {db}"),
            Command::BusyDebounce(ms) => format!("BUSYDEBOUNCE {ms}"),
            Command::BusyHang(ms) => format!("BUSYHANG {ms}"),
            Command::Encrypt(b) => format!("ENCRYPT {}", on(*b)),
            Command::Monitor(b) => format!("MONITOR {}", on(*b)),
            Command::Tune(TuneArg::Level(db)) => format!("TUNE {db}"),
            Command::Tune(TuneArg::Query) => "TUNE ?".into(),
            Command::Tune(TuneArg::Off) => "TUNE OFF".into(),
        };
        s + "\r"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mercury 1.9.27's own cases (tests/data_interfaces/test_tcp_interfaces.c).
    #[test]
    fn what_mercury_can_call_and_cq_from() {
        let c = |s: &str| Callsign::parse(s).unwrap();
        for ok in ["ZS6ABC", "ZS6ABC-1", "N0CALL-100", "HERMES-GW-01", "ABCDEFGHIJKLMN"] {
            assert!(c(ok).can_call() && c(ok).can_cq(), "{ok}");
        }
        for portable in ["ZS6ABC/P", "VK2/ZS6ABC"] {
            assert!(!c(portable).can_call() && !c(portable).can_cq(), "{portable}");
        }
        // 15 characters: a CQ carries it, a CALL does not.
        assert!(!c("ABCDEFGHIJKLMNO").can_call());
        assert!(c("ABCDEFGHIJKLMNO").can_cq());
    }

    #[test]
    fn callsign_validation() {
        assert_eq!(Callsign::parse("zs6abc").unwrap().as_str(), "ZS6ABC");
        assert!(Callsign::parse("ZS6ABC/P").is_ok());
        assert!(Callsign::parse("N0CALL-1").is_ok());
        for bad in ["", "A B", "ABC\rLISTEN ON", "ABC\n", "ABCDEFGHIJKLMNOP", "--", "Ä1"] {
            assert!(Callsign::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn wire_forms() {
        let a = Callsign::parse("AAAA").unwrap();
        let b = Callsign::parse("BBBB").unwrap();
        assert_eq!(Command::Connect { mycall: a.clone(), theircall: b.clone() }.wire(), "CONNECT AAAA BBBB\r");
        assert_eq!(Command::ConnectMfsk { mycall: a.clone(), theircall: b }.wire(), "CONNECT AAAA BBBB MFSK\r");
        let bw = Bandwidth::Bw2300;
        assert_eq!(Command::CqFrame { source: a.clone(), bw }.wire(), "CQFRAME AAAA 2300\r");
        assert_eq!(Command::CqFrameMfsk { source: a.clone(), bw }.wire(), "CQFRAME AAAA 2300 MFSK\r");
        assert_eq!(Command::Bw(Bandwidth::Bw500).wire(), "BW500\r");
        assert_eq!(Command::Listen(false).wire(), "LISTEN OFF\r");
        assert_eq!(Command::MyCall(a).wire(), "MYCALL AAAA\r");
        assert_eq!(Command::Mode(1).wire(), "MODE 1\r");
        assert_eq!(Command::BusyDetect(true).wire(), "BUSYDETECT ON\r");
        assert_eq!(Command::BusyThreshold(14).wire(), "BUSYTHRESHOLD 14\r");
        assert_eq!(Command::BusyHysteresis(4).wire(), "BUSYHYSTERESIS 4\r");
        assert_eq!(Command::BusyDebounce(500).wire(), "BUSYDEBOUNCE 500\r");
        assert_eq!(Command::BusyHang(3000).wire(), "BUSYHANG 3000\r");
        assert_eq!(Command::Encrypt(true).wire(), "ENCRYPT ON\r");
        assert_eq!(Command::Encrypt(false).wire(), "ENCRYPT OFF\r");
    }
}
