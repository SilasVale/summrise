//! Spawn tests for the `run-limits` subcommand (Checks Slice 3): byte parity
//! with `scripts/check-run-limits.mjs` — stdout/stderr streams and exit codes,
//! exercised through the real binary on private temp trees (the mjs suite's
//! copied-fixture pattern). The in-crate unit tests in `src/run_limits.rs`
//! cover the library-only surfaces (explicit selection, require-parity).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

const CONTRACT_REL: &str = "device/run-limits/v1.json";
const RUST_REL: &str = "device/core/src/capabilities/runs.rs";
const TS_REL: &str = "device/console-page/web/src/runHonesty.ts";
const SENTINELS: [&str; 3] = [
    "device/device/src/runs_dedupe.rs",
    "device/device/src/runs_pending.rs",
    "device/device/src/runs_exit.rs",
];

const PASS_LINE_2: &str =
    "run limits: fixture, Rust declaration and console copy are byte-for-byte identical\n";

struct TempRoot(PathBuf);

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_root(tag: &str) -> TempRoot {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "summrise-xtask-rl-{tag}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    TempRoot(root)
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A synthetic contract whose literals pass every literal rule. The supervisor
/// sentence carries the one permitted denial ("not undone").
fn contract() -> serde_json::Value {
    serde_json::json!({
        "schema": 1,
        "stable": {
            "accepted": "Alpha accepted sentence held in memory.",
            "unknown": "Bravo unknown sentence without a verdict.",
            "replayed": "Charlie replayed sentence names the first attempt.",
            "finalRecord": "Delta final record sentence points at the row."
        },
        "variants": {
            "dedupe": {
                "bootScoped64": "Echo boot scoped dedupe sentence.",
                "durable512": "Foxtrot durable dedupe sentence."
            },
            "exit": {
                "detached": "Golf detached exit sentence overruns.",
                "supervisor": "Hotel supervisor exit sentence drains. These writes are not undone."
            },
            "worker": {
                "threadFallback": "India thread fallback worker sentence blocks.",
                "typedRefusal": "Juliett typed refusal worker sentence stops."
            }
        },
        "source": "provenance sentence for tests only"
    })
}

/// The seven resolved sentences for a sentinel state, in contract order.
fn resolved_sentences(value: &serde_json::Value, advanced: bool) -> Vec<String> {
    let stable = &value["stable"];
    let variants = &value["variants"];
    let pick = |axis: &str, base: &str, adv: &str| {
        variants[axis][if advanced { adv } else { base }]
            .as_str()
            .unwrap()
            .to_owned()
    };
    vec![
        stable["accepted"].as_str().unwrap().to_owned(),
        stable["unknown"].as_str().unwrap().to_owned(),
        stable["replayed"].as_str().unwrap().to_owned(),
        stable["finalRecord"].as_str().unwrap().to_owned(),
        pick("dedupe", "bootScoped64", "durable512"),
        pick("exit", "detached", "supervisor"),
        pick("worker", "threadFallback", "typedRefusal"),
    ]
}

fn summary_line(advanced: bool) -> String {
    if advanced {
        "run limits: 7 sentences, variants dedupe=durable512 exit=supervisor \
         worker=typedRefusal\n"
            .to_owned()
    } else {
        "run limits: 7 sentences, variants dedupe=bootScoped64 exit=detached \
         worker=threadFallback\n"
            .to_owned()
    }
}

/// A passing copied tree: contract plus both surfaces seeded with the resolved
/// sentences for the sentinel state.
fn passing_tree(tag: &str, advanced: bool) -> TempRoot {
    let tree = temp_root(tag);
    let value = contract();
    write(
        &tree.0,
        CONTRACT_REL,
        &format!("{}\n", serde_json::to_string_pretty(&value).unwrap()),
    );
    let surface = resolved_sentences(&value, advanced).join("\n");
    write(&tree.0, RUST_REL, &format!("{surface}\n"));
    write(&tree.0, TS_REL, &format!("{surface}\n"));
    if advanced {
        for rel in SENTINELS {
            write(&tree.0, rel, "// test-only sentinel\n");
        }
    }
    tree
}

fn spawn(args: &[String]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_summrise-xtask"))
        .args(args)
        .current_dir(std::env::temp_dir())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn run_on(root: &Path, extra: &[&str]) -> (i32, String, String) {
    let mut args = vec![
        "run-limits".to_owned(),
        "--root".to_owned(),
        root.to_string_lossy().into_owned(),
    ];
    args.extend(extra.iter().map(|arg| (*arg).to_owned()));
    spawn(&args)
}

fn assert_pass(tree: &TempRoot, advanced: bool) {
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 0);
    assert_eq!(stdout, format!("{}{}", summary_line(advanced), PASS_LINE_2));
    assert_eq!(stderr, "");
}

#[test]
fn passes_on_copied_tree_without_sentinels() {
    let tree = passing_tree("base", false);
    assert_pass(&tree, false);
}

#[test]
fn passes_with_sentinels_selecting_advanced_variants() {
    let tree = passing_tree("advanced", true);
    assert_pass(&tree, true);
}

#[test]
fn junk_args_are_ignored_like_the_mjs_main() {
    // The mjs reads no argv: trailing tokens run the check unchanged.
    let tree = passing_tree("junkargs", false);
    let (code, stdout, stderr) = run_on(&tree.0, &["--bogus", "extra", "--help"]);
    assert_eq!(code, 0);
    assert_eq!(stdout, format!("{}{}", summary_line(false), PASS_LINE_2));
    assert_eq!(stderr, "");
}

#[test]
fn default_root_passes_on_the_live_tree() {
    let (code, stdout, stderr) = spawn(&["run-limits".to_owned()]);
    assert_eq!(code, 0);
    assert_eq!(stdout, format!("{}{}", summary_line(true), PASS_LINE_2));
    assert_eq!(stderr, "");
}

#[test]
fn mutated_rust_sentence_is_refused_naming_the_rust_surface() {
    let tree = passing_tree("mutrust", false);
    let value = contract();
    let accepted = value["stable"]["accepted"].as_str().unwrap();
    let path = tree.0.join(RUST_REL);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace(accepted, "Mutated sentence.")).unwrap();
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1);
    assert_eq!(stdout, summary_line(false));
    assert_eq!(
        stderr,
        format!(
            "run limits: parity not established; resolved sentences are absent \
             or diverged in {RUST_REL}\n"
        )
    );
}

