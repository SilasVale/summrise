//! Immutable artifact collection and SHA-256 manifests.
//!
//! After a build script exits successfully, Kiln copies every configured
//! artifact into a job-owned directory before the job may be recorded as
//! succeeded. Copies are regular files with owner-only permissions; the
//! manifest is written atomically and synced to disk before it is visible.
//! Only relative paths leave this module — no host path ever reaches an
//! error message or a manifest.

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
mod tests;
