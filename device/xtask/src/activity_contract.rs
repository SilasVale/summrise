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

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

use serde_json::Value;

const SOURCE_REL: &str = "device/device/src/activity_contract.rs";
const CONTRACT_REL: &str = "device/activity-contract/v1";
const GROUPS: [&str; 5] = ["terminal", "browser", "files", "runs", "other"];
const STATUSES: [&str; 5] = ["running", "ok", "failed", "refused", "unknown"];
const SUPPORTED_SCHEMA_KEYWORDS: [&str; 16] = [
    "$defs",
    "$ref",
    "type",
    "properties",
    "required",
    "additionalProperties",
    "enum",
    "const",
    "minimum",
    "maximum",
    "minItems",
    "maxItems",
    "uniqueItems",
    "items",
    "prefixItems",
    "pattern",
];
const ALLOWED_STD_MODULES: [&str; 16] = [
    "collections",
    "cmp",
    "convert",
    "error",
    "fmt",
    "iter",
    "marker",
    "mem",
    "num",
    "ops",
    "option",
    "result",
    "slice",
    "str",
    "string",
    "vec",
];
const SAFE_PATH_ROOTS: [&str; 6] = ["Self", "String", "Option", "Result", "Vec", "str"];
const FORBIDDEN_IDENTIFIERS: [&str; 19] = [
    "panel_token",
    "PanelFacts",
    "AppState",
    "Audit",
    "PtyRegistry",
    "BrowserRegistry",
    "TxnRegistry",
    "Holder",
    "Grant",
    "maud",
    "axum",
    "tokio",
    "chrono",
    "summrise_ui",
    "SystemTime",
    "Instant",
    "Local",
    "Utc",
    "TZ",
];
const READER_WRITER_IDENTIFIERS: [&str; 7] = [
    "from_reader",
    "to_writer",
    "read_to_string",
    "read_to_end",
    "read_line",
    "BufReader",
    "BufWriter",
];
const READER_WRITER_METHODS: [&str; 5] = ["read", "read_exact", "write", "write_all", "flush"];
const ENV_WORDS: [&str; 5] = ["getenv", "setenv", "localtime", "gmtime", "tzset"];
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

fn type_name_of(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(_) => "boolean".to_string(),
        Value::Number(_) => "number".to_string(),
        Value::String(_) => "string".to_string(),
        Value::Array(_) => "array".to_string(),
        Value::Object(_) => "object".to_string(),
    }
}

fn matches_type(value: &Value, type_name: &str) -> bool {
    match type_name {
        "null" => matches!(value, Value::Null),
        "boolean" => matches!(value, Value::Bool(_)),
        "object" => is_object(value),
        "array" => matches!(value, Value::Array(_)),
        "number" => value
            .as_number()
            .is_some_and(|n| n.as_f64().is_some_and(|f| f.is_finite())),
        "integer" => is_js_integer(value),
        "string" => matches!(value, Value::String(_)),
        _ => false,
    }
}

// ─── schema `pattern` subset matcher (C-S5-3=B) ─────────────────────────────

#[derive(Debug, Clone)]
enum ClassItem {
    Range(char, char),
    Digit(bool),
    Word(bool),
    Space(bool),
}

impl ClassItem {
    fn matches(&self, c: char) -> bool {
        match self {
            ClassItem::Range(lo, hi) => *lo <= c && c <= *hi,
            ClassItem::Digit(positive) => c.is_ascii_digit() == *positive,
            ClassItem::Word(positive) => is_ascii_word(c) == *positive,
            ClassItem::Space(positive) => is_js_space(c) == *positive,
        }
    }
}

#[derive(Debug, Clone)]
struct CharClass {
    negated: bool,
    items: Vec<ClassItem>,
}

impl CharClass {
    fn matches(&self, c: char) -> bool {
        let inside = self.items.iter().any(|item| item.matches(c));
        inside != self.negated
    }
}

