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

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use serde_json::Value;

// Split cuts: the `pattern` subset matcher, the production source guard
// and the JSON-Schema subset validator live in their own submodules (see
// `activity_contract/{pattern,source_guard,schema_check}.rs`); the parent
// keeps the register and the manifest/fixture checks.
mod fixture_check;
mod pattern;
mod schema_check;
mod source_guard;

use fixture_check::check_fixtures;
use source_guard::{check_imports, skip_ws};

const SOURCE_REL: &str = "device/device/src/activity_contract.rs";
const CONTRACT_REL: &str = "device/activity-contract/v1";
const GROUPS: [&str; 5] = ["terminal", "browser", "files", "runs", "other"];
const STATUSES: [&str; 5] = ["running", "ok", "failed", "refused", "unknown"];
const TOOL_VERBS: [(&str, &str); 24] = [
    ("runs.exec", "run a command"),
    ("runs.get", "read a run"),
    ("runs.list", "list runs"),
    ("runs.status", "check a run's status"),
    ("forward.add", "add a forward rule"),
    ("forward.remove", "remove a forward rule"),
    ("forward.list", "list forward rules"),
    ("terminal.open", "open a terminal"),
    ("terminal.create", "open a terminal"),
    ("terminal.write", "type into a terminal"),
    ("terminal.read", "read a terminal"),
    ("terminal.close", "close a terminal"),
    ("files.read", "read a file"),
    ("files.write", "write a file"),
    ("files.list", "list files"),
    ("screen.capture", "look at the screen"),
    ("state.get", "read device state"),
    ("browser.open", "open a browser"),
    ("browser.navigate", "navigate a browser"),
    ("monitor.add", "watch an endpoint"),
    ("monitor.list", "list watches"),
    ("monitor.probe", "probe an endpoint"),
    ("monitor.remove", "stop watching an endpoint"),
    ("monitor.status", "read a watch's status"),
];
// Exact strings shared byte-for-byte with activity_contract.rs::tool_verb.
const REQUIRED_TOOL_VERBS: [(&str, &str); 14] = [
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

fn rust_tool_verb_map(source: &str) -> Result<HashMap<String, String>, String> {
    let Some(start) = source.find("fn tool_verb(") else {
        return Err(fail(
            "activity_contract.rs",
            "tool_verb function is missing",
        ));
    };
    let chars: Vec<char> = source.chars().collect();
    // Byte index of `start` converted to a char index.
    let start_char = source[..start].chars().count();
    let Some(open) = (start_char..chars.len()).find(|&i| chars[i] == '{') else {
        return Err(fail("activity_contract.rs", "unclosed tool_verb function"));
    };
    // C-S5-6: naive brace counting on the unstripped source.
    let mut depth: i64 = 0;
    let mut end: Option<usize> = None;
    for (index, &ch) in chars.iter().enumerate().skip(open) {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' {
            depth -= 1;
            if depth == 0 {
                end = Some(index);
                break;
            }
        }
    }
    let Some(end) = end else {
        return Err(fail("activity_contract.rs", "unclosed tool_verb function"));
    };
    let body: Vec<char> = chars[open..=end].to_vec();
    let mut verbs: HashMap<String, String> = HashMap::new();
    let mut i = 0usize;
    while i < body.len() {
        if body[i] != '"' {
            i += 1;
            continue;
        }
        match parse_verb_arm(&body, i) {
            Some((names, value, next)) => {
                for name in names {
                    verbs.insert(name, value.clone());
                }
                i = next;
            }
            None => i += 1,
        }
    }
    Ok(verbs)
}

fn parse_verb_arm(body: &[char], start: usize) -> Option<(Vec<String>, String, usize)> {
    let mut i = start;
    let mut names: Vec<String> = Vec::new();
    loop {
        if body.get(i) != Some(&'"') {
            return None;
        }
        let content_start = i + 1;
        let mut j = content_start;
        while j < body.len() && body[j] != '"' {
            j += 1;
        }
        if j >= body.len() || j == content_start {
            return None;
        }
        names.push(body[content_start..j].iter().collect());
        i = j + 1;
        i = skip_ws(body, i);
        if body.get(i) == Some(&'|') {
            i += 1;
            i = skip_ws(body, i);
            continue;
        }
        break;
    }
    if !body[i..].starts_with(&['=', '>']) {
        return None;
    }
    i += 2;
    i = skip_ws(body, i);
    if body.get(i) != Some(&'"') {
        return None;
    }
    let value_start = i + 1;
    let mut j = value_start;
    while j < body.len() && body[j] != '"' {
        j += 1;
    }
    if j >= body.len() {
        return None;
    }
    let value: String = body[value_start..j].iter().collect();
    Some((names, value, j + 1))
}

fn check_tool_verb_parity(source: &str) -> Result<usize, String> {
    let rust_verbs = rust_tool_verb_map(source)?;
    let js_verbs: HashMap<&str, &str> = TOOL_VERBS.iter().copied().collect();
    for (tool, expected) in REQUIRED_TOOL_VERBS {
        if js_verbs.get(tool) != Some(&expected) {
            return Err(fail(
                "check-activity-contract.mjs",
                &format!("toolVerbs '{tool}' must be '{expected}'"),
            ));
        }
        if rust_verbs.get(tool).map(String::as_str) != Some(expected) {
            return Err(fail(
                "activity_contract.rs",
                &format!("tool_verb '{tool}' must be '{expected}'"),
            ));
        }
    }
    Ok(REQUIRED_TOOL_VERBS.len())
}

#[cfg(test)]
mod tests {
    use super::fixture_check::{
        activity_adapter_output, check_projection, manifest_name_form, validate_fixture,
        validate_manifest, workspace_adapter_output,
    };
    use super::pattern::pattern_matches;
    use super::schema_check::validate_schema;
    use super::source_guard::{
        reader_writer_methods_hit, ALLOWED_STD_MODULES, FORBIDDEN_IDENTIFIERS,
    };
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn contract_dir() -> PathBuf {
        repo_root().join(CONTRACT_REL)
    }

