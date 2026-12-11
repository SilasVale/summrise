//! Port of `scripts/check-c6-contract.mjs` (R48 Slice 2 spec §§1–4): validates
//! the C6 channel-gap contract fixture with the same 25 rules, byte-identical
//! PASS/FAIL output on stdout (exit 0/1) and exit-2 errors on stderr, except
//! the enumerated OUTPUT-DEVIATION register D-C6-1..7 (spec §6).

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// The fixture's `cases` keys in file order.
///
/// `serde_json`'s default `Map` is a `BTreeMap`, so a plain `Value` loses the
/// order objects were written in. The 25 rules walk `cases` in file order (the
/// JS `Object.keys` order the mjs script uses), so that order is read here
/// explicitly instead of depending on the `preserve_order` feature: that
/// feature is process-global and would silently change JSON key order for
/// every other crate built in the same workspace.
#[derive(Default)]
struct CaseOrder(Vec<String>);

impl<'de> serde::Deserialize<'de> for CaseOrder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OrderVisitor;
        impl<'de> serde::de::Visitor<'de> for OrderVisitor {
            type Value = CaseOrder;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an object of cases")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<CaseOrder, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, _)) = map.next_entry::<String, Value>()? {
                    keys.push(key);
                }
                Ok(CaseOrder(keys))
            }
        }
        deserializer.deserialize_map(OrderVisitor)
    }
}

#[derive(serde::Deserialize)]
struct FixtureOrder {
    #[serde(default)]
    cases: CaseOrder,
}

/// Read the `cases` key order out of the fixture text; `None` when the text is
/// not an object (the rules then walk the parsed `Value` as before).
fn case_order(text: &str) -> Option<Vec<String>> {
    serde_json::from_str::<FixtureOrder>(text)
        .ok()
        .map(|fixture| fixture.cases.0)
}

const SCRIPT: &str = "scripts/check-c6-contract.mjs";
const DEFAULT_REL: &str = ".superpowers/sdd/round36-release/c6-contract-fixture.json";
const MAX_SAFE_INTEGER_F: f64 = 9_007_199_254_740_991.0;

pub fn run(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let code = run_inner(root, args, stdout, stderr);
    // Flush before returning: `main` ends with `process::exit` (spec §1.2, T13).
    let _ = stdout.flush();
    let _ = stderr.flush();
    code
}

fn run_inner(root: &Path, args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    // Strict argv parser ported literally from the mjs main loop (spec §1.3):
    // only `--fixture <non-empty>` is accepted; last wins; anything else is an
    // exit-2 unknown-argument on stderr and the file is never read.
    let mut fixture_path: Option<String> = None;
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--fixture" && args.get(index + 1).is_some_and(|value| !value.is_empty())
        {
            fixture_path = args.get(index + 1).cloned();
            index += 2;
        } else {
            let _ = writeln!(
                stderr,
                "c6-contract: unknown argument {} (use: --fixture <path>)",
                args[index]
            );
            return 2;
        }
    }
    let path = fixture_path.unwrap_or_else(|| {
        lexical_normalize(&root.join(DEFAULT_REL))
            .to_string_lossy()
            .into_owned()
    });
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            let _ = writeln!(stderr, "c6-contract: cannot read fixture {path}: {err}");
            return 2;
        }
    };
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(err) => {
            let _ = writeln!(stderr, "c6-contract: cannot read fixture {path}: {err}");
            return 2;
        }
    };
    let order = case_order(&text);
    let (errors, cases) = validate_fixture(&value, order.as_deref());
    if errors.is_empty() {
        let _ = writeln!(
            stdout,
            "c6-contract: PASS \u{2014} {} rules, {} cases, {path}",
            RULES.len(),
            cases
        );
        0
    } else {
        let _ = writeln!(
            stdout,
            "c6-contract: FAIL \u{2014} {} error(s) in {path}",
            errors.len()
        );
        for (err_path, message) in &errors {
            let _ = writeln!(stdout, "  {err_path}: {message}");
        }
        1
    }
}

struct Ctx<'a> {
    f: &'a Value,
    case_order: Option<&'a [String]>,
    errors: Vec<(String, String)>,
}

impl<'a> Ctx<'a> {
    fn err(&mut self, path: &str, message: String) {
        self.errors.push((path.to_owned(), message));
    }

    fn top(&self, key: &str) -> Option<&'a Value> {
        get(Some(self.f), key)
    }

    fn sub(&self, key: &str, sub_key: &str) -> Option<&'a Value> {
        get(self.top(key), sub_key)
    }
}

#[cfg(test)]
const RULE_NAMES: [&str; 25] = [
    "schema",
    "wire-key",
    "outage-key-set",
    "source-enum-set",
    "precedence",
    "constants",
    "parity-gate",
    "return-epoch",
    "return-iso",
    "return-title",
    "required-cases",
    "boundary-cases",
    "case-gap-top-level",
    "case-accepts-flag",
    "case-gap-acceptance",
    "case-reject-has-no-outage",
    "case-accept-has-outage",
    "case-outage-key-set",
    "case-outage-away",
    "case-outage-back-at",
    "case-outage-source",
    "case-both-sources",
    "case-web-types",
    "case-web-floor",
    "case-restart",
];

const RULES: [fn(&mut Ctx); 25] = [
    r01_schema,
    r02_wire_key,
    r03_outage_key_set,
    r04_source_enum_set,
    r05_precedence,
    r06_constants,
    r07_parity_gate,
    r08_return_epoch,
    r09_return_iso,
    r10_return_title,
    r11_required_cases,
    r12_boundary_cases,
    r13_case_gap_top_level,
    r14_case_accepts_flag,
    r15_case_gap_acceptance,
    r16_case_reject_has_no_outage,
    r17_case_accept_has_outage,
    r18_case_outage_key_set,
    r19_case_outage_away,
    r20_case_outage_back_at,
    r21_case_outage_source,
    r22_case_both_sources,
    r23_case_web_types,
    r24_case_web_floor,
    r25_case_restart,
];