fn is_ascii_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{000B}' | '\u{000C}' | '\r' | ' ' | '\u{00A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

fn is_js_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

#[derive(Debug, Clone)]
enum PatternAst {
    Empty,
    Char(char),
    AnyChar,
    Class(CharClass),
    Start,
    End,
    Seq(Vec<PatternAst>),
    Alt(Vec<PatternAst>),
    Repeat {
        inner: Box<PatternAst>,
        min: u32,
        max: Option<u32>,
    },
}

const MAX_PATTERN_REPEAT: u32 = 1000;

struct PatternParser {
    chars: Vec<char>,
    pos: usize,
}

fn pattern_compile(pattern: &str) -> Result<PatternAst, String> {
    let mut parser = PatternParser {
        chars: pattern.chars().collect(),
        pos: 0,
    };
    let ast = parser.parse_alt()?;
    if parser.pos != parser.chars.len() {
        return Err(format!("unexpected '{}'", parser.chars[parser.pos]));
    }
    Ok(ast)
}

fn pattern_matches(pattern: &str, text: &str) -> Result<bool, String> {
    let ast = pattern_compile(pattern)?;
    let text_chars: Vec<char> = text.chars().collect();
    for start in 0..=text_chars.len() {
        let mut positions = std::collections::HashSet::new();
        positions.insert(start);
        if !eval_pattern(&ast, &positions, &text_chars).is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn eval_pattern(
    ast: &PatternAst,
    positions: &std::collections::HashSet<usize>,
    text: &[char],
) -> std::collections::HashSet<usize> {
    match ast {
        PatternAst::Empty => positions.clone(),
        PatternAst::Char(want) => positions
            .iter()
            .filter_map(|&p| {
                if p < text.len() && text[p] == *want {
                    Some(p + 1)
                } else {
                    None
                }
            })
            .collect(),
        PatternAst::AnyChar => positions
            .iter()
            .filter_map(|&p| {
                if p < text.len() && !is_js_line_terminator(text[p]) {
                    Some(p + 1)
                } else {
                    None
                }
            })
            .collect(),
        PatternAst::Class(class) => positions
            .iter()
            .filter_map(|&p| {
                if p < text.len() && class.matches(text[p]) {
                    Some(p + 1)
                } else {
                    None
                }
            })
            .collect(),
        PatternAst::Start => positions.iter().copied().filter(|&p| p == 0).collect(),
        PatternAst::End => positions
            .iter()
            .copied()
            .filter(|&p| p == text.len())
            .collect(),
        PatternAst::Seq(nodes) => {
            let mut current = positions.clone();
            for node in nodes {
                current = eval_pattern(node, &current, text);
                if current.is_empty() {
                    break;
                }
            }
            current
        }
        PatternAst::Alt(branches) => {
            let mut out = std::collections::HashSet::new();
            for branch in branches {
                out.extend(eval_pattern(branch, positions, text));
            }
            out
        }
        PatternAst::Repeat { inner, min, max } => {
            let mut current = positions.clone();
            let mut accepted: std::collections::HashSet<usize> = std::collections::HashSet::new();
            if *min == 0 {
                accepted.extend(current.iter().copied());
            }
            let hard_cap = (*max).unwrap_or(u32::MAX) as usize;
            let safety_cap = hard_cap
                .min(MAX_PATTERN_REPEAT as usize)
                .saturating_add(2 * (text.len() + 2));
            let mut count: usize = 0;
            loop {
                count += 1;
                if count > safety_cap && max.is_none() {
                    break;
                }
                if let Some(limit) = max {
                    if count > *limit as usize {
                        break;
                    }
                }
                let next = eval_pattern(inner, &current, text);
                if next.is_empty() {
                    break;
                }
                let progressed = next != current;
                if count >= *min as usize {
                    accepted.extend(next.iter().copied());
                }
                if !progressed {
                    // Empty-match padding can reach `min` without moving.
                    if let Some(limit) = max {
                        if *limit >= *min {
                            accepted.extend(next.iter().copied());
                        }
                    } else {
                        accepted.extend(next.iter().copied());
                    }
                    break;
                }
                current = next;
            }
            accepted
        }
    }
}

impl PatternParser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn parse_alt(&mut self) -> Result<PatternAst, String> {
        let mut branches = vec![self.parse_seq()?];
        while self.peek() == Some('|') {
            self.bump();
            branches.push(self.parse_seq()?);
        }
        if branches.len() == 1 {
            Ok(branches.pop().unwrap())
        } else {
            Ok(PatternAst::Alt(branches))
        }
    }

    fn parse_seq(&mut self) -> Result<PatternAst, String> {
        let mut nodes = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            nodes.push(self.parse_repeated()?);
        }
        match nodes.len() {
            0 => Ok(PatternAst::Empty),
            1 => Ok(nodes.pop().unwrap()),
            _ => Ok(PatternAst::Seq(nodes)),
        }
    }

    fn parse_repeated(&mut self) -> Result<PatternAst, String> {
        let atom = self.parse_atom()?;
        let (min, max) = match self.peek() {
            Some('*') => {
                self.bump();
                (0, None)
            }
            Some('+') => {
                self.bump();
                (1, None)
            }
            Some('?') => {
                self.bump();
                (0, Some(1))
            }
            Some('{') => match self.try_parse_bounds()? {
                Some(bounds) => bounds,
                None => return Ok(atom),
            },
            _ => return Ok(atom),
        };
        if matches!(atom, PatternAst::Start | PatternAst::End) {
            return Err("quantifier cannot follow an anchor".to_string());
        }
        if min > MAX_PATTERN_REPEAT || max.is_some_and(|m| m > MAX_PATTERN_REPEAT) {
            return Err("repeat count exceeds the supported subset bound".to_string());
        }
        // Lazy marker: existence semantics are identical, consume and go.
        if self.peek() == Some('?') {
            self.bump();
        }
        if matches!(self.peek(), Some('*') | Some('+') | Some('?')) {
            return Err("double quantifier".to_string());
        }
        Ok(PatternAst::Repeat {
            inner: Box::new(atom),
            min,
            max,
        })
    }

    /// Parses `{n}`, `{n,}` or `{n,m}` at the cursor. Returns `None`
    /// (consuming nothing) when the `{` does not open a well-formed
    /// quantifier, so it stays a literal, JS-style.
    fn try_parse_bounds(&mut self) -> Result<Option<(u32, Option<u32>)>, String> {
        let save = self.pos;
        self.bump(); // '{'
        let read_number = |parser: &mut PatternParser| -> Option<u32> {
            let start = parser.pos;
            let mut value: u64 = 0;
            while let Some(c) = parser.peek() {
                if let Some(digit) = c.to_digit(10) {
                    value = value.saturating_mul(10).saturating_add(u64::from(digit));
                    parser.bump();
                } else {
                    break;
                }
            }
            if parser.pos == start {
                None
            } else {
                Some(value.min(u64::from(u32::MAX)) as u32)
            }
        };
        let Some(min) = read_number(self) else {
            self.pos = save;
            return Ok(None);
        };
        let max = match self.peek() {
            Some('}') => {
                self.bump();
                Some(min)
            }
            Some(',') => {
                self.bump();
                if self.peek() == Some('}') {
                    self.bump();
                    None
                } else {
                    match read_number(self) {
                        Some(parsed) if self.peek() == Some('}') => {
                            self.bump();
                            Some(parsed)
                        }
                        _ => {
                            self.pos = save;
                            return Ok(None);
                        }
                    }
                }
            }
            _ => {
                self.pos = save;
                return Ok(None);
            }
        };
        if let Some(upper) = max {
            if upper < min {
                return Err("quantifier bounds out of order".to_string());
            }
        }
        Ok(Some((min, max)))
    }

    fn parse_atom(&mut self) -> Result<PatternAst, String> {
        let c = self
            .bump()
            .ok_or_else(|| "unexpected end of pattern".to_string())?;
        match c {
            '^' => Ok(PatternAst::Start),
            '$' => Ok(PatternAst::End),
            '.' => Ok(PatternAst::AnyChar),
            '(' => self.parse_group(),
            '[' => Ok(PatternAst::Class(self.parse_class()?)),
            '*' | '+' | '?' => Err("quantifier without a target".to_string()),
            '\\' => self.parse_escape(false),
            _ => Ok(PatternAst::Char(c)),
        }
    }

    fn parse_group(&mut self) -> Result<PatternAst, String> {
        if self.peek() == Some('?') {
            // Only the non-capturing form is in the supported subset.
            let save = self.pos;
            self.bump();
            if self.peek() == Some(':') {
                self.bump();
            } else {
                self.pos = save;
                return Err("unsupported group construct (lookaround or named group)".to_string());
            }
        }
        let inner = self.parse_alt()?;
        if self.bump() != Some(')') {
            return Err("unclosed group".to_string());
        }
        Ok(inner)
    }

    fn parse_escape(&mut self, in_class: bool) -> Result<PatternAst, String> {
        let item = self.parse_escape_item(in_class)?;
        Ok(match item {
            EscapeItem::Char(c) => PatternAst::Char(c),
            EscapeItem::Class(item) => PatternAst::Class(CharClass {
                negated: false,
                items: vec![item],
            }),
        })
    }

    fn parse_escape_item(&mut self, in_class: bool) -> Result<EscapeItem, String> {
        let c = self
            .bump()
            .ok_or_else(|| "trailing backslash".to_string())?;
        match c {
            'd' => Ok(EscapeItem::Class(ClassItem::Digit(true))),
            'D' => Ok(EscapeItem::Class(ClassItem::Digit(false))),
            'w' => Ok(EscapeItem::Class(ClassItem::Word(true))),
            'W' => Ok(EscapeItem::Class(ClassItem::Word(false))),
            's' => Ok(EscapeItem::Class(ClassItem::Space(true))),
            'S' => Ok(EscapeItem::Class(ClassItem::Space(false))),
            'n' => Ok(EscapeItem::Char('\n')),
            'r' => Ok(EscapeItem::Char('\r')),
            't' => Ok(EscapeItem::Char('\t')),
            'f' => Ok(EscapeItem::Char('\u{000C}')),
            'v' => Ok(EscapeItem::Char('\u{000B}')),
            '0' => Ok(EscapeItem::Char('\0')),
            'b' if in_class => Ok(EscapeItem::Char('\u{0008}')),
            'x' => Ok(EscapeItem::Char(self.parse_hex(2)?)),
            'u' => Ok(EscapeItem::Char(self.parse_unicode_escape()?)),
            'b' | 'B' | 'p' | 'P' | 'k' | 'c' => Err(format!(
                "unsupported escape '\\{c}' in the pattern subset (C-S5-3 boundary)"
            )),
            '1'..='9' => {
                Err("backreferences are outside the pattern subset (C-S5-3 boundary)".to_string())
            }
            _ if c.is_ascii_alphanumeric() => Err(format!(
                "unsupported escape '\\{c}' in the pattern subset (C-S5-3 boundary)"
            )),
            _ => Ok(EscapeItem::Char(c)),
        }
    }

    fn parse_hex(&mut self, digits: usize) -> Result<char, String> {
        let mut value: u32 = 0;
        for _ in 0..digits {
            let c = self
                .bump()
                .ok_or_else(|| "truncated hex escape".to_string())?;
            let digit = c
                .to_digit(16)
                .ok_or_else(|| "invalid hex escape".to_string())?;
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or_else(|| "hex escape is not a character".to_string())
    }

    fn parse_unicode_escape(&mut self) -> Result<char, String> {
        if self.peek() == Some('{') {
            self.bump();
            let mut value: u32 = 0;
            let mut seen = false;
            loop {
                let c = self
                    .bump()
                    .ok_or_else(|| "unclosed unicode escape".to_string())?;
                if c == '}' {
                    break;
                }
                let digit = c
                    .to_digit(16)
                    .ok_or_else(|| "invalid unicode escape".to_string())?;
                value = value
                    .checked_mul(16)
                    .and_then(|v| v.checked_add(digit))
                    .ok_or_else(|| "unicode escape out of range".to_string())?;
                seen = true;
            }
            if !seen {
                return Err("empty unicode escape".to_string());
            }
            char::from_u32(value).ok_or_else(|| "unicode escape is not a character".to_string())
        } else {
            self.parse_hex(4)
        }
    }

    fn parse_class(&mut self) -> Result<CharClass, String> {
        let negated = if self.peek() == Some('^') {
            self.bump();
            true
        } else {
            false
        };
        let mut items: Vec<ClassItem> = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                return Err("unterminated character class".to_string());
            };
            if c == ']' && !first {
                self.bump();
                break;
            }
            first = false;
            // One class atom: a builtin class escape, or a single char
            // (which may then be the low end of a range).
            let low: char = if c == '\\' {
                self.bump();
                match self.parse_escape_item(true)? {
                    EscapeItem::Class(item) => {
                        items.push(item);
                        continue;
                    }
                    EscapeItem::Char(ch) => ch,
                }
            } else {
                self.bump();
                c
            };
            if self.peek() == Some('-')
                && self
                    .chars
                    .get(self.pos + 1)
                    .is_some_and(|&next| next != ']')
            {
                self.bump(); // '-'
                let high_char = self
                    .peek()
                    .ok_or_else(|| "unterminated character class".to_string())?;
                let high: char = if high_char == '\\' {
                    self.bump();
                    match self.parse_escape_item(true)? {
                        EscapeItem::Char(ch) => ch,
                        EscapeItem::Class(_) => {
                            return Err("character class range endpoint cannot be a class escape"
                                .to_string());
                        }
                    }
                } else {
                    self.bump();
                    high_char
                };
                if high < low {
                    return Err("character class range out of order".to_string());
                }
                items.push(ClassItem::Range(low, high));
            } else {
                items.push(ClassItem::Range(low, low));
            }
        }
        Ok(CharClass { negated, items })
    }
}

enum EscapeItem {
    Char(char),
    Class(ClassItem),
}

// ─── JSON-Schema subset (inspectSchema / validateNode) ──────────────────────

