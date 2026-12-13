//! Port of `scripts/check-run-limits.mjs` (Checks Slice 3): the one
//! exact-string run-limit contract — fixture shape and literal rules, variant
//! resolution from on-disk sentinels, and byte parity of the resolved
//! sentences against the Rust and TypeScript surfaces.
//!
//! Parity is byte-exact (streams and exit codes: verdicts on stderr, the
//! summary and success lines on stdout, exit 0/1 only) except deviation
//! register D-RL-1..3 below. The handler ignores `args` completely: the mjs
//! `main()` reads no argv, so `run-limits --help` runs the check — that
//! silent acceptance *is* parity (Slice 1 spec §2.6 precedent).
//!
//! - D-RL-1: an unparseable contract reports serde_json's error text inside
//!   `invalid JSON (...)` where Node embeds `JSON.parse`'s message. The
//!   surface, wording and exit code are identical; the parenthesised detail
//!   necessarily differs between parsers.
//! - D-RL-2: file inputs are read lossy-UTF-8 like Node's `readFileSync(..,
//!   "utf8")`; replacement granularity on invalid sequences can differ in
//!   exotic cases (Slice 1 D3 precedent). `cannot read` errors name libuv
//!   codes (`ENOENT`, …) mapped from the OS error, like the mjs.
//! - D-RL-3: `toLowerCase` / case-insensitive matching follow Unicode simple
//!   folding; JS-without-`/u` additionally folds `ſ`/`K`. The needles here are
//!   plain ASCII words, so the difference is unreachable on ASCII inputs.

use std::io::Write;
use std::path::Path;

use serde_json::Value;

mod contract;

use contract::{assert_exact_keys, validate_contract};

const CONTRACT_REL: &str = "device/run-limits/v1.json";
const RUST_REL: &str = "device/core/src/capabilities/runs.rs";
const TS_REL: &str = "device/console/web/src/runHonesty.ts";
const DEDUPE_SENTINEL: &str = "device/device/src/runs_dedupe.rs";
const PENDING_SENTINEL: &str = "device/device/src/runs_pending.rs";
const EXIT_SENTINEL: &str = "device/device/src/runs_exit.rs";

const STABLE_KEYS: [&str; 4] = ["accepted", "unknown", "replayed", "finalRecord"];
const AXES: [&str; 3] = ["dedupe", "exit", "worker"];
const VARIANT_KEYS: [[&str; 2]; 3] = [
    ["bootScoped64", "durable512"],
    ["detached", "supervisor"],
    ["threadFallback", "typedRefusal"],
];
const FORBIDDEN_SHAPES: [&str; 11] = [
    "/home/", "/tmp/", "C:\\", "Bearer ", "srm_", "token=", "secret=", "rm -", "sudo ", "$(", "`",
];
const FORBIDDEN_WORDS: [&str; 5] = ["succeeded", "exit 0", "completed", "sandbox", "undone"];

#[derive(Debug, PartialEq)]
struct Selection {
    dedupe: String,
    exit: String,
    worker: String,
}

#[derive(Debug, PartialEq)]
struct Resolved {
    /// (key, sentence) in contract insertion order — the parity error lists
    /// missing keys in exactly this order.
    sentences: Vec<(String, String)>,
    selection: Selection,
}

#[derive(Debug, PartialEq)]
struct Outcome {
    sentences: Vec<(String, String)>,
    rust_ok: bool,
    ts_ok: bool,
    selection: Selection,
}

pub fn run(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    // argv-ignored quirk: the mjs main() reads no argv, so any trailing
    // tokens run the check unchanged.
    let _ = args;
    let code = run_inner(root, stdout, stderr);
    // Flush before returning: `main` ends with `process::exit` (spec §1.2, T13).
    let _ = stdout.flush();
    let _ = stderr.flush();
    code
}

