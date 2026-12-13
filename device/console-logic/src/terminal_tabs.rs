//! Terminal tab decisions — the pure decisions of `terminalTabs.ts`, split out of `lib.rs`.
//!
//! What a tab says, what the rename field means and which tabs a rename lands on are decided
//! here; the label's age spelling is the format family's, handed over by the seam.

use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use super::{is_js_whitespace, to_json_string};

// ── Terminal tab decisions (the pure decisions of terminalTabs.ts) ───────────────────────────
//
// What a tab says, what the rename field means and which tabs a rename lands on are decided
// here. The label's age spelling is the format family's (wasm `compact_age`), computed by
// the seam from the page clock and handed over — this code decides only which branch speaks.
// The rename decision returns per-tab match flags only: the seam applies them to its own
// tab objects, so untouched tabs keep their identity and a missing key still copies the list.

/// What a tab says: the operator's name when there is one, otherwise the kind and the
/// session's age as the seam spelled it, otherwise only the kind — a missing start is not a
/// licence to invent an age.
#[wasm_bindgen]
pub fn terminal_tab_label_json(tab_json: &str, age_spelling: Option<String>) -> String {
    let tab: Value = serde_json::from_str(tab_json).unwrap_or(Value::Null);
    if let Some(Value::String(title)) = tab.get("title") {
        return title.clone();
    }
    let kind = tab.get("kind").and_then(Value::as_str).unwrap_or("");
    match age_spelling {
        Some(age) => format!("{kind} · {age}"),
        None => kind.to_string(),
    }
}

/// JS whitespace for the rename field: the crate's `\s` set plus U+FEFF, which JS `\s` and
/// `trim` also count (the crate helper predates that edge and leaves it to this local check).
fn terminal_is_space(char: char) -> bool {
    is_js_whitespace(char) || char == '\u{feff}'
}

/// What the rename field means: trimmed, runs collapsed to one space, empty means no custom
/// title, at most 60 code points (never a sliced surrogate pair).
#[wasm_bindgen]
pub fn terminal_title_from_input_json(value: &str) -> Option<String> {
    let mut collapsed = String::new();
    let mut pending_space = false;
    let mut seen_any = false;
    for char in value.chars() {
        if terminal_is_space(char) {
            if seen_any {
                pending_space = true;
            }
        } else {
            if pending_space {
                collapsed.push(' ');
                pending_space = false;
            }
            collapsed.push(char);
            seen_any = true;
        }
    }
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed.chars().take(60).collect())
    }
}

/// Which tabs a rename lands on: per-tab match flags for the key, applied by the seam to its
/// own tab objects so untouched tabs keep their identity.
#[wasm_bindgen]
pub fn terminal_rename_decision_json(tabs_json: &str, key: &str) -> String {
    let tabs: Vec<Value> = match serde_json::from_str::<Value>(tabs_json) {
        Ok(Value::Array(values)) => values,
        _ => Vec::new(),
    };
    let flags: Vec<Value> = tabs
        .iter()
        .map(|tab| json!(tab.get("key").and_then(Value::as_str) == Some(key)))
        .collect();
    to_json_string(&Value::Array(flags))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_tab_label_prefers_the_name_then_kind_and_age() {
        // The operator's name wins exactly, empty string included.
        assert_eq!(
            terminal_tab_label_json(
                r#"{"title":"prod db","kind":"pty"}"#,
                Some("1d".to_string())
            ),
            "prod db"
        );
        assert_eq!(
            terminal_tab_label_json(r#"{"title":"","kind":"pty"}"#, Some("1d".to_string())),
            ""
        );
        // No name: kind and the seam-spelled age; no start spelled: kind only.
        assert_eq!(
            terminal_tab_label_json(r#"{"title":null,"kind":"pty"}"#, Some("12m".to_string())),
            "pty · 12m"
        );
        assert_eq!(
            terminal_tab_label_json(r#"{"title":null,"kind":"pty"}"#, None),
            "pty"
        );
    }

    #[test]
    fn terminal_title_from_input_trims_collapses_and_caps() {
        assert_eq!(
            terminal_title_from_input_json("  prod   db  "),
            Some("prod db".to_string())
        );
        assert_eq!(terminal_title_from_input_json("   "), None);
        assert_eq!(terminal_title_from_input_json(""), None);
        // Tabs, newlines and Unicode spaces collapse; U+FEFF is JS whitespace too.
        assert_eq!(
            terminal_title_from_input_json("\t a\u{00a0}\u{3000}b\nc\u{feff}d "),
            Some("a b c d".to_string())
        );
        // U+0085 is not JS whitespace and survives inside a word.
        assert_eq!(
            terminal_title_from_input_json("a\u{0085}b"),
            Some("a\u{0085}b".to_string())
        );
        // The cap counts code points, never cutting an emoji in half.
        assert_eq!(
            terminal_title_from_input_json(&"x".repeat(70)),
            Some("x".repeat(60))
        );
        assert_eq!(
            terminal_title_from_input_json(&"😀".repeat(70)),
            Some("😀".repeat(60))
        );
        assert_eq!(
            terminal_title_from_input_json(&format!("{} tail", "y".repeat(59))),
            Some(format!("{} ", "y".repeat(59)))
        );
    }

    #[test]
    fn terminal_rename_decision_flags_only_the_named_tabs() {
        let tabs = r#"[{"key":"a"},{"key":"b"},{"key":"a"}]"#;
        assert_eq!(
            terminal_rename_decision_json(tabs, "a"),
            "[true,false,true]"
        );
        assert_eq!(
            terminal_rename_decision_json(tabs, "b"),
            "[false,true,false]"
        );
        assert_eq!(
            terminal_rename_decision_json(tabs, "missing"),
            "[false,false,false]"
        );
        assert_eq!(terminal_rename_decision_json("[]", "a"), "[]");
        assert_eq!(terminal_rename_decision_json("null", "a"), "[]");
    }
}
