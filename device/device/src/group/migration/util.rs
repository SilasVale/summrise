//! Small, dependency-free helpers shared by the migration modules: canonical hex, SHA-256,
//! domain-separated Ed25519 signing, owner-only key/output reads and writes, and safe moves.
//!
//! The state core's own `canonical_json` and record builders are used where a value has to be
//! byte-identical to what [`crate::group::fence`] verifies; the helpers here only cover what the
//! core deliberately does not export (seed files, output files, backup moves).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

use super::error::{err, fail, Result};

/// Domain for migrated-token bundles signed by the old 2.2.0 host identity.
pub const DOMAIN_MIGRATION_BUNDLE: &str = "summrise-hostless-migration-bundle-v1";
/// Domain the state core uses for admin-quorum and genesis fence signatures (design §6.2).
pub const DOMAIN_FENCE: &str = "summrise-group-fence-v1";
/// Domain the state core uses for an offline-anchor recovery signature.
pub const DOMAIN_RECOVERY: &str = "summrise-group-anchor-recovery-v1";
/// Domain a newly promoted admin uses to accept a fence.
pub const DOMAIN_ADMIN_ACCEPT: &str = "summrise-group-admin-accept-v1";
/// Domain a newly added/re-admitted member uses to accept a recovery fence.
pub const DOMAIN_MEMBER_ACCEPT: &str = "summrise-group-member-accept-v1";

/// Maximum length of a device name kept in the migration bundle.
pub const MAX_DEVICE_NAME_CHARS: usize = 128;

/// Lowercase hex.
pub fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        out.push(char::from_digit(u32::from(byte >> 4), 16).expect("nibble"));
        out.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("nibble"));
    }
    out
}

/// Decode exactly `N` bytes of lowercase hex; uppercase or any other character is refused.
pub fn decode_hex_exact<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N.saturating_mul(2) {
        return None;
    }
    let mut out = [0u8; N];
    for (index, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
        // `from_str_radix` accepts uppercase and `+`; the canonical form is lowercase only.
        let pair = text.get(index * 2..index * 2 + 2)?;
        if pair
            .bytes()
            .any(|b| !matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
    }
    Some(out)
}

