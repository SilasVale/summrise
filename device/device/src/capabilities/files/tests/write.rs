//! Writing: replace-not-follow, caps, missing parents and escaping symlinks.

use super::*;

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
