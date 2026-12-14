//! Reading and previewing: caps, UTF-8 windows and the read containment rules.

use super::*;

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
    let name =
        read_preview(&root, Path::new(non_utf8), 1024).expect_err("a non-UTF-8 name is refused");
    let escape =
        read_preview(&root, Path::new("escape"), 1024).expect_err("an escaping symlink is refused");
    let directory =
        read_preview(&root, Path::new("directory"), 1024).expect_err("a directory is not a file");
    let missing =
        read_preview(&root, Path::new("absent.txt"), 1024).expect_err("a missing file is refused");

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
