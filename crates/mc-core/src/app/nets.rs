//! Nets: one operator runs the net, the others check in, and everybody follows
//! the list and whose turn it is. Net messages are ordinary broadcasts in plain
//! text (`CALL: NET ...`), so any program can read and send them.
//!
//! [`NetMsg`] is their text, [`NetView`] what this station knows of one net.
//! Both are pure. What a station sent itself is applied as what it heard is,
//! once it has been on the air, so every station follows the same rules.
//! A callsign in a broadcast proves nothing: the worst a forged message can do
//! is to show a wrong list or turn.

use super::broadcast_text::{callsign, plain, MESSAGE_MAX};
use super::plans::{text, time};
use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The longest name of a net, in bytes.
pub const MAX_NAME: usize = 24;
/// The most stations confirmed by one message.
pub const MAX_CONFIRM: usize = 4;
/// The most stations on a list, and so the highest number.
pub const MAX_STATIONS: usize = 200;
/// The most lines kept of what was said.
const MAX_LINES: usize = 300;
/// The longest report kept while it is still being written.
pub const MAX_REPORT: usize = 200;
const MAX_LINE_CHARS: usize = 160;
/// A net not heard for this long is over, though nobody said so.
pub const SILENT_AFTER: Duration = Duration::hours(2);
/// One that this station runs is over after this long without a message.
pub const FORGOTTEN_AFTER: Duration = Duration::hours(12);
/// The same name opened again this long after the last message is another net.
const REOPENED_AFTER: Duration = Duration::minutes(30);

/// What a station that checks in has to pass on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NetTraffic {
    #[default]
    None,
    Traffic,
    Priority,
}

/// A step of the operator, in the net they run or one they hear.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "do", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum NetAction {
    /// Open a net of this station, or say again that it is open.
    Open { name: String },
    /// Confirm the stations that checked in, up to four at a time.
    Confirm,
    /// Give a station its turn; without `call`, the next in line.
    Next { call: Option<String> },
    /// Put a station on the list that checked in some other way.
    Add { call: String, traffic: NetTraffic },
    /// Take a station off the list, or note that it has left.
    Remove { call: String },
    /// Close the net; `silently` when that cannot be sent.
    Close { silently: bool },
    /// Check in to the net heard, after a random wait.
    CheckIn { traffic: NetTraffic },
    /// Leave it, or take back a check-in that has not gone out.
    Leave,
    /// What to say in our turn; `on_turn`: sent by itself when that comes.
    Report { text: String, on_turn: bool },
    /// Put a net of another station aside, or one that has ended; or delete
    /// one of the past.
    Dismiss {
        #[ts(type = "number")]
        id: i64,
    },
    /// Broadcast the next date and frequency of a planned net of this station.
    Announce { peer: String, id: String },
}

impl NetAction {
    /// Whether it puts something on the air at once.
    pub fn sends(&self) -> bool {
        use NetAction::*;
        matches!(self, Open { .. } | Confirm | Next { .. } | Close { silently: false } | Leave | Announce { .. })
    }
}

/// One net message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetMsg {
    /// The next net: day of the month, hour and minute in UTC; the displayed frequency.
    At {
        day: u32,
        hour: u32,
        minute: u32,
        freq_hz: u64,
        name: String,
    },
    Open {
        name: String,
    },
    In {
        net: String,
        traffic: NetTraffic,
    },
    /// On the list from number `from` on.
    Ok {
        from: u32,
        calls: Vec<String>,
    },
    Next {
        no: u32,
        call: String,
        then: Option<String>,
    },
    Out {
        net: String,
    },
    Close,
}

fn call_of(word: &str) -> Option<String> {
    callsign(word).map(|c| c.as_str().to_string())
}

fn number(word: &str) -> Option<u32> {
    word.parse().ok().filter(|n| (1..=MAX_STATIONS as u32).contains(n))
}