fn inspect_schema(schema: &Value, path: &str) -> Result<(), String> {
    if matches!(schema, Value::Bool(_)) {
        return Ok(());
    }
    if !is_object(schema) {
        return Err(fail(path, "schema must be an object or boolean"));
    }
    let object = match schema {
        Value::Object(map) => map,
        _ => unreachable!(),
    };
    for keyword in object.keys() {
        if !SUPPORTED_SCHEMA_KEYWORDS.contains(&keyword.as_str()) {
            return Err(fail(
                path,
                &format!("unsupported schema keyword '{keyword}'"),
            ));
        }
    }
    if let Some(reference) = object.get("$ref") {
        let valid = reference.as_str().is_some_and(|s| s.starts_with("#/"));
        if !valid {
            return Err(fail(
                &format!("{path}.$ref"),
                "only local JSON-pointer $ref values are supported",
            ));
        }
    }
    if let Some(type_value) = object.get("type") {
        let types = array_items(type_value);
        let type_list: Vec<&Value> = if matches!(type_value, Value::Array(_)) {
            types
        } else {
            vec![type_value]
        };
        let valid_names = [
            "null", "boolean", "object", "array", "number", "integer", "string",
        ];
        if type_list.is_empty()
            || type_list
                .iter()
                .any(|t| !valid_names.contains(&t.as_str().unwrap_or("")))
        {
            return Err(fail(&format!("{path}.type"), "unsupported or empty type"));
        }
    }
    if let Some(required) = object.get("required") {
        let valid = matches!(required, Value::Array(_))
            && array_items(required).iter().all(|item| item.is_string());
        if !valid {
            return Err(fail(
                &format!("{path}.required"),
                "required must be an array of property names",
            ));
        }
    }
    if let Some(enumeration) = object.get("enum") {
        if !matches!(enumeration, Value::Array(_)) {
            return Err(fail(&format!("{path}.enum"), "enum must be an array"));
        }
    }
    for keyword in ["minimum", "maximum"] {
        if let Some(bound) = object.get(keyword) {
            let valid = bound
                .as_number()
                .and_then(|n| n.as_f64())
                .is_some_and(|f| f.is_finite());
            if !valid {
                return Err(fail(
                    &format!("{path}.{keyword}"),
                    &format!("{keyword} must be a finite number"),
                ));
            }
        }
    }
    for keyword in ["minItems", "maxItems"] {
        if let Some(bound) = object.get(keyword) {
            let valid = is_js_integer(bound) && as_integer_i128(bound).is_some_and(|v| v >= 0);
            if !valid {
                return Err(fail(
                    &format!("{path}.{keyword}"),
                    &format!("{keyword} must be a non-negative integer"),
                ));
            }
        }
    }
    if let Some(unique) = object.get("uniqueItems") {
        if !matches!(unique, Value::Bool(_)) {
            return Err(fail(
                &format!("{path}.uniqueItems"),
                "uniqueItems must be boolean",
            ));
        }
    }
    if let Some(pattern) = object.get("pattern") {
        let Some(pattern_text) = pattern.as_str() else {
            return Err(fail(&format!("{path}.pattern"), "pattern must be a string"));
        };
        if let Err(detail) = pattern_compile(pattern_text) {
            return Err(fail(
                &format!("{path}.pattern"),
                &format!("invalid regular expression ({detail})"),
            ));
        }
    }
    if let Some(defs) = object.get("$defs") {
        if !is_object(defs) {
            return Err(fail(&format!("{path}.$defs"), "$defs must be an object"));
        }
        if let Value::Object(defs) = defs {
            for (name, definition) in defs {
                inspect_schema(definition, &format!("{path}.$defs.{name}"))?;
            }
        }
    }
    if let Some(properties) = object.get("properties") {
        if !is_object(properties) {
            return Err(fail(
                &format!("{path}.properties"),
                "properties must be an object",
            ));
        }
        if let Value::Object(properties) = properties {
            for (name, definition) in properties {
                inspect_schema(definition, &format!("{path}.properties.{name}"))?;
            }
        }
    }
    if let Some(additional) = object.get("additionalProperties") {
        inspect_schema(additional, &format!("{path}.additionalProperties"))?;
    }
    if let Some(items) = object.get("items") {
        inspect_schema(items, &format!("{path}.items"))?;
    }
    if let Some(prefix_items) = object.get("prefixItems") {
        if !matches!(prefix_items, Value::Array(_)) {
            return Err(fail(
                &format!("{path}.prefixItems"),
                "prefixItems must be an array",
            ));
        }
        for (index, definition) in array_items(prefix_items).iter().enumerate() {
            inspect_schema(definition, &format!("{path}.prefixItems[{index}]"))?;
        }
    }
    Ok(())
}

fn resolve_json_pointer(root: &Value, pointer: &Value, path: &str) -> Result<Value, String> {
    let Some(pointer_text) = pointer.as_str() else {
        return Err(fail(
            path,
            "only local JSON-pointer $ref values are supported",
        ));
    };
    if !pointer_text.starts_with("#/") {
        return Err(fail(
            path,
            "only local JSON-pointer $ref values are supported",
        ));
    }
    let mut current: Value = root.clone();
    for raw_part in pointer_text[2..].split('/') {
        let part = raw_part.replace("~1", "/").replace("~0", "~");
        let next = match &current {
            Value::Object(map) => map.get(&part).cloned(),
            Value::Array(items) => {
                if part == "length" {
                    Some(Value::from(items.len()))
                } else if let Ok(index) = part.parse::<usize>() {
                    items.get(index).cloned()
                } else {
                    None
                }
            }
            _ => None,
        };
        match next {
            Some(value) => current = value,
            None => {
                return Err(fail(
                    path,
                    &format!("unresolved local $ref '{pointer_text}'"),
                ));
            }
        }
    }
    Ok(current)
}