    fn load_json(path: &Path) -> Value {
        let text = std::fs::read_to_string(path).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn load_manifest() -> Value {
        load_json(&contract_dir().join("fixtures/manifest.json"))
    }

    fn load_schemas() -> HashMap<String, Value> {
        let mut schemas = HashMap::new();
        for name in ["workspace.schema.json", "activity.schema.json"] {
            schemas.insert(name.to_string(), load_json(&contract_dir().join(name)));
        }
        schemas
    }

    fn load_fixture(name: &str) -> Value {
        load_json(&contract_dir().join("fixtures").join(name))
    }

    fn entry_for<'a>(manifest: &'a Value, file: &str) -> &'a Value {
        array_items(field(manifest, "fixtures"))
            .into_iter()
            .find(|entry| field(entry, "file").as_str() == Some(file))
            .unwrap_or_else(|| panic!("manifest entry {file}"))
    }

    fn mut_at<'a>(value: &'a mut Value, steps: &[&str]) -> &'a mut Value {
        let mut current = value;
        for step in steps {
            current = match current {
                Value::Object(map) => map.get_mut(*step).unwrap_or_else(|| panic!("key {step}")),
                Value::Array(items) => {
                    let index: usize = step.parse().unwrap();
                    items.get_mut(index).unwrap()
                }
                _ => panic!("cannot descend at {step}"),
            };
        }
        current
    }

    fn remove_at(value: &mut Value, steps: &[&str]) {
        let (last, parents) = steps.split_last().unwrap();
        match mut_at(value, parents) {
            Value::Object(map) => {
                map.remove(*last);
            }
            _ => panic!("remove parent is not an object"),
        }
    }

    fn set_at(value: &mut Value, steps: &[&str], new: Value) {
        *mut_at(value, steps) = new;
    }

    fn insert_at(value: &mut Value, steps: &[&str], new: Value) {
        let (last, parents) = steps.split_last().unwrap();
        match mut_at(value, parents) {
            Value::Object(map) => {
                map.insert((*last).to_string(), new);
            }
            _ => panic!("insert parent is not an object"),
        }
    }

    fn expect_fixture_err(file: &str, mutate: impl FnOnce(&mut Value), expected: &str) {
        let manifest = load_manifest();
        let schemas = load_schemas();
        let mut fixture = load_fixture(file);
        mutate(&mut fixture);
        let entry = entry_for(&manifest, file).clone();
        assert_eq!(
            validate_fixture(&fixture, &entry, &schemas).unwrap_err(),
            expected,
            "{file}"
        );
    }

    fn expect_fixture_ok(file: &str, mutate: impl FnOnce(&mut Value)) {
        let manifest = load_manifest();
        let schemas = load_schemas();
        let mut fixture = load_fixture(file);
        mutate(&mut fixture);
        let entry = entry_for(&manifest, file).clone();
        validate_fixture(&fixture, &entry, &schemas).unwrap_or_else(|e| panic!("{file}: {e}"));
    }

    fn parse(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    fn schema_err(value: &str, schema: &str) -> String {
        validate_schema(&parse(value), &parse(schema)).unwrap_err()
    }

    fn imports_err(source: &str) -> String {
        check_imports(source, "activity_contract.rs").unwrap_err()
    }

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_dir(tag: &str) -> TempDir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "summrise-xtask-ac-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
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

    fn fresh_copy(tag: &str) -> TempDir {
        let temp = temp_dir(tag);
        copy_recursive(&contract_dir(), &temp.0);
        temp
    }

    fn write_json(path: &Path, value: &Value) {
        std::fs::write(path, serde_json::to_string(value).unwrap()).unwrap();
    }

    // ─── T-V1 schema synthetic ──────────────────────────────────────────

    #[test]
    fn t_v1_items_validates_every_element() {
        let schema = r#"{"type":"array","items":{"type":"integer"}}"#;
        validate_schema(&parse("[1,2]"), &parse(schema)).unwrap();
        assert_eq!(
            schema_err(r#"[1,"2"]"#, schema),
            "$[1] (items): $[1]: expected type integer, got string"
        );
    }

    #[test]
    fn t_v1_prefix_items_positional_and_items_false() {
        let schema =
            r#"{"type":"array","prefixItems":[{"const":"head"},{"type":"integer"}],"items":false}"#;
        validate_schema(&parse(r#"["head",2]"#), &parse(schema)).unwrap();
        assert_eq!(
            schema_err(r#"[2,"head"]"#, schema),
            r#"$[0] (prefixItems): $[0]: expected const "head""#
        );
        assert_eq!(
            schema_err(r#"["head",2,true]"#, schema),
            "$[2] (items): $[2]: value is forbidden by false schema"
        );
    }

    #[test]
    fn t_v1_ref_pattern_unique_and_additional_properties() {
        let schema = r##"{"type":"object","$defs":{"identifier":{"type":"string","pattern":"^[a-z]+$"}},"properties":{"id":{"$ref":"#/$defs/identifier"},"tags":{"type":"array","uniqueItems":true}},"required":["id","tags"],"additionalProperties":false}"##;
        validate_schema(&parse(r#"{"id":"abc","tags":["a","b"]}"#), &parse(schema)).unwrap();
        assert_eq!(
            schema_err(r#"{"id":"A","tags":[]}"#, schema),
            "$.id: must match pattern ^[a-z]+$"
        );
        assert_eq!(
            schema_err(r#"{"id":"abc","tags":["a","a"]}"#, schema),
            "$.tags[1]: duplicate item violates uniqueItems"
        );
        assert_eq!(
            schema_err(r#"{"id":"abc","tags":[],"extra":true}"#, schema),
            "$.extra: additionalProperties forbids this property"
        );
    }

    #[test]
    fn t_v1_inspect_rejects_bad_schema_shapes() {
        let cases: Vec<(&str, &str, &str)> = vec![
            (
                r#""abc""#,
                r#"{"type":"string","minLength":2}"#,
                "$schema: unsupported schema keyword 'minLength'",
            ),
            (
                "1",
                r#"{"type":[]}"#,
                "$schema.type: unsupported or empty type",
            ),
            (
                "1",
                r#"{"type":["bogus"]}"#,
                "$schema.type: unsupported or empty type",
            ),
            (
                "1",
                r#"{"required":"id"}"#,
                "$schema.required: required must be an array of property names",
            ),
            (
                "1",
                r#"{"required":[1]}"#,
                "$schema.required: required must be an array of property names",
            ),
            ("1", r#"{"enum":{}}"#, "$schema.enum: enum must be an array"),
            (
                "1",
                r#"{"minimum":"1"}"#,
                "$schema.minimum: minimum must be a finite number",
            ),
            (
                "1",
                r#"{"maximum":null}"#,
                "$schema.maximum: maximum must be a finite number",
            ),
            (
                "1",
                r#"{"minItems":-1}"#,
                "$schema.minItems: minItems must be a non-negative integer",
            ),
            (
                "1",
                r#"{"minItems":1.5}"#,
                "$schema.minItems: minItems must be a non-negative integer",
            ),
            (
                "1",
                r#"{"uniqueItems":"yes"}"#,
                "$schema.uniqueItems: uniqueItems must be boolean",
            ),
            (
                "1",
                r#"{"pattern":123}"#,
                "$schema.pattern: pattern must be a string",
            ),
            (
                "1",
                r#"{"$defs":[]}"#,
                "$schema.$defs: $defs must be an object",
            ),
            (
                "1",
                r#"{"properties":[]}"#,
                "$schema.properties: properties must be an object",
            ),
            (
                "1",
                r#"{"items":123}"#,
                "$schema.items: schema must be an object or boolean",
            ),
            (
                "1",
                r#"{"prefixItems":{}}"#,
                "$schema.prefixItems: prefixItems must be an array",
            ),
            (
                "1",
                r#"{"$defs":{"x":{"bogus":1}}}"#,
                "$schema.$defs.x: unsupported schema keyword 'bogus'",
            ),
            (
                "1",
                r#"{"properties":{"x":{"bogus":1}}}"#,
                "$schema.properties.x: unsupported schema keyword 'bogus'",
            ),
            (
                "1",
                r#"{"$ref":"https://example.invalid/x"}"#,
                "$schema.$ref: only local JSON-pointer $ref values are supported",
            ),
            ("1", "123", "$schema: schema must be an object or boolean"),
        ];
        for (value, schema, expected) in cases {
            assert_eq!(schema_err(value, schema), expected, "{schema}");
        }
        for schema in [r#"{"pattern":"["}"#, r#"{"pattern":"(?=a)a"}"#] {
            let err = schema_err("1", schema);
            assert!(
                err.starts_with("$schema.pattern: invalid regular expression (")
                    && err.ends_with(')'),
                "{schema}: {err}"
            );
        }
    }

    #[test]
    fn t_v1_type_enum_const_bounds_and_ref_quirks() {
        assert_eq!(
            schema_err("1", r#"{"type":["string","null"]}"#),
            "$: expected type string or null, got number"
        );
        assert_eq!(
            schema_err("3", r#"{"enum":[1,2]}"#),
            "$: value 3 is not in enum"
        );
        assert_eq!(schema_err("2", r#"{"const":1}"#), "$: expected const 1");
        assert_eq!(
            schema_err("2.5", r#"{"const":1.5}"#),
            "$: expected const 1.5"
        );
        assert_eq!(schema_err("3", r#"{"minimum":5}"#), "$: must be >= 5");
        assert_eq!(schema_err("3", r#"{"maximum":2}"#), "$: must be <= 2");
        assert_eq!(
            schema_err("[1]", r#"{"minItems":2}"#),
            "$: must contain at least 2 items"
        );
        assert_eq!(
            schema_err("[1,2,3]", r#"{"maxItems":2}"#),
            "$: must contain at most 2 items"
        );
        assert_eq!(
            schema_err("{}", r#"{"type":"object","required":["weird-key"]}"#),
            "$[\"weird-key\"]: required property is missing"
        );
        assert_eq!(
            schema_err(
                r#"{"x":"s"}"#,
                r#"{"type":"object","properties":{},"additionalProperties":{"type":"integer"}}"#
            ),
            "$.x: expected type integer, got string"
        );
        validate_schema(&parse("{}"), &parse(r#"{"additionalProperties":true}"#)).unwrap();
        assert_eq!(
            validate_schema(&parse("1"), &parse("false")).unwrap_err(),
            "$: value is forbidden by false schema"
        );
        validate_schema(&parse("1"), &parse("true")).unwrap();
        assert_eq!(
            schema_err(
                "1",
                r##"{"$defs":{"a":{"$ref":"#/$defs/a"}},"$ref":"#/$defs/a"}"##
            ),
            "$: recursive $ref '#/$defs/a' is not supported"
        );
        assert_eq!(
            schema_err("1", r##"{"$ref":"#/$defs/nope"}"##),
            "$.$ref: unresolved local $ref '#/$defs/nope'"
        );
        // $ref does not return: sibling `minimum` still applies.
        assert_eq!(
            schema_err(
                "3",
                r##"{"$defs":{"n":{"type":"integer"}},"$ref":"#/$defs/n","minimum":5}"##
            ),
            "$: must be >= 5"
        );
    }

    #[test]
    fn t_v1_pattern_subset_support_and_boundary() {
        // C-S5-3=B supported surface (module header register).
        let cases: Vec<(&str, &str, bool)> = vec![
            ("^[a-z]+$", "abc", true),
            ("^[a-z]+$", "Abc", false),
            ("\\d{2,3}", "a123b", true),
            ("\\d{2,3}", "a1b", false),
            ("(ab|cd)+", "xcdabx", true),
            ("a.*b", "aXb", true),
            ("a.*b", "aXc", false),
            ("[^0-9]+", "abc", true),
            ("[^0-9]+", "123", false),
            ("\\w+", "!!a", true),
            ("a\\.b", "a.b", true),
            ("a\\.b", "axb", false),
            ("(?:ab)+", "abab", true),
            ("\\x41+", "AA", true),
            ("\\u0041", "A", true),
            ("\\s", "a b", true),
            ("^a{2}$", "aa", true),
            ("^a{2}$", "a", false),
            ("a+?", "aaa", true),
            ("[a-cx-z]+", "abcxyz", true),
            ("colou?r", "color", true),
            ("colou?r", "colour", true),
        ];
        for (pattern, text, expected) in cases {
            assert_eq!(
                pattern_matches(pattern, text).unwrap(),
                expected,
                "{pattern} on {text}"
            );
        }
        // Boundary (registered): outside the subset is rejected at
        // inspect time, never silently approximated.
        for pattern in [
            "(?=a)a",
            "(?!a)a",
            "(?<=a)b",
            "(?<name>a)",
            "\\1",
            "\\bword\\b",
            "\\p{L}",
            "a**",
            "[a-",
            "(abc",
            "a{3,2}",
        ] {
            assert!(pattern_matches(pattern, "a").is_err(), "{pattern}");
            let schema = format!(
                r#"{{"pattern":{}}}"#,
                json_stringify(&Value::String(pattern.to_string()))
            );
            let err = validate_schema(&parse("\"a\""), &parse(&schema)).unwrap_err();
            assert!(
                err.starts_with("$schema.pattern: invalid regular expression ("),
                "{pattern}: {err}"
            );
        }
    }

    // ─── T-V2 import guard allowed surface ──────────────────────────────

    #[test]
    fn t_v2_std_allowlist_complete() {
        for module in ALLOWED_STD_MODULES {
            let source = format!("use std::{module};\n");
            assert_eq!(
                check_imports(&source, "activity_contract.rs").unwrap(),
                1,
                "{module}"
            );
        }
    }

    #[test]
    fn t_v2_grouped_std_roots_and_nested_groups() {
        for snippet in [
            "use std::{collections::BTreeMap, fmt};",
            "use std::{collections::{BTreeMap, HashMap}, fmt::{self, Display}};",
        ] {
            check_imports(snippet, "activity_contract.rs")
                .unwrap_or_else(|e| panic!("{snippet}: {e}"));
        }
    }

    #[test]
    fn t_v2_self_serde_prelude_and_local_types_allowed() {
        check_imports(
            r#"
    use self::local::Thing;
    use serde::{Deserialize, Serialize};
    use serde_json::{json, to_string, Value};
    use std::collections::{BTreeMap, HashMap};
    use std::fmt;
    struct Thing;
    enum LocalError { Missing }
    impl Thing {
      fn make() -> Self { Thing }
      fn render(&self) -> Option<String> { None }
    }
    fn run() -> Result<Vec<String>, LocalError> {
      let _ = LocalError::Missing;
      let _ = Thing::make();
      let _ = serde_json::to_string(&json!({"ok": true}));
      Ok(Vec::new())
    }
  "#,
            "activity_contract.rs",
        )
        .unwrap();
    }

    // ─── T-V3 import guard denied surface ───────────────────────────────

    #[test]
    fn t_v3_bare_std_and_aliased_roots_denied_exact() {
        let root_msg = "activity_contract.rs: denied: std module '(root)' is not allowlisted";
        assert_eq!(imports_err("use std;"), root_msg);
        for snippet in [
            "use std as hidden; use hidden::fs;",
            "use std::{self as hidden}; use hidden::fs;",
            "use std as hidden; use hidden::net;",
        ] {
            assert_eq!(imports_err(snippet), root_msg, "{snippet}");
        }
        for snippet in [
            "use serde as hidden; use hidden::fs;",
            "use serde_json as hidden; use hidden::net;",
            "use serde::{self as hidden}; use hidden::fs;",
        ] {
            assert_eq!(
                imports_err(snippet),
                "activity_contract.rs: denied: external path root 'hidden' is not allowlisted",
                "{snippet}"
            );
        }
    }

    #[test]
    fn t_v3_unsafe_std_modules_and_bare_paths_denied_exact() {
        let cases: Vec<(&str, &str)> = vec![
            (
                "use std::{fmt, fs};",
                "activity_contract.rs: denied: std module 'fs' is not allowlisted",
            ),
            (
                "use std::{collections::BTreeMap, net::TcpStream};",
                "activity_contract.rs: denied: std module 'net' is not allowlisted",
            ),
            (
                "use std as hidden; hidden::net::TcpStream;",
                "activity_contract.rs: denied: std module '(root)' is not allowlisted",
            ),
            (
                "use std::{self as hidden}; hidden::net::TcpStream;",
                "activity_contract.rs: denied: std module '(root)' is not allowlisted",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(imports_err(source), expected, "{source}");
        }
        // Bare `std::…` in body position reaches the final bare-path scan,
        // which checks the root alone — the source's `(root)` message.
        let root_msg = "activity_contract.rs: denied: std module '(root)' is not allowlisted";
        for snippet in [
            "std::fs::read(\"file\");",
            "std :: fs :: read(\"file\");",
            "std /* gap */ :: /* gap */ fs :: read(\"file\");",
        ] {
            assert_eq!(imports_err(snippet), root_msg, "{snippet}");
        }
        let module_cases: Vec<(&str, &str)> = vec![
            ("use std::net::TcpStream;", "net"),
            ("use std::process::Command;", "process"),
            ("use std::env;", "env"),
            ("use std::time::SystemTime;", "time"),
            ("use std::io::{Read, Write};", "io"),
            ("use std::thread;", "thread"),
            ("use std::sync::Mutex;", "sync"),
            ("use std::path::Path;", "path"),
            ("use std::ffi::CString;", "ffi"),
            ("use std::os::unix::fs::MetadataExt;", "os"),
        ];
        for (source, module) in module_cases {
            assert_eq!(
                imports_err(source),
                format!("activity_contract.rs: denied: std module '{module}' is not allowlisted"),
                "{source}"
            );
        }
    }

    #[test]
    fn t_v3_crate_and_super_denied_exact() {
        let cases: Vec<(&str, &str)> = vec![
            (
                "use crate::panel;",
                "activity_contract.rs: denied: parent/crate path 'crate::panel' is forbidden",
            ),
            (
                "crate::panel::render();",
                "activity_contract.rs: denied: parent/crate path 'crate' is forbidden",
            ),
            (
                "crate :: panel :: render();",
                "activity_contract.rs: denied: parent/crate path 'crate' is forbidden",
            ),
            (
                "crate /* gap */ :: /* gap */ panel :: render();",
                "activity_contract.rs: denied: parent/crate path 'crate' is forbidden",
            ),
            (
                "use super::fsutil;",
                "activity_contract.rs: denied: parent/crate path 'super::fsutil' is forbidden",
            ),
            (
                "super::identity::id();",
                "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
            ),
            (
                "super :: identity :: id();",
                "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
            ),
            (
                "super /* gap */ :: /* gap */ identity :: id();",
                "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
            ),
            (
                "super::some_module::thing();",
                "activity_contract.rs: denied: parent/crate path 'super' is forbidden",
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(imports_err(source), expected, "{source}");
        }
    }

    #[test]
    fn t_v3_forbidden_identifiers_and_external_roots_exact() {
        for (source, root) in [
            ("use maud::html;", "maud"),
            ("use axum::Router;", "axum"),
            ("use tokio::task;", "tokio"),
            ("use chrono::Utc;", "chrono"),
            ("use summrise_ui::Button;", "summrise_ui"),
        ] {
            assert_eq!(
                imports_err(source),
                format!(
                    "activity_contract.rs: denied: external path root '{root}' is not allowlisted"
                ),
                "{source}"
            );
        }
        // Every table entry as a bare identifier (the whole register).
        for identifier in FORBIDDEN_IDENTIFIERS {
            assert_eq!(
                imports_err(&format!("fn forbidden(value: &{identifier}) {{}}\n")),
                format!("activity_contract.rs: denied: forbidden identifier '{identifier}'"),
                "{identifier}"
            );
        }
        // Forbidden identifiers hiding inside allowlisted use trees are
        // still caught (the forbidden scan runs before uses are masked).
        for (source, identifier) in [
            ("use std::collections::Audit;", "Audit"),
            ("use self::panel_token;", "panel_token"),
            ("use serde::SystemTime;", "SystemTime"),
        ] {
            assert_eq!(
                imports_err(source),
                format!("activity_contract.rs: denied: forbidden identifier '{identifier}'"),
                "{source}"
            );
        }
    }

    #[test]
    fn t_v3_include_macros_and_path_attributes_denied_exact() {
        let include_msg =
            "activity_contract.rs: denied: source/file inclusion macros are forbidden";
        for snippet in [
            "include!(\"impure.rs\");",
            "include ! (\"impure.rs\");",
            "include /* gap */ ! /* gap */ (\"impure.rs\");",
            "include_str!(\"fixture.txt\");",
            "include_str ! (\"fixture.txt\");",
            "include_str/* gap */!(\"fixture.txt\");",
            "include_bytes!(\"fixture.bin\");",
            "include_bytes ! (\"fixture.bin\");",
            "include_bytes/* gap */!(\"fixture.bin\");",
            "include_concat!(\"impure\", \".rs\");",
            "include_from_file!(\"impure.rs\");",
        ] {
            assert_eq!(imports_err(snippet), include_msg, "{snippet}");
        }
        let path_msg = "activity_contract.rs: denied: #[path] attributes are forbidden";
        for snippet in [
            "#[path = \"impure.rs\"] mod impure;",
            "#[path=\"impure.rs\"] mod impure;",
            "#[ path = \"impure.rs\" ] mod impure;",
            "#[path /* gap */ = /* gap */ \"impure.rs\"] mod impure;",
            "#[path = concat!(\"impure\", \".rs\")] mod impure;",
            "#[cfg_attr(unix, path = \"impure.rs\")] mod impure;",
            "#[r#path = \"impure.rs\"] mod impure;",
        ] {
            assert_eq!(imports_err(snippet), path_msg, "{snippet}");
        }
    }

    #[test]
    fn t_v3_reader_writer_rules_and_method_boundary_c_s5_5() {
        let denied = "activity_contract.rs: denied: reader/writer I/O helpers are forbidden";
        for snippet in [
            "serde_json::from_reader(reader);",
            "serde_json::to_writer(writer, &value);",
            "use serde_json::{from_reader, to_writer};",
            // Rejected by the identifier table (`read_to_string`); the
            // method face itself does not hit — see predicate asserts.
            "reader.read_to_string(&mut text);",
            "writer.write_all(bytes);",
            "value.read(buf);",
            "value.write(buf);",
            "value.flush();",
        ] {
            assert_eq!(imports_err(snippet), denied, "{snippet}");
        }
        // Use-tree parsing (std allowlist) fires before the identifier
        // scan, so a BufReader import is denied at the std layer.
        assert_eq!(
            imports_err("use std::io::BufReader;"),
            "activity_contract.rs: denied: std module 'io' is not allowlisted"
        );
        // C-S5-5 boundary at the predicate layer, aligned to the source
        // regex `/\.\s*(?:read|read_exact|write|write_all|flush)\s*\(/`
        // (mjs:40): full-name comparison, with JS `\s*` admitted after
        // the dot and before `(` and pre-dot whitespace irrelevant.
        // The three spaced forms were pinned negative before the
        // alignment (false negatives vs the source); near-name and
        // no-paren forms stay negative so the scan cannot over-broaden
        // into false positives.
        for (code, expected) in [
            (".read(x)", true),
            ("value.read(x)", true),
            ("value.write(x)", true),
            ("foo().write_all(x)", true),
            ("foo().read_exact(x)", true),
            ("value.flush()", true),
            ("x .read(", true),
            ("x. read(", true),
            ("x.read (", true),
            ("x\t.\nread\t(", true),
            ("x . read\t(", true),
            ("value.flush (", true),
            ("x.read_to_string(", false),
            ("x.read_to_end(", false),
            ("x.write_to(", false),
            ("x.readx(", false),
            ("x.read", false),
        ] {
            assert_eq!(reader_writer_methods_hit(code), expected, "{code}");
        }
        // The spaced faces hit the whole guard, exactly as the source
        // regex rejects them.
        assert_eq!(imports_err("x .read(1); y. write(2); z.read (3);"), denied);
    }

    #[test]
    fn t_v3_env_access_denied_exact() {
        let denied = "activity_contract.rs: denied: environment/timezone access is forbidden";
        for snippet in [
            "env!(\"HOME\")",
            "option_env!(\"HOME\")",
            "env ! (\"HOME\")",
            "getenv(\"HOME\")",
            "setenv(\"A\", \"B\")",
            "let _ = localtime();",
            "let _ = gmtime();",
            "tzset();",
        ] {
            assert_eq!(imports_err(snippet), denied, "{snippet}");
        }
        assert_eq!(
            imports_err("use std::env;"),
            "activity_contract.rs: denied: std module 'env' is not allowlisted"
        );
        assert_eq!(
            imports_err("std::env::var(\"HOME\");"),
            "activity_contract.rs: denied: std module '(root)' is not allowlisted"
        );
    }

    #[test]
    fn t_v3_masking_immunity_cfg_test_and_scanner_edges() {
        let masked = r##"
    // use crate::panel; std::fs::read panel_token
    /* use super::identity; std::process::Command */
    const TEXT: &str = "use crate::panel; std::env::var";
    const RAW: &str = r#"use super::fsutil; std::net::TcpStream"#;
    const BRACE: char = '{';
    // include!("impure.rs"); #[path = "impure.rs"]
    const INCLUDED: &str = "include_bytes!(\"fixture.bin\"); #[cfg_attr(unix, path = \"x.rs\")]";
  "##;
        assert_eq!(check_imports(masked, "activity_contract.rs").unwrap(), 0);

        let cfg_snippet = r#"
    use std::collections::BTreeMap;
    #[cfg(test)]
    mod tests {
      use crate::panel;
      use std::fs;
      fn helper() { super::some_module::thing(); }
    }
    fn production(values: &BTreeMap<String, String>) -> usize { values.len() }
  "#;
        assert_eq!(
            check_imports(cfg_snippet, "activity_contract.rs").unwrap(),
            1
        );

        // Nested block comments, line comment at EOF, unterminated
        // string masking to EOF, raw strings with hashes, char literals.
        check_imports(
            "/* outer /* inner */ use crate::panel; still comment */ fn ok_fn() {}",
            "activity_contract.rs",
        )
        .unwrap();
        check_imports("// panel_token std::fs::read", "activity_contract.rs").unwrap();
        check_imports(
            "const X: &str = \"panel_token std::fs::read",
            "activity_contract.rs",
        )
        .unwrap();
        check_imports(
            "const RAW: &str = r##\"use crate::panel; panel_token\"##;",
            "activity_contract.rs",
        )
        .unwrap();
        check_imports(
            "const Q: char = '\\''; const B: char = '\\\\'; fn ok_fn() {}",
            "activity_contract.rs",
        )
        .unwrap();
        // `pub(crate)` cfg(test) form is recognised and excluded too.
        check_imports(
            "#[cfg(test)] pub(crate) mod tests { use crate::panel; } fn production() {}",
            "activity_contract.rs",
        )
        .unwrap();
        assert_eq!(
            imports_err("#[cfg(test)] mod tests { fn helper() {"),
            "source: unclosed #[cfg(test)] module"
        );
    }

    #[test]
    fn t_v3_real_production_source_passes_import_guard() {
        let source =
            std::fs::read_to_string(repo_root().join("device/device/src/activity_contract.rs"))
                .unwrap();
        assert_eq!(check_imports(&source, "activity_contract.rs").unwrap(), 2);
    }

    // ─── T-F1 canonical fixtures ────────────────────────────────────────

    #[test]
    fn t_f1_canonical_check_fixtures_passes() {
        assert_eq!(check_fixtures(&contract_dir(), CONTRACT_REL).unwrap(), 11);
    }

    // ─── T-F2 manifest surfaces ─────────────────────────────────────────

    #[test]
    fn t_f2_manifest_disk_set_cases_on_copied_tree() {
        let manifest = load_manifest();
        let names: Vec<String> = array_items(field(&manifest, "fixtures"))
            .iter()
            .map(|entry| manifest_name_form(field(entry, "file")))
            .collect();

        // Extra file on disk.
        let copy = fresh_copy("f2-extra");
        std::fs::write(copy.0.join("fixtures/extra.json"), "{}\n").unwrap();
        let mut disk = names.clone();
        disk.push("extra.json".to_string());
        disk.sort();
        assert_eq!(
            check_fixtures(&copy.0, CONTRACT_REL).unwrap_err(),
            format!(
                "manifest.fixtures: fixture list does not exactly match disk files (manifest: {}; disk: {})",
                names.join(", "),
                disk.join(", ")
            )
        );

        // Missing file on disk.
        let copy = fresh_copy("f2-missing");
        std::fs::remove_file(copy.0.join("fixtures").join(&names[0])).unwrap();
        let disk: Vec<String> = names[1..].to_vec();
        assert_eq!(
            check_fixtures(&copy.0, CONTRACT_REL).unwrap_err(),
            format!(
                "manifest.fixtures: fixture list does not exactly match disk files (manifest: {}; disk: {})",
                names.join(", "),
                disk.join(", ")
            )
        );

        // Duplicate entry.
        let copy = fresh_copy("f2-duplicate");
        let mut mutated = load_manifest();
        let first = mut_at(&mut mutated, &["fixtures", "0"]).clone();
        match mut_at(&mut mutated, &["fixtures"]) {
            Value::Array(items) => items.insert(1, first),
            _ => unreachable!(),
        }
        write_json(&copy.0.join("fixtures/manifest.json"), &mutated);
        assert_eq!(
            check_fixtures(&copy.0, CONTRACT_REL).unwrap_err(),
            "manifest.fixtures: duplicate fixture file entry"
        );

        // Unsorted entries.
        let copy = fresh_copy("f2-unsorted");
        let mut mutated = load_manifest();
        match mut_at(&mut mutated, &["fixtures"]) {
            Value::Array(items) => items.reverse(),
            _ => unreachable!(),
        }
        write_json(&copy.0.join("fixtures/manifest.json"), &mutated);
        assert_eq!(
            check_fixtures(&copy.0, CONTRACT_REL).unwrap_err(),
            "manifest.fixtures: entries must be sorted by file"
        );
    }

    fn disk_for_manifest(manifest: &Value) -> Vec<String> {
        let mut names: Vec<String> = array_items(field(manifest, "fixtures"))
            .iter()
            .map(|entry| manifest_name_form(field(entry, "file")))
            .collect();
        names.sort();
        names
    }

    fn manifest_err(mutate: impl FnOnce(&mut Value)) -> String {
        let mut manifest = load_manifest();
        mutate(&mut manifest);
        let disk = disk_for_manifest(&manifest);
        validate_manifest(&manifest, &disk).unwrap_err()
    }

    fn find_kind_index(manifest: &Value, kind: &str) -> usize {
        array_items(field(manifest, "fixtures"))
            .iter()
            .position(|entry| field(entry, "kind").as_str() == Some(kind))
            .unwrap()
    }

    #[test]
    fn t_f2_manifest_field_and_pointer_branches() {
        assert_eq!(
            manifest_err(|m| set_at(m, &["schema_version"], parse("2"))),
            "manifest.schema_version: expected schema version 1"
        );
        assert_eq!(
            validate_manifest(&parse("[1]"), &[]).unwrap_err(),
            "manifest.schema_version: expected schema version 1"
        );
        assert_eq!(
            manifest_err(|m| set_at(m, &["fixtures"], parse("{}"))),
            "manifest.fixtures: expected an array"
        );
        assert_eq!(
            manifest_err(|m| insert_at(m, &["fixtures", "0", "bogus"], parse("1"))),
            "manifest.fixtures[0].bogus: unexpected fixture property"
        );
        for key in [
            "kind",
            "profile",
            "schema",
            "input",
            "expected",
            "time_labels",
        ] {
            let expected = format!("manifest.fixtures[0].{key}: expected a string");
            let mut manifest = load_manifest();
            set_at(&mut manifest, &["fixtures", "0", key], parse("1"));
            assert_eq!(
                validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
                expected,
                "{key}"
            );
        }
        // `file` non-string: the disk list is derived from the same
        // string form, so validation reaches the per-entry type check.
        let mut manifest = load_manifest();
        set_at(&mut manifest, &["fixtures", "0", "file"], parse("1"));
        assert_eq!(
            validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
            "manifest.fixtures[0].file: expected a string"
        );
        for bad_file in ["sub/activity-browser-failed.json", "x.txt", "manifest.json"] {
            let mut manifest = load_manifest();
            set_at(
                &mut manifest,
                &["fixtures", "0", "file"],
                Value::String(bad_file.to_string()),
            );
            // Re-sort the entries so the sorted/disk checks pass and
            // validation reaches the basename branch at its new index.
            if let Value::Array(items) = mut_at(&mut manifest, &["fixtures"]) {
                items.sort_by_key(|entry| manifest_name_form(field(entry, "file")));
            }
            let bad_index = array_items(field(&manifest, "fixtures"))
                .iter()
                .position(|entry| field(entry, "file").as_str() == Some(bad_file))
                .unwrap();
            assert_eq!(
                validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
                format!("manifest.fixtures[{bad_index}].file: expected a fixture JSON basename"),
                "{bad_file}"
            );
        }
        assert_eq!(
            manifest_err(|m| {
                set_at(
                    m,
                    &["fixtures", "0", "time_labels"],
                    Value::String("/labels".into()),
                )
            }),
            "manifest.fixtures[0].time_labels: expected /time_labels"
        );

        // Projection pointer/profile literals.
        let projection = find_kind_index(&load_manifest(), "projection");
        let mut manifest = load_manifest();
        set_at(
            &mut manifest,
            &["fixtures", &projection.to_string(), "profile"],
            Value::String("activity".into()),
        );
        assert_eq!(
            validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
            format!(
                "manifest.fixtures[{projection}]: projection fixture must use the workspace profile/schema"
            )
        );
        for key in ["input", "query", "expected"] {
            let mut manifest = load_manifest();
            set_at(
                &mut manifest,
                &["fixtures", &projection.to_string(), key],
                Value::String("/bogus".into()),
            );
            assert_eq!(
                validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
                format!(
                    "manifest.fixtures[{projection}]: projection fixture pointers do not match the contract"
                ),
                "{key}"
            );
        }
        let mut manifest = load_manifest();
        remove_at(
            &mut manifest,
            &["fixtures", &projection.to_string(), "query"],
        );
        assert_eq!(
            validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
            format!(
                "manifest.fixtures[{projection}]: projection fixture pointers do not match the contract"
            )
        );

        // Adapter pointer/profile literals (both profiles), query ban, kind.
        let adapter_at = |manifest: &Value, profile: &str| -> usize {
            array_items(field(manifest, "fixtures"))
                .iter()
                .position(|entry| {
                    field(entry, "kind").as_str() == Some("adapter")
                        && field(entry, "profile").as_str() == Some(profile)
                })
                .unwrap()
        };
        let base = load_manifest();
        let workspace_adapter = adapter_at(&base, "workspace");
        let mut manifest = load_manifest();
        set_at(
            &mut manifest,
            &["fixtures", &workspace_adapter.to_string(), "expected"],
            Value::String("/expected_activity".into()),
        );
        assert_eq!(
            validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
            format!(
                "manifest.fixtures[{workspace_adapter}]: workspace adapter fixture pointers do not match the contract"
            )
        );
        let activity_adapter = adapter_at(&base, "activity");
        let mut manifest = load_manifest();
        set_at(
            &mut manifest,
            &["fixtures", &activity_adapter.to_string(), "input"],
            Value::String("/facts".into()),
        );
        assert_eq!(
            validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
            format!(
                "manifest.fixtures[{activity_adapter}]: activity adapter fixture pointers do not match the contract"
            )
        );
        let mut manifest = load_manifest();
        set_at(
            &mut manifest,
            &["fixtures", &activity_adapter.to_string(), "profile"],
            Value::String("bogus".into()),
        );
        assert_eq!(
            validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
            format!("manifest.fixtures[{activity_adapter}].profile: adapter profile must be workspace or activity")
        );
        let mut manifest = load_manifest();
        insert_at(
            &mut manifest,
            &["fixtures", &workspace_adapter.to_string(), "query"],
            Value::String("/query".into()),
        );
        assert_eq!(
            validate_manifest(&manifest, &disk_for_manifest(&manifest)).unwrap_err(),
            format!("manifest.fixtures[{workspace_adapter}].query: adapter fixtures do not have a query")
        );
        assert_eq!(
            manifest_err(|m| {
                set_at(m, &["fixtures", "0", "kind"], Value::String("bogus".into()))
            }),
            "manifest.fixtures[0].kind: fixture kind must be projection or adapter"
        );
    }

    // ─── T-F3..T-F8 fixture cross-checks (function-level) ─----------------

    #[test]
    fn t_f3_identity_and_required_sections() {
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| set_at(f, &["source_boot"], Value::String(String::new())),
            "$.source_boot: must be a non-empty string",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["canonical", "event", "source_boot"],
                    Value::String("other-boot".into()),
                )
            },
            "$.canonical.event.source_boot: must be non-empty and match the fixture",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["canonical", "event", "key"],
                    Value::String("wrong:7".into()),
                )
            },
            "$.canonical.event.key: expected 'boot-fixture-a:7'",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| set_at(f, &["canonical", "event", "call_id"], Value::Null),
            "$.canonical.event.call_id: device adapter requires a numeric call id",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| remove_at(f, &["facts"]),
            "$.facts: required fixture section is missing",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| remove_at(f, &["canonical"]),
            "$.canonical: required fixture section is missing",
        );
        // Projection-side identity: facts boot mismatch.
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["facts", "source_boot"],
                    Value::String("other-boot".into()),
                )
            },
            "$.facts.source_boot: facts source_boot must match the fixture",
        );
    }

    #[test]
    fn t_f4_duplicate_keys_and_closed_vocabulary() {
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                let event = mut_at(f, &["expected", "events", "0"]).clone();
                match mut_at(f, &["expected", "events"]) {
                    Value::Array(items) => items.push(event),
                    _ => unreachable!(),
                }
                set_at(f, &["expected", "counts", "calls"], parse("2"));
            },
            "$.expected.events[1].key: duplicate event key 'boot-fixture-a:7'",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| set_at(f, &["schema_version"], parse("2")),
            "$.schema_version: expected const 1",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["canonical", "event", "status"],
                    Value::String("denied".into()),
                )
            },
            "$.canonical.event.status: value \"denied\" is not in enum",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["canonical", "event", "group"],
                    Value::String("web".into()),
                )
            },
            "$.canonical.event.group: value \"web\" is not in enum",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["expected", "sessions", "0", "state"],
                    Value::String("paused".into()),
                )
            },
            "$.expected.sessions[0] (items): $.expected.sessions[0].state: value \"paused\" is not in enum",
        );
        for state in ["created", "idle", "working", "closed", "unknown"] {
            expect_fixture_ok("workspace-running-update.json", |f| {
                set_at(
                    f,
                    &["expected", "sessions", "0", "state"],
                    Value::String(state.into()),
                )
            });
        }
    }

    #[test]
    fn t_f5_counts_chain_mutations() {
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "counts", "calls"], parse("0")),
            "$.expected.counts.calls: cannot be less than returned events",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "counts", "failures"], parse("2")),
            "$.expected.counts.failures: failures cannot exceed calls",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "counts", "refusals"], parse("2")),
            "$.expected.counts.refusals: refusals cannot exceed calls",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["expected", "events", "0", "status"],
                    Value::String("failed".into()),
                );
                set_at(f, &["expected", "counts", "failures"], parse("0"));
            },
            "$.expected.counts.failures: must include every returned failed event",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["expected", "events", "0", "status"],
                    Value::String("refused".into()),
                );
                set_at(f, &["expected", "counts", "refusals"], parse("0"));
            },
            "$.expected.counts.refusals: must include every returned refused event",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(f, &["expected", "counts", "failures"], parse("1"));
                set_at(f, &["expected", "counts", "refusals"], parse("1"));
            },
            "$.expected.counts: failures plus refusals cannot exceed calls",
        );
    }

    #[test]
    fn t_f5_unreadable_audit_and_limit_surfaces() {
        expect_fixture_err(
            "workspace-empty-unreadable.json",
            |f| {
                let running = load_fixture("workspace-running-update.json");
                let mut event = field(field(&running, "expected"), "events").clone();
                let event0 = match &mut event {
                    Value::Array(items) => items.remove(0),
                    _ => unreachable!(),
                };
                // Insert the borrowed event under its fixed-time key with
                // a null session, exactly like the node mutation.
                let mut event0 = event0;
                set_at(&mut event0, &["session"], Value::Null);
                if let Value::Object(map) = f {
                    if let Some(Value::Object(labels)) = map.get_mut("time_labels") {
                        labels.insert(
                            "1700000000000".to_string(),
                            parse(r#"{"time":"22:13:20","date_time":"2023-11-14 22:13:20"}"#),
                        );
                    }
                }
                match mut_at(f, &["expected", "events"]) {
                    Value::Array(items) => items.push(event0),
                    _ => unreachable!(),
                }
                set_at(f, &["expected", "counts", "calls"], parse("1"));
            },
            "$.expected.events: unreadable audit must produce no events",
        );
        for field_name in ["calls", "failures", "refusals"] {
            expect_fixture_err(
                "workspace-empty-unreadable.json",
                |f| set_at(f, &["expected", "counts", field_name], parse("1")),
                "$.expected.counts: unreadable audit must have zero calls, failures, and refusals",
            );
        }
        expect_fixture_err(
            "workspace-empty-unreadable.json",
            |f| set_at(f, &["expected", "audit_unreadable"], Value::Bool(false)),
            "$.expected.audit_unreadable: must agree with facts.audit",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["query", "limit"], parse("0")),
            "$.expected.events: returned events exceed query limit 0",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["query", "limit"], parse("51")),
            "$.query.limit: must be <= 50",
        );
        // Cross-check limit branch directly (the schema maximum fires
        // first through validateFixture, see above).
        let mut fixture = load_fixture("workspace-running-update.json");
        set_at(&mut fixture, &["query", "limit"], parse("51"));
        assert_eq!(
            check_projection(&fixture, "boot-fixture-a").unwrap_err(),
            "$.query.limit: limit must be between 0 and 50"
        );
        set_at(&mut fixture, &["query", "limit"], parse("-1"));
        assert_eq!(
            check_projection(&fixture, "boot-fixture-a").unwrap_err(),
            "$.query.limit: limit must be between 0 and 50"
        );
    }

    #[test]
    fn t_f6_truncation_three_routes() {
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(f, &["facts", "audit_truncated"], Value::Bool(true));
                set_at(f, &["expected", "truncated"], Value::Bool(false));
            },
            "$.expected.truncated: an audit cut must mark output truncated",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "truncated"], Value::Bool(true)),
            "$.expected.truncated: without an audit cut, truncation must agree with a capped result",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "counts", "calls"], parse("2")),
            "$.expected.truncated: whole-window calls exceed the returned page, so output must be truncated",
        );
    }

    #[test]
    fn t_f7_selection_invariants() {
        expect_fixture_err(
            "workspace-empty-unreadable.json",
            |f| set_at(f, &["expected", "machine_work"], Value::Bool(false)),
            "$.expected: Machine selection invariants do not match the query",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "machine_work"], Value::Bool(true)),
            "$.expected: automatic selection has inconsistent Machine/missing-Session flags",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["query", "requested_session"],
                    Value::String("missing".into()),
                );
                set_at(f, &["expected", "missing_session"], Value::Bool(false));
            },
            "$.expected.selected_session: selection must equal the requested Session",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["query", "requested_session"],
                    Value::String("session-fixture".into()),
                );
                set_at(f, &["expected", "selected_session"], Value::Null);
                set_at(f, &["expected", "machine_work"], Value::Bool(false));
                set_at(f, &["expected", "missing_session"], Value::Bool(true));
                set_at(f, &["expected", "events"], parse("[]"));
                set_at(
                    f,
                    &["expected", "counts"],
                    parse(r#"{"calls":0,"failures":0,"refusals":0}"#),
                );
            },
            "$.expected.sessions: missing Session must be absent from the Session list",
        );
        for field_name in ["calls", "failures", "refusals"] {
            expect_fixture_err(
                "workspace-running-update.json",
                |f| {
                    set_at(
                        f,
                        &["query", "requested_session"],
                        Value::String("missing".into()),
                    );
                    set_at(f, &["expected", "selected_session"], Value::Null);
                    set_at(f, &["expected", "machine_work"], Value::Bool(false));
                    set_at(f, &["expected", "missing_session"], Value::Bool(true));
                    set_at(f, &["expected", "events"], parse("[]"));
                    set_at(
                        f,
                        &["expected", "counts"],
                        parse(r#"{"calls":0,"failures":0,"refusals":0}"#),
                    );
                    set_at(f, &["expected", "counts", field_name], parse("1"));
                },
                "$.expected.counts: missing Session must have zero calls, failures, and refusals",
            );
        }
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "machine_work"], Value::Bool(true)),
            "$.expected: automatic selection has inconsistent Machine/missing-Session flags",
        );
        // Explicit selection that is also flagged Machine work.
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(f, &["expected", "machine_work"], Value::Bool(true));
                set_at(
                    f,
                    &["query", "requested_session"],
                    Value::String("session-fixture".into()),
                );
            },
            "$.expected.machine_work: an explicit Session selection cannot be Machine work",
        );
        // Missing Session that still selects something.
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["query", "requested_session"],
                    Value::String("missing".into()),
                );
                set_at(f, &["expected", "missing_session"], Value::Bool(true));
                set_at(f, &["expected", "events"], parse("[]"));
                set_at(
                    f,
                    &["expected", "counts"],
                    parse(r#"{"calls":0,"failures":0,"refusals":0}"#),
                );
            },
            "$.expected: a missing Session must select nothing and return no events",
        );
        // Selected Session absent from the list (isolated: no events).
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["query", "requested_session"],
                    Value::String("ghost".into()),
                );
                set_at(
                    f,
                    &["expected", "selected_session"],
                    Value::String("ghost".into()),
                );
                set_at(f, &["expected", "events"], parse("[]"));
                set_at(
                    f,
                    &["expected", "counts"],
                    parse(r#"{"calls":0,"failures":0,"refusals":0}"#),
                );
            },
            "$.expected.selected_session: selected Session is absent from the Session list",
        );
        // Duplicate session ids.
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                let session = mut_at(f, &["expected", "sessions", "0"]).clone();
                match mut_at(f, &["expected", "sessions"]) {
                    Value::Array(items) => items.push(session),
                    _ => unreachable!(),
                }
            },
            "$.expected.sessions: duplicate Session id",
        );
        // Event session agrees with neither selection nor Machine claim.
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "events", "0", "session"], Value::Null),
            "$.expected.events[0].session: event Session must match the selection",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["query", "requested_session"],
                    Value::String("machine".into()),
                );
                set_at(f, &["expected", "selected_session"], Value::Null);
                set_at(f, &["expected", "machine_work"], Value::Bool(true));
                set_at(f, &["expected", "missing_session"], Value::Bool(false));
            },
            "$.expected.events[0].session: Machine work must not claim a Session",
        );
    }

    #[test]
    fn t_f7_fixed_time_labels_and_projection_header() {
        expect_fixture_err(
            "workspace-running-update.json",
            |f| remove_at(f, &["time_labels", "1700000000000"]),
            "$.expected.events[0].time_labels: missing fixed time label for 1700000000000",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["time_labels", "1700000000000", "time"],
                    Value::String("00:00:00".into()),
                )
            },
            "$.expected.events[0].time: does not match its fixed time label",
        );
        // Header checks reachable directly (schema const fires first in
        // the full pipeline): expected.schema_version inside the view.
        let mut fixture = load_fixture("workspace-running-update.json");
        set_at(&mut fixture, &["expected", "schema_version"], parse("2"));
        assert_eq!(
            check_projection(&fixture, "boot-fixture-a").unwrap_err(),
            "$.expected.schema_version: expected schema version 1"
        );
    }

    #[test]
    fn t_f8_adapter_outputs_and_mappings() {
        let time = Value::String("22:13:20".into());

        let workspace = load_fixture("workspace-browser-refused.json");
        assert!(deep_equal(
            &workspace_adapter_output(field(&workspace, "canonical"), &time),
            field(&workspace, "expected_workspace")
        ));

        let activity = load_fixture("activity-browser-refused.json");
        let mapped = activity_adapter_output(field(&activity, "canonical"), &time);
        assert!(deep_equal(&mapped, field(&activity, "expected_activity")));
        assert_eq!(field(&mapped, "group"), &parse(r#""other""#));
        assert_eq!(field(&mapped, "status"), &parse(r#""failed""#));

        let terminal = load_fixture("activity-terminal-refused.json");
        assert!(deep_equal(
            &activity_adapter_output(field(&terminal, "canonical"), &time),
            field(&terminal, "expected_activity")
        ));

        let unknown = load_fixture("activity-unknown-tool.json");
        let mapped = activity_adapter_output(field(&unknown, "canonical"), &time);
        assert_eq!(field(&mapped, "verb"), &Value::String(String::new()));

        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["expected_workspace", "group"],
                    Value::String("other".into()),
                )
            },
            "$./expected_workspace: adapter output does not match the canonical record and fixed time label",
        );
        expect_fixture_err(
            "workspace-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["expected_workspace", "status"],
                    Value::String("failed".into()),
                )
            },
            "$./expected_workspace: adapter output does not match the canonical record and fixed time label",
        );
        expect_fixture_err(
            "activity-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["expected_activity", "group"],
                    Value::String("browser".into()),
                )
            },
            "$./expected_activity: adapter output does not match the canonical record and fixed time label",
        );
        expect_fixture_err(
            "activity-browser-refused.json",
            |f| {
                set_at(
                    f,
                    &["expected_activity", "status"],
                    Value::String("refused".into()),
                )
            },
            "$./expected_activity: adapter output does not match the canonical record and fixed time label",
        );
        expect_fixture_err(
            "activity-terminal-refused.json",
            |f| {
                set_at(
                    f,
                    &["expected_activity", "session"],
                    Value::String(String::new()),
                )
            },
            "$./expected_activity: adapter output does not match the canonical record and fixed time label",
        );
    }

    #[test]
    fn t_f8_nested_items_surface_rejections() {
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["facts", "sessions", "0", "id"], parse("7")),
            "$.facts.sessions[0] (items): $.facts.sessions[0].id: expected type string, got number",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["facts", "txns", "0", "calls"],
                    Value::String("1".into()),
                )
            },
            "$.facts.txns[0] (items): $.facts.txns[0].calls: expected type integer, got string",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["facts", "audit", "0", "id"], Value::String("7".into())),
            "$.facts.audit[0] (items): $.facts.audit[0].id: expected type integer, got string",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| remove_at(f, &["expected", "events", "0", "source_boot"]),
            "$.expected.events[0] (items): $.expected.events[0].source_boot: required property is missing",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| {
                set_at(
                    f,
                    &["expected", "events", "0", "status"],
                    Value::String("denied".into()),
                )
            },
            "$.expected.events[0] (items): $.expected.events[0].status: value \"denied\" is not in enum",
        );
        expect_fixture_err(
            "workspace-running-update.json",
            |f| set_at(f, &["expected", "sessions", "0", "id"], parse("1")),
            "$.expected.sessions[0] (items): $.expected.sessions[0].id: expected type string, got number",
        );
    }

    #[test]
    fn t_f9_copy_tree_io_json_and_wrapped_surfaces_c_s5_1_c_s5_2() {
        // C-S5-1: missing manifest -> relative literal path + io tail,
        // never the absolute temp root.
        let copy = fresh_copy("f9-missing-manifest");
        std::fs::remove_file(copy.0.join("fixtures/manifest.json")).unwrap();
        let err = check_fixtures(&copy.0, CONTRACT_REL).unwrap_err();
        assert!(
            err.starts_with("device/activity-contract/v1/fixtures/manifest.json: "),
            "{err}"
        );
        assert!(
            !err.contains(&copy.0.to_string_lossy().into_owned()),
            "{err}"
        );

        // C-S5-2: bad JSON keeps the `{label}: invalid JSON ({tail})`
        // shell with a non-empty serde tail.
        let copy = fresh_copy("f9-bad-manifest-json");
        std::fs::write(copy.0.join("fixtures/manifest.json"), "not json").unwrap();
        let err = check_fixtures(&copy.0, CONTRACT_REL).unwrap_err();
        assert!(err.starts_with("manifest.json: invalid JSON ("), "{err}");
        assert!(
            err.ends_with(')') && err.len() > "manifest.json: invalid JSON ()".len(),
            "{err}"
        );

        let copy = fresh_copy("f9-bad-fixture-json");
        std::fs::write(
            copy.0.join("fixtures/activity-browser-failed.json"),
            "not json",
        )
        .unwrap();
        let err = check_fixtures(&copy.0, CONTRACT_REL).unwrap_err();
        assert!(
            err.starts_with("activity-browser-failed.json: invalid JSON ("),
            "{err}"
        );

        let copy = fresh_copy("f9-bad-schema-json");
        std::fs::write(copy.0.join("workspace.schema.json"), "not json").unwrap();
        let err = check_fixtures(&copy.0, CONTRACT_REL).unwrap_err();
        assert!(
            err.starts_with("workspace.schema.json: invalid JSON ("),
            "{err}"
        );

        let copy = fresh_copy("f9-missing-schema");
        std::fs::remove_file(copy.0.join("activity.schema.json")).unwrap();
        let err = check_fixtures(&copy.0, CONTRACT_REL).unwrap_err();
        assert!(
            err.starts_with("device/activity-contract/v1/activity.schema.json: "),
            "{err}"
        );

        // validateFixture errors are wrapped `{file}: ` by checkFixtures.
        let copy = fresh_copy("f9-wrapped");
        let mut fixture = load_fixture("workspace-running-update.json");
        set_at(&mut fixture, &["schema_version"], parse("2"));
        write_json(
            &copy.0.join("fixtures/workspace-running-update.json"),
            &fixture,
        );
        assert_eq!(
            check_fixtures(&copy.0, CONTRACT_REL).unwrap_err(),
            "workspace-running-update.json: $.schema_version: expected const 1"
        );
    }

    fn verb_stub(pairs: &[(&str, &str)]) -> String {
        let mut source = String::from("fn tool_verb(tool: &str) -> &'static str { match tool { ");
        for (tool, verb) in pairs {
            source.push_str(&format!("\"{tool}\" => \"{verb}\", "));
        }
        source.push_str("_ => \"\" } }");
        source
    }

    #[test]
    fn t_tool_verb_parity_mutations_and_naive_brace_count_c_s5_6() {
        let real =
            std::fs::read_to_string(repo_root().join("device/device/src/activity_contract.rs"))
                .unwrap();
        assert_eq!(check_tool_verb_parity(&real).unwrap(), 14);
        assert_eq!(
            check_tool_verb_parity(&verb_stub(&REQUIRED_TOOL_VERBS)).unwrap(),
            14
        );

        let mut mutated: Vec<(&str, &str)> = REQUIRED_TOOL_VERBS.to_vec();
        mutated[0] = ("runs.exec", "run something");
        assert_eq!(
            check_tool_verb_parity(&verb_stub(&mutated)).unwrap_err(),
            "activity_contract.rs: tool_verb 'runs.exec' must be 'run a command'"
        );

        assert_eq!(
            check_tool_verb_parity("fn other() {}").unwrap_err(),
            "activity_contract.rs: tool_verb function is missing"
        );
        assert_eq!(
            check_tool_verb_parity("fn tool_verb(tool: &str) -> &str { match tool {").unwrap_err(),
            "activity_contract.rs: unclosed tool_verb function"
        );

        // C-S5-6 fragility, pinned: naive counting on the unstripped
        // source closes the function at the `"}"` string brace, so the
        // extracted map is empty and parity fails on the first verb.
        let fragile = format!(
            "fn tool_verb(tool: &str) -> &'static str {{ let marker = \"}}\"; {} }}",
            verb_stub(&REQUIRED_TOOL_VERBS)
                .trim_start_matches("fn tool_verb(tool: &str) -> &'static str { ")
        );
        assert_eq!(
            check_tool_verb_parity(&fragile).unwrap_err(),
            "activity_contract.rs: tool_verb 'runs.exec' must be 'run a command'"
        );

        // Multi-name arms fan out to every name.
        let multi = "fn tool_verb(tool: &str) -> &'static str { match tool { \
            \"a\" | \"b\" => \"v\", \"c\" => \"w\", _ => \"\" } }";
        let map = rust_tool_verb_map(multi).unwrap();
        assert_eq!(map.get("a").map(String::as_str), Some("v"));
        assert_eq!(map.get("b").map(String::as_str), Some("v"));
        assert_eq!(map.get("c").map(String::as_str), Some("w"));
    }
}
