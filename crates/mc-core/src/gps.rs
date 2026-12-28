//! Positions from a GPS receiver: NMEA 0183 text, gpsd's JSON, and the
//! Maidenhead locator they make. The pure part; the ports and connections are
//! in `app::gps`.

use std::time::{Duration, Instant};

/// Degrees, north and east positive.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    pub lat: f64,
    pub lon: f64,
}

impl Position {
    /// A place on the earth. Exactly 0, 0 is what some receivers say before
    /// they know where they are.
    pub fn new(lat: f64, lon: f64) -> Option<Position> {
        let fine = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) && (lat, lon) != (0.0, 0.0);
        fine.then_some(Position { lat, lon })
    }

    /// The Maidenhead locator with 4, 6 or 8 characters, as `KG33xi25`.
    pub fn locator(self, chars: u8) -> String {
        // In the smallest squares: 30 by 15 seconds of arc, 2400 to a field.
        let x = (((self.lon + 180.0) * 120.0) as u32) % 43_200;
        let y = (((self.lat + 90.0) * 240.0) as u32).min(43_199);
        let letter = |n: u32, first: u8| char::from(first + n as u8);
        let digit = |n: u32| letter(n % 10, b'0');
        let mut out = String::with_capacity(8);
        out.extend([letter(x / 2400, b'A'), letter(y / 2400, b'A'), digit(x / 240), digit(y / 240)]);
        if chars >= 6 {
            out.extend([letter(x / 10 % 24, b'a'), letter(y / 10 % 24, b'a')]);
        }
        if chars >= 8 {
            out.extend([digit(x), digit(y)]);
        }
        out
    }
}

/// What a line from the receiver says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Said {
    Fix(Position),
    /// It works, but does not know where it is.
    NoFix,
    /// It is a GPS talking, about something else.
    Other,
    /// gpsd has no receiver.
    NoReceiver,
}

/// One NMEA sentence. `None` for anything else, a broken line included: the
/// checksum must be there and right.
pub fn nmea(line: &str) -> Option<Said> {
    let line = line.trim();
    let (body, sum) = line.strip_prefix('$')?.rsplit_once('*')?;
    if sum.len() != 2 || u8::from_str_radix(sum, 16).ok()? != body.bytes().fold(0, |a, b| a ^ b) {
        return None;
    }
    let f: Vec<&str> = body.split(',').collect();
    let field = |i: usize| f.get(i).copied().unwrap_or("");
    // A maker's own sentence (`$PUBX`) says nothing we read.
    let kind = if f[0].starts_with('P') { "" } else { f[0].get(2..).unwrap_or("") };
    // Modes that are not a real position: none, estimated, typed in, simulated.
    let made_up = |mode: &str| matches!(mode, "N" | "E" | "M" | "S");
    let (known, at) = match kind {
        "RMC" => (field(2) == "A" && !made_up(field(12)), 3),
        "GLL" => (field(6) == "A" && !made_up(field(7)), 1),
        // Quality 1 to 5 is satellites; 6 to 8 are the made-up ones.
        "GGA" => (matches!(field(6), "1" | "2" | "3" | "4" | "5"), 2),
        _ => return Some(Said::Other),
    };
    let position = || {
        let lat = degrees(field(at), 2, field(at + 1), "N", "S")?;
        let lon = degrees(field(at + 2), 3, field(at + 3), "E", "W")?;
        Position::new(lat, lon)
    };
    Some(known.then(position).flatten().map_or(Said::NoFix, Said::Fix))
}

/// `3355.1234`: degrees in `digits` figures, then minutes.
fn degrees(text: &str, digits: usize, side: &str, plus: &str, minus: &str) -> Option<f64> {
    let figures = text.split('.').next()?.len() == digits + 2 && text.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    if !figures {
        return None;
    }
    let minutes: f64 = text[digits..].parse().ok().filter(|m| *m < 60.0)?;
    let value = text[..digits].parse::<f64>().ok()? + minutes / 60.0;
    match side {
        s if s == plus => Some(value),
        s if s == minus => Some(-value),
        _ => None,
    }
}

/// One line of gpsd's JSON.
pub fn gpsd(line: &str) -> Option<Said> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    match v.get("class")?.as_str()? {
        "TPV" => {
            let number = |k: &str| v.get(k).and_then(serde_json::Value::as_f64);
            let known = number("mode").is_some_and(|m| m >= 2.0);
            let fix = known.then(|| Position::new(number("lat")?, number("lon")?)).flatten();
            Some(fix.map_or(Said::NoFix, Said::Fix))
        }
        "DEVICES" if v.get("devices")?.as_array()?.is_empty() => Some(Said::NoReceiver),
        _ => Some(Said::Other),
    }
}

