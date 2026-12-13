//! Spawn tests for the `c6-contract` subcommand (Slice 2 spec §5.3, S1–S11):
//! argv grammar, root/default-path echo, FAIL ordering keystone (S4 = S0 C6-M3),
//! and stream/exit discipline, all through the real binary.

use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const DEFAULT_REL: &str = ".superpowers/sdd/round36-release/c6-contract-fixture.json";

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_root(tag: &str) -> TempRoot {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "summrise-xtask-c6-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    TempRoot(root)
}

/// The canonical fixture as shipped in this tree.
fn canonical_text() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../")
        .join(DEFAULT_REL);
    std::fs::read_to_string(normalize(&path)).unwrap()
}

fn canonical_value() -> serde_json::Value {
    serde_json::from_str(&canonical_text()).unwrap()
}

/// Component-wise lexical normalization (drop `.`, pop `name/..`), no fs access.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir => out.push("/"),
            Component::Prefix(_) => out.push(comp.as_os_str()),
            Component::Normal(s) => out.push(s),
        }
    }
    out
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

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

fn write_fixture(dir: &TempRoot, name: &str, value: &serde_json::Value) -> String {
    let path = dir.0.join(name);
    std::fs::write(&path, serde_json::to_string(value).unwrap()).unwrap();
    path.to_string_lossy().into_owned()
}

/// S1: canonical PASS, no trailing args (compile-time default root) — the
/// mjs `node check-c6-contract.mjs` no-args case, via the subcommand token.
///
/// The echoed absolute prefix is the binary's compile-time default root
/// (`main.rs` joins `CARGO_MANIFEST_DIR/../..`), which is build-environment
/// fact, not behaviour: when several worktrees share one cargo target dir,
/// the bin and this test can have been compiled in different worktrees and
/// legitimately carry different prefixes (task-127). Pin the verdict
/// format, the counts and the repo-relative fixture path — never the
/// compile-time absolute prefix.
#[test]
fn s1_canonical_pass_with_no_args() {
    let dir = temp_root("s1");
    let (code, stdout, stderr) = spawn(&strings(&["c6-contract"]), &dir.0);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let rel = normalize(Path::new(DEFAULT_REL))
        .to_string_lossy()
        .into_owned();
    assert!(
        stdout.starts_with("c6-contract: PASS \u{2014} 25 rules, 16 cases, ")
            && stdout.trim_end().ends_with(rel.as_str())
            && stdout.ends_with('\n'),
        "unexpected s1 stdout: {stdout:?}"
    );
    assert_eq!(stderr, "");
}

/// S2: canonical PASS via `--root <copy>` before and after the subcommand.
#[test]
fn s2_pass_via_root_copy_both_positions_and_forms() {
    let copy = temp_root("s2-copy");
    let fixture_path = copy.0.join(DEFAULT_REL);
    std::fs::create_dir_all(fixture_path.parent().unwrap()).unwrap();
    std::fs::write(&fixture_path, canonical_text()).unwrap();
    let root = copy.0.to_string_lossy().into_owned();
    let expected = format!(
        "c6-contract: PASS \u{2014} 25 rules, 16 cases, {}\n",
        normalize(&copy.0.join(DEFAULT_REL)).to_string_lossy()
    );
    let cwd = temp_root("s2-cwd");
    for args in [
        vec!["--root".to_owned(), root.clone(), "c6-contract".to_owned()],
        vec!["c6-contract".to_owned(), "--root".to_owned(), root.clone()],
        vec![format!("--root={root}"), "c6-contract".to_owned()],
        vec!["c6-contract".to_owned(), format!("--root={root}")],
    ] {
        let (code, stdout, stderr) = spawn(&args, &cwd.0);
        assert_eq!(code, 0, "{args:?} {stdout}{stderr}");
        assert_eq!(stdout, expected, "{args:?}");
        assert_eq!(stderr, "", "{args:?}");
    }
}

/// S3: S0 C6-M2 single mutation (`wire.key`) via `--fixture`, byte-exact FAIL.
#[test]
fn s3_m2_single_mutation_byte_exact_fail() {
    let dir = temp_root("s3");
    let mut fixture = canonical_value();
    fixture["wire"]["key"] = serde_json::json!("channel_gap");
    let path = write_fixture(&dir, "m2.json", &fixture);
    let (code, stdout, stderr) = spawn(&strings(&["c6-contract", "--fixture", &path]), &dir.0);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        format!(
            "c6-contract: FAIL \u{2014} 1 error(s) in {path}\n  \
             wire.key: expected \"channel_gap_ms\" (top-level device wire key), got \"channel_gap\"\n"
        )
    );
    assert_eq!(stderr, "");
}

