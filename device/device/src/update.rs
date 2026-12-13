//! The update stager: verify a release, and only then put it on disk (design §4.4).
//!
//! The order below is the security property, not an implementation detail:
//!
//! 1. the version is a plain `major.minor.patch`, so it cannot name a path outside the install;
//! 2. the channel is one of the two release channels;
//! 3. the manifest's ed25519 signature verifies over `"{version}\n{channel}\n{sha256}"`;
//! 4. the artifact's sha256 is the one the manifest names;
//! 5. the version is not below the manifest's `minVersion`.
//!
//! Only after all five pass does [`stage`] write the artifact and its sidecar. A refused update
//! leaves the filesystem as it was: no artifact, no sidecar, no directory.
//!
//! **The layout decides the destination (2026-11-05 design).** [`stage`] takes the install root, not
//! two output paths, and reads the one difference between the two layouts: `<install>/current.txt`.
//!
//! - Without it, the pre-versioned pair is written: `<install>/summrise-device.new.exe` and
//!   `<install>/summrise-device.new.json`. [`request_swap`] then writes the request the supervisor
//!   polls, and [`await_swap_result`] reads the answer.
//! - With it, the verified pair goes into `<install>/versions/<version>/` — never over an existing
//!   version directory with different bytes — and [`hand_off`] runs the launcher's
//!   `--install-version` (or `--apply` when the service must restart). The two modes spell the one
//!   staged file differently: `--install-version` is handed the version directory and reads
//!   `summrise-device.exe` inside it, `--apply` is handed that file. A version directory is built
//!   under a temporary name and renamed into place, so a refused download leaves no half-version.
//!
//! The app binary, the baseline and the launcher's other files are unreachable from here by
//! construction. The launcher re-verifies the sidecar before it installs, so signing the channel into
//! the message means a canary artifact cannot be replayed as a stable one.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use summrise_core::manifest::Manifest;

mod browser_pack;

// Every sibling-module item that was `pub` here stays reachable at its old
// `update::` path; in this binary crate several have no caller outside the
// submodule yet, so the re-export itself is not flagged unused.
#[allow(unused_imports)]
pub use browser_pack::{
    browser_current, browser_pack_matches, ensure_browser_pack, ensure_browser_pack_audited,
    record_browser_pack_delivery, BrowserPackError, BrowserPackPin, BrowserPackState,
    BROWSER_CURRENT, BROWSER_DIR, BROWSER_PACK_EVENT, BROWSER_PACK_EXE, BROWSER_PACK_EXE_BYTES,
    BROWSER_PACK_EXE_SHA256, BROWSER_PACK_ROOT, BROWSER_PACK_URL, BROWSER_PACK_VERSION,
    BROWSER_PACK_ZIP_BYTES, BROWSER_PACK_ZIP_SHA256, PACK_OLD_PREFIX, PACK_STAGE_PREFIX,
};

mod staging;

#[allow(unused_imports)]
pub use staging::{
    launcher_exe, layout, parse_pubkey, release_pubkey, stage, staged_exe_path,
    staged_sidecar_path, version_dir, version_exe, version_sidecar_path, versions_dir, KeyError,
    Layout, Sidecar, StageError, Staged, StagedRelease, APP_EXE, CHANNELS, CURRENT_POINTER,
    LAUNCHER_EXE, PLACEHOLDER_RELEASE_PUBKEY_HEX, RELEASE_PUBKEY_HEX, STAGED_EXE, STAGED_SIDECAR,
    VERSIONS_DIR, VERSION_SIDECAR,
};

mod swap;

#[allow(unused_imports)]
pub use swap::{
    await_swap_result, hand_off, hand_off_with, request_swap, swap_request_path, swap_result_path,
    Handoff, HandoffOptions, Launcher, LauncherCall, LauncherMode, LauncherProcess, ReasonKind,
    SwapOutcome, SwapResult, SWAP_REQUEST, SWAP_RESULT,
};

/// Millisecond Unix time, saturating at the epoch for a clock before it.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// Verify the manifest's signature over exactly `"{version}\n{channel}\n{sha256}"`.
fn verify_manifest_signature(manifest: &Manifest, pubkey: &VerifyingKey) -> Result<(), StageError> {
    let bytes = hex_decode(&manifest.signature)
        .filter(|bytes| bytes.len() == 64)
        .ok_or(StageError::Signature)?;
    let signature = Signature::from_slice(&bytes).map_err(|_| StageError::Signature)?;
    let message = format!(
        "{}\n{}\n{}",
        manifest.version, manifest.channel, manifest.sha256
    );
    pubkey
        .verify_strict(message.as_bytes(), &signature)
        .map_err(|_| StageError::Signature)
}

/// Write `bytes` to `path` through a random sibling, fsynced and renamed.
///
/// The rename is the commit point. A write that fails before it leaves the old file in place and
/// removes the temporary one; a write that fails after it has already produced the new file. The
/// temporary is created with `create_new` under an unpredictable name (NEW-8), so a planted
/// `<name>.tmp` link cannot receive the bytes.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let (temporary, mut file) = crate::fsutil::create_new_sibling(path)?;
    let result = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// Lower-hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

/// Decode a hex string; `None` for an odd length, non-ASCII or a non-hex character.
fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.is_ascii() {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    for pair in text.as_bytes().as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        bytes.push((high * 16 + low) as u8);
    }
    Some(bytes)
}

/// Lower-hex encoding, used for digests and signatures in the sidecar.
fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Test fixtures for a release: one fixed signing key and the manifests it signs.
///
/// `--stage`'s tests need the same fixtures as the stager's, and a second hand-rolled signer would
/// be a second spelling of the signed message — exactly the thing this module exists to keep single.
#[cfg(test)]
pub(crate) mod fixtures {
    use super::{hex_encode, sha256_hex, Manifest};
    use ed25519_dalek::{Signer, SigningKey};

    /// A fixed seed stands in for the release signing key.
    pub(crate) const TEST_SEED: [u8; 32] = [7u8; 32];

    /// The test signing key.
    pub(crate) fn signing_key() -> SigningKey {
        SigningKey::from_bytes(&TEST_SEED)
    }

    /// A manifest signed over exactly the message the stager verifies.
    pub(crate) fn manifest_for(
        version: &str,
        channel: &str,
        bytes: &[u8],
        key: &SigningKey,
        min_version: &str,
    ) -> Manifest {
        let sha256 = sha256_hex(bytes);
        let message = format!("{version}\n{channel}\n{sha256}");
        let signature = key.sign(message.as_bytes());
        Manifest {
            version: version.to_owned(),
            channel: channel.to_owned(),
            sha256,
            signature: hex_encode(&signature.to_bytes()),
            min_version: min_version.to_owned(),
        }
    }
}
