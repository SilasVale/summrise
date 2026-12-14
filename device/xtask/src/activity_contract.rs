//! Port of `scripts/check-activity-contract.mjs` (Checks slice 5): the
//! activity-contract gate — hand-written JSON-Schema subset validation of the
//! 11 v1 fixtures, manifest/fixture cross-checks, the production import
//! guard over `device/device/src/activity_contract.rs`, and tool-verb parity
//! between the contract module tree's `tool_verb` (the root file plus every
//! `.rs` submodule in `device/device/src/activity_contract/`) and the table
//! shared with this module.
//!
//! 【步0留痕】基底 `3562b8852c9716e8acf1f5c529dd4ec6355e5160` 已复测（S3 在
//! 祖先链／xtask 面与 089f44c5 差为空或已归因／S5 两新文件缺席）；
//! C-S5-3=B，不引 regex，Cargo 面零 diff；六项裁定按 l699 §1 编号写入模块头
//! 登记册，writer 不得静默决定其余任何偏差。
//!
//! Parity is byte-exact (streams and exit codes) except the deviation
//! register below. The handler ignores `args` completely (the mjs `main()`
//! reads no argv, so `--help` runs the check — that silent acceptance *is*
//! parity). There is no `extract_root` step in this module: the global
//! `--root` extraction in `main.rs` still applies, nothing else is parsed.
//! Every failure is a single first-error line on stderr with exit 1 (the
//! source's single-catch model), never the exit-2 conventions of S1/S2.
//! Read/validation order is normative: production source ->
//! `checkFixtures` (manifest -> validateManifest -> per-fixture
//! schema-load/parse/validate/cross-check, errors wrapped `{file}: `) ->
//! `checkImports` -> `checkToolVerbParity`.
//!
//! Six adjudications (C-S5-1..6, Lead rulings, implemented verbatim; the
//! writer must not silently change any of them):
//!
//! - C-S5-1=A (D-S5-1): I/O error tails are one-line
//!   `{relative literal path}: {io error}` inside the source's outer
//!   `activity contract: {message}` line, exit 1. Paths are root-relative
//!   literals (an absolute root never appears); the tail is Rust's
//!   `io::Error` display. Node's `ENOENT…open '/abs'` sentence is not
//!   replicated. IO-class assertions pin path + our tail format, not the
//!   OS message bytes.
//! - C-S5-2=A (D-S5-2): JSON errors keep the shell
//!   `{label}: invalid JSON ({tail})` with serde_json's display as the
//!   tail. Assertions pin shell + label and a non-empty tail; Node V8
//!   parse text is not replicated.
//! - C-S5-3=B: the schema `pattern` keyword is a hand-written ASCII subset
//!   matcher; no `regex` crate is introduced (`Cargo.toml`/`Cargo.lock`
//!   zero diff — confirmed, no new dependency). Supported surface:
//!   literals, `.` (any char except JS line terminators), character
//!   classes (ranges, negation, `\d\D\w\W\s\S` and simple escapes inside),
//!   anchors `^`/`$`, groups `(...)` and `(?:...)`, alternation,
//!   quantifiers `* + ? {n} {n,} {n,m}` including lazy forms, and escapes
//!   `\d\D\w\W\s\S`, `\n\r\t\f\v\0`, `\xHH`, `\uHHHH`, `\u{...}` plus
//!   literal punctuation escapes. Boundary (rejected by `inspectSchema`
//!   as `invalid regular expression (...)`, pinned in T-V1): lookaround
//!   `(?=)(?!)(?<=)(?<!`, named groups/backreferences `\1`..`\9`/`(?<name>)`,
//!   word boundaries `\b\B`, unicode-property escapes `\p\P`, control
//!   escapes `\cX`, other alphanumeric escapes, malformed quantifier
//!   bounds (`{3,2}`), repeat counts above 1000, double quantifiers, and
//!   assertions under a quantifier. The two shipped schemas use no
//!   `pattern`, so the real tree is unaffected.
//! - C-S5-4=A (D-S5-4): integers (including u64) are rendered as-is
//!   through `serde_json::Value` (`String(atMs)` and the integer face of
//!   enum/const embeddings). Float formatting does not imitate JS
//!   `Number::toString`; that divergence is registered here as D-S5-4
//!   risk and no number-formatting subsystem is written in this slice.
//!   T-V1 pins only the integer face of enum/const.
//! - C-S5-5=A (aligned to the source regex, Lead R2 ruling): the
//!   `checkImports` method face implements the source regex
//!   `/\.\s*(?:read|read_exact|write|write_all|flush)\s*\(/` verbatim
//!   in caliber: the dot anchors the match (whitespace before the dot
//!   is irrelevant, so `x .read(` hits), JS `\s*` after the dot is
//!   skipped (`x. read(` hits), and `\s*` before `(` is skipped
//!   (`x.read (` hits); the method name is still compared in full, so
//!   `x.read_to_string(` does not hit the method face (its rejection
//!   comes from the reader/writer identifier table, asserted at the
//!   error-string layer). T-V3 pins the three spaced forms positive
//!   and near-name/no-paren forms negative, plus masking and
//!   `#[cfg(test)]` exclusion. Regression note: the pre-alignment
//!   narrowing (pre-dot break + tight `(`) pinned those spaced forms
//!   negative — a false-negative face vs the source regex; the
//!   near-name negatives stay pinned so the aligned scan does not
//!   over-broaden into false positives.
//! - C-S5-6=A (fragility register): `rustToolVerbMap` copies the naive
//!   brace counting on the *unstripped* source starting at `fn tool_verb(`
//!   (braces inside strings count, so a `"}"` inside the function closes
//!   it early). It is deliberately not "hardened" to stripped-source
//!   counting; T-S2/T-V verb tests pin the naive result.
//!
//! Other registered notes:
//!
//! - `inspectSchema`'s `seen` identity set has no port counterpart: a
//!   parsed JSON tree has no sharing or cycles reachable from the CLI,
//!   and a Rust `Value` tree is finite by construction.
//! - Deep equality is `serde_json::Value` equality extended with JS
//!   numeric equality (1 == 1.0), matching `isDeepStrictEqual` on the
//!   JSON surface, except the D-S5-4 float-text divergence above.
//! - File reads decode lossy UTF-8 like Node's `readFileSync(.., "utf8")`
//!   (Slice 1 D3 / run-limits D-RL-2 precedent).

