//! Canonical encoding, digests, domain separation and Ed25519 signing helpers.
//!
//! Record ids and signatures are defined over a canonical JSON encoding (sorted object
//! keys, no whitespace, unsigned integer numbers only). A signature never changes a
//! record id: ids cover the unsigned body only, and signatures live beside it.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{err, FenceError, Result};

/// Record-id domain. A record id is `sha256(DOMAIN_RECORD || 0x00 || canonical unsigned)`.
pub const DOMAIN_RECORD: &str = "summrise-group-record-id-v1";
/// Group-id domain derived from the canonical genesis body (without `group_id`).
pub const DOMAIN_GROUP_ID: &str = "summrise-group-id-v1";
/// Admin-quorum (and genesis) fence signature domain.
pub const DOMAIN_FENCE: &str = "summrise-group-fence-v1";
/// Offline-anchor recovery signature domain.
pub const DOMAIN_RECOVERY: &str = "summrise-group-anchor-recovery-v1";
/// Admin acceptance signature domain (a newly promoted admin signs the fence body).
pub const DOMAIN_ADMIN_ACCEPT: &str = "summrise-group-admin-accept-v1";
/// Membership acceptance domain (a device newly added/re-admitted by recovery).
pub const DOMAIN_MEMBER_ACCEPT: &str = "summrise-group-member-accept-v1";
/// Invite-witness domain: a current admin attests that it verified the invite code
/// presented by a joining device, binding the invite, its code hash and that device.
pub const DOMAIN_INVITE_WITNESS: &str = "summrise-group-invite-witness-v1";
/// Operation author signature domain.
pub const DOMAIN_OP: &str = "summrise-group-op-v1";

/// Lowercase hex encoding.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).expect("nibble"));
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("nibble"));
    }
    out
}

fn decode_hex(text: &str, expected_bytes: usize) -> Option<Vec<u8>> {
    if text.len() != expected_bytes.saturating_mul(2) {
        return None;
    }
    let mut out = Vec::with_capacity(expected_bytes);
    let mut chars = text.bytes();
    while let (Some(high), Some(low)) = (chars.next(), chars.next()) {
        let high = hex_nibble(high)?;
        let low = hex_nibble(low)?;
        out.push((high << 4) | low);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// A canonical 64-hex id/key/hash: exactly 32 lowercase hex bytes.
pub fn is_id(text: &str) -> bool {
    decode_hex(text, 32).is_some()
}

/// A canonical 128-hex Ed25519 signature.
pub fn is_signature(text: &str) -> bool {
    decode_hex(text, 64).is_some()
}

/// SHA-256, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex(&Sha256::digest(bytes))
}

/// Decode a canonical 64-hex Ed25519 public key (device id or anchor key).
pub fn decode_key(text: &str) -> Option<VerifyingKey> {
    let bytes = decode_hex(text, 32)?;
    let bytes: [u8; 32] = bytes.try_into().ok()?;
    let key = VerifyingKey::from_bytes(&bytes).ok()?;
    // Reject small-order/weak public keys: they can make Ed25519 verification
    // non-binding, and a member, admin or anchor key must be a real signing key.
    if key.is_weak() {
        return None;
    }
    Some(key)
}

fn decode_signature(text: &str) -> Option<Signature> {
    let bytes = decode_hex(text, 64)?;
    Signature::from_slice(&bytes).ok()
}

/// Domain-separated signing input: `domain || 0x00 || payload`.
pub(crate) fn signing_input(domain: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(domain.len() + 1 + payload.len());
    out.extend_from_slice(domain.as_bytes());
    out.push(0);
    out.extend_from_slice(payload);
    out
}

/// Sign one domain-separated payload with an Ed25519 key; returns 128 lowercase hex.
pub fn sign_domain(key: &SigningKey, domain: &str, payload: &[u8]) -> String {
    let input = signing_input(domain, payload);
    encode_hex(&key.sign(&input).to_bytes())
}

/// Verify one domain-separated signature against a 64-hex public key.
pub fn verify_domain(signer: &str, signature: &str, domain: &str, payload: &[u8]) -> bool {
    let Some(key) = decode_key(signer) else {
        return false;
    };
    let Some(signature) = decode_signature(signature) else {
        return false;
    };
    key.verify_strict(&signing_input(domain, payload), &signature)
        .is_ok()
}

/// Deterministic canonical JSON: object keys sorted, no whitespace, integers only.
///
/// The state core never carries floating point or negative numbers; refusing them here
/// keeps hashes and signatures identical on every platform.
pub fn canonical_json(value: &Value) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    write_canonical(value, &mut out)?;
    Ok(out)
}

fn write_canonical(value: &Value, out: &mut Vec<u8>) -> Result<()> {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(number) => {
            let Some(unsigned) = number.as_u64() else {
                return err(
                    "non_canonical_number",
                    "only unsigned integer numbers are canonical",
                );
            };
            out.extend_from_slice(unsigned.to_string().as_bytes());
        }
        Value::String(text) => write_string(text, out)?,
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_canonical(item, out)?;
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push(b'{');
            for (index, key) in keys.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_string(key, out)?;
                out.push(b':');
                write_canonical(&map[key], out)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

fn write_string(text: &str, out: &mut Vec<u8>) -> Result<()> {
    let encoded = serde_json::to_string(text)
        .map_err(|error| FenceError::new("canonical_string", error.to_string()))?;
    out.extend_from_slice(encoded.as_bytes());
    Ok(())
}

/// Hash a canonical value under the record-id domain.
pub(crate) fn record_id_for(value: &Value) -> Result<String> {
    let bytes = canonical_json(value)?;
    let input = signing_input(DOMAIN_RECORD, &bytes);
    Ok(sha256_hex(&input))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_json_sorts_keys_and_refuses_floats() {
        let value = serde_json::json!({"b": [1, {"z": true, "a": null}], "a": "x"});
        let encoded = canonical_json(&value).expect("canonical");
        assert_eq!(
            String::from_utf8(encoded).expect("utf8"),
            r#"{"a":"x","b":[1,{"a":null,"z":true}]}"#
        );
        let float = serde_json::json!({"a": 1.5});
        assert!(canonical_json(&float).is_err());
        let negative = serde_json::json!({"a": -1});
        assert!(canonical_json(&negative).is_err());
    }

    #[test]
    fn not_float() {
        // A float that happens to be integral is still refused (`1.0` is a float).
        let value: Value = serde_json::from_str(r#"{"a":1.0}"#).expect("json");
        assert!(canonical_json(&value).is_err());
    }

    #[test]
    fn hex_ids_are_strict_lowercase() {
        assert!(is_id(&"ab".repeat(32)));
        assert!(!is_id(&"AB".repeat(32)));
        assert!(!is_id(&"ab".repeat(31)));
        assert!(is_signature(&"00".repeat(64)));
    }

    #[test]
    fn domain_signatures_verify_and_do_not_cross_domains() {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let signer = encode_hex(&key.verifying_key().to_bytes());
        let signature = sign_domain(&key, DOMAIN_OP, b"payload");
        assert!(verify_domain(&signer, &signature, DOMAIN_OP, b"payload"));
        assert!(!verify_domain(
            &signer,
            &signature,
            DOMAIN_FENCE,
            b"payload"
        ));
        assert!(!verify_domain(&signer, &signature, DOMAIN_OP, b"other"));
    }
}