#[test]
fn mutated_ts_sentence_is_refused_naming_the_ts_surface() {
    let tree = passing_tree("mutts", true);
    let value = contract();
    let final_record = value["stable"]["finalRecord"].as_str().unwrap();
    let path = tree.0.join(TS_REL);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace(final_record, "Mutated sentence.")).unwrap();
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1);
    assert_eq!(stdout, summary_line(true));
    assert_eq!(
        stderr,
        format!(
            "run limits: parity not established; resolved sentences are absent \
             or diverged in {TS_REL}\n"
        )
    );
}

#[test]
fn doubly_mutated_surfaces_are_both_named() {
    let tree = passing_tree("mutboth", false);
    for rel in [RUST_REL, TS_REL] {
        let path = tree.0.join(rel);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("Alpha", "Zulu")).unwrap();
    }
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1);
    assert_eq!(stdout, summary_line(false));
    assert_eq!(
        stderr,
        format!(
            "run limits: parity not established; resolved sentences are absent \
             or diverged in {RUST_REL} and {TS_REL}\n"
        )
    );
}

/// Run against a tree whose contract was mutated by `mutate`; every contract
/// refusal happens before the summary line, so stdout stays empty.
fn assert_contract_refused(tag: &str, mutate: impl Fn(&mut serde_json::Value), expected: &str) {
    let tree = passing_tree(tag, false);
    let mut value = contract();
    mutate(&mut value);
    write(
        &tree.0,
        CONTRACT_REL,
        &format!("{}\n", serde_json::to_string_pretty(&value).unwrap()),
    );
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(stdout, "", "{stderr}");
    assert_eq!(stderr, expected);
}

#[test]
fn forbidden_shape_is_refused_before_any_stdout() {
    assert_contract_refused(
        "shape",
        |value| {
            value["stable"]["accepted"] = serde_json::json!("Alpha accepted sentence. /home/probe");
        },
        "run limits: device/run-limits/v1.json.stable.accepted: \
         contains forbidden shape \"/home/\"\n",
    );
}

#[test]
fn bare_undone_is_refused_even_though_not_undone_is_allowed() {
    assert_contract_refused(
        "undone",
        |value| {
            value["variants"]["exit"]["supervisor"] = serde_json::json!("These writes are undone.");
        },
        "run limits: device/run-limits/v1.json.variants.exit.supervisor: \
         contains forbidden success word \"undone\"\n",
    );
}

