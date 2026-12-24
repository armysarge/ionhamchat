//! What a signed message signs (signed messages, design 12 Dec 2026). Each
//! starts with its own length-prefixed label, so a signature made for a link
//! can never be taken for a broadcast's, or the other way round.

use crate::ObjectId;

pub const LINK_LABEL: &[u8] = b"MercuryChat link v1";
pub const BROADCAST_LABEL: &[u8] = b"MercuryChat broadcast v1";

pub(crate) fn push_short(v: &mut Vec<u8>, bytes: &[u8]) {
    // Labels and callsigns are short; anything longer is cut at 255 so the
    // layout stays well formed (a callsign that long is refused earlier).
    let bytes = &bytes[..bytes.len().min(255)];
    v.push(bytes.len() as u8);
    v.extend_from_slice(bytes);
}

/// What a station signs at a link's start (frame 0x15): both HELLO nonces,
/// each side's own first, and both callsigns as they name key files
/// (trimmed, uppercase, with the SSID).
pub fn link_message(peer_nonce: &ObjectId, own_nonce: &ObjectId, own_call: &str, peer_call: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(1 + LINK_LABEL.len() + 32 + 2 + own_call.len() + peer_call.len());
    push_short(&mut v, LINK_LABEL);
    v.extend_from_slice(&peer_nonce.0);
    v.extend_from_slice(&own_nonce.0);
    push_short(&mut v, own_call.trim().to_ascii_uppercase().as_bytes());
    push_short(&mut v, peer_call.trim().to_ascii_uppercase().as_bytes());
    v
}

/// What a signed broadcast signs: the callsign and the text exactly as sent.
pub fn broadcast_message(call: &str, text: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(1 + BROADCAST_LABEL.len() + 1 + call.len() + text.len());
    push_short(&mut v, BROADCAST_LABEL);
    push_short(&mut v, call.as_bytes());
    v.extend_from_slice(text.as_bytes());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_message_layout() {
        let m = link_message(&ObjectId([1; 16]), &ObjectId([2; 16]), "zs6abc", "ZS6PEER-7");
        let mut want = vec![19u8];
        want.extend(b"MercuryChat link v1");
        want.extend([1u8; 16]);
        want.extend([2u8; 16]);
        want.push(6);
        want.extend(b"ZS6ABC");
        want.push(9);
        want.extend(b"ZS6PEER-7");
        assert_eq!(m, want);
    }

    #[test]
    fn link_message_trims_and_uppercases_callsigns() {
        let a = link_message(&ObjectId([1; 16]), &ObjectId([2; 16]), " zs6abc ", "zs6peer-7");
        let b = link_message(&ObjectId([1; 16]), &ObjectId([2; 16]), "ZS6ABC", "ZS6PEER-7");
        assert_eq!(a, b);
    }

    #[test]
    fn broadcast_message_layout() {
        let m = broadcast_message("ZS6ABC", "QRV 40m é");
        let mut want = vec![24u8];
        want.extend(b"MercuryChat broadcast v1");
        want.push(6);
        want.extend(b"ZS6ABC");
        want.extend("QRV 40m é".as_bytes());
        assert_eq!(m, want);
    }

    #[test]
    fn labels_differ_so_signatures_cannot_cross() {
        let link = link_message(&ObjectId([0; 16]), &ObjectId([0; 16]), "ZS6ABC", "ZS6PEER");
        let bcast = broadcast_message("ZS6ABC", "x");
        assert_ne!(LINK_LABEL, BROADCAST_LABEL);
        assert!(!link.starts_with(&bcast) && !bcast.starts_with(&link));
        assert_ne!(link[0], bcast[0], "the label lengths differ");
    }
}
