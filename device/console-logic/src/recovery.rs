//! Recovery line decisions — the pure decision of `recovery.ts`, split out of `lib.rs`.
//!
//! This is the S1 step of the console-logic split (design:
//! `/mnt/build/lanes24/console-logic-split-design.md` section 4): the family is self-contained,
//! owning its three thresholds and its helpers, and borrows only `json_field` from `value.rs`.
//! `json_number` is re-exported `pub(crate)` by the root while the remaining families still borrow
//! it. The banner, items, doc comments and test module are the verbatim `lib.rs` text; the one
//! edit is `json_number`'s visibility (`fn` -> `pub(crate) fn`) so the root can forward it.

use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use crate::value::json_field;

// ── Recovery line (the pure decision of recovery.ts) ────────────────────────────────────────
//
// THE RECOVERY LINE: was this machine away, and for how long, before it came back? The page has
// three records for one gap and one rule: the gap must be proven. The console's own channel pair
// (`last_outage`, served with the winning source) wins; the device's boot journal is the fallback;
// a console process that started inside the gap cannot vouch for it; and a gap under five minutes
// is a blip, not news.
//
// The decision is here; the shell (`recovery.ts`) keeps what needs the platform: `Date.now()`'s
// default, and the clock/date spellings in the sentence and title, which are themselves wasm
// (`format_span_text`, `format_clock_time`, `format_exact_moment` through the `logic.ts` seam).
// So this answers a decision as JSON text, mirroring the JS branch for branch: JSON has no NaN or
// Infinity, and `Number.isFinite` is exactly "the field is a JSON number" (a string, null or
// absent field is not a number the old code accepted either).

/// A recovery shorter than this is a blip, not news (`RECOVERY_FLOOR_MS` in recovery.ts).
const RECOVERY_FLOOR_MS: f64 = 5.0 * 60_000.0;

/// How far the device's app start may sit from the host's boot and still be that boot's entry.
const HOST_BOOT_MATCH_MS: f64 = 2.0 * 60_000.0;

/// A journal entry before the host boot cannot be its app start; a few seconds of clock skew is not.
const CLOCK_SLACK_MS: f64 = 5_000.0;

/// JS `Number.isFinite(value)` on one JSON field: only a JSON number can be a finite number.
pub(crate) fn json_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

/// Whether this console process began inside `[began_at, back_at]` (upper end included).
fn console_restarted_in(began_at: f64, back_at: f64, console_started_at: Option<f64>) -> bool {
    match console_started_at {
        Some(started) if started.is_finite() => started > began_at && started <= back_at,
        _ => false,
    }
}

/// The journal fallback: the gap between the app start at the host's own boot and the boot before.
fn journal_recovery(device: &Value, console_started_at: Option<f64>, now_ms: f64) -> Value {
    let host = json_field(device, "host");
    let Some(restarts) = json_field(host, "restarts").as_array() else {
        return Value::Null;
    };
    if restarts.len() < 2 {
        return Value::Null;
    }
    let Some(uptime_seconds) = json_number(json_field(host, "uptime_s")) else {
        return Value::Null;
    };
    if uptime_seconds < 0.0 {
        return Value::Null;
    }
    // The frame carrying `uptime_s` is the closest clock the page has to the host boot; the shell
    // passes the moment when it has no frame (`Date.now()` in the old code).
    let reference = json_number(json_field(device, "last_frame_ms")).unwrap_or(now_ms);
    let host_boot_at = reference - uptime_seconds * 1000.0;

    // The OLDEST entry inside the match window is the first app start after the host boot; a newer
    // entry in the same window is an app restart during that start, not the boot itself.
    let mut boot_index: Option<usize> = None;
    for (index, entry) in restarts.iter().enumerate() {
        let Some(at) = json_number(json_field(entry, "at_ms")) else {
            continue;
        };
        if at < host_boot_at - CLOCK_SLACK_MS {
            continue;
        }
        if at - host_boot_at > HOST_BOOT_MATCH_MS {
            continue;
        }
        boot_index = Some(index);
    }
    let Some(boot) = boot_index else {
        return Value::Null;
    };
    if boot + 1 >= restarts.len() {
        return Value::Null;
    }
    let (Some(back_at), Some(before_at)) = (
        json_number(json_field(&restarts[boot], "at_ms")),
        json_number(json_field(&restarts[boot + 1], "at_ms")),
    ) else {
        return Value::Null;
    };
    let gap = back_at - before_at;
    if gap <= 0.0 {
        return Value::Null;
    }
    if console_restarted_in(before_at, back_at, console_started_at) {
        return json!({ "kind": "restart", "title_ms": back_at, "source": "journal" });
    }
    if gap < RECOVERY_FLOOR_MS {
        return Value::Null;
    }
    json!({ "kind": "journal", "title_ms": back_at, "source": "journal", "gap_ms": gap })
}

