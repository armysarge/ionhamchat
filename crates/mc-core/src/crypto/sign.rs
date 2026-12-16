//! Signing with the station key (signed messages, design 12 Dec 2026).
//!
//! XEdDSA as libsignal implements it (`rust/core/src/curve/curve25519.rs`):
//! the X25519 station key signs, and a trusted `<CALLSIGN>.pub` checks. The
//! Edwards public key's sign bit travels in the top bit of the signature's
//! last byte (libsignal's variant; the Signal specification negates the key
//! instead). Checking is stricter than libsignal's: `u` must be canonical,
//! `s` must be below the group order, and neither `R` nor `A` may be of small
//! order. Every honest signature passes all three.

use super::keys;
use curve25519_dalek::edwards::{CompressedEdwardsY, EdwardsPoint};
use curve25519_dalek::montgomery::MontgomeryPoint;
use curve25519_dalek::scalar::Scalar;
use rand::TryRngCore;
use serde::Serialize;
use sha2::{Digest, Sha512};
use ts_rs::TS;
use zeroize::Zeroizing;

pub const SIGNATURE_LEN: usize = 64;
pub type Signature = [u8; SIGNATURE_LEN];

/// What a received signature showed. "Unsigned" is the absence of one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(tag = "result", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum SignatureCheck {
    /// It checks against the key held for that callsign.
    Verified { fingerprint: String },
    /// Signed, but no key is held for that callsign: nothing is claimed.
    NoKey,
    /// It does not check against the key held: maybe not that station.
    Mismatch,
}

impl SignatureCheck {
    /// As stored.
    pub fn as_str(&self) -> &'static str {
        match self {
            SignatureCheck::Verified { .. } => "verified",
            SignatureCheck::NoKey => "noKey",
            SignatureCheck::Mismatch => "mismatch",
        }
    }
}

/// XEdDSA's first-hash prefix: 0xFE, then 31 bytes of 0xFF.
const HASH1_PREFIX: [u8; 32] = {
    let mut p = [0xffu8; 32];
    p[0] = 0xfe;
    p
};

fn wide(h: Sha512) -> Scalar {
    let out: [u8; 64] = h.finalize().into();
    Scalar::from_bytes_mod_order_wide(&out)
}

/// `message` is the concatenation of its pieces.
pub fn sign(private: &[u8; 32], message: &[&[u8]]) -> Signature {
    // Clamped in place, in memory that is wiped (audit 2 L14: no plain copy).
    let mut key = Zeroizing::new(*private);
    key[0] &= 248;
    key[31] &= 127;
    key[31] |= 64;
    let a = Zeroizing::new(Scalar::from_bytes_mod_order(*key));
    let cap_a = EdwardsPoint::mul_base(&a).compress();
    let sign_bit = cap_a.as_bytes()[31] & 0x80;

    let mut random = Zeroizing::new([0u8; 64]);
    rand::rngs::OsRng.try_fill_bytes(random.as_mut()).expect("the operating system provides randomness");
    let mut h1 = Sha512::new();
    h1.update(HASH1_PREFIX);
    h1.update(key.as_slice());
    for piece in message {
        h1.update(piece);
    }
    h1.update(random.as_slice());
    let r = Zeroizing::new(wide(h1));
    let cap_r = EdwardsPoint::mul_base(&r).compress();

    let mut h = Sha512::new();
    h.update(cap_r.as_bytes());
    h.update(cap_a.as_bytes());
    for piece in message {
        h.update(piece);
    }
    // By reference: no plain copies of the secret scalars (audit 2 L14).
    let s = wide(h) * &*a + &*r;

    let mut sig = [0u8; SIGNATURE_LEN];
    sig[..32].copy_from_slice(cap_r.as_bytes());
    sig[32..].copy_from_slice(s.as_bytes());
    sig[63] &= 0x7f;
    sig[63] |= sign_bit;
    sig
}

