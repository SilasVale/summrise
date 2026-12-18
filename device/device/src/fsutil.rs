//! A temporary-file discipline that a pre-planted name cannot redirect (NEW-8).
//!
//! Every atomic write in this crate lands in a sibling first and is renamed into place. The sibling
//! used to be `<name>.tmp`: a principal with write access to the directory could plant a symlink at
//! that predictable name, and `File::create` would follow it, writing the verified release bytes (or
//! the state document) through the link to another file. The temporary now has a random suffix and
//! is opened with `create_new`, so a planted file can never be the one written through; the worst
//! case is one retry under a different name.

use std::collections::hash_map::RandomState;
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::path::{Path, PathBuf};

/// Create a brand-new temporary file beside `path`, returning its path and open handle.
///
/// The name keeps the destination's name so a leftover in a directory is attributable, but its
/// unpredictable middle makes guessing it impossible. `create_new` is the enforcement: even an exact
/// match fails with `AlreadyExists` and the loop retries, so the write can never land in a file this
/// process did not create.
pub(crate) fn create_new_sibling(path: &Path) -> io::Result<(PathBuf, File)> {
    create_new_sibling_with(path, false)
}

/// Create a brand-new temporary file beside `path`, owner-only from the instant it exists.
///
/// A token or a key is a credential even while it still carries its temporary name: the mode is set
/// at `open`, not after, so there is no window in which another user can read the bytes. The umask
/// may narrow 0600 and never widen it.
pub(crate) fn create_new_sibling_private(path: &Path) -> io::Result<(PathBuf, File)> {
    create_new_sibling_with(path, true)
}

/// Create `directory` and, on Unix, make it owner-only.
///
/// **THIS IS THE UNIX HALF OF THE PROTECTION WINDOWS GETS FROM THE INSTALLER.** `launch/src/win.rs`
/// calls `winsec::protect_dir` on `<data>` before any credential is written there, and its comment
/// says why: on Windows a file's protection is its parent's inheritable ACEs, so the directory is
/// what protects the files. Unix has the same fact with a different mechanism — a file created in a
/// `0700` directory is still `0644` by umask, so a directory that others may TRAVERSE is not a
/// directory that protects anything: `memory.jsonl`, `events.jsonl` and `state.json` are all
/// world-readable there, and the first of those holds whatever a session asked the device to
/// remember.
///
/// It is idempotent and it does not raise a mode: a directory the operator deliberately opened wider
/// keeps that mode, because narrowing somebody else's decision is not this function's job — a mode of
/// `0755` on a box with one user is a legitimate choice, and the only thing to fix is the state a
/// fresh install starts in. `0700` is applied only when the directory is CREATED here.
pub(crate) fn create_private_dir(directory: &Path) -> io::Result<()> {
    if directory.is_dir() {
        return Ok(());
    }
    // `create_dir_all` applies the umask to every intermediate directory, so narrowing only the
    // leaf would leave e.g. `<data>/group-hostless` at 0755 while `<data>/group-hostless/v1` is
    // 0700. Walk up to the first existing ancestor and create each missing component privately;
    // an existing ancestor keeps its mode (deliberately widened directories are not narrowed).
    let mut missing: Vec<&Path> = Vec::new();
    let mut cursor = Some(directory);
    while let Some(current) = cursor {
        if current.as_os_str().is_empty() {
            break;
        }
        match fs::metadata(current) {
            Ok(metadata) => {
                if !metadata.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{} exists and is not a directory", current.display()),
                    ));
                }
                break;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(current);
                cursor = current.parent();
            }
            Err(error) => return Err(error),
        }
    }
    for dir in missing.into_iter().rev() {
        let created = match fs::create_dir(dir) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => false,
            Err(error) => return Err(error),
        };
        if created {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = fs::metadata(dir)?.permissions();
                if permissions.mode() & 0o777 != 0o700 {
                    permissions.set_mode(0o700);
                    fs::set_permissions(dir, permissions)?;
                }
            }
        }
    }
    Ok(())
}

/// Create a brand-new directory at a random sibling of `path`, returning its path.
///
/// A version directory is built under a temporary name and renamed into place once both of its
/// files are written; the same unpredictable middle and the same `AlreadyExists` retry keep a
/// planted directory from being the one built into.
pub(crate) fn create_new_dir(path: &Path) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} has no file name", path.display()),
            )
        })?
        .to_string_lossy()
        .into_owned();
    for _ in 0..16 {
        let nonce = RandomState::new().build_hasher().finish();
        let temporary = path.with_file_name(format!(".{name}.{nonce:016x}.tmp"));
        match fs::create_dir(&temporary) {
            Ok(()) => return Ok(temporary),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "cannot create a temporary directory beside {} after 16 attempts",
            path.display()
        ),
    ))
}

