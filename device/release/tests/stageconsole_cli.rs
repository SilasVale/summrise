//! Golden-corpus parity for `summrise-stage lockstep|render` against the
//! captured `scripts/stage-console-linux.py` outputs. Fixtures live in
//! `tests/fixtures/stageconsole/<case>/`: `args.json` (argv, relative paths),
//! `input/...` sandbox files, `stdout.txt`/`stderr.txt`/`exit` goldens
//! (stderr omitted for traceback-crash cases, whose text is
//! implementation-shaped; exit codes still pinned), and `golden.manifest` /
//! `golden.bundle.*` / `golden.out` expected outputs. Regenerate with
//! `generate_corpus.py`.
//!
//! The bundle's deflate stream is zlib-rs's, not the host C zlib's (pinned
//! deviation, see `stage_console`): the harness compares the decompressed
//! tar and the gzip header/trailer byte-for-byte, not the compressed bytes.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stageconsole")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "summrise-stageconsole-{}-{}",
            std::process::id(),
            tag
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn copy_tree(src: &Path, dst: &Path) {
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            std::fs::create_dir_all(&to).unwrap();
            copy_tree(&from, &to);
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
}

fn arg_value<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == name {
            return args.get(i + 1).map(String::as_str);
        }
        if let Some(value) = args[i].strip_prefix(&format!("{name}=")) {
            return Some(value);
        }
        i += 1;
    }
    None
}

fn run_case(case: &str) {
    let case_dir = fixture_root().join(case);
    let args: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(case_dir.join("args.json")).unwrap())
            .unwrap();
    let dir = TempDir::new(case);
    // Cases with no sandbox inputs (e.g. render_missing_template) have no
    // tracked input/ directory -- git does not record empty directories.
    let input_dir = case_dir.join("input");
    if input_dir.is_dir() {
        copy_tree(&input_dir, &dir.path);
    }
    let out = Command::new(env!("CARGO_BIN_EXE_summrise-stage"))
        .args(&args)
        .current_dir(&dir.path)
        .output()
        .expect("run summrise-stage");
    let assert_file = |golden: &str, got: &[u8]| {
        let want = std::fs::read(case_dir.join(golden))
            .unwrap_or_else(|e| panic!("{case} read {golden}: {e}"));
        assert_eq!(got, want.as_slice(), "{case} {golden}");
    };
    let want_exit: i32 = std::fs::read_to_string(case_dir.join("exit"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(out.status.code(), Some(want_exit), "{case} exit");
    assert_file("stdout.txt", &out.stdout);
    if case_dir.join("stderr.txt").exists() {
        assert_file("stderr.txt", &out.stderr);
    }
    // Outputs: present exactly when a golden exists (refusals write nothing;
    // the bundle-parent-missing crash still leaves the manifest behind).
    if let Some(rel) = arg_value(&args, "--manifest") {
        let produced = dir.path.join(rel);
        if case_dir.join("golden.manifest").exists() {
            let data = std::fs::read(&produced).unwrap();
            assert_file("golden.manifest", &data);
        } else {
            assert!(!produced.exists(), "{case}: manifest written unexpectedly");
        }
    }
    if let Some(rel) = arg_value(&args, "--bundle") {
        let produced = dir.path.join(rel);
        if case_dir.join("golden.bundle.tar").exists() {
            let raw = std::fs::read(&produced).unwrap();
            assert_file("golden.bundle.gzheader", &raw[..10]);
            assert_file("golden.bundle.gztrailer", &raw[raw.len() - 8..]);
            let mut tar = Vec::new();
            flate2::read::GzDecoder::new(&raw[..])
                .read_to_end(&mut tar)
                .unwrap();
            assert_file("golden.bundle.tar", &tar);
        } else {
            assert!(!produced.exists(), "{case}: bundle written unexpectedly");
        }
    }
    if let Some(rel) = arg_value(&args, "--out") {
        let produced = dir.path.join(rel);
        if case_dir.join("golden.out").exists() {
            let data = std::fs::read(&produced).unwrap();
            assert_file("golden.out", &data);
        } else {
            assert!(!produced.exists(), "{case}: out written unexpectedly");
        }
    }
}

/// The captured Python corpus, pinned by name: a `>=` count floor let cases
/// disappear silently (29 could shrink to 25 and the rest still passed).
const EXPECTED_CORPUS: [&str; 29] = [
    "lockstep_bundle_parent_missing",
    "lockstep_exe_is_dir",
    "lockstep_exe_missing",
    "lockstep_icon_arg_missing",
    "lockstep_icon_not_embedded",
    "lockstep_index_not_embedded",
    "lockstep_manifest_parent_missing",
    "lockstep_missing_index",
    "lockstep_missing_index_dotslash",
    "lockstep_no_icon",
    "lockstep_ok",
    "lockstep_ok_icon_fallback",
    "lockstep_ok_page_icon_preferred",
    "lockstep_unicode_exe_name",
    "lockstep_version_empty_component",
    "lockstep_version_no_dot",
    "lockstep_version_not_in_exe",
    "lockstep_version_trailing_dot",
    "render_bad_set_empty_key",
    "render_bad_set_no_equals",
    "render_bad_set_quote_repr",
    "render_crlf",
    "render_leftover_out_display_raw",
    "render_leftover_sorted",
    "render_missing_template",
    "render_ok",
    "render_ok_no_set",
    "render_set_empty_value",
    "render_template_is_dir",
];

#[test]
fn corpus_matches_python_golden() {
    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(fixture_root()).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && path.join("args.json").exists() {
            names.push(path.file_name().unwrap().to_str().unwrap().to_string());
        }
    }
    names.sort();
    assert_eq!(names, EXPECTED_CORPUS, "corpus set drifted");
    for name in &names {
        run_case(name);
    }
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_summrise-stage"))
        .args(args)
        .output()
        .expect("run summrise-stage")
}

#[test]
fn cli_usage_and_help_exit_codes() {
    for args in [
        &["lockstep"][..],
        &["render"][..],
        &["lockstep", "--exe", "x"][..],
        &["lockstep", "--bogus", "x"][..],
        &["lockstep", "--ex", "x"][..],
        &["render", "--template"][..],
        &["render", "--out", "x", "positional"][..],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?} stdout not empty");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("usage: summrise-stage"),
            "{args:?} stderr lacks usage: {:?}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    for sub in ["lockstep", "render"] {
        for help in ["-h", "--help"] {
            let out = run(&[sub, help]);
            assert_eq!(out.status.code(), Some(0), "{sub} {help}");
            assert!(!out.stdout.is_empty(), "{sub} {help} stdout empty");
            assert!(out.stderr.is_empty(), "{sub} {help} stderr not empty");
        }
    }
}

#[test]
fn repeated_option_last_wins() {
    // argparse keeps the last occurrence of a single-value option.
    let dir = TempDir::new("last-wins");
    std::fs::create_dir_all(dir.path.join("pages")).unwrap();
    std::fs::write(dir.path.join("pages/index.html"), b"IDX").unwrap();
    std::fs::write(dir.path.join("pages/icon.png"), b"ICO").unwrap();
    std::fs::write(dir.path.join("exe.bin"), b"EXE 1.2.3 ICO IDX").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_summrise-stage"))
        .args([
            "lockstep",
            "--exe",
            "missing.bin",
            "--exe",
            "exe.bin",
            "--page-dir",
            "pages",
            "--version",
            "9.9.9",
            "--version",
            "1.2.3",
            "--manifest",
            "m.json",
            "--bundle",
            "b.tgz",
        ])
        .current_dir(&dir.path)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.path.join("m.json").exists());
}
