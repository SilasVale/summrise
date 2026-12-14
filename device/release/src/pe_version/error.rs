//! The pe_version error type and its Python-identical rendering.
//!
//! `Display` is the Python exception string verbatim, without the bin's
//! `FAIL ` prefix; the parent re-exports the type so
//! `summrise_release::PeVersionError` is unchanged.

use super::*;

/// Errors whose `Display` is byte-identical to the Python exception string
/// the old `check-windows-versioninfo.py` printed after `FAIL `.
#[derive(Debug)]
pub enum PeVersionError {
    /// A `ValueError` message from the Python parser/verdict logic.
    Message(String),
    /// A truncated `struct.unpack_from`: renders exactly the CPython
    /// `struct.error` wording (detail §1.4).
    Truncated {
        /// Offset the unpack started at.
        off: usize,
        /// Bytes the unpack needed (`off + n` at the render site).
        need: usize,
        /// Bytes the format packs (`n`).
        size: usize,
        /// Actual buffer length.
        len: usize,
    },
    /// Whole-file read failure, rendered `[Errno {n}] {strerror}: '{path}'`.
    Io(std::io::Error, PathBuf),
}

impl fmt::Display for PeVersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PeVersionError::Message(msg) => f.write_str(msg),
            PeVersionError::Truncated {
                off,
                need,
                size,
                len,
            } => write!(
                f,
                "unpack_from requires a buffer of at least {need} bytes for unpacking \
                 {size} bytes at offset {off} (actual buffer size is {len})"
            ),
            PeVersionError::Io(err, path) => {
                let text = err.to_string();
                match err.raw_os_error() {
                    // Strip std's trailing " (os error {n})" to recover the
                    // bare strerror the Python OSError string carries.
                    Some(n) => {
                        let suffix = format!(" (os error {n})");
                        let strerror = text.strip_suffix(&suffix).unwrap_or(text.as_str());
                        write!(f, "[Errno {n}] {strerror}: '{}'", path.display())
                    }
                    None => write!(f, "{text}: '{}'", path.display()),
                }
            }
        }
    }
}

impl std::error::Error for PeVersionError {}