/// `7110.0` to Hz.
fn khz(word: &str) -> Option<u64> {
    let (whole, part) = word.split_once('.').unwrap_or((word, "0"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(part) || whole.len() > 6 || part.len() > 3 {
        return None;
    }
    let hz = whole.parse::<u64>().ok()? * 1000 + format!("{part:0<3}").parse::<u64>().ok()?;
    (hz > 0 && hz <= mch_protocol::payload::MAX_FREQ_HZ).then_some(hz)
}

/// Hz to kHz with at least one decimal.
fn khz_text(hz: u64) -> String {
    let mut s = format!("{}.{:03}", hz / 1000, hz % 1000);
    while s.ends_with('0') && !s.ends_with(".0") {
        s.pop();
    }
    s
}

impl NetMsg {
    pub(super) fn at(start: DateTime<Utc>, freq_hz: u64, name: &str) -> NetMsg {
        NetMsg::At { day: start.day(), hour: start.hour(), minute: start.minute(), freq_hz, name: name.into() }
    }

    /// The net message in a broadcast's text; `None` for any other text.
    pub fn parse(s: &str) -> Option<NetMsg> {
        let mut words = s.split_whitespace();
        if !words.next()?.eq_ignore_ascii_case("NET") {
            return None;
        }
        let what = words.next()?.to_ascii_uppercase();
        let rest: Vec<&str> = words.collect();
        // A name is shown on every page: kept to the length a net can have here.
        let name = |w: &[&str]| {
            let mut name = w.join(" ");
            while name.len() > MAX_NAME {
                name.pop();
            }
            name.trim_end().to_string()
        };
        match (what.as_str(), rest.as_slice()) {
            ("AT", [at, freq, rest @ ..]) => {
                let at =
                    at.strip_suffix(['Z', 'z']).filter(|t| t.len() == 6 && t.bytes().all(|b| b.is_ascii_digit()))?;
                let (day, hour, minute) = (at[..2].parse().ok()?, at[2..4].parse().ok()?, at[4..].parse().ok()?);
                ((1..=31).contains(&day) && hour < 24 && minute < 60).then_some(())?;
                Some(NetMsg::At { day, hour, minute, freq_hz: khz(freq)?, name: name(rest) })
            }
            ("OPEN", rest) => Some(NetMsg::Open { name: name(rest) }),
            ("IN", [net]) => Some(NetMsg::In { net: call_of(net)?, traffic: NetTraffic::None }),
            ("IN", [net, traffic]) => {
                let traffic = match traffic.to_ascii_uppercase().as_str() {
                    "TFC" => NetTraffic::Traffic,
                    "PRI" => NetTraffic::Priority,
                    _ => return None,
                };
                Some(NetMsg::In { net: call_of(net)?, traffic })
            }
            ("OK", [from, calls @ ..]) if !calls.is_empty() => {
                let calls = calls.iter().map(|c| call_of(c)).collect::<Option<Vec<_>>>()?;
                let from = number(from)?;
                (from as usize + calls.len() <= MAX_STATIONS + 1).then_some(NetMsg::Ok { from, calls })
            }
            ("NEXT", [no, call]) => Some(NetMsg::Next { no: number(no)?, call: call_of(call)?, then: None }),
            ("NEXT", [no, call, then]) => {
                Some(NetMsg::Next { no: number(no)?, call: call_of(call)?, then: Some(call_of(then)?) })
            }
            ("OUT", [net]) => Some(NetMsg::Out { net: call_of(net)? }),
            ("CLOSE", []) => Some(NetMsg::Close),
            _ => None,
        }
    }

    /// Its text in at most `room` bytes. What is optional is left out when it
    /// does not fit, never cut; `None` if the rest does not fit either.
    pub fn text(&self, room: usize) -> Option<String> {
        let room = room.min(MESSAGE_MAX);
        let with = |must: String, may: &str| {
            let whole = format!("{must} {may}");
            Some(if may.is_empty() || whole.len() > room { must } else { whole }).filter(|t| t.len() <= room)
        };
        match self {
            NetMsg::At { day, hour, minute, freq_hz, name } => {
                with(format!("NET AT {day:02}{hour:02}{minute:02}Z {}", khz_text(*freq_hz)), name)
            }
            NetMsg::Open { name } => with("NET OPEN".into(), name),
            NetMsg::In { net, traffic } => {
                let mark = match traffic {
                    NetTraffic::None => "",
                    NetTraffic::Traffic => "TFC",
                    NetTraffic::Priority => "PRI",
                };
                with(format!("NET IN {net}"), mark)
            }
            NetMsg::Ok { from, calls } => {
                let mut out = format!("NET OK {from} {}", calls.first()?);
                for c in &calls[1..calls.len().min(MAX_CONFIRM)] {
                    if out.len() + 1 + c.len() > room {
                        break;
                    }
                    out = format!("{out} {c}");
                }
                with(out, "")
            }
            NetMsg::Next { no, call, then } => {
                with(format!("NET NEXT {no} {call}"), then.as_deref().unwrap_or_default())
            }
            NetMsg::Out { net } => with(format!("NET OUT {net}"), ""),
            NetMsg::Close => with("NET CLOSE".into(), ""),
        }
    }
}

/// The next time with this day of the month, from half an hour before `now`:
/// an announcement names no month. `None` for a day that never comes.
pub fn announced_time(day: u32, hour: u32, minute: u32, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let from = now - Duration::minutes(30);
    // February may lack the day twice in a row at most (31 January to 31 March).
    (0..3).find_map(|m| {
        let months = from.year() * 12 + from.month0() as i32 + m;
        let at = Utc.with_ymd_and_hms(months / 12, (months % 12) as u32 + 1, day, hour, minute, 0).single()?;
        (at >= from).then_some(at)
    })
}

/// A station on a net's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetStation {
    /// None until the net's operator has confirmed it for the first time.
    pub no: Option<u32>,
    pub call: String,
    pub traffic: NetTraffic,
    /// Put on the list by this station's operator, not heard checking in.
    pub by_hand: bool,
    /// False too when it checked in again: it has missed its confirmation.
    pub confirmed: bool,
    pub in_utc: String,
    /// When it was given its turn, and when it was heard in it.
    pub called_utc: Option<String>,
    pub spoke_utc: Option<String>,
    pub left_utc: Option<String>,
}

/// One broadcast of a net.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetLine {
    pub at_utc: String,
    pub call: String,
    pub text: String,
}

