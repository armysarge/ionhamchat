//! Link encryption for the modems that have none of their own (link
//! encryption design, 26 Dec 2026): the Noise Protocol Framework's KK
//! pattern, as the `snow` crate implements it. Both stations already hold
//! each other's X25519 station key; each link gets fresh keys.
//!
//! The caller writes the first message, the answering station the second.
//! After that every byte either way travels in records: a length (u16,
//! big-endian), then that many bytes of ciphertext. The modem's stream is in
//! order and complete, so a record that does not open means tampering or
//! wrong keys, and the link ends: there is no way back into the clear.

use super::keys::PrivateKey;
use mch_protocol::{HEADER_LEN, LINK_KEY_LEN, MAX_PAYLOAD};
use snow::{Builder, HandshakeState, TransportState};

const PATTERN: &str = "Noise_KK_25519_ChaChaPoly_SHA256";
const LABEL: &[u8] = b"IonHamChat link encryption v1";
/// What a record adds to the bytes in it: its length and the cipher's tag.
pub const RECORD_OVERHEAD: usize = 2 + TAG;
const TAG: usize = 16;
const MAX_PLAIN: usize = HEADER_LEN + MAX_PAYLOAD;

/// This station's private key and the trusted key held for the other one.
#[derive(Clone)]
pub struct SealKeys {
    pub own: PrivateKey,
    pub peer: [u8; 32],
}

/// Never the private key's bytes.
impl std::fmt::Debug for SealKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealKeys").field("own", &"<set>").field("peer", &super::keys::fingerprint(&self.peer)).finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LinkCryptoError {
    /// Wrong keys, or something on the way changed the greeting.
    #[error("the keys of the two stations do not match")]
    Handshake,
    #[error("a record on the encrypted link could not be opened")]
    Record,
}

/// What both stations saw at the link's start, mixed into the keys: a HELLO
/// changed on the way makes the handshake fail. The caller comes first.
pub fn prologue(caller: &str, caller_hello: &[u8], answerer: &str, answerer_hello: &[u8]) -> Vec<u8> {
    let (caller, answerer) = (caller.trim().to_ascii_uppercase(), answerer.trim().to_ascii_uppercase());
    let mut v = Vec::new();
    for part in [LABEL, caller.as_bytes(), caller_hello, answerer.as_bytes(), answerer_hello] {
        v.extend_from_slice(&(part.len() as u32).to_be_bytes());
        v.extend_from_slice(part);
    }
    v
}

fn builder<'a>(keys: &'a SealKeys, prologue: &'a [u8]) -> Result<Builder<'a>, snow::Error> {
    Builder::new(PATTERN.parse()?)
        .local_private_key(keys.own.as_slice())?
        .remote_public_key(&keys.peer)?
        .prologue(prologue)
}

/// The two-message key exchange.
pub struct Handshake(Box<HandshakeState>);

impl Handshake {
    pub fn new(keys: &SealKeys, prologue: &[u8], caller: bool) -> Result<Handshake, LinkCryptoError> {
        let state = builder(keys, prologue)
            .and_then(|b| if caller { b.build_initiator() } else { b.build_responder() })
            .map_err(|_| LinkCryptoError::Handshake)?;
        Ok(Handshake(Box::new(state)))
    }

    /// Our message.
    pub fn write(&mut self) -> Result<[u8; LINK_KEY_LEN], LinkCryptoError> {
        let mut out = [0u8; LINK_KEY_LEN];
        match self.0.write_message(&[], &mut out) {
            Ok(LINK_KEY_LEN) => Ok(out),
            _ => Err(LinkCryptoError::Handshake),
        }
    }

    /// The other station's message: an error unless it holds the key we trust,
    /// trusts ours, and saw the same greeting.
    pub fn read(&mut self, message: &[u8]) -> Result<(), LinkCryptoError> {
        match self.0.read_message(message, &mut [0u8; LINK_KEY_LEN]) {
            Ok(0) => Ok(()),
            _ => Err(LinkCryptoError::Handshake),
        }
    }

    /// The link's own keys, once both messages have passed.
    pub fn finish(self) -> Result<Sealer, LinkCryptoError> {
        let state = self.0.into_transport_mode().map_err(|_| LinkCryptoError::Handshake)?;
        Ok(Sealer { state, incoming: Vec::new() })
    }
}

/// An encrypted link, both ways.
pub struct Sealer {
    state: TransportState,
    /// Received and not yet a whole record.
    incoming: Vec<u8>,
}

