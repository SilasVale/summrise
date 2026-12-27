//! Spawn tests for the `architecture` subcommand (Checks Slice 4): byte parity
//! with `scripts/check-architecture.mjs` — stdout/stderr streams and exit
//! codes, exercised through the real binary with temporary `--metadata`
//! files. The in-crate unit tests in `src/architecture.rs` cover the checker
//! logic (graph reduction, violation ordering, table validation).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const USAGE_LINE: &str =
    "usage: node scripts/check-architecture.mjs [--metadata <cargo-metadata.json>] [--self-test]\n";
const SELF_TEST_LINE: &str =
    "self-test: ok \u{2014} clean graph accepted (exit 0); core -> bus rejected (exit 1)\n";
const OK_LINE: &str =
    "architecture: ok \u{2014} 22 workspace packages, 6 workspace dependency edges, 0 upward\n";

const ALL_PACKAGES: [&str; 22] = [
    "summrise-core",
    "summrise-protocol",
    "summrise-record",
    "summrise-bus",
    "summrise-plugin-host",
    "summrise-plugin-sdk",
    "summrise-kiln",
    "summrise-winsec",
    "summrise-winsys",
    "summrise-ops",
    "summrise-ui",
    "summrise-xtask",
    "portable-pty",
    "summrise-mesh",
    "summrise-release",
    "summrise-launch",
    "summrise-device",
    "summrise-control",
    "summrise-console-page",
    "summrise-helper",
    "summrise-shell-policy",
    "summrise-url-policy",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct TempTree(PathBuf);

impl Drop for TempTree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_tree(tag: &str) -> TempTree {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "summrise-xtask-arch-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    TempTree(root)
}

fn dep(name: &str, kind: Option<&str>, source: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "name": name,
        "source": source,
        "kind": kind,
        "target": null,
    })
}

fn pkg(name: &str, deps: Vec<serde_json::Value>) -> serde_json::Value {
    serde_json::json!({
        "id": format!("{name} 0.1.0 (path+file:///repo/{name})"),
        "name": name,
        "manifest_path": format!("crates/{name}/Cargo.toml"),
        "dependencies": deps,
    })
}

/// A clean 22-package metadata document: every RULES crate present, a few
/// allowed edges (bus->core twice, mesh->core, release->core, the dev-only
/// release->launch, launch->ops and device->ops), and a registry dep from core
/// that happens to share a workspace crate's name (must not become an edge).
fn good_metadata() -> serde_json::Value {
    let packages: Vec<serde_json::Value> = ALL_PACKAGES
        .iter()
        .map(|name| {
            let deps = match *name {
                "summrise-bus" => vec![
                    dep("summrise-core", None, None),
                    dep("summrise-core", None, None),
                ],
                "summrise-core" => {
                    vec![dep(
                        "summrise-bus",
                        None,
                        Some("registry+https://example.invalid"),
                    )]
                }
                "summrise-mesh" => vec![dep("summrise-core", None, None)],
                "summrise-release" => vec![
                    dep("summrise-core", None, None),
                    dep("summrise-launch", Some("dev"), None),
                ],
                "summrise-launch" => vec![dep("summrise-ops", None, None)],
                "summrise-device" => vec![dep("summrise-ops", None, None)],
                _ => vec![],
            };
            pkg(name, deps)
        })
        .collect();
    let members: Vec<String> = ALL_PACKAGES
        .iter()
        .map(|name| format!("{name} 0.1.0 (path+file:///repo/{name})"))
        .collect();
    serde_json::json!({
        "packages": packages,
        "workspace_members": members,
    })
}

fn find_pkg<'a>(metadata: &'a mut serde_json::Value, name: &str) -> &'a mut serde_json::Value {
    metadata["packages"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|entry| entry["name"] == name)
        .unwrap()
}