fn create_new_sibling_with(path: &Path, private: bool) -> io::Result<(PathBuf, File)> {
    let name = path
        .file_name()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} has no file name", path.display()),
            )
        })?
        .to_string_lossy()
        .into_owned();
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    for _ in 0..16 {
        // `RandomState` is seeded from OS entropy per hasher, so the nonce is not derivable from the
        // clock or the pid; the retry loop covers the (astronomically unlikely) collision.
        let nonce = RandomState::new().build_hasher().finish();
        let temporary = path.with_file_name(format!(".{name}.{nonce:016x}.tmp"));
        match options.open(&temporary) {
            Ok(file) => return Ok((temporary, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "cannot create a temporary file beside {} after 16 attempts",
            path.display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    //! The sibling-and-rename discipline's own contract. Callers (state, memory, files, forward)
    //! rely on these primitives so that a committed file is either the old bytes or the new ones —
    //! never a half-written document and never a file a planted name redirected.
    //!
    //! Every test here was checked in both directions: with the production primitive restored to the
    //! mode/name it replaced, it went FAILED with the assertion below; with the current code, GREEN.

    use super::*;
    use crate::test_support::TempDir;
    use std::io::Write;

    /// Commit a payload the way callers do: stage in a brand-new sibling, then rename. The only
    /// behavior under test is fsutil's staging primitive; the two lines around it are the callers'
    /// convention, repeated here so a failure in staging is visible at the rename boundary.
    fn stage_and_commit(path: &Path, bytes: &[u8]) -> io::Result<()> {
        let (temporary, mut file) = create_new_sibling(path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    }

    #[test]
    fn the_sibling_rename_writes_and_replaces_a_document_without_leftovers() {
        let dir = TempDir::new("fsutil-replace");
        let path = dir.join("state.json");

        // Two writers that stage before either commits must land in two DIFFERENT siblings. A
        // predictable staging name would collide here (or overwrite the first writer's bytes).
        let (first_stage, mut first_file) =
            create_new_sibling(&path).expect("the first writer stages");
        first_file
            .write_all(b"first staged")
            .expect("the first staging write succeeds");
        let (second_stage, _second_file) =
            create_new_sibling(&path).expect("the second writer stages");
        assert_ne!(
            first_stage, second_stage,
            "simultaneous staging sessions get distinct siblings"
        );
        assert!(first_stage.exists(), "the first sibling still exists");
        drop(first_file);
        drop(_second_file);
        // Clean up both staging siblings; the commit below starts from a clean directory so its
        // leftovers assertion measures the commit alone.
        fs::remove_file(&first_stage).expect("the first sibling is removable");
        fs::remove_file(&second_stage).expect("the second sibling is removable");

        stage_and_commit(&path, b"first").expect("the first document is committed");
        assert_eq!(
            fs::read(&path).expect("the document is readable"),
            b"first",
            "the rename commits the staged bytes"
        );

        stage_and_commit(&path, b"replacement").expect("the replacement is committed");
        assert_eq!(
            fs::read(&path).expect("the replacement is readable"),
            b"replacement",
            "a second commit replaces the whole document"
        );

        let leftovers: Vec<_> = fs::read_dir(dir.as_ref())
            .expect("the directory is readable")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "each commit renames its sibling away, no temporary is left: {leftovers:?}"
        );
    }

    #[test]
    fn an_uncommitted_staging_failure_leaves_the_previous_document_intact() {
        let dir = TempDir::new("fsutil-half");
        let path = dir.join("state.json");
        fs::write(&path, b"the committed document").expect("the fixture document is written");
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            let metadata = fs::metadata(&path).expect("the fixture is inspectable");
            (metadata.ino(), metadata.dev())
        };

        // Stage a brand-new sibling and fail before the rename: this is the exact window a crash or
        // a write error occupies. The destination must still be the old, complete document.
        let (temporary, mut file) =
            create_new_sibling(&path).expect("a fresh staging sibling is available");
        file.write_all(b"half a document")
            .expect("the staging write itself succeeds");
        file.sync_all().expect("the staging flush succeeds");
        drop(file);
        drop(temporary);

        assert_eq!(
            fs::read(&path).expect("the document is still readable"),
            b"the committed document",
            "an unfinished staging write cannot be mistaken for the document"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let metadata = fs::metadata(&path).expect("the document is inspectable");
            assert_eq!(
                (metadata.ino(), metadata.dev()),
                identity,
                "the original document file is intact, not overwritten in place"
            );
        }
        let staged: Vec<_> = fs::read_dir(dir.as_ref())
            .expect("the directory is readable")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert_eq!(
            staged.len(),
            1,
            "the abandoned sibling stays a sibling; it is never renamed over the document: {staged:?}"
        );
        assert!(
            fs::read(dir.as_ref().join(&staged[0])).is_ok(),
            "the abandoned sibling exists under its own name"
        );
    }

    #[test]
    fn a_planted_sibling_is_never_written_through() {
        let dir = TempDir::new("fsutil-planted");
        let destination = dir.join("release.json");
        // The predictable names an attacker could plant, old and new: `<name>.tmp` was the original
        // convention; the fixed form keeps the destination's name but adds an unpredictable nonce.
        let planted_old = dir.join("release.json.tmp");
        let planted_nonce = dir.join(".release.json.deadbeefdeadbeef.tmp");
        for planted in [&planted_old, &planted_nonce] {
            fs::write(planted, b"planted").expect("the fixture planted file is written");
        }

        let (created, mut file) =
            create_new_sibling(&destination).expect("a planted name cannot block staging for good");
        assert_ne!(
            created, planted_old,
            "staging never opens the predictable `<name>.tmp`"
        );
        assert_ne!(
            created, planted_nonce,
            "staging never opens a guessed nonce"
        );

        file.write_all(b"new bytes")
            .expect("the fresh sibling is writable");
        drop(file);
        for planted in [&planted_old, &planted_nonce] {
            assert_eq!(
                fs::read(planted).expect("the planted file still exists"),
                b"planted",
                "a pre-existing sibling is untouched: {}",
                planted.display()
            );
        }
        assert_eq!(
            fs::read(&created).expect("the fresh sibling holds the staged bytes"),
            b"new bytes",
            "the bytes went to the created sibling"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_private_sibling_is_owner_only_from_the_moment_it_exists() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("fsutil-private");
        let path = dir.join("token.json");
        let (temporary, file) =
            create_new_sibling_private(&path).expect("a private sibling is created");
        let mode = file
            .metadata()
            .expect("the staged handle is inspectable")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "a credential is owner-only at open time, not after the write: {mode:o}"
        );
        drop(file);

        // The rename carries the mode: callers rely on the destination inheriting it.
        fs::rename(&temporary, &path).expect("the private sibling is renamed into place");
        let mode = fs::metadata(&path)
            .expect("the destination exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "the committed credential stays owner-only: {mode:o}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_fresh_protected_directory_is_0700_and_an_existing_one_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("fsutil-dir-mode");
        let data = dir.join("data");
        create_private_dir(&data).expect("the protected directory is created");
        let mode = fs::metadata(&data)
            .expect("the protected directory exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "fresh protected data is owner-only: {mode:o}");

        // Idempotent: a second call must never narrow a mode the operator chose.
        fs::set_permissions(&data, fs::Permissions::from_mode(0o755))
            .expect("the test widens the directory");
        create_private_dir(&data).expect("the existing directory is accepted");
        let mode = fs::metadata(&data)
            .expect("the directory still exists")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o755,
            "an existing directory keeps its mode: {mode:o}"
        );

        // A nested path is protected at the leaf too, not just at its first component.
        let nested = dir.join("a/b/c");
        create_private_dir(&nested).expect("the nested directory is created");
        // Every component created here is owner-only, not just the leaf (a 0755 intermediate
        // would make the state directory traversable and fail a later owner-only load check).
        for component in [dir.join("a"), dir.join("a/b"), nested.clone()] {
            let mode = fs::metadata(&component)
                .expect("the nested directory exists")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(
                mode,
                0o700,
                "a newly created nested directory is owner-only ({}): {mode:o}",
                component.display()
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_temporary_directory_is_created_as_a_new_sibling() {
        let dir = TempDir::new("fsutil-dir-sibling");
        let version = dir.join("v3.2.1");
        fs::create_dir(&version).expect("the fixture destination exists");

        let temporary = create_new_dir(&version).expect("a temporary directory is created");
        assert_ne!(
            temporary, version,
            "the temporary is a sibling, not the destination"
        );
        assert!(
            temporary.starts_with(dir.as_ref()),
            "the temporary lives beside the destination"
        );
        assert!(temporary.is_dir(), "the temporary directory exists");
        assert!(
            !temporary
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains("v3.2.1.tmp"),
            "the predictable old name is gone: {}",
            temporary.display()
        );

        // The commit is a rename; callers rely on it replacing the version directory wholesale.
        fs::rename(&temporary, &version).expect("the version directory is committed");
        assert!(version.is_dir(), "the committed version directory exists");
    }
}
