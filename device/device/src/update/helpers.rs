//! The helpers the update module shares: time, atomic writes, and the hex/digest pair.
//!
//! They live here because no single cluster owns them: the stager, the swap protocol and the
//! browser pack all write atomically or hash, and the inline tests use the hex pair directly.
//! `pub(crate)` is the previous effective scope - they were private to `update`, which is visible
//! to this whole module tree and its tests.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

/// Millisecond Unix time, saturating at the epoch for a clock before it.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

/// Write `bytes` to `path` through a random sibling, fsynced and renamed.
///
/// The rename is the commit point. A write that fails before it leaves the old file in place and
/// removes the temporary one; a write that fails after it has already produced the new file. The
/// temporary is created with `create_new` under an unpredictable name (NEW-8), so a planted
/// `<name>.tmp` link cannot receive the bytes.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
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
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_encode(&hasher.finalize())
}

/// Lower-hex encoding, used for digests and signatures in the sidecar.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    use std::fmt::Write as _;

    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}