fn validate_fixture(f: &Value, case_order: Option<&[String]>) -> (Vec<(String, String)>, usize) {
    // Non-object top level behaves as an empty object (mjs `fixture ?? {}` path
    // plus the D-C6-3 envelope for arrays/strings).
    let empty = Value::Object(serde_json::Map::new());
    let f = if f.is_object() { f } else { &empty };
    let mut ctx = Ctx {
        f,
        case_order,
        errors: Vec::new(),
    };
    for rule in RULES {
        rule(&mut ctx);
    }
    let cases = match get(Some(f), "cases") {
        Some(Value::Object(map)) => map.len(),
        _ => 0,
    };
    (ctx.errors, cases)
}

/// JS `v?.key` with has-own semantics: missing stays `None` (renders
/// `undefined`), an explicit JSON null stays `Some(Null)` (renders `null`).
fn get<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v.and_then(Value::as_object).and_then(|map| map.get(key))
}

fn has_own(v: Option<&Value>, key: &str) -> bool {
    get(v, key).is_some()
}

fn is_integer(v: Option<&Value>) -> bool {
    v.and_then(Value::as_f64)
        .is_some_and(|n| n.is_finite() && n.fract() == 0.0)
}

fn is_u64(v: Option<&Value>) -> bool {
    is_integer(v)
        && v.and_then(Value::as_f64)
            .is_some_and(|n| (0.0..=MAX_SAFE_INTEGER_F).contains(&n))
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

fn num_or_nan(v: Option<&Value>) -> f64 {
    num(v).unwrap_or(f64::NAN)
}

fn is_str(v: Option<&Value>, want: &str) -> bool {
    matches!(v, Some(Value::String(s)) if s == want)
}

fn same_set(v: Option<&Value>, expected: &[&str]) -> bool {
    let Some(Value::Array(items)) = v else {
        return false;
    };
    if items.len() != expected.len() {
        return false;
    }
    let mut got: Vec<String> = items.iter().map(|item| show(Some(item))).collect();
    let mut want: Vec<String> = expected
        .iter()
        .map(|s| show(Some(&Value::from(*s))))
        .collect();
    got.sort();
    want.sort();
    got == want
}

/// JS `JSON.stringify(v)`; `None` (absent) renders as the literal `undefined`.
fn show(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_owned(),
        Some(value) => render_value(value),
    }
}

fn render_value(v: &Value) -> String {
    match v {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => format_js_number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_owned()),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(render_value).collect();
            format!("[{}]", parts.join(","))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, val)| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k).unwrap_or_else(|_| "\"\"".to_owned()),
                        render_value(val)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

/// JS Number-to-string for the enveloped range: integral values within the
/// safe-integer bound render as plain integers (`86400000.0` -> `86400000`,
/// `-0` -> `0`); non-finite renders `null` (spec §2.2; D-C6-4 extremes aside).
fn format_js_number(f: f64) -> String {
    if !f.is_finite() {
        return "null".to_owned();
    }
    if f.fract() == 0.0 && f.abs() <= MAX_SAFE_INTEGER_F {
        return format!("{}", f as i64);
    }
    serde_json::to_string(&f).unwrap_or_else(|_| "null".to_owned())
}

/// JS template interpolation `${v}` (raw, not JSON-quoted).
fn raw(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => format_js_number(n.as_f64().unwrap_or(f64::NAN)),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => items.iter().map(join_elem).collect::<Vec<_>>().join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// One `Array.prototype.join` element: null becomes the empty string.
fn join_elem(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => format_js_number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(join_elem).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

fn join_values(v: Option<&Value>, sep: &str) -> String {
    match v {
        Some(Value::Array(items)) => items.iter().map(join_elem).collect::<Vec<_>>().join(sep),
        _ => String::new(),
    }
}

fn js_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

fn js_strict_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(p), Some(q)) => p == q,
            _ => false,
        },
        _ => false,
    }
}

fn same_value(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => js_strict_eq(x, y),
        _ => false,
    }
}

fn array_contains(v: Option<&Value>, needle: Option<&Value>) -> bool {
    let Some(Value::Array(items)) = v else {
        return false;
    };
    match needle {
        Some(n) => items.iter().any(|item| js_strict_eq(item, n)),
        None => false,
    }
}

fn case_entries<'b>(ctx: &Ctx<'b>) -> Vec<(&'b String, &'b Value)> {
    let Some(Value::Object(map)) = get(Some(ctx.f), "cases") else {
        return Vec::new();
    };
    match ctx.case_order {
        // The order names the walk; the map still owns the key and value.
        Some(order) => order
            .iter()
            .filter_map(|name| map.get_key_value(name.as_str()))
            .collect(),
        None => map.iter().collect(),
    }
}

/// Component-wise lexical normalization (drop `.`, pop `name/..`); no
/// filesystem or symlink access, mirroring the mjs URL resolution (spec §1.4).
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir => out.push("/"),
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::Normal(name) => out.push(name),
        }
    }
    out
}

/// `new Date(ms).toISOString()` for the JS-valid range; `None` beyond
/// +/-8.64e15 ms (spec §2.3, deviation D-C6-3).
fn iso_from_epoch_ms(ms: i64) -> Option<String> {
    if ms.unsigned_abs() > 8_640_000_000_000_000 {
        return None;
    }
    let days = ms.div_euclid(86_400_000);
    let tod = ms.rem_euclid(86_400_000);
    let hour = tod / 3_600_000;
    let minute = (tod % 3_600_000) / 60_000;
    let second = (tod % 60_000) / 1_000;
    let msec = tod % 1_000;
    let (year, month, day) = civil_from_days(days);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{msec:03}Z"
    ))
}

/// Howard Hinnant's `civil_from_days` (proleptic Gregorian, days since epoch).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

