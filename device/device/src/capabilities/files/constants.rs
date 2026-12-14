//! The capability's shared numeric limits.
//!
//! Extracted from `files.rs`; the parent re-exports [`MAX_LIST_ENTRIES`], so `list` and the
//! tests keep the same path.

/// The most entries [`list`](super::list) returns; a larger directory is
/// [`FilesError::TooManyEntries`](super::FilesError::TooManyEntries).
pub const MAX_LIST_ENTRIES: usize = 1000;
