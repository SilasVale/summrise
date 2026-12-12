//! The version-directory pointers: `current.txt` and `previous.txt`.
//!
//! Extracted from `lib.rs` (third split cut): a pointer is one version-directory name, read as
//! [`Pointer`] and written atomically through [`PointerWrite`]. Every public item is re-exported
//! from the crate root, so public paths are unchanged.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::{
    create_temp_sibling, current_pointer, locate_app, previous_pointer, read_capped,
    rename_with_retry, sync_dir, Baseline, CappedRead, Config, Sidecar, CURRENT_POINTER,
    VERSIONS_DIR,
};

/// The longest version-directory name this launcher will write into a pointer.
pub const MAX_VERSION_NAME: usize = 128;

/// The most a pointer file may hold. A pointer is one version-directory name.
pub const MAX_POINTER_BYTES: u64 = 4 * 1024;

/// Consecutive failed starts of the current version before the supervisor rolls the pointer back.
///
/// One failure is an accident; two in a row is a build that cannot start. The rule is deliberately
/// small: the rollback is a pointer write, so the cost of being wrong is one more restart.
pub const ROLLBACK_AFTER_FAILED_STARTS: u8 = 2;

/// What a pointer file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pointer {
    /// No file: a pre-versioned install, or no previous version recorded. Never an error.
    Missing,
    /// A well-formed version-directory name. It may still name a directory that is not there.
    Version(String),
    /// Present but unusable. It never silently becomes a name, and it never silently becomes
    /// "missing": a corrupt pointer is a fact an operator has to see.
    Invalid(String),
}

/// One version directory, already checked for hash consistency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// The directory name under `<install>/versions`; this is what `current.txt` holds.
    pub name: String,
    /// `<install>/versions/<name>`.
    pub dir: PathBuf,
    /// `<install>/versions/<name>/summrise-device.exe`.
    pub exe: PathBuf,
    /// `<install>/versions/<name>/summrise-device.json`.
    pub sidecar_path: PathBuf,
    /// The signed release facts from that sidecar.
    pub sidecar: Sidecar,
}

/// Where the supervisor starts the app from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppLocation {
    /// A version directory named by `current.txt`.
    Version(Version),
    /// A pre-versioned install: the flat app, repaired from the baseline. The sidecar is the
    /// baseline's; `exe` is `<install>/summrise-device.exe`, not the baseline copy.
    Legacy { exe: PathBuf, baseline: Baseline },
}

impl AppLocation {
    /// The binary to spawn.
    pub fn exe(&self) -> &Path {
        match self {
            AppLocation::Version(version) => &version.exe,
            AppLocation::Legacy { exe, .. } => exe,
        }
    }

    /// The signed facts the child is started with.
    pub fn sidecar(&self) -> &Sidecar {
        match self {
            AppLocation::Version(version) => &version.sidecar,
            AppLocation::Legacy { baseline, .. } => &baseline.sidecar,
        }
    }

    /// Whether this is the pre-versioned flat layout.
    pub fn is_legacy(&self) -> bool {
        matches!(self, AppLocation::Legacy { .. })
    }
}

impl Config {
    /// Where this install's app lives, resolved through `current.txt` (the supervisor's question).
    pub fn app(&self) -> Result<AppLocation, String> {
        locate_app(&self.install)
    }
}

/// Check one path component is a version-directory name this launcher may write.
///
/// The pointer is attacker-writable by anything that can write the install directory, and it is
/// interpolated into a path the supervisor runs: a name with a separator, `..`, a drive letter, or a
/// reserved Windows character is refused rather than normalized. A leading dot is reserved for the
/// launcher's own temporary files.
pub fn validate_version_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("the version directory name is empty".to_string());
    }
    if name.len() > MAX_VERSION_NAME {
        return Err(format!(
            "the version directory name is {} bytes; the limit is {MAX_VERSION_NAME}",
            name.len()
        ));
    }
    if name.starts_with('.') || name.ends_with('.') || name.ends_with(' ') {
        return Err(format!(
            "the version directory name {name:?} must not begin with a dot or end with a dot or a \
             space"
        ));
    }
    for character in name.chars() {
        if character.is_control()
            || matches!(
                character,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
            )
        {
            return Err(format!(
                "the version directory name {name:?} contains {character:?}, which is not a file \
                 name character"
            ));
        }
    }
    Ok(())
}

