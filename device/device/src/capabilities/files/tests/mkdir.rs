//! Creating directories: exactly one level, never over an existing entry.

use super::*;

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
        let error =
            mkdir(&root, Path::new(existing)).expect_err("mkdir never replaces an existing entry");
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