/// This station in somebody else's net.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum NetMe {
    /// Only listening.
    #[default]
    No,
    /// The check-in has still to go out.
    Waiting,
    /// It went out; no confirmation yet.
    Sent,
    /// On the net's list.
    In,
    Left,
}

/// A net this station runs, takes part in or has heard.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NetView {
    #[ts(type = "number")]
    pub id: i64,
    /// "" when it was not heard.
    pub name: String,
    /// The callsign of the station that runs it.
    pub net_call: String,
    /// This station runs it.
    pub mine: bool,
    /// As a plan's: `mercury`, `varaHf`, `xara`, `data2g`, `aether` or "".
    pub modem: String,
    /// The displayed frequency when it began here, if known.
    #[ts(type = "number | null")]
    pub freq_hz: Option<u64>,
    pub opened_utc: String,
    /// When its last message was sent or heard.
    pub last_utc: String,
    pub closed_utc: Option<String>,
    /// How it ended: `closed`, `silent` (not heard any more) or `ended`
    /// (by this operator, with nothing sent).
    pub ended: Option<String>,
    /// By number, then those not confirmed.
    pub stations: Vec<NetStation>,
    /// Whose turn it is, until it has been heard; and who is next.
    pub turn: Option<String>,
    pub then: Option<String>,
    pub me: NetMe,
    pub traffic: NetTraffic,
    /// What this station's operator wrote for their turn, and whether it goes
    /// out by itself when that comes.
    pub report: String,
    pub report_on_turn: bool,
    /// Put aside by the operator: shown no more unless they take part.
    pub hidden: bool,
    pub lines: Vec<NetLine>,
}

/// What a message changed that the operator is to hear of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetNews {
    /// This station's turn, or the one after.
    Turn,
    Next,
    Closed,
}

impl NetView {
    pub fn new(net_call: &str, name: &str, mine: bool, now: DateTime<Utc>) -> NetView {
        NetView {
            id: 0,
            name: name.into(),
            net_call: net_call.into(),
            mine,
            modem: String::new(),
            freq_hz: None,
            opened_utc: text(now),
            last_utc: text(now),
            closed_utc: None,
            ended: None,
            stations: Vec::new(),
            turn: None,
            then: None,
            me: NetMe::No,
            traffic: NetTraffic::None,
            report: String::new(),
            report_on_turn: false,
            hidden: false,
            lines: Vec::new(),
        }
    }

    pub fn running(&self) -> bool {
        self.closed_utc.is_none()
    }

    /// Whether this station's operator has a part in it.
    pub fn joined(&self) -> bool {
        self.mine || matches!(self.me, NetMe::Waiting | NetMe::Sent | NetMe::In)
    }

    fn quiet_for(&self, now: DateTime<Utc>) -> Duration {
        time(&self.last_utc).map_or(Duration::MAX, |t| now - t)
    }

    /// Whether `NET OPEN name` from its operator opens another net than this one.
    pub fn is_another(&self, name: &str, now: DateTime<Utc>) -> bool {
        !self.running()
            || (!name.is_empty() && !self.name.is_empty() && !name.eq_ignore_ascii_case(&self.name))
            || self.quiet_for(now) > REOPENED_AFTER
    }

    /// Over without a word, by the time since its last message.
    pub fn run_out(&self, now: DateTime<Utc>) -> bool {
        self.running() && self.quiet_for(now) > if self.mine { FORGOTTEN_AFTER } else { SILENT_AFTER }
    }

    pub fn end(&mut self, how: &str, now: DateTime<Utc>) {
        self.closed_utc = Some(text(now));
        self.ended = Some(how.into());
        (self.turn, self.then, self.report_on_turn) = (None, None, false);
        if self.me == NetMe::Waiting {
            self.me = NetMe::No;
        }
    }

