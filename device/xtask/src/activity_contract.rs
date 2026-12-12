//! Port of `scripts/check-activity-contract.mjs` (Checks slice 5): the
//! activity-contract gate — hand-written JSON-Schema subset validation of the
//! 11 v1 fixtures, manifest/fixture cross-checks, the production import
//! guard over `device/device/src/activity_contract.rs`, and tool-verb parity
//! between that file's `tool_verb` and the table shared with this module.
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
// validator, the manifest/fixture checks and the tool-verb parity live in
// their own submodules (see
// `activity_contract/{pattern,source_guard,schema_check,fixture_check,tool_verb}.rs`);
// the parent keeps the register and the entry points.
mod fixture_check;
mod pattern;
mod schema_check;
mod source_guard;
mod tool_verb;

use fixture_check::check_fixtures;
use source_guard::check_imports;
use tool_verb::check_tool_verb_parity;

const SOURCE_REL: &str = "device/device/src/activity_contract.rs";
const CONTRACT_REL: &str = "device/activity-contract/v1";
const GROUPS: [&str; 5] = ["terminal", "browser", "files", "runs", "other"];
const STATUSES: [&str; 5] = ["running", "ok", "failed", "refused", "unknown"];

const NULL_VALUE: Value = Value::Null;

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
    let verbs = match check_tool_verb_parity(&source) {
        Ok(count) => count,
        Err(message) => return report(&message, stderr),
    };
    let _ = writeln!(
        stdout,
        "activity contract: {fixtures} fixtures, {verbs} tool verbs, and production imports passed"
    );
    0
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

fn is_object(value: &Value) -> bool {
    matches!(value, Value::Object(_))
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Object(map) => map.get(key).unwrap_or(&NULL_VALUE),
        _ => &NULL_VALUE,
    }
}

fn present<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(key),
        _ => None,
    }
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

fn is_js_integer(value: &Value) -> bool {
    match value {
        Value::Number(number) => {
            number.is_i64()
                || number.is_u64()
                || number
                    .as_f64()
                    .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
        }
        _ => false,
    }
}

fn as_integer_i128(value: &Value) -> Option<i128> {
    let number = value.as_number()?;
    if let Some(v) = number.as_i64() {
        Some(i128::from(v))
    } else if let Some(v) = number.as_u64() {
        Some(v as i128)
    } else {
        let f = number.as_f64()?;
        if f.is_finite() && f.fract() == 0.0 && f.abs() < 1.0e36 {
            Some(f as i128)
        } else {
            None
        }
    }
}

fn numbers_equal(a: &Value, b: &Value) -> bool {
    match (as_integer_i128(a), as_integer_i128(b)) {
        (Some(x), Some(y)) => x == y,
        _ => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

fn deep_equal(a: &Value, b: &Value) -> bool {
    if a.is_number() && b.is_number() {
        return numbers_equal(a, b);
    }
    match (a, b) {
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len() && xs.iter().zip(ys.iter()).all(|(x, y)| deep_equal(x, y))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            xs.len() == ys.len()
                && xs.iter().all(|(key, x)| match ys.get(key) {
                    Some(y) => deep_equal(x, y),
                    None => false,
                })
        }
        _ => a == b,
    }
}

fn js_strict_eq(a: &Value, b: &Value) -> bool {
    if a.is_number() && b.is_number() {
        return numbers_equal(a, b);
    }
    if a.is_number() != b.is_number() {
        return false;
    }
    a == b
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(number) => match as_integer_i128(value) {
            Some(v) => v != 0,
            None => number.as_f64().is_some_and(|f| f != 0.0),
        },
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn json_stringify(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

/// JS template-literal interpolation `${value}` for the scalars this
/// checker interpolates (integers render as-is via C-S5-4).
fn js_interp(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(number) => number.to_string(),
        Value::Array(items) => items
            .iter()
            .map(|item| {
                if matches!(item, Value::Null) {
                    String::new()
                } else {
                    js_interp(item)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

fn property_path(path: &str, key: &str) -> String {
    let mut chars = key.chars();
    let identifier = match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' || first == '$' => {
            chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        }
        _ => false,
    };
    if identifier {
        format!("{path}.{key}")
    } else {
        format!(
            "{path}[{}]",
            json_stringify(&Value::String(key.to_string()))
        )
    }
}

fn array_items(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests;
