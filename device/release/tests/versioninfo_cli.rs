//! Golden-corpus parity for `summrise-stage check-versioninfo` against the
//! captured `scripts/check-windows-versioninfo.py` outputs (Task 0 in
//! r48-py-slice1-detail §5). Fixtures live in `tests/fixtures/versioninfo/`:
//! `<name>.bin` + `<name>.args.json` (argv, relative paths) + `<name>.stdout.txt`
//! / `<name>.stderr.txt` / `<name>.exit`. Regenerate with `generate_corpus.py`.
//!
//! Exit codes are asserted for every case; help/usage *text* is a pinned
//! deviation (P-40), so only codes (and that usage goes to stderr) are checked.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/versioninfo")
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_summrise-stage"))
        .args(args)
        .current_dir(fixture_dir())
        .output()
        .expect("run summrise-stage")
}

fn golden(name: &str, suffix: &str) -> Vec<u8> {
    std::fs::read(fixture_dir().join(format!("{name}.{suffix}")))
        .unwrap_or_else(|e| panic!("read golden {name}.{suffix}: {e}"))
}

fn assert_golden(name: &str, args: &[&str]) {
    let mut full: Vec<&str> = vec!["check-versioninfo"];
    full.extend_from_slice(args);
    let out = run(&full);
    assert_eq!(out.stdout, golden(name, "stdout.txt"), "{name} stdout");
    assert_eq!(out.stderr, golden(name, "stderr.txt"), "{name} stderr");
    let want_exit: i32 = String::from_utf8_lossy(&golden(name, "exit"))
        .trim()
        .parse()
        .unwrap();
    assert_eq!(out.status.code(), Some(want_exit), "{name} exit");
}

fn args_json(name: &str) -> Vec<String> {
    let text = std::fs::read_to_string(fixture_dir().join(format!("{name}.args.json")))
        .unwrap_or_else(|e| panic!("read args {name}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse args {name}: {e}"))
}

/// Every `<name>.bin` fixture replays its captured Python argv and must
/// reproduce stdout/stderr/exit byte-for-byte.
#[test]
fn corpus_matches_python_golden() {
    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(fixture_dir()).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "bin") {
            names.push(path.file_stem().unwrap().to_str().unwrap().to_string());
        }
    }
    names.sort();
    assert!(names.len() >= 30, "corpus unexpectedly small: {names:?}");
    for name in &names {
        let args_owned = args_json(name);
        let args: Vec<&str> = args_owned.iter().map(String::as_str).collect();
        assert_golden(name, &args);
    }
}

#[test]
fn multiple_files_first_failure_aborts() {
    assert_golden(
        "multi_file_pass_then_fail",
        &["valid_pe32.bin", "missing_mz.bin", "valid_pe32.bin"],
    );
}

#[test]
fn missing_file_ennoent_format() {
    assert_golden("missing_file", &["no_such_file.bin"]);
}

#[test]
fn is_a_directory_format() {
    assert_golden("dir_as_pe", &["."]);
}

#[test]
fn expect_equals_form_and_last_wins() {
    assert_golden(
        "expect_equals_last_wins",
        &["--expect=8.8.8.8", "valid_pe32.bin", "--expect", "2.0.48.0"],
    );
}

#[test]
fn help_exit_0_pinned() {
    for args in [
        &["check-versioninfo", "--help"][..],
        &["check-versioninfo", "-h"][..],
        &["--help"][..],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(!out.stdout.is_empty(), "{args:?} stdout empty");
        assert!(out.stderr.is_empty(), "{args:?} stderr not empty");
    }
}

#[test]
fn usage_error_exit_2_pinned() {
    for args in [
        &["check-versioninfo"][..],
        &["check-versioninfo", "--bogus", "valid_pe32.bin"][..],
        &["check-versioninfo", "--exp", "1.0.0.0", "valid_pe32.bin"][..],
        &["check-versioninfo", "--expect"][..],
        &[][..],
        &["bogus-subcommand"][..],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?} stdout not empty");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("usage: summrise-stage"),
            "{args:?} stderr lacks usage line: {:?}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