    /// The check-in does not go out: this station (`me`) is where it was before.
    pub fn take_back_check_in(&mut self, me: &str) {
        if self.me != NetMe::Waiting {
            return;
        }
        self.me = match self.stations.iter().find(|s| s.call == me) {
            None => NetMe::No,
            Some(s) if s.left_utc.is_some() => NetMe::Left,
            Some(s) if s.confirmed => NetMe::In,
            Some(_) => NetMe::Sent,
        };
    }

    fn find(&mut self, call: &str) -> Option<&mut NetStation> {
        self.stations.iter_mut().find(|s| s.call == call)
    }

    fn sort(&mut self) {
        self.stations.sort_by_key(|s| s.no.unwrap_or(u32::MAX));
    }

    /// A station checks in, or does so again.
    pub fn check_in(&mut self, call: &str, traffic: NetTraffic, by_hand: bool, now: DateTime<Utc>) {
        let mine = self.mine;
        if let Some(s) = self.find(call) {
            s.traffic = traffic;
            // Heard again by the net's operator: the confirmation was missed.
            if (mine && !by_hand) || s.left_utc.is_some() {
                s.confirmed = false;
            }
            s.left_utc = None;
            return;
        }
        if self.stations.len() >= MAX_STATIONS {
            return;
        }
        self.stations.push(NetStation {
            no: None,
            call: call.into(),
            traffic,
            by_hand,
            confirmed: false,
            in_utc: text(now),
            called_utc: None,
            spoke_utc: None,
            left_utc: None,
        });
    }

    /// The net's operator said that `call` has this number.
    fn confirm(&mut self, no: u32, call: &str, me: &str, now: DateTime<Utc>) {
        if !self.stations.iter().any(|s| s.call == call) {
            // Room for one that is on the list for certain, before one that is not.
            if self.stations.len() >= MAX_STATIONS {
                let Some(i) = self.stations.iter().rposition(|s| s.no.is_none()) else { return };
                self.stations.remove(i);
            }
            self.check_in(call, NetTraffic::None, false, now);
        }
        self.stations.retain(|s| s.no != Some(no) || s.call == call);
        if let Some(s) = self.find(call) {
            (s.no, s.confirmed) = (Some(no), true);
        }
        self.sort();
        if !self.mine {
            if call == me && self.me != NetMe::Left {
                self.me = NetMe::In;
            } else if self.me == NetMe::In && !self.stations.iter().any(|s| s.call == me) {
                self.me = NetMe::Sent; // our number went to somebody else
            }
        }
    }

    /// Follow a broadcast of `from`, heard or our own once it was sent. `me`
    /// is this station. Only the net's operator changes the list and the turn.
    pub fn apply(&mut self, from: &str, body: &str, me: &str, now: DateTime<Utc>) -> Vec<NetNews> {
        let mut news = Vec::new();
        if !self.running() {
            return news;
        }
        let msg = NetMsg::parse(body);
        let runs = from == self.net_call;
        let ours = match &msg {
            Some(NetMsg::In { net, .. } | NetMsg::Out { net }) => *net == self.net_call,
            _ => runs || self.stations.iter().any(|s| s.call == from),
        };
        if !ours {
            return news;
        }
        self.last_utc = text(now);
        self.lines.push(NetLine {
            at_utc: text(now),
            call: from.into(),
            text: body.chars().take(MAX_LINE_CHARS).collect(),
        });
        if self.lines.len() > MAX_LINES {
            self.lines.remove(0);
        }
        match msg {
            Some(NetMsg::In { traffic, .. }) if !runs => {
                self.check_in(from, traffic, false, now);
                if from == me {
                    self.me = NetMe::Sent;
                }
            }
            Some(NetMsg::Out { .. }) if !runs => {
                self.leave(from, now);
                if from == me {
                    (self.me, self.report_on_turn) = (NetMe::Left, false);
                }
            }
            Some(NetMsg::Open { name }) if runs => {
                if !name.is_empty() {
                    self.name = name;
                }
            }
            Some(NetMsg::Ok { from, calls }) if runs => {
                for (no, call) in (from..).zip(&calls) {
                    self.confirm(no, call, me, now);
                }
            }
            Some(NetMsg::Next { no, call, then }) if runs => {
                self.confirm(no, &call, me, now);
                if let Some(s) = self.find(&call) {
                    (s.called_utc, s.spoke_utc) = (Some(text(now)), None);
                }
                if self.me == NetMe::In {
                    if call == me {
                        news.push(NetNews::Turn);
                    } else if then.as_deref() == Some(me) {
                        news.push(NetNews::Next);
                    }
                }
                (self.turn, self.then) = (Some(call), then);
            }
            Some(NetMsg::Close) if runs => {
                self.end("closed", now);
                news.push(NetNews::Closed);
            }
            // What the station whose turn it is has to say.
            None if self.turn.as_deref() == Some(from) => {
                self.turn = None;
                if let Some(s) = self.find(from) {
                    s.spoke_utc = Some(text(now));
                }
                if from == me {
                    self.report_on_turn = false;
                }
            }
            _ => {}
        }
        news
    }

