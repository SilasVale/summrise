//! The store's model: the file names it owns under the install and data roots, the `Store` handle,
//! and the error a document read can return.

use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::config::Release;

/// The state document's file name, relative to the data directory (design §4.2).
pub const STATE_FILE: &str = "state.json";

/// The app binary's file name inside the generation the launcher boots.
pub const BASELINE_EXE: &str = "summrise-device.exe";

/// The launcher's mutable pointer to the version directory it boots (`device/launch/src/paths.rs`).
pub const CURRENT_POINTER: &str = "current.txt";

/// The launcher's rollback pointer: the version `current.txt` named before the last switch.
pub const PREVIOUS_POINTER: &str = "previous.txt";

/// One immutable directory per release, under the install root.
pub const VERSIONS_DIR: &str = "versions";

/// The signed sidecar inside a version directory.
pub const VERSION_SIDECAR: &str = "summrise-device.json";

/// The supervisor's answer to a swap request, relative to the install root (fix design F1).
pub const SWAP_RESULT_FILE: &str = "swap.result.json";

/// The stager's swap request, relative to the install root (fix design F1).
///
/// The CLI writes this file; the app reads it and records `update.phase = staged`. It is the whole
/// reason `--stage`/`--check-update` never open the state document for writing: the durable fact the
/// CLI leaves is a file, and the serving app is the document's only writer.
pub const SWAP_REQUEST_FILE: &str = "swap.request.json";

/// The launcher's append-only repair log, relative to the install root (I3).
///
/// The launcher writes one JSON line per restore from the baseline; the app consumes new complete
/// lines at start. It is the machine record cutover gate 1 asks for, and the launcher — not the app
/// — is its one writer.
pub const REPAIR_LOG_FILE: &str = "repair.log";

/// Why a state document could not be loaded.
#[derive(Debug)]
pub enum StoreError {
    /// The file exists but could not be read.
    Io(io::Error),
    /// The file was read but is not a document this build understands.
    Corrupt(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Io(error) => write!(f, "could not read the state file: {error}"),
            StoreError::Corrupt(detail) => write!(f, "the state file is corrupt: {detail}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Io(error) => Some(error),
            StoreError::Corrupt(_) => None,
        }
    }
}

/// The state file's directory, and the install root the initial document names.
#[derive(Clone, Debug)]
pub struct Store {
    pub(super) install: PathBuf,
    pub(super) data: PathBuf,
    pub(super) release: Release,
}

/// Whether `value` is exactly 64 hex characters (either case).
pub(super) fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
