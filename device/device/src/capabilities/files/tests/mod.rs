//! The filesystem capability's tests, grouped by the surface they exercise.

mod list;
mod mkdir;
mod path;
mod read;
mod spelling;
mod write;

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