    /// `call` is no longer in the net. One that never had a number is forgotten.
    pub fn leave(&mut self, call: &str, now: DateTime<Utc>) {
        self.stations.retain(|s| s.no.is_some() || s.call != call);
        if let Some(s) = self.find(call) {
            s.left_utc = Some(text(now));
        }
        for who in [&mut self.turn, &mut self.then] {
            if who.as_deref() == Some(call) {
                *who = None;
            }
        }
    }

    /// The message that confirms the most of what is not confirmed yet: first a
    /// station that missed it, then the new ones. The numbers in between go along.
    pub fn next_confirm(&self) -> Option<NetMsg> {
        let new = || self.stations.iter().filter(|s| s.no.is_none()).map(|s| s.call.clone());
        let last = self.stations.iter().filter_map(|s| s.no).max().unwrap_or(0);
        let missed = self.stations.iter().find(|s| s.no.is_some() && !s.confirmed && s.left_utc.is_none());
        let from = missed.and_then(|s| s.no).unwrap_or(last + 1);
        let known = (from..=last).map_while(|no| {
            self.stations.iter().find(|s| s.no == Some(no) && s.left_utc.is_none()).map(|s| s.call.clone())
        });
        let known: Vec<String> = known.collect();
        // New ones only follow if nothing is left out before them.
        let whole = from + known.len() as u32 == last + 1;
        let calls: Vec<String> = known.into_iter().chain(new().filter(|_| whole)).take(MAX_CONFIRM).collect();
        (!calls.is_empty() && from as usize + calls.len() <= MAX_STATIONS + 1).then_some(NetMsg::Ok { from, calls })
    }

    /// Those that have not been given a turn: the one already told that it is
    /// next, then priority traffic, then by number.
    fn queue(&self) -> Vec<&NetStation> {
        let mut q: Vec<_> = self
            .stations
            .iter()
            .filter(|s| s.no.is_some() && s.left_utc.is_none() && s.called_utc.is_none() && s.spoke_utc.is_none())
            .collect();
        q.sort_by_key(|s| (self.then.as_ref() != Some(&s.call), s.traffic != NetTraffic::Priority, s.no));
        q
    }

    /// The message that gives `call` its turn, or without one the next in line;
    /// `None` if there is none, or it has no number.
    pub fn next_turn(&self, call: Option<&str>) -> Option<NetMsg> {
        let q = self.queue();
        let s = match call {
            Some(c) => self.stations.iter().find(|s| s.call == c && s.left_utc.is_none())?,
            None => q.first()?,
        };
        let then = q.iter().find(|n| n.call != s.call).map(|n| n.call.clone());
        Some(NetMsg::Next { no: s.no?, call: s.call.clone(), then })
    }
}

/// A name as the operator typed it, if it can be sent.
pub fn name_ok(name: &str) -> Result<String, String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("Give the net a name".into());
    }
    if name.len() > MAX_NAME {
        return Err(format!("At most {MAX_NAME} bytes"));
    }
    if !plain(&name) {
        return Err("One line of plain text".into());
    }
    Ok(name)
}