use std::io::Write;
use std::path::Path;

use serde_json::Value;

// Split cuts: the `pattern` matcher, the source guard, the JSON-Schema
// validator, the manifest/fixture checks, the tool-verb parity and the
// generic JS-semantics helpers live in their own submodules (see
// `activity_contract/{pattern,source_guard,schema_check,fixture_check,tool_verb,js_value}.rs`);
// the parent keeps the register and the entry points.
mod fixture_check;
mod js_value;
mod pattern;
mod schema_check;
mod source_guard;
mod tool_verb;

use fixture_check::check_fixtures;
use source_guard::check_imports;
use tool_verb::check_tool_verb_parity;

const SOURCE_REL: &str = "device/device/src/activity_contract.rs";
const SOURCE_DIR_REL: &str = "device/device/src/activity_contract";
const CONTRACT_REL: &str = "device/activity-contract/v1";
const GROUPS: [&str; 5] = ["terminal", "browser", "files", "runs", "other"];
const STATUSES: [&str; 5] = ["running", "ok", "failed", "refused", "unknown"];

pub fn run(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    // argv-ignored quirk: the mjs main() reads no argv, so any trailing
    // tokens run the check unchanged (even `--help`).
    let _ = args;
    let code = run_inner(root, stdout, stderr);
    // Flush before returning: `main` ends with `process::exit` (spec §1.2, T13).
    let _ = stdout.flush();
    let _ = stderr.flush();
    code
}

fn run_inner(root: &Path, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let report = |message: &str, stderr: &mut dyn Write| -> i32 {
        let _ = writeln!(stderr, "activity contract: {message}");
        1
    };
    // Normative read order: production source first (its absence outranks
    // every fixture error), then fixtures, then imports, then verb parity.
    let source = match read_lossy(&root.join(SOURCE_REL), SOURCE_REL) {
        Ok(source) => source,
        Err(message) => return report(&message, stderr),
    };
    let fixtures = match check_fixtures(&root.join(CONTRACT_REL), CONTRACT_REL) {
        Ok(count) => count,
        Err(message) => return report(&message, stderr),
    };
    if let Err(message) = check_imports(&source, "activity_contract.rs") {
        return report(&message, stderr);
    }
    let tree = match read_contract_tree(root, &source) {
        Ok(tree) => tree,
        Err(message) => return report(&message, stderr),
    };
    let verbs = match check_tool_verb_parity(&tree) {
        Ok(count) => count,
        Err(message) => return report(&message, stderr),
    };
    let _ = writeln!(
        stdout,
        "activity contract: {fixtures} fixtures, {verbs} tool verbs, and production imports passed"
    );
    0
}

/// The contract module tree's text for the tool-verb parity check: the root
/// file (already read for the imports check, which reads the root alone)
/// plus every `.rs` submodule in sorted order, joined with `"\n"` — mirroring
/// `readContractTree()` in `scripts/check-activity-contract.mjs`, because the
/// split moved `tool_verb` out of the root file into a submodule. A missing
/// submodule directory means no submodules (a copied tree may hold only the
/// root stub); any other read failure keeps the C-S5-1 relative-path tail.
fn read_contract_tree(root: &Path, source: &str) -> Result<String, String> {
    let dir = root.join(SOURCE_DIR_REL);
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(source.to_owned());
        }
        Err(error) => return Err(format!("{SOURCE_DIR_REL}: {error}")),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("{SOURCE_DIR_REL}: {error}"))?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "rs") {
            files.push(path);
        }
    }
    files.sort();
    let mut tree = source.to_owned();
    for path in &files {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy())
            .unwrap_or_default();
        let rel = format!("{SOURCE_DIR_REL}/{name}");
        tree.push('\n');
        tree.push_str(&read_lossy(path, &rel)?);
    }
    Ok(tree)
}

fn read_lossy(path: &Path, rel: &str) -> Result<String, String> {
    std::fs::read(path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .map_err(|error| format!("{rel}: {error}"))
}

fn parse_json(text: &str, label: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|error| format!("{label}: invalid JSON ({error})"))
}

fn fail(path: &str, message: &str) -> String {
    format!("{path}: {message}")
}

#[cfg(test)]
mod tests;