fn write_metadata(tree: &TempTree, file_name: &str, metadata: &serde_json::Value) -> PathBuf {
    let path = tree.0.join(file_name);
    std::fs::write(&path, serde_json::to_string(metadata).unwrap()).unwrap();
    path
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

/// The node oracle, when node is available in this environment. `NODE_OPTIONS`
/// is dropped so a harness preload cannot pollute the compared stderr.
fn spawn_node(args: &[String], cwd: &Path) -> Option<(i32, String, String)> {
    let script = repo_root().join("scripts/check-architecture.mjs");
    let output = Command::new("node")
        .arg(&script)
        .args(args)
        .current_dir(cwd)
        .env_remove("NODE_OPTIONS")
        .output()
        .ok()?;
    Some((
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    ))
}

fn assert_node_parity(args: &[String], cwd: &Path, rust: &(i32, String, String)) {
    if let Some(node) = spawn_node(args, cwd) {
        assert_eq!(*rust, node, "node parity for {args:?}");
    }
}

fn path_str(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// T-S1: a good metadata file prints the exact success line.
#[test]
fn metadata_good_file_exact_success_line() {
    let tree = temp_tree("good");
    let file = write_metadata(&tree, "meta.json", &good_metadata());
    let args = vec![
        "architecture".to_owned(),
        "--metadata".to_owned(),
        path_str(&file),
    ];
    let rust = spawn(&args, &repo_root());
    assert_eq!(rust.0, 0);
    assert_eq!(rust.1, OK_LINE);
    assert_eq!(rust.2, "");
    assert_node_parity(&args[1..], &repo_root(), &rust);
}

/// T-S2 (hardcoded core): one upward edge, byte-exact stderr.
#[test]
fn mutation_upward_edge_exact_stderr() {
    let tree = temp_tree("upward");
    let mut metadata = good_metadata();
    // The registry-named bus dep on core is skipped by the source check; a
    // path dep (source null) is the real upward edge.
    find_pkg(&mut metadata, "summrise-core")["dependencies"]
        .as_array_mut()
        .unwrap()
        .push(dep("summrise-bus", None, None));
    let file = write_metadata(&tree, "meta.json", &metadata);
    let args = vec![
        "architecture".to_owned(),
        "--metadata".to_owned(),
        path_str(&file),
    ];
    let (code, stdout, stderr) = spawn(&args, &repo_root());
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "architecture: 1 violation in the workspace dependency graph\n\
         \n\
         \u{20} summrise-core -> summrise-bus  ([dependencies]; crates/summrise-core/Cargo.toml)\n\
         \u{20}     summrise-core may not depend on summrise-bus.\n\
         \u{20}     allowed for summrise-core: no workspace crate\n\
         \u{20}     fix: remove the dependency, or add the edge to RULES with the architecture change that allows it.\n\
         \n\
         architecture: FAILED \u{2014} dependencies do not point one way\n"
    );
    let rust = (code, stdout, stderr);
    assert_node_parity(&args[1..], &repo_root(), &rust);
}

/// T-S2: the mutation surface, each asserted byte-equal to the node oracle
/// when node is present (exit code pinned either way).
#[test]
fn mutation_surface_matches_node() {
    let tree = temp_tree("mutations");

    // no-rule: a package RULES does not name.
    let mut no_rule = good_metadata();
    no_rule["packages"]
        .as_array_mut()
        .unwrap()
        .push(pkg("summrise-bogus", vec![]));
    let no_rule_members = "summrise-bogus 0.1.0 (path+file:///repo/summrise-bogus)".to_string();
    no_rule["workspace_members"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::Value::String(no_rule_members));

    // stale-rule + stale-permission: drop summrise-ui entirely.
    let mut stale = good_metadata();
    stale["packages"]
        .as_array_mut()
        .unwrap()
        .retain(|entry| entry["name"] != "summrise-ui");
    stale["workspace_members"]
        .as_array_mut()
        .unwrap()
        .retain(|id| !id.as_str().unwrap().starts_with("summrise-ui "));

    // kind: release names launch as a normal (not dev) dependency.
    let mut kind = good_metadata();
    let release_deps = find_pkg(&mut kind, "summrise-release")["dependencies"]
        .as_array_mut()
        .unwrap();
    release_deps[1]["kind"] = serde_json::Value::Null;

    for (tag, metadata) in [("no-rule", no_rule), ("stale", stale), ("kind", kind)] {
        let file = write_metadata(&tree, &format!("{tag}.json"), &metadata);
        let args = vec![
            "architecture".to_owned(),
            "--metadata".to_owned(),
            path_str(&file),
        ];
        let rust = spawn(&args, &repo_root());
        assert_eq!(rust.0, 1, "{tag}");
        assert_eq!(rust.1, "", "{tag}");
        assert!(rust.2.starts_with("architecture: "), "{tag}: {}", rust.2);
        assert_node_parity(&args[1..], &repo_root(), &rust);
    }
}

/// T-S3: unreadable / unparseable metadata files are exit 2.
#[test]
fn metadata_missing_and_bad_json_are_exit_2() {
    let tree = temp_tree("bad");
    let missing = tree.0.join("nope.json");
    let (code, stdout, stderr) = spawn(
        &[
            "architecture".to_owned(),
            "--metadata".to_owned(),
            path_str(&missing),
        ],
        &repo_root(),
    );
    assert_eq!(code, 2);
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with(&format!(
            "architecture: cannot read {}: ",
            missing.display()
        )),
        "{stderr}"
    );

    let bad = tree.0.join("bad.json");
    std::fs::write(&bad, b"{not json").unwrap();
    let (code, stdout, stderr) = spawn(
        &[
            "architecture".to_owned(),
            "--metadata".to_owned(),
            path_str(&bad),
        ],
        &repo_root(),
    );
    assert_eq!(code, 2);
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with(&format!("architecture: {} is not JSON: ", bad.display())),
        "{stderr}"
    );
}