/// The list as CSV, one row per station.
pub fn csv(n: &NetView) -> String {
    let mut out = String::from('\u{feff}');
    out.push_str(&super::export::csv_line(&[
        "net",
        "net_operator",
        "number",
        "callsign",
        "traffic",
        "checked_in_utc",
        "turn_utc",
        "heard_utc",
        "left_utc",
    ]));
    for s in &n.stations {
        let no = s.no.map(|n| n.to_string()).unwrap_or_default();
        let traffic = match s.traffic {
            NetTraffic::None => "",
            NetTraffic::Traffic => "traffic",
            NetTraffic::Priority => "priority",
        };
        let or = |t: &Option<String>| t.clone().unwrap_or_default();
        out.push_str(&super::export::csv_line(&[
            &n.name,
            &n.net_call,
            &no,
            &s.call,
            traffic,
            &s.in_utc,
            &or(&s.called_utc),
            &or(&s.spoke_utc),
            &or(&s.left_utc),
        ]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NET: &str = "ZS6NET";
    const ME: &str = "ZS5GHI";

    fn t(s: &str) -> DateTime<Utc> {
        time(s).unwrap()
    }
    fn now() -> DateTime<Utc> {
        t("2026-12-27T06:30:00Z")
    }
    fn s(x: &str) -> String {
        x.into()
    }

    #[test]
    fn the_texts_are_those_of_the_design() {
        let cases = [
            (
                "NET AT 100630Z 7110.0 Sunday Net",
                NetMsg::At { day: 10, hour: 6, minute: 30, freq_hz: 7_110_000, name: s("Sunday Net") },
            ),
            ("NET OPEN Sunday Net", NetMsg::Open { name: s("Sunday Net") }),
            ("NET OPEN", NetMsg::Open { name: s("") }),
            ("NET IN ZS6NET TFC", NetMsg::In { net: s(NET), traffic: NetTraffic::Traffic }),
            ("NET IN ZS6NET PRI", NetMsg::In { net: s(NET), traffic: NetTraffic::Priority }),
            ("NET IN ZS6NET", NetMsg::In { net: s(NET), traffic: NetTraffic::None }),
            ("NET OK 1 ZS1ABC ZS2DEF", NetMsg::Ok { from: 1, calls: vec![s("ZS1ABC"), s("ZS2DEF")] }),
            ("NET NEXT 2 ZS2DEF ZS5GHI", NetMsg::Next { no: 2, call: s("ZS2DEF"), then: Some(s(ME)) }),
            ("NET NEXT 2 ZS2DEF", NetMsg::Next { no: 2, call: s("ZS2DEF"), then: None }),
            ("NET OUT ZS6NET", NetMsg::Out { net: s(NET) }),
            ("NET CLOSE", NetMsg::Close),
        ];
        for (text, msg) in cases {
            assert_eq!(NetMsg::parse(text).as_ref(), Some(&msg), "{text}");
            assert_eq!(msg.text(MESSAGE_MAX).as_deref(), Some(text));
        }
        // Typed by hand in another program.
        assert_eq!(
            NetMsg::parse("net  in zs6net pri"),
            Some(NetMsg::In { net: s(NET), traffic: NetTraffic::Priority })
        );
        assert_eq!(NetMsg::parse("Net At 100630z 7110 x").unwrap().text(40).unwrap(), "NET AT 100630Z 7110.0 x");
    }

    #[test]
    fn other_texts_are_not_net_messages() {
        for text in [
            "",
            "NET",
            "net tonight 18:00",
            "NETWORK OPEN",
            "NET CLOSE soon",
            "NET IN PROGRESS",
            "NET IN ZS6NET QRT",
            "NET IN",
            "NET OK",
            "NET OK 1",
            "NET OK 0 ZS1ABC",
            "NET OK 1 ZS1ABC and more",
            "NET OK 200 ZS1ABC ZS2DEF",
            "NET OK 4294967295 ZS1ABC ZS2DEF",
            "NET NEXT ZS1ABC",
            "NET NEXT 1 ZS1ABC ZS2DEF ZS3GHI",
            "NET OUT",
            "NET AT 320630Z 7110.0",
            "NET AT 102430Z 7110.0",
            "NET AT 100660Z 7110.0",
            "NET AT 10063é 7110.0",
            "NET AT 100630Z",
            "NET AT 100630Z 0",
            "NET AT 100630Z -7.1",
            "NET AT 100630Z 7110.0001",
            "NET AT 100630Z 9999999",
            "NET AT 100630 7110.0",
        ] {
            assert_eq!(NetMsg::parse(text), None, "{text:?}");
        }
        // A longer name from another program is cut between characters.
        let NetMsg::Open { name } = NetMsg::parse(&format!("NET OPEN {}", "é".repeat(30))).unwrap() else { panic!() };
        assert_eq!(name, "é".repeat(12));
    }

    #[test]
    fn what_does_not_fit_is_left_out_and_never_cut() {
        let name = s("Twenty-four bytes long..");
        assert_eq!(name.len(), MAX_NAME);
        assert_eq!(NetMsg::Open { name: name.clone() }.text(40).unwrap().len(), 33);
        assert_eq!(NetMsg::Open { name: name.clone() }.text(32).unwrap(), "NET OPEN");
        let at = NetMsg::At { day: 1, hour: 2, minute: 3, freq_hz: 14_105_125, name };
        assert_eq!(at.text(40).unwrap(), "NET AT 010203Z 14105.125");
        let ok = NetMsg::Ok { from: 12, calls: vec![s("ZS1ABC/P"), s("ZS2DEF/P"), s("ZS3GHI/P"), s("ZS4JKL/P")] };
        assert_eq!(ok.text(40).unwrap(), "NET OK 12 ZS1ABC/P ZS2DEF/P ZS3GHI/P");
        let next = NetMsg::Next { no: 100, call: s("VERYLONGCALL1/P"), then: Some(s("VERYLONGCALL2/P")) };
        assert_eq!(next.text(40).unwrap(), "NET NEXT 100 VERYLONGCALL1/P");
        // DATAC15 leaves "ZS6NET" 19 bytes.
        assert_eq!(NetMsg::In { net: s(NET), traffic: NetTraffic::Priority }.text(19).unwrap(), "NET IN ZS6NET PRI");
        assert_eq!(next.text(19), None);
    }

    #[test]
    fn an_announced_day_is_the_next_one_of_that_number() {
        let at = |d, h, m, now: &str| announced_time(d, h, m, t(now)).map(text);
        assert_eq!(at(10, 6, 30, "2026-12-27T06:30:00Z").unwrap(), "2027-01-10T06:30:00.000Z");
        assert_eq!(at(28, 6, 30, "2026-12-27T06:30:00Z").unwrap(), "2026-12-28T06:30:00.000Z");
        // Begun a few minutes ago: that one, not next month's.
        assert_eq!(at(27, 6, 30, "2026-12-27T06:40:00Z").unwrap(), "2026-12-27T06:30:00.000Z");
        assert_eq!(at(27, 6, 30, "2026-12-27T07:01:00Z").unwrap(), "2027-01-27T06:30:00.000Z");
        assert_eq!(at(31, 0, 0, "2027-01-31T12:00:00Z").unwrap(), "2027-03-31T00:00:00.000Z");
        assert_eq!(at(1, 0, 0, "2026-12-31T23:50:00Z").unwrap(), "2027-01-01T00:00:00.000Z");
        assert_eq!(at(1, 0, 0, "2027-01-01T00:10:00Z").unwrap(), "2027-01-01T00:00:00.000Z");
    }

    /// What a station hears of the net, line by line.
    fn heard(n: &mut NetView, me: &str, lines: &[(&str, &str)]) -> Vec<NetNews> {
        lines.iter().flat_map(|(from, body)| n.apply(from, body, me, now())).collect()
    }

    fn list(n: &NetView) -> Vec<(Option<u32>, &str)> {
        n.stations.iter().map(|s| (s.no, s.call.as_str())).collect()
    }

    #[test]
    fn a_net_from_opening_to_closing() {
        let mut n = NetView::new(NET, "Sunday Net", true, now());
        heard(
            &mut n,
            NET,
            &[("ZS1ABC", "NET IN ZS6NET"), ("ZS2DEF", "NET IN ZS6NET PRI"), ("ZS2DEF", "NET IN ZS6NET PRI")],
        );
        assert_eq!(list(&n), [(None, "ZS1ABC"), (None, "ZS2DEF")]);
        assert_eq!(n.next_turn(None), None, "nobody has a number yet");
        let ok = n.next_confirm().unwrap().text(40).unwrap();
        assert_eq!(ok, "NET OK 1 ZS1ABC ZS2DEF");
        heard(&mut n, NET, &[(NET, &ok)]);
        assert_eq!(n.next_confirm(), None);
        // Priority goes first.
        let next = n.next_turn(None).unwrap().text(40).unwrap();
        assert_eq!(next, "NET NEXT 2 ZS2DEF ZS1ABC");
        heard(&mut n, NET, &[(NET, &next), ("ZS1ABC", "out of turn"), ("ZS2DEF", "All well")]);
        assert_eq!((n.turn.as_deref(), n.then.as_deref()), (None, Some("ZS1ABC")));
        assert!(n.stations[1].spoke_utc.is_some() && n.stations[0].spoke_utc.is_none());
        // It was told so: priority traffic that comes in now goes after it.
        heard(&mut n, NET, &[("ZS3GHI", "NET IN ZS6NET PRI"), (NET, "NET OK 3 ZS3GHI")]);
        assert_eq!(n.next_turn(None).unwrap().text(40).unwrap(), "NET NEXT 1 ZS1ABC ZS3GHI");
        n.leave("ZS3GHI", now());
        // One that does not answer is passed over, and can be asked again.
        heard(&mut n, NET, &[(NET, "NET NEXT 1 ZS1ABC")]);
        assert_eq!(n.next_turn(None), None);
        assert_eq!(n.next_turn(Some("ZS1ABC")).unwrap().text(40).unwrap(), "NET NEXT 1 ZS1ABC");
        assert_eq!(heard(&mut n, NET, &[(NET, "NET CLOSE"), ("ZS1ABC", "too late")]), [NetNews::Closed]);
        assert_eq!((n.ended.as_deref(), n.lines.last().unwrap().text.as_str()), (Some("closed"), "NET CLOSE"));
        assert!(csv(&n).contains("Sunday Net,ZS6NET,2,ZS2DEF,priority,2026-12-27T06:30:00.000Z"), "{}", csv(&n));
    }

    #[test]
    fn a_station_that_missed_its_confirmation_gets_it_again() {
        let mut n = NetView::new(NET, "x", true, now());
        for i in 1..=6 {
            n.check_in(&format!("ZS{i}A"), NetTraffic::None, false, now());
        }
        heard(&mut n, NET, &[(NET, "NET OK 1 ZS1A ZS2A ZS3A ZS4A"), ("ZS3A", "NET IN ZS6NET")]);
        // The number it has, and as many after it as fit in one message.
        assert_eq!(n.next_confirm().unwrap().text(40).unwrap(), "NET OK 3 ZS3A ZS4A ZS5A ZS6A");
        heard(&mut n, NET, &[(NET, "NET OK 3 ZS3A ZS4A ZS5A ZS6A")]);
        assert_eq!((n.next_confirm(), n.stations.len()), (None, 6));
        // One that has left is not named again, and nothing follows over the gap.
        heard(&mut n, NET, &[("ZS4A", "NET OUT ZS6NET"), ("ZS3A", "NET IN ZS6NET"), ("ZS7A", "NET IN ZS6NET")]);
        assert_eq!(n.next_confirm().unwrap().text(40).unwrap(), "NET OK 3 ZS3A");
        heard(&mut n, NET, &[(NET, "NET OK 3 ZS3A")]);
        assert_eq!(n.next_confirm().unwrap().text(40).unwrap(), "NET OK 7 ZS7A");
    }

    #[test]
    fn a_member_with_gaps_fills_them_from_later_messages() {
        let mut n = NetView::new(NET, "x", false, now());
        n.me = NetMe::Sent;
        // Missed: OK 1 ZS1ABC ZS2DEF.
        heard(&mut n, ME, &[(NET, "NET OK 3 ZS5GHI")]);
        assert_eq!((list(&n), n.me), (vec![(Some(3), ME)], NetMe::In));
        assert_eq!(heard(&mut n, ME, &[(NET, "NET NEXT 2 ZS2DEF ZS5GHI")]), [NetNews::Next]);
        assert_eq!(list(&n), [(Some(2), "ZS2DEF"), (Some(3), ME)]);
        assert_eq!(heard(&mut n, ME, &[(NET, "NET NEXT 3 ZS5GHI")]), [NetNews::Turn]);
        (n.report, n.report_on_turn) = (s("hello"), true);
        heard(&mut n, ME, &[(ME, "hello")]);
        assert!(!n.report_on_turn && n.turn.is_none());
        heard(&mut n, ME, &[(ME, "NET OUT ZS6NET"), (NET, "NET OK 3 ZS5GHI")]);
        assert_eq!(n.me, NetMe::Left, "a late confirmation does not bring it back");
    }

    #[test]
    fn only_the_nets_operator_changes_the_list_and_the_turn() {
        let mut n = NetView::new(NET, "x", false, now());
        n.me = NetMe::Sent;
        heard(&mut n, ME, &[(NET, "NET OK 1 ZS1ABC ZS5GHI")]);
        let before = (n.stations.clone(), n.turn.clone(), n.me);
        let news = heard(
            &mut n,
            ME,
            &[
                ("ZS1ABC", "NET NEXT 2 ZS5GHI"),
                ("ZS1ABC", "NET OK 1 ZS9BAD"),
                ("ZS1ABC", "NET CLOSE"),
                ("ZS9BAD", "NET OPEN other"),
                ("ZS9BAD", "NET IN ZS8XYZ"),
                ("ZS9BAD", "NET OUT ZS8XYZ"),
            ],
        );
        assert!(news.is_empty() && n.running());
        assert_eq!((n.stations.clone(), n.turn.clone(), n.me), before);
        assert_eq!(n.name, "x");
    }

    #[test]
    fn a_flood_of_check_ins_stays_bounded() {
        let mut n = NetView::new(NET, "x", false, now());
        for i in 0..1000 {
            heard(&mut n, ME, &[(&format!("ZS{i}X"), "NET IN ZS6NET")]);
        }
        assert_eq!((n.stations.len(), n.lines.len()), (MAX_STATIONS, MAX_LINES));
        // A station that the operator confirms still gets its place.
        heard(&mut n, ME, &[(NET, "NET OK 1 ZS5GHI")]);
        assert_eq!((n.stations.len(), n.stations[0].call.as_str()), (MAX_STATIONS, ME));
    }

    #[test]
    fn silence_ends_a_net_and_the_same_name_later_is_another() {
        let n = NetView::new(NET, "Sunday Net", false, now());
        assert!(!n.is_another("Sunday Net", now() + Duration::minutes(10)), "opened again for late stations");
        assert!(n.is_another("Monday Net", now() + Duration::minutes(10)));
        assert!(n.is_another("Sunday Net", now() + Duration::minutes(31)));
        assert!(!n.run_out(now() + Duration::minutes(119)) && n.run_out(now() + Duration::minutes(121)));
        let mine = NetView { mine: true, ..n };
        assert!(!mine.run_out(now() + Duration::hours(11)) && mine.run_out(now() + Duration::hours(13)));
    }
}
