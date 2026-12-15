//! The persisted workspace pin file: its signed wrapper, verification and atomic write.
//!
//! The file is the persisted floor: a restart reads it back so a learned epoch and its
//! confirmation are not lost, and every load re-verifies it under the device identity. A corrupt
//! or unverifiable file is a typed refusal, never a defaulted pin and never an empty one; a
//! missing file is an absent pin, which is not an error. The wrapper carries the version, the
//! pin's fields and a signature over the canonical message below, so the epoch and the
//! confirmation instant cannot be edited without the identity key.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, VerifyingKey};
use serde::Serialize;
use summrise_mesh::keys::{hex_decode, hex_encode};
use summrise_mesh::Identity;

use super::{PersistedPin, WorkspacePin};

/// The file the persisted pin lives in, under the device's data directory.
pub(crate) const WORKSPACE_PIN_FILE: &str = "workspace-pin.json";

/// The wrapper's own version. An unknown one is refused whole, like every other versioned shape.
pub(crate) const PIN_VERSION: u8 = 1;

/// The domain separator the signature binds a pin file to this document shape.
const SIGNATURE_DOMAIN: &str = "summrise-workspace-pin-v1";

/// Why a persisted pin could not be read, verified or written.
///
/// Every variant is fieldless: no workspace, epoch or path reaches a health answer or a log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PinFileError {
    /// The wrapper is not a v1 pin document: unknown version, missing member, wrong shape.
    Malformed,
    /// The document is well-formed, but its signature does not verify under this identity.
    BadSignature,
    /// The file or its temporary sibling could not be read, created or renamed.
    Io,
}

impl PinFileError {
    /// The closed name stderr and `/api/health` use; it names no workspace, epoch or path.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Malformed => "pin_malformed",
            Self::BadSignature => "pin_bad_signature",
            Self::Io => "pin_io",
        }
    }
}

impl fmt::Display for PinFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The recovery path is part of the message: an operator who meets a refused pin file at
        // boot must know how to move past it without deleting a floor silently. It names no
        // workspace, epoch or path.
        match self {
            Self::Malformed => write!(
                f,
                "the workspace pin file ({WORKSPACE_PIN_FILE}) is malformed; check it, move it \
                 aside if it cannot be recovered, set SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH to the \
                 learned epoch, and restart"
            ),
            Self::BadSignature => write!(
                f,
                "the workspace pin file ({WORKSPACE_PIN_FILE}) does not verify under this \
                 device's identity; check it, move it aside if it cannot be recovered, set \
                 SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH to the learned epoch, and restart"
            ),
            Self::Io => write!(
                f,
                "the workspace pin file ({WORKSPACE_PIN_FILE}) could not be read or written; \
                 free the storage and set SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH to the learned epoch \
                 before restarting"
            ),
        }
    }
}

impl std::error::Error for PinFileError {}

/// The wrapper a pin is stored in.
#[derive(Serialize)]
struct StoredPin<'a> {
    v: u8,
    workspace: &'a str,
    grant_epoch: u64,
    confirmed_at_ms: Option<u64>,
    updated_at_ms: u64,
    signature: String,
}

/// The file the pin is read from and written to, under the device's data directory.
fn pin_path(data: &Path) -> PathBuf {
    data.join(WORKSPACE_PIN_FILE)
}

/// The sibling temporary file the atomic write fills before one rename over the target.
fn temporary_path(path: &Path) -> PathBuf {
    path.with_extension("json.tmp")
}

/// The message the identity signs: a fixed domain, the pin's fields, and `-` for no confirmation.
fn canonical_message(
    workspace: &str,
    grant_epoch: u64,
    confirmed_at_ms: Option<u64>,
    updated_at_ms: u64,
) -> String {
    let confirmed = confirmed_at_ms
        .map(|ms| ms.to_string())
        .unwrap_or_else(|| "-".to_owned());
    format!("{SIGNATURE_DOMAIN}\n{workspace}\n{grant_epoch}\n{confirmed}\n{updated_at_ms}")
}

