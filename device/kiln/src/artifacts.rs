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
use std::path::{Component, Path};

mod collect;
#[allow(unused_imports)] // manifest.rs names the bounded read through the parent
use self::collect::read_bounded;
pub use self::collect::{collect_artifacts, collect_artifacts_into};

mod manifest;
use self::manifest::STORE_ROOT;
#[allow(unused_imports)]
pub use self::manifest::{
    artifacts_dir, read_manifest, set_store_root, verify_entry_bytes, ArtifactEntry, ArtifactError,
    ArtifactManifest,
};

/// The directory, inside a job, that owns the immutable artifact copies.
pub const ARTIFACTS_DIRECTORY: &str = "artifacts";
/// The manifest file written after all copies are durable.
pub const MANIFEST_FILE: &str = "manifest.json";

/// Hard cap on matched artifacts. Crossing it refuses the whole collection.
const MAX_MATCHES: usize = 1000;
/// Bounds for the read_dir walker. Both refuse rather than truncate.
const MAX_DEPTH: usize = 64;
const MAX_VISITED: usize = 100_000;
const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RELATIVE_BYTES: usize = 512;
/// Hard bound on a manifest read-back, independent of the per-file cap.
const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;

// ---------- path and glob handling ----------

/// Validates a configured glob and splits it into slash-separated segments.
fn parse_patterns(globs: &[String]) -> Result<Vec<Vec<String>>, ArtifactError> {
    if globs.len() > MAX_MATCHES {
        return Err(ArtifactError::TooMany);
    }
    let mut parsed = Vec::with_capacity(globs.len());
    for glob in globs {
        if glob.is_empty()
            || glob.len() > MAX_RELATIVE_BYTES
            || glob.chars().any(char::is_control)
            || glob.starts_with('/')
            || glob.starts_with('\\')
            || glob.as_bytes().get(1) == Some(&b':')
        {
            return Err(ArtifactError::PathEscape);
        }
        let path = Path::new(glob);
        for component in path.components() {
            match component {
                Component::Normal(_) | Component::CurDir => {}
                Component::ParentDir => return Err(ArtifactError::PathEscape),
                Component::RootDir | Component::Prefix(_) => return Err(ArtifactError::PathEscape),
            }
        }
        let split: Vec<String> = glob
            .split(['/', '\\'])
            .filter(|segment| !segment.is_empty() && *segment != ".")
            .map(str::to_owned)
            .collect();
        if split.is_empty() {
            return Err(ArtifactError::PathEscape);
        }
        parsed.push(split);
    }
    Ok(parsed)
}

/// Matches a relative path against any configured pattern.
fn matches_any(parts: &[String], patterns: &[Vec<String>]) -> bool {
    patterns
        .iter()
        .any(|pattern| match_segments(pattern, parts))
}

fn match_segments(pattern: &[String], path: &[String]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern[0] == "**" {
        // `**` matches zero or more whole segments.
        if match_segments(&pattern[1..], path) {
            return true;
        }
        return !path.is_empty() && match_segments(pattern, &path[1..]);
    }
    if path.is_empty() || !match_segment(&pattern[0], &path[0]) {
        return false;
    }
    match_segments(&pattern[1..], &path[1..])
}

fn match_segment(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    segment_match(&pattern, &name)
}

fn segment_match(pattern: &[char], name: &[char]) -> bool {
    if pattern.is_empty() {
        return name.is_empty();
    }
    match pattern[0] {
        '*' => {
            // Collapse consecutive stars so recursion stays bounded.
            let mut next = 1;
            while next < pattern.len() && pattern[next] == '*' {
                next += 1;
            }
            segment_match(&pattern[next..], name)
                || (!name.is_empty() && segment_match(pattern, &name[1..]))
        }
        '?' => !name.is_empty() && segment_match(&pattern[1..], &name[1..]),
        literal => {
            !name.is_empty() && literal == name[0] && segment_match(&pattern[1..], &name[1..])
        }
    }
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

fn valid_job_id(job_id: &str) -> bool {
    job_id.len() == 33
        && job_id.starts_with('j')
        && job_id[1..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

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
