//! Pairing a new device. The station shows a code, as a QR code or as text:
//! where the station is, the fingerprint of its key, and a secret that works
//! once. The device checks the station against the fingerprint and shows the
//! secret; then the operator at the station still has to say yes.

use crate::keys::Fingerprint;
use crate::policy::Role;
use rand::TryRngCore;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::time::Instant;

/// How long a code works.
pub const OPEN_FOR: Duration = Duration::from_secs(5 * 60);
/// How long the operator has to answer once a device has shown the secret.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(2 * 60);
/// Wrong secrets before the code stops working.
const WRONG_ALLOWED: u32 = 5;

/// Letters and digits only, in capitals: a QR code holds those in less room.
const PREFIX: &str = "IONHAM1";
const MAX_HOSTS: usize = 8;

/// What the pairing code says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Code {
    /// The station's names and addresses, tried in order.
    pub hosts: Vec<String>,
    pub port: u16,
    pub station: Fingerprint,
    pub secret: [u8; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this is not a pairing code of an IonHamChat station, or part of it is missing")]
pub struct NotACode;

impl Code {
    pub fn text(&self) -> String {
        let mut b = self.port.to_be_bytes().to_vec();
        b.extend_from_slice(&self.station.0);
        b.extend_from_slice(&self.secret);
        for h in self.hosts.iter().filter(|h| h.len() < 256).take(MAX_HOSTS) {
            b.push(h.len() as u8);
            b.extend_from_slice(h.as_bytes());
        }
        // Four bytes to catch a code that was cut or mistyped.
        let check: [u8; 32] = Sha256::digest(&b).into();
        b.extend_from_slice(&check[..4]);
        format!("{PREFIX}{}", hex::encode_upper(b))
    }

    /// Reads a code as scanned or pasted: spaces and line breaks do not matter.
    pub fn parse(text: &str) -> Result<Self, NotACode> {
        let plain: String = text.chars().filter(|c| !c.is_whitespace()).take(8 * 1024).collect();
        let bytes =
            plain.to_ascii_uppercase().strip_prefix(PREFIX).and_then(|h| hex::decode(h).ok()).ok_or(NotACode)?;
        let (body, check) = bytes.split_last_chunk::<4>().ok_or(NotACode)?;
        if Sha256::digest(body)[..4] != check[..] || body.len() < 50 {
            return Err(NotACode);
        }
        let (head, mut rest) = body.split_at(50);
        let mut hosts = Vec::new();
        while let Some((&len, tail)) = rest.split_first() {
            let host = tail.get(..usize::from(len)).ok_or(NotACode)?;
            hosts.push(String::from_utf8(host.to_vec()).map_err(|_| NotACode)?);
            rest = &tail[usize::from(len)..];
        }
        if hosts.is_empty() || hosts.len() > MAX_HOSTS {
            return Err(NotACode);
        }
        Ok(Code {
            hosts,
            port: u16::from_be_bytes([head[0], head[1]]),
            station: Fingerprint(head[2..34].try_into().map_err(|_| NotACode)?),
            secret: head[34..50].try_into().map_err(|_| NotACode)?,
        })
    }
}

pub fn new_secret() -> [u8; 16] {
    let mut secret = [0u8; 16];
    rand::rngs::OsRng.try_fill_bytes(&mut secret).expect("the operating system provides randomness");
    secret
}

/// The one pairing under way at the station.
#[derive(Debug)]
pub struct Window {
    /// A digest, so that comparing takes as long for any wrong secret.
    secret: [u8; 32],
    pub role: Role,
    pub until: Instant,
    wrong: u32,
}

impl Window {
    pub fn open(secret: &[u8; 16], role: Role, now: Instant) -> Self {
        Window { secret: Sha256::digest(secret).into(), role, until: now + OPEN_FOR, wrong: 0 }
    }

    pub fn is_open(&self, now: Instant) -> bool {
        now < self.until && self.wrong < WRONG_ALLOWED
    }

    /// Whether `shown` (hex) is the secret. The caller closes the window on
    /// `true`: a secret works once.
    pub fn accepts(&mut self, shown: &str, now: Instant) -> bool {
        if !self.is_open(now) {
            return false;
        }
        let digest: Option<[u8; 32]> = hex::decode(shown).ok().map(|s| Sha256::digest(s).into());
        let right = digest == Some(self.secret);
        self.wrong += u32::from(!right);
        right
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code() -> Code {
        Code {
            hosts: vec!["shack.local".into(), "192.168.1.20".into()],
            port: crate::DEFAULT_PORT,
            station: Fingerprint([7; 32]),
            secret: [9; 16],
        }
    }

    #[test]
    fn a_code_reads_back_as_shown_or_pasted() {
        let text = code().text();
        assert!(text.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()), "{text}");
        assert_eq!(Code::parse(&text), Ok(code()));
        let pasted = format!("  {}\n{}\n", text[..40].to_lowercase(), &text[40..]);
        assert_eq!(Code::parse(&pasted), Ok(code()));
    }

    #[test]
    fn a_damaged_code_is_refused() {
        let text = code().text();
        for cut in 0..text.len() {
            assert_eq!(Code::parse(&text[..cut]), Err(NotACode), "{cut}");
        }
        let changed = text.replacen("07", "08", 1);
        assert_eq!(Code::parse(&changed), Err(NotACode));
        assert_eq!(Code::parse("https://example.com"), Err(NotACode));
        assert_eq!(Code::parse(&Code { hosts: vec![], ..code() }.text()), Err(NotACode));
    }

    #[tokio::test(start_paused = true)]
    async fn a_secret_works_for_five_minutes_and_five_mistakes() {
        let now = Instant::now();
        let right = hex::encode([9; 16]);
        let mut w = Window::open(&[9; 16], Role::Operate, now);
        assert!(!w.accepts("", now) && !w.accepts("not hex", now) && !w.accepts(&hex::encode([8; 16]), now));
        assert!(w.accepts(&right, now + OPEN_FOR - Duration::from_secs(1)));
        assert!(!w.accepts(&right, now + OPEN_FOR));
        let mut w = Window::open(&[9; 16], Role::Operate, now);
        (0..5).for_each(|_| assert!(!w.accepts("00", now)));
        assert!(!w.accepts(&right, now), "closed after five wrong ones");
    }
}
