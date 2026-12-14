//! The console stager's shared types, error and filesystem helpers.

use std::fmt;
use std::path::{Path, PathBuf};

use super::{py_path_display, python_repr};

pub const PLATFORM: &str = "linux";
pub const SCHEMA: u32 = 1;
/// The page files the console serves, in the order `sorted()` checks them.
pub const PAGE_FILES: [&str; 2] = ["icon.png", "index.html"];

/// Everything `lockstep` needs, mirroring the Python subcommand's options.
#[derive(Debug, Clone)]
pub struct LockstepRequest {
    pub exe: PathBuf,
    pub page_dir: PathBuf,
    pub icon: Option<PathBuf>,
    pub version: String,
    pub manifest: PathBuf,
    pub bundle: PathBuf,
}

/// Everything `render` needs.
#[derive(Debug, Clone)]
pub struct RenderRequest {
    pub template: PathBuf,
    pub out: PathBuf,
    /// Raw `KEY=VALUE` assignments, in argv order.
    pub set: Vec<String>,
    /// The `--out` argument as given (the Python leftover message prints the
    /// raw argument, not the normalized `Path`).
    pub out_display: String,
}

/// Failure modes, split by the Python original's exit codes: a designed
/// refusal is exit 2, an unhandled I/O or decode failure is exit 1.
#[derive(Debug)]
pub enum StageConsoleError {
    /// `fail(message)` in Python: printed as `stage-console-linux: <msg>`.
    Refusal(String),
    /// An OS error reading `path` (Python: unhandled `OSError`, exit 1).
    ReadFailed {
        path: PathBuf,
        source: std::io::Error,
    },
    /// An OS error writing `path` (Python: unhandled `OSError`, exit 1).
    WriteFailed {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The template is not UTF-8 (Python: unhandled `UnicodeDecodeError`).
    DecodeFailed { path: PathBuf, valid_up_to: usize },
}

impl fmt::Display for StageConsoleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StageConsoleError::Refusal(message) => write!(f, "{message}"),
            StageConsoleError::ReadFailed { path, source } => {
                write!(f, "{}", os_error_line(source, path))
            }
            StageConsoleError::WriteFailed { path, source } => {
                write!(f, "{}", os_error_line(source, path))
            }
            StageConsoleError::DecodeFailed { path, valid_up_to } => write!(
                f,
                "UnicodeDecodeError: 'utf-8' codec can't decode bytes in position \
                 {valid_up_to} in template {}: invalid start byte",
                py_path_display(path)
            ),
        }
    }
}

impl std::error::Error for StageConsoleError {}

fn os_error_line(source: &std::io::Error, path: &Path) -> String {
    // The last line of the Python traceback, e.g.
    // `FileNotFoundError: [Errno 2] No such file or directory: 'x'`.
    let (class, errno, text) = match source.kind() {
        std::io::ErrorKind::NotFound => ("FileNotFoundError", 2, "No such file or directory"),
        std::io::ErrorKind::PermissionDenied => ("PermissionError", 13, "Permission denied"),
        std::io::ErrorKind::IsADirectory => ("IsADirectoryError", 21, "Is a directory"),
        std::io::ErrorKind::AlreadyExists => ("FileExistsError", 17, "File exists"),
        std::io::ErrorKind::NotADirectory => ("NotADirectoryError", 20, "Not a directory"),
        std::io::ErrorKind::InvalidInput => ("ValueError", 22, "Invalid argument"),
        _ => ("OSError", source.raw_os_error().unwrap_or(0), "I/O error"),
    };
    format!(
        "{class}: [Errno {errno}] {text}: {}",
        python_repr(&py_path_display(path))
    )
}

pub(crate) fn refusal(message: String) -> StageConsoleError {
    StageConsoleError::Refusal(message)
}

pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>, StageConsoleError> {
    std::fs::read(path).map_err(|source| StageConsoleError::ReadFailed {
        path: path.to_path_buf(),
        source,
    })
}

pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<(), StageConsoleError> {
    std::fs::write(path, bytes).map_err(|source| StageConsoleError::WriteFailed {
        path: path.to_path_buf(),
        source,
    })
}
