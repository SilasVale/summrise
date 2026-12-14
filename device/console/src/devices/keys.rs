//! The device key and token helpers: the Ed25519 verifying key, the canonical id check and the
//! validation of a stored row.

use ed25519_dalek::VerifyingKey;

use crate::hex;

use super::StoredDevice;

/// The verifying half of a device key, or `None` if the hex is not a valid Ed25519 point.
pub(crate) fn verifying_key(public_key: &str) -> Option<VerifyingKey> {
    let raw = hex::decode_32(public_key)?;
    VerifyingKey::from_bytes(&raw).ok()
}

pub(super) fn parse_public_key(public_key: &str) -> Option<[u8; 32]> {
    Some(verifying_key(public_key)?.to_bytes())
}

pub(super) fn hash_token(token: &[u8; 32]) -> String {
    crate::hash::sha256_hex(token)
}

pub(super) fn validate(stored: &StoredDevice) -> Result<(), String> {
    let key = parse_public_key(&stored.public_key)
        .ok_or_else(|| format!("device '{}' has an invalid public key", stored.id))?;
    if hex::decode_32(&stored.id) != Some(key) {
        return Err(format!("device '{}' is not its public key", stored.id));
    }
    if let Some(token_hash) = &stored.token_hash {
        if hex::decode_32(token_hash).is_none() {
            return Err(format!("device '{}' has an invalid token hash", stored.id));
        }
    }
    if let Some(owner) = &stored.owner {
        if owner.len() != 32 || !owner.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(format!("device '{}' has an invalid owner", stored.id));
        }
    }
    Ok(())
}
