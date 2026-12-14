//! The artifact directory names, the hard bounds every path is checked
//! against, and the two small helpers that spell a digest and a job id.
//!
//! Split from `artifacts.rs` by cluster.

/// The directory, inside a job, that owns the immutable artifact copies.
pub const ARTIFACTS_DIRECTORY: &str = "artifacts";
/// The manifest file written after all copies are durable.
pub const MANIFEST_FILE: &str = "manifest.json";

/// Hard cap on matched artifacts. Crossing it refuses the whole collection.
pub(super) const MAX_MATCHES: usize = 1000;
/// Bounds for the read_dir walker. Both refuse rather than truncate.
pub(super) const MAX_DEPTH: usize = 64;
pub(super) const MAX_VISITED: usize = 100_000;
pub(super) const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub(super) const MAX_RELATIVE_BYTES: usize = 512;
/// Hard bound on a manifest read-back, independent of the per-file cap.
pub(super) const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;

pub(super) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}

pub(super) fn valid_job_id(job_id: &str) -> bool {
    job_id.len() == 33
        && job_id.starts_with('j')
        && job_id[1..]
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
