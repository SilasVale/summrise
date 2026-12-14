//! The refusals every operation shares: `..`, absolute and non-UTF-8 paths, escaping symlinks.

use super::*;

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
