//! Immutable artifact collection and SHA-256 manifests.
//!
//! After a build script exits successfully, Kiln copies every configured
//! artifact into a job-owned directory before the job may be recorded as
//! succeeded. Copies are regular files with owner-only permissions; the
//! manifest is written atomically and synced to disk before it is visible.
//! Only relative paths leave this module — no host path ever reaches an
//! error message or a manifest.

#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::path::PathBuf;

mod base;
#[allow(unused_imports)] // the children name the bounds and helpers through the parent
use self::base::{
    hex_lower, valid_job_id, MAX_DEPTH, MAX_FILE_BYTES, MAX_MANIFEST_BYTES, MAX_MATCHES,
    MAX_RELATIVE_BYTES, MAX_VISITED,
};
pub use self::base::{ARTIFACTS_DIRECTORY, MANIFEST_FILE};

mod collect;
#[allow(unused_imports)] // manifest.rs names the bounded read through the parent
use self::collect::read_bounded;
pub use self::collect::{collect_artifacts, collect_artifacts_into};

mod pattern;
#[allow(unused_imports)] // collect.rs names these through the parent
use self::pattern::{matches_any, parse_patterns};

mod manifest;
use self::manifest::STORE_ROOT;
#[allow(unused_imports)]
pub use self::manifest::{
    artifacts_dir, read_manifest, set_store_root, verify_entry_bytes, ArtifactEntry, ArtifactError,
    ArtifactManifest,
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Portable owned-path fixture: no platform-specific filesystem imports,
    /// no process spawn, no Unix socket, no permission bits. It replaced the
    /// Unix-gated helper that made the Windows-target RED fail; the body was
    /// always platform-neutral.
    fn owned_artifact_root() -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "kiln-artifacts-unit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Read-back must refuse an entry whose copied bytes no longer match the
    /// manifest digest. Uses only an owned temp path: no process spawn, no
    /// Unix socket and no permission bits, so the same case compiles and runs
    /// on a Windows target. This is the portable counterpart of the Unix-only
    /// swap/symlink case in `tests/artifacts.rs`.
    #[test]
    fn verify_entry_bytes_refuses_a_digest_mismatch_on_an_owned_path() {
        let root = owned_artifact_root();
        let job_id = "j0123456789abcdef0123456789abcdef";
        let relative = "out/firmware.bin";
        let bytes = b"firmware-v1";

        let stored = artifacts_dir(&root, job_id).join(relative);
        fs::create_dir_all(stored.parent().unwrap()).unwrap();
        fs::write(&stored, bytes).unwrap();

        let manifest = ArtifactManifest {
            entries: vec![ArtifactEntry {
                relative_path: relative.to_owned(),
                len: bytes.len() as u64,
                sha256: "0".repeat(64),
            }],
        };
        assert_eq!(
            verify_entry_bytes(&root, job_id, &manifest),
            Err(ArtifactError::InvalidManifest)
        );
        let _ = fs::remove_dir_all(&root);
    }
}
