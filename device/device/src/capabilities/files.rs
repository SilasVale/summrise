//! A sandboxed filesystem capability (design §4.5).
//!
//! Every path is relative to one root — `--files-root`, or `<data>/workspace` by default, which the
//! device creates at startup. The refusals are the sandbox: an absolute path, any `..` component, a
//! non-UTF-8 name, a symlink that resolves outside the root, a write whose parent is absent or
//! escapes, and a read larger than the caller's byte cap. A path is checked after canonicalization,
//! so the question is not what the string looks like but where the filesystem says it is.
//!
//! **A write does not create missing parents.** `files.mkdir` creates one directory under an
//! existing parent, so the client chooses the tree instead of the capability guessing it; a write's
//! `MissingParent` refusal names `files.mkdir` as the fix. The root itself needs no mkdir: startup
//! creates it.
//!
//! `list` returns at most [`MAX_LIST_ENTRIES`] names. A larger directory is a typed refusal rather
//! than a prefix that looks like the whole directory.
//!
//! On Windows a component must be spelled the way the filesystem stores it. An 8.3 short name
//! (`PROGRA~1`) or a name with a trailing dot is an alternate spelling of a name `list` would report
//! differently, so it is refused rather than resolved. The check compares the requested component
//! with the parent directory's entries **before the component is resolved** (the parent is
//! canonicalized only to prove it is inside the root), so the answer is the same on a volume that
//! generates 8.3 names and one that does not. A *new* name that merely
//! looks like an alias (`backup~1.txt`) is refused for the same reason: the sandbox will not guess
//! whether the OS would map it to another file.

use cap_std::fs::Dir as CapDir;
#[cfg(test)]
use std::cell::RefCell;
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

/// The most entries [`list`] returns; a larger directory is [`FilesError::TooManyEntries`].
pub const MAX_LIST_ENTRIES: usize = 1000;

// A test-only action run after `list`'s preflight and before it opens the directory for reading.
// The hook is thread-local so concurrent tests cannot swap one another's fixtures. It exists only
// to make the pathname-replacement race deterministic; production builds do not contain it.
#[cfg(test)]
thread_local! {
    static BEFORE_LIST_ENUMERATION: RefCell<Option<Box<dyn FnOnce()>>> =
        const { RefCell::new(None) };
}

#[cfg(test)]
fn set_before_list_enumeration(hook: impl FnOnce() + 'static) {
    BEFORE_LIST_ENUMERATION.with(|slot| {
        *slot.borrow_mut() = Some(Box::new(hook));
    });
}

#[cfg(test)]
fn before_list_enumeration() {
    BEFORE_LIST_ENUMERATION.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
}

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
    /// The directory holds more entries than [`list`] returns.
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
                "the directory holds more than {max} entries; files.list is capped at {max}"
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

