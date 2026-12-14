//! The JS-semantics helpers the rules are written against.
//!
//! The mjs script's rules lean on JavaScript's own coercions and renderings
//! (`?.` with has-own, truthiness, `JSON.stringify`, Number-to-string,
//! `Date.toISOString`, `Array.prototype.join`), so the port reproduces them
//! here one function at a time rather than re-deriving each at a call site.
//! The rules live in the sibling `rules` module; the test module in the parent
//! pins these helpers directly.

use super::*;

/// JS `v?.key` with has-own semantics: missing stays `None` (renders
/// `undefined`), an explicit JSON null stays `Some(Null)` (renders `null`).
pub(super) fn get<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a Value> {
    v.and_then(Value::as_object).and_then(|map| map.get(key))
}

pub(super) fn has_own(v: Option<&Value>, key: &str) -> bool {
    get(v, key).is_some()
}

pub(super) fn is_integer(v: Option<&Value>) -> bool {
    v.and_then(Value::as_f64)
        .is_some_and(|n| n.is_finite() && n.fract() == 0.0)
}

pub(super) fn is_u64(v: Option<&Value>) -> bool {
    is_integer(v)
        && v.and_then(Value::as_f64)
            .is_some_and(|n| (0.0..=MAX_SAFE_INTEGER_F).contains(&n))
}

pub(super) fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

pub(super) fn num_or_nan(v: Option<&Value>) -> f64 {
    num(v).unwrap_or(f64::NAN)
}

pub(super) fn is_str(v: Option<&Value>, want: &str) -> bool {
    matches!(v, Some(Value::String(s)) if s == want)
}

pub(super) fn same_set(v: Option<&Value>, expected: &[&str]) -> bool {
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
pub(super) fn show(v: Option<&Value>) -> String {
    match v {
        None => "undefined".to_owned(),
        Some(value) => render_value(value),
    }
}

pub(super) fn render_value(v: &Value) -> String {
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
pub(super) fn format_js_number(f: f64) -> String {
    if !f.is_finite() {
        return "null".to_owned();
    }
    if f.fract() == 0.0 && f.abs() <= MAX_SAFE_INTEGER_F {
        return format!("{}", f as i64);
    }
    serde_json::to_string(&f).unwrap_or_else(|_| "null".to_owned())
}

/// JS template interpolation `${v}` (raw, not JSON-quoted).
pub(super) fn raw(v: Option<&Value>) -> String {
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
pub(super) fn join_elem(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => format_js_number(n.as_f64().unwrap_or(f64::NAN)),
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(join_elem).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

pub(super) fn join_values(v: Option<&Value>, sep: &str) -> String {
    match v {
        Some(Value::Array(items)) => items.iter().map(join_elem).collect::<Vec<_>>().join(sep),
        _ => String::new(),
    }
}

pub(super) fn js_truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

pub(super) fn js_strict_eq(a: &Value, b: &Value) -> bool {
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

pub(super) fn same_value(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => js_strict_eq(x, y),
        _ => false,
    }
}

pub(super) fn array_contains(v: Option<&Value>, needle: Option<&Value>) -> bool {
    let Some(Value::Array(items)) = v else {
        return false;
    };
    match needle {
        Some(n) => items.iter().any(|item| js_strict_eq(item, n)),
        None => false,
    }
}

pub(super) fn case_entries<'b>(ctx: &Ctx<'b>) -> Vec<(&'b String, &'b Value)> {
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
pub(super) fn lexical_normalize(path: &Path) -> PathBuf {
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
pub(super) fn iso_from_epoch_ms(ms: i64) -> Option<String> {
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
pub(super) fn civil_from_days(days: i64) -> (i64, i64, i64) {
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
