//! Spawn tests for the `activity-contract` subcommand (Checks slice 5):
//! the argv-ignored quirk, every `--root` position/form, the normative
//! missing-surface read order, and mutation parity, exercised through
//! the real binary against copied trees.
//!
//! T-S2 parity method (chosen, per the brief's either/or): function-level
//! hard-coded expectation strings. The node checker cannot address a
//! copied tree (its paths are script-relative), so each mutation's
//! expected stderr below is the exact single line the source semantics
//! produce — cross-checked against `scripts/check-activity-contract.mjs`
//! during development — with the C-S5-1/C-S5-2 deviations honoured
//! (relative IO paths, serde JSON tails pinned by shell only).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const PASS_LINE: &str =
    "activity contract: 11 fixtures, 14 tool verbs, and production imports passed\n";

const REQUIRED_VERBS: [(&str, &str); 14] = [
    ("runs.exec", "run a command"),
    ("runs.list", "list runs"),
    ("runs.get", "read a run"),
    ("runs.status", "check a run's status"),
    ("forward.add", "add a forward rule"),
    ("forward.remove", "remove a forward rule"),
    ("forward.list", "list forward rules"),
    ("monitor.add", "watch an endpoint"),
    ("monitor.remove", "stop watching an endpoint"),
    ("monitor.list", "list watches"),
    ("monitor.probe", "probe an endpoint"),
    ("monitor.status", "read a watch's status"),
    ("screen.capture", "look at the screen"),
    ("state.get", "read device state"),
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_root(tag: &str) -> TempRoot {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "summrise-xtask-ac-spawn-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    TempRoot(root)
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn copy_recursive(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    for entry in std::fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let target = dst.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_recursive(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn stub_source() -> String {
    stub_source_with(&REQUIRED_VERBS)
}

fn stub_source_with(pairs: &[(&str, &str)]) -> String {
    let mut source = String::from("fn tool_verb(tool: &str) -> &'static str { match tool { ");
    for (tool, verb) in pairs {
        source.push_str(&format!("\"{tool}\" => \"{verb}\", "));
    }
    source.push_str("_ => \"\" } }\n");
    source
}

/// A temp root holding a full copy of `device/activity-contract/v1`
/// plus a minimal passing production-source stub.
fn copied_tree(tag: &str) -> TempRoot {
    let root = temp_root(tag);
    copy_recursive(
        &repo_root().join("device/activity-contract/v1"),
        &root.0.join("device/activity-contract/v1"),
    );
    write(
        &root.0,
        "device/device/src/activity_contract.rs",
        stub_source().as_bytes(),
    );
    root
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

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_string()).collect()
}

fn assert_pass(args: &[String]) {
    let (code, stdout, stderr) = spawn(args, &std::env::temp_dir());
    assert_eq!(code, 0, "{args:?}");
    assert_eq!(stdout, PASS_LINE, "{args:?}");
    assert_eq!(stderr, "", "{args:?}");
}

fn load_json(path: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(path).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn write_json(path: &Path, value: &serde_json::Value) {
    std::fs::write(path, serde_json::to_string(value).unwrap()).unwrap();
}

fn mutate_file(root: &Path, rel: &str, mutate: impl FnOnce(&mut serde_json::Value)) {
    let path = root.join(rel);
    let mut value = load_json(&path);
    mutate(&mut value);
    write_json(&path, &value);
}

#[test]
fn s1_canonical_default_root_exact_success_line() {
    assert_pass(&argv(&["activity-contract"]));
}

#[test]
fn s1_canonical_copied_tree_exact_success_line() {
    let tree = copied_tree("s1-copy");
    assert_pass(&argv(&[
        "--root",
        tree.0.to_str().unwrap(),
        "activity-contract",
    ]));
}

#[test]
fn s2_projection_cross_mutation_exact_stderr() {
    let tree = copied_tree("s2-projection");
    mutate_file(
        &tree.0,
        "device/activity-contract/v1/fixtures/workspace-running-update.json",
        |fixture| {
            fixture["time_labels"]["1700000000000"]["time"] =
                serde_json::Value::String("00:00:00".into());
        },
    );
    let (code, stdout, stderr) = spawn(
        &argv(&["--root", tree.0.to_str().unwrap(), "activity-contract"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "activity contract: workspace-running-update.json: \
         $.expected.events[0].time: does not match its fixed time label\n"
    );
}

#[test]
fn s2_schema_mutation_exact_stderr() {
    let tree = copied_tree("s2-schema");
    mutate_file(
        &tree.0,
        "device/activity-contract/v1/fixtures/workspace-browser-refused.json",
        |fixture| fixture["schema_version"] = serde_json::json!(2),
    );
    let (code, stdout, stderr) = spawn(
        &argv(&["--root", tree.0.to_str().unwrap(), "activity-contract"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "activity contract: workspace-browser-refused.json: \
         $.schema_version: expected const 1\n"
    );
}

#[test]
fn s2_manifest_mutation_exact_stderr() {
    let tree = copied_tree("s2-manifest");
    mutate_file(
        &tree.0,
        "device/activity-contract/v1/fixtures/manifest.json",
        |manifest| manifest["schema_version"] = serde_json::json!(2),
    );
    let (code, stdout, stderr) = spawn(
        &argv(&["--root", tree.0.to_str().unwrap(), "activity-contract"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "activity contract: manifest.schema_version: expected schema version 1\n"
    );
}

#[test]
fn s2_verb_parity_mutation_exact_stderr() {
    let tree = copied_tree("s2-verb");
    let mut pairs: Vec<(&str, &str)> = REQUIRED_VERBS.to_vec();
    pairs[0] = ("runs.exec", "run something");
    write(
        &tree.0,
        "device/device/src/activity_contract.rs",
        stub_source_with(&pairs).as_bytes(),
    );
    let (code, stdout, stderr) = spawn(
        &argv(&["--root", tree.0.to_str().unwrap(), "activity-contract"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "activity contract: activity_contract.rs: \
         tool_verb 'runs.exec' must be 'run a command'\n"
    );
}

#[test]
fn s3_args_are_ignored_like_the_mjs_main() {
    for extra in [&["--help"][..], &["--bogus", "x"][..], &["-h"][..]] {
        let mut args = argv(&["activity-contract"]);
        args.extend(extra.iter().map(|part| (*part).to_string()));
        assert_pass(&args);
    }
    // Junk after an explicit root still runs the same check.
    let tree = copied_tree("s3-junk");
    assert_pass(&argv(&[
        "activity-contract",
        "--root",
        tree.0.to_str().unwrap(),
        "--bogus",
        "x",
    ]));
}

#[test]
fn s4_root_position_and_form_matrix() {
    let tree = copied_tree("s4-matrix");
    let root = tree.0.to_str().unwrap();
    let root_eq = format!("--root={root}");
    for args in [
        argv(&["--root", root, "activity-contract"]),
        argv(&["activity-contract", "--root", root]),
        argv(&[&root_eq, "activity-contract"]),
        argv(&["activity-contract", &root_eq]),
        // Last --root wins, in both directions.
        argv(&[
            "--root",
            "/nonexistent-ac-root",
            "activity-contract",
            "--root",
            root,
        ]),
    ] {
        assert_pass(&args);
    }
    // A trailing bad root wins over an earlier good one: the source
    // read fails first, with the C-S5-1 relative-path tail.
    let (code, stdout, stderr) = spawn(
        &argv(&[
            "--root",
            root,
            "activity-contract",
            "--root",
            "/nonexistent-ac-root",
        ]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("activity contract: device/device/src/activity_contract.rs: "),
        "{stderr}"
    );
    // `--root` without a value is the dispatcher's usage error.
    let (code, stdout, stderr) = spawn(
        &argv(&["activity-contract", "--root"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 2);
    assert_eq!(stdout, "");
    assert_eq!(stderr, "summrise-xtask: --root requires a value\n");
}

#[test]
fn s5_missing_surface_read_order() {
    // Nothing at all: the production-source read outranks every
    // fixture surface.
    let empty = temp_root("s5-empty");
    let (code, stdout, stderr) = spawn(
        &argv(&["--root", empty.0.to_str().unwrap(), "activity-contract"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("activity contract: device/device/src/activity_contract.rs: "),
        "{stderr}"
    );

    // Source present, contract tree absent: the manifest read surfaces.
    let source_only = temp_root("s5-source-only");
    write(
        &source_only.0,
        "device/device/src/activity_contract.rs",
        stub_source().as_bytes(),
    );
    let (code, stdout, stderr) = spawn(
        &argv(&[
            "--root",
            source_only.0.to_str().unwrap(),
            "activity-contract",
        ]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(
        stderr
            .starts_with("activity contract: device/activity-contract/v1/fixtures/manifest.json: "),
        "{stderr}"
    );

    // Source present, manifest missing from an otherwise copied tree.
    let tree = copied_tree("s5-no-manifest");
    std::fs::remove_file(
        tree.0
            .join("device/activity-contract/v1/fixtures/manifest.json"),
    )
    .unwrap();
    let (code, stdout, stderr) = spawn(
        &argv(&["--root", tree.0.to_str().unwrap(), "activity-contract"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(
        stderr
            .starts_with("activity contract: device/activity-contract/v1/fixtures/manifest.json: "),
        "{stderr}"
    );

    // Source present, manifest unparseable: C-S5-2 shell + label.
    let tree = copied_tree("s5-bad-manifest");
    write(
        &tree.0,
        "device/activity-contract/v1/fixtures/manifest.json",
        b"not json",
    );
    let (code, stdout, stderr) = spawn(
        &argv(&["--root", tree.0.to_str().unwrap(), "activity-contract"]),
        &std::env::temp_dir(),
    );
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("activity contract: manifest.json: invalid JSON ("),
        "{stderr}"
    );
}