/// T-S4: self-test success, mutual exclusion, empty value, unknown argument.
#[test]
fn self_test_and_argument_errors() {
    let (code, stdout, stderr) = spawn(
        &["architecture".to_owned(), "--self-test".to_owned()],
        &repo_root(),
    );
    assert_eq!(code, 0);
    assert_eq!(stdout, SELF_TEST_LINE);
    assert_eq!(stderr, "");

    let (code, stdout, stderr) = spawn(
        &[
            "architecture".to_owned(),
            "--self-test".to_owned(),
            "--metadata".to_owned(),
            "x.json".to_owned(),
        ],
        &repo_root(),
    );
    assert_eq!(code, 2);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        format!("architecture: --self-test and --metadata are alternatives\n{USAGE_LINE}")
    );

    for (args, expected) in [
        (
            vec!["architecture".to_owned(), "--metadata=".to_owned()],
            Some(format!(
                "architecture: --metadata needs a path\n{USAGE_LINE}"
            )),
        ),
        (
            vec!["architecture".to_owned(), "--metadata".to_owned()],
            Some(format!(
                "architecture: --metadata needs a path\n{USAGE_LINE}"
            )),
        ),
        (
            vec!["architecture".to_owned(), "--bogus".to_owned()],
            Some(format!(
                "architecture: unknown argument \"--bogus\"\n{USAGE_LINE}"
            )),
        ),
    ] {
        let (code, stdout, stderr) = spawn(&args, &repo_root());
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(stdout, "", "{args:?}");
        assert_eq!(stderr, expected.unwrap(), "{args:?}");
    }
}

/// T-S5: help anywhere wins over parsing (the includes scan), stdout exit 0.
#[test]
fn help_anywhere_is_global_usage() {
    for args in [
        vec!["architecture".to_owned(), "--help".to_owned()],
        vec!["architecture".to_owned(), "-h".to_owned()],
        vec![
            "architecture".to_owned(),
            "--metadata".to_owned(),
            "--help".to_owned(),
        ],
        vec![
            "architecture".to_owned(),
            "--bogus".to_owned(),
            "--help".to_owned(),
        ],
        vec![
            "architecture".to_owned(),
            "--self-test".to_owned(),
            "-h".to_owned(),
        ],
    ] {
        let (code, stdout, stderr) = spawn(&args, &repo_root());
        assert_eq!(code, 0, "{args:?}");
        assert_eq!(stdout, USAGE_LINE, "{args:?}");
        assert_eq!(stderr, "", "{args:?}");
    }
}

/// T-S6: `--root` position/form matrix plus the `--metadata --root` guard.
#[test]
fn root_matrix_and_metadata_root_guard() {
    let tree = temp_tree("roots");
    let file = write_metadata(&tree, "meta.json", &good_metadata());
    let root = path_str(&tree.0);
    let file_str = path_str(&file);

    for args in [
        vec![
            "--root".to_owned(),
            root.clone(),
            "architecture".to_owned(),
            "--metadata".to_owned(),
            file_str.clone(),
        ],
        vec![
            "architecture".to_owned(),
            "--root".to_owned(),
            root.clone(),
            "--metadata".to_owned(),
            file_str.clone(),
        ],
        vec![
            "architecture".to_owned(),
            format!("--root={root}"),
            "--metadata".to_owned(),
            file_str.clone(),
        ],
        // Last --root wins: a bogus root first, the real temp root last.
        vec![
            "architecture".to_owned(),
            "--metadata".to_owned(),
            file_str.clone(),
            "--root".to_owned(),
            "/nonexistent-bogus-root".to_owned(),
            "--root".to_owned(),
            root.clone(),
        ],
    ] {
        let (code, stdout, stderr) = spawn(&args, &repo_root());
        assert_eq!(code, 0, "{args:?}: {stderr}");
        assert_eq!(stdout, OK_LINE, "{args:?}");
        assert_eq!(stderr, "", "{args:?}");
    }

    // Relative metadata path resolves against the working directory.
    let (code, stdout, stderr) = spawn(
        &[
            "architecture".to_owned(),
            "--root".to_owned(),
            root.clone(),
            "--metadata".to_owned(),
            "meta.json".to_owned(),
        ],
        &tree.0,
    );
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stdout, OK_LINE);
    assert_eq!(stderr, "");

    // The Slice-4 amendment: `--metadata --root` keeps `--root` as the value.
    for args in [
        vec![
            "architecture".to_owned(),
            "--metadata".to_owned(),
            "--root".to_owned(),
        ],
        vec![
            "--root".to_owned(),
            root.clone(),
            "architecture".to_owned(),
            "--metadata".to_owned(),
            "--root".to_owned(),
        ],
    ] {
        let (code, stdout, stderr) = spawn(&args, &repo_root());
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(stdout, "", "{args:?}");
        assert!(
            stderr.starts_with("architecture: cannot read --root: "),
            "{args:?}: {stderr}"
        );
    }
}

/// T-S7: the real cargo path over this tree. With node present the ok line
/// must equal the oracle's; otherwise exit 0 plus the prefix is asserted.
#[test]
fn real_cargo_path_matches_node_line() {
    let (code, stdout, stderr) = spawn(&["architecture".to_owned()], &repo_root());
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    assert!(stdout.starts_with("architecture: ok \u{2014} "), "{stdout}");
    if let Some(node) = spawn_node(&[], &repo_root()) {
        assert_eq!((code, stdout, stderr), node);
    }
}
