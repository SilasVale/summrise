//! Python value semantics reproduced by the finalize validators:
//! truthiness, equality (the numeric classes of the pack, including
//! `True == 1`), `str()`/`repr()` formatting, and the JSON accessors the
//! validators share. Extracted verbatim from `finalize_validate.rs` as a
//! split cut; the parent module header keeps the pack/deviation register.

use serde_json::Value;

use super::FinalizeValidateError;

pub(super) fn null_value() -> Value {
    Value::Null
}

pub(super) fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

/// `c[key]` in Python: a missing key is a `KeyError` -> generic.
pub(super) fn require_key<'a>(
    value: &'a Value,
    key: &str,
) -> Result<&'a Value, FinalizeValidateError> {
    get(value, key).ok_or(FinalizeValidateError::Generic)
}

pub(super) fn require_object(value: &Value) -> Result<(), FinalizeValidateError> {
    if value.is_object() {
        Ok(())
    } else {
        Err(FinalizeValidateError::Generic)
    }
}

/// Python truthiness for JSON-shaped values.
pub(super) fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int != 0
            } else if let Some(uint) = number.as_u64() {
                uint != 0
            } else if let Some(float) = number.as_f64() {
                float != 0.0
            } else {
                false
            }
        }
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// `type(x) is int` — JSON integers only; booleans and floats are refused.
pub(super) fn strict_int(value: Option<&Value>) -> Option<i128> {
    let number = value?.as_number()?;
    if let Some(int) = number.as_i64() {
        Some(i128::from(int))
    } else {
        number.as_u64().map(i128::from)
    }
}

/// Python `==` over JSON values: numbers compare across bool/int/float
/// (`True == 1`, `1.0 == 1`), containers compare elementwise.
pub(super) fn py_eq(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Bool(a), Value::Number(_)) | (Value::Number(_), Value::Bool(a)) => {
            let expected = if *a { 1 } else { 0 };
            match right_or_left_number(left, right) {
                Some(number) => number_as_i128_or_f64_eq(number, expected),
                None => false,
            }
        }
        (Value::Number(a), Value::Number(b)) => numbers_equal(a, b),
        (Value::String(a), Value::String(b)) => a == b,
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| py_eq(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| py_eq(value, other)))
        }
        _ => false,
    }
}

fn right_or_left_number<'a>(left: &'a Value, right: &'a Value) -> Option<&'a serde_json::Number> {
    if let Some(number) = left.as_number() {
        Some(number)
    } else {
        right.as_number()
    }
}

fn number_as_i128_or_f64_eq(number: &serde_json::Number, expected: i64) -> bool {
    if let Some(int) = number.as_i64() {
        int == expected
    } else if let Some(uint) = number.as_u64() {
        expected >= 0 && uint == expected as u64
    } else if let Some(float) = number.as_f64() {
        float == expected as f64
    } else {
        false
    }
}

fn numbers_equal(a: &serde_json::Number, b: &serde_json::Number) -> bool {
    let a_int = a
        .as_i64()
        .map(i128::from)
        .or_else(|| a.as_u64().map(i128::from));
    let b_int = b
        .as_i64()
        .map(i128::from)
        .or_else(|| b.as_u64().map(i128::from));
    if let (Some(x), Some(y)) = (a_int, b_int) {
        return x == y;
    }
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// Python `str(value)` for the scalar shapes a validator can interpolate
/// into a message. Containers fall back to a Python-repr approximation,
/// which is only reachable for pathological SHA fields.
pub(super) fn py_str(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int.to_string()
            } else if let Some(uint) = number.as_u64() {
                uint.to_string()
            } else if let Some(float) = number.as_f64() {
                py_float_str(float)
            } else {
                number.to_string()
            }
        }
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => py_repr(value),
    }
}

fn py_float_str(float: f64) -> String {
    if float == float.trunc() && float.abs() < 1e16 {
        format!("{float:.1}")
    } else {
        // Python switches to exponent form at 1e16; `{}` in Rust prints
        // decimal form for large floats. Hexponent approximation is only
        // reachable through non-string SHA fields.
        format!("{float}")
    }
}

fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Value::String(text) => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'")),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, value)| {
                    format!(
                        "{}: {}",
                        py_repr(&Value::String(key.clone())),
                        py_repr(value)
                    )
                })
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
        Value::Number(_) => py_str(value),
    }
}

pub(super) fn py_or3<'a>(
    first: Option<&'a Value>,
    second: Option<&'a Value>,
    third: Option<&'a Value>,
) -> Value {
    // Python `a or b or c` yields `c` (even when falsy) when all are falsy.
    if let Some(value) = first {
        if py_truthy(value) {
            return value.clone();
        }
    }
    if let Some(value) = second {
        if py_truthy(value) {
            return value.clone();
        }
    }
    third.cloned().unwrap_or_else(null_value)
}
