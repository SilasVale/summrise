//! Spawn tests for the `console-logic` subcommand (Slice 1 spec §3.2, S0 #03):
//! the argv-ignored quirk and every `--root` position/form, exercised through the
//! real binary. The in-crate tests in `src/console_logic.rs` cover the verdicts.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// base64(gzip(bytes)): the fixture must carry the same shape build.sh inlines.
fn gzip_base64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    use flate2::{write::GzEncoder, Compression};
    use std::io::Write as _;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::best());
    encoder.write_all(bytes).unwrap();
    base64::engine::general_purpose::STANDARD.encode(encoder.finish().unwrap())
}

fn gzip_len(bytes: &[u8]) -> usize {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(gzip_base64(bytes))
        .unwrap()
        .len()
}

fn pass_line() -> String {
    format!(
        "console-logic: ok \u{2014} source dd7df0c1c68d\u{2026}, wasm 4 B, inlined {} B gzip, glue patched\n",
        gzip_len(&[0, 1, 2, 3])
    )
}

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// The same passing fixture tree the in-crate tests build (stamp written from the
/// known-answer double-hash of `x`/`y`, pinned independently in `console_logic.rs`).
fn passing_tree() -> TempRoot {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "summrise-xtask-cl-spawn-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    write(&root, "device/console-logic/Cargo.toml", b"x");
    write(&root, "device/console-logic/src/lib.rs", b"y");
    write(
        &root,
        "device/console-logic/LOGIC_SOURCE.sha256",
        b"dd7df0c1c68df756200648431ccda7ccb529a2e1d1791cd6c68fb250383339e2\n",
    );
    write(
        &root,
        "device/console-page/web/src/wasm/console_logic.js",
        b"throw new Error('pass the wasm bytes to init()');\n",
    );
    write(
        &root,
        "device/console-page/web/src/wasm/console_logic_bg.wasm",
        &[0, 1, 2, 3],
    );
    write(
        &root,
        "device/console-page/web/src/wasm/console_logic_bg.ts",
        format!(
            "export const CONSOLE_LOGIC_WASM_BASE64 =\n  '{}';\n",
            gzip_base64(&[0, 1, 2, 3])
        )
        .as_bytes(),
    );
    TempRoot(root)
}

fn spawn(args: &[String], cwd: &Path) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_summrise-xtask"))
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn assert_pass(args: &[String]) {
    let (code, stdout, stderr) = spawn(args, &std::env::temp_dir());
    assert_eq!(code, 0, "{args:?}");
    assert_eq!(stdout, pass_line(), "{args:?}");
    assert_eq!(stderr, "", "{args:?}");
}

#[test]
fn help_after_subcommand_runs_the_check_not_usage() {
    let tree = passing_tree();
    let root = tree.0.to_string_lossy().into_owned();
    assert_pass(&[
        "console-logic".to_owned(),
        "--root".to_owned(),
        root,
        "--help".to_owned(),
    ]);
}

#[test]
fn junk_args_are_ignored_and_root_equals_form_after_subcommand() {
    let tree = passing_tree();
    let root = tree.0.to_string_lossy().into_owned();
    assert_pass(&[
        "console-logic".to_owned(),
        "--bogus".to_owned(),
        "extra".to_owned(),
        format!("--root={root}"),
    ]);
}

#[test]
fn root_before_subcommand_from_another_cwd() {
    let tree = passing_tree();
    let root = tree.0.to_string_lossy().into_owned();
    assert_pass(&["--root".to_owned(), root, "console-logic".to_owned()]);
}

#[test]
fn submodule_edit_fails_stale_through_the_binary() {
    // Coverage of the widened stamp, end to end: a submodule-only edit the
    // old two-file stamp could not see must now be reported stale. The stamp
    // below is the independent vector for Cargo.toml=b"x", src/lib.rs=b"y",
    // src/ops_time.rs=b"z" (pinned in `console_logic.rs` unit tests).
    let tree = passing_tree();
    write(&tree.0, "device/console-logic/src/ops_time.rs", b"z");
    write(
        &tree.0,
        "device/console-logic/LOGIC_SOURCE.sha256",
        b"8c0c9cc11f7ee1bc9dbb6caeb13cc738f18ee0609f82b7a2c99809bc378d590c\n",
    );
    let root = tree.0.to_string_lossy().into_owned();
    let (code, stdout, stderr) = spawn(
        &[
            "console-logic".to_owned(),
            "--root".to_owned(),
            root.clone(),
        ],
        &std::env::temp_dir(),
    );
    assert_eq!(code, 0);
    assert_eq!(
        stdout,
        format!(
            "console-logic: ok \u{2014} source 8c0c9cc11f7e\u{2026}, wasm 4 B, inlined {} B gzip, glue patched\n",
            gzip_len(&[0, 1, 2, 3])
        )
    );
    assert_eq!(stderr, "");
    write(
        &tree.0,
        "device/console-logic/src/ops_time.rs",
        b"z\n// mutation\n",
    );
    let (code, stdout, stderr) = spawn(
        &["console-logic".to_owned(), "--root".to_owned(), root],
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "console-logic: the crate sources changed after the last build \
         (LOGIC_SOURCE.sha256 is stale)\n  fix: ./device/console-logic/build.sh \
         && git add device/console-logic device/console-page/web/src/wasm\n"
    );
}
