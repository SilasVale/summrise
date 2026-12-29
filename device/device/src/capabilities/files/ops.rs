//! The filesystem operations behind the tools: list, read, preview, write and mkdir.
//!
//! Extracted from `files.rs`. The parent re-exports the public operations and imports the
//! rest, so the tool surface and the tests keep the same paths.

use super::*;

/// List `rel` (a directory relative to `root`), sorted by name, at most [`MAX_LIST_ENTRIES`].
///
/// A directory with more entries is [`FilesError::TooManyEntries`], not a truncated list: a client
/// cannot tell a capped prefix from the whole directory, so the cap is an error it can act on.
pub fn list(root: &Path, rel: &Path) -> Result<Vec<Entry>, FilesError> {
    let (mut entries, truncated) = collect_entries(root, rel, Some(MAX_LIST_ENTRIES))?;
    if truncated {
        return Err(FilesError::TooManyEntries {
            max: MAX_LIST_ENTRIES,
        });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

/// One page of the name-sorted entries under `rel`, with the directory's total count.
///
/// Unlike [`list`], a directory over [`MAX_LIST_ENTRIES`] is not a refusal: the page holds the
/// entries at `offset..offset + MAX_LIST_ENTRIES`. An offset past the end is an empty page (the
/// total still says how many entries exist).
pub fn list_page(root: &Path, rel: &Path, offset: usize) -> Result<ListPage, FilesError> {
    let (mut entries, _) = collect_entries(root, rel, None)?;
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    let total = entries.len();
    let entries = entries
        .into_iter()
        .skip(offset)
        .take(MAX_LIST_ENTRIES)
        .collect();
    Ok(ListPage { entries, total })
}

/// Enumerate one directory under the capability's path rules.
///
/// `limit` bounds how many entries are read; when a further entry exists past `limit`, the flag is
/// true and the caller decides whether that is a refusal ([`list`]) or an unbounded page scan.
fn collect_entries(
    root: &Path,
    rel: &Path,
    limit: Option<usize>,
) -> Result<(Vec<Entry>, bool), FilesError> {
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

    let mut entries: Vec<Entry> = Vec::new();
    for entry in directory.entries().map_err(FilesError::Io)? {
        if let Some(limit) = limit {
            if entries.len() >= limit {
                return Ok((entries, true));
            }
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
    Ok((entries, false))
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
pub(super) fn read_baseline_prefix(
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