fn run_inner(root: &Path, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    // mjs main(): resolve first (summary prints only on success), then check.
    let resolved = match resolve_sentences(root, None) {
        Ok(resolved) => resolved,
        Err(message) => return report_error(&message, stderr),
    };
    let _ = writeln!(
        stdout,
        "run limits: {} sentences, variants {}",
        resolved.sentences.len(),
        describe_selection(&resolved.selection)
    );
    let outcome = match check_run_limits(root, false, None) {
        Ok(outcome) => outcome,
        Err(message) => return report_error(&message, stderr),
    };
    // The mjs also requires `leaks.length === 0`; leaks is hardcoded empty.
    if outcome.rust_ok && outcome.ts_ok {
        let _ = writeln!(
            stdout,
            "run limits: fixture, Rust declaration and console copy are \
             byte-for-byte identical"
        );
        0
    } else {
        let mut missing = Vec::new();
        if !outcome.rust_ok {
            missing.push(RUST_REL);
        }
        if !outcome.ts_ok {
            missing.push(TS_REL);
        }
        let _ = writeln!(
            stderr,
            "run limits: parity not established; resolved sentences are absent \
             or diverged in {}",
            missing.join(" and ")
        );
        1
    }
}

fn report_error(message: &str, stderr: &mut dyn Write) -> i32 {
    let _ = writeln!(stderr, "run limits: {message}");
    1
}

fn fail(surface: &str, message: &str) -> String {
    format!("{surface}: {message}")
}

fn describe_selection(selection: &Selection) -> String {
    format!(
        "dedupe={} exit={} worker={}",
        selection.dedupe, selection.exit, selection.worker
    )
}

/// libuv error code for a failed read, as the mjs embeds `error.code`.
fn node_error_code(error: &std::io::Error) -> String {
    match error.raw_os_error() {
        Some(2) => "ENOENT".to_owned(),
        Some(13) => "EACCES".to_owned(),
        Some(17) => "EEXIST".to_owned(),
        Some(20) => "ENOTDIR".to_owned(),
        Some(21) => "EISDIR".to_owned(),
        Some(22) => "EINVAL".to_owned(),
        Some(36) => "ENAMETOOLONG".to_owned(),
        Some(40) => "ELOOP".to_owned(),
        _ => error.to_string(),
    }
}

/// Node's `readFileSync(path, "utf8")`: bytes decoded lossy-UTF-8 (D-RL-2).
fn read_text(root: &Path, rel: &str) -> Result<String, std::io::Error> {
    let bytes = std::fs::read(root.join(rel))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn read_surface(root: &Path, rel: &str) -> Result<String, String> {
    read_text(root, rel).map_err(|error| {
        fail(
            rel,
            &format!("cannot read surface ({})", node_error_code(&error)),
        )
    })
}

fn load_contract(root: &Path) -> Result<Value, String> {
    let text = read_text(root, CONTRACT_REL).map_err(|error| {
        fail(
            CONTRACT_REL,
            &format!("cannot read fixture ({})", node_error_code(&error)),
        )
    })?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| fail(CONTRACT_REL, &format!("invalid JSON ({error})")))?;
    validate_contract(&value, CONTRACT_REL)?;
    Ok(value)
}

struct Sentinels {
    dedupe: bool,
    pending: bool,
    exit: bool,
}

fn sentinels(root: &Path) -> Sentinels {
    Sentinels {
        dedupe: root.join(DEDUPE_SENTINEL).exists(),
        pending: root.join(PENDING_SENTINEL).exists(),
        exit: root.join(EXIT_SENTINEL).exists(),
    }
}

