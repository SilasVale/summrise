//! Hex and hashing helpers: the wire's one hex spelling and the assertion hash.
//!
//! Split from `principal.rs` (fourth cut). `super::*` brings the parent imports.

use super::*;

/// Lowercase hex, the one spelling this wire writes.
pub(crate) fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

pub(crate) fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return None;
    }
    let mut out = [0u8; N];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

/// The bytes the holder hashes to bind its proof to one assertion: the canonical claims, a newline
/// and the root's signature hex, as the design's §3 defines them.
pub(crate) fn assertion_hash(assertion: &PrincipalAssertion, signature_hex: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(assertion.canonical_message().as_bytes());
    hasher.update(b"\n");
    hasher.update(signature_hex.as_bytes());
    encode_hex(&hasher.finalize())
}