fn validate_node(
    value: &Value,
    schema: &Value,
    path: &str,
    root_schema: &Value,
    ref_stack: &mut Vec<String>,
) -> Result<(), String> {
    match schema {
        Value::Bool(true) => return Ok(()),
        Value::Bool(false) => return Err(fail(path, "value is forbidden by false schema")),
        _ => {}
    }
    if !is_object(schema) {
        return Err(fail(path, "schema must be an object or boolean"));
    }
    let schema_object = match schema {
        Value::Object(map) => map,
        _ => unreachable!(),
    };

    if let Some(reference) = schema_object.get("$ref") {
        if let Some(reference_text) = reference.as_str() {
            if ref_stack.iter().any(|seen| seen == reference_text) {
                return Err(fail(
                    path,
                    &format!("recursive $ref '{reference_text}' is not supported"),
                ));
            }
        }
        let target = resolve_json_pointer(root_schema, reference, &format!("{path}.$ref"))?;
        let mut target_stack = ref_stack.clone();
        if let Some(reference_text) = reference.as_str() {
            target_stack.push(reference_text.to_string());
        }
        validate_node(value, &target, path, root_schema, &mut target_stack)?;
        // Deliberate source quirk: sibling keywords of `$ref` are checked
        // as well; the branch does not return early.
    }

    if let Some(type_value) = schema_object.get("type") {
        let type_list: Vec<&Value> = if matches!(type_value, Value::Array(_)) {
            array_items(type_value)
        } else {
            vec![type_value]
        };
        if !type_list
            .iter()
            .any(|t| t.as_str().is_some_and(|name| matches_type(value, name)))
        {
            let expected = type_list
                .iter()
                .map(|t| match t.as_str() {
                    Some(name) => name.to_string(),
                    None => js_interp(t),
                })
                .collect::<Vec<_>>()
                .join(" or ");
            return Err(fail(
                path,
                &format!("expected type {expected}, got {}", type_name_of(value)),
            ));
        }
    }

    if let Some(const_value) = schema_object.get("const") {
        if !deep_equal(value, const_value) {
            return Err(fail(
                path,
                &format!("expected const {}", json_stringify(const_value)),
            ));
        }
    }
    if let Some(enumeration) = schema_object.get("enum") {
        let candidates = array_items(enumeration);
        if !candidates
            .iter()
            .any(|candidate| deep_equal(value, candidate))
        {
            return Err(fail(
                path,
                &format!("value {} is not in enum", json_stringify(value)),
            ));
        }
    }

    if value.is_number() {
        if let Some(minimum) = schema_object.get("minimum") {
            if let (Some(actual), Some(bound)) = (value.as_f64(), minimum.as_f64()) {
                if actual < bound {
                    return Err(fail(path, &format!("must be >= {}", js_interp(minimum))));
                }
            }
        }
        if let Some(maximum) = schema_object.get("maximum") {
            if let (Some(actual), Some(bound)) = (value.as_f64(), maximum.as_f64()) {
                if actual > bound {
                    return Err(fail(path, &format!("must be <= {}", js_interp(maximum))));
                }
            }
        }
    }

    if let Value::String(text) = value {
        if let Some(pattern) = schema_object.get("pattern") {
            if let Some(pattern_text) = pattern.as_str() {
                match pattern_matches(pattern_text, text) {
                    Ok(true) => {}
                    Ok(false) => {
                        return Err(fail(path, &format!("must match pattern {pattern_text}")));
                    }
                    Err(detail) => {
                        return Err(fail(
                            &format!("{path}.pattern"),
                            &format!("invalid regular expression ({detail})"),
                        ));
                    }
                }
            }
        }
    }

    if let Value::Array(items) = value {
        if let Some(min_items) = schema_object.get("minItems") {
            if let Some(bound) = as_integer_i128(min_items) {
                if (items.len() as i128) < bound {
                    return Err(fail(
                        path,
                        &format!("must contain at least {} items", js_interp(min_items)),
                    ));
                }
            }
        }
        if let Some(max_items) = schema_object.get("maxItems") {
            if let Some(bound) = as_integer_i128(max_items) {
                if (items.len() as i128) > bound {
                    return Err(fail(
                        path,
                        &format!("must contain at most {} items", js_interp(max_items)),
                    ));
                }
            }
        }
        if matches!(schema_object.get("uniqueItems"), Some(Value::Bool(true))) {
            for index in 0..items.len() {
                if items[..index]
                    .iter()
                    .any(|earlier| deep_equal(earlier, &items[index]))
                {
                    return Err(fail(
                        &format!("{path}[{index}]"),
                        "duplicate item violates uniqueItems",
                    ));
                }
            }
        }
        let prefix: Vec<&Value> = match schema_object.get("prefixItems") {
            Some(Value::Array(_)) => {
                array_items(schema_object.get("prefixItems").unwrap_or(&NULL_VALUE))
            }
            _ => Vec::new(),
        };
        for (index, definition) in prefix.iter().enumerate() {
            if index >= items.len() {
                continue;
            }
            validate_node(
                &items[index],
                definition,
                &format!("{path}[{index}]"),
                root_schema,
                ref_stack,
            )
            .map_err(|message| format!("{path}[{index}] (prefixItems): {message}"))?;
        }
        if let Some(items_schema) = schema_object.get("items") {
            for (index, item) in items.iter().enumerate().skip(prefix.len()) {
                validate_node(
                    item,
                    items_schema,
                    &format!("{path}[{index}]"),
                    root_schema,
                    ref_stack,
                )
                .map_err(|message| format!("{path}[{index}] (items): {message}"))?;
            }
        }
    }

    if is_object(value) {
        if let Some(required) = schema_object.get("required") {
            for key in array_items(required) {
                if let Some(key_text) = key.as_str() {
                    if present(value, key_text).is_none() {
                        return Err(fail(
                            &property_path(path, key_text),
                            "required property is missing",
                        ));
                    }
                }
            }
        }
        let properties = schema_object.get("properties");
        if let Value::Object(entries) = value {
            for (key, item) in entries {
                let item_path = property_path(path, key);
                let property_schema = match properties {
                    Some(Value::Object(property_map)) => property_map.get(key),
                    _ => None,
                };
                if let Some(property_schema) = property_schema {
                    validate_node(item, property_schema, &item_path, root_schema, ref_stack)?;
                } else if matches!(
                    schema_object.get("additionalProperties"),
                    Some(Value::Bool(false))
                ) {
                    return Err(fail(
                        &item_path,
                        "additionalProperties forbids this property",
                    ));
                } else if let Some(additional) = schema_object.get("additionalProperties") {
                    if is_object(additional) {
                        validate_node(item, additional, &item_path, root_schema, ref_stack)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn validate_schema(value: &Value, schema: &Value) -> Result<(), String> {
    inspect_schema(schema, "$schema")?;
    let mut ref_stack = Vec::new();
    validate_node(value, schema, "$", schema, &mut ref_stack)
}

fn assert_only_keys(
    value: &Value,
    allowed: &std::collections::HashSet<String>,
    path: &str,
) -> Result<(), String> {
    if let Value::Object(map) = value {
        for key in map.keys() {
            if !allowed.contains(key) {
                return Err(fail(
                    &property_path(path, key),
                    "unexpected fixture property",
                ));
            }
        }
    }
    Ok(())
}

fn key_set(keys: &[&str]) -> std::collections::HashSet<String> {
    keys.iter().map(|key| (*key).to_string()).collect()
}

fn require_keys(value: &Value, keys: &[&str], path: &str) -> Result<(), String> {
    for key in keys {
        if present(value, key).is_none() {
            return Err(fail(
                &property_path(path, key),
                "required fixture section is missing",
            ));
        }
    }
    Ok(())
}

// ─── manifest validation ────────────────────────────────────────────────────

fn manifest_name_form(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => js_interp(other),
    }
}

fn posix_basename(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rsplit_once('/') {
        Some((_, base)) => base.to_string(),
        None => trimmed.to_string(),
    }
}

fn validate_manifest(manifest: &Value, disk_files: &[String]) -> Result<(), String> {
    let version_ok = is_object(manifest)
        && as_integer_i128(field(manifest, "schema_version")).is_some_and(|v| v == 1)
        && field(manifest, "schema_version").is_number();
    if !version_ok {
        return Err(fail("manifest.schema_version", "expected schema version 1"));
    }
    let fixtures_value = field(manifest, "fixtures");
    if !matches!(fixtures_value, Value::Array(_)) {
        return Err(fail("manifest.fixtures", "expected an array"));
    }
    let entries = array_items(fixtures_value);
    let names: Vec<String> = entries
        .iter()
        .map(|entry| manifest_name_form(field(entry, "file")))
        .collect();
    let unique: std::collections::HashSet<&String> = names.iter().collect();
    if unique.len() != names.len() {
        return Err(fail("manifest.fixtures", "duplicate fixture file entry"));
    }
    let mut sorted_names = names.clone();
    sorted_names.sort();
    if names != sorted_names {
        return Err(fail("manifest.fixtures", "entries must be sorted by file"));
    }
    let mut sorted_disk = disk_files.to_vec();
    sorted_disk.sort();
    if sorted_names != sorted_disk {
        return Err(fail(
            "manifest.fixtures",
            &format!(
                "fixture list does not exactly match disk files (manifest: {}; disk: {})",
                names.join(", "),
                sorted_disk.join(", ")
            ),
        ));
    }

    let common_keys = key_set(&[
        "file",
        "kind",
        "profile",
        "schema",
        "input",
        "expected",
        "time_labels",
        "query",
    ]);
    for (index, entry) in entries.iter().enumerate() {
        let path = format!("manifest.fixtures[{index}]");
        if !is_object(entry) {
            return Err(fail(&path, "entry must be an object"));
        }
        assert_only_keys(entry, &common_keys, &path)?;
        for key in [
            "file",
            "kind",
            "profile",
            "schema",
            "input",
            "expected",
            "time_labels",
        ] {
            if !field(entry, key).is_string() {
                return Err(fail(&format!("{path}.{key}"), "expected a string"));
            }
        }
        let file = field(entry, "file").as_str().unwrap_or("");
        if posix_basename(file) != file || !file.ends_with(".json") || file == "manifest.json" {
            return Err(fail(
                &format!("{path}.file"),
                "expected a fixture JSON basename",
            ));
        }
        if field(entry, "time_labels").as_str() != Some("/time_labels") {
            return Err(fail(
                &format!("{path}.time_labels"),
                "expected /time_labels",
            ));
        }
        let kind = field(entry, "kind").as_str().unwrap_or("");
        let profile = field(entry, "profile").as_str().unwrap_or("");
        let schema = field(entry, "schema").as_str().unwrap_or("");
        let input = field(entry, "input").as_str().unwrap_or("");
        let expected = field(entry, "expected").as_str().unwrap_or("");
        if kind == "projection" {
            if profile != "workspace" || schema != "workspace.schema.json" {
                return Err(fail(
                    &path,
                    "projection fixture must use the workspace profile/schema",
                ));
            }
            let query = field(entry, "query").as_str().unwrap_or("");
            if input != "/facts" || query != "/query" || expected != "/expected" {
                return Err(fail(
                    &path,
                    "projection fixture pointers do not match the contract",
                ));
            }
        } else if kind == "adapter" {
            if profile == "workspace" {
                if schema != "workspace.schema.json"
                    || input != "/canonical"
                    || expected != "/expected_workspace"
                {
                    return Err(fail(
                        &path,
                        "workspace adapter fixture pointers do not match the contract",
                    ));
                }
            } else if profile == "activity" {
                if schema != "activity.schema.json"
                    || input != "/canonical"
                    || expected != "/expected_activity"
                {
                    return Err(fail(
                        &path,
                        "activity adapter fixture pointers do not match the contract",
                    ));
                }
            } else {
                return Err(fail(
                    &format!("{path}.profile"),
                    "adapter profile must be workspace or activity",
                ));
            }
            if present(entry, "query").is_some() {
                return Err(fail(
                    &format!("{path}.query"),
                    "adapter fixtures do not have a query",
                ));
            }
        } else {
            return Err(fail(
                &format!("{path}.kind"),
                "fixture kind must be projection or adapter",
            ));
        }
    }
    Ok(())
}

fn resolve_fixture_pointer(fixture: &Value, pointer: &str, label: &str) -> Result<Value, String> {
    if !pointer.starts_with('/') {
        return Err(fail(label, "expected an absolute fixture pointer"));
    }
    let mut current: Value = fixture.clone();
    for raw_part in pointer[1..].split('/') {
        let part = raw_part.replace("~1", "/").replace("~0", "~");
        let next = match &current {
            Value::Object(map) => map.get(&part).cloned(),
            Value::Array(items) => {
                if part == "length" {
                    Some(Value::from(items.len()))
                } else if let Ok(index) = part.parse::<usize>() {
                    items.get(index).cloned()
                } else {
                    None
                }
            }
            _ => None,
        };
        match next {
            Some(value) => current = value,
            None => {
                return Err(fail(
                    label,
                    &format!("fixture pointer '{pointer}' does not resolve"),
                ));
            }
        }
    }
    Ok(current)
}

fn fixed_time(fixture: &Value, at_ms: &Value, path: &str) -> Result<Value, String> {
    let labels = field(fixture, "time_labels");
    let key = js_interp(at_ms);
    let holder = present(labels, &key);
    if !is_object(labels) || holder.is_none() {
        return Err(fail(
            &property_path(path, "time_labels"),
            &format!("missing fixed time label for {}", js_interp(at_ms)),
        ));
    }
    Ok(field(holder.unwrap_or(&NULL_VALUE), "time").clone())
}

fn check_workspace_event_identity(
    event: &Value,
    source_boot: &str,
    path: &str,
) -> Result<(), String> {
    let event_boot = field(event, "source_boot");
    let boot_ok = event_boot
        .as_str()
        .is_some_and(|s| !s.is_empty() && s == source_boot);
    if !boot_ok {
        return Err(fail(
            &property_path(path, "source_boot"),
            "event source_boot must be non-empty and match the fixture",
        ));
    }
    let id_value = field(event, "id");
    if !is_js_integer(id_value) || as_integer_i128(id_value).is_none_or(|v| v < 0) {
        return Err(fail(
            &property_path(path, "id"),
            "device event id must be a non-negative integer",
        ));
    }
    let expected_key = format!(
        "{}:{}",
        event_boot.as_str().unwrap_or(""),
        js_interp(id_value)
    );
    if !js_strict_eq(field(event, "key"), &Value::String(expected_key.clone())) {
        return Err(fail(
            &property_path(path, "key"),
            &format!("expected '{expected_key}'"),
        ));
    }
    Ok(())
}

fn count_field(counts: &Value, key: &str) -> i128 {
    as_integer_i128(field(counts, key)).unwrap_or(0)
}

fn check_projection(fixture: &Value, source_boot: &str) -> Result<(), String> {
    assert_only_keys(
        fixture,
        &key_set(&[
            "schema_version",
            "profile",
            "source_boot",
            "facts",
            "query",
            "time_labels",
            "expected",
        ]),
        "$",
    )?;
    let facts = field(fixture, "facts");
    let query = field(fixture, "query");
    let expected = field(fixture, "expected");

    if !js_strict_eq(
        field(facts, "source_boot"),
        &Value::String(source_boot.to_string()),
    ) {
        return Err(fail(
            "$.facts.source_boot",
            "facts source_boot must match the fixture",
        ));
    }
    let expected_version = field(expected, "schema_version");
    if !(expected_version.is_number() && as_integer_i128(expected_version).is_some_and(|v| v == 1))
    {
        return Err(fail(
            "$.expected.schema_version",
            "expected schema version 1",
        ));
    }
    let audit_is_null = matches!(field(facts, "audit"), Value::Null);
    if !js_strict_eq(
        field(expected, "audit_unreadable"),
        &Value::Bool(audit_is_null),
    ) {
        return Err(fail(
            "$.expected.audit_unreadable",
            "must agree with facts.audit",
        ));
    }
    let events = array_items(field(expected, "events"));
    let counts = field(expected, "counts");
    if audit_is_null {
        if !events.is_empty() {
            return Err(fail(
                "$.expected.events",
                "unreadable audit must produce no events",
            ));
        }
        if count_field(counts, "calls") != 0
            || count_field(counts, "failures") != 0
            || count_field(counts, "refusals") != 0
        {
            return Err(fail(
                "$.expected.counts",
                "unreadable audit must have zero calls, failures, and refusals",
            ));
        }
    }
    let limit_value = field(query, "limit");
    let limit = as_integer_i128(limit_value);
    if !is_js_integer(limit_value) || limit.is_none_or(|v| !(0..=50).contains(&v)) {
        return Err(fail("$.query.limit", "limit must be between 0 and 50"));
    }
    let limit = limit.unwrap_or(0);
    if (events.len() as i128) > limit {
        return Err(fail(
            "$.expected.events",
            &format!(
                "returned events exceed query limit {}",
                js_interp(limit_value)
            ),
        ));
    }
    let requested = field(query, "requested_session").clone();
    let sessions = array_items(field(expected, "sessions"));
    if js_truthy(field(expected, "missing_session")) {
        let requested_present = !matches!(requested, Value::Null)
            && sessions
                .iter()
                .any(|session| js_strict_eq(field(session, "id"), &requested));
        if requested_present {
            return Err(fail(
                "$.expected.sessions",
                "missing Session must be absent from the Session list",
            ));
        }
        if count_field(counts, "calls") != 0
            || count_field(counts, "failures") != 0
            || count_field(counts, "refusals") != 0
        {
            return Err(fail(
                "$.expected.counts",
                "missing Session must have zero calls, failures, and refusals",
            ));
        }
    }

    let mut seen_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (index, event) in events.iter().enumerate() {
        let path = format!("$.expected.events[{index}]");
        check_workspace_event_identity(event, source_boot, &path)?;
        let key = manifest_name_form(field(event, "key"));
        if seen_keys.contains(&key) {
            return Err(fail(
                &property_path(&path, "key"),
                &format!("duplicate event key '{}'", js_interp(field(event, "key"))),
            ));
        }
        seen_keys.insert(key);
        let group = field(event, "group");
        if !group.as_str().is_some_and(|g| GROUPS.contains(&g)) {
            return Err(fail(
                &property_path(&path, "group"),
                "unknown resource group",
            ));
        }
        let status = field(event, "status");
        if !status.as_str().is_some_and(|s| STATUSES.contains(&s)) {
            return Err(fail(&property_path(&path, "status"), "unknown call status"));
        }
        let wanted_time = fixed_time(fixture, field(event, "at_ms"), &path)?;
        if !js_strict_eq(field(event, "time"), &wanted_time) {
            return Err(fail(
                &property_path(&path, "time"),
                "does not match its fixed time label",
            ));
        }
    }

    let calls = count_field(counts, "calls");
    let failures = count_field(counts, "failures");
    let refusals = count_field(counts, "refusals");
    // JS comparisons against a non-numeric count are all false; the
    // shipped schemas pin counts to unsigned integers before this runs,
    // so treating an unreadable count as 0 is unreachable in the CLI.
    let count_is_numeric = |key: &str| field(counts, key).is_number();
    if count_is_numeric("calls") && calls < events.len() as i128 {
        return Err(fail(
            "$.expected.counts.calls",
            "cannot be less than returned events",
        ));
    }
    if count_is_numeric("failures") && failures > calls {
        return Err(fail(
            "$.expected.counts.failures",
            "failures cannot exceed calls",
        ));
    }
    if count_is_numeric("refusals") && refusals > calls {
        return Err(fail(
            "$.expected.counts.refusals",
            "refusals cannot exceed calls",
        ));
    }
    let returned_failures = events
        .iter()
        .filter(|event| field(event, "status").as_str() == Some("failed"))
        .count() as i128;
    let returned_refusals = events
        .iter()
        .filter(|event| field(event, "status").as_str() == Some("refused"))
        .count() as i128;
    if count_is_numeric("failures") && failures < returned_failures {
        return Err(fail(
            "$.expected.counts.failures",
            "must include every returned failed event",
        ));
    }
    if count_is_numeric("refusals") && refusals < returned_refusals {
        return Err(fail(
            "$.expected.counts.refusals",
            "must include every returned refused event",
        ));
    }
    if count_is_numeric("failures")
        && count_is_numeric("refusals")
        && count_is_numeric("calls")
        && failures + refusals > calls
    {
        return Err(fail(
            "$.expected.counts",
            "failures plus refusals cannot exceed calls",
        ));
    }

    let truncated = js_truthy(field(expected, "truncated"));
    let audit_truncated = js_truthy(field(facts, "audit_truncated"));
    if !truncated && count_is_numeric("calls") && calls > events.len() as i128 {
        return Err(fail(
            "$.expected.truncated",
            "whole-window calls exceed the returned page, so output must be truncated",
        ));
    }
    if audit_truncated && !truncated {
        return Err(fail(
            "$.expected.truncated",
            "an audit cut must mark output truncated",
        ));
    }
    if truncated
        && !audit_truncated
        && (audit_is_null || events.len() as i128 != limit || calls <= events.len() as i128)
    {
        return Err(fail(
            "$.expected.truncated",
            "without an audit cut, truncation must agree with a capped result",
        ));
    }

    let selected = field(expected, "selected_session").clone();
    if requested.as_str() == Some("machine") {
        if !matches!(selected, Value::Null)
            || !js_truthy(field(expected, "machine_work"))
            || js_truthy(field(expected, "missing_session"))
        {
            return Err(fail(
                "$.expected",
                "Machine selection invariants do not match the query",
            ));
        }
    } else if !matches!(requested, Value::Null) {
        if js_truthy(field(expected, "machine_work")) {
            return Err(fail(
                "$.expected.machine_work",
                "an explicit Session selection cannot be Machine work",
            ));
        }
        if js_truthy(field(expected, "missing_session")) {
            if !matches!(selected, Value::Null) || !events.is_empty() {
                return Err(fail(
                    "$.expected",
                    "a missing Session must select nothing and return no events",
                ));
            }
        } else if !js_strict_eq(&selected, &requested) {
            return Err(fail(
                "$.expected.selected_session",
                "selection must equal the requested Session",
            ));
        }
    } else if js_truthy(field(expected, "missing_session"))
        || !js_strict_eq(
            field(expected, "machine_work"),
            &Value::Bool(matches!(selected, Value::Null)),
        )
    {
        return Err(fail(
            "$.expected",
            "automatic selection has inconsistent Machine/missing-Session flags",
        ));
    }
    for (index, event) in events.iter().enumerate() {
        let path = format!("$.expected.events[{index}]");
        if js_truthy(field(expected, "machine_work"))
            && !matches!(field(event, "session"), Value::Null)
        {
            return Err(fail(
                &property_path(&path, "session"),
                "Machine work must not claim a Session",
            ));
        }
        if !matches!(selected, Value::Null) && !js_strict_eq(field(event, "session"), &selected) {
            return Err(fail(
                &property_path(&path, "session"),
                "event Session must match the selection",
            ));
        }
    }
    if !matches!(selected, Value::Null)
        && !sessions
            .iter()
            .any(|session| js_strict_eq(field(session, "id"), &selected))
    {
        return Err(fail(
            "$.expected.selected_session",
            "selected Session is absent from the Session list",
        ));
    }
    let mut session_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for session in sessions.iter() {
        if !session_ids.insert(manifest_name_form(field(session, "id"))) {
            return Err(fail("$.expected.sessions", "duplicate Session id"));
        }
    }
    Ok(())
}

fn object_from_pairs(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = serde_json::Map::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    Value::Object(map)
}

fn cloned_field(value: &Value, key: &str) -> Value {
    present(value, key).cloned().unwrap_or(Value::Null)
}

fn nullish_field(value: &Value, key: &str) -> Value {
    match present(value, key) {
        None | Some(Value::Null) => Value::String(String::new()),
        Some(other) => other.clone(),
    }
}

fn workspace_adapter_output(record: &Value, time: &Value) -> Value {
    let event = field(record, "event");
    object_from_pairs(vec![
        ("id", cloned_field(event, "call_id")),
        ("at_ms", cloned_field(event, "at_ms")),
        ("time", time.clone()),
        ("tool", cloned_field(event, "tool")),
        ("group", cloned_field(event, "group")),
        ("summary", cloned_field(event, "summary")),
        ("status", cloned_field(event, "status")),
        ("session", cloned_field(event, "session")),
        ("txn", cloned_field(event, "txn")),
        ("args", cloned_field(record, "args")),
        ("outcome", cloned_field(record, "outcome")),
        ("source_boot", cloned_field(event, "source_boot")),
        ("key", cloned_field(event, "key")),
    ])
}

fn activity_adapter_output(record: &Value, time: &Value) -> Value {
    let event = field(record, "event");
    let running = matches!(present(event, "end_seq"), Some(Value::Null))
        && matches!(present(event, "ended_at_ms"), Some(Value::Null));
    let status = if running {
        "running"
    } else if field(event, "status").as_str() == Some("ok") {
        "ok"
    } else {
        "failed"
    };
    let tool = field(event, "tool").as_str().unwrap_or("");
    let args = field(record, "args").as_str().unwrap_or("");
    let session = if tool.starts_with("terminal.") && args.starts_with("session=") {
        args["session=".len()..].to_string()
    } else {
        String::new()
    };
    let verb = TOOL_VERBS
        .iter()
        .find(|(name, _)| *name == tool)
        .map(|(_, verb)| *verb)
        .unwrap_or("");
    let group = if field(event, "group").as_str() == Some("browser") {
        Value::String("other".to_string())
    } else {
        cloned_field(event, "group")
    };
    object_from_pairs(vec![
        ("id", cloned_field(event, "call_id")),
        ("seq", cloned_field(event, "source_seq")),
        ("end_seq", cloned_field(event, "end_seq")),
        ("at_ms", cloned_field(event, "at_ms")),
        ("time", time.clone()),
        ("started", cloned_field(record, "started")),
        ("duration_ms", cloned_field(record, "duration_ms")),
        ("running", Value::Bool(running)),
        ("tool", cloned_field(event, "tool")),
        ("verb", Value::String(verb.to_string())),
        ("group", group),
        ("decision", nullish_field(record, "decision")),
        ("status", Value::String(status.to_string())),
        ("failed", Value::Bool(status == "failed")),
        ("caller", nullish_field(record, "transport")),
        ("args", cloned_field(record, "args")),
        ("outcome", cloned_field(record, "outcome")),
        ("error", nullish_field(record, "error_kind")),
        ("run_id", nullish_field(record, "run_id")),
        ("session", Value::String(session)),
        ("turn", Value::Bool(false)),
        ("turn_label", Value::String(String::new())),
    ])
}

fn check_adapter(fixture: &Value, entry: &Value, source_boot: &str) -> Result<(), String> {
    let expected_pointer = field(entry, "expected").as_str().unwrap_or("");
    let expected_key: String = expected_pointer.chars().skip(1).collect();
    let mut allowed = key_set(&[
        "schema_version",
        "profile",
        "source_boot",
        "canonical",
        "time_labels",
    ]);
    allowed.insert(expected_key);
    assert_only_keys(fixture, &allowed, "$")?;
    let record = field(fixture, "canonical");
    let event = field(record, "event");
    if field(event, "source_boot").as_str() != Some(source_boot) || source_boot.is_empty() {
        return Err(fail(
            "$.canonical.event.source_boot",
            "must be non-empty and match the fixture",
        ));
    }
    let call_id = field(event, "call_id");
    if !is_js_integer(call_id) || as_integer_i128(call_id).is_none_or(|v| v < 0) {
        return Err(fail(
            "$.canonical.event.call_id",
            "device adapter requires a numeric call id",
        ));
    }
    let expected_key_value = format!("{source_boot}:{}", js_interp(call_id));
    if !js_strict_eq(
        field(event, "key"),
        &Value::String(expected_key_value.clone()),
    ) {
        return Err(fail(
            "$.canonical.event.key",
            &format!("expected '{expected_key_value}'"),
        ));
    }
    let time = fixed_time(fixture, field(event, "at_ms"), "$.canonical.event")?;
    let label = format!("$.{expected_pointer}");
    let actual = resolve_fixture_pointer(fixture, expected_pointer, &label)?;
    let expected_value = if field(entry, "profile").as_str() == Some("workspace") {
        workspace_adapter_output(record, &time)
    } else {
        activity_adapter_output(record, &time)
    };
    if !deep_equal(&actual, &expected_value) {
        return Err(fail(
            &label,
            "adapter output does not match the canonical record and fixed time label",
        ));
    }
    Ok(())
}

fn validate_fixture(
    fixture: &Value,
    entry: &Value,
    schemas: &HashMap<String, Value>,
) -> Result<(), String> {
    let file = manifest_name_form(field(entry, "file"));
    let schema_name = field(entry, "schema").as_str().unwrap_or("").to_string();
    let Some(schema) = schemas.get(&schema_name) else {
        return Err(fail(
            &format!("fixture '{file}'"),
            &format!("schema '{schema_name}' was not loaded"),
        ));
    };
    validate_schema(fixture, schema)?;
    let source_boot_value = field(fixture, "source_boot");
    let Some(source_boot) = source_boot_value.as_str() else {
        return Err(fail("$.source_boot", "must be a non-empty string"));
    };
    if source_boot.is_empty() {
        return Err(fail("$.source_boot", "must be a non-empty string"));
    }
    let source_boot_owned = source_boot.to_string();
    match field(entry, "kind").as_str() {
        Some("projection") => {
            require_keys(fixture, &["facts", "query", "expected"], "$")?;
            check_projection(fixture, &source_boot_owned)
        }
        Some("adapter") => {
            let expected_pointer = field(entry, "expected").as_str().unwrap_or("");
            let expected_key: String = expected_pointer.chars().skip(1).collect();
            require_keys(fixture, &["canonical", &expected_key], "$")?;
            check_adapter(fixture, entry, &source_boot_owned)
        }
        _ => Err(fail(
            &format!("fixture '{file}'"),
            "unsupported fixture kind",
        )),
    }
}

fn check_fixtures(contract_dir: &Path, rel_prefix: &str) -> Result<usize, String> {
    let fixtures_dir = contract_dir.join("fixtures");
    let manifest_rel = format!("{rel_prefix}/fixtures/manifest.json");
    let manifest_text = read_lossy(&fixtures_dir.join("manifest.json"), &manifest_rel)?;
    let manifest = parse_json(&manifest_text, "manifest.json")?;
    let disk_files: Vec<String> = {
        let read_dir = std::fs::read_dir(&fixtures_dir)
            .map_err(|error| format!("{rel_prefix}/fixtures: {error}"))?;
        let mut names: Vec<String> = Vec::new();
        for entry in read_dir {
            let entry = entry.map_err(|error| format!("{rel_prefix}/fixtures: {error}"))?;
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.retain(|name| name.ends_with(".json") && name != "manifest.json");
        names.sort();
        names
    };
    validate_manifest(&manifest, &disk_files)?;

    let mut schemas: HashMap<String, Value> = HashMap::new();
    let mut count = 0usize;
    for entry in array_items(field(&manifest, "fixtures")) {
        let schema_name = field(entry, "schema").as_str().unwrap_or("").to_string();
        if !schemas.contains_key(&schema_name) {
            let schema_rel = format!("{rel_prefix}/{schema_name}");
            let schema_text = read_lossy(&contract_dir.join(&schema_name), &schema_rel)?;
            let schema = parse_json(&schema_text, &schema_name)?;
            schemas.insert(schema_name.clone(), schema);
        }
        let file = manifest_name_form(field(entry, "file"));
        let fixture_rel = format!("{rel_prefix}/fixtures/{file}");
        let fixture_text = read_lossy(&fixtures_dir.join(&file), &fixture_rel)?;
        let fixture = parse_json(&fixture_text, &file)?;
        validate_fixture(&fixture, entry, &schemas)
            .map_err(|message| format!("{file}: {message}"))?;
        count += 1;
    }
    Ok(count)
}

// ─── production source scanning (strip / cfg(test) / checkImports) ──────────

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_'
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn mask_range(chars: &mut [char], start: usize, end: usize) {
    for slot in chars.iter_mut().skip(start).take(end.saturating_sub(start)) {
        if *slot != '\n' && *slot != '\r' {
            *slot = ' ';
        }
    }
}

fn find_subslice(chars: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || chars.len() < needle.len() {
        return None;
    }
    (from..=chars.len() - needle.len()).find(|&start| &chars[start..start + needle.len()] == needle)
}

fn strip_rust_comments_and_literals(source: &str) -> String {
    let mut code: Vec<char> = source.chars().collect();
    let mut index = 0usize;
    while index < code.len() {
        if code[index..].starts_with(&['/', '/']) {
            let stop = (index + 2..code.len())
                .find(|&i| code[i] == '\n')
                .unwrap_or(code.len());
            mask_range(&mut code, index, stop);
            index = stop;
            continue;
        }
        if code[index..].starts_with(&['/', '*']) {
            let start = index;
            let mut depth: i64 = 1;
            index += 2;
            while index < code.len() && depth > 0 {
                if code[index..].starts_with(&['/', '*']) {
                    depth += 1;
                    index += 2;
                } else if code[index..].starts_with(&['*', '/']) {
                    depth -= 1;
                    index += 2;
                } else {
                    index += 1;
                }
            }
            mask_range(&mut code, start, index);
            continue;
        }
        if let Some(end) = match_raw_string(&code, index) {
            mask_range(&mut code, index, end);
            index = end;
            continue;
        }
        if code[index] == '"' {
            let start = index;
            index += 1;
            while index < code.len() {
                if code[index] == '\\' {
                    index += 2;
                } else if code[index] == '"' {
                    index += 1;
                    break;
                } else {
                    index += 1;
                }
            }
            let end = index.min(code.len());
            mask_range(&mut code, start, end);
            index = end;
            continue;
        }
        if let Some(length) = match_char_literal(&code, index) {
            mask_range(&mut code, index, index + length);
            index += length;
            continue;
        }
        index += 1;
    }
    code.into_iter().collect()
}

fn match_raw_string(code: &[char], index: usize) -> Option<usize> {
    let mut cursor = index;
    if code.get(cursor) == Some(&'b') {
        cursor += 1;
    }
    if code.get(cursor) != Some(&'r') {
        return None;
    }
    cursor += 1;
    let mut hashes = 0usize;
    while code.get(cursor + hashes) == Some(&'#') {
        hashes += 1;
    }
    if hashes > 255 {
        return None;
    }
    if index > 0 && is_word_char(code[index - 1]) {
        return None;
    }
    let opening_end = cursor + hashes;
    if code.get(opening_end) != Some(&'"') {
        return None;
    }
    let mut terminator = vec!['"'];
    terminator.extend(std::iter::repeat_n('#', hashes));
    match find_subslice(code, &terminator, opening_end + 1) {
        Some(close) => Some(close + terminator.len()),
        None => Some(code.len()),
    }
}

fn match_char_literal(code: &[char], index: usize) -> Option<usize> {
    if code.get(index) != Some(&'\'') {
        return None;
    }
    let first = *code.get(index + 1)?;
    if first == '\\' {
        let escaped = *code.get(index + 2)?;
        if is_js_line_terminator(escaped) {
            return None;
        }
        if code.get(index + 3) == Some(&'\'') {
            Some(4)
        } else {
            None
        }
    } else if first != '\'' {
        if code.get(index + 2) == Some(&'\'') {
            Some(3)
        } else {
            None
        }
    } else {
        None
    }
}

fn skip_ws(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    index
}

fn match_cfg_test_module(code: &[char], start: usize) -> Option<usize> {
    let mut i = start;
    if code.get(i) != Some(&'#') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if code.get(i) != Some(&'[') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if !code[i..].starts_with(&['c', 'f', 'g']) {
        return None;
    }
    i += 3;
    i = skip_ws(code, i);
    if code.get(i) != Some(&'(') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if !code[i..].starts_with(&['t', 'e', 's', 't']) {
        return None;
    }
    i += 4;
    i = skip_ws(code, i);
    if code.get(i) != Some(&')') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    if code.get(i) != Some(&']') {
        return None;
    }
    i += 1;
    i = skip_ws(code, i);
    // Optional `pub` / `pub(...)` followed by at least one whitespace.
    if code[i..].starts_with(&['p', 'u', 'b']) {
        let after_pub = i + 3;
        let next = code.get(after_pub).copied();
        if next.is_some_and(|c| c.is_whitespace()) {
            i = skip_ws(code, after_pub);
        } else if next == Some('(') {
            let mut j = after_pub + 1;
            while j < code.len() && code[j] != ')' {
                j += 1;
            }
            if j >= code.len() {
                return None;
            }
            let after_paren = j + 1;
            if !code.get(after_paren).is_some_and(|c| c.is_whitespace()) {
                return None;
            }
            i = skip_ws(code, after_paren);
        } else {
            return None;
        }
    }
    if !code[i..].starts_with(&['m', 'o', 'd']) {
        return None;
    }
    i += 3;
    if !code.get(i).is_some_and(|c| c.is_whitespace()) {
        return None;
    }
    i = skip_ws(code, i);
    if !code.get(i).is_some_and(|&c| is_ident_start(c)) {
        return None;
    }
    while code.get(i).is_some_and(|&c| is_word_char(c)) {
        i += 1;
    }
    i = skip_ws(code, i);
    if code.get(i) != Some(&'{') {
        return None;
    }
    Some(i + 1)
}

fn strip_cfg_test_modules(code_text: &str) -> Result<String, String> {
    let mut code: Vec<char> = code_text.chars().collect();
    let mut search_from = 0usize;
    while search_from < code.len() {
        let mut found: Option<(usize, usize)> = None;
        let mut probe = search_from;
        while probe < code.len() {
            if code[probe] == '#' {
                if let Some(end) = match_cfg_test_module(&code, probe) {
                    found = Some((probe, end));
                    break;
                }
            }
            probe += 1;
        }
        let Some((match_start, match_end)) = found else {
            break;
        };
        let open = match_end - 1;
        let mut depth: i64 = 1;
        let mut index = open + 1;
        while index < code.len() && depth > 0 {
            if code[index] == '{' {
                depth += 1;
            } else if code[index] == '}' {
                depth -= 1;
            }
            index += 1;
        }
        if depth != 0 {
            return Err(fail("source", "unclosed #[cfg(test)] module"));
        }
        mask_range(&mut code, match_start, index);
        search_from = index;
    }
    Ok(code.into_iter().collect())
}

fn split_top_level(text: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    let (mut braces, mut parentheses, mut brackets): (i64, i64, i64) = (0, 0, 0);
    let chars: Vec<char> = text.chars().collect();
    for (char_index, character) in chars.iter().enumerate() {
        match character {
            '{' => braces += 1,
            '}' => braces -= 1,
            '(' => parentheses += 1,
            ')' => parentheses -= 1,
            '[' => brackets += 1,
            ']' => brackets -= 1,
            ',' if braces == 0 && parentheses == 0 && brackets == 0 => {
                parts.push(chars[start..char_index].iter().collect());
                start = char_index + 1;
            }
            _ => {}
        }
    }
    parts.push(chars[start..].iter().collect());
    parts
}

#[derive(Debug)]
struct IdentToken {
    start: usize,
    end: usize,
    text: String,
}

fn identifier_tokens(chars: &[char]) -> Vec<IdentToken> {
    let mut tokens = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if is_ident_start(chars[i]) && (i == 0 || !is_word_char(chars[i - 1])) {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            tokens.push(IdentToken {
                start,
                end: i,
                text: chars[start..i].iter().collect(),
            });
        } else {
            i += 1;
        }
    }
    tokens
}

fn split_as_alias(value: &str) -> Vec<String> {
    let chars: Vec<char> = value.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            let ws_start = i;
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if chars[j..].starts_with(&['a', 's']) {
                let after_as = j + 2;
                if after_as < chars.len() && chars[after_as].is_whitespace() {
                    let mut k = after_as;
                    while k < chars.len() && chars[k].is_whitespace() {
                        k += 1;
                    }
                    parts.push(chars[start..ws_start].iter().collect());
                    start = k;
                    i = k;
                    continue;
                }
            }
            i = j;
        } else {
            i += 1;
        }
    }
    parts.push(chars[start..].iter().collect());
    parts
}

fn normalize_double_colons(code: &str) -> String {
    let chars: Vec<char> = code.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        let mut j = i;
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if j + 1 < chars.len() && chars[j] == ':' && chars[j + 1] == ':' {
            let mut k = j + 2;
            while k < chars.len() && chars[k].is_whitespace() {
                k += 1;
            }
            out.push(':');
            out.push(':');
            i = k;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out.into_iter().collect()
}

struct ImportChecker {
    file_name: String,
    declarations: HashSet<String>,
    imported_names: HashSet<String>,
}

impl ImportChecker {
    fn deny(&self, message: &str) -> String {
        fail(&self.file_name, &format!("denied: {message}"))
    }

    fn check_path(&self, path: &str) -> Result<(), String> {
        let parts: Vec<&str> = path.split("::").filter(|part| !part.is_empty()).collect();
        let root = parts.first().copied();
        match root {
            Some("crate") | Some("super") => {
                Err(self.deny(&format!("parent/crate path '{path}' is forbidden")))
            }
            Some(found)
                if found == "self"
                    || SAFE_PATH_ROOTS.contains(&found)
                    || self.declarations.contains(found)
                    || self.imported_names.contains(found) =>
            {
                Ok(())
            }
            Some("std") => {
                let module = parts.get(1).copied().unwrap_or("(root)");
                if ALLOWED_STD_MODULES.contains(&module) {
                    Ok(())
                } else {
                    Err(self.deny(&format!("std module '{module}' is not allowlisted")))
                }
            }
            Some("serde") | Some("serde_json") => Ok(()),
            _ => Err(self.deny(&format!(
                "external path root '{}' is not allowlisted",
                root.unwrap_or("undefined")
            ))),
        }
    }

    fn parse_use_tree(&mut self, tree: &str, prefix: &str, path: &str) -> Result<(), String> {
        let value = js_trim(tree);
        if value.is_empty() {
            return Err(fail(path, "empty use tree"));
        }
        if let Some(open) = value.find('{') {
            if !value.ends_with('}') {
                return Err(fail(path, "malformed use tree"));
            }
            let mut base = js_trim(&value[..open]).to_string();
            if let Some(stripped) = base.strip_suffix("::") {
                base = stripped.to_string();
            }
            if let Some(stripped) = base.strip_prefix("::") {
                base = stripped.to_string();
            }
            let full = if prefix.is_empty() {
                base.clone()
            } else {
                format!("{prefix}::{base}")
            };
            let grouped_std_root = prefix.is_empty() && base == "std";
            if !grouped_std_root {
                self.check_path(&full)?;
            }
            let inner = &value[open + 1..value.len() - 1];
            for child in split_top_level(inner) {
                self.parse_use_tree(&child, &full, path)?;
            }
            return Ok(());
        }
        let alias_parts = split_as_alias(value);
        let mut without_alias = js_trim(&alias_parts[0]).to_string();
        if let Some(stripped) = without_alias.strip_prefix("::") {
            without_alias = stripped.to_string();
        }
        let full = if without_alias == "self" && !prefix.is_empty() {
            prefix.to_string()
        } else if !prefix.is_empty() {
            format!("{prefix}::{without_alias}")
        } else {
            without_alias
        };
        self.check_path(&full)?;
        let imported_name = if alias_parts.len() > 1 {
            js_trim(&alias_parts[1]).to_string()
        } else {
            full.split("::").last().unwrap_or("").to_string()
        };
        let imported_root = full.split("::").next().unwrap_or("");
        let untrusted_alias =
            alias_parts.len() > 1 && ["std", "serde", "serde_json"].contains(&imported_root);
        if !imported_name.is_empty() && imported_name != "*" && !untrusted_alias {
            self.imported_names.insert(imported_name);
        }
        Ok(())
    }
}

fn reader_writer_methods_hit(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    for i in 0..chars.len() {
        if chars[i] != '.' {
            continue;
        }
        // Source regex `/\.\s*(?:read|...)\s*\(/` (mjs:40): the dot
        // anchors the match (pre-dot whitespace is irrelevant), JS
        // `\s*` after the dot and before `(` are skipped, and the
        // method name is compared in full (see the module register).
        let mut name_start = i + 1;
        while name_start < chars.len() && is_js_space(chars[name_start]) {
            name_start += 1;
        }
        if name_start >= chars.len() || !is_ident_start(chars[name_start]) {
            continue;
        }
        let mut end = name_start;
        while end < chars.len() && is_word_char(chars[end]) {
            end += 1;
        }
        let name: String = chars[name_start..end].iter().collect();
        let mut paren = end;
        while paren < chars.len() && is_js_space(chars[paren]) {
            paren += 1;
        }
        if READER_WRITER_METHODS.contains(&name.as_str()) && chars.get(paren) == Some(&'(') {
            return true;
        }
    }
    false
}

fn source_inclusion_hit(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let needle = ['i', 'n', 'c', 'l', 'u', 'd', 'e'];
    let mut search = 0usize;
    while let Some(start) = find_subslice(&chars, &needle, search) {
        search = start + 1;
        let boundary = if start >= 2 && chars[start - 2] == 'r' && chars[start - 1] == '#' {
            start - 2 == 0 || !is_word_char(chars[start - 3])
        } else {
            start == 0 || !is_word_char(chars[start - 1])
        };
        if !boundary {
            continue;
        }
        let mut end = start;
        while end < chars.len() && is_word_char(chars[end]) {
            end += 1;
        }
        let token: String = chars[start..end].iter().collect();
        let token_ok = token == "include"
            || (token.starts_with("include_")
                && token
                    .chars()
                    .nth("include_".len())
                    .is_some_and(is_ident_start));
        if !token_ok {
            continue;
        }
        let after = skip_ws(&chars, end);
        if chars.get(after) == Some(&'!') {
            return true;
        }
    }
    false
}

fn path_attributes_hit(code: &str) -> bool {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] != '#' {
            i += 1;
            continue;
        }
        let mut j = skip_ws(&chars, i + 1);
        if chars.get(j) != Some(&'[') {
            i = j.max(i + 1);
            continue;
        }
        j += 1;
        let content_start = j;
        while j < chars.len() && chars[j] != ']' {
            j += 1;
        }
        if j >= chars.len() {
            return false;
        }
        let content = &chars[content_start..j];
        let mut t = 0usize;
        while t + 4 <= content.len() {
            if content[t..t + 4] == ['p', 'a', 't', 'h'] {
                let boundary = t == 0 || !is_word_char(content[t - 1]);
                if boundary {
                    let after = skip_ws(content, t + 4);
                    if content.get(after) == Some(&'=') {
                        return true;
                    }
                }
            }
            t += 1;
        }
        i = j + 1;
    }
    false
}

fn env_macro_hit(chars: &[char], tokens: &[IdentToken]) -> bool {
    tokens.iter().any(|token| {
        (token.text == "env" || token.text == "option_env")
            && chars.get(skip_ws(chars, token.end)) == Some(&'!')
    })
}

fn check_imports(source: &str, file_name: &str) -> Result<usize, String> {
    let stripped = strip_rust_comments_and_literals(source);
    let stripped = strip_cfg_test_modules(&stripped)?;
    let code = normalize_double_colons(&stripped);
    let chars: Vec<char> = code.chars().collect();
    let tokens = identifier_tokens(&chars);
    let token_texts: HashSet<&str> = tokens.iter().map(|t| t.text.as_str()).collect();

    let mut declarations: HashSet<String> = HashSet::new();
    let declaration_keywords = [
        "struct", "enum", "trait", "type", "mod", "fn", "const", "static",
    ];
    let mut token_index = 0usize;
    while token_index < tokens.len() {
        let token = &tokens[token_index];
        if declaration_keywords.contains(&token.text.as_str()) {
            if let Some(next) = tokens.get(token_index + 1) {
                let between = &chars[token.end..next.start];
                if !between.is_empty() && between.iter().all(|c| c.is_whitespace()) {
                    declarations.insert(next.text.clone());
                    token_index += 2;
                    continue;
                }
            }
        }
        token_index += 1;
    }

    let mut checker = ImportChecker {
        file_name: file_name.to_string(),
        declarations,
        imported_names: HashSet::new(),
    };

    // Collect `use ...;` statements first (regex matchAll semantics),
    // then parse them in order so imported names accumulate.
    let mut uses: Vec<(usize, usize, String)> = Vec::new();
    let mut scan = 0usize;
    while scan < tokens.len() {
        let token = &tokens[scan];
        if token.text == "use" {
            let after = token.end;
            if chars.get(after).is_some_and(|c| c.is_whitespace()) {
                if let Some(semi) = (after..chars.len()).find(|&i| chars[i] == ';') {
                    let capture: String = chars[after..semi].iter().collect();
                    uses.push((token.start, semi + 1, capture));
                    // Advance the token scan past this statement.
                    while scan < tokens.len() && tokens[scan].start < semi + 1 {
                        scan += 1;
                    }
                    continue;
                }
            }
        }
        scan += 1;
    }
    let use_path = format!("{file_name}:use");
    for (_, _, capture) in &uses {
        checker.parse_use_tree(capture, "", &use_path)?;
    }

    for identifier in FORBIDDEN_IDENTIFIERS {
        if token_texts.contains(identifier) {
            return Err(checker.deny(&format!("forbidden identifier '{identifier}'")));
        }
    }
    let reader_writer_idents_hit = READER_WRITER_IDENTIFIERS
        .iter()
        .any(|word| token_texts.contains(word));
    if reader_writer_idents_hit || reader_writer_methods_hit(&code) {
        return Err(checker.deny("reader/writer I/O helpers are forbidden"));
    }
    if source_inclusion_hit(&code) {
        return Err(checker.deny("source/file inclusion macros are forbidden"));
    }
    if path_attributes_hit(&code) {
        return Err(checker.deny("#[path] attributes are forbidden"));
    }
    let env_words_hit = ENV_WORDS.iter().any(|word| token_texts.contains(word));
    if env_macro_hit(&chars, &tokens) || env_words_hit {
        return Err(checker.deny("environment/timezone access is forbidden"));
    }

    let mut masked: Vec<char> = chars.clone();
    for (start, end, _) in &uses {
        mask_range(&mut masked, *start, *end);
    }
    let masked_tokens = identifier_tokens(&masked);
    for token in &masked_tokens {
        if masked[token.end..].starts_with(&[':', ':']) {
            checker.check_path(&token.text)?;
        }
    }
    Ok(uses.len())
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
                map.shift_remove(*last);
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