/// The decision, mirroring `recoveryStory`: `null`, a restart, an outage pair or a journal gap.
fn recovery_story_value(device: &Value, console_started_at: Option<f64>, now_ms: f64) -> Value {
    if device.is_null() {
        return Value::Null;
    }
    let outage = json_field(device, "last_outage");
    if let (Some(away_ms), Some(back_at_ms)) = (
        json_number(json_field(outage, "away_ms")),
        json_number(json_field(outage, "back_at_ms")),
    ) {
        if away_ms > 0.0 {
            // The console serves one outage with the winning source; an absent source is an older
            // payload, whose pair was always the console's own.
            let source = if json_field(outage, "source").as_str() == Some("device") {
                "device"
            } else {
                "console"
            };
            let began_at = back_at_ms - away_ms;
            if console_restarted_in(began_at, back_at_ms, console_started_at) {
                return json!({ "kind": "restart", "title_ms": back_at_ms, "source": source });
            }
            if away_ms < RECOVERY_FLOOR_MS {
                return Value::Null;
            }
            return json!({
                "kind": "outage",
                "title_ms": back_at_ms,
                "source": source,
                "away_ms": away_ms,
            });
        }
    }
    journal_recovery(device, console_started_at, now_ms)
}

/// The recovery line's decision as JSON text: `null` when no gap is proven, else
/// `{"kind":"restart"|"outage"|"journal","title_ms":N,"source":S,…}` with `away_ms` or `gap_ms`.
///
/// `device_json` is `JSON.stringify` of the fleet row's recovery fields (`null` for no row):
/// `last_outage`, `last_frame_ms` and `host.{restarts,uptime_s}`. `console_started_at` is
/// `/health`'s uptime turned into the moment the console process began, absent when that read
/// failed; `now_ms` is the shell's clock, used only when the row carries no frame moment.
#[wasm_bindgen]
pub fn recovery_story_json(
    device_json: &str,
    console_started_at: Option<f64>,
    now_ms: f64,
) -> String {
    let device: Value = serde_json::from_str(device_json).unwrap_or(Value::Null);
    recovery_story_value(&device, console_started_at, now_ms).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Recovery line ───────────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`recoveryWasm.test.ts`) drives through the wasm boundary
    // and the verbatim pre-migration oracle. Absolute instants are arbitrary anchors: every
    // decision is a difference, so no timezone enters them.

    const HOUR: f64 = 3_600_000.0;
    const MINUTE: f64 = 60_000.0;

    /// The measured CPH shape: the host booted on return, after a 14 h 57 m 59 s boot gap.
    const BACK_BOOT: f64 = 1_790_800_000_000.0;
    const PREVIOUS_BOOT: f64 = BACK_BOOT - (14.0 * HOUR + 57.0 * MINUTE + 59_000.0);

    fn recovery(device: Value, console_started_at: Option<f64>) -> Value {
        recovery_story_value(&device, console_started_at, 0.0)
    }

    fn cph() -> Value {
        json!({
            "last_frame_ms": BACK_BOOT + 1_000.0,
            "host": {
                "uptime_s": 5,
                "restarts": [
                    { "at_ms": BACK_BOOT + 44.0 * MINUTE, "version": "0.3.292" },
                    { "at_ms": BACK_BOOT, "version": "0.3.289" },
                    { "at_ms": PREVIOUS_BOOT, "version": "0.3.289" }
                ]
            }
        })
    }

    #[test]
    fn recovery_states_the_console_pairs_duration_and_prefers_it() {
        let back_at = 1_790_700_000_000.0;
        let pair = json!({ "last_outage": { "away_ms": 41.0 * MINUTE, "back_at_ms": back_at } });
        assert_eq!(
            recovery(pair.clone(), Some(back_at + HOUR)),
            json!({ "kind": "outage", "title_ms": back_at, "source": "console", "away_ms": 41.0 * MINUTE })
        );
        // The pair wins over the journal even when the journal would name a longer gap.
        let mut both = cph();
        both["last_outage"] = json!({ "away_ms": 41.0 * MINUTE, "back_at_ms": back_at });
        assert_eq!(
            recovery(both, Some(back_at + HOUR)),
            json!({ "kind": "outage", "title_ms": back_at, "source": "console", "away_ms": 41.0 * MINUTE })
        );
    }

    #[test]
    fn recovery_keeps_the_served_source_and_the_floor_boundary() {
        let back_at = 1_790_700_000_000.0;
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": 41.0 * MINUTE, "back_at_ms": back_at, "source": "device" } }),
                Some(back_at + HOUR)
            ),
            json!({ "kind": "outage", "title_ms": back_at, "source": "device", "away_ms": 41.0 * MINUTE })
        );
        // Exactly the floor is a recovery; one millisecond under it is a blip.
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": RECOVERY_FLOOR_MS, "back_at_ms": back_at } }),
                None
            ),
            json!({ "kind": "outage", "title_ms": back_at, "source": "console", "away_ms": RECOVERY_FLOOR_MS })
        );
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": RECOVERY_FLOOR_MS - 1.0, "back_at_ms": back_at } }),
                None
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_withholds_a_gap_the_console_restarted_inside() {
        let back_at = 1_790_700_000_000.0;
        let away = 41.0 * MINUTE;
        let pair = json!({ "last_outage": { "away_ms": away, "back_at_ms": back_at, "source": "device" } });
        // Half-way through the silence: part of it is the console's own downtime.
        assert_eq!(
            recovery(pair.clone(), Some(back_at - away / 2.0)),
            json!({ "kind": "restart", "title_ms": back_at, "source": "device" })
        );
        // A console that started exactly at the return missed the silence too.
        assert_eq!(
            recovery(pair, Some(back_at)),
            json!({ "kind": "restart", "title_ms": back_at, "source": "device" })
        );
        // Started after the return, or the read failed: the pair can be stated.
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": away, "back_at_ms": back_at } }),
                Some(back_at + 1.0)
            )["kind"],
            json!("outage")
        );
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": away, "back_at_ms": back_at } }),
                None
            )["kind"],
            json!("outage")
        );
    }

    #[test]
    fn recovery_draws_nothing_without_a_usable_pair() {
        assert_eq!(recovery(Value::Null, None), Value::Null);
        assert_eq!(recovery(json!({}), None), Value::Null);
        // A blip is not a recovery.
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": 2_000.0, "back_at_ms": 1_790_700_000_000.0 } }),
                None
            ),
            Value::Null
        );
        // An unusable moment (the page's NaN becomes null across JSON).
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": 41.0 * MINUTE, "back_at_ms": null } }),
                None
            ),
            Value::Null
        );
        // A non-positive duration falls through to the journal, which has none here.
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": -1_000.0, "back_at_ms": 1_790_700_000_000.0 } }),
                None
            ),
            Value::Null
        );
        // A string is not a number the old code accepted.
        assert_eq!(
            recovery(
                json!({ "last_outage": { "away_ms": "2460000", "back_at_ms": 1_790_700_000_000.0 } }),
                None
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_reads_the_boot_journal_and_names_it() {
        assert_eq!(
            recovery(cph(), Some(BACK_BOOT + HOUR)),
            json!({ "kind": "journal", "title_ms": BACK_BOOT, "source": "journal", "gap_ms": BACK_BOOT - PREVIOUS_BOOT })
        );
    }

    #[test]
    fn recovery_withholds_the_journals_gap_when_the_console_restarted_inside_it() {
        assert_eq!(
            recovery(cph(), Some(PREVIOUS_BOOT + MINUTE)),
            json!({ "kind": "restart", "title_ms": BACK_BOOT, "source": "journal" })
        );
    }

    #[test]
    fn recovery_does_not_read_an_ordinary_app_restart_as_the_machines_boot() {
        // The host has been up 45 minutes and the newest boot is the app's update restart 44
        // minutes after it: not the boot the frame's uptime names.
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT + 44.0 * MINUTE + MINUTE,
                    "host": {
                        "uptime_s": (44.0 * MINUTE + MINUTE) / 1000.0,
                        "restarts": [
                            { "at_ms": BACK_BOOT + 44.0 * MINUTE },
                            { "at_ms": BACK_BOOT - 3.0 * HOUR }
                        ]
                    }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_draws_no_gap_under_the_floor_or_with_no_earlier_boot() {
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT + 1_000.0,
                    "host": {
                        "uptime_s": 1,
                        "restarts": [
                            { "at_ms": BACK_BOOT },
                            { "at_ms": BACK_BOOT - 2.0 * MINUTE }
                        ]
                    }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT + 1_000.0,
                    "host": { "uptime_s": 1, "restarts": [{ "at_ms": BACK_BOOT }] }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_requires_a_frame_uptime_and_journal() {
        assert_eq!(
            recovery(
                json!({ "host": { "restarts": cph()["host"]["restarts"] } }),
                None
            ),
            Value::Null
        );
        assert_eq!(
            recovery(json!({ "host": { "uptime_s": 5 } }), None),
            Value::Null
        );
        assert_eq!(recovery(json!({ "host": null }), None), Value::Null);
        // A negative uptime is not a machine uptime.
        assert_eq!(
            recovery(
                json!({
                    "last_frame_ms": BACK_BOOT,
                    "host": {
                        "uptime_s": -5,
                        "restarts": [
                            { "at_ms": BACK_BOOT },
                            { "at_ms": PREVIOUS_BOOT }
                        ]
                    }
                }),
                Some(BACK_BOOT + HOUR)
            ),
            Value::Null
        );
    }

    #[test]
    fn recovery_uses_the_shells_clock_when_the_row_has_no_frame() {
        // now_ms is the reference: the host boot is now - 100 s, so the entry at it is the boot.
        let now = 1_790_800_000_000.0;
        let host_boot = now - 100_000.0;
        assert_eq!(
            recovery_story_value(
                &json!({
                    "host": {
                        "uptime_s": 100,
                        "restarts": [
                            { "at_ms": host_boot + 44.0 * MINUTE },
                            { "at_ms": host_boot },
                            { "at_ms": host_boot - 10.0 * MINUTE }
                        ]
                    }
                }),
                Some(now + HOUR),
                now
            ),
            json!({ "kind": "journal", "title_ms": host_boot, "source": "journal", "gap_ms": 10.0 * MINUTE })
        );
    }

    #[test]
    fn recovery_json_boundary_fails_closed() {
        assert_eq!(recovery_story_json("null", None, 0.0), "null");
        assert_eq!(
            recovery_story_json(r#"{"last_outage":{"away_ms":2,"back_at_ms":3}}"#, None, 0.0),
            "null"
        );
        // Unparseable text is treated as no row, never as a proven gap.
        assert_eq!(recovery_story_json("not json", None, 0.0), "null");
        let answered: Value = serde_json::from_str(&recovery_story_json(
            r#"{"last_outage":{"away_ms":300000,"back_at_ms":1790700000000}}"#,
            None,
            0.0,
        ))
        .unwrap();
        assert_eq!(
            answered,
            json!({ "kind": "outage", "title_ms": 1_790_700_000_000.0, "source": "console", "away_ms": 300_000.0 })
        );
    }
}
