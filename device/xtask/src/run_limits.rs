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

use std::path::Path;

use serde_json::Value;

mod contract;
mod entry;
mod parse;
mod types;

pub use entry::run;
use parse::{describe_selection, fail, load_contract, read_surface, resolve_sentences};
use types::{Outcome, RUST_REL, TS_REL};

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
    use super::types::{Selection, CONTRACT_REL, DEDUPE_SENTINEL, EXIT_SENTINEL, PENDING_SENTINEL};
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