/// `u < p = 2^255 - 19`, comparing little-endian bytes from the top.
fn canonical_u(u: &[u8; 32]) -> bool {
    let mut p = [0xffu8; 32];
    p[0] = 0xed;
    p[31] = 0x7f;
    for i in (0..32).rev() {
        if u[i] != p[i] {
            return u[i] < p[i];
        }
    }
    false
}

pub fn verify(public: &[u8; 32], message: &[&[u8]], sig: &Signature) -> bool {
    let sign_bit = sig[63] >> 7;
    if !canonical_u(public) {
        return false;
    }
    let Some(cap_a) = MontgomeryPoint(*public).to_edwards(sign_bit) else { return false };
    if cap_a.is_small_order() {
        return false;
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&sig[32..]);
    s[31] &= 0x7f;
    let Some(s) = Option::<Scalar>::from(Scalar::from_canonical_bytes(s)) else { return false };
    let mut r_bytes = [0u8; 32];
    r_bytes.copy_from_slice(&sig[..32]);
    match CompressedEdwardsY(r_bytes).decompress() {
        Some(r) if !r.is_small_order() => {}
        _ => return false,
    }
    let mut h = Sha512::new();
    h.update(r_bytes);
    h.update(cap_a.compress().as_bytes());
    for piece in message {
        h.update(piece);
    }
    let h = wide(h);
    EdwardsPoint::vartime_double_scalar_mul_basepoint(&h, &-cap_a, &s).compress().as_bytes() == &r_bytes
}

