//! Listing: the entry cap, sorting, kinds and internal directory links.

use super::*;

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
    assert!(
        error.to_string().contains("offset"),
        "the refusal names the way through: {error}"
    );
}

#[test]
fn a_page_returns_the_requested_slice_of_the_sorted_directory_and_its_total() {
    let (_dir, root) = rooted("files-list-page");
    let total = MAX_LIST_ENTRIES + 2;
    for index in (0..total).rev() {
        fs::write(root.join(format!("note-{index:04}.txt")), b"x").expect("the fixture entry");
    }

    let first = list_page(&root, Path::new(""), 0).expect("the first page lists");
    assert_eq!(first.total, total);
    assert_eq!(first.entries.len(), MAX_LIST_ENTRIES);
    assert!(
        first
            .entries
            .windows(2)
            .all(|pair| pair[0].name < pair[1].name),
        "each page is sorted by name"
    );

    let tail = list_page(&root, Path::new(""), MAX_LIST_ENTRIES).expect("the tail lists");
    assert_eq!(tail.total, total);
    let names: Vec<&str> = tail
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, ["note-1000.txt", "note-1001.txt"]);

    let past = list_page(&root, Path::new(""), total + 10).expect("a page past the end is empty");
    assert!(past.entries.is_empty());
    assert_eq!(past.total, total);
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