fn r01_schema(ctx: &mut Ctx) {
    if !is_str(ctx.top("schema"), "c6-contract-fixture/1") {
        ctx.err(
            "schema",
            format!(
                "expected {}, got {}",
                show(Some(&Value::from("c6-contract-fixture/1"))),
                show(ctx.top("schema"))
            ),
        );
    }
}

fn r02_wire_key(ctx: &mut Ctx) {
    let got = get(ctx.top("wire"), "key");
    if !is_str(got, "channel_gap_ms") {
        ctx.err(
            "wire.key",
            format!(
                "expected \"channel_gap_ms\" (top-level device wire key), got {}",
                show(got)
            ),
        );
    }
}

fn r03_outage_key_set(ctx: &mut Ctx) {
    let want = ["away_ms", "back_at_ms", "source"];
    let got = get(ctx.top("wire"), "last_outage_keys");
    if !same_set(got, &want) {
        ctx.err(
            "wire.last_outage_keys",
            format!("expected exactly {}, got {}", want.join(", "), show(got)),
        );
    }
}

fn r04_source_enum_set(ctx: &mut Ctx) {
    let want = ["console", "device"];
    let got = get(ctx.top("wire"), "source_values");
    if !same_set(got, &want) {
        ctx.err(
            "wire.source_values",
            format!("expected exactly {}, got {}", want.join(", "), show(got)),
        );
    }
}

fn r05_precedence(ctx: &mut Ctx) {
    let got = get(ctx.top("wire"), "precedence");
    if join_values(got, ",") != "console pair,device gap,journal" {
        ctx.err(
            "wire.precedence",
            format!(
                "expected [console pair,device gap,journal] (console wins over device), got {}",
                show(got)
            ),
        );
    }
}

fn r06_constants(ctx: &mut Ctx) {
    let c = ctx.top("constants");
    let minute = get(c, "minute_ms");
    if !(is_integer(minute) && num_or_nan(minute) > 0.0) {
        ctx.err(
            "constants.minute_ms",
            format!("expected a positive integer, got {}", show(minute)),
        );
    }
    let minute_f = num_or_nan(minute);
    let day_field = num_or_nan(get(c, "day_ms"));
    let max_field = num_or_nan(get(c, "max_channel_gap_ms"));
    let derived = [
        ("day_ms", 1440.0 * minute_f, "1440 * minute_ms"),
        ("recovery_floor_ms", 5.0 * minute_f, "5 * minute_ms"),
        ("max_channel_gap_ms", 30.0 * day_field, "30 * day_ms"),
        (
            "over_max_channel_gap_ms",
            max_field + 1.0,
            "max_channel_gap_ms + 1",
        ),
    ];
    for (key, want, from) in derived {
        let got = get(c, key);
        if num(got) != Some(want) {
            ctx.err(
                &format!("constants.{key}"),
                format!(
                    "expected {} ({from}), got {}",
                    format_js_number(want),
                    show(got)
                ),
            );
        }
    }
}

fn r07_parity_gate(ctx: &mut Ctx) {
    let p = ctx.top("parity_gate");
    if !matches!(get(p, "script_in_tree"), Some(Value::Bool(true))) {
        ctx.err(
            "parity_gate.script_in_tree",
            format!(
                "expected true (a real in-tree gate), got {}",
                show(get(p, "script_in_tree"))
            ),
        );
    }
    if !is_str(get(p, "status"), "active") {
        ctx.err(
            "parity_gate.status",
            format!("expected \"active\", got {}", show(get(p, "status"))),
        );
    }
    if !is_str(get(p, "script"), SCRIPT) {
        ctx.err(
            "parity_gate.script",
            format!(
                "expected {}, got {}",
                show(Some(&Value::from(SCRIPT))),
                show(get(p, "script"))
            ),
        );
    }
}

fn r08_return_epoch(ctx: &mut Ctx) {
    let epoch = ctx.sub("return_instant", "epoch_ms");
    if !is_u64(epoch) {
        ctx.err(
            "return_instant.epoch_ms",
            format!(
                "expected a u64 epoch-ms number (never an ISO string), got {}",
                show(epoch)
            ),
        );
    }
}

fn r09_return_iso(ctx: &mut Ctx) {
    let r = ctx.top("return_instant");
    let epoch = get(r, "epoch_ms");
    if is_u64(epoch) {
        if let Some(epoch_f) = num(epoch) {
            match iso_from_epoch_ms(epoch_f as i64) {
                Some(expected) => {
                    let iso = get(r, "iso");
                    if !is_str(iso, &expected) {
                        ctx.err(
                            "return_instant.iso",
                            format!(
                                "expected {} from epoch_ms, got {}",
                                show(Some(&Value::from(expected))),
                                show(iso)
                            ),
                        );
                    }
                }
                None => {
                    ctx.err(
                        "return_instant.iso",
                        format!(
                            "expected a valid ISO instant from epoch_ms, got {}",
                            show(get(r, "iso"))
                        ),
                    );
                }
            }
        }
    }
}

fn r10_return_title(ctx: &mut Ctx) {
    let t = ctx.sub("return_instant", "web_title");
    let ok =
        matches!(t, Some(Value::String(s)) if s.contains("exactMoment") && s.contains("epoch_ms"));
    if !ok {
        ctx.err(
            "return_instant.web_title",
            format!(
                "expected the exactMoment(epoch_ms) title contract, got {}",
                show(t)
            ),
        );
    }
}

fn r11_required_cases(ctx: &mut Ctx) {
    for name in ["both_sources", "restart_inside_gap"] {
        if !has_own(ctx.top("cases"), name) {
            ctx.err(
                &format!("cases.{name}"),
                format!("required case {name} is missing (both-sources / restart contract)"),
            );
        }
    }
}

