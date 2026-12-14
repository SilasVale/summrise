//! The Windows alternate-spelling check (8.3 aliases, trailing dots).

#[cfg(windows)]
use super::*;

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