/// Parse one pointer line: either a bare version name (`0.3.274`) or the layout's spelling
/// (`versions/0.3.274`, `versions\0.3.274`). Only the last path component is ever used.
fn parse_pointer(bytes: &[u8], path: &Path) -> Pointer {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            return Pointer::Invalid(format!("{} is not UTF-8: {error}", path.display()));
        }
    };
    let line = text.trim();
    if line.is_empty() {
        return Pointer::Invalid(format!("{} is empty", path.display()));
    }
    if line.contains('\n') || line.contains('\r') {
        return Pointer::Invalid(format!(
            "{} has more than one line: {line:?}",
            path.display()
        ));
    }
    let mut name = line;
    if let Some(head) = line.get(..8) {
        if head.eq_ignore_ascii_case(VERSIONS_DIR) {
            let rest = &line[8..];
            name = rest
                .strip_prefix('/')
                .or_else(|| rest.strip_prefix('\\'))
                .unwrap_or(rest);
        }
    }
    match validate_version_name(name) {
        Ok(()) => Pointer::Version(name.to_string()),
        Err(error) => Pointer::Invalid(format!("{}: {error}", path.display())),
    }
}

/// Read and parse one pointer file.
fn read_pointer(path: &Path) -> Pointer {
    match read_capped(path, MAX_POINTER_BYTES) {
        CappedRead::Missing => Pointer::Missing,
        CappedRead::Failed(reason) => Pointer::Invalid(reason),
        CappedRead::Bytes(bytes) => parse_pointer(&bytes, path),
    }
}

/// `<install>/current.txt`, as read.
pub fn read_current_pointer(install: &Path) -> Pointer {
    read_pointer(&current_pointer(install))
}

/// `<install>/previous.txt`, as read.
pub fn read_previous_pointer(install: &Path) -> Pointer {
    read_pointer(&previous_pointer(install))
}

/// A pointer write that has reached its temporary file and not yet its rename.
///
/// Dropping it is a crash between the two: the temporary file is removed and the old pointer is
/// still the one every reader sees. [`PointerWrite::commit`] is the one atomic step.
#[derive(Debug)]
pub struct PointerWrite {
    tmp: Option<PathBuf>,
    path: PathBuf,
}

impl PointerWrite {
    /// Rename the staged temporary file over the pointer and flush the directory entry.
    pub fn commit(mut self) -> io::Result<()> {
        let Some(tmp) = self.tmp.take() else {
            return Ok(());
        };
        if let Err(error) = rename_with_retry(&tmp, &self.path) {
            let _ = fs::remove_file(&tmp);
            return Err(error);
        }
        if let Some(parent) = self.path.parent() {
            sync_dir(parent)?;
        }
        Ok(())
    }
}

impl Drop for PointerWrite {
    fn drop(&mut self) {
        if let Some(tmp) = self.tmp.take() {
            let _ = fs::remove_file(tmp);
        }
    }
}

/// Stage a pointer write: a random temporary sibling, the new line, `sync_all`.
///
/// Nothing about the pointer changes until [`PointerWrite::commit`] renames this file over it.
pub fn stage_pointer_write(path: &Path, name: &str) -> io::Result<PointerWrite> {
    validate_version_name(name)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let (tmp, mut file) = create_temp_sibling(path)?;
    let bytes = format!("{name}\n");
    if let Err(error) = file
        .write_all(bytes.as_bytes())
        .and_then(|()| file.sync_all())
    {
        drop(file);
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    drop(file);
    Ok(PointerWrite {
        tmp: Some(tmp),
        path: path.to_path_buf(),
    })
}

/// Write one pointer file atomically.
pub fn write_pointer(path: &Path, name: &str) -> io::Result<()> {
    stage_pointer_write(path, name)?.commit()
}

/// Write `<install>/current.txt`.
pub fn write_current_pointer(install: &Path, name: &str) -> io::Result<()> {
    write_pointer(&current_pointer(install), name)
}

/// Write `<install>/previous.txt`.
pub fn write_previous_pointer(install: &Path, name: &str) -> io::Result<()> {
    write_pointer(&previous_pointer(install), name)
}

/// Stage `<install>/current.txt` without making it visible.
pub fn stage_current_pointer(install: &Path, name: &str) -> io::Result<PointerWrite> {
    stage_pointer_write(&current_pointer(install), name)
}

/// Remove a pointer, treating "already gone" as success.
pub(crate) fn remove_pointer(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Say once per process that this install is still the pre-versioned flat layout.
pub(crate) fn note_legacy_install(install: &Path) {
    use std::sync::atomic::{AtomicBool, Ordering};

    static NOTED: AtomicBool = AtomicBool::new(false);
    if !NOTED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "launch: no {} under {}; running the pre-versioned flat app (the installer migrates \
             this install to versions/)",
            CURRENT_POINTER,
            install.display()
        );
    }
}