fn r12_boundary_cases(ctx: &mut Ctx) {
    let mut gaps: Vec<Option<&Value>> = Vec::new();
    for (_name, case) in case_entries(ctx) {
        gaps.push(get(Some(case), "channel_gap_ms"));
    }
    let c = ctx.top("constants");
    let max = get(c, "max_channel_gap_ms");
    if !gaps.iter().any(|gap| same_value(*gap, max)) {
        ctx.err(
            "cases",
            format!(
                "no case pins the inclusive max_channel_gap_ms boundary ({})",
                raw(max)
            ),
        );
    }
    let over = get(c, "over_max_channel_gap_ms");
    if !gaps.iter().any(|gap| same_value(*gap, over)) {
        ctx.err(
            "cases",
            format!(
                "no case pins the rejected over_max_channel_gap_ms boundary ({})",
                raw(over)
            ),
        );
    }
}

fn r13_case_gap_top_level(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let path = format!("case {name}.channel_gap_ms");
        if !has_own(Some(case), "channel_gap_ms") {
            ctx.err(
                &path,
                "must be a top-level integer on the case (a nested or absent gap is not a device case)"
                    .to_owned(),
            );
        } else {
            let gap = get(Some(case), "channel_gap_ms");
            if !matches!(gap, Some(Value::Null)) && !is_integer(gap) {
                ctx.err(
                    &path,
                    format!(
                        "must be an integer ms or null when rejected, got {}",
                        show(gap)
                    ),
                );
            }
        }
    }
}

fn r14_case_accepts_flag(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let accepts = get(Some(case), "console_accepts");
        if !matches!(accepts, Some(Value::Bool(_))) {
            ctx.err(
                &format!("case {name}.console_accepts"),
                format!("expected a boolean, got {}", show(accepts)),
            );
        }
    }
}

fn r15_case_gap_acceptance(ctx: &mut Ctx) {
    let max_raw = ctx.sub("constants", "max_channel_gap_ms");
    let max_num = num(max_raw);
    for (name, case) in case_entries(ctx) {
        let accepts = match get(Some(case), "console_accepts") {
            Some(Value::Bool(b)) => *b,
            _ => continue,
        };
        let gap = get(Some(case), "channel_gap_ms");
        let gap_num = num(gap);
        let valid = is_integer(gap)
            && gap_num.is_some_and(|g| g >= 1.0)
            && max_num.is_some_and(|m| gap_num.is_some_and(|g| g <= m));
        if accepts != valid {
            ctx.err(
                &format!("case {name}.console_accepts"),
                format!(
                    "expected {valid} for channel_gap_ms {} (console accepts integers in 1..={}), got {accepts}",
                    show(gap),
                    raw(max_raw)
                ),
            );
        }
    }
}

fn r16_case_reject_has_no_outage(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let rejected = matches!(get(Some(case), "console_accepts"), Some(Value::Bool(false)));
        let outage = get(Some(case), "last_outage");
        if rejected && !matches!(outage, Some(Value::Null)) {
            ctx.err(
                &format!("case {name}.last_outage"),
                format!(
                    "must be null when the gap is rejected (no proved outage), got {}",
                    show(outage)
                ),
            );
        }
    }
}

fn r17_case_accept_has_outage(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let accepted = matches!(get(Some(case), "console_accepts"), Some(Value::Bool(true)));
        let outage = get(Some(case), "last_outage");
        if accepted && !matches!(outage, Some(Value::Object(_))) {
            ctx.err(
                &format!("case {name}.last_outage"),
                format!(
                    "must be a 3-key outage object when the gap is accepted, got {}",
                    show(outage)
                ),
            );
        }
    }
}

fn r18_case_outage_key_set(ctx: &mut Ctx) {
    let want_raw = ctx.sub("wire", "last_outage_keys");
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let keys: Vec<String> = outage.keys().cloned().collect();
        let ok = match want_raw {
            Some(Value::Array(want_items)) => {
                if keys.len() != want_items.len() {
                    false
                } else {
                    let mut got: Vec<String> = keys
                        .iter()
                        .map(|k| show(Some(&Value::from(k.as_str()))))
                        .collect();
                    let mut want: Vec<String> =
                        want_items.iter().map(|item| show(Some(item))).collect();
                    got.sort();
                    want.sort();
                    got == want
                }
            }
            _ => false,
        };
        if !ok {
            ctx.err(
                &format!("case {name}.last_outage"),
                format!(
                    "expected exactly {}, got {}",
                    join_values(want_raw, ", "),
                    keys.join(", ")
                ),
            );
        }
    }
}

fn r19_case_outage_away(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let console_gap = get(Some(case), "console_gap_ms");
        let channel_gap = get(Some(case), "channel_gap_ms");
        let expected = if is_integer(console_gap) {
            match (num(console_gap), num(channel_gap)) {
                (Some(a), Some(b)) => a.min(b),
                _ => f64::NAN,
            }
        } else {
            num_or_nan(channel_gap)
        };
        let away = outage.get("away_ms");
        if !is_u64(away) || num(away) != Some(expected) {
            ctx.err(
                &format!("case {name}.last_outage.away_ms"),
                format!(
                    "expected {} ms (the winning gap), got {}",
                    format_js_number(expected),
                    show(away)
                ),
            );
        }
    }
}

fn r20_case_outage_back_at(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let back = outage.get("back_at_ms");
        let path = format!("case {name}.last_outage.back_at_ms");
        if matches!(back, Some(Value::String(_))) {
            ctx.err(
                &path,
                format!(
                    "expected a u64 epoch-ms number, NEVER an ISO string; got {}",
                    show(back)
                ),
            );
        } else if !is_u64(back) {
            ctx.err(
                &path,
                format!("expected a u64 epoch-ms integer, got {}", show(back)),
            );
        }
    }
}

