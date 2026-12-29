//! The capability's public value types and its typed refusal.
//!
//! Extracted from `files.rs`. The parent re-exports every item, so callers and the other
//! submodules keep the same paths.

use super::*;

/// What a directory entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A regular file.
    File,
    /// A directory.
    Directory,
    /// Anything else — a symlink (which is listed by its own name, never by its target), a socket,
    /// a device.
    Other,
}

/// One entry [`list`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The entry's name, one path component and valid UTF-8.
    pub name: String,
    /// What it is.
    pub kind: Kind,
    /// Its length in bytes; `0` for anything but a file.
    pub len: u64,
}

/// One page of a directory listing and the directory's total entry count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListPage {
    /// The requested slice of the name-sorted entries; at most [`MAX_LIST_ENTRIES`] long.
    pub entries: Vec<Entry>,
    /// How many entries the directory holds in total.
    pub total: usize,
}

/// A bounded, UTF-8-only view of one file, for the panel's read-only preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// The number of bytes in `text` — the size of the window, never larger than the cap.
    pub bytes: usize,
    /// Whether the file is longer than the window, decided from metadata before the read.
    pub truncated: bool,
    /// The UTF-8 text, at most the caller's cap.
    pub text: String,
}

/// Why a filesystem call was refused or failed.
///
/// The refusals are typed rather than stringly: a caller (MCP, the panel) can render them, and a
/// test names the rule it is proving.
#[derive(Debug)]
pub enum FilesError {
    /// The path is absolute (or, on Windows, drive-relative or a UNC prefix).
    Absolute,
    /// The path contains a `..` component, even one that would stay inside the root.
    Parent,
    /// A component of the path is not valid UTF-8.
    NonUtf8Name,
    /// Canonicalization resolved the path outside the root.
    OutsideRoot,
    /// The file does not exist.
    NotFound,
    /// The path is not a regular file where one was expected.
    NotAFile,
    /// The path is not a directory where one was expected.
    NotADirectory,
    /// A write's parent directory does not exist. A capability does not create parents; the caller
    /// creates each level with `files.mkdir`.
    MissingParent,
    /// `mkdir`'s path names no final component (the root itself).
    NoName,
    /// `mkdir`'s destination already exists. Mkdiring is non-destructive: it never replaces a file
    /// or a directory, and it never deletes one.
    AlreadyExists,
    /// The path spells a name the filesystem stores differently — a Windows 8.3 short name or a
    /// trailing dot. Resolving it would touch a name `list` does not report, so it is refused.
    #[cfg_attr(not(windows), allow(dead_code))]
    AlternateSpelling,
    /// The directory holds more entries than [`list`] returns without paging.
    TooManyEntries {
        /// The cap.
        max: usize,
    },
    /// The payload exceeds the caller's cap. A read is refused from metadata, before reading.
    TooLarge {
        /// The payload's size in bytes.
        len: u64,
        /// The cap the caller gave.
        max: usize,
    },
    /// A preview's bytes are not UTF-8 text. The sentence names the rule without dumping bytes.
    NotText,
    /// The operating system refused the call for another reason.
    Io(io::Error),
}

impl fmt::Display for FilesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FilesError::Absolute => write!(f, "an absolute path cannot name a file under the root"),
            FilesError::Parent => write!(f, "a '..' component cannot name a file under the root"),
            FilesError::NonUtf8Name => write!(f, "a file name must be UTF-8"),
            FilesError::OutsideRoot => write!(f, "the path resolves outside the files root"),
            FilesError::NotFound => write!(f, "the file does not exist"),
            FilesError::NotAFile => write!(f, "the path is not a regular file"),
            FilesError::NotADirectory => write!(f, "the path is not a directory"),
            FilesError::MissingParent => {
                write!(
                    f,
                    "the file's parent directory does not exist; create it first with files.mkdir"
                )
            }
            FilesError::NoName => write!(f, "the path names no directory below the root"),
            FilesError::AlreadyExists => {
                write!(f, "the path already exists; files.mkdir does not overwrite")
            }
            FilesError::AlternateSpelling => write!(
                f,
                "the path is an alternate spelling of a stored name; use the spelling files.list reports"
            ),
            FilesError::TooManyEntries { max } => write!(
                f,
                "the directory holds more than {max} entries; files.list returns at most {max} \
                 per page — pass offset to page through it"
            ),
            FilesError::TooLarge { len, max } => {
                write!(f, "the file is {len} bytes; the cap is {max}")
            }
            FilesError::NotText => write!(f, "the file is not UTF-8 text"),
            FilesError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for FilesError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FilesError::Io(error) => Some(error),
            _ => None,
        }
    }
}