/// S4: S0 C6-M3 multi-mutant — the ordering keystone (18 lines, §3.1 capture).
#[test]
fn s4_m3_multi_mutant_ordering_keystone() {
    let dir = temp_root("s4");
    let mut fixture = canonical_value();
    fixture["schema"] = serde_json::json!("c6-contract-fixture/99");
    fixture["wire"]["key"] = serde_json::json!("channel_gap");
    fixture["wire"]["source_values"] = serde_json::json!(["console"]);
    let path = write_fixture(&dir, "m3.json", &fixture);
    let (code, stdout, stderr) = spawn(&strings(&["c6-contract", "--fixture", &path]), &dir.0);
    assert_eq!(code, 1, "{stdout}{stderr}");
    // The check walks `cases` in fixture-file order; this fixture is written by
    // round-tripping a `serde_json::Value`, whose default Map is a BTreeMap, so
    // the cases arrive lexicographically. The keystone is still the rule order:
    // every r19 line, then every r23 line, each case exactly once.
    let source_cases = [
        "exactly_30d",
        "floor_2m",
        "format_120m",
        "format_41m",
        "format_5m",
        "format_90m",
        "restart_inside_gap",
        "valid_41m",
    ];
    let attribute_cases = [
        "exactly_30d",
        "format_120m",
        "format_41m",
        "format_5m",
        "format_90m",
        "restart_inside_gap",
        "valid_41m",
    ];
    let mut expected = format!(
        "c6-contract: FAIL \u{2014} 18 error(s) in {path}\n  \
         schema: expected \"c6-contract-fixture/1\", got \"c6-contract-fixture/99\"\n  \
         wire.key: expected \"channel_gap_ms\" (top-level device wire key), got \"channel_gap\"\n  \
         wire.source_values: expected exactly console, device, got [\"console\"]\n"
    );
    for name in source_cases {
        expected.push_str(&format!(
            "  case {name}.last_outage.source: expected one of console, got \"device\"\n"
        ));
    }
    for name in attribute_cases {
        expected.push_str(&format!(
            "  case {name}.web_attribute: expected null or one of console, got \"device\"\n"
        ));
    }
    assert_eq!(stdout, expected);
    assert_eq!(stderr, "");
}

/// S5: `--help` after the subcommand is an unknown-argument error (no help in c6).
#[test]
fn s5_help_after_subcommand_is_exit_2() {
    let dir = temp_root("s5");
    for args in [
        strings(&["c6-contract", "--help"]),
        strings(&["c6-contract", "-h"]),
    ] {
        let flag = &args[1];
        let (code, stdout, stderr) = spawn(&args, &dir.0);
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(stdout, "", "{args:?}");
        assert_eq!(
            stderr,
            format!("c6-contract: unknown argument {flag} (use: --fixture <path>)\n"),
            "{args:?}"
        );
    }
}

/// S6: `--fixture` with no value / empty value, `--bogus`, `--fixture=<p>`.
#[test]
fn s6_unknown_argument_forms_are_exit_2() {
    let dir = temp_root("s6");
    let cases: Vec<(Vec<String>, &str)> = vec![
        (strings(&["c6-contract", "--fixture"]), "--fixture"),
        (strings(&["c6-contract", "--fixture", ""]), "--fixture"),
        (strings(&["c6-contract", "--bogus"]), "--bogus"),
        (
            strings(&["c6-contract", "--fixture=/tmp/x.json"]),
            "--fixture=/tmp/x.json",
        ),
        (
            strings(&["c6-contract", "--bogus", "--fixture", "/tmp/x.json"]),
            "--bogus",
        ),
    ];
    for (args, token) in &cases {
        let (code, stdout, stderr) = spawn(args, &dir.0);
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(stdout, "", "{args:?}");
        assert_eq!(
            stderr,
            format!("c6-contract: unknown argument {token} (use: --fixture <path>)\n"),
            "{args:?}"
        );
    }
}