/// Lowercase 64-hex (32 bytes): a device id, token id/hash, issuer or anchor key.
pub fn is_id(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Lowercase 128-hex (64 bytes): an Ed25519 signature.
pub fn is_signature(text: &str) -> bool {
    text.len() == 128
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Lowercase 32-hex (16 bytes): a 2.2.0 workspace id.
pub fn is_workspace_id(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// SHA-256, lowercase hex.
pub fn sha256_hex(bytes: &[u8]) -> String {
    encode_hex(&Sha256::digest(bytes))
}

/// Domain-separated signing input: `domain || 0x00 || payload`.
fn signing_input(domain: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(domain.len() + 1 + payload.len());
    out.extend_from_slice(domain.as_bytes());
    out.push(0);
    out.extend_from_slice(payload);
    out
}

/// Sign one domain-separated payload with an Ed25519 key; returns 128 lowercase hex.
pub fn sign_domain(key: &SigningKey, domain: &str, payload: &[u8]) -> String {
    encode_hex(&key.sign(&signing_input(domain, payload)).to_bytes())
}

/// Verify one domain-separated signature against a 64-hex public key.
pub fn verify_domain(signer: &str, signature: &str, domain: &str, payload: &[u8]) -> bool {
    let Some(key) = parse_pubkey(signer) else {
        return false;
    };
    let Some(signature) = decode_hex_exact::<64>(signature) else {
        return false;
    };
    key.verify(
        &signing_input(domain, payload),
        &Signature::from_bytes(&signature),
    )
    .is_ok()
}

/// Parse a 64-lower-hex Ed25519 public key.
pub fn parse_pubkey(text: &str) -> Option<VerifyingKey> {
    let bytes = decode_hex_exact::<32>(text)?;
    let key = VerifyingKey::from_bytes(&bytes).ok()?;
    // Reject weak/small-order points: a zero or small-order anchor/device key makes signatures
    // forgeable and must never be accepted as an identity or recovery anchor.
    if key.is_weak() {
        return None;
    }
    Some(key)
}

/// The 64-hex device id (public key) of a signing key.
pub fn key_id(key: &SigningKey) -> String {
    encode_hex(&key.verifying_key().to_bytes())
}

/// Read an owner-only 32-byte Ed25519 seed file (the 2.2.0 `identity.key` shape: one seed in hex).
///
/// The mode is checked before the bytes are read, matching the device's own identity rule: a
/// private key any local account can read is refused rather than used. Windows has no Unix mode;
/// the operator's offline medium / protected data directory is the boundary there.
pub fn read_seed_key(path: &Path) -> Result<SigningKey> {
    let metadata = fs::metadata(path).map_err(|error| {
        fail(
            "key_unreadable",
            format!("cannot read the key {}: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return err(
            "key_unreadable",
            format!("the key {} is not a regular file", path.display()),
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return err(
                "key_mode_insecure",
                format!(
                    "the key {} is mode {mode:04o}; a private key must be 0600 (owner-only)",
                    path.display()
                ),
            );
        }
    }
    let text = fs::read_to_string(path).map_err(|error| {
        fail(
            "key_unreadable",
            format!("cannot read the key {}: {error}", path.display()),
        )
    })?;
    let seed = decode_hex_exact::<32>(text.trim()).ok_or_else(|| {
        super::error::MigrationError::new(
            "key_malformed",
            format!(
                "the key {} must hold one 32-byte Ed25519 seed in lowercase hex (64 characters)",
                path.display()
            ),
        )
    })?;
    Ok(SigningKey::from_bytes(&seed))
}

/// The current wall clock in Unix milliseconds.
pub fn now_ms() -> u64 {
    crate::http::now_ms().max(0) as u64
}

/// Whether `path` is a regular file.
pub fn is_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// Read a JSON document, mapping I/O and syntax failures to stable codes.
pub fn read_json<T: DeserializeOwned>(path: &Path, code: &'static str, label: &str) -> Result<T> {
    let bytes = fs::read(path).map_err(|error| {
        fail(
            code,
            format!("cannot read the {label} {}: {error}", path.display()),
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|error| {
        fail(
            code,
            format!("the {label} {} is not valid JSON: {error}", path.display()),
        )
    })
}

/// Atomically write an owner-only file: parent directory created if absent, bytes land in a
/// brand-new private sibling and are renamed into place after `sync_all`.
pub fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent).map_err(|error| {
                fail(
                    "output_unwritable",
                    format!("cannot create {}: {error}", parent.display()),
                )
            })?;
        }
    }
    let (temporary, mut file) =
        crate::fsutil::create_new_sibling_private(path).map_err(|error| {
            fail(
                "output_unwritable",
                format!(
                    "cannot create the output beside {}: {error}",
                    path.display()
                ),
            )
        })?;
    if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(&temporary);
        return err(
            "output_unwritable",
            format!("cannot write {}: {error}", path.display()),
        );
    }
    drop(file);
    if let Err(error) = fs::rename(&temporary, path) {
        let _ = fs::remove_file(&temporary);
        return err(
            "output_unwritable",
            format!("cannot replace {}: {error}", path.display()),
        );
    }
    Ok(())
}

/// Serialize a value as pretty JSON plus a trailing newline.
pub fn pretty_json<T: serde::Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|error| fail("encode_failed", error.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Whether `candidate` is `root` or lies inside it, comparing canonicalized existing ancestors.
pub fn path_is_inside(candidate: &Path, root: &Path) -> bool {
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut probe = candidate.to_path_buf();
    // Canonicalize the deepest existing ancestor of the candidate, then re-attach the rest.
    let mut tail = Vec::new();
    loop {
        if let Ok(canonical) = fs::canonicalize(&probe) {
            let mut full = canonical;
            for piece in tail.iter().rev() {
                full.push(piece);
            }
            return full.starts_with(&canonical_root);
        }
        match (probe.file_name(), probe.parent()) {
            (Some(name), Some(parent)) => {
                tail.push(name.to_os_string());
                probe = parent.to_path_buf();
            }
            _ => return false,
        }
    }
}

/// Recursively copy `source` to `destination` (which must not exist), preserving file modes.
fn copy_tree(source: &Path, destination: &Path) -> std::io::Result<()> {
    let metadata = fs::metadata(source)?;
    if metadata.is_file() {
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, destination)?;
        return Ok(());
    }
    fs::create_dir_all(destination)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        copy_tree(&entry.path(), &destination.join(entry.file_name()))?;
    }
    Ok(())
}

/// Move a file or directory into `destination`, falling back to copy + remove when the rename
/// crosses filesystems. The source is removed only after the copy succeeds.
pub fn move_path(source: &Path, destination: &Path) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            fail(
                "retire_failed",
                format!(
                    "cannot create the backup directory {}: {error}",
                    parent.display()
                ),
            )
        })?;
    }
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(_) => {
            copy_tree(source, destination).map_err(|error| {
                fail(
                    "retire_failed",
                    format!(
                        "cannot move {} to {}: {error}",
                        source.display(),
                        destination.display()
                    ),
                )
            })?;
            if source.is_dir() {
                fs::remove_dir_all(source)
            } else {
                fs::remove_file(source)
            }
            .map_err(|error| {
                fail(
                    "retire_failed",
                    format!(
                        "copied {} to {}, but cannot remove the source: {error}",
                        source.display(),
                        destination.display()
                    ),
                )
            })
        }
    }
}

