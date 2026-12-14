//! The memory capability's errors: why an operation was refused or failed.
//!
//! Split out of `capabilities::memory` as a pure move; the parent re-exports
//! [`MemoryError`] so `capabilities::memory::MemoryError` keeps working.

use std::fmt;
use std::io;

/// Why a memory operation was refused or failed.
#[derive(Debug)]
pub enum MemoryError {
    /// The entry's text is empty; an entry exists to carry a fact.
    EmptyText,
    /// The serialized operation line exceeds [`MAX_ENTRY_BYTES`](super::MAX_ENTRY_BYTES).
    TooLarge {
        /// The measured size: the serialized line, or a raw payload that cannot fit before the
        /// escaped line is built.
        bytes: usize,
        /// The cap.
        max: usize,
    },
    /// The entry carries more than [`MAX_TAGS`](super::MAX_TAGS) tags.
    TooManyTags {
        /// The number of tags given.
        count: usize,
        /// The cap.
        max: usize,
    },
    /// One tag is longer than [`MAX_TAG_BYTES`](super::MAX_TAG_BYTES).
    TagTooLong {
        /// The tag's length in bytes.
        len: usize,
        /// The cap.
        max: usize,
    },
    /// The file already holds [`MAX_ENTRIES`](super::MAX_ENTRIES) live entries; append-only
    /// means no eviction.
    Full {
        /// The cap.
        max: usize,
    },
    /// `update` or `delete` named an id that is not live.
    NoSuchEntry {
        /// The id the caller named.
        id: String,
    },
    /// The requested limit exceeds [`MAX_RESULTS`](super::MAX_RESULTS).
    LimitTooLarge {
        /// The requested limit.
        limit: usize,
        /// The cap.
        max: usize,
    },
    /// A line is not the journal line this capability writes; the line number is 1-based.
    Corrupt {
        /// The offending line.
        line: usize,
    },
    /// The filesystem refused the call.
    Io(io::Error),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MemoryError::EmptyText => {
                write!(f, "the entry's text is empty; a fact needs words")
            }
            MemoryError::TooLarge { bytes, max } => {
                write!(f, "the operation line is {bytes} bytes; the cap is {max}")
            }
            MemoryError::TooManyTags { count, max } => {
                write!(f, "the entry has {count} tags; the cap is {max}")
            }
            MemoryError::TagTooLong { len, max } => {
                write!(f, "a tag is {len} bytes; the cap is {max}")
            }
            MemoryError::Full { max } => {
                write!(f, "memory holds its maximum of {max} live entries")
            }
            MemoryError::NoSuchEntry { id } => {
                write!(f, "memory has no live entry named {id}")
            }
            MemoryError::LimitTooLarge { limit, max } => {
                write!(f, "a search returns at most {max} entries, not {limit}")
            }
            MemoryError::Corrupt { line } => {
                write!(f, "memory line {line} is not a valid journal line")
            }
            MemoryError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for MemoryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MemoryError::Io(error) => Some(error),
            _ => None,
        }
    }
}