fn resolve_sentences(root: &Path, selection: Option<&Value>) -> Result<Resolved, String> {
    let contract = load_contract(root)?;
    let present = sentinels(root);
    let resolved_selection = Selection {
        dedupe: if present.dedupe {
            "durable512"
        } else {
            "bootScoped64"
        }
        .to_owned(),
        exit: if present.pending {
            "supervisor"
        } else {
            "detached"
        }
        .to_owned(),
        worker: if present.pending {
            "typedRefusal"
        } else {
            "threadFallback"
        }
        .to_owned(),
    };

    if let Some(selection) = selection {
        assert_exact_keys(selection, &AXES, "selection")?;
        let explicit = Selection {
            dedupe: selection_axis(selection, "dedupe")?,
            exit: selection_axis(selection, "exit")?,
            worker: selection_axis(selection, "worker")?,
        };
        if explicit != resolved_selection {
            return Err(format!(
                "selection: explicit {} disagrees with files on disk ({}; \
                 runs_dedupe={} runs_pending={} runs_exit={})",
                describe_selection(&explicit),
                describe_selection(&resolved_selection),
                present.dedupe,
                present.pending,
                present.exit
            ));
        }
    }

    let literal = |path: &[&str]| -> String {
        let mut value = &contract;
        for key in path {
            value = &value[*key];
        }
        value.as_str().expect("validated string literal").to_owned()
    };
    let sentences = vec![
        ("accepted".to_owned(), literal(&["stable", "accepted"])),
        ("unknown".to_owned(), literal(&["stable", "unknown"])),
        ("replayed".to_owned(), literal(&["stable", "replayed"])),
        (
            "finalRecord".to_owned(),
            literal(&["stable", "finalRecord"]),
        ),
        (
            "dedupe".to_owned(),
            literal(&["variants", "dedupe", &resolved_selection.dedupe]),
        ),
        (
            "exit".to_owned(),
            literal(&["variants", "exit", &resolved_selection.exit]),
        ),
        (
            "worker".to_owned(),
            literal(&["variants", "worker", &resolved_selection.worker]),
        ),
    ];
    Ok(Resolved {
        sentences,
        selection: resolved_selection,
    })
}

fn selection_axis(selection: &Value, axis: &str) -> Result<String, String> {
    match selection[axis].as_str() {
        Some(value) => Ok(value.to_owned()),
        None => Err(fail(
            "selection",
            &format!("{axis} must be a variant name string"),
        )),
    }
}

