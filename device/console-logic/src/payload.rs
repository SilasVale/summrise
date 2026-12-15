//! The payload contract: every wasm answer the page reads is declared here once.
//!
//! `device/xtask`'s `payload-contract` subcommand parses this file and emits the TypeScript
//! interface, shape table and decoder in `device/console-page/web/src/contract/payload.gen.ts`.
//! The syntax is a deliberately small DSL: docs, `#[derive(Serialize)]`, `pub struct` fields and
//! unit `pub enum`s. Anything else is a hard error there, so a declaration this file cannot
//! express must be added to the generator first.
//!
//! The shapes are not invented here: each type is the JSON the function that used to build it
//! with `json!`/`Map` produced, field for field (the Rust tests below pin the old shape).

use serde::Serialize;

/// A server refusal or a transport failure, with the code a user can act on.
#[derive(Serialize)]
pub struct FrameStreamError {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<String>,
}

/// One selectable target: a redacted viewer gets the id only.
#[derive(Serialize)]
pub struct FrameTarget {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A target list; `error` names a failed device list fetch, never an empty success.
#[derive(Serialize)]
pub struct FrameTargets {
    pub available: Vec<FrameTarget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The answer to an in-band `{target}` bind/switch.
#[derive(Serialize)]
pub struct FrameTargetControl {
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gen: Option<serde_json::Number>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The footer's counts, from the machine read and how many of its rows the merge kept.
#[derive(Serialize)]
pub struct MachineCounts {
    pub contributed: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    pub unknown: bool,
    pub journal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Option<String>>,
    pub more: bool,
    pub paged: bool,
    #[serde(rename = "readingOlder")]
    pub reading_older: bool,
    #[serde(rename = "olderError")]
    pub older_error: Option<String>,
}

/// One update-card row: a fact's key, its label, and the text or the moment the card shows.
#[derive(Serialize)]
pub struct UpdateRow {
    pub key: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exact: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absent: Option<bool>,
    #[serde(rename = "atMs", skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<f64>,
}

/// The mounted window's bounds; the shell slices its own rows with them.
#[derive(Serialize)]
pub struct OpsVirtualWindow {
    pub start: serde_json::Number,
    pub end: serde_json::Number,
    pub total: serde_json::Number,
    #[serde(rename = "topPx", skip_serializing_if = "Option::is_none")]
    pub top_px: Option<f64>,
    #[serde(rename = "bottomPx", skip_serializing_if = "Option::is_none")]
    pub bottom_px: Option<f64>,
}

/// What the terminal did with a tool answer.
#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalDelivery {
    NotSent,
    OutcomeUnknown,
    Answered,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Number};

    fn value<T: Serialize>(payload: &T) -> serde_json::Value {
        serde_json::to_value(payload).unwrap()
    }

    #[test]
    fn frame_stream_error_serializes_the_shape_the_map_built() {
        let error = FrameStreamError {
            code: "capability_refused".to_string(),
            required: Some("ops:takeover".to_string()),
        };
        assert_eq!(
            value(&error),
            json!({ "code": "capability_refused", "required": "ops:takeover" })
        );
    }

    #[test]
    fn frame_stream_error_omits_an_absent_required_instead_of_null() {
        let error = FrameStreamError {
            code: "device not connected".to_string(),
            required: None,
        };
        assert_eq!(value(&error), json!({ "code": "device not connected" }));
    }

    #[test]
    fn frame_target_keeps_the_id_and_omits_a_redacted_title_and_url() {
        assert_eq!(
            value(&FrameTarget {
                id: "cdp-1".to_string(),
                title: Some("Page".to_string()),
                url: Some("https://example.test/".to_string()),
            }),
            json!({ "id": "cdp-1", "title": "Page", "url": "https://example.test/" })
        );
        assert_eq!(
            value(&FrameTarget {
                id: "cdp-1".to_string(),
                title: None,
                url: None,
            }),
            json!({ "id": "cdp-1" })
        );
    }

    #[test]
    fn frame_targets_omits_absent_current_and_error() {
        let targets = FrameTargets {
            available: vec![FrameTarget {
                id: "a".to_string(),
                title: None,
                url: None,
            }],
            current: Some("a".to_string()),
            error: None,
        };
        assert_eq!(
            value(&targets),
            json!({ "available": [{ "id": "a" }], "current": "a" })
        );
        let failed = FrameTargets {
            available: Vec::new(),
            current: None,
            error: Some("boom".to_string()),
        };
        assert_eq!(value(&failed), json!({ "available": [], "error": "boom" }));
    }

