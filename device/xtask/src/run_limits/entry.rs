//! The run-limits entry point, split out of `run_limits.rs`.
//!
//! [`run`] is what `xtask run-limits` calls: it ignores `args` (the mjs `main()` reads no argv),
//! resolves the variant selection, then checks byte parity. The checks themselves stay in the
//! parent.

use std::io::Write;
use std::path::Path;

use super::{check_run_limits, describe_selection, resolve_sentences, RUST_REL, TS_REL};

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
