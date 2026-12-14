//! Signing and verifying a receipt: the hex spelling of a signature, the envelope it travels
//! in, and the one verification order.
//!
//! Split from `receipt.rs` (third cut). `super::*` brings the parent imports and the facts.

use super::*;

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Hex-encode bytes with lowercase digits only. This is the wire spelling of a signature.
fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        // The plan accepts either case on input; signatures we generate are always lowercase.
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Decode exactly 128 hex characters into 64 signature bytes. Length, alphabet and case are all
/// checked; a failure is reported as `BadSignature` without echoing the offending input.
fn decode_signature(text: &str) -> Option<[u8; 64]> {
    if text.len() != 128 {
        return None;
    }
    let (pairs, _remainder) = text.as_bytes().as_chunks::<2>();
    let mut out = [0u8; 64];
    for (slot, pair) in out.iter_mut().zip(pairs.iter()) {
        *slot = (hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?;
    }
    Some(out)
}

/// Sign the canonical bytes of `facts` with the device's Ed25519 seed. There is no clock, I/O or
/// randomness here: the same facts and key always produce the same envelope. Facts must be valid;
/// the caller (the device runtime) validates them before issuing a receipt.
pub fn sign(facts: &ReceiptFacts, key: &SigningKey) -> ReceiptEnvelope {
    let message = canonical_message(facts).expect("receipt facts must be valid before signing");
    let signature: Signature = key.sign(message.as_bytes());
    ReceiptEnvelope {
        v: VERSION,
        facts: facts.clone(),
        signature: hex_encode(&signature.to_bytes()),
    }
}

/// Verify an envelope offline and return an honest verdict. Checks run in a fixed order so the
/// result is deterministic: version, full-output claim, canonical facts, signature decoding, then
/// strict signature verification. No value from the envelope reaches a refusal message.
pub fn verify(
    envelope: &ReceiptEnvelope,
    key: &VerifyingKey,
) -> Result<ReceiptVerdict, ReceiptError> {
    if envelope.v != VERSION {
        return Err(ReceiptError::UnsupportedVersion);
    }

    // A digest alongside a `none` scope claims integrity over output that was never captured.
    // Refuse with the dedicated typed error before canonical validation can flatten it to BadValue.
    if matches!(envelope.facts.output_scope, OutputScope::None)
        && envelope.facts.output_sha256.is_some()
    {
        return Err(ReceiptError::UnknownOutputScope);
    }

    // Rebuild the exact bytes that were signed; malformed facts are refused by canonical_message.
    let message = canonical_message(&envelope.facts)?;

    let signature_bytes =
        decode_signature(&envelope.signature).ok_or(ReceiptError::BadSignature)?;
    let signature = Signature::from_bytes(&signature_bytes);

    // Strict verification rejects a non-canonical S component and weak/small-order keys, then
    // checks the signature over exactly the canonical message bytes.
    key.verify_strict(message.as_bytes(), &signature)
        .map_err(|_| ReceiptError::BadSignature)?;

    Ok(ReceiptVerdict {
        state: derive_state(envelope.facts.exit_code, envelope.facts.timed_out),
        signature_valid: true,
        // A preview scope permits a digest but does not assert one: `output_sha256 = none` is a
        // valid, signable fact set. Claim preview integrity only when a digest is actually present,
        // so no digest can never render a sentence saying something was digested.
        output_integrity: match (
            envelope.facts.output_scope,
            envelope.facts.output_sha256.is_some(),
        ) {
            (OutputScope::ScrubbedPreviewV1, true) => OutputIntegrity::PreviewOnly,
            _ => OutputIntegrity::None,
        },
    })
}