    #[test]
    fn frame_target_control_keeps_the_envelope_number_spelling() {
        let control = FrameTargetControl {
            applied: true,
            target: Some("cdp-2".to_string()),
            gen: Some(Number::from(43u64)),
            reason: Some("r".to_string()),
        };
        assert_eq!(
            value(&control),
            json!({ "applied": true, "target": "cdp-2", "gen": 43, "reason": "r" })
        );
        let bare = FrameTargetControl {
            applied: false,
            target: None,
            gen: None,
            reason: None,
        };
        assert_eq!(value(&bare), json!({ "applied": false }));
    }

    #[test]
    fn machine_counts_serializes_every_key_the_footer_reads() {
        let counts = MachineCounts {
            contributed: 3.0,
            state: Some("read".to_string()),
            unknown: false,
            journal: true,
            error: Some(Some("boom".to_string())),
            more: true,
            paged: false,
            reading_older: true,
            older_error: Some("old boom".to_string()),
        };
        assert_eq!(
            value(&counts),
            json!({
                "contributed": 3.0,
                "state": "read",
                "unknown": false,
                "journal": true,
                "error": "boom",
                "more": true,
                "paged": false,
                "readingOlder": true,
                "olderError": "old boom",
            })
        );
    }

    #[test]
    fn machine_counts_omits_an_unknown_state_and_error_but_always_states_older_error() {
        let mut counts = MachineCounts {
            contributed: 0.0,
            state: None,
            unknown: true,
            journal: false,
            error: None,
            more: false,
            paged: false,
            reading_older: false,
            older_error: None,
        };
        assert_eq!(
            value(&counts),
            json!({
                "contributed": 0.0,
                "unknown": true,
                "journal": false,
                "more": false,
                "paged": false,
                "readingOlder": false,
                "olderError": null,
            })
        );
        // A key that was present as null stays null: only an absent key is omitted.
        counts.error = Some(None);
        assert_eq!(value(&counts).get("error"), Some(&json!(null)));
    }

    #[test]
    fn update_row_covers_a_text_row_and_a_moment_row() {
        let text = UpdateRow {
            key: "running".to_string(),
            label: "Running".to_string(),
            text: Some("0.3.290".to_string()),
            exact: None,
            absent: None,
            at_ms: None,
        };
        assert_eq!(
            value(&text),
            json!({ "key": "running", "label": "Running", "text": "0.3.290" })
        );
        let moment = UpdateRow {
            key: "result".to_string(),
            label: "Last result".to_string(),
            text: None,
            exact: Some("2026-12-14 16:00:00".to_string()),
            absent: None,
            at_ms: Some(1765728000000.0),
        };
        assert_eq!(
            value(&moment),
            json!({
                "key": "result",
                "label": "Last result",
                "exact": "2026-12-14 16:00:00",
                "atMs": 1765728000000.0,
            })
        );
        let absent = UpdateRow {
            key: "target".to_string(),
            label: "Last target".to_string(),
            text: Some("not recorded".to_string()),
            exact: None,
            absent: Some(true),
            at_ms: None,
        };
        assert_eq!(
            value(&absent),
            json!({ "key": "target", "label": "Last target", "text": "not recorded", "absent": true })
        );
    }

    #[test]
    fn ops_virtual_window_keeps_the_spelling_of_each_number() {
        let fixed = OpsVirtualWindow {
            start: Number::from_f64(2.0).unwrap(),
            end: Number::from_f64(9.0).unwrap(),
            total: Number::from(10u64),
            top_px: None,
            bottom_px: None,
        };
        assert_eq!(
            value(&fixed),
            json!({ "start": 2.0, "end": 9.0, "total": 10 })
        );
        let heights = OpsVirtualWindow {
            start: Number::from(2u64),
            end: Number::from(9u64),
            total: Number::from_f64(123.5).unwrap(),
            top_px: Some(56.0),
            bottom_px: Some(0.0),
        };
        assert_eq!(
            value(&heights),
            json!({ "start": 2, "end": 9, "total": 123.5, "topPx": 56.0, "bottomPx": 0.0 })
        );
    }

    #[test]
    fn terminal_delivery_spells_its_variants_the_wire_already_used() {
        assert_eq!(value(&TerminalDelivery::NotSent), json!("not_sent"));
        assert_eq!(
            value(&TerminalDelivery::OutcomeUnknown),
            json!("outcome_unknown")
        );
        assert_eq!(value(&TerminalDelivery::Answered), json!("answered"));
    }
}