fn r21_case_outage_source(ctx: &mut Ctx) {
    let allowed = ctx.sub("wire", "source_values");
    let joined = join_values(allowed, " | ");
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let source = outage.get("source");
        if !array_contains(allowed, source) {
            ctx.err(
                &format!("case {name}.last_outage.source"),
                format!("expected one of {joined}, got {}", show(source)),
            );
        }
    }
}

fn r22_case_both_sources(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        if !is_integer(get(Some(case), "console_gap_ms")) {
            continue;
        }
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let source = outage.get("source");
        if !is_str(source, "console") {
            ctx.err(
                &format!("case {name}.last_outage.source"),
                format!(
                    "console pair wins over the device gap (wire.precedence), got {}",
                    show(source)
                ),
            );
        }
    }
}

fn r23_case_web_types(ctx: &mut Ctx) {
    let allowed = ctx.sub("wire", "source_values");
    let joined = join_values(allowed, " | ");
    for (name, case) in case_entries(ctx) {
        let case_opt = Some(case);
        if has_own(case_opt, "web_text") {
            let web_text = get(case_opt, "web_text");
            let ok = matches!(web_text, Some(Value::Null))
                || matches!(web_text, Some(Value::String(s)) if !s.is_empty());
            if !ok {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!(
                        "expected null or a non-empty string, got {}",
                        show(web_text)
                    ),
                );
            }
        }
        if has_own(case_opt, "web_attribute") {
            let web_attribute = get(case_opt, "web_attribute");
            if !matches!(web_attribute, Some(Value::Null))
                && !array_contains(allowed, web_attribute)
            {
                ctx.err(
                    &format!("case {name}.web_attribute"),
                    format!(
                        "expected null or one of {joined}, got {}",
                        show(web_attribute)
                    ),
                );
            }
        }
        if matches!(get(case_opt, "console_accepts"), Some(Value::Bool(false)))
            && has_own(case_opt, "web_text")
        {
            let web_text = get(case_opt, "web_text");
            if !matches!(web_text, Some(Value::Null)) {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!("a rejected gap must draw no line, got {}", show(web_text)),
                );
            }
        }
    }
}

fn r24_case_web_floor(ctx: &mut Ctx) {
    let floor_raw = ctx.sub("constants", "recovery_floor_ms");
    let floor_num = num(floor_raw);
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        if !has_own(Some(case), "web_text") {
            continue;
        }
        let web_text = get(Some(case), "web_text");
        if let (Some(away), Some(floor)) = (num(outage.get("away_ms")), floor_num) {
            if away < floor && !matches!(web_text, Some(Value::Null)) {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!(
                        "expected null below the {} ms web floor, got {}",
                        raw(floor_raw),
                        show(web_text)
                    ),
                );
            }
            if away >= floor
                && matches!(web_text, Some(Value::Null))
                && !js_truthy(get(Some(case), "restart_inside_gap"))
            {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!(
                        "expected a non-null line at or above the {} ms floor, got null",
                        raw(floor_raw)
                    ),
                );
            }
        }
    }
}

