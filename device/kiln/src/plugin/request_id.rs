//! The idempotency key for one call: the caller's own, or a stable derived one.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Preserves a caller-supplied idempotency key; otherwise derives a stable,
/// collision-resistant one from the call token and the requested arguments.
pub(super) fn request_id(args: &Map<String, Value>, call_token: &str) -> String {
    if let Some(id) = args.get("request_id").and_then(Value::as_str) {
        return id.to_owned();
    }
    let mut hasher = Sha256::new();
    hasher.update(call_token.as_bytes());
    hasher.update(b"\0");
    hasher.update(serde_json::to_vec(args).unwrap_or_default());
    hasher.update(b"\0");
    hasher.update(NEXT_ID.fetch_add(1, Ordering::Relaxed).to_be_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("kiln-{}", &hex[..24])
}