/// List `rel` (a directory relative to `root`), sorted by name, at most [`MAX_LIST_ENTRIES`].
///
/// A directory with more entries is [`FilesError::TooManyEntries`], not a truncated list: a client
/// cannot tell a capped prefix from the whole directory, so the cap is an error it can act on.
pub fn list(root: &Path, rel: &Path) -> Result<Vec<Entry>, FilesError> {
    // Keep the typed preflight and its established refusal vocabulary. The actual enumeration then
    // opens the root once as a capability and walks the preflight's canonical root-relative directory
    // through directory handles. Internal absolute symlinks keep working, while replacing a checked
    // pathname with an escaping symlink cannot redirect enumeration after the containment check.
    let directory_path = resolve_dir(root, rel)?;
    #[cfg(test)]
    before_list_enumeration();
    let root_path = canonical_root(root)?;
    let relative = directory_path
        .strip_prefix(&root_path)
        .map_err(|_| FilesError::OutsideRoot)?;
    let root_dir = CapDir::open_ambient_dir(&root_path, cap_std::ambient_authority())
        .map_err(FilesError::Io)?;
    let directory = if relative.as_os_str().is_empty() {
        root_dir
    } else {
        root_dir.open_dir(relative).map_err(FilesError::Io)?
    };

    let mut entries = Vec::new();
    for entry in directory.entries().map_err(FilesError::Io)? {
        if entries.len() >= MAX_LIST_ENTRIES {
            return Err(FilesError::TooManyEntries {
                max: MAX_LIST_ENTRIES,
            });
        }
        let entry = entry.map_err(FilesError::Io)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| FilesError::NonUtf8Name)?;
        let file_type = entry.file_type().map_err(FilesError::Io)?;
        let (kind, len) = if file_type.is_file() {
            (Kind::File, entry.metadata().map_err(FilesError::Io)?.len())
        } else if file_type.is_dir() {
            (Kind::Directory, 0)
        } else {
            // A symlink is listed as itself, never as its target: following it here would report a
            // file that `read` may refuse.
            (Kind::Other, 0)
        };
        entries.push(Entry { name, kind, len });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

/// Resolve `rel` (a directory relative to `root`) to the canonical directory it names.
///
/// This is the sandbox check `runs.exec` reuses for a command's working directory: the same
/// refusals a `list` gets (absolute, `..`, non-UTF-8, an escaping symlink, a non-directory) apply
/// before a process starts. It decides where the process begins, not what it can reach afterwards.
pub fn resolve_dir(root: &Path, rel: &Path) -> Result<PathBuf, FilesError> {
    validate(rel)?;
    let root = canonical_root(root)?;
    #[cfg(windows)]
    ensure_spelling(&root, rel)?;
    let directory = canonicalize(&root.join(rel))?;
    ensure_inside(&root, &directory)?;
    if !fs::metadata(&directory).map_err(FilesError::Io)?.is_dir() {
        return Err(FilesError::NotADirectory);
    }
    Ok(directory)
}

/// Resolve `rel` (a file relative to `root`) to the canonical file it names, with its metadata.
///
/// This is the containment check shared by [`read`] and [`read_preview`]: an absolute path, a `..`
/// component, a non-UTF-8 name, an escaping symlink, a missing file and a non-file are refused the
/// same way whichever reader asks. One resolver is what keeps the MCP read and the panel preview
/// from drifting apart. The metadata is returned so a caller can decide a cap from one stat.
fn resolve_file(root: &Path, rel: &Path) -> Result<(PathBuf, fs::Metadata), FilesError> {
    validate(rel)?;
    let root = canonical_root(root)?;
    #[cfg(windows)]
    ensure_spelling(&root, rel)?;
    let path = canonicalize(&root.join(rel))?;
    ensure_inside(&root, &path)?;

    let metadata = fs::metadata(&path).map_err(FilesError::Io)?;
    if !metadata.is_file() {
        return Err(FilesError::NotAFile);
    }
    Ok((path, metadata))
}

/// Read `rel` (a file relative to `root`) into memory, refusing anything over `max_bytes`.
pub fn read(root: &Path, rel: &Path, max_bytes: usize) -> Result<Vec<u8>, FilesError> {
    let (path, metadata) = resolve_file(root, rel)?;
    if metadata.len() > max_bytes as u64 {
        // The cap is enforced from metadata, before the file is opened for reading.
        return Err(FilesError::TooLarge {
            len: metadata.len(),
            max: max_bytes,
        });
    }

    let bytes = fs::read(&path).map_err(FilesError::Io)?;
    if bytes.len() > max_bytes {
        // The file grew between the metadata check and the read; the cap still holds.
        return Err(FilesError::TooLarge {
            len: bytes.len() as u64,
            max: max_bytes,
        });
    }
    Ok(bytes)
}

/// Preview the first `max_bytes` of `rel` (a file relative to `root`) as UTF-8 text.
///
/// Unlike [`read`], an oversized file is not refused: the first bytes are returned with
/// `truncated: true`, so a caller can never mistake the window for the whole file. Truncation is
/// decided from metadata before the handle is opened. The bytes must be text — a binary file is a
/// typed [`FilesError::NotText`], whose display carries no byte dump. A cap that splits a multi-byte
/// character keeps the valid prefix rather than inventing replacement bytes.
pub fn read_preview(root: &Path, rel: &Path, max_bytes: usize) -> Result<Preview, FilesError> {
    let (path, metadata) = resolve_file(root, rel)?;
    let truncated = metadata.len() > max_bytes as u64;

    let handle = fs::File::open(&path).map_err(FilesError::Io)?;
    let mut window = Vec::with_capacity(max_bytes.min(metadata.len() as usize));
    handle
        .take(max_bytes as u64)
        .read_to_end(&mut window)
        .map_err(FilesError::Io)?;

    let text = match String::from_utf8(window) {
        Ok(text) => text,
        Err(error) => {
            let invalid = error.utf8_error();
            let incomplete_tail = invalid.error_len().is_none();
            let valid_up_to = invalid.valid_up_to();
            if truncated && incomplete_tail {
                // The cap cut a character in half. Keep what is complete; `truncated` says the
                // rest was not shown. Genuine invalid bytes are still refused below.
                let mut valid = error.into_bytes();
                valid.truncate(valid_up_to);
                String::from_utf8(valid).expect("the prefix before the cut is valid UTF-8")
            } else {
                return Err(FilesError::NotText);
            }
        }
    };
    Ok(Preview {
        bytes: text.len(),
        truncated,
        text,
    })
}

/// Read at most `max_bytes` *raw* prefix bytes of `rel` for a pre-write baseline.
///
/// Unlike [`read`], an over-cap file is not refused: the bounded window comes back with
/// `truncated: true`, so a later diff can never present a pre-existing large file as a new file.
/// Unlike [`read_preview`], the bytes stay raw — whether they are UTF-8 text is the diff engine's
/// decision, and a binary file must not silently lose its baseline at the capture seam. The shared
/// [`resolve_file`] containment check is still applied to every read.
fn read_baseline_prefix(
    root: &Path,
    rel: &Path,
    max_bytes: usize,
) -> Result<(Vec<u8>, bool), FilesError> {
    let (path, metadata) = resolve_file(root, rel)?;
    // Decide the flag from metadata before opening, the same way `read_preview` does, so the window
    // and its honesty flag always describe one bounded view of the file.
    let truncated = metadata.len() > max_bytes as u64;
    let handle = fs::File::open(&path).map_err(FilesError::Io)?;
    let mut bytes = Vec::with_capacity(max_bytes.min(metadata.len() as usize));
    handle
        .take(max_bytes as u64)
        .read_to_end(&mut bytes)
        .map_err(FilesError::Io)?;
    Ok((bytes, truncated))
}

/// Write `bytes` to `rel` (a file relative to `root`), refusing anything over `max_bytes`.
///
/// The parent must exist. A `MissingParent` refusal names `files.mkdir`, so the client is told how
/// to create the tree rather than left to guess whether the write or the path was wrong.
pub fn write(root: &Path, rel: &Path, bytes: &[u8], max_bytes: usize) -> Result<(), FilesError> {
    if bytes.len() > max_bytes {
        return Err(FilesError::TooLarge {
            len: bytes.len() as u64,
            max: max_bytes,
        });
    }
    validate(rel)?;
    let root = canonical_root(root)?;

    let Some(name) = rel.file_name() else {
        return Err(FilesError::NotAFile);
    };
    let name = name.to_str().ok_or(FilesError::NonUtf8Name)?;

    // The spelling check covers every component, including the one being created, before the
    // parent is resolved or the destination is touched.
    #[cfg(windows)]
    ensure_spelling(&root, rel)?;

    // The parent is the part that must already exist and be inside the root. The destination itself
    // need not exist — that is what a write creates.
    let parent_rel = rel.parent().unwrap_or_else(|| Path::new(""));
    let parent = resolve_parent(&root, parent_rel)?;
    let destination = parent.join(name);

    // An existing destination may be a symlink. Writing through one that leaves the root would edit
    // a file the sandbox does not own, so the link is resolved and checked like a read's path.
    match fs::symlink_metadata(&destination) {
        Ok(metadata) => {
            if metadata.is_dir() {
                return Err(FilesError::NotAFile);
            }
            if metadata.file_type().is_symlink() {
                let resolved =
                    fs::canonicalize(&destination).map_err(|_| FilesError::OutsideRoot)?;
                ensure_inside(&root, &resolved)?;
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(FilesError::Io(error)),
    }

    // **THE BYTES GO TO A SIBLING THE CALLER CANNOT PREDICT, THEN THE NAME IS REPLACED.** The checks
    // above prove the destination is inside the root, and then `fs::write` would reopen it — so a link
    // planted between the check and the write would take the bytes outside the root. `rename` replaces
    // a link rather than following it, which is what makes the check hold.
    let (temporary, mut file) =
        crate::fsutil::create_new_sibling(&destination).map_err(FilesError::Io)?;
    let written = file.write_all(bytes).map_err(FilesError::Io);
    drop(file);
    let renamed =
        written.and_then(|()| fs::rename(&temporary, &destination).map_err(FilesError::Io));
    if renamed.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    renamed
}

/// Create one directory `rel` below `root`.
///
/// This is the tool that makes a fresh device's tree usable; the root itself is created at startup.
/// It creates exactly one level under an existing parent and is non-destructive: when the destination
/// already exists (as a file, a directory or a link) it refuses with [`FilesError::AlreadyExists`]
/// instead of replacing anything. That is why `files.mkdir` is not a destructive tool: there is no
/// byte of an existing entry it can change or remove.
pub fn mkdir(root: &Path, rel: &Path) -> Result<(), FilesError> {
    validate(rel)?;
    let root = canonical_root(root)?;
    let Some(name) = rel.file_name() else {
        return Err(FilesError::NoName);
    };
    let name = name.to_str().ok_or(FilesError::NonUtf8Name)?;

    // Every component, including the directory being created, is checked before the parent is
    // resolved or the destination is touched.
    #[cfg(windows)]
    ensure_spelling(&root, rel)?;

    let parent_rel = rel.parent().unwrap_or_else(|| Path::new(""));
    let parent = resolve_parent(&root, parent_rel)?;
    let destination = parent.join(name);

    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err(FilesError::AlreadyExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(FilesError::Io(error)),
    }

    fs::create_dir(&destination).map_err(FilesError::Io)
}

/// The canonical parent of `rel`, checked to be inside `root` and to be a directory.
fn resolve_parent(root: &Path, parent_rel: &Path) -> Result<PathBuf, FilesError> {
    let parent = match fs::canonicalize(root.join(parent_rel)) {
        Ok(parent) => parent,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(FilesError::MissingParent)
        }
        Err(error) => return Err(FilesError::Io(error)),
    };
    ensure_inside(root, &parent)?;
    if !fs::metadata(&parent).map_err(FilesError::Io)?.is_dir() {
        return Err(FilesError::NotADirectory);
    }
    Ok(parent)
}

/// Reject the shapes a relative path may not have, before the filesystem is consulted.
fn validate(rel: &Path) -> Result<(), FilesError> {
    for component in rel.components() {
        match component {
            Component::ParentDir => return Err(FilesError::Parent),
            Component::RootDir | Component::Prefix(_) => return Err(FilesError::Absolute),
            Component::Normal(name) if name.to_str().is_none() => {
                return Err(FilesError::NonUtf8Name)
            }
            Component::Normal(_) | Component::CurDir => {}
        }
    }
    Ok(())
}

/// The root as the filesystem spells it: every later comparison is between canonical paths.
fn canonical_root(root: &Path) -> Result<PathBuf, FilesError> {
    canonicalize(root)
}

/// Canonicalize one path, naming the two ordinary failures.
fn canonicalize(path: &Path) -> Result<PathBuf, FilesError> {
    fs::canonicalize(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => FilesError::NotFound,
        _ => FilesError::Io(error),
    })
}

/// Whether `path` is the root or below it.
///
/// Both sides are canonical, so this is a component comparison rather than a string prefix: on
/// Windows it never mistakes `C:\root-other` for a child of `C:\root`, and it is not fooled by
/// case-insensitive spelling.
fn inside(root: &Path, path: &Path) -> bool {
    path == root || path.starts_with(root)
}

fn ensure_inside(root: &Path, path: &Path) -> Result<(), FilesError> {
    if inside(root, path) {
        Ok(())
    } else {
        Err(FilesError::OutsideRoot)
    }
}

/// Whether a Windows name could be an alternate spelling of a different stored name.
///
/// 8.3 short names carry `~` and a digit (`PROGRA~1`, `LONG-D~1`); the OS also strips trailing dots
/// and spaces. A normal component skips the directory scan entirely.
#[cfg(windows)]
fn looks_like_alternate(name: &str) -> bool {
    name.ends_with('.')
        || name.ends_with(' ')
        || name
            .rsplit_once('~')
            .is_some_and(|(_, suffix)| suffix.as_bytes().first().is_some_and(u8::is_ascii_digit))
}

/// Check one component against the names the directory actually stores, case-insensitively.
#[cfg(windows)]
fn ensure_entry_spelling(directory: &Path, requested: &str) -> Result<(), FilesError> {
    let folded = requested.to_lowercase();
    for entry in fs::read_dir(directory).map_err(FilesError::Io)? {
        let entry = entry.map_err(FilesError::Io)?;
        if entry.file_name().to_string_lossy().to_lowercase() == folded {
            return Ok(());
        }
    }
    Err(FilesError::AlternateSpelling)
}

/// Walk `rel` below `root`, checking the components that could be an alternate spelling.
///
/// This runs **before** the caller resolves anything: for each alternate-looking component the
/// parent directory's stored names are checked, so a trailing dot or an 8.3 alias is refused before
/// `canonicalize`, `metadata` or an open can let the OS choose a different name. `root` must already
/// be canonical (every caller gets it from [`canonical_root`]); each parent is canonicalized and
/// checked inside it before being listed, so the lookup never follows a prior component's symlink
/// out of the sandbox.
#[cfg(windows)]
fn ensure_spelling(root: &Path, rel: &Path) -> Result<(), FilesError> {
    let mut directory = root.to_path_buf();
    for component in rel.components() {
        let Component::Normal(name) = component else {
            continue;
        };
        let name = name.to_str().ok_or(FilesError::NonUtf8Name)?;
        if looks_like_alternate(name) {
            let parent = canonicalize(&directory)?;
            ensure_inside(root, &parent)?;
            ensure_entry_spelling(&parent, name)?;
        }
        directory.push(name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_support::TempDir;

    /// A root directory that lives for as long as the caller keeps the [`TempDir`].
    fn rooted(label: &str) -> (TempDir, PathBuf) {
        let dir = TempDir::new(label);
        let root = dir.join("root");
        fs::create_dir_all(&root).expect("the root is creatable");
        (dir, root)
    }

    /// A preview of a small text file is the whole file, uncapped, with no truncation claim.
    #[test]
    fn preview_reads_a_small_utf8_file() {
        let (_dir, root) = rooted("files-preview-small");
        fs::create_dir(root.join("notes")).expect("the subdirectory is creatable");
        fs::write(root.join("notes/todo.txt"), "buy milk\n").expect("the text fixture");

        let preview = read_preview(&root, Path::new("notes/todo.txt"), 1024)
            .expect("a small UTF-8 file previews");

        assert_eq!(preview.bytes, 9);
        assert!(!preview.truncated);
        assert_eq!(preview.text, "buy milk\n");
    }

    /// A file over the cap yields the first `max_bytes` bytes and an honest truncation flag.
    #[test]
    fn preview_truncates_a_file_over_the_cap() {
        let (_dir, root) = rooted("files-preview-cap");
        let content = "0123456789".repeat(10);
        fs::write(root.join("numbers.txt"), &content).expect("the oversized fixture");

        let preview = read_preview(&root, Path::new("numbers.txt"), 8)
            .expect("the first bytes are a valid UTF-8 window");

        assert_eq!(preview.bytes, 8);
        assert!(preview.truncated, "the window is not the whole file");
        assert_eq!(preview.text, "01234567");
        assert_eq!(preview.text.len(), preview.bytes);
    }

    /// Invalid UTF-8 content is a typed refusal whose display never dumps the bytes.
    #[test]
    fn preview_refuses_content_that_is_not_utf8() {
        let (_dir, root) = rooted("files-preview-not-text");
        fs::write(root.join("binary.bin"), b"ok\xff\xfe").expect("the binary fixture");

        let error = read_preview(&root, Path::new("binary.bin"), 1024)
            .expect_err("a non-UTF-8 file is not previewable text");

        assert!(matches!(error, FilesError::NotText), "{error:?}");
        let shown = error.to_string();
        assert!(
            shown.contains("UTF-8"),
            "the refusal says what is wrong: {shown}"
        );
        assert!(
            !shown.contains('\u{FFFD}') && !shown.contains("ff"),
            "the refusal carries no byte dump: {shown}"
        );
    }

    /// A cap that splits a multibyte character keeps the valid prefix instead of inventing bytes.
    #[test]
    fn preview_keeps_a_valid_utf8_prefix_at_the_cap_boundary() {
        let (_dir, root) = rooted("files-preview-boundary");
        fs::write(root.join("accent.txt"), "héllo").expect("the UTF-8 fixture");

        let clean = read_preview(&root, Path::new("accent.txt"), 3)
            .expect("three bytes end on a character boundary");
        assert_eq!(clean.text, "hé");
        assert_eq!(clean.bytes, 3);
        assert!(clean.truncated);

        let split = read_preview(&root, Path::new("accent.txt"), 2)
            .expect("an incomplete trailing character is dropped, not shown as replacement bytes");
        assert_eq!(split.text, "h");
        assert_eq!(split.bytes, 1);
        assert!(split.truncated);
    }

    /// Preview uses exactly the containment rules `read` uses; no host path reaches a refusal.
    #[cfg(unix)]
    #[test]
    fn preview_shares_the_read_containment_rules_without_host_paths() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::symlink;

        let (dir, root) = rooted("files-preview-containment");
        let outside = dir.join("outside.txt");
        fs::write(&outside, b"secret").expect("the outside fixture");
        symlink(&outside, root.join("escape")).expect("the escaping symlink");
        fs::create_dir(root.join("directory")).expect("the directory fixture");
        let non_utf8 = OsStr::from_bytes(b"caf\xe9.txt");
        fs::write(root.join(non_utf8), b"x").expect("the non-UTF-8 name fixture");

        let absolute = read_preview(&root, &outside, 1024).expect_err("absolute is refused");
        let parent = read_preview(&root, Path::new("../outside.txt"), 1024)
            .expect_err("a parent component is refused");
        let name = read_preview(&root, Path::new(non_utf8), 1024)
            .expect_err("a non-UTF-8 name is refused");
        let escape = read_preview(&root, Path::new("escape"), 1024)
            .expect_err("an escaping symlink is refused");
        let directory = read_preview(&root, Path::new("directory"), 1024)
            .expect_err("a directory is not a file");
        let missing = read_preview(&root, Path::new("absent.txt"), 1024)
            .expect_err("a missing file is refused");

        assert!(matches!(absolute, FilesError::Absolute), "{absolute:?}");
        assert!(matches!(parent, FilesError::Parent), "{parent:?}");
        assert!(matches!(name, FilesError::NonUtf8Name), "{name:?}");
        assert!(matches!(escape, FilesError::OutsideRoot), "{escape:?}");
        assert!(matches!(directory, FilesError::NotAFile), "{directory:?}");
        assert!(matches!(missing, FilesError::NotFound), "{missing:?}");

        let outside_text = outside.to_str().expect("the fixture path is UTF-8");
        for (label, error) in [
            ("absolute", absolute),
            ("parent", parent),
            ("name", name),
            ("escape", escape),
            ("directory", directory),
            ("missing", missing),
        ] {
            let shown = format!("{error:?} {error}");
            assert!(
                !shown.contains(outside_text) && !shown.contains("secret"),
                "{label}: a refusal must not disclose a host path or target: {shown}"
            );
        }
    }

    /// **A WRITE REPLACES A LINK, IT DOES NOT FOLLOW ONE.** The destination is checked and then
    /// written; if the write reopened the path, a link planted between the two would take the bytes
    /// somewhere else. The sibling-and-rename discipline is what makes the check hold, and this pins
    /// the observable half of it: after a write to a name that is a symlink, the name is a regular
    /// file and the thing it used to point at is untouched.
    #[cfg(unix)]
    #[test]
    fn a_write_replaces_a_symlink_instead_of_writing_through_it() {
        let (_dir, root) = rooted("files-write-replaces-link");
        fs::create_dir(root.join("notes")).expect("the subdirectory is creatable");
        let untouched = root.join("notes/untouched.txt");
        fs::write(&untouched, b"original").expect("the target is writable");
        std::os::unix::fs::symlink(&untouched, root.join("notes/link.txt"))
            .expect("the link is creatable");

        write(&root, Path::new("notes/link.txt"), b"replaced", 1024)
            .expect("a write inside the root succeeds");

        assert_eq!(
            fs::read(&untouched).expect("the old target still reads"),
            b"original",
            "the link's target must not be written through"
        );
        let metadata = fs::symlink_metadata(root.join("notes/link.txt")).expect("the name exists");
        assert!(
            !metadata.file_type().is_symlink(),
            "the name is a regular file after the rename, not a link"
        );
        assert_eq!(
            fs::read(root.join("notes/link.txt")).expect("the new file reads"),
            b"replaced"
        );
    }

    #[test]
    fn a_write_then_a_read_then_a_list_round_trips() {
        let (_dir, root) = rooted("files-round-trip");
        fs::create_dir(root.join("notes")).expect("the subdirectory is creatable");

        write(&root, Path::new("notes/todo.txt"), b"buy milk", 1024)
            .expect("a small write inside the root succeeds");

        assert_eq!(
            read(&root, Path::new("notes/todo.txt"), 1024).expect("the bytes come back"),
            b"buy milk"
        );
        assert_eq!(
            list(&root, Path::new("notes")).expect("the directory lists"),
            [Entry {
                name: "todo.txt".to_owned(),
                kind: Kind::File,
                len: 8,
            }]
        );

        let top = list(&root, Path::new("")).expect("the root itself lists");
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].name, "notes");
        assert_eq!(top[0].kind, Kind::Directory);

        write(&root, Path::new("notes/todo.txt"), b"done", 1024)
            .expect("a second write replaces the file");
        assert_eq!(
            read(&root, Path::new("notes/todo.txt"), 1024).expect("the new bytes come back"),
            b"done",
            "a write replaces the file's bytes rather than appending"
        );
    }

    #[test]
    fn a_parent_component_is_refused_by_every_operation() {
        let (dir, root) = rooted("files-parent");
        fs::write(dir.join("outside.txt"), b"outside").expect("the fixture outside the root");

        for relative in ["../outside.txt", "notes/../../outside.txt"] {
            let rel = Path::new(relative);
            assert!(
                matches!(read(&root, rel, 1024), Err(FilesError::Parent)),
                "read {relative}"
            );
            assert!(
                matches!(write(&root, rel, b"x", 1024), Err(FilesError::Parent)),
                "write {relative}"
            );
            assert!(
                matches!(list(&root, rel), Err(FilesError::Parent)),
                "list {relative}"
            );
            assert!(
                matches!(mkdir(&root, rel), Err(FilesError::Parent)),
                "mkdir {relative}"
            );
        }
    }

    #[test]
    fn an_absolute_path_is_refused_by_every_operation() {
        let (dir, root) = rooted("files-absolute");
        let outside = dir.join("outside.txt");
        fs::write(&outside, b"outside").expect("the fixture outside the root");

        assert!(
            matches!(read(&root, &outside, 1024), Err(FilesError::Absolute)),
            "an absolute read is refused before the filesystem is touched"
        );
        assert!(matches!(
            write(&root, &outside, b"x", 1024),
            Err(FilesError::Absolute)
        ));
        assert!(matches!(list(&root, &outside), Err(FilesError::Absolute)));
        assert!(matches!(mkdir(&root, &outside), Err(FilesError::Absolute)));
    }

    #[test]
    fn a_write_larger_than_the_cap_writes_nothing() {
        let (_dir, root) = rooted("files-write-cap");

        let error = write(&root, Path::new("big.bin"), b"12345", 4)
            .expect_err("five bytes do not fit a four-byte cap");

        assert!(
            matches!(error, FilesError::TooLarge { len: 5, max: 4 }),
            "{error:?}"
        );
        assert!(
            !root.join("big.bin").exists(),
            "a refused write must not create the file"
        );
    }

    #[test]
    fn a_read_larger_than_the_cap_is_refused_from_metadata_before_reading() {
        let (_dir, root) = rooted("files-read-cap");
        let path = root.join("huge.bin");
        // A sparse file: the test proves the size check happens before a read by making the read
        // itself impossible (a gigabyte) while the refusal is immediate.
        fs::File::create(&path)
            .expect("the sparse file is creatable")
            .set_len(1 << 30)
            .expect("the sparse file's length is settable");

        let error = read(&root, Path::new("huge.bin"), 4096)
            .expect_err("a gigabyte does not fit a four-kilobyte cap");

        assert!(
            matches!(
                error,
                FilesError::TooLarge {
                    len: 1_073_741_824,
                    max: 4_096
                }
            ),
            "{error:?}"
        );
    }

    #[test]
    fn a_write_refuses_a_parent_that_does_not_exist_and_names_the_fix() {
        let (_dir, root) = rooted("files-missing-parent");

        let error = write(&root, Path::new("missing/note.txt"), b"x", 1024)
            .expect_err("a capability does not create parent directories");

        assert!(matches!(error, FilesError::MissingParent), "{error:?}");
        assert!(
            error.to_string().contains("files.mkdir"),
            "the refusal names the tool that creates the parent: {error}"
        );
        assert!(!root.join("missing").exists());

        // The named fix works: mkdir one level, then the same write succeeds.
        mkdir(&root, Path::new("missing")).expect("mkdir creates the parent");
        write(&root, Path::new("missing/note.txt"), b"x", 1024)
            .expect("the write succeeds once the parent exists");
    }

    #[test]
    fn mkdir_creates_exactly_one_directory_and_never_overwrites() {
        let (_dir, root) = rooted("files-mkdir");
        fs::write(root.join("file.txt"), b"original").expect("the file fixture");
        fs::create_dir(root.join("directory")).expect("the directory fixture");
        fs::write(root.join("directory/keep.txt"), b"keep").expect("the fixture inside");

        mkdir(&root, Path::new("notes")).expect("a new directory below the root");
        assert!(root.join("notes").is_dir());
        mkdir(&root, Path::new("notes/sub")).expect("one level below an existing directory");

        for existing in ["file.txt", "directory", "notes"] {
            let error = mkdir(&root, Path::new(existing))
                .expect_err("mkdir never replaces an existing entry");
            assert!(
                matches!(error, FilesError::AlreadyExists),
                "{existing}: {error:?}"
            );
        }
        assert_eq!(
            fs::read(root.join("file.txt")).expect("the file is still readable"),
            b"original",
            "a refused mkdir leaves the file's bytes alone"
        );
        assert_eq!(
            fs::read(root.join("directory/keep.txt")).expect("the nested file is still readable"),
            b"keep"
        );

        let error = mkdir(&root, Path::new("missing/sub"))
            .expect_err("the parent has to exist; no recursive creation");
        assert!(matches!(error, FilesError::MissingParent), "{error:?}");
        assert!(!root.join("missing").exists());

        for no_name in ["", "."] {
            let error = mkdir(&root, Path::new(no_name)).expect_err("that names no directory");
            assert!(
                matches!(error, FilesError::NoName),
                "{no_name:?}: {error:?}"
            );
        }
    }

    #[test]
    fn list_is_capped_and_a_larger_directory_is_an_error_not_a_prefix() {
        let (_dir, root) = rooted("files-list-cap");
        // Deliberately created out of name order, so the returned list proves it is sorted.
        for index in (0..MAX_LIST_ENTRIES).rev() {
            fs::write(root.join(format!("note-{index:04}.txt")), b"x").expect("the fixture entry");
        }

        let entries = list(&root, Path::new("")).expect("exactly the cap still lists");
        assert_eq!(entries.len(), MAX_LIST_ENTRIES);
        assert!(
            entries.windows(2).all(|pair| pair[0].name < pair[1].name),
            "the list is sorted by name"
        );

        fs::write(root.join("one-more.txt"), b"x").expect("the entry over the cap");
        let error = list(&root, Path::new("")).expect_err("one entry over the cap is refused");
        assert!(
            matches!(
                error,
                FilesError::TooManyEntries {
                    max: MAX_LIST_ENTRIES
                }
            ),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("1000"),
            "the refusal names the cap: {error}"
        );
    }

    #[test]
    fn the_wrong_kind_is_a_named_refusal() {
        let (_dir, root) = rooted("files-kind");
        fs::write(root.join("file.txt"), b"x").expect("the file fixture");
        fs::create_dir(root.join("directory")).expect("the directory fixture");

        assert!(matches!(
            read(&root, Path::new(""), 1024),
            Err(FilesError::NotAFile)
        ));
        assert!(matches!(
            read(&root, Path::new("directory"), 1024),
            Err(FilesError::NotAFile)
        ));
        assert!(matches!(
            list(&root, Path::new("file.txt")),
            Err(FilesError::NotADirectory)
        ));
        assert!(matches!(
            read(&root, Path::new("absent.txt"), 1024),
            Err(FilesError::NotFound)
        ));
        assert!(matches!(
            write(&root, Path::new("directory"), b"x", 1024),
            Err(FilesError::NotAFile)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_that_resolves_outside_the_root_is_refused() {
        use std::os::unix::fs::symlink;

        let (dir, root) = rooted("files-symlink-read");
        let outside = dir.join("outside.txt");
        fs::write(&outside, b"secret").expect("the fixture outside the root");
        symlink(&outside, root.join("escape")).expect("the escaping symlink");

        assert!(
            matches!(
                read(&root, Path::new("escape"), 1024),
                Err(FilesError::OutsideRoot)
            ),
            "canonicalization, not the string, decides where a path is"
        );

        // Staying inside is not the sin: an inside link still reads.
        fs::write(root.join("inside.txt"), b"inside").expect("the inside fixture");
        symlink(root.join("inside.txt"), root.join("inside-link")).expect("the inside symlink");
        assert_eq!(
            read(&root, Path::new("inside-link"), 1024).expect("an inside link reads"),
            b"inside"
        );
    }

    #[cfg(unix)]
    #[test]
    fn list_follows_internal_relative_and_absolute_directory_symlinks() {
        use std::os::unix::fs::symlink;

        let (_dir, root) = rooted("files-list-internal-links");
        fs::create_dir(root.join("actual")).expect("the actual directory is creatable");
        fs::write(root.join("actual/inside.txt"), b"inside").expect("the inside fixture");
        symlink(root.join("actual"), root.join("absolute-link")).expect("the absolute inside link");
        symlink(Path::new("actual"), root.join("relative-link")).expect("the relative inside link");

        for name in ["absolute-link", "relative-link"] {
            assert_eq!(
                list(&root, Path::new(name)).expect("an internal directory link lists"),
                [Entry {
                    name: "inside.txt".to_owned(),
                    kind: Kind::File,
                    len: 6,
                }],
                "{name} keeps the preflight's internal-link compatibility"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_swapped_to_an_escaping_symlink_after_preflight_cannot_leak() {
        use std::os::unix::fs::symlink;

        let (_dir, root) = rooted("files-list-symlink-race");
        let checked = root.join("checked");
        fs::create_dir(&checked).expect("the checked directory is creatable");
        fs::write(checked.join("inside.txt"), b"inside").expect("the inside fixture");
        let outside = _dir.join("outside");
        fs::create_dir(&outside).expect("the outside directory is creatable");
        fs::write(outside.join("outside-secret.txt"), b"do not disclose")
            .expect("the outside secret fixture");
        fs::create_dir(outside.join("outside-directory")).expect("the outside directory entry");

        let checked_for_hook = checked.clone();
        let outside_for_hook = outside.clone();
        set_before_list_enumeration(move || {
            fs::rename(
                &checked_for_hook,
                checked_for_hook.with_file_name("checked-original"),
            )
            .expect("the checked directory can be renamed");
            symlink(&outside_for_hook, &checked_for_hook)
                .expect("the checked name can be replaced by an escaping symlink");
        });

        match list(&root, Path::new("checked")) {
            Ok(entries) => assert_eq!(
                entries,
                [Entry {
                    name: "inside.txt".to_owned(),
                    kind: Kind::File,
                    len: 6,
                }],
                "a post-preflight symlink swap must not enumerate outside-root names, kinds, or lengths"
            ),
            Err(error) => {
                let detail = format!("{error:?}");
                assert!(
                    !detail.contains(outside.to_str().expect("the outside path is UTF-8"))
                        && !detail.contains("outside-secret.txt"),
                    "a refused listing must not disclose the escaping target: {detail}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_write_cannot_reach_through_a_parent_symlink() {
        use std::os::unix::fs::symlink;

        let (dir, root) = rooted("files-symlink-write-parent");
        let outside = dir.join("outside");
        fs::create_dir_all(outside.join("nested")).expect("the directory outside the root");
        symlink(&outside, root.join("escape")).expect("the escaping symlink");

        // The final parent (`escape`) resolves outside the root.
        let error = write(&root, Path::new("escape/note.txt"), b"x", 1024)
            .expect_err("the parent resolves outside the root");
        assert!(matches!(error, FilesError::OutsideRoot), "{error:?}");

        // An intermediate parent does too, even though the leaf parent exists under the target.
        let error = write(&root, Path::new("escape/nested/note.txt"), b"x", 1024)
            .expect_err("an intermediate symlink is still a path outside the root");
        assert!(matches!(error, FilesError::OutsideRoot), "{error:?}");

        // mkdir is a write of a directory and follows the same rule.
        let error = mkdir(&root, Path::new("escape/new-directory"))
            .expect_err("mkdir must not create a directory outside the root");
        assert!(matches!(error, FilesError::OutsideRoot), "{error:?}");

        assert!(
            !outside.join("note.txt").exists()
                && !outside.join("nested").join("note.txt").exists()
                && !outside.join("new-directory").exists(),
            "nothing may be created outside the root"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_write_onto_a_symlink_that_resolves_outside_the_root_is_refused() {
        use std::os::unix::fs::symlink;

        let (dir, root) = rooted("files-symlink-write-file");
        let outside = dir.join("outside.txt");
        fs::write(&outside, b"secret").expect("the fixture outside the root");
        symlink(&outside, root.join("link.txt")).expect("the escaping symlink");

        let error = write(&root, Path::new("link.txt"), b"replaced", 1024)
            .expect_err("writing through the link would edit a file outside the root");

        assert!(matches!(error, FilesError::OutsideRoot), "{error:?}");
        assert_eq!(
            fs::read(&outside).expect("the outside file is readable"),
            b"secret",
            "the refused write must not have reached the target"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_name_is_refused_rather_than_lossily_named() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let (_dir, root) = rooted("files-non-utf8");
        let name = OsStr::from_bytes(b"caf\xe9.txt");
        fs::write(root.join(name), b"x").expect("the non-UTF-8 fixture");

        let error = list(&root, Path::new("")).expect_err("a lossy name would be a different file");

        assert!(matches!(error, FilesError::NonUtf8Name), "{error:?}");

        let error = write(&root, Path::new(name), b"x", 1024)
            .expect_err("a write must not create a name that list cannot report");
        assert!(matches!(error, FilesError::NonUtf8Name), "{error:?}");
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_drive_or_unc_path_is_refused_by_every_operation() {
        let (_dir, root) = rooted("files-windows-prefixes");

        // `C:foo` is drive-relative, not absolute, and is the same class of name: it starts at a
        // prefix the sandbox did not choose. `\\?\` is the verbatim form that bypasses Win32 path
        // normalization; it must not reach `canonicalize` at all.
        for relative in [
            r"C:\Windows\win.ini",
            r"C:relative.txt",
            r"\\server\share\file.txt",
            r"\\?\C:\Windows\win.ini",
        ] {
            let path = Path::new(relative);
            assert!(
                matches!(read(&root, path, 1024), Err(FilesError::Absolute)),
                "read {relative}"
            );
            assert!(
                matches!(write(&root, path, b"x", 1024), Err(FilesError::Absolute)),
                "write {relative}"
            );
            assert!(
                matches!(list(&root, path), Err(FilesError::Absolute)),
                "list {relative}"
            );
            assert!(
                matches!(mkdir(&root, path), Err(FilesError::Absolute)),
                "mkdir {relative}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_windows_alternate_spelling_is_refused() {
        let (_dir, root) = rooted("files-windows-short-names");
        let long = root.join("long-directory-name");
        fs::create_dir(&long).expect("the long-named directory");
        fs::write(long.join("todo.txt"), b"inside").expect("the fixture inside it");

        // A trailing dot always names the same file without one; the sandbox refuses the spelling
        // it was not told the file has.
        let error = read(&root, Path::new("long-directory-name/todo.txt."), 1024)
            .expect_err("a trailing dot is an alternate spelling");
        assert!(matches!(error, FilesError::AlternateSpelling), "{error:?}");

        // The refusal rule itself does not depend on this volume generating the alias: the
        // requested component is not the name any entry stores, so it is refused before resolution.
        let spelling_root = canonical_root(&root).expect("the fixture root canonicalizes");
        let error = ensure_spelling(&spelling_root, Path::new("LONG-D~1"))
            .expect_err("a short-name component must not match a stored long name");
        assert!(matches!(error, FilesError::AlternateSpelling), "{error:?}");
        ensure_spelling(&spelling_root, Path::new("long-directory-name"))
            .expect("the stored spelling is accepted");

        // NTFS generates `LONG-D~1` for `long-directory-name` when 8.3 names are enabled on the
        // volume. The probe records which environment this ran in, but the answer is the same on
        // both: the spelling check runs before the OS can resolve the alias, so an alias-looking
        // component is refused whether or not this volume would have generated it.
        let alias = Path::new("LONG-D~1");
        match fs::metadata(root.join(alias)) {
            Ok(_) => {}
            Err(error) => assert_eq!(
                error.kind(),
                io::ErrorKind::NotFound,
                "the 8.3 probe is either an existing alias or absence, not another failure: {error}"
            ),
        }

        let error = read(&root, &alias.join("todo.txt"), 1024)
            .expect_err("the 8.3 alias spelling must not read the long name");
        assert!(matches!(error, FilesError::AlternateSpelling), "{error:?}");
        let error = write(&root, &alias.join("todo.txt"), b"x", 1024)
            .expect_err("the 8.3 alias spelling must not write the long name");
        assert!(matches!(error, FilesError::AlternateSpelling), "{error:?}");
        let error = mkdir(&root, &alias.join("new"))
            .expect_err("the 8.3 alias spelling must not create under the long name");
        assert!(matches!(error, FilesError::AlternateSpelling), "{error:?}");
        assert_eq!(
            fs::read(long.join("todo.txt")).expect("the long name still reads"),
            b"inside",
            "a refused alias write leaves the target alone"
        );

        // A new file whose name ends in a dot would be stored without it; refuse before creating it.
        let error = write(&root, Path::new("long-directory-name/new."), b"x", 1024)
            .expect_err("a trailing dot would be stripped by the filesystem");
        assert!(matches!(error, FilesError::AlternateSpelling), "{error:?}");
        assert!(!long.join("new").exists());

        // A new name that only looks like an 8.3 alias is refused too: allowing it would mean
        // guessing whether the OS maps it to an existing long name.
        let error = write(&root, Path::new("backup~1.txt"), b"x", 1024)
            .expect_err("an alias-shaped new name is not created by guesswork");
        assert!(matches!(error, FilesError::AlternateSpelling), "{error:?}");
        assert!(!root.join("backup~1.txt").exists());
    }
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::files`.
// ---------------------------------------------------------------------------------------------

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use summrise_core::capabilities::files::CAPABILITY;

use crate::files_baseline::BASELINE_MAX_BYTES;
use crate::mcp::{parse, ToolError, BASE64, MAX_FILE_BYTES};

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools.
///
/// The roots are passed in, not read from the device: a capability that reached for the app's config
/// would be a second place that knows where the sandbox is. The device resolves them once per call.
pub fn call(
    tool: &str,
    arguments: Map<String, Value>,
    ctx: &super::Ctx<'_>,
) -> Result<String, ToolError> {
    let workspace = ctx.files_root;
    let shared = ctx.files_shared_root;
    match tool {
        "files.read" => {
            let arguments: ReadArgs = parse(arguments, tool)?;
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;
            let bytes = read(root, Path::new(&arguments.path), MAX_FILE_BYTES)
                .map_err(|error| refused(tool, error))?;
            match arguments.encoding {
                Encoding::Utf8 => String::from_utf8(bytes).map_err(|_| {
                    ToolError::Refused(format!(
                        "{tool}: the file is not UTF-8 text; ask for encoding \"base64\""
                    ))
                }),
                Encoding::Base64 => Ok(BASE64.encode(&bytes)),
            }
        }
        "files.write" => {
            let arguments: WriteArgs = parse(arguments, tool)?;
            let bytes = match arguments.encoding {
                Encoding::Utf8 => arguments.content.clone().into_bytes(),
                Encoding::Base64 => BASE64.decode(&arguments.content).map_err(|_| {
                    ToolError::Refused(format!("{tool}: the content is not valid base64"))
                })?,
            };
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;

            // Capture the bounded pre-write bytes BEFORE the replace. `read_baseline_prefix` keeps a
            // flagged raw window for a file over the cap instead of refusing it: without that a
            // pre-existing (64 KiB, 1 MiB] file would get no baseline and a diff would present it
            // as newly created (T4-G1). Any failure other than NotFound is ignored: a baseline is
            // an aid, never a new reason to refuse a write. The capture is committed only after the
            // write succeeds, so a refused write leaves no baseline claiming a change that never
            // happened.
            let before =
                match read_baseline_prefix(root, Path::new(&arguments.path), BASELINE_MAX_BYTES) {
                    Ok((bytes, truncated)) => Some((bytes, true, truncated)),
                    Err(FilesError::NotFound) => Some((Vec::new(), false, false)),
                    Err(_) => None,
                };

            write(root, Path::new(&arguments.path), &bytes, MAX_FILE_BYTES)
                .map_err(|error| refused(tool, error))?;

            if let Some((before, existed, truncated)) = before {
                ctx.baselines.capture(
                    ctx.work_session.as_deref().unwrap_or("machine"),
                    &arguments.path,
                    &before,
                    existed,
                    truncated,
                );
            }

            Ok(json!({
                "path": arguments.path,
                "bytes": bytes.len(),
            })
            .to_string())
        }
        "files.mkdir" => {
            let arguments: PathArgs = parse(arguments, tool)?;
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;
            mkdir(root, Path::new(&arguments.path)).map_err(|error| refused(tool, error))?;
            Ok(json!({ "path": arguments.path, "created": true }).to_string())
        }
        "files.list" => {
            let arguments: PathArgs = parse(arguments, tool)?;
            let root = root_for(arguments.root.as_deref(), workspace, shared)?;
            let entries =
                list(root, Path::new(&arguments.path)).map_err(|error| refused(tool, error))?;
            let entries: Vec<Value> = entries
                .iter()
                .map(|entry| {
                    json!({
                        "name": entry.name,
                        "kind": match entry.kind {
                            Kind::File => "file",
                            Kind::Directory => "directory",
                            Kind::Other => "other",
                        },
                        "len": entry.len,
                    })
                })
                .collect();
            Ok(Value::Array(entries).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the files capability does not declare this tool"
        ))),
    }
}

/// The root a path argument names, with the capability's own refusals.
fn root_for<'a>(
    requested: Option<&str>,
    workspace: &'a Path,
    shared: Option<&'a Path>,
) -> Result<&'a Path, ToolError> {
    match requested.unwrap_or("workspace") {
        "workspace" => Ok(workspace),
        "shared" => shared.ok_or_else(|| {
            ToolError::Refused(
                "files: no shared root is configured on this device; use root \"workspace\""
                    .to_owned(),
            )
        }),
        other => Err(ToolError::Refused(format!(
            "files: root {other:?} is not configured; use \"workspace\" or \"shared\""
        ))),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The arguments `files.read` and `files.list` take.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathArgs {
    path: String,
    /// `workspace` (the default) or the operator-configured `shared` root.
    root: Option<String>,
}

/// The arguments `files.write` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    root: Option<String>,
    content: String,
    /// How `content` encodes the bytes: text (the default) or base64.
    #[serde(default)]
    encoding: Encoding,
}

/// The two encodings the file tools accept and return.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Encoding {
    /// UTF-8 text: the default, and what a human-readable file is.
    #[default]
    Utf8,
    /// Base64, for bytes that are not text.
    Base64,
}

/// The arguments `files.read` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    path: String,
    root: Option<String>,
    /// How to return the bytes: text (the default) or base64.
    #[serde(default)]
    encoding: Encoding,
}

#[cfg(test)]
mod write_baseline_tests {
    //! The `files.write` seam captures the pre-write bytes under the carried transaction's *work*
    //! session, never the terminal session, and a refused write captures nothing.

    use std::fs;
    use std::sync::Arc;

    use serde_json::{json, Map, Value};

    use super::*;
    use crate::capabilities::Ctx;
    use crate::files_baseline::Baselines;
    use crate::test_support::TempDir;

    /// Owns every dependency a [`Ctx`] borrows, so a test can call the real `files.write` arm while
    /// keeping the one store it later asserts against.
    struct CtxFixture {
        _dir: TempDir,
        root: PathBuf,
        data: PathBuf,
        release: crate::config::Release,
        store: crate::store::Store,
        memory: crate::capabilities::memory::Memory,
        terminal: crate::capabilities::terminal::PtyRegistry,
        txns: crate::txns::TxnRegistry,
        browser: crate::capabilities::browser::BrowserRegistry,
        monitor: Arc<crate::capabilities::monitor::MonitorRegistry>,
        runs: Arc<crate::capabilities::runs::Runs>,
        forwards: Arc<crate::capabilities::forward::ForwardRegistry>,
        plugins: Arc<crate::plugins::host::PluginHost>,
        restart: crate::restart::Hook,
        baselines: Baselines,
    }

    impl CtxFixture {
        fn new(label: &str) -> Self {
            let dir = TempDir::new(label);
            let root = dir.join("root");
            let data = dir.join("data");
            let install = dir.join("install");
            fs::create_dir_all(&root).expect("the workspace is creatable");
            fs::create_dir_all(&data).expect("the data dir is creatable");
            fs::create_dir_all(&install).expect("the install dir is creatable");
            let release = crate::config::Release::standalone();
            let store = crate::store::Store::new(&install, &data, release.clone());
            let memory = crate::capabilities::memory::Memory::new(&data);
            let terminal = crate::capabilities::terminal::PtyRegistry::new(
                store.clone(),
                Arc::new(tokio::sync::Mutex::new(())),
                crate::capabilities::terminal::Limits::default(),
            );
            let browser = crate::capabilities::browser::BrowserRegistry::new(&data, &install);
            let monitor = Arc::new(crate::capabilities::monitor::MonitorRegistry::new(&data));
            let runs = Arc::new(crate::capabilities::runs::Runs::new(&data, &root));
            let forwards = Arc::new(crate::capabilities::forward::ForwardRegistry::new(&data));
            let plugins = Arc::new(crate::plugins::host::PluginHost::load(&data));
            Self {
                _dir: dir,
                root,
                data,
                release,
                store,
                memory,
                terminal,
                txns: crate::txns::TxnRegistry::new("test"),
                browser,
                monitor,
                runs,
                forwards,
                plugins,
                restart: crate::restart::none(),
                baselines: Baselines::new(),
            }
        }

        /// `session` is the terminal session; `work_session` is the carried transaction's work
        /// session. They are deliberately different so a test can prove which one keys a baseline.
        fn ctx(&self, session: Option<&str>, work_session: Option<&str>) -> Ctx<'_> {
            Ctx {
                holder: summrise_core::Holder::install(),
                files_root: &self.root,
                files_shared_root: None,
                memory: &self.memory,
                terminal: &self.terminal,
                txns: &self.txns,
                browser: &self.browser,
                session: session.map(str::to_owned),
                work_session: work_session.map(str::to_owned),
                monitor: &self.monitor,
                runs: &self.runs,
                forwards: &self.forwards,
                data_dir: &self.data,
                supervised: false,
                restart: &self.restart,
                bus: None,
                plugins: &self.plugins,
                store: &self.store,
                release_version: &self.release.version,
                baselines: &self.baselines,
            }
        }
    }

    fn write_args(path: &str, content: &str) -> Map<String, Value> {
        json!({ "path": path, "content": content })
            .as_object()
            .expect("a JSON object")
            .clone()
    }

    fn read_args(path: &str) -> Map<String, Value> {
        json!({ "path": path })
            .as_object()
            .expect("a JSON object")
            .clone()
    }

    /// `ToolError` deliberately has no `Debug` (its variants can carry an argument value), so a
    /// test asserts success with a fixed sentence instead of `Result::expect`.
    fn ok(result: Result<String, crate::mcp::ToolError>, label: &str) -> String {
        result.unwrap_or_else(|_| panic!("{label}"))
    }

    #[test]
    fn a_successful_write_records_the_pre_write_bytes_under_its_work_session() {
        let fixture = CtxFixture::new("files-baseline-work-session");
        let path = "notes/todo.txt";
        fs::create_dir(fixture.root.join("notes")).expect("the parent is creatable");
        ok(
            super::call(
                "files.write",
                write_args(path, "old"),
                &fixture.ctx(None, None),
            ),
            "the seed write succeeds",
        );

        let answer = ok(
            super::call(
                "files.write",
                write_args(path, "new"),
                &fixture.ctx(Some("terminal-1"), Some("work-boot-1")),
            ),
            "the write succeeds",
        );
        assert_eq!(answer, json!({ "path": path, "bytes": 3 }).to_string());

        let baseline = fixture
            .baselines
            .get("work-boot-1", path)
            .expect("a baseline under the work session");
        assert_eq!(baseline.bytes, b"old");
        assert!(baseline.existed);
        assert!(!baseline.truncated);
        assert!(
            fixture.baselines.get("terminal-1", path).is_none(),
            "the terminal session is never the attribution key"
        );

        let read = ok(
            super::call("files.read", read_args(path), &fixture.ctx(None, None)),
            "the file still reads",
        );
        assert_eq!(
            read, "new",
            "capturing a baseline never changes the write's bytes"
        );
    }

    #[test]
    fn an_unattributed_write_is_keyed_to_machine() {
        let fixture = CtxFixture::new("files-baseline-machine");
        let path = "notes/todo.txt";
        fs::create_dir(fixture.root.join("notes")).expect("the parent is creatable");
        ok(
            super::call(
                "files.write",
                write_args(path, "old"),
                &fixture.ctx(None, None),
            ),
            "the seed write succeeds",
        );

        ok(
            super::call(
                "files.write",
                write_args(path, "new"),
                &fixture.ctx(Some("terminal-1"), None),
            ),
            "the write succeeds",
        );

        let baseline = fixture
            .baselines
            .get("machine", path)
            .expect("an unattributed write is keyed to the machine");
        assert_eq!(baseline.bytes, b"old");
        assert!(baseline.existed);
        assert!(
            fixture.baselines.get("terminal-1", path).is_none(),
            "a terminal session is not an attribution key"
        );
        assert!(fixture.baselines.get("work-boot-1", path).is_none());
    }

    #[test]
    fn a_refused_write_records_no_baseline() {
        let fixture = CtxFixture::new("files-baseline-refused");
        let path = "missing/todo.txt";
        let error = super::call(
            "files.write",
            write_args(path, "new"),
            &fixture.ctx(Some("terminal-1"), Some("work-boot-1")),
        )
        .expect_err("a write whose parent is absent is refused");
        assert!(matches!(error, crate::mcp::ToolError::Refused(_)));

        assert!(fixture.baselines.get("work-boot-1", path).is_none());
        assert!(fixture.baselines.get("machine", path).is_none());
        assert!(fixture.baselines.get("terminal-1", path).is_none());
    }

    #[test]
    fn an_over_cap_pre_existing_file_gets_a_truncated_baseline() {
        let fixture = CtxFixture::new("files-baseline-over-cap");
        let path = "notes/large.txt";
        fs::create_dir(fixture.root.join("notes")).expect("the parent is creatable");
        // A write in (64 KiB, 1 MiB] is accepted, so this pre-existing file is a reachable case.
        // The baseline must keep a bounded raw prefix of it, never vanish and let a later diff
        // present the file as newly created (T4-G1, review-panel-s4-t2.md:82-94).
        let seed = "A".repeat(BASELINE_MAX_BYTES + 64);
        fs::write(fixture.root.join(path), seed.as_bytes()).expect("the large pre-existing file");

        ok(
            super::call(
                "files.write",
                write_args(path, "new"),
                &fixture.ctx(Some("terminal-1"), Some("work-boot-1")),
            ),
            "the write succeeds",
        );

        let baseline = fixture
            .baselines
            .get("work-boot-1", path)
            .expect("an over-cap pre-existing file still has a baseline");
        assert!(baseline.existed, "the file pre-existed the write");
        assert_eq!(baseline.bytes.len(), BASELINE_MAX_BYTES);
        assert!(
            baseline.truncated,
            "the pre-write prefix is honestly flagged"
        );
        assert_eq!(
            baseline.bytes.as_slice(),
            &seed.as_bytes()[..BASELINE_MAX_BYTES]
        );
    }
}