fn r25_case_restart(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        if name.as_str() != "restart_inside_gap" && !has_own(Some(case), "duration_shown") {
            continue;
        }
        let path = format!("case {name}");
        if !matches!(get(Some(case), "duration_shown"), Some(Value::Bool(false))) {
            ctx.err(
                &format!("{path}.duration_shown"),
                "a console restart inside the gap must withhold the duration (duration_shown: false)"
                    .to_owned(),
            );
        }
        let web_text = get(Some(case), "web_text");
        let sentence_ok = matches!(web_text, Some(Value::String(s)) if !s.is_empty() && !s.contains("back after"));
        if !sentence_ok {
            ctx.err(
                &format!("{path}.web_text"),
                "restart must still draw a sentence with no duration (no \"back after\")"
                    .to_owned(),
            );
        }
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let (Some(back), Some(away)) = (num(outage.get("back_at_ms")), num(outage.get("away_ms")))
        else {
            continue;
        };
        let begin = back - away;
        let restarted = get(Some(case), "console_restarted_at_ms");
        let inside =
            is_integer(restarted) && num(restarted).is_some_and(|r| r > begin && r <= back);
        if !inside {
            ctx.err(
                &format!("{path}.console_restarted_at_ms"),
                format!(
                    "must lie in ({}, {}] (restart inside the gap), got {}",
                    format_js_number(begin),
                    format_js_number(back),
                    show(restarted)
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    fn canonical() -> Value {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.superpowers/sdd/round36-release/c6-contract-fixture.json");
        let text = std::fs::read_to_string(&path).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn joined(f: &Value) -> String {
        validate_fixture(f, None)
            .0
            .iter()
            .map(|(p, m)| format!("{p}: {m}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn at<'a>(f: &'a mut Value, path: &[&str]) -> &'a mut Value {
        let mut cur = f;
        for key in path {
            cur = cur.as_object_mut().unwrap().get_mut(*key).unwrap();
        }
        cur
    }

    fn set(f: &mut Value, path: &[&str], value: Value) {
        *at(f, path) = value;
    }

    fn del(f: &mut Value, path: &[&str]) {
        let (last, parents) = path.split_last().unwrap();
        at(f, parents)
            .as_object_mut()
            .unwrap()
            .remove(*last)
            .unwrap();
    }

    fn three_key_outage(source: &str, away: i64) -> Value {
        json!({"away_ms": away, "back_at_ms": 1794133200000i64, "source": source})
    }

    #[test]
    fn is_integer_semantics() {
        let cases: Vec<(Value, bool)> = vec![
            (json!(0), true),
            (json!(-1), true),
            (json!(2460000.5), false),
            (json!("41m"), false),
            (Value::Null, false),
            (json!(9007199254740992i64), true),
            (json!(true), false),
        ];
        for (value, want) in &cases {
            assert_eq!(is_integer(Some(value)), *want, "{value}");
        }
        assert!(!is_integer(None));
    }

    #[test]
    fn is_u64_bound_is_max_safe_integer() {
        assert!(is_u64(Some(&json!(0))));
        assert!(is_u64(Some(&json!(9007199254740991i64))));
        assert!(!is_u64(Some(&json!(9007199254740992i64))));
        assert!(!is_u64(Some(&json!(-1))));
        let saturate: Value = serde_json::from_str("18446744073709552000").unwrap();
        assert!(!is_u64(Some(&saturate)));
        assert!(is_u64(Some(&json!(1794133200000i64))));
        assert!(!is_u64(None));
    }

    #[test]
    fn same_set_is_order_insensitive() {
        let shuffled = json!(["source", "away_ms", "back_at_ms"]);
        assert!(same_set(
            Some(&shuffled),
            &["away_ms", "back_at_ms", "source"]
        ));
        let short = json!(["away_ms", "back_at_ms"]);
        assert!(!same_set(
            Some(&short),
            &["away_ms", "back_at_ms", "source"]
        ));
        let dup = json!(["away_ms", "away_ms", "source"]);
        assert!(!same_set(Some(&dup), &["away_ms", "back_at_ms", "source"]));
        assert!(!same_set(Some(&json!("away_ms")), &["away_ms"]));
        assert!(!same_set(None, &["away_ms"]));
    }

    #[test]
    fn show_and_format_js_number() {
        assert_eq!(show(None), "undefined");
        assert_eq!(show(Some(&Value::Null)), "null");
        assert_eq!(show(Some(&json!("device"))), "\"device\"");
        assert_eq!(format_js_number(86400000.0), "86400000");
        let parsed: Value = serde_json::from_str("86400000.0").unwrap();
        assert_eq!(show(Some(&parsed)), "86400000");
        assert_eq!(format_js_number(2460000.5), "2460000.5");
        assert_eq!(show(Some(&json!(["console"]))), "[\"console\"]");
        assert_eq!(format_js_number(f64::NAN), "null");
        assert_eq!(format_js_number(-0.0), "0");
        // serde_json's default Map is a BTreeMap, so an object renders its keys
        // lexicographically. Case iteration order is preserved explicitly
        // (CaseOrder); the object face is the one place JS insertion order is
        // not carried, and only error text can see it.
        let obj: Value = serde_json::from_str("{\"b\":1,\"a\":2}").unwrap();
        assert_eq!(show(Some(&obj)), "{\"a\":2,\"b\":1}");
    }

    #[test]
    fn iso_vectors() {
        assert_eq!(
            iso_from_epoch_ms(0).as_deref(),
            Some("1970-01-01T00:00:00.000Z")
        );
        assert_eq!(
            iso_from_epoch_ms(1794133200000).as_deref(),
            Some("2026-11-08T10:20:00.000Z")
        );
        assert_eq!(
            iso_from_epoch_ms(-1).as_deref(),
            Some("1969-12-31T23:59:59.999Z")
        );
        assert_eq!(iso_from_epoch_ms(8640000000000001), None);
        assert!(iso_from_epoch_ms(8639999999999999).is_some());
    }

    #[test]
    fn canonical_fixture_passes_all_rules() {
        let fixture = canonical();
        let (errors, cases) = validate_fixture(&fixture, None);
        assert_eq!(
            errors,
            Vec::<(String, String)>::new(),
            "{}",
            joined(&fixture)
        );
        assert_eq!(RULES.len(), 25);
        assert_eq!(RULE_NAMES.len(), 25);
        assert_eq!(cases, 16);
    }

    #[test]
    fn every_mutation_is_caught() {
        type Mutation = Box<dyn Fn(&mut Value)>;
        const ISO: &str = "2026-11-08T10:20:00.000Z";
        let mutations: Vec<(&str, Mutation, &str)> = vec![
            (
                "schema version",
                Box::new(|f| set(f, &["schema"], json!("c6-contract-fixture/2"))),
                "schema:",
            ),
            (
                "wire key",
                Box::new(|f| set(f, &["wire", "key"], json!("gap_ms"))),
                "wire.key:",
            ),
            (
                "outage key set",
                Box::new(|f| {
                    at(f, &["wire", "last_outage_keys"])
                        .as_array_mut()
                        .unwrap()
                        .pop()
                        .unwrap();
                }),
                "wire.last_outage_keys:",
            ),
            (
                "source enum set",
                Box::new(|f| {
                    at(f, &["wire", "source_values"])
                        .as_array_mut()
                        .unwrap()
                        .push(json!("journal"));
                }),
                "wire.source_values:",
            ),
            (
                "precedence order",
                Box::new(|f| {
                    at(f, &["wire", "precedence"])
                        .as_array_mut()
                        .unwrap()
                        .reverse();
                }),
                "wire.precedence:",
            ),
            (
                "day constant",
                Box::new(|f| set(f, &["constants", "day_ms"], json!(999))),
                "constants.day_ms:",
            ),
            (
                "floor constant",
                Box::new(|f| set(f, &["constants", "recovery_floor_ms"], json!(1))),
                "constants.recovery_floor_ms:",
            ),
            (
                "max-gap constant",
                Box::new(|f| set(f, &["constants", "max_channel_gap_ms"], json!(1))),
                "constants.max_channel_gap_ms:",
            ),
            (
                "over-max constant",
                Box::new(|f| {
                    let max = at(f, &["constants", "max_channel_gap_ms"]).clone();
                    set(f, &["constants", "over_max_channel_gap_ms"], max);
                }),
                "constants.over_max_channel_gap_ms:",
            ),
            (
                "parity gate status",
                Box::new(|f| set(f, &["parity_gate", "status"], json!("skipped"))),
                "parity_gate.status:",
            ),
            (
                "parity gate in-tree flag",
                Box::new(|f| set(f, &["parity_gate", "script_in_tree"], json!(false))),
                "parity_gate.script_in_tree:",
            ),
            (
                "parity gate script name",
                Box::new(|f| set(f, &["parity_gate", "script"], json!("scripts/nope.mjs"))),
                "parity_gate.script:",
            ),
            (
                "return epoch-ms is a number",
                Box::new(|f| set(f, &["return_instant", "epoch_ms"], json!(ISO))),
                "return_instant.epoch_ms:",
            ),
            (
                "return epoch-ms matches ISO",
                Box::new(|f| {
                    set(
                        f,
                        &["return_instant", "iso"],
                        json!("2026-11-08T10:21:00.000Z"),
                    )
                }),
                "return_instant.iso:",
            ),
            (
                "return title contract",
                Box::new(|f| set(f, &["return_instant", "web_title"], json!(""))),
                "return_instant.web_title:",
            ),
            (
                "nested gap fails",
                Box::new(|f| {
                    let gap = at(f, &["cases", "valid_41m", "channel_gap_ms"]).clone();
                    let case = at(f, &["cases", "valid_41m"]);
                    let map = case.as_object_mut().unwrap();
                    map.insert("nested".to_owned(), json!({"channel_gap_ms": gap}));
                    map.remove("channel_gap_ms").unwrap();
                }),
                "case valid_41m.channel_gap_ms:",
            ),
            (
                "absent gap fails",
                Box::new(|f| del(f, &["cases", "floor_2m", "channel_gap_ms"])),
                "case floor_2m.channel_gap_ms:",
            ),
            (
                "fractional gap fails",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "valid_41m", "channel_gap_ms"],
                        json!(2460000.5),
                    )
                }),
                "case valid_41m.channel_gap_ms:",
            ),
            (
                "negative gap must be rejected",
                Box::new(|f| set(f, &["cases", "negative", "console_accepts"], json!(true))),
                "case negative.console_accepts:",
            ),
            (
                "accepted gap must be positive",
                Box::new(|f| set(f, &["cases", "zero", "console_accepts"], json!(true))),
                "case zero.console_accepts:",
            ),
            (
                "upper boundary inclusive",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "exactly_30d", "console_accepts"],
                        json!(false),
                    )
                }),
                "case exactly_30d.console_accepts:",
            ),
            (
                "over-max boundary rejected",
                Box::new(|f| set(f, &["cases", "over_30d", "console_accepts"], json!(true))),
                "case over_30d.console_accepts:",
            ),
            (
                "rejected gap has no outage",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "negative", "last_outage"],
                        three_key_outage("device", 2460000),
                    )
                }),
                "case negative.last_outage:",
            ),
            (
                "accepted gap has an outage",
                Box::new(|f| set(f, &["cases", "floor_2m", "last_outage"], Value::Null)),
                "case floor_2m.last_outage:",
            ),
            (
                "outage has exactly three keys",
                Box::new(|f| {
                    at(f, &["cases", "valid_41m", "last_outage"])
                        .as_object_mut()
                        .unwrap()
                        .insert("extra".to_owned(), json!(1));
                }),
                "case valid_41m.last_outage:",
            ),
            (
                "away_ms matches the gap",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "valid_41m", "last_outage", "away_ms"],
                        json!(1),
                    )
                }),
                "case valid_41m.last_outage.away_ms:",
            ),
            (
                "back_at_ms is epoch-ms, not ISO",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "valid_41m", "last_outage", "back_at_ms"],
                        json!(ISO),
                    )
                }),
                "case valid_41m.last_outage.back_at_ms:",
            ),
            (
                "source is an enum value",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "valid_41m", "last_outage", "source"],
                        json!("journal"),
                    )
                }),
                "case valid_41m.last_outage.source:",
            ),
            (
                "both sources: console wins",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "both_sources", "last_outage", "source"],
                        json!("device"),
                    )
                }),
                "case both_sources.last_outage.source:",
            ),
            (
                "both sources: shorter away_ms",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "both_sources", "last_outage", "away_ms"],
                        json!(2460000),
                    )
                }),
                "case both_sources.last_outage.away_ms:",
            ),
            (
                "web floor suppresses 2 m",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "floor_2m", "web_text"],
                        json!("back after 2 m"),
                    )
                }),
                "case floor_2m.web_text:",
            ),
            (
                "web_text type",
                Box::new(|f| set(f, &["cases", "valid_41m", "web_text"], json!(41))),
                "case valid_41m.web_text:",
            ),
            (
                "web_attribute type",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "valid_41m", "web_attribute"],
                        json!("journal"),
                    )
                }),
                "case valid_41m.web_attribute:",
            ),
            (
                "restart withholds duration",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "restart_inside_gap", "duration_shown"],
                        json!(true),
                    )
                }),
                "case restart_inside_gap.duration_shown:",
            ),
            (
                "restart still draws a sentence",
                Box::new(|f| set(f, &["cases", "restart_inside_gap", "web_text"], Value::Null)),
                "case restart_inside_gap.web_text:",
            ),
            (
                "restart begins inside the gap",
                Box::new(|f| {
                    set(
                        f,
                        &["cases", "restart_inside_gap", "console_restarted_at_ms"],
                        json!(1),
                    )
                }),
                "case restart_inside_gap.console_restarted_at_ms:",
            ),
            (
                "both-sources case must exist",
                Box::new(|f| del(f, &["cases", "both_sources"])),
                "cases.both_sources:",
            ),
            (
                "restart case must exist",
                Box::new(|f| del(f, &["cases", "restart_inside_gap"])),
                "cases.restart_inside_gap:",
            ),
        ];
        assert_eq!(mutations.len(), 38);
        for (name, mutate, expected) in &mutations {
            let mut fixture = canonical();
            mutate(&mut fixture);
            let out = joined(&fixture);
            assert!(
                out.contains(expected),
                "mutation \"{name}\" was not caught by {expected}\n{out}"
            );
        }
    }

    #[test]
    fn both_sources_shorter_away_is_the_r19_winning_gap_message() {
        let mut fixture = canonical();
        set(
            &mut fixture,
            &["cases", "both_sources", "last_outage", "away_ms"],
            json!(2460000),
        );
        let out = joined(&fixture);
        assert!(
            out.contains("case both_sources.last_outage.away_ms: expected 300000 ms (the winning gap), got 2460000"),
            "{out}"
        );
    }

    #[test]
    fn web_floor_suppression_is_the_r24_message() {
        let mut fixture = canonical();
        set(
            &mut fixture,
            &["cases", "floor_2m", "web_text"],
            json!("back after 2 m"),
        );
        let out = joined(&fixture);
        assert!(
            out.contains("case floor_2m.web_text: expected null below the 300000 ms web floor, got \"back after 2 m\""),
            "{out}"
        );
    }

    #[test]
    fn day_and_floor_both_wrong_yield_exactly_two_errors_day_first() {
        // minute_ms off by one makes both derived expectations wrong while the
        // fixture's own fields stay put: exactly the two derived errors fire.
        let mut fixture = canonical();
        set(&mut fixture, &["constants", "minute_ms"], json!(60001));
        let errors = validate_fixture(&fixture, None).0;
        assert_eq!(
            errors,
            vec![
                (
                    "constants.day_ms".to_owned(),
                    "expected 86401440 (1440 * minute_ms), got 86400000".to_owned()
                ),
                (
                    "constants.recovery_floor_ms".to_owned(),
                    "expected 300005 (5 * minute_ms), got 300000".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn parity_gate_all_three_wrong_yield_three_errors_in_sub_order() {
        let mut fixture = canonical();
        set(
            &mut fixture,
            &["parity_gate", "script_in_tree"],
            json!(false),
        );
        set(&mut fixture, &["parity_gate", "status"], json!("skipped"));
        set(
            &mut fixture,
            &["parity_gate", "script"],
            json!("scripts/nope.mjs"),
        );
        let errors = validate_fixture(&fixture, None).0;
        let paths: Vec<&str> = errors.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "parity_gate.script_in_tree",
                "parity_gate.status",
                "parity_gate.script"
            ]
        );
    }

    #[test]
    fn schema_and_case_errors_both_fire_schema_first() {
        let mut fixture = canonical();
        set(&mut fixture, &["schema"], json!("c6-contract-fixture/99"));
        set(
            &mut fixture,
            &["cases", "valid_41m", "last_outage", "source"],
            json!("journal"),
        );
        let errors = validate_fixture(&fixture, None).0;
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(errors[0].0, "schema");
        assert_eq!(errors[1].0, "case valid_41m.last_outage.source");
    }

    #[test]
    fn case_iteration_keeps_insertion_order_not_sorted() {
        let raw = r#"{
          "schema": "c6-contract-fixture/1",
          "wire": {
            "key": "channel_gap_ms",
            "last_outage_keys": ["away_ms", "back_at_ms", "source"],
            "source_values": ["console", "device"],
            "precedence": ["console pair", "device gap", "journal"]
          },
          "constants": {
            "minute_ms": 60000,
            "day_ms": 86400000,
            "recovery_floor_ms": 300000,
            "max_channel_gap_ms": 2592000000,
            "over_max_channel_gap_ms": 2592000001
          },
          "parity_gate": {"script_in_tree": true, "status": "active", "script": "scripts/check-c6-contract.mjs"},
          "return_instant": {"epoch_ms": 1794133200000, "iso": "2026-11-08T10:20:00.000Z", "web_title": "exactMoment(epoch_ms) title"},
          "cases": {
            "zeta": {"channel_gap_ms": 2460000, "console_accepts": true, "last_outage": {"away_ms": 2460000, "back_at_ms": 1794133200000, "source": "journal"}, "web_text": "back after 41m", "web_attribute": "console"},
            "alpha": {"channel_gap_ms": 2460000, "console_accepts": true, "last_outage": {"away_ms": 2460000, "back_at_ms": 1794133200000, "source": "journal"}, "web_text": "back after 41m", "web_attribute": "console"},
            "both_sources": {"channel_gap_ms": 2460000, "console_accepts": true, "console_gap_ms": 300000, "last_outage": {"away_ms": 300000, "back_at_ms": 1794133200000, "source": "console"}, "web_text": "back after 5m", "web_attribute": "console"},
            "restart_inside_gap": {"channel_gap_ms": 2460000, "console_accepts": true, "last_outage": {"away_ms": 2460000, "back_at_ms": 1794133200000, "source": "device"}, "web_text": "The console restarted while away.", "web_attribute": "device", "console_restarted_at_ms": 1794132600000, "duration_shown": false},
            "exactly_30d": {"channel_gap_ms": 2592000000, "console_accepts": true, "last_outage": {"away_ms": 2592000000, "back_at_ms": 1794133200000, "source": "device"}, "web_text": "back after 720h", "web_attribute": "device"},
            "over_30d": {"channel_gap_ms": 2592000001, "console_accepts": false, "last_outage": null, "web_text": null, "web_attribute": null}
          }
        }"#;
        let fixture: Value = serde_json::from_str(raw).unwrap();
        let order = case_order(raw).unwrap();
        let errors = validate_fixture(&fixture, Some(&order)).0;
        assert_eq!(
            errors,
            vec![
                (
                    "case zeta.last_outage.source".to_owned(),
                    "expected one of console | device, got \"journal\"".to_owned()
                ),
                (
                    "case alpha.last_outage.source".to_owned(),
                    "expected one of console | device, got \"journal\"".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn lexical_normalize_drops_dot_and_pops_parent() {
        let joined_path = PathBuf::from("/repo/device/xtask")
            .join("../..")
            .join(DEFAULT_REL);
        let normalized = lexical_normalize(&joined_path);
        assert_eq!(
            normalized,
            PathBuf::from("/repo/.superpowers/sdd/round36-release/c6-contract-fixture.json")
        );
    }
}
