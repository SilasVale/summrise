//! Token fact decisions — the pure decisions of `tokenFact.ts`, split out of `lib.rs`.
//!
//! What to call one token in a cell, a filter or a record: the operator's name when the page
//! knows it, the seam's short id otherwise; a line with no token names its audience instead.

use serde_json::Value;
use wasm_bindgen::prelude::*;

// ── Token fact decisions (the pure decisions of tokenFact.ts) ───────────────────────────────
//
// What to call one token in a cell, a filter or a record: the operator's name from the table
// when the page knows it, the format family's short id (spelled by the seam and handed over)
// otherwise. A line's Token fact names its audience from `caller` when it carries no token,
// and says an em dash rather than guessing when it does not.

/// One token's display name: the table's non-empty name, else the seam's short spelling.
fn token_label_value(id: &str, names: &Value, short_id: &str) -> String {
    match names.get(id).and_then(Value::as_str) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => short_id.to_string(),
    }
}

/// What to call one token in a cell, a filter or a record.
#[wasm_bindgen]
pub fn token_label_json(id: &str, names_json: &str, short_id: &str) -> String {
    let names: Value = serde_json::from_str(names_json).unwrap_or(Value::Null);
    token_label_value(id, &names, short_id)
}

/// The record's Token fact: its named token, else the audience `caller` names, else a dash.
#[wasm_bindgen]
pub fn token_fact_json(line_json: &str, names_json: &str, short_id: &str) -> String {
    let line: Value = serde_json::from_str(line_json).unwrap_or(Value::Null);
    let names: Value = serde_json::from_str(names_json).unwrap_or(Value::Null);
    if let Some(token_id) = line
        .get("token_id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        return token_label_value(token_id, &names, short_id);
    }
    match line.get("caller").and_then(Value::as_str) {
        Some("console") => "operator session".to_string(),
        Some("client") => "signed grant".to_string(),
        _ => "—".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_label_and_fact_name_the_token_or_its_audience() {
        let names = r#"{"tok-1":"operator laptop","tok-empty":"","tok-null":null}"#;
        // A known non-empty name wins; empty, null and absent fall back to the short form.
        assert_eq!(
            token_label_json("tok-1", names, "tok-1short"),
            "operator laptop"
        );
        assert_eq!(
            token_label_json("tok-empty", names, "tok-emptyshort"),
            "tok-emptyshort"
        );
        assert_eq!(
            token_label_json("tok-null", names, "tok-nullshort"),
            "tok-nullshort"
        );
        assert_eq!(
            token_label_json("revoked", names, "revokedshort"),
            "revokedshort"
        );
        assert_eq!(
            token_label_json("tok-1", "null", "tok-1short"),
            "tok-1short"
        );
        // A token-bearing line names its token either way.
        assert_eq!(
            token_fact_json(
                r#"{"token_id":"tok-1","caller":"client"}"#,
                names,
                "tok-1short"
            ),
            "operator laptop"
        );
        assert_eq!(
            token_fact_json(
                r#"{"token_id":"revoked","caller":"console"}"#,
                names,
                "revokedshort"
            ),
            "revokedshort"
        );
        // No token: the audience the caller field keeps apart, or a dash rather than a guess.
        assert_eq!(
            token_fact_json(r#"{"token_id":null,"caller":"console"}"#, names, ""),
            "operator session"
        );
        assert_eq!(
            token_fact_json(r#"{"token_id":"","caller":"client"}"#, names, ""),
            "signed grant"
        );
        assert_eq!(token_fact_json(r#"{"caller":"operator"}"#, names, ""), "—");
        assert_eq!(token_fact_json(r#"{}"#, names, ""), "—");
        assert_eq!(token_fact_json("null", names, ""), "—");
    }
}
