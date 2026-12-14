//! Publish-time redaction: what a viewer without `ops:view` may still see.
//!
//! The rule is applied at publish, before a row reaches any viewer, so a redacted row and its
//! `redacted[]` list are the only shape the rest of the surface ever handles.

use serde_json::{json, Value};

const SENSITIVE_KEYS: &[&str] = &[
    "token",
    "secret",
    "password",
    "authorization",
    "cookie",
    "set_cookie",
    "api_key",
    "apikey",
    "args",
    "arguments",
    "command",
    "body",
];

fn looks_secret(value: &str) -> bool {
    let prefixes = [
        "srm_",
        "sk-",
        "ghp_",
        "xoxb-",
        "akia",
        "-----BEGIN",
        "Bearer ",
    ];
    prefixes.iter().any(|prefix| value.contains(prefix))
}

fn redact_into(value: &mut Value, path: &str, touched: &mut Vec<String>) {
    let Value::Object(map) = value else {
        return;
    };
    let keys: Vec<String> = map.keys().cloned().collect();
    for key in keys {
        let child_path = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        let Some(child) = map.get_mut(&key) else {
            continue;
        };
        match child {
            Value::Object(_) => redact_into(child, &child_path, touched),
            Value::Array(items) => {
                for (index, item) in items.iter_mut().enumerate() {
                    if item.is_object() {
                        redact_into(item, &format!("{child_path}[{index}]"), touched);
                    }
                }
            }
            Value::String(text) if SENSITIVE_KEYS.contains(&key.as_str()) || looks_secret(text) => {
                *text = "***".to_owned();
                touched.push(child_path);
            }
            _ => {}
        }
    }
}

/// Redact at publish, before a row reaches any viewer. The `redacted[]` list names touched fields;
/// a redacted viewer always carries it, even when the row had no secret, so the mode is visible.
pub(crate) fn redact_row(row: &Value, redacted: bool) -> Value {
    if !redacted {
        return row.clone();
    }
    let mut out = row.clone();
    let mut touched = Vec::new();
    redact_into(&mut out, "", &mut touched);
    if let Value::Object(map) = &mut out {
        map.insert("redacted".to_owned(), json!(touched));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_default_masks_secrets_and_names_fields() {
        let row = json!({
            "kind": "agent.step",
            "args": {"token": "srm_secret", "goal": "ship"},
            "detail": "Bearer sk-abcdef"
        });
        let red = redact_row(&row, true);
        assert_eq!(red["args"]["token"], "***");
        assert_eq!(red["detail"], "***");
        assert_eq!(red["args"]["goal"], "ship");
        assert!(red["redacted"].as_array().is_some_and(|a| !a.is_empty()));
        assert_eq!(redact_row(&row, false)["args"]["token"], "srm_secret");
    }
}