/// Recursively remove a path, ignoring absence.
pub fn remove_path(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => fs::remove_dir_all(path),
    }
}

/// Keep a device name only when it is printable, bounded and not empty after trimming.
pub fn device_name(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > MAX_DEVICE_NAME_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return None;
    }
    Some(trimmed.to_owned())
}

/// Fence-level tool name rule: 1..=128 non-whitespace, non-control characters, no `*` wildcard.
pub fn is_valid_tool_name(tool: &str) -> bool {
    !tool.is_empty()
        && tool.chars().count() <= 128
        && !tool.chars().any(|c| c.is_control() || c.is_whitespace())
        && !tool.contains('*')
}

/// Ensure `path` is absent (`Ok(())`), or create an empty owner-only directory. Refuse a
/// non-empty existing directory so a backup never mixes with unrelated content.
pub fn prepare_backup_dir(path: &Path, code: &'static str) -> Result<()> {
    match fs::metadata(path) {
        Ok(metadata) => {
            if !metadata.is_dir() {
                return err(
                    code,
                    format!("{} exists and is not a directory", path.display()),
                );
            }
            if fs::read_dir(path)
                .map_err(|error| fail(code, format!("cannot read {}: {error}", path.display())))?
                .next()
                .is_some()
            {
                return err(
                    code,
                    format!(
                        "{} is not empty; choose a fresh backup directory",
                        path.display()
                    ),
                );
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(path).map_err(|error| {
                fail(code, format!("cannot create {}: {error}", path.display()))
            })?;
        }
        Err(error) => return err(code, format!("cannot inspect {}: {error}", path.display())),
    }
    Ok(())
}

/// Format a Unix-millisecond timestamp as seconds for human-facing diagnostics.
pub fn millis(ms: u64) -> String {
    format!("{ms} ms")
}

/// Read `device.port` when a 2.2.0 data directory recorded one (preflight diagnostics).
pub fn recorded_device_port(data_dir: &Path) -> Option<u16> {
    let text = fs::read_to_string(data_dir.join("device.port")).ok()?;
    text.trim().parse::<u16>().ok()
}

/// Whether a path exists and is a directory.
pub fn is_dir(path: &Path) -> bool {
    path.is_dir()
}

/// Read a text file, trimming ASCII whitespace, treating absence as `None`.
pub fn read_optional_trimmed(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Render a hex-encoded file digest with its byte length for evidence.
pub fn digest_line(path: &Path) -> Option<(String, u64)> {
    let bytes = fs::read(path).ok()?;
    Some((sha256_hex(&bytes), bytes.len() as u64))
}

/// Open a file for appending a manifest line (used only by the retirement manifest).
pub fn append_json_line(path: &Path, value: &serde_json::Value) -> Result<()> {
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| fail("manifest_unwritable", error.to_string()))?;
    let mut line =
        serde_json::to_vec(value).map_err(|error| fail("encode_failed", error.to_string()))?;
    line.push(b'\n');
    file.write_all(&line)
        .map_err(|error| fail("manifest_unwritable", error.to_string()))
}

/// A private path under `data_dir`, for diagnostics only.
pub fn relative_to(data_dir: &Path, path: &Path) -> String {
    path.strip_prefix(data_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Build a `PathBuf` from a base and a slash-separated relative path (stable on both platforms).
pub fn under(base: &Path, relative: &str) -> PathBuf {
    let mut path = base.to_path_buf();
    for piece in relative.split('/') {
        path.push(piece);
    }
    path
}
