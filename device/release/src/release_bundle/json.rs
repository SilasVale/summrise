//! JSON value and file helpers: `release_bundle/json.rs`.
//!
//! Split from `release_bundle.rs`: the bodies are unchanged and the parent re-exports
//! `write_new` plus the helpers the layout, verify, stage and authority code reads.

use super::*;

pub(super) fn sums_text(out: &Path, files: &BTreeSet<String>) -> Result<String> {
    let mut text = String::new();
    for name in files {
        let rec = record(&out.join(name))?;
        text.push_str(&format!("{}  {name}\n", rec.sha256));
    }
    Ok(text)
}

fn sort_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .iter()
                .map(|(k, v)| (k.clone(), sort_value(v)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(sort_value).collect()),
        other => other.clone(),
    }
}

/// Python `json.dumps(value, sort_keys=True, indent=2)` (without the trailing newline).
pub(super) fn sorted_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(&sort_value(value)).unwrap_or_default()
}

/// Python `open(path, 'x')`: create-new-or-fail text write.
pub fn write_new(path: &Path, text: &str) -> Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

pub(super) fn read_json(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path)?;
    serde_json::from_str(&text).map_err(|e| ReleaseBundleError(e.to_string()))
}

pub(super) fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|map| map.get(key))
}

pub(super) fn json_python_str(value: &Value) -> String {
    // The `str(...)` spellings the authority comparison can distinguish.
    match value {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

pub(super) fn field(value: &Value, key: &str) -> Value {
    get(value, key).cloned().unwrap_or(Value::Null)
}