/// The longest line kept: NMEA's are 82, gpsd's list of satellites is long.
const MAX_LINE: usize = 16 * 1024;

/// Bytes to lines.
#[derive(Debug, Default)]
pub struct Lines {
    rest: Vec<u8>,
}

impl Lines {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        for b in bytes {
            if matches!(b, b'\n' | b'\r') {
                if !self.rest.is_empty() {
                    out.push(String::from_utf8_lossy(&self.rest).into_owned());
                }
                self.rest.clear();
            } else if self.rest.len() < MAX_LINE {
                self.rest.push(*b);
            }
        }
        out
    }
}

/// How long the station is outside its square before the locator follows.
pub const SETTLE: Duration = Duration::from_secs(30);

/// The locator in use. At the edge of a square it does not jump back and
/// forth: the station has to be outside for [`SETTLE`]. Counted from leaving
/// the old square, not from entering the new one, which a car may cross in less.
#[derive(Debug)]
pub struct Square {
    chars: u8,
    settle: Duration,
    now: Option<String>,
    outside_since: Option<Instant>,
}

impl Square {
    pub fn new(chars: u8, settle: Duration) -> Square {
        Square { chars, settle, now: None, outside_since: None }
    }

    pub fn locator(&self) -> Option<&str> {
        self.now.as_deref()
    }

