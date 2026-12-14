//! Small shared helpers: the clock, the deterministic job id and the argument hash.

use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use super::{JOB_ID_DOMAIN, JOB_ID_HASH_BYTES, JOB_ID_PREFIX};

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// The deterministic, opaque job id for one request id.
pub(super) fn job_id_for(request_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(JOB_ID_DOMAIN);
    hasher.update(request_id.as_bytes());
    let digest = hasher.finalize();
    format!("{JOB_ID_PREFIX}{}", hex_lower(&digest[..JOB_ID_HASH_BYTES]))
}

pub(super) fn arguments_hash(arguments: &[String]) -> String {
    let encoded = serde_json::to_vec(arguments).expect("argument strings always serialize");
    let mut hasher = Sha256::new();
    hasher.update(encoded);
    hex_lower(&hasher.finalize())
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}
