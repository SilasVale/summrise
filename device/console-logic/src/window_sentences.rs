//! The Activity window's sentences — the pure wording of `activityMerge.ts` / `auditTime.ts`,
//! moved verbatim from `lib.rs`; the crate root re-exports the public surface.

use super::{grouped_value, js_number_string, to_json_string};
use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

// ── The Activity window's sentences (the pure wording of activityMerge.ts / auditTime.ts) ───
//
// WHAT THE PAGE SAYS IT SHOWED. The cap sentence names the fetched window, the rows the merge
// withheld and the filter's own count; the hub sentence names only rows its controls can draw;
// the loading line says a scope change's window is being read. The wording is a decision with
// branches (singular/plural, which clauses exist, what is a floor), so it lives here with the
// counts; `activityMerge.ts` and `auditTime.ts` keep the public signatures.

/// JS `Math.min`, keeping NaN (Rust `f64::min` would return the other operand).
fn js_math_min(left: f64, right: f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        f64::NAN
    } else {
        left.min(right)
    }
}

/// JS `Math.max`, keeping NaN (Rust `f64::max` would return the other operand).
fn js_math_max(left: f64, right: f64) -> f64 {
    if left.is_nan() || right.is_nan() {
        f64::NAN
    } else {
        left.max(right)
    }
}

/// A number field of a JSON object, or NaN where JS would have read `undefined`.
fn number_field(object: &Value, key: &str) -> f64 {
    object.get(key).and_then(Value::as_f64).unwrap_or(f64::NAN)
}

/// The filter's own count beside the window's, or nothing when every drawn line matches.
pub(crate) fn match_clause_value(match_counts: &Value) -> Option<String> {
    if match_counts.is_null() {
        return None;
    }
    let matched = number_field(match_counts, "matched");
    let drawn = number_field(match_counts, "drawn");
    if matched == drawn {
        return None;
    }
    let noun = if drawn == 1.0 {
        "call matches"
    } else {
        "calls match"
    };
    Some(format!(
        "{} of the {} {noun} the filters",
        grouped_value(matched),
        grouped_value(drawn)
    ))
}