impl Sealer {
    /// One record holding `plain` (one frame).
    pub fn seal(&mut self, plain: &[u8]) -> Result<Vec<u8>, LinkCryptoError> {
        if plain.len() > MAX_PLAIN {
            return Err(LinkCryptoError::Record);
        }
        let mut out = vec![0u8; plain.len() + RECORD_OVERHEAD];
        let n = self.state.write_message(plain, &mut out[2..]).map_err(|_| LinkCryptoError::Record)?;
        out[..2].copy_from_slice(&(n as u16).to_be_bytes());
        out.truncate(2 + n);
        Ok(out)
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.incoming.extend_from_slice(bytes);
    }

    /// The next whole record, opened; `None` until one is complete.
    pub fn open(&mut self) -> Result<Option<Vec<u8>>, LinkCryptoError> {
        let Some(head) = self.incoming.first_chunk::<2>() else { return Ok(None) };
        let len = u16::from_be_bytes(*head) as usize;
        if !(TAG + 1..=MAX_PLAIN + TAG).contains(&len) {
            return Err(LinkCryptoError::Record);
        }
        if self.incoming.len() < 2 + len {
            return Ok(None);
        }
        let mut plain = vec![0u8; len];
        let n = self.state.read_message(&self.incoming[2..2 + len], &mut plain).map_err(|_| LinkCryptoError::Record)?;
        plain.truncate(n);
        self.incoming.drain(..2 + len);
        Ok(Some(plain))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::keys;

    fn pair() -> (SealKeys, SealKeys) {
        let ((a, a_pub), (b, b_pub)) = (keys::generate(), keys::generate());
        (SealKeys { own: a, peer: b_pub }, SealKeys { own: b, peer: a_pub })
    }

    fn linked() -> (Sealer, Sealer) {
        let (a, b) = pair();
        let p = prologue("ZS6ABC", b"one", "SIM1", b"two");
        let (mut i, mut r) = (Handshake::new(&a, &p, true).unwrap(), Handshake::new(&b, &p, false).unwrap());
        r.read(&i.write().unwrap()).unwrap();
        i.read(&r.write().unwrap()).unwrap();
        (i.finish().unwrap(), r.finish().unwrap())
    }

    #[test]
    fn both_ways_in_any_pieces() {
        let (mut a, mut b) = linked();
        let mut wire = a.seal(b"first").unwrap();
        assert_eq!(wire.len(), 5 + RECORD_OVERHEAD);
        wire.extend(a.seal(&[7; MAX_PLAIN]).unwrap());
        let mut got = Vec::new();
        for piece in wire.chunks(97) {
            b.push(piece);
            while let Some(p) = b.open().unwrap() {
                got.push(p);
            }
        }
        assert_eq!(got, [b"first".to_vec(), vec![7; MAX_PLAIN]]);
        let back = b.seal(b"back").unwrap();
        a.push(&back);
        assert_eq!(a.open().unwrap().as_deref(), Some(&b"back"[..]));
        assert_eq!(a.open(), Ok(None));
        assert!(a.seal(&[0; MAX_PLAIN + 1]).is_err());
    }

    #[test]
    fn a_changed_repeated_or_reflected_record_is_refused() {
        for at in 0..5 + RECORD_OVERHEAD {
            let (mut a, mut b) = linked();
            let mut wire = a.seal(b"hello").unwrap();
            wire[at] ^= 1;
            b.push(&wire);
            // A changed length may leave the record short: nothing comes out either way.
            assert!(!matches!(b.open(), Ok(Some(_))), "byte {at}");
        }
        let (mut a, mut b) = linked();
        let wire = a.seal(b"hello").unwrap();
        b.push(&wire);
        b.push(&wire);
        assert!(matches!(b.open(), Ok(Some(_))));
        assert_eq!(b.open(), Err(LinkCryptoError::Record), "the same record twice");
        a.push(&wire);
        assert_eq!(a.open(), Err(LinkCryptoError::Record), "our own record sent back");
    }

    #[test]
    fn plain_text_is_not_a_record() {
        let (_, mut b) = linked();
        b.push(b"MCH1\x01\x10");
        assert_eq!(b.open(), Err(LinkCryptoError::Record), "a frame in the clear is refused at once");
    }

    #[test]
    fn wrong_keys_or_a_changed_greeting_fail_the_handshake() {
        let (a, b) = pair();
        let (_, stranger) = keys::generate();
        let p = prologue("ZS6ABC", b"one", "SIM1", b"two");
        let first = || Handshake::new(&a, &p, true).unwrap().write().unwrap();
        let read = |keys: &SealKeys, p: &[u8]| Handshake::new(keys, p, false).unwrap().read(&first());
        assert_eq!(read(&b, &p), Ok(()));
        assert_eq!(read(&SealKeys { peer: stranger, ..b.clone() }, &p), Err(LinkCryptoError::Handshake));
        assert_eq!(read(&SealKeys { own: keys::generate().0, ..b.clone() }, &p), Err(LinkCryptoError::Handshake));
        for changed in [
            prologue("ZS6ABC", b"onE", "SIM1", b"two"),
            prologue("ZS6ABC", b"one", "SIM1", b"twO"),
            prologue("ZS6ABD", b"one", "SIM1", b"two"),
            prologue("SIM1", b"two", "ZS6ABC", b"one"),
        ] {
            assert_eq!(read(&b, &changed), Err(LinkCryptoError::Handshake));
        }
        assert_eq!(p, prologue(" zs6abc", b"one", "sim1", b"two"), "callsigns in any case");
    }

    #[test]
    fn two_links_never_share_keys() {
        let (a, b) = pair();
        let run = || {
            let (mut i, mut r) = (Handshake::new(&a, b"", true).unwrap(), Handshake::new(&b, b"", false).unwrap());
            r.read(&i.write().unwrap()).unwrap();
            i.read(&r.write().unwrap()).unwrap();
            i.finish().unwrap().seal(b"same").unwrap()
        };
        assert_ne!(run(), run());
    }

    /// A published vector for this exact Noise pattern: "cacophony", as
    /// shipped in snow's own tests (tests/vectors/cacophony.txt).
    #[test]
    fn a_published_noise_vector_passes() {
        let h = |s: &str| hex::decode(s).unwrap();
        let key = |s: &str| zeroize::Zeroizing::new(<[u8; 32]>::try_from(h(s)).unwrap());
        let init = SealKeys {
            own: key("e61ef9919cde45dd5f82166404bd08e38bceb5dfdfded0a34c8df7ed542214d1"),
            peer: *key("31e0303fd6418d2f8c0e78b91f22e8caed0fbe48656dcf4767e4834f701b8f62"),
        };
        let resp = SealKeys {
            own: key("4a3acbfdb163dec651dfa3194dece676d437029c62a408b4c5ea9114246e4893"),
            peer: *key("6bc3822a2aa7f4e6981d6538692b3cdf3e6df9eea6ed269eb41d93c22757b75a"),
        };
        let prologue = h("4a6f686e2047616c74");
        let (e_i, e_r) = (
            h("893e28b9dc6ca8d611ab664754b8ceb7bac5117349a4439a6b0569da977c464a"),
            h("bbdb4cdbd309f1a1f2e1456967fe288cadd6f712d65dc7b7793d5e63da6b375b"),
        );
        let i = builder(&init, &prologue).unwrap().fixed_ephemeral_key_for_testing_only(&e_i);
        let r = builder(&resp, &prologue).unwrap().fixed_ephemeral_key_for_testing_only(&e_r);
        let (mut i, mut r) = (i.build_initiator().unwrap(), r.build_responder().unwrap());
        let (mut wire, mut plain) = ([0u8; 256], [0u8; 256]);
        let n = i.write_message(&h("4c756477696720766f6e204d69736573"), &mut wire).unwrap();
        assert_eq!(
            hex::encode(&wire[..n]),
            "ca35def5ae56cec33dc2036731ab14896bc4c75dbb07a61f879f8e3afa4c79440177015efc1fe7a37c629af7120a96274e6ab7afcc9261901d0e09ae32a5bb96"
        );
        r.read_message(&wire[..n], &mut plain).unwrap();
        let n = r.write_message(&h("4d757272617920526f746862617264"), &mut wire).unwrap();
        assert_eq!(
            hex::encode(&wire[..n]),
            "95ebc60d2b1fa672c1f46a8aa265ef51bfe38e7ccb39ec5be34069f144808843b274d3429adc47ca093ba63ef90f8da89fda108db471dccfa4894aa7b00003"
        );
        i.read_message(&wire[..n], &mut plain).unwrap();
        let mut i = Handshake(Box::new(i)).finish().unwrap();
        let mut r = Handshake(Box::new(r)).finish().unwrap();
        let record = i.seal(&h("462e20412e20486179656b")).unwrap();
        assert_eq!(hex::encode(&record[2..]), "966b05bc69ec01b8454d3160a214e6f24a3d884eb31ec2408af63f");
        let record = r.seal(&h("4361726c204d656e676572")).unwrap();
        assert_eq!(hex::encode(&record[2..]), "0ad887fba4f611bbb4afe44ba3556b8164332ca7d5934634d63d80");
    }
}
