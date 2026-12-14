use super::*;

use std::fs;
use std::path::PathBuf;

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
