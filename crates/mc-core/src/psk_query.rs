//! PSK Reporter reception reports for one sender (https://pskreporter.info/pskdev.html,
//! "Data Retrieval"): the query URL and the parser for the XML it answers with.
//! This module is the pure part; the fetch, the cache and the setting that
//! gates them are in `app::psk_lookup`.

use serde::Serialize;
use ts_rs::TS;

/// The service's query host, with its scheme (tests use a local `http://` listener).
pub const DEFAULT_BASE: &str = "https://retrieve.pskreporter.info";
/// The most reports kept from one reply (the query also asks for at most this many).
pub const MAX_SPOTS: usize = 500;

/// One reception report: a station that received the sender.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PskSpot {
    pub receiver_callsign: String,
    /// The receiver's Maidenhead locator, when it gave a valid one.
    pub receiver_locator: Option<String>,
    #[ts(type = "number")]
    pub frequency_hz: u64,
    /// The amateur band the frequency falls in (ADIF name), or none.
    pub band: Option<String>,
    /// When the report started (UTC, `YYYY-MM-DDTHH:MM:SSZ`).
    pub flow_start_utc: String,
}

/// The callsign as the service wants it (upper case), or none when it could
/// not safely go in a URL: 3 to 12 of `A-Z`, `0-9` and `/`, no leading, trailing or doubled `/`.
pub fn valid_callsign(c: &str) -> Option<String> {
    let up = c.to_ascii_uppercase();
    let ok = (3..=12).contains(&up.len())
        && up.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'/')
        && !up.starts_with('/')
        && !up.ends_with('/')
        && !up.contains("//");
    ok.then_some(up)
}

/// The query for the last 24 hours of reports of `callsign` (already validated).
/// No `appcontact`: it would put the operator's email in the request.
pub fn query_url(base: &str, callsign: &str) -> String {
    let call = callsign.replace('/', "%2F");
    format!("{base}/query?senderCallsign={call}&flowStartSeconds=-86400&rronly=1&noactive=1&rptlimit={MAX_SPOTS}")
}

/// The reports in a reply, at most `MAX_SPOTS`. Records without a receiver
/// callsign, a frequency or a start time are skipped.
pub fn parse_reports(xml: &str) -> Result<Vec<PskSpot>, String> {
    const TAG: &str = "<receptionReport";
    let mut spots = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find(TAG) {
        rest = &rest[at + TAG.len()..];
        // `<receptionReports>` (the wrapper) is not a record.
        if !rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>') {
            continue;
        }
        let (attrs, after) = read_attributes(rest);
        rest = after;
        if let Some(spot) = spot_from(&attrs) {
            spots.push(spot);
            if spots.len() == MAX_SPOTS {
                break;
            }
        }
    }
    Ok(spots)
}

/// The `name=value` pairs up to the tag's closing `>`, and what follows it.
/// A value may be quoted or bare (the service's own sample has bare numbers).
fn read_attributes(s: &str) -> (Vec<(String, String)>, &str) {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'>' => return (out, &s[i + 1..]),
            c if c.is_ascii_whitespace() || c == b'/' => i += 1,
            _ => {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'/' | b'>') {
                    i += 1;
                }
                let name = s[start..i].to_string();
                if i < b.len() && b[i] == b'=' {
                    i += 1;
                    let value = if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                        let q = b[i];
                        i += 1;
                        let v = i;
                        while i < b.len() && b[i] != q {
                            i += 1;
                        }
                        let val = &s[v..i];
                        i = (i + 1).min(b.len());
                        val
                    } else {
                        let v = i;
                        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'>' | b'/') {
                            i += 1;
                        }
                        &s[v..i]
                    };
                    out.push((name, decode(value)));
                }
            }
        }
    }
    (out, "")
}