#[test]
fn empty_literal_is_refused() {
    assert_contract_refused(
        "empty",
        |value| {
            value["stable"]["replayed"] = serde_json::json!("");
        },
        "run limits: device/run-limits/v1.json.stable.replayed: \
         must be a non-empty one-line literal\n",
    );
}

#[test]
fn extra_top_level_key_is_refused() {
    assert_contract_refused(
        "extrakey",
        |value| {
            value["unexpected"] = serde_json::json!("x");
        },
        "run limits: device/run-limits/v1.json: keys must be exactly \
         schema, source, stable, variants \
         (found schema, source, stable, unexpected, variants)\n",
    );
}

#[test]
fn extra_variant_key_is_refused() {
    assert_contract_refused(
        "extravariant",
        |value| {
            value["variants"]["exit"]["extra"] = serde_json::json!("x");
        },
        "run limits: device/run-limits/v1.json.variants.exit: keys must be \
         exactly detached, supervisor (found detached, extra, supervisor)\n",
    );
}

#[test]
fn missing_stable_key_is_refused() {
    assert_contract_refused(
        "missingkey",
        |value| {
            value["stable"]
                .as_object_mut()
                .unwrap()
                .remove("finalRecord");
        },
        "run limits: device/run-limits/v1.json.stable: keys must be exactly \
         accepted, finalRecord, replayed, unknown \
         (found accepted, replayed, unknown)\n",
    );
}

#[test]
fn wrong_schema_version_is_refused() {
    assert_contract_refused(
        "schema",
        |value| {
            value["schema"] = serde_json::json!(2);
        },
        "run limits: device/run-limits/v1.json.schema: must be exactly 1\n",
    );
}

#[test]
fn interpolated_literal_is_refused() {
    assert_contract_refused(
        "interp",
        |value| {
            value["stable"]["unknown"] = serde_json::json!("Result %s for {}");
        },
        "run limits: device/run-limits/v1.json.stable.unknown: must be a fixed \
         literal with no {} / %s / backtick interpolation\n",
    );
}

#[test]
fn multiline_literal_is_refused() {
    assert_contract_refused(
        "multiline",
        |value| {
            value["stable"]["replayed"] = serde_json::json!("one line\ntwo lines");
        },
        "run limits: device/run-limits/v1.json.stable.replayed: \
         must be a non-empty one-line literal\n",
    );
}

#[test]
fn non_string_literal_is_refused() {
    assert_contract_refused(
        "nonstring",
        |value| {
            value["stable"]["accepted"] = serde_json::json!(42);
        },
        "run limits: device/run-limits/v1.json.stable.accepted: \
         must be a string literal\n",
    );
}

#[test]
fn missing_contract_is_cannot_read_fixture_enoent() {
    let tree = temp_root("nocontract");
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "run limits: device/run-limits/v1.json: cannot read fixture (ENOENT)\n"
    );
}

#[test]
fn missing_rust_surface_fails_after_the_summary_line() {
    let tree = temp_root("nosurface");
    write(
        &tree.0,
        CONTRACT_REL,
        &format!("{}\n", serde_json::to_string_pretty(&contract()).unwrap()),
    );
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1);
    assert_eq!(stdout, summary_line(false));
    assert_eq!(
        stderr,
        "run limits: device/core/src/capabilities/runs.rs: \
         cannot read surface (ENOENT)\n"
    );
}

#[test]
fn invalid_json_is_refused() {
    let tree = temp_root("badjson");
    write(&tree.0, CONTRACT_REL, "{not json\n");
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    // Deviation D1 (see src/run_limits.rs): the parenthesised detail is the
    // Rust parser's message where Node embeds JSON.parse's. Prefix/suffix pin.
    assert!(
        stderr.starts_with("run limits: device/run-limits/v1.json: invalid JSON ("),
        "{stderr}"
    );
    assert!(stderr.ends_with(")\n"), "{stderr}");
}

#[test]
fn non_object_contract_is_refused() {
    let tree = temp_root("arraycontract");
    write(&tree.0, CONTRACT_REL, "[1, 2, 3]\n");
    let (code, stdout, stderr) = run_on(&tree.0, &[]);
    assert_eq!(code, 1);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        "run limits: device/run-limits/v1.json: fixture must be a JSON object\n"
    );
}