/// How many channel events and repeated lines were not drawn, or nothing to name.
fn withheld_clause(counts: &Value) -> Option<String> {
    if counts.is_null() {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    let boundaries = number_field(counts, "boundaries");
    if boundaries > 0.0 {
        parts.push(count_of(boundaries, "channel event", "channel events"));
    }
    let repeats = number_field(counts, "repeats");
    if repeats > 0.0 {
        parts.push(count_of(repeats, "repeat", "repeats"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("{} not drawn", parts.join(", ")))
    }
}

/// "3 console reads", "1 channel event": the number and the noun it keeps.
fn count_of(count: f64, one: &str, many: &str) -> String {
    format!(
        "{} {}",
        js_number_string(count),
        if count == 1.0 { one } else { many }
    )
}

/// The one sentence a capped or full list shows.
fn cap_sentence_value(
    limit: f64,
    machine: Option<&str>,
    fact: &str,
    counts: &Value,
    match_counts: &Value,
) -> String {
    let kept = match_clause_value(match_counts);
    let with_kept = |sentence: String| match &kept {
        Some(kept) => format!("{sentence} {kept}."),
        None => sentence,
    };
    let withheld = withheld_clause(counts);
    if !counts.is_null() {
        if let Some(withheld) = withheld {
            let from = machine
                .map(|machine| format!(" from {machine}"))
                .unwrap_or_default();
            let tail = if fact == "capped" {
                "; older ones are not on this page."
            } else {
                "."
            };
            return with_kept(format!(
                "Showing the newest {} records of {} fetched{from} ({withheld}){tail}",
                js_number_string(number_field(counts, "drawn")),
                js_number_string(number_field(counts, "fetched"))
            ));
        }
    }
    if fact == "at-limit" {
        return with_kept(format!(
            "Showing the newest {} records — the window's limit.",
            js_number_string(limit)
        ));
    }
    let from = machine
        .map(|machine| format!(" from {machine}"))
        .unwrap_or_default();
    with_kept(format!(
        "Showing the newest {} records{from}; older ones are not on this page.",
        js_number_string(limit)
    ))
}

/// The hub's one window sentence: only the rows its controls can draw are counted.
fn hub_window_sentence_value(counts: &Value) -> String {
    let client = number_field(counts, "client");
    let console = number_field(counts, "console");
    let unattributed = number_field(counts, "unattributed");
    let drawable = client + console + unattributed;
    let shown = js_math_max(0.0, js_math_min(number_field(counts, "shown"), drawable));
    let mut buckets: Vec<String> = Vec::new();
    if client > 0.0 {
        buckets.push(count_of(client, "client call", "client calls"));
    }
    if console > 0.0 {
        buckets.push(count_of(console, "console read", "console reads"));
    }
    if unattributed > 0.0 {
        buckets.push(count_of(
            unattributed,
            "caller not recorded",
            "callers not recorded",
        ));
    }
    let mut withheld: Vec<String> = Vec::new();
    let polls = number_field(counts, "polls");
    if polls > 0.0 {
        withheld.push(count_of(polls, "poll", "polls"));
    }
    let boundaries = number_field(counts, "boundaries");
    if boundaries > 0.0 {
        withheld.push(count_of(boundaries, "channel event", "channel events"));
    }
    let repeats = number_field(counts, "repeats");
    if repeats > 0.0 {
        withheld.push(count_of(repeats, "repeat", "repeats"));
    }
    // The bucket clauses add up to the total the sentence leads with; the withheld ones are the
    // only rows it names without a control, so they carry the qualifier that says so.
    let parenthetical = [
        buckets.join(", "),
        if withheld.is_empty() {
            String::new()
        } else {
            format!("{} not drawn", withheld.join(", "))
        },
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<String>>()
    .join("; ");
    let head = if drawable == 0.0 {
        "No record on this page can be drawn".to_string()
    } else if shown >= drawable {
        format!("Showing all {}", count_of(drawable, "record", "records"))
    } else {
        format!(
            "Showing the newest {} of {}",
            js_number_string(shown),
            count_of(drawable, "record", "records")
        )
    };
    format!(
        "{head}{}; older ones are not on this page.",
        if parenthetical.is_empty() {
            String::new()
        } else {
            format!(" ({parenthetical})")
        }
    )
}

/// The line shown while a scope change's window is being read.
fn window_loading_sentence_value(machine: Option<&str>) -> String {
    match machine {
        None => "Reading the fleet's window…".to_string(),
        Some(machine) => format!("Reading {machine}'s window…"),
    }
}

/// The filter's count beside the window's as JSON text (`null` when every line matches).
#[wasm_bindgen]
pub fn match_clause_json(match_json: &str) -> String {
    let match_counts: Value = serde_json::from_str(match_json).unwrap_or(Value::Null);
    to_json_string(&json!(match_clause_value(&match_counts)))
}

/// The cap sentence: the window, the rows withheld from it, and the filter's count.
///
/// `machine` names the window's machine when it is one machine's; `fact` is `"capped"` or
/// `"at-limit"`; `counts_json` and `match_json` are the page's objects or `null`.
#[wasm_bindgen]
pub fn cap_sentence(
    limit: f64,
    machine: Option<String>,
    fact: &str,
    counts_json: &str,
    match_json: &str,
) -> String {
    let counts: Value = serde_json::from_str(counts_json).unwrap_or(Value::Null);
    let match_counts: Value = serde_json::from_str(match_json).unwrap_or(Value::Null);
    cap_sentence_value(limit, machine.as_deref(), fact, &counts, &match_counts)
}

/// The hub's one window sentence from its bucket counts.
#[wasm_bindgen]
pub fn hub_window_sentence(counts_json: &str) -> String {
    let counts: Value = serde_json::from_str(counts_json).unwrap_or(Value::Null);
    hub_window_sentence_value(&counts)
}

/// The line shown while a scope change's window is being read; `machine` is null for the fleet.
#[wasm_bindgen]
pub fn window_loading_sentence(machine: Option<String>) -> String {
    window_loading_sentence_value(machine.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── The Activity window's sentences ─────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`activityMergeSentencesWasm.test.ts`) drives through the
    // wasm boundary and the verbatim pre-migration oracle.

    #[test]
    fn cap_sentence_names_the_window_and_only_what_was_withheld() {
        assert_eq!(
            cap_sentence(1000.0, None, "capped", "null", "null"),
            "Showing the newest 1000 records; older ones are not on this page."
        );
        assert_eq!(
            cap_sentence(1000.0, Some("workshop".into()), "capped", "null", "null"),
            "Showing the newest 1000 records from workshop; older ones are not on this page."
        );
        assert_eq!(
            cap_sentence(1000.0, None, "at-limit", "null", "null"),
            "Showing the newest 1000 records — the window's limit."
        );
        // The measured sentence: 1000 fetched - 34 boundaries - 17 repeats = 949 drawn.
        assert_eq!(
            cap_sentence(
                1000.0,
                None,
                "at-limit",
                &json!({ "fetched": 1000, "drawn": 949, "boundaries": 34, "repeats": 17 }).to_string(),
                "null"
            ),
            "Showing the newest 949 records of 1000 fetched (34 channel events, 17 repeats not drawn)."
        );
        assert_eq!(
            cap_sentence(
                1000.0,
                Some("workshop".into()),
                "capped",
                &json!({ "fetched": 1000, "drawn": 977, "boundaries": 6, "repeats": 17 }).to_string(),
                "null"
            ),
            "Showing the newest 977 records of 1000 fetched from workshop (6 channel events, 17 repeats not drawn); older ones are not on this page."
        );
        // One withheld row does not invent the other kind.
        assert_eq!(
            cap_sentence(
                1000.0,
                None,
                "at-limit",
                &json!({ "fetched": 1000, "drawn": 999, "boundaries": 1, "repeats": 0 })
                    .to_string(),
                "null"
            ),
            "Showing the newest 999 records of 1000 fetched (1 channel event not drawn)."
        );
        // Nothing withheld keeps the simple sentence.
        assert_eq!(
            cap_sentence(
                1000.0,
                None,
                "at-limit",
                &json!({ "fetched": 1000, "drawn": 1000, "boundaries": 0, "repeats": 0 })
                    .to_string(),
                "null"
            ),
            "Showing the newest 1000 records — the window's limit."
        );
    }

    #[test]
    fn cap_sentence_appends_the_filters_count() {
        assert_eq!(
            cap_sentence(
                1000.0,
                Some("workshop".into()),
                "capped",
                &json!({ "fetched": 1040, "drawn": 993, "boundaries": 0, "repeats": 47 }).to_string(),
                &json!({ "matched": 44, "drawn": 993 }).to_string()
            ),
            "Showing the newest 993 records of 1040 fetched from workshop (47 repeats not drawn); older ones are not on this page. 44 of the 993 calls match the filters."
        );
        assert_eq!(
            cap_sentence(
                1000.0,
                None,
                "at-limit",
                "null",
                &json!({ "matched": 1000, "drawn": 1000 }).to_string()
            ),
            "Showing the newest 1000 records — the window's limit."
        );
        assert_eq!(
            cap_sentence(
                1000.0,
                None,
                "capped",
                "null",
                &json!({ "matched": 0, "drawn": 29 }).to_string()
            ),
            "Showing the newest 1000 records; older ones are not on this page. 0 of the 29 calls match the filters."
        );
    }

    #[test]
    fn match_clause_is_silent_when_every_drawn_line_matches() {
        assert_eq!(match_clause_value(&Value::Null), None);
        assert_eq!(
            match_clause_value(&json!({ "matched": 5, "drawn": 5 })),
            None
        );
        assert_eq!(
            match_clause_value(&json!({ "matched": 1, "drawn": 1 })),
            None
        );
        assert_eq!(
            match_clause_value(&json!({ "matched": 44, "drawn": 993 })),
            Some("44 of the 993 calls match the filters".to_string())
        );
        assert_eq!(
            match_clause_value(&json!({ "matched": 0, "drawn": 1 })),
            Some("0 of the 1 call matches the filters".to_string())
        );
    }

    #[test]
    fn hub_sentence_names_only_rows_its_controls_can_draw() {
        // The measured hub: 283 + 580 + 111 = 974 drawable, 60 shown.
        assert_eq!(
            hub_window_sentence_value(&json!({
                "client": 283, "console": 580, "unattributed": 111,
                "polls": 0, "boundaries": 9, "repeats": 21, "shown": 60
            })),
            "Showing the newest 60 of 974 records (283 client calls, 580 console reads, 111 callers not recorded; 9 channel events, 21 repeats not drawn); older ones are not on this page."
        );
        // Every drawable row is on screen.
        assert_eq!(
            hub_window_sentence_value(&json!({
                "client": 283, "console": 580, "unattributed": 111,
                "polls": 0, "boundaries": 9, "repeats": 21, "shown": 974
            })),
            "Showing all 974 records (283 client calls, 580 console reads, 111 callers not recorded; 9 channel events, 21 repeats not drawn); older ones are not on this page."
        );
        // A bucket with no rows is omitted; a poll is named as withheld.
        assert_eq!(
            hub_window_sentence_value(&json!({
                "client": 977, "console": 0, "unattributed": 0,
                "polls": 7, "boundaries": 9, "repeats": 21, "shown": 977
            })),
            "Showing all 977 records (977 client calls; 7 polls, 9 channel events, 21 repeats not drawn); older ones are not on this page."
        );
        // One of each keeps its own singular.
        assert_eq!(
            hub_window_sentence_value(&json!({
                "client": 1, "console": 1, "unattributed": 1,
                "polls": 1, "boundaries": 1, "repeats": 1, "shown": 1
            })),
            "Showing the newest 1 of 3 records (1 client call, 1 console read, 1 caller not recorded; 1 poll, 1 channel event, 1 repeat not drawn); older ones are not on this page."
        );
        // Nothing drawable: the sentence says so rather than naming a zero it cannot show.
        assert_eq!(
            hub_window_sentence_value(&json!({
                "client": 0, "console": 0, "unattributed": 0,
                "polls": 2, "boundaries": 0, "repeats": 0, "shown": 0
            })),
            "No record on this page can be drawn (2 polls not drawn); older ones are not on this page."
        );
    }

    #[test]
    fn loading_sentence_names_the_scope() {
        assert_eq!(
            window_loading_sentence_value(None),
            "Reading the fleet's window…"
        );
        assert_eq!(
            window_loading_sentence_value(Some("workshop")),
            "Reading workshop's window…"
        );
    }

    #[test]
    fn sentence_json_boundaries_fail_closed() {
        assert_eq!(match_clause_json("not json"), "null");
        assert_eq!(
            hub_window_sentence("not json"),
            hub_window_sentence_value(&Value::Null)
        );
        assert_eq!(
            cap_sentence(1000.0, None, "capped", "not json", "not json"),
            cap_sentence_value(1000.0, None, "capped", &Value::Null, &Value::Null)
        );
    }
}
