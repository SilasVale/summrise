//! The run-limits parity check, split out of `run_limits.rs`.
//!
//! [`check_run_limits`] resolves the selection again and proves the seven resolved sentences
//! appear byte-for-byte in the Rust declaration and the console copy. The entry point and the
//! resolution layer live beside it.

use std::path::Path;

use serde_json::Value;

use super::{fail, load_contract, read_surface, resolve_sentences, Outcome, RUST_REL, TS_REL};

pub(super) fn check_run_limits(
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