/// What a signature shows against the key held for its sender, if any.
pub fn check(peer_key: Option<&[u8; 32]>, message: &[&[u8]], sig: &Signature) -> SignatureCheck {
    match peer_key {
        None => SignatureCheck::NoKey,
        Some(k) if verify(k, message, sig) => SignatureCheck::Verified { fingerprint: keys::fingerprint(k) },
        Some(_) => SignatureCheck::Mismatch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::keys;
    use rand::Rng;

    fn m(s: &[u8]) -> [&[u8]; 1] {
        [s]
    }

    fn h<const N: usize>(s: &str) -> [u8; N] {
        hex::decode(s).unwrap().try_into().unwrap()
    }

    // libsignal rust/core/src/curve/curve25519.rs, test_signature.
    fn alice_private() -> [u8; 32] {
        h("c097248412e58bf05df487968205132794178e367637f5818f81e0e6ce73e865")
    }
    fn alice_public() -> [u8; 32] {
        h("ab7e717d4a163b7d9a1d8071dfe9dcf8cdcd1cea3339b6356be84d887e322c64")
    }
    // The message is 33 bytes: libsignal's 0x05 key-type byte, then the key.
    fn alice_ephemeral() -> [u8; 33] {
        h("05edce9d9c415ca78cb7252e72c2c4a554d3eb29485a0e1d503118d1a82d99fb4a")
    }
    fn alice_signature() -> [u8; 64] {
        h("5de88ca9a89b4a115da79109c67c9c7464a3e4180274f1cb8c63c2984e286dfbede82deb9dcd9fae0bfbb821569b3d9001bd8130cd11d486cef047bd60b86e88")
    }

    #[test]
    fn libsignal_vector_verifies() {
        assert_eq!(keys::public_of(&alice_private()), alice_public());
        let msg = alice_ephemeral();
        assert!(verify(&alice_public(), &[&msg], &alice_signature()));
        for i in 0..64 {
            let mut s = alice_signature();
            s[i] ^= 1;
            assert!(!verify(&alice_public(), &[&msg], &s), "bit flip at {i}");
        }
    }

    #[test]
    fn our_signature_of_the_vector_message_verifies() {
        let msg = alice_ephemeral();
        let sig = sign(&alice_private(), &[&msg]);
        assert!(verify(&alice_public(), &[&msg], &sig));
    }

    #[test]
    fn sign_then_verify_round_trips() {
        let mut rng = rand::rng();
        for _ in 0..64 {
            let (private, public) = keys::generate();
            let len = rng.random_range(0..300);
            let msg: Vec<u8> = (0..len).map(|_| rng.random()).collect();
            let a = rng.random_range(0..=len);
            let b = rng.random_range(a..=len);
            let pieces: [&[u8]; 3] = [&msg[..a], &msg[a..b], &msg[b..]];
            let sig = sign(&private, &pieces);
            assert!(verify(&public, &[&msg], &sig), "len {len}");
        }
    }

    #[test]
    fn message_pieces_are_concatenated() {
        let (k, p) = keys::generate();
        let sig = sign(&k, &[&b"ab"[..], &b"c"[..]]);
        assert!(verify(&p, &m(b"abc"), &sig));
    }

    #[test]
    fn another_key_or_message_fails() {
        let (k, p) = keys::generate();
        let (_, other) = keys::generate();
        let sig = sign(&k, &m(b"73"));
        assert!(verify(&p, &m(b"73"), &sig));
        assert!(!verify(&other, &m(b"73"), &sig));
        assert!(!verify(&p, &m(b"74"), &sig));
    }

    /// The group order q, little-endian.
    const Q: [u8; 32] = [
        0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde, 0x14, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
    ];

    #[test]
    fn non_canonical_s_is_refused() {
        let (k, p) = keys::generate();
        let sig = sign(&k, &m(b"cq"));
        let sign_bit = sig[63] & 0x80;
        let mut s = [0u8; 32];
        s.copy_from_slice(&sig[32..]);
        s[31] &= 0x7f;
        // s + q: the same scalar mod q, still under 2^253.
        let mut carry = 0u16;
        for i in 0..32 {
            let v = u16::from(s[i]) + u16::from(Q[i]) + carry;
            s[i] = v as u8;
            carry = v >> 8;
        }
        assert_eq!(carry, 0);
        assert_eq!(s[31] & 0xe0, 0, "s + q fits under 2^253");
        let mut forged = sig;
        forged[32..].copy_from_slice(&s);
        forged[63] |= sign_bit;
        assert!(!verify(&p, &m(b"cq"), &forged));
    }

    #[test]
    fn public_key_at_or_above_p_is_refused() {
        let (k, p) = keys::generate();
        let sig = sign(&k, &m(b"de"));
        // Bit 255 set is the same field element to a lenient decoder.
        let mut high = p;
        high[31] |= 0x80;
        assert!(!verify(&high, &m(b"de"), &sig));
        let mut at_p = [0xffu8; 32];
        at_p[0] = 0xed;
        at_p[31] = 0x7f;
        assert!(!verify(&at_p, &m(b"de"), &sig));
        let mut above = at_p;
        above[0] = 0xee;
        assert!(!verify(&above, &m(b"de"), &sig));
    }

    #[test]
    fn small_order_points_are_refused() {
        let (k, p) = keys::generate();
        let sig = sign(&k, &m(b"qrz"));
        let mut one = [0u8; 32];
        one[0] = 1;
        assert!(!verify(&[0u8; 32], &m(b"qrz"), &sig));
        assert!(!verify(&one, &m(b"qrz"), &sig));
        let mut identity_r = sig;
        identity_r[..32].copy_from_slice(&one);
        assert!(!verify(&p, &m(b"qrz"), &identity_r));
    }

    #[test]
    fn check_says_which() {
        let (k, p) = keys::generate();
        let (_, other) = keys::generate();
        let sig = sign(&k, &m(b"hi"));
        assert_eq!(check(None, &m(b"hi"), &sig), SignatureCheck::NoKey);
        assert_eq!(check(Some(&p), &m(b"hi"), &sig), SignatureCheck::Verified { fingerprint: keys::fingerprint(&p) });
        assert_eq!(check(Some(&other), &m(b"hi"), &sig), SignatureCheck::Mismatch);
        assert_eq!(SignatureCheck::NoKey.as_str(), "noKey");
        assert_eq!(SignatureCheck::Mismatch.as_str(), "mismatch");
        assert_eq!(check(Some(&p), &m(b"hi"), &sig).as_str(), "verified");
    }
}
