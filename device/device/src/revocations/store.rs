//! The pin's file half: the stored wrapper, its verification and its atomic read/write.
//!
//! The file is the pin: it is re-verified on every load, and a corrupt or unverifiable file is a
//! typed refusal, never an empty set.

use std::fs;
use std::path::Path;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use summrise_mesh::keys::hex_decode;
use summrise_protocol::revocations::PeerRevocationsV1;

use super::{StoreError, STORE_VERSION};

/// The wrapper a pinned snapshot is stored in.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct StoredSnapshot {
    pub(super) v: u8,
    pub(super) received_at_ms: u64,
    pub(super) revocations: PeerRevocationsV1,
}

/// Verify the signature first, then the workspace: nothing in the body is believed before the
/// bytes are the pinned key's.
pub(super) fn verify(
    snapshot: &PeerRevocationsV1,
    key: &VerifyingKey,
    workspace: &str,
) -> Result<(), StoreError> {
    let raw = hex_decode(&snapshot.signature).map_err(|_| StoreError::BadSignature)?;
    let raw: [u8; 64] = raw.try_into().map_err(|_| StoreError::BadSignature)?;
    key.verify_strict(
        snapshot.canonical_message().as_bytes(),
        &Signature::from_bytes(&raw),
    )
    .map_err(|_| StoreError::BadSignature)?;
    if snapshot.workspace != workspace {
        return Err(StoreError::WorkspaceMismatch);
    }
    Ok(())
}

/// Read the wrapper, refusing an unknown version or a body that is not a valid v1 whole.
pub(super) fn read_stored(path: &Path) -> Result<Option<StoredSnapshot>, StoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StoreError::Io),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| StoreError::MalformedFile)?;
    let object = value.as_object().ok_or(StoreError::MalformedFile)?;
    if object.get("v").and_then(serde_json::Value::as_u64) != Some(u64::from(STORE_VERSION)) {
        return Err(StoreError::MalformedFile);
    }
    let received_at_ms = object
        .get("received_at_ms")
        .and_then(serde_json::Value::as_u64)
        .ok_or(StoreError::MalformedFile)?;
    let revocations = object
        .get("revocations")
        .ok_or(StoreError::MalformedFile)
        .and_then(|body| PeerRevocationsV1::from_value(body).map_err(StoreError::Wire))?;
    Ok(Some(StoredSnapshot {
        v: STORE_VERSION,
        received_at_ms,
        revocations,
    }))
}

/// Write the wrapper atomically: a sibling temporary file, then one rename over the target.
///
/// The file is owner-only (0600 on Unix): it names peers, which is not a secret, but it is the
/// device's control state and the same rule the identity file follows.
pub(super) fn write_stored(path: &Path, stored: &StoredSnapshot) -> Result<(), StoreError> {
    let text = serde_json::to_vec(stored).map_err(|_| StoreError::Io)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| StoreError::Io)?;
    }
    let temporary = path.with_extension("json.tmp");
    let result = (|| -> std::io::Result<()> {
        fs::write(&temporary, &text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(StoreError::Io);
    }
    Ok(())
}