fn check_run_limits(
    root: &Path,
    require_parity: bool,
    selection: Option<&Value>,
) -> Result<Outcome, String> {
    // The mjs loads the contract once before resolving (same errors, earlier).
    let _ = load_contract(root)?;
    let resolved = resolve_sentences(root, selection)?;
    let rust = read_surface(root, RUST_REL)?;
    let ts = read_surface(root, TS_REL)?;
    let mut missing_rust = Vec::new();
    let mut missing_ts = Vec::new();
    for (key, sentence) in &resolved.sentences {
        if !rust.contains(sentence.as_str()) {
            missing_rust.push(key.as_str());
        }
        if !ts.contains(sentence.as_str()) {
            missing_ts.push(key.as_str());
        }
    }
    let rust_ok = missing_rust.is_empty();
    let ts_ok = missing_ts.is_empty();
    if require_parity && !rust_ok {
        return Err(fail(
            RUST_REL,
            &format!(
                "resolved sentence(s) {} missing or diverged byte-for-byte",
                missing_rust.join(", ")
            ),
        ));
    }
    if require_parity && !ts_ok {
        return Err(fail(
            TS_REL,
            &format!(
                "resolved sentence(s) {} missing or diverged byte-for-byte",
                missing_ts.join(", ")
            ),
        ));
    }
    Ok(Outcome {
        sentences: resolved.sentences,
        rust_ok,
        ts_ok,
        selection: resolved.selection,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempRoot(PathBuf);

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_root(tag: &str) -> TempRoot {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "summrise-xtask-rl-unit-{tag}-{}-{}",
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

    fn contract() -> Value {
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

    /// Base tree: no sentinels, so the fallback variants resolve; surfaces are
    /// seeded with the base sentences.
    fn base_tree(tag: &str) -> TempRoot {
        let tree = temp_root(tag);
        let value = contract();
        write(
            &tree.0,
            CONTRACT_REL,
            &format!("{}\n", serde_json::to_string_pretty(&value).unwrap()),
        );
        let resolved = resolve_sentences(&tree.0, None).unwrap();
        let surface = resolved
            .sentences
            .iter()
            .map(|(_, sentence)| sentence.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        write(&tree.0, RUST_REL, &format!("{surface}\n"));
        write(&tree.0, TS_REL, &format!("{surface}\n"));
        tree
    }

    const BASE_SELECTION: &str =
        r#"{"dedupe":"bootScoped64","exit":"detached","worker":"threadFallback"}"#;

    #[test]
    fn resolve_reports_the_seven_sentences_in_contract_order() {
        let tree = base_tree("resolved");
        let resolved = resolve_sentences(&tree.0, None).unwrap();
        let keys: Vec<&str> = resolved
            .sentences
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(
            keys,
            [
                "accepted",
                "unknown",
                "replayed",
                "finalRecord",
                "dedupe",
                "exit",
                "worker"
            ]
        );
        assert_eq!(
            resolved.selection,
            Selection {
                dedupe: "bootScoped64".to_owned(),
                exit: "detached".to_owned(),
                worker: "threadFallback".to_owned(),
            }
        );
    }

    #[test]
    fn matching_explicit_selection_resolves_and_mismatch_is_exact() {
        let tree = base_tree("selection");
        let selection: Value = serde_json::from_str(BASE_SELECTION).unwrap();
        assert!(resolve_sentences(&tree.0, Some(&selection)).is_ok());

        for rel in [DEDUPE_SENTINEL, PENDING_SENTINEL, EXIT_SENTINEL] {
            write(&tree.0, rel, "// test-only sentinel\n");
        }
        let error = resolve_sentences(&tree.0, Some(&selection)).unwrap_err();
        assert_eq!(
            error,
            "selection: explicit dedupe=bootScoped64 exit=detached \
             worker=threadFallback disagrees with files on disk \
             (dedupe=durable512 exit=supervisor worker=typedRefusal; \
             runs_dedupe=true runs_pending=true runs_exit=true)"
        );
    }

    #[test]
    fn selection_values_must_be_strings() {
        let tree = base_tree("seltypes");
        let selection = serde_json::json!({
            "dedupe": "bootScoped64",
            "exit": 2,
            "worker": "threadFallback",
        });
        assert_eq!(
            resolve_sentences(&tree.0, Some(&selection)).unwrap_err(),
            "selection: exit must be a variant name string"
        );
    }

    #[test]
    fn empty_selection_reports_found_none() {
        let tree = base_tree("selempty");
        let selection = serde_json::json!({});
        assert_eq!(
            resolve_sentences(&tree.0, Some(&selection)).unwrap_err(),
            "selection: keys must be exactly dedupe, exit, worker (found none)"
        );
    }

    #[test]
    fn check_passing_tree_reports_both_surfaces_ok() {
        let tree = base_tree("checkok");
        let outcome = check_run_limits(&tree.0, true, None).unwrap();
        assert!(outcome.rust_ok);
        assert!(outcome.ts_ok);
        assert_eq!(outcome.sentences.len(), 7);
    }

    #[test]
    fn check_require_parity_rust_message_is_exact() {
        let tree = base_tree("checkrust");
        let path = tree.0.join(RUST_REL);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replace(
                "Alpha accepted sentence held in memory.",
                "Alpha accepted sentence held on disk.",
            ),
        )
        .unwrap();
        assert_eq!(
            check_run_limits(&tree.0, true, None).unwrap_err(),
            "device/core/src/capabilities/runs.rs: resolved sentence(s) accepted \
             missing or diverged byte-for-byte"
        );
    }

    #[test]
    fn check_require_parity_ts_message_is_exact() {
        let tree = base_tree("checkts");
        let path = tree.0.join(TS_REL);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(
            &path,
            text.replace(
                "Delta final record sentence points at the row.",
                "Delta final record sentence points at the list.",
            ),
        )
        .unwrap();
        assert_eq!(
            check_run_limits(&tree.0, true, None).unwrap_err(),
            "device/console/web/src/runHonesty.ts: resolved sentence(s) \
             finalRecord missing or diverged byte-for-byte"
        );
    }
}
