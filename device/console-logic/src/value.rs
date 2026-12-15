//! Shared pure helpers for the whole console-logic crate: the JS-semantics
//! groundwork (number spelling, truthiness, trimming, JSON field access and
//! stringifying) that the family modules in `lib.rs` all build on.
//!
//! This module is the S0 foundation of the console-logic split (design:
//! `/mnt/build/lanes24/console-logic-split-design.md` section 3-4): every
//! function here was moved verbatim from `lib.rs`, where it used to sit inside
//! whichever family segment first needed it and was then borrowed across
//! families. It depends only on `serde_json`, and the root re-exports these
//! names `pub(crate)` so existing `crate::`/`super::` imports keep working
//! unchanged during the split.

use serde_json::{Number, Value};

/// JS `String(value)` for a number (radix 10): shortest digits, decimal notation for
/// `1e-6 <= |value| < 1e21`, exponential (`1e+21`, `1.5e-7`) outside it, `NaN`/`Infinity`
/// words, and `-0` spelled `0`.
pub(crate) fn js_number_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_string();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string();
    }
    if value == 0.0 {
        return "0".to_string();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    let magnitude = value.abs();
    if magnitude >= 1e21 || magnitude < 1e-6 {
        // Rust's LowerExp gives the same shortest mantissa digits JS uses; only the
        // exponent's sign and padding differ (`1e21` here, `1e+21` in JS).
        let exponential = format!("{magnitude:e}");
        let (mantissa, exponent) = exponential
            .split_once('e')
            .expect("LowerExp has an exponent");
        let exponent: i32 = exponent.parse().expect("LowerExp exponent is an integer");
        let exponent_sign = if exponent >= 0 { "+" } else { "-" };
        return format!("{sign}{mantissa}e{exponent_sign}{}", exponent.abs());
    }
    format!("{value}")
}

pub(crate) fn is_js_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `String(count).replace(/\B(?=(\d{3})+(?!\d))/g, ",")` simulated directly: a comma lands
/// before position `i` when the position is not a word boundary and the digit run starting
/// there is a positive multiple of three ending at a non-digit (or the string's end) — the
/// only length for which the lookahead's `(\d{3})+(?!\d)` can match.
pub(crate) fn grouped_value(count: f64) -> String {
    let text = js_number_string(count);
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + text.len() / 3);
    for (index, c) in chars.iter().enumerate() {
        if index > 0 && is_js_word_char(chars[index - 1]) == is_js_word_char(*c) {
            let mut run = 0;
            while index + run < chars.len() && chars[index + run].is_ascii_digit() {
                run += 1;
            }
            if run >= 3 && run % 3 == 0 {
                out.push(',');
            }
        }
        out.push(*c);
    }
    out
}

/// A field of a JSON object, or `null` when the value is not an object or the field is absent.
///
/// JS reads a missing field and a field of a non-object as `undefined`, which every check in the
/// old code treated like a non-number; `null` is that same absence here.
pub(crate) fn json_field<'a>(object: &'a Value, key: &str) -> &'a Value {
    object.get(key).unwrap_or(&Value::Null)
}

/// A string field of a JSON line: `None` where the field is absent, null or not a string.
pub(crate) fn line_field<'a>(line: &'a Value, key: &str) -> Option<&'a str> {
    line.get(key).and_then(Value::as_str)
}

/// Whether a JSON value is truthy the way JavaScript's `if` reads it.
pub(crate) fn js_truthy_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number
            .as_f64()
            .is_some_and(|number| number != 0.0 && !number.is_nan()),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// A JSON value as JS spells it in a template literal (`${value}`): `undefined` for an absent
/// field, `null` for a null one, and a number in JS's own number spelling.
pub(crate) fn js_template_text(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::Null) => "null".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "true".to_string(),
        Some(Value::Bool(false)) => "false".to_string(),
        Some(Value::Number(number)) => js_number_string(number.as_f64().unwrap_or(f64::NAN)),
        Some(other) => other.to_string(),
    }
}

/// A JSON array of lines; text that is not one is no lines (the page has nothing to merge).
pub(crate) fn parse_line_array(text: &str) -> Vec<Value> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(lines)) => lines,
        _ => Vec::new(),
    }
}

pub(crate) fn to_json_string(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

/// Whether `c` is in JS `String.prototype.trim`'s set (WhiteSpace + line terminators + FEFF).
/// Rust's `trim` follows Unicode's White_Space property, which lacks U+FEFF; the JS set is the
/// one the old validator used, so it is spelled out here.
pub(crate) fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// The JSON `number` for an `f64`, or `null` for a non-finite one (unreachable from JSON text).
pub(crate) fn num_value(value: f64) -> Value {
    Number::from_f64(value).map_or(Value::Null, Value::Number)
}

/// Parse JSON text the shell stringified; a failure answers `null` (fail-soft, never a panic).
pub(crate) fn parse_json_or_null(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or(Value::Null)
}

/// A field only when it is a string (JS `typeof value === "string"`).
pub(crate) fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    match value.get(key) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

/// A field only when it is a number (JS `typeof value === "number"`), as `f64`.
pub(crate) fn num_field(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

/// JS `typeof value === "object" && value !== null && !Array.isArray(value)` on a JSON value.
pub(crate) fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// JS truthiness of a JSON value: `false`, `0`, `""`, `null` and absent are falsy.
pub(crate) fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}
