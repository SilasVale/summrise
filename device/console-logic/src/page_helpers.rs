//! The first batch of page-helper decisions, lifted out of the console page's tsx files.
//!
//! Six families whose inputs are plain values or small JSON shapes and whose decisions are pure:
//! a forward rule's chip and its two sentences, a plugin row's chip class / tool count / failure
//! sentence, the machine's watched journal rows and whether a sentence already names its kind,
//! a machine's label and a bounded refusal list, a monitor count, and the Ops strip's health.
//! Each is a mirror of the TypeScript it replaced. The shell keeps the component, its hook and
//! its JSX; only the decision crosses the seam.

use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use super::{format_span_text, js_number_string, short_id};

/// The JSON a TS caller sends is always something `JSON.stringify` produced; a value we cannot
/// read is treated as absent, the way the old code's `??`/`===` checks treated `undefined`.
fn parse(value: &str) -> Value {
    serde_json::from_str(value).unwrap_or(Value::Null)
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn boolean(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

// ── ForwardRules ────────────────────────────────────────────────────────────────────────────

/// How a rule's state is labelled. A chip carries a WORD, never a colour alone.
fn forward_state(listening: bool, last_error: Option<&str>) -> (&'static str, &'static str) {
    if listening {
        ("Listening", "chip chip-ok")
    } else if last_error.is_some() {
        ("Not listening", "chip chip-bad")
    } else {
        ("Starting", "chip chip-warn")
    }
}

#[wasm_bindgen]
pub fn forward_rule_state_json(rule_json: &str) -> String {
    let rule = parse(rule_json);
    let (label, class_name) = forward_state(boolean(&rule, "listening"), text(&rule, "last_error"));
    json!({ "label": label, "className": class_name }).to_string()
}

#[wasm_bindgen]
pub fn forward_listen_sentence_json(rule_json: &str, read_at_ms: f64) -> String {
    let rule = parse(rule_json);
    let attempts = number(&rule, "attempts").unwrap_or(0.0);
    let since_ms = number(&rule, "since_ms");
    if !boolean(&rule, "listening") || since_ms.is_none() {
        return if attempts == 0.0 {
            "binding now".to_string()
        } else {
            format!("{} bind attempts", js_number_string(attempts))
        };
    }
    let span = read_at_ms - since_ms.unwrap_or(0.0);
    // A negative span is not a measurement: it is the two clocks disagreeing, and the sentence
    // says the one thing it knows.
    if span < 0.0 {
        return "bound (this machine's clock is ahead of the console's)".to_string();
    }
    format!("bound {}", format_span_text(span))
}

#[wasm_bindgen]
pub fn forward_carried_sentence(count: f64) -> String {
    let noun = if count == 1.0 {
        "connection"
    } else {
        "connections"
    };
    format!("{} {noun} carried", js_number_string(count))
}

// ── PluginList ──────────────────────────────────────────────────────────────────────────────

#[wasm_bindgen]
pub fn plugin_state_class(state: &str) -> String {
    match state {
        "running" => "chip-ok",
        "starting" => "chip-warn",
        "failed" => "chip-bad",
        _ => "",
    }
    .to_string()
}

#[wasm_bindgen]
pub fn plugin_tools_text(count: f64) -> String {
    format!(
        "{} tool{}",
        js_number_string(count),
        if count == 1.0 { "" } else { "s" }
    )
}

#[wasm_bindgen]
pub fn plugin_failure_text(code: Option<String>, message: &str) -> String {
    let Some(code) = code else {
        return message.to_string();
    };
    if message != code {
        return message.to_string();
    }
    match code.as_str() {
        "NO_MANIFEST" => {
            "No plugin.json in that folder. Choose the folder that contains plugin.json.".to_string()
        }
        _ => message.to_string(),
    }
}

// ── DevicePageShell ─────────────────────────────────────────────────────────────────────────

/// How many watched session rows the Device strip keeps: it is a glance, not the record.
const JOURNAL_LIMIT: usize = 20;

#[wasm_bindgen]
pub fn device_journal_indexes_json(lines_json: &str, device_id: Option<String>) -> String {
    // `!deviceId` in the shell: no machine named (or an empty name) is nothing this machine's.
    let Some(device_id) = device_id.filter(|id| !id.is_empty()) else {
        return "[]".to_string();
    };
    let lines = parse(lines_json);
    let Some(lines) = lines.as_array() else {
        return "[]".to_string();
    };
    let mut kept: Vec<(usize, Option<f64>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let live = line.get("live").and_then(Value::as_bool) == Some(true);
        let watched_kind = text(line, "kind") == Some("session");
        let this_machine = text(line, "device_id") == Some(device_id.as_str());
        if live && watched_kind && this_machine {
            kept.push((index, number(line, "ts_ms")));
        }
    }
    // JS Array.prototype.sort is stable, and so is Rust's sort_by. A comparator whose difference
    // is NaN is treated as equal by JS; a failed partial_cmp is the same answer here.
    kept.sort_by(|a, b| match (b.1, a.1) {
        (Some(left), Some(right)) => left.partial_cmp(&right).unwrap_or(std::cmp::Ordering::Equal),
        _ => std::cmp::Ordering::Equal,
    });
    kept.truncate(JOURNAL_LIMIT);
    Value::Array(kept.into_iter().map(|(index, _)| json!(index)).collect()).to_string()
}

/// Whether the console's sentence already names the row's kind (`session.idle on …`).
#[wasm_bindgen]
pub fn sentence_names_kind(sentence: &str, kind: &str) -> bool {
    sentence.to_lowercase().contains(&kind.to_lowercase())
}

// ── DevicePicker ────────────────────────────────────────────────────────────────────────────

/// The console's own bound on a refusal list: name this many machines, then count the rest.
const REFUSAL_DEVICES: usize = 10;

fn machine_label(device: &Value) -> String {
    match text(device, "name") {
        Some(name) => name.to_string(),
        None => short_id(text(device, "id").unwrap_or("")),
    }
}

#[wasm_bindgen]
pub fn machine_label_json(device_json: &str) -> String {
    machine_label(&parse(device_json))
}

#[wasm_bindgen]
pub fn bounded_machines_json(devices_json: &str) -> String {
    let devices = parse(devices_json);
    let devices = devices.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let list = devices
        .iter()
        .take(REFUSAL_DEVICES)
        .map(machine_label)
        .collect::<Vec<_>>()
        .join(", ");
    if devices.len() > REFUSAL_DEVICES {
        format!("{list}, and {} more", devices.len() - REFUSAL_DEVICES)
    } else {
        list
    }
}

// ── MonitorChip ────────────────────────────────────────────────────────────────────────────

#[wasm_bindgen]
pub fn monitor_aggregate_json(targets_json: &str) -> String {
    let targets = parse(targets_json);
    let targets = targets.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let (mut up, mut down, mut unknown) = (0usize, 0usize, 0usize);
    for target in targets {
        match target
            .get("summary")
            .and_then(|summary| summary.get("upNow"))
            .and_then(Value::as_bool)
        {
            Some(true) => up += 1,
            Some(false) => down += 1,
            None => unknown += 1,
        }
    }
    json!({"total": targets.len(), "up": up, "down": down, "unknown": unknown}).to_string()
}

// ── OpsStatusBar ───────────────────────────────────────────────────────────────────────────

fn ops_health(state: &str, reason: Option<&str>) -> Value {
    match reason {
        Some(reason) => json!({ "state": state, "reason": reason }),
        None => json!({ "state": state }),
    }
}

#[wasm_bindgen]
pub fn ops_health_json(wired: bool, source_states_json: Option<String>) -> String {
    if !wired {
        return ops_health("Unknown", Some("ops stream not connected")).to_string();
    }
    let Some(source_states_json) = source_states_json else {
        return ops_health("Unknown", Some("machine has not reported source state")).to_string();
    };
    let source_states = parse(&source_states_json);
    let field = |key: &str| text(&source_states, key).unwrap_or("");
    if field("device") == "down" {
        return ops_health("Offline", Some("machine stopped sending")).to_string();
    }
    if field("host") == "unavailable" {
        return ops_health("Degraded", Some("machine facts unavailable")).to_string();
    }
    if field("host") == "stale" {
        return ops_health("Degraded", Some("machine facts stale")).to_string();
    }
    if field("device") == "up" {
        return ops_health("Online", None).to_string();
    }
    ops_health("Unknown", Some("machine source state unknown")).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Value {
        serde_json::from_str(text).expect("the answer is JSON")
    }

    #[test]
    fn forward_rule_state_is_a_word_and_a_class() {
        // ForwardRules.test: a bound rule and a failing one are told apart by reading.
        assert_eq!(
            read(&forward_rule_state_json(
                r#"{"listening":true,"last_error":null}"#
            )),
            json!({"label": "Listening", "className": "chip chip-ok"})
        );
        assert_eq!(
            read(&forward_rule_state_json(
                r#"{"listening":false,"last_error":"connection refused"}"#
            )),
            json!({"label": "Not listening", "className": "chip chip-bad"})
        );
        assert_eq!(
            read(&forward_rule_state_json(
                r#"{"listening":false,"last_error":null}"#
            )),
            json!({"label": "Starting", "className": "chip chip-warn"})
        );
    }

    #[test]
    fn forward_listen_sentence_speaks_attempts_or_a_span_on_one_clock() {
        assert_eq!(
            forward_listen_sentence_json(
                r#"{"listening":false,"since_ms":null,"attempts":0}"#,
                1_000_000.0
            ),
            "binding now"
        );
        assert_eq!(
            forward_listen_sentence_json(
                r#"{"listening":false,"since_ms":null,"attempts":4}"#,
                1_000_000.0
            ),
            "4 bind attempts"
        );
        // A never-bound rule is attempts, never an age read off a 1970 stamp.
        assert_eq!(
            forward_listen_sentence_json(
                r#"{"listening":false,"since_ms":0,"attempts":4}"#,
                1_000_000.0
            ),
            "4 bind attempts"
        );
        // The span is measured against the read's moment, not the browser's now: a device
        // 90 s behind the console reads 1m 30s, and a later clock would read 3m 30s.
        assert_eq!(
            forward_listen_sentence_json(
                r#"{"listening":true,"since_ms":910000,"attempts":1}"#,
                1_000_000.0
            ),
            "bound 1m 30s"
        );
        assert_eq!(
            forward_listen_sentence_json(
                r#"{"listening":true,"since_ms":910000,"attempts":1}"#,
                1_210_000.0
            ),
            "bound 5m"
        );
        // A device clock AHEAD yields a negative span: the sentence states the disagreement.
        assert_eq!(
            forward_listen_sentence_json(
                r#"{"listening":true,"since_ms":1120000,"attempts":1}"#,
                1_000_000.0
            ),
            "bound (this machine's clock is ahead of the console's)"
        );
    }

    #[test]
    fn forward_carried_sentence_counts_connections_not_arrivals() {
        assert_eq!(forward_carried_sentence(0.0), "0 connections carried");
        assert_eq!(forward_carried_sentence(1.0), "1 connection carried");
        assert_eq!(forward_carried_sentence(41.0), "41 connections carried");
    }

    #[test]
    fn plugin_state_class_names_each_state_and_nothing_else() {
        assert_eq!(plugin_state_class("running"), "chip-ok");
        assert_eq!(plugin_state_class("starting"), "chip-warn");
        assert_eq!(plugin_state_class("failed"), "chip-bad");
        assert_eq!(plugin_state_class("stopped"), "");
        assert_eq!(plugin_state_class("restarting"), "");
    }

    #[test]
    fn plugin_tools_text_counts_one_tool_without_an_s() {
        assert_eq!(plugin_tools_text(0.0), "0 tools");
        assert_eq!(plugin_tools_text(1.0), "1 tool");
        assert_eq!(plugin_tools_text(2.0), "2 tools");
    }

    #[test]
    fn plugin_failure_text_explains_a_bare_code_and_keeps_a_real_message() {
        assert_eq!(
            plugin_failure_text(None, "No plugin.json in that folder."),
            "No plugin.json in that folder."
        );
        assert_eq!(
            plugin_failure_text(Some("NO_MANIFEST".into()), "NO_MANIFEST"),
            "No plugin.json in that folder. Choose the folder that contains plugin.json."
        );
        // A code with no sentence of its own is still better than silence.
        assert_eq!(
            plugin_failure_text(Some("REFUSED".into()), "REFUSED"),
            "REFUSED"
        );
        // The device explained itself: keep it verbatim even for a known code.
        assert_eq!(
            plugin_failure_text(Some("NO_MANIFEST".into()), "a message of its own"),
            "a message of its own"
        );
    }

    #[test]
    fn device_journal_keeps_this_machines_live_sessions_newest_first_at_twenty() {
        let mut lines = Vec::new();
        for index in 0..25 {
            lines.push(json!({
                "ts_ms": 1_000 + index,
                "kind": "session",
                "device_id": "d1",
                "live": true,
                "sentence": format!("terminal {index} opened on workshop"),
                "status": 0
            }));
        }
        lines.push(json!({"ts_ms": 9_000, "kind": "session", "device_id": "d2", "live": true, "sentence": "terminal 9 opened on attic", "status": 0}));
        lines.push(json!({"ts_ms": 9_001, "kind": "mcp", "device_id": "d1", "live": true, "sentence": "Read a file", "status": 200}));
        lines.push(json!({"ts_ms": 9_002, "kind": "session", "device_id": "d1", "live": false, "sentence": "terminal 9 opened on workshop", "status": 0}));
        let feed = Value::Array(lines);

        let indexes: Vec<usize> = serde_json::from_str(&device_journal_indexes_json(
            &feed.to_string(),
            Some("d1".into()),
        ))
        .expect("indexes");
        assert_eq!(indexes.len(), JOURNAL_LIMIT);
        let times: Vec<i64> = indexes
            .iter()
            .map(|&index| feed[index]["ts_ms"].as_i64().unwrap())
            .collect();
        assert_eq!(times, (1_005..=1_024).rev().collect::<Vec<_>>());
        for &index in &indexes {
            assert_eq!(feed[index]["device_id"], "d1");
            assert_eq!(feed[index]["kind"], "session");
        }

        // No machine named: nothing is this machine's.
        assert_eq!(device_journal_indexes_json(&feed.to_string(), None), "[]");
        assert_eq!(
            device_journal_indexes_json(&feed.to_string(), Some(String::new())),
            "[]"
        );
    }

    #[test]
    fn sentence_names_kind_is_case_insensitive() {
        assert!(sentence_names_kind("session.idle on workshop", "session"));
        assert!(!sentence_names_kind(
            "terminal 2 opened on workshop",
            "session"
        ));
        assert!(sentence_names_kind("Session.IDLE on workshop", "session"));
        // The empty kind is named by every sentence, exactly as `includes("")` was.
        assert!(sentence_names_kind("anything", ""));
    }

    #[test]
    fn sentence_names_kind_lowercases_like_js_on_non_ascii() {
        // The expected values are the JS oracle's
        // (`sentence.toLowerCase().includes(kind.toLowerCase())`), recorded and
        // dual-run by `sentenceNamesWasm.test.ts`; both sides run this same table.
        // Rust lowercases chars and JS UTF-16 code units, so the entries that could
        // part ways are the ones with context-sensitive or multi-char mappings:
        // Greek final sigma (JS applies the Final_Sigma context), İ, ẞ, ǅ, Deseret,
        // the Kelvin sign, Cherokee and the combining diaeresis.
        let cases: &[(&str, &str, bool)] = &[
            ("SESSION.IDLE on 工坊", "session", true),
            ("Session.Idle on 工坊", "SESSION", true),
            ("terminal 2 opened on 工坊", "session", false),
            ("ας έγινε η σύνδεση", "Σ", true),
            ("ΑΣ", "ς", true),
            ("ΑΣ Α", "Σ", false),
            ("ΣΣ", "σς", true),
            ("İstanbul", "i̇", true),
            ("istanbul", "İ", false),
            ("ẞ ready", "ß", true),
            ("ǅungla", "ǆ", true),
            ("𐐀 DESERET", "𐐨", true),
            ("KELVIN K", "k", true),
            ("ᏣᎳᎩ", "ꮳ", true),
            ("ΐ", "ΐ", true),
            ("straße", "STRASSE", false),
            ("日本語の文", "日本", true),
            ("", "", true),
            ("anything", "", true),
        ];
        for &(sentence, kind, expected) in cases {
            assert_eq!(
                sentence_names_kind(sentence, kind),
                expected,
                "{sentence:?} / {kind:?}"
            );
        }
    }

    #[test]
    fn machine_label_prefers_the_name_and_falls_back_to_the_short_id() {
        assert_eq!(
            machine_label_json(r#"{"id":"0123456789abcdef0123","name":"Alpha"}"#),
            "Alpha"
        );
        assert_eq!(
            machine_label_json(r#"{"id":"0123456789abcdef0123","name":null}"#),
            "0123456789ab…"
        );
        assert_eq!(
            machine_label_json(r#"{"id":"0123456789abcdef0123"}"#),
            "0123456789ab…"
        );
        // `??` keeps an empty name: only null/undefined fall through.
        assert_eq!(machine_label_json(r#"{"id":"abc","name":""}"#), "");
    }

    #[test]
    fn bounded_machines_names_ten_then_counts_the_rest() {
        let devices = |count: usize| {
            Value::Array(
                (0..count)
                    .map(|index| json!({"id": format!("id{index}"), "name": format!("m{index}")}))
                    .collect(),
            )
            .to_string()
        };
        assert_eq!(bounded_machines_json(&devices(0)), "");
        assert_eq!(bounded_machines_json(&devices(2)), "m0, m1");
        assert_eq!(
            bounded_machines_json(&devices(10)),
            "m0, m1, m2, m3, m4, m5, m6, m7, m8, m9"
        );
        assert_eq!(
            bounded_machines_json(&devices(12)),
            "m0, m1, m2, m3, m4, m5, m6, m7, m8, m9, and 2 more"
        );
    }

    #[test]
    fn monitor_aggregate_counts_a_never_probed_target_as_unknown() {
        let targets = json!([
            {"id": "a", "summary": {"upNow": true}},
            {"id": "b", "summary": {"upNow": false}},
            {"id": "c", "summary": {"upNow": null}},
            {"id": "d", "summary": {}}
        ])
        .to_string();
        assert_eq!(
            read(&monitor_aggregate_json(&targets)),
            json!({"total": 4, "up": 1, "down": 1, "unknown": 2})
        );
    }

    #[test]
    fn ops_health_is_never_a_green_default() {
        let health = |text: &str| read(text);
        assert_eq!(
            health(&ops_health_json(false, None)),
            json!({"state": "Unknown", "reason": "ops stream not connected"})
        );
        assert_eq!(
            health(&ops_health_json(true, None)),
            json!({"state": "Unknown", "reason": "machine has not reported source state"})
        );
        assert_eq!(
            health(&ops_health_json(
                true,
                Some(r#"{"device":"up"}"#.into())
            )),
            json!({"state": "Online"})
        );
        assert_eq!(
            health(&ops_health_json(
                true,
                Some(r#"{"device":"down"}"#.into())
            )),
            json!({"state": "Offline", "reason": "machine stopped sending"})
        );
        assert_eq!(
            health(&ops_health_json(
                true,
                Some(r#"{"device":"up","host":"unavailable"}"#.into())
            )),
            json!({"state": "Degraded", "reason": "machine facts unavailable"})
        );
        assert_eq!(
            health(&ops_health_json(
                true,
                Some(r#"{"device":"up","host":"stale"}"#.into())
            )),
            json!({"state": "Degraded", "reason": "machine facts stale"})
        );
        // Local mode has no relay: a down relay beside a live device is not an outage.
        assert_eq!(
            health(&ops_health_json(
                true,
                Some(r#"{"device":"up","relay":"down"}"#.into())
            )),
            json!({"state": "Online"})
        );
        // Offline is decided by the device before the host's staleness is consulted.
        assert_eq!(
            health(&ops_health_json(
                true,
                Some(r#"{"device":"down","host":"stale"}"#.into())
            )),
            json!({"state": "Offline", "reason": "machine stopped sending"})
        );
        assert_eq!(
            health(&ops_health_json(true, Some("{}".into()))),
            json!({"state": "Unknown", "reason": "machine source state unknown"})
        );
    }
}