/// S7: missing + malformed fixture → exit 2, prefix-only parity (D-C6-1).
#[test]
fn s7_unreadable_fixture_is_exit_2_prefix_only() {
    let dir = temp_root("s7");
    let missing = dir.0.join("nope.json");
    let missing = missing.to_string_lossy().into_owned();
    let malformed_path = dir.0.join("bad.json");
    std::fs::write(&malformed_path, "{").unwrap();
    let malformed = malformed_path.to_string_lossy().into_owned();
    for path in [&missing, &malformed] {
        let (code, stdout, stderr) = spawn(
            &[
                "c6-contract".to_owned(),
                "--fixture".to_owned(),
                path.clone(),
            ],
            &dir.0,
        );
        assert_eq!(code, 2, "{path}");
        assert_eq!(stdout, "", "{path}");
        assert!(
            stderr.starts_with(&format!("c6-contract: cannot read fixture {path}: ")),
            "{path}: {stderr}"
        );
        assert_eq!(stderr.matches('\n').count(), 1, "{path}: {stderr}");
    }
}

/// S8: `--fixture --root` — the value is kept verbatim, never a global root flag.
#[test]
fn s8_fixture_value_named_like_root_flag_is_kept() {
    let dir = temp_root("s8");
    for value in ["--root", "--root=/tmp/x"] {
        let (code, stdout, stderr) = spawn(
            &[
                "c6-contract".to_owned(),
                "--fixture".to_owned(),
                value.to_owned(),
            ],
            &dir.0,
        );
        assert_eq!(code, 2, "{value}");
        assert_eq!(stdout, "", "{value}");
        assert!(
            stderr.starts_with(&format!("c6-contract: cannot read fixture {value}: ")),
            "{value}: {stderr}"
        );
        assert!(
            !stderr.contains("--root requires a value"),
            "{value}: {stderr}"
        );
    }
}

/// S9: duplicate `--fixture` — last wins, silently.
#[test]
fn s9_duplicate_fixture_last_wins() {
    let dir = temp_root("s9");
    let good = write_fixture(&dir, "good.json", &canonical_value());
    let bad = dir.0.join("missing.json").to_string_lossy().into_owned();
    let (code, stdout, stderr) = spawn(
        &strings(&["c6-contract", "--fixture", &good, "--fixture", &bad]),
        &dir.0,
    );
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert_eq!(stdout, "");
    assert!(stderr.starts_with(&format!("c6-contract: cannot read fixture {bad}: ")));

    let (code, stdout, stderr) = spawn(
        &strings(&["c6-contract", "--fixture", &bad, "--fixture", &good]),
        &dir.0,
    );
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(
        stdout,
        format!("c6-contract: PASS \u{2014} 25 rules, 16 cases, {good}\n")
    );
    assert_eq!(stderr, "");
}

/// S10: global `--root` with no value — dispatcher regression guard.
#[test]
fn s10_root_without_value_is_dispatcher_exit_2() {
    let dir = temp_root("s10");
    for args in [
        strings(&["--root"]),
        strings(&["c6-contract", "--root"]),
        strings(&["--root="]),
    ] {
        let (code, stdout, stderr) = spawn(&args, &dir.0);
        assert_eq!(code, 2, "{args:?}");
        assert_eq!(stdout, "", "{args:?}");
        assert_eq!(
            stderr, "summrise-xtask: --root requires a value\n",
            "{args:?}"
        );
    }
}

/// S11: the old `.test.mjs` grep contract on stdout (PASS / FAIL prefixes).
#[test]
fn s11_old_test_grep_contract() {
    let dir = temp_root("s11");
    let (code, stdout, stderr) = spawn(&strings(&["c6-contract"]), &dir.0);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("c6-contract: PASS"), "{stdout}");
    assert_eq!(stderr, "");

    let mut fixture = canonical_value();
    fixture["cases"]["valid_41m"]["last_outage"]["back_at_ms"] =
        serde_json::json!("2026-11-08T10:20:00.000Z");
    let path = write_fixture(&dir, "back-at.json", &fixture);
    let (code, stdout, stderr) = spawn(&strings(&["c6-contract", "--fixture", &path]), &dir.0);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("c6-contract: FAIL"), "{stdout}");
    assert!(
        stdout.contains("case valid_41m.last_outage.back_at_ms:"),
        "{stdout}"
    );
    assert_eq!(stderr, "");
}
