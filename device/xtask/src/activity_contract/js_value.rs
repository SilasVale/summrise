//! The generic JS-semantics helpers every check shares: JSON value
//! accessors, JS number/truthiness/equality semantics, the `String(...)`
//! interpolation, property paths and array items. Extracted verbatim from
//! `activity_contract.rs` as the final split cut; the parent header keeps
//! the deviation register (D-S5-4 is the float-text divergence noted by
//! `json_stringify`/`js_interp`).

use serde_json::Value;

pub(super) const NULL_VALUE: Value = Value::Null;

pub(super) fn is_object(value: &Value) -> bool {
    matches!(value, Value::Object(_))
}

pub(super) fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    match value {
        Value::Object(map) => map.get(key).unwrap_or(&NULL_VALUE),
        _ => &NULL_VALUE,
    }
}

pub(super) fn present<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    match value {
        Value::Object(map) => map.get(key),
        _ => None,
    }
}

pub(super) fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
}

pub(super) fn is_js_integer(value: &Value) -> bool {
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

pub(super) fn as_integer_i128(value: &Value) -> Option<i128> {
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

pub(super) fn numbers_equal(a: &Value, b: &Value) -> bool {
    match (as_integer_i128(a), as_integer_i128(b)) {
        (Some(x), Some(y)) => x == y,
        _ => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

pub(super) fn deep_equal(a: &Value, b: &Value) -> bool {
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

pub(super) fn js_strict_eq(a: &Value, b: &Value) -> bool {
    if a.is_number() && b.is_number() {
        return numbers_equal(a, b);
    }
    if a.is_number() != b.is_number() {
        return false;
    }
    a == b
}

pub(super) fn js_truthy(value: &Value) -> bool {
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

pub(super) fn json_stringify(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".to_string())
}

/// JS template-literal interpolation `${value}` for the scalars this
/// checker interpolates (integers render as-is via C-S5-4).
pub(super) fn js_interp(value: &Value) -> String {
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

pub(super) fn property_path(path: &str, key: &str) -> String {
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

pub(super) fn array_items(value: &Value) -> Vec<&Value> {
    match value {
        Value::Array(items) => items.iter().collect(),
        _ => Vec::new(),
    }
}