    /// Whether the locator changed.
    pub fn at(&mut self, p: Position, when: Instant) -> bool {
        let here = p.locator(self.chars);
        if self.now.as_ref() == Some(&here) {
            self.outside_since = None;
            return false;
        }
        let since = *self.outside_since.get_or_insert(when);
        if self.now.is_some() && when.duration_since(since) < self.settle {
            return false;
        }
        self.now = Some(here);
        self.outside_since = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_sum(body: &str) -> String {
        format!("${body}*{:02X}\r\n", body.bytes().fold(0, |a, b| a ^ b))
    }

    fn near(said: Option<Said>, lat: f64, lon: f64) {
        let Some(Said::Fix(p)) = said else { panic!("{said:?}") };
        assert!((p.lat - lat).abs() < 1e-4 && (p.lon - lon).abs() < 1e-4, "{p:?}");
    }

    #[test]
    fn positions_make_the_known_locators() {
        // Known pairs: the ARRL's W1AW, Munich, Montevideo, Wellington, Pretoria.
        for (lat, lon, want) in [
            (41.714775, -72.727260, "FN31pr21"),
            (48.14666, 11.60833, "JN58td25"),
            (-34.91, -56.21166, "GF15vc41"),
            (-41.28333, 174.745, "RE78ir"),
            (-25.7479, 28.2293, "KG44cg"),
        ] {
            let p = Position::new(lat, lon).unwrap();
            assert!(p.locator(8).starts_with(want), "{lat} {lon}: {} is not {want}", p.locator(8));
            assert_eq!(p.locator(8)[..4], p.locator(4));
            assert_eq!(p.locator(8)[..6], p.locator(6));
            for n in [4, 6, 8] {
                assert!(crate::psk::valid_locator(&p.locator(n)) && mch_protocol::beacon::valid_grid(&p.locator(n)));
            }
        }
        // The ends of the map.
        assert_eq!(Position::new(90.0, 180.0).unwrap().locator(8), "AR09ax09");
        assert_eq!(Position::new(-90.0, -180.0).unwrap().locator(8), "AA00aa00");
        assert_eq!(Position::new(0.0, 0.0), None);
        assert_eq!(Position::new(f64::NAN, 1.0), None);
        assert_eq!(Position::new(91.0, 1.0), None);
    }

    #[test]
    fn the_usual_sentences_give_a_position() {
        near(nmea("$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47"), 48.1173, 11.516667);
        near(nmea("$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A"), 48.1173, 11.516667);
        near(nmea("$GPGLL,4916.45,N,12311.12,W,225444,A,*1D"), 49.274167, -123.185333);
        near(nmea(&with_sum("GNRMC,081836,A,3351.6520,S,15112.6520,E,0,360,130998,011.3,E,A")), -33.860867, 151.210867);
    }

    #[test]
    fn no_signal_is_not_a_position() {
        for body in [
            "GPRMC,123519,V,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W",
            "GPRMC,,V,,,,,,,,,,N",
            "GPGGA,123519,,,,,0,00,,,M,,M,,",
            "GPGLL,,,,,,V,N",
            // Estimated, typed in and simulated ones.
            "GPGGA,123519,4807.038,N,01131.000,E,6,08,0.9,545.4,M,46.9,M,,",
            "GPGGA,123519,4807.038,N,01131.000,E,8,08,0.9,545.4,M,46.9,M,,",
            "GNRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W,S",
            // Known, says the receiver, but the numbers cannot be.
            "GPRMC,123519,A,4867.038,N,01131.000,E,022.4,084.4,230394,003.1,W",
            "GPRMC,123519,A,9107.038,N,01131.000,E,022.4,084.4,230394,003.1,W",
            "GPRMC,123519,A,807.038,N,01131.000,E,022.4,084.4,230394,003.1,W",
            "GPRMC,123519,A,4807.038,X,01131.000,E,022.4,084.4,230394,003.1,W",
            "GPRMC,123519,A,0000.000,N,00000.000,E,0,0,230394,003.1,W",
            "GPRMC,123519,A",
        ] {
            assert_eq!(nmea(&with_sum(body)), Some(Said::NoFix), "{body}");
        }
        assert_eq!(nmea(&with_sum("GPGSV,1,1,00")), Some(Said::Other));
        assert_eq!(nmea(&with_sum("PUBX,00,1,2")), Some(Said::Other));
    }

    #[test]
    fn broken_lines_are_left_out() {
        for line in [
            "",
            "$",
            "$*",
            "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*48",
            "$GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,",
            "GPGGA,123519,4807.038,N,01131.000,E,1,08,0.9,545.4,M,46.9,M,,*47",
            "$GPRMC,123519,A,48$GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W*6A",
            "FA00014074000;",
            "\u{fffd}\u{fffd}*\u{fffd}",
        ] {
            assert_eq!(nmea(line), None, "{line}");
        }
        // A letter outside ASCII at every place a field is cut.
        for body in ["é", "Gé", "GPRMC,1,A,é4807.038,N,01131.000,E", "GPRMC,1,A,48é7.038,N,01131.000,E"] {
            let _ = nmea(&with_sum(body));
        }
    }

    #[test]
    fn gpsd_reports_are_read() {
        near(gpsd(r#"{"class":"TPV","mode":3,"lat":-25.7479,"lon":28.2293,"alt":1300.0}"#), -25.7479, 28.2293);
        assert_eq!(gpsd(r#"{"class":"TPV","mode":1}"#), Some(Said::NoFix));
        assert_eq!(gpsd(r#"{"class":"TPV","mode":1,"lat":1.0,"lon":2.0}"#), Some(Said::NoFix));
        assert_eq!(gpsd(r#"{"class":"DEVICES","devices":[]}"#), Some(Said::NoReceiver));
        assert_eq!(gpsd(r#"{"class":"DEVICES","devices":[{"path":"/dev/ttyACM0"}]}"#), Some(Said::Other));
        assert_eq!(gpsd(r#"{"class":"SKY"}"#), Some(Said::Other));
        for line in ["", "{", "[]", "5", r#"{"class":5}"#, "$GPGLL,4916.45,N,12311.12,W,225444,A,*1D"] {
            assert_eq!(gpsd(line), None, "{line}");
        }
    }

    #[test]
    fn lines_are_put_together_from_pieces() {
        let mut l = Lines::default();
        assert!(l.push(b"$GPG").is_empty());
        assert_eq!(l.push(b"LL\r\n\r\n$A\n$B"), ["$GPGLL", "$A"]);
        assert_eq!(l.push(b"\r"), ["$B"]);
        // Noise with no end to its line takes no more than its share.
        l.push(&vec![0xff; 5 * MAX_LINE]);
        assert_eq!(l.rest.len(), MAX_LINE);
        l.push(b"\n");
        assert_eq!(l.push(b"$C\n"), ["$C"]);
    }

    #[test]
    fn the_locator_does_not_jump_at_the_edge() {
        let t = Instant::now();
        let s = Duration::from_secs;
        let (here, there) = (Position::new(-25.7479, 28.2293).unwrap(), Position::new(-25.70, 28.30).unwrap());
        let further = Position::new(-25.60, 28.40).unwrap();
        let mut q = Square::new(6, SETTLE);
        assert!(q.at(here, t), "the first position counts at once");
        let first = q.locator().unwrap().to_string();
        assert!(!q.at(there, t + s(1)));
        assert!(!q.at(here, t + s(20)), "back again");
        assert!(!q.at(there, t + s(32)), "the time outside starts afresh");
        assert_eq!(q.locator(), Some(first.as_str()));
        assert!(!q.at(further, t + s(61)));
        assert!(q.at(further, t + s(62)), "away for 30 seconds, whatever was crossed");
        assert_eq!(q.locator(), Some(further.locator(6).as_str()));
    }
}
