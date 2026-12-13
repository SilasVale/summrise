//! The contract's shape and literal validation, split out of `run_limits.rs`.
//!
//! [`validate_contract`] is the fixture's shape gate: exact keys at every level and one literal
//! rule per sentence ([`validate_literal`]). Resolution and byte parity stay in the parent.

use serde_json::Value;

use super::fail;
use super::types::{AXES, FORBIDDEN_SHAPES, FORBIDDEN_WORDS, STABLE_KEYS, VARIANT_KEYS};

/// JSON.stringify for these plain-ASCII needles: serde_json's string form.
fn json_string(value: &str) -> String {
    serde_json::to_string(value).expect("a &str always serializes")
}

/// ECMAScript WhiteSpace + LineTerminator set (what `String.prototype.trim`
/// removes), which includes U+FEFF that Rust's `char::is_whitespace` keeps.
fn is_js_whitespace(c: char) -> bool {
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

/// The mjs's `/not undone/gi` replacement: excise every ASCII
/// case-insensitive occurrence, splicing in `<allowed-denial>`.
fn remove_not_undone(text: &str) -> String {
    const NEEDLE: &[u8] = b"not undone";
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    let mut index = 0;
    while index + NEEDLE.len() <= bytes.len() {
        if bytes[index..index + NEEDLE.len()].eq_ignore_ascii_case(NEEDLE) {
            out.push_str(&text[last..index]);
            out.push_str("<allowed-denial>");
            index += NEEDLE.len();
            last = index;
        } else {
            index += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

pub(super) fn validate_literal(value: &Value, surface: &str) -> Result<(), String> {
    let Some(text) = value.as_str() else {
        return Err(fail(surface, "must be a string literal"));
    };
    if text.is_empty() || text.trim_matches(is_js_whitespace).is_empty() {
        return Err(fail(surface, "must be a non-empty one-line literal"));
    }
    if text
        .chars()
        .any(|c| matches!(c, '\r' | '\n' | '\u{2028}' | '\u{2029}'))
    {
        return Err(fail(surface, "must be a non-empty one-line literal"));
    }
    if text.contains("{}") || text.contains("%s") || text.contains('`') {
        return Err(fail(
            surface,
            "must be a fixed literal with no {} / %s / backtick interpolation",
        ));
    }
    for shape in FORBIDDEN_SHAPES {
        if text.contains(shape) {
            return Err(fail(
                surface,
                &format!("contains forbidden shape {}", json_string(shape)),
            ));
        }
    }
    // The only permitted "undone" is the explicit denial "not undone".
    let lowered = remove_not_undone(text).to_lowercase();
    for word in FORBIDDEN_WORDS {
        if lowered.contains(word) {
            return Err(fail(
                surface,
                &format!("contains forbidden success word {}", json_string(word)),
            ));
        }
    }
    Ok(())
}

/// JS `Array.prototype.sort()` on strings compares UTF-16 code units.
fn js_sort(mut keys: Vec<String>) -> Vec<String> {
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    keys
}

pub(super) fn assert_exact_keys(
    value: &Value,
    expected: &[&str],
    surface: &str,
) -> Result<(), String> {
    let Some(map) = value.as_object() else {
        return Err(fail(surface, "must be an object"));
    };
    let actual = js_sort(map.keys().cloned().collect());
    let wanted = js_sort(expected.iter().map(|key| (*key).to_owned()).collect());
    if actual != wanted {
        let joined = actual.join(", ");
        let found = if joined.is_empty() { "none" } else { &joined };
        return Err(format!(
            "{surface}: keys must be exactly {} (found {found})",
            wanted.join(", ")
        ));
    }
    Ok(())
}

pub(super) fn validate_contract(contract: &Value, surface: &str) -> Result<(), String> {
    if !contract.is_object() {
        return Err(fail(surface, "fixture must be a JSON object"));
    }
    assert_exact_keys(
        contract,
        &["schema", "stable", "variants", "source"],
        surface,
    )?;
    if contract["schema"].as_f64() != Some(1.0) {
        return Err(fail(&format!("{surface}.schema"), "must be exactly 1"));
    }
    let stable_surface = format!("{surface}.stable");
    let variants_surface = format!("{surface}.variants");
    assert_exact_keys(&contract["stable"], &STABLE_KEYS, &stable_surface)?;
    assert_exact_keys(&contract["variants"], &AXES, &variants_surface)?;
    for (index, axis) in AXES.iter().enumerate() {
        assert_exact_keys(
            &contract["variants"][*axis],
            &VARIANT_KEYS[index],
            &format!("{variants_surface}.{axis}"),
        )?;
    }
    for key in STABLE_KEYS {
        validate_literal(&contract["stable"][key], &format!("{stable_surface}.{key}"))?;
    }
    for (index, axis) in AXES.iter().enumerate() {
        for key in VARIANT_KEYS[index] {
            validate_literal(
                &contract["variants"][axis][key],
                &format!("{variants_surface}.{axis}.{key}"),
            )?;
        }
    }
    // Provenance is never rendered, but still must be a clean one-line literal.
    validate_literal(&contract["source"], &format!("{surface}.source"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::run_limits::load_contract;
    use crate::run_limits::types::CONTRACT_REL;

    struct TempRoot(PathBuf);

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp_root(tag: &str) -> TempRoot {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "summrise-xtask-rl-unit-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        TempRoot(root)
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn contract() -> Value {
        serde_json::json!({
            "schema": 1,
            "stable": {
                "accepted": "Alpha accepted sentence held in memory.",
                "unknown": "Bravo unknown sentence without a verdict.",
                "replayed": "Charlie replayed sentence names the first attempt.",
                "finalRecord": "Delta final record sentence points at the row."
            },
            "variants": {
                "dedupe": {
                    "bootScoped64": "Echo boot scoped dedupe sentence.",
                    "durable512": "Foxtrot durable dedupe sentence."
                },
                "exit": {
                    "detached": "Golf detached exit sentence overruns.",
                    "supervisor": "Hotel supervisor exit sentence drains. These writes are not undone."
                },
                "worker": {
                    "threadFallback": "India thread fallback worker sentence blocks.",
                    "typedRefusal": "Juliett typed refusal worker sentence stops."
                }
            },
            "source": "provenance sentence for tests only"
        })
    }

    #[test]
    fn not_undone_denial_is_relaxed_case_insensitively() {
        for literal in [
            "These writes are not undone.",
            "These writes are NOT UNDONE.",
            "These writes are Not Undone.",
        ] {
            assert!(
                validate_literal(&serde_json::json!(literal), "x").is_ok(),
                "{literal}"
            );
        }
        assert_eq!(
            validate_literal(&serde_json::json!("These writes are undone."), "x").unwrap_err(),
            "x: contains forbidden success word \"undone\""
        );
    }

    #[test]
    fn forbidden_shape_is_checked_before_success_words() {
        assert_eq!(
            validate_literal(&serde_json::json!("at /tmp/x it succeeded"), "x").unwrap_err(),
            "x: contains forbidden shape \"/tmp/\""
        );
    }

    #[test]
    fn interpolation_is_checked_before_forbidden_shapes() {
        // A backtick is also a forbidden shape, but the interpolation rule
        // fires first in the mjs order.
        assert_eq!(
            validate_literal(&serde_json::json!("run `id` now"), "x").unwrap_err(),
            "x: must be a fixed literal with no {} / %s / backtick interpolation"
        );
    }

    #[test]
    fn bom_only_literal_is_empty_like_js_trim() {
        assert_eq!(
            validate_literal(&serde_json::json!("\u{FEFF}"), "x").unwrap_err(),
            "x: must be a non-empty one-line literal"
        );
    }

    #[test]
    fn schema_float_one_is_exactly_one() {
        // JS `1.0 === 1`: a float-typed 1.0 schema passes `!== 1` refusal.
        let tree = temp_root("schemafloat");
        let mut value = contract();
        value["schema"] = serde_json::json!(1.0);
        write(
            &tree.0,
            CONTRACT_REL,
            &format!("{}\n", serde_json::to_string_pretty(&value).unwrap()),
        );
        assert!(load_contract(&tree.0).is_ok());
    }

    #[test]
    fn assert_exact_keys_sorts_by_utf16_code_units() {
        // U+10000 encodes as D800 DC00 in UTF-16, sorting before U+E000 in
        // JS's default string sort — byte order would put E000 first.
        let value = serde_json::json!({"\u{10000}": 1, "\u{E000}": 2});
        assert_eq!(
            assert_exact_keys(&value, &["expected"], "x").unwrap_err(),
            "x: keys must be exactly expected (found \u{10000}, \u{E000})"
        );
    }
}