/// Whether `text` is exactly `len` lowercase hex digits.
fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Read and verify the persisted pin, or `None` when no file exists.
///
/// A missing file is an absent pin (`Ok(None)`), distinct from every refusal. The wrapper is
/// believed only after its version is known, its members are well-formed and its signature
/// verifies under `identity`; no field is trusted before that. No clock is read and no expiry is
/// judged here: the pin is a monotonic floor, not a timed credential.
pub(crate) fn load(
    data: &Path,
    identity: &VerifyingKey,
) -> Result<Option<PersistedPin>, PinFileError> {
    let path = pin_path(data);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(PinFileError::Io),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| PinFileError::Malformed)?;
    let object = value.as_object().ok_or(PinFileError::Malformed)?;
    if object.get("v").and_then(serde_json::Value::as_u64) != Some(u64::from(PIN_VERSION)) {
        return Err(PinFileError::Malformed);
    }
    let workspace = object
        .get("workspace")
        .and_then(serde_json::Value::as_str)
        .ok_or(PinFileError::Malformed)?;
    if !is_lower_hex(workspace, 32) {
        return Err(PinFileError::Malformed);
    }
    let grant_epoch = object
        .get("grant_epoch")
        .and_then(serde_json::Value::as_u64)
        .ok_or(PinFileError::Malformed)?;
    let confirmed_at_ms = match object.get("confirmed_at_ms") {
        None => return Err(PinFileError::Malformed),
        Some(value) if value.is_null() => None,
        Some(value) => Some(value.as_u64().ok_or(PinFileError::Malformed)?),
    };
    let updated_at_ms = object
        .get("updated_at_ms")
        .and_then(serde_json::Value::as_u64)
        .ok_or(PinFileError::Malformed)?;
    let signature = object
        .get("signature")
        .and_then(serde_json::Value::as_str)
        .ok_or(PinFileError::Malformed)?;
    if !is_lower_hex(signature, 128) {
        return Err(PinFileError::Malformed);
    }
    let raw = hex_decode(signature).map_err(|_| PinFileError::Malformed)?;
    let raw: [u8; 64] = raw.try_into().map_err(|_| PinFileError::Malformed)?;
    let message = canonical_message(workspace, grant_epoch, confirmed_at_ms, updated_at_ms);
    identity
        .verify_strict(message.as_bytes(), &Signature::from_bytes(&raw))
        .map_err(|_| PinFileError::BadSignature)?;
    Ok(Some(PersistedPin {
        workspace: workspace.to_owned(),
        grant_epoch,
        confirmed_at_ms,
        updated_at_ms,
    }))
}

/// Write the pin atomically: a sibling temporary file with one rename over the target.
///
/// The signature is made over this pin's canonical message, so a later edit of the epoch or the
/// confirmation instant refuses the file. The temporary file is owner-only on Unix (0600, like the
/// identity and revocations files; Windows inherits the data directory's ACL) and is removed on a
/// failed write, leaving the previous file in place.
pub(crate) fn store(
    data: &Path,
    identity: &Identity,
    pin: &PersistedPin,
) -> Result<(), PinFileError> {
    let path = pin_path(data);
    let message = canonical_message(
        &pin.workspace,
        pin.grant_epoch,
        pin.confirmed_at_ms,
        pin.updated_at_ms,
    );
    let stored = StoredPin {
        v: PIN_VERSION,
        workspace: &pin.workspace,
        grant_epoch: pin.grant_epoch,
        confirmed_at_ms: pin.confirmed_at_ms,
        updated_at_ms: pin.updated_at_ms,
        signature: hex_encode(&identity.sign(message.as_bytes())),
    };
    let bytes = serde_json::to_vec(&stored).map_err(|_| PinFileError::Io)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| PinFileError::Io)?;
    }
    let temporary = temporary_path(&path);
    let result = (|| -> io::Result<()> {
        fs::write(&temporary, &bytes)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&temporary, &path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(PinFileError::Io);
    }
    Ok(())
}

/// The explicit pin store a boot or a test hands around: a data directory and an identity.
///
/// It is only the file pair, never process-wide state: [`PinStore::record`] performs the I/O and
/// returns the outcome; the process floor, the global pin and degraded health belong to the boot
/// and the production wrappers that call this store.
#[derive(Clone)]
pub(crate) struct PinStore {
    data: PathBuf,
    identity: Identity,
}

impl PinStore {
    /// A store over `data` whose files are signed by `identity`.
    pub(crate) fn new(data: &Path, identity: Identity) -> Self {
        Self {
            data: data.to_path_buf(),
            identity,
        }
    }

    /// Read the persisted pin this store signs for.
    pub(crate) fn load(&self) -> Result<Option<PersistedPin>, PinFileError> {
        load(&self.data, &self.identity.verifying_key())
    }

    /// The one write entry point: persist `pin`, stamped with the write instant.
    ///
    /// It is I/O only: no process global is read or moved here, so a failed write is returned to
    /// the caller and never swallowed into a health answer from inside this layer.
    pub(crate) fn record(&self, pin: &WorkspacePin, now_ms: u64) -> Result<(), PinFileError> {
        store(&self.data, &self.identity, &pin.to_persisted(now_ms))
    }
}