fn decode(v: &str) -> String {
    v.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

fn spot_from(attrs: &[(String, String)]) -> Option<PskSpot> {
    let get = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let receiver_callsign = get("receiverCallsign").filter(|c| !c.is_empty())?.to_string();
    let frequency_hz: u64 = get("frequency")?.parse().ok()?;
    let secs: i64 = get("flowStartSeconds")?.parse().ok()?;
    let flow_start_utc = chrono::DateTime::from_timestamp(secs, 0)?.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let receiver_locator = get("receiverLocator").filter(|l| crate::psk::valid_locator(l)).map(str::to_string);
    let band = crate::band::band_for(frequency_hz).map(str::to_string);
    Some(PskSpot { receiver_callsign, receiver_locator, frequency_hz, band, flow_start_utc })
}

#[cfg(test)]
mod tests {
    use super::*;

    // The service's own sample has unquoted numbers.
    const SAMPLE: &str = "<receptionReports><receptionReport receiverCallsign=\"KB1MBX\" receiverLocator=\"FN42hn\" senderCallsign=\"N1DQ\" frequency=14070987 flowStartSeconds=1765800000 /></receptionReports>";

    #[test]
    fn callsigns_are_upper_cased_and_checked() {
        assert_eq!(valid_callsign("zs6shz").as_deref(), Some("ZS6SHZ"));
        assert_eq!(valid_callsign("ZS6/G4ABC").as_deref(), Some("ZS6/G4ABC"));
        for bad in ["", "AB", "a b", "A&B=1", "A?B", "ABC#", "ABCDEFGHIJKLM", "/ABC", "ABC/", "AB//CD", "ÅBC12"] {
            assert_eq!(valid_callsign(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_query_is_exactly_the_documented_one() {
        assert_eq!(
            query_url(DEFAULT_BASE, "ZS6SHZ"),
            "https://retrieve.pskreporter.info/query?senderCallsign=ZS6SHZ&flowStartSeconds=-86400&rronly=1&noactive=1&rptlimit=500"
        );
        assert!(query_url(DEFAULT_BASE, "ZS6/G4ABC").contains("senderCallsign=ZS6%2FG4ABC&"));
        assert!(!query_url(DEFAULT_BASE, "ZS6SHZ").contains("appcontact"));
    }

    #[test]
    fn the_sample_with_unquoted_numbers_parses() {
        let spots = parse_reports(SAMPLE).unwrap();
        assert_eq!(
            spots,
            vec![PskSpot {
                receiver_callsign: "KB1MBX".into(),
                receiver_locator: Some("FN42hn".into()),
                frequency_hz: 14_070_987,
                band: Some("20m".into()),
                flow_start_utc: "2025-12-15T12:00:00Z".into(),
            }]
        );
    }

    #[test]
    fn quoted_numbers_give_the_same_spot() {
        let quoted = SAMPLE
            .replace("frequency=14070987", "frequency=\"14070987\"")
            .replace("flowStartSeconds=1765800000", "flowStartSeconds=\"1765800000\"");
        assert_eq!(parse_reports(&quoted).unwrap(), parse_reports(SAMPLE).unwrap());
    }

    #[test]
    fn entities_are_decoded_and_a_bad_locator_is_dropped() {
        let xml = "<receptionReport receiverCallsign=\"A&amp;B\" receiverLocator=\"ZZ99\" frequency=7074000 flowStartSeconds=1765800000/>";
        let s = &parse_reports(xml).unwrap()[0];
        assert_eq!(s.receiver_callsign, "A&B");
        assert_eq!(s.receiver_locator, None);
        assert_eq!(s.band.as_deref(), Some("40m"));
    }

    #[test]
    fn a_frequency_outside_every_band_is_kept_with_no_band() {
        let xml = "<receptionReport receiverCallsign=\"K1ABC\" frequency=1000 flowStartSeconds=1765800000 />";
        let s = &parse_reports(xml).unwrap()[0];
        assert_eq!(s.band, None);
        assert_eq!(s.receiver_locator, None);
    }

    #[test]
    fn records_missing_a_callsign_frequency_or_time_are_skipped() {
        let xml = "<receptionReport frequency=7074000 flowStartSeconds=1765800000 />\
                   <receptionReport receiverCallsign=\"K1ABC\" flowStartSeconds=1765800000 />\
                   <receptionReport receiverCallsign=\"K1ABC\" frequency=7074000 />\
                   <receptionReport receiverCallsign=\"K1ABC\" frequency=nope flowStartSeconds=1765800000 />";
        assert_eq!(parse_reports(xml).unwrap(), vec![]);
    }

    #[test]
    fn more_than_the_cap_is_cut_and_junk_never_panics() {
        let one = "<receptionReport receiverCallsign=\"K1ABC\" frequency=7074000 flowStartSeconds=1765800000 />";
        assert_eq!(parse_reports(&one.repeat(MAX_SPOTS + 1)).unwrap().len(), MAX_SPOTS);
        for junk in [
            "",
            "not xml at all",
            "<",
            "<receptionReport",
            "<receptionReport receiverCallsign=\"unterminated",
            "<receptionReports></receptionReports>",
        ] {
            assert!(parse_reports(junk).is_ok(), "{junk:?}");
        }
    }
}
