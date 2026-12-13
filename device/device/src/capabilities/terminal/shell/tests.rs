use super::*;

#[test]
fn an_empty_shell_names_the_platform_default() {
    // A pure test: the default program is the platform's, and spawning it would only add an
    // environment assumption (a runner without `bash`) to a rule about argument resolution.
    assert_eq!(resolve_shell(None), default_shell());
    assert_eq!(resolve_shell(Some("")), default_shell());
    assert_eq!(resolve_shell(Some("/bin/sh")), "/bin/sh");
}

#[test]
fn a_size_of_zero_or_beyond_the_cap_is_refused() {
    for (rows, cols) in [
        (0, 80),
        (24, 0),
        (MAX_DIMENSION + 1, 80),
        (24, MAX_DIMENSION + 1),
    ] {
        let error = validate_size(rows, cols).expect_err("that size is outside the cap");
        assert!(
            matches!(error, PtyError::InvalidSize { .. }),
            "{rows}x{cols}: {error:?}"
        );
    }
    validate_size(1, 1).expect("the smallest terminal is legal");
    validate_size(MAX_DIMENSION, MAX_DIMENSION).expect("the largest terminal is legal");
}

#[test]
fn the_shell_fallback_finds_the_first_candidate_that_exists() {
    let root = std::env::temp_dir().join(format!("summrise-shell-{}", std::process::id()));
    let first = root.join("first");
    let second = root.join("second");
    std::fs::create_dir_all(&first).expect("first");
    std::fs::create_dir_all(&second).expect("second");
    std::fs::write(second.join("powershell.exe"), b"stub").expect("stub");
    let directories = [first.clone(), second.clone()];

    assert_eq!(
        find_program("powershell.exe", &directories, &[".exe", ""]),
        Some(second.join("powershell.exe")),
        "a shell that exists in a later directory is found"
    );
    assert_eq!(
        find_program("pwsh.exe", &directories, &[".exe", ""]),
        None,
        "a shell that exists nowhere is not invented"
    );

    // A name that already carries its extension is not given a second one.
    assert_eq!(
        find_program("powershell.exe", &directories, &[".exe"]),
        Some(second.join("powershell.exe"))
    );

    // A path is checked as given, not searched for.
    assert_eq!(
        find_program(
            &second.join("powershell.exe").to_string_lossy(),
            &[],
            &[".exe"]
        ),
        Some(second.join("powershell.exe"))
    );
    std::fs::remove_dir_all(&root).expect("cleanup");
}
