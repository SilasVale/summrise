use serde_json::{json, Value};
use wasm_bindgen::prelude::*;

use crate::{js_truthy_value, json_field, line_field, parse_line_array, short_id, to_json_string};

// ── The fleet's plan and day (the remaining pure decisions of fleetRecord.ts) ────────────────
//
// Which machines a fleet window asks (online split at the cap), the sum of their direct calls,
// and the two sentences that say what the fan-out did and did not read. The shell keeps the
// public signatures, the types and `FLEET_MACHINES` (handed in as `cap`), and the helpers the
// unported rows code still reads; the decisions themselves — including which answers count as
// answered, journal-less or missing — are made here over the JSON shapes the shell stringifies.

/// What a machine is called: its fleet name when it has one, else its id's short form.
fn fleet_label(device: &Value) -> String {
    match device.get("name") {
        Some(Value::String(name)) => name.clone(),
        _ => short_id(device.get("id").and_then(Value::as_str).unwrap_or("")),
    }
}

/// One read's page or day answer, by door name: the `answer` field or `null` when absent.
fn fleet_answer<'a>(read: &'a Value, door: &str) -> Option<&'a Value> {
    let answer = read.get(door).and_then(|half| half.get("answer"))?;
    if answer.is_null() {
        None
    } else {
        Some(answer)
    }
}

/// Whether an answer is one the page can draw: offered, not `unknown`, with a journal.
fn fleet_answer_usable(answer: Option<&Value>) -> bool {
    answer.is_some_and(|answer| {
        !js_truthy_value(json_field(answer, "unknown"))
            && js_truthy_value(json_field(answer, "journal"))
    })
}

fn fleet_page_answered(read: &Value) -> bool {
    fleet_answer_usable(fleet_answer(read, "page"))
}

fn fleet_day_answered(read: &Value) -> bool {
    fleet_answer_usable(fleet_answer(read, "day"))
}

/// Whether either answer says the machine keeps no journal at all: a fact, and a complete day.
fn fleet_journal_less(read: &Value) -> bool {
    let says_no = |door: &str| {
        fleet_answer(read, door).is_some_and(|answer| {
            !js_truthy_value(json_field(answer, "unknown"))
                && !js_truthy_value(json_field(answer, "journal"))
        })
    };
    says_no("page") || says_no("day")
}

/// Why a machine's direct calls are missing from the day, or `null` when they are counted.
fn fleet_day_missing(read: &Value) -> Option<&'static str> {
    if fleet_day_answered(read) || fleet_journal_less(read) {
        return None;
    }
    match read
        .get("day")
        .and_then(|day| day.get("state"))
        .and_then(Value::as_str)
    {
        Some("failed") => Some("did not answer"),
        Some("read") => Some("does not offer its journal"),
        _ => None,
    }
}

/// The fields of a plan object (`asked`/`beyond`/`offline`), each empty when absent or malformed.
fn fleet_plan_parts(plan: &Value) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
    let part = |key: &str| match plan.get(key) {
        Some(Value::Array(items)) => items.clone(),
        _ => Vec::new(),
    };
    (part("asked"), part("beyond"), part("offline"))
}

/// How many machines' direct calls the fleet's day does not hold.
fn fleet_not_counted(reads: &[Value], plan: &Value) -> usize {
    let (asked, beyond, offline) = fleet_plan_parts(plan);
    let missing = asked.iter().filter(|device| {
        let read = reads.iter().find(|entry| {
            line_field(entry.get("device").unwrap_or(&Value::Null), "id")
                == line_field(device, "id")
                && line_field(device, "id").is_some()
        });
        match read {
            None => true,
            Some(read) => !(fleet_day_answered(read) || fleet_journal_less(read)),
        }
    });
    missing.count() + beyond.len() + offline.len()
}

/// Up to three names, then a count: a footer line must stay one line.
fn fleet_list_names(names: &[String]) -> String {
    if names.len() <= 3 {
        names.join(", ")
    } else {
        format!("{} and {} more", names[..3].join(", "), names.len() - 3)
    }
}

/// The machines a fleet window asks (online, in fleet order, at most `cap`), the online ones
/// the cap left out, and the offline ones.
fn fleet_plan(devices: &[Value], cap: usize) -> Value {
    let online: Vec<Value> = devices
        .iter()
        .filter(|device| js_truthy_value(json_field(device, "online")))
        .cloned()
        .collect();
    let offline: Vec<Value> = devices
        .iter()
        .filter(|device| !js_truthy_value(json_field(device, "online")))
        .cloned()
        .collect();
    json!({
        "asked": online.iter().take(cap).cloned().collect::<Vec<Value>>(),
        "beyond": online.iter().skip(cap).cloned().collect::<Vec<Value>>(),
        "offline": offline,
    })
}

/// The fleet's day as the answered machines counted it, or `None` when no machine answered.
fn fleet_day(reads: &[Value], plan: &Value) -> Option<Value> {
    let answered: Vec<&Value> = reads
        .iter()
        .filter(|read| fleet_day_answered(read))
        .collect();
    if answered.is_empty() {
        return None;
    }
    let (mut calls, mut failed, mut more) = (0.0f64, 0.0f64, false);
    for read in &answered {
        let answer = fleet_answer(read, "day")?;
        let loopback = answer.get("calls").and_then(|calls| calls.get("loopback"));
        calls += loopback
            .and_then(|bucket| bucket.get("calls"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        failed += loopback
            .and_then(|bucket| bucket.get("failed"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        more = more || js_truthy_value(json_field(answer, "more"));
    }
    Some(json!({
        "calls": calls,
        "failed": failed,
        "more": more,
        "unread": fleet_not_counted(reads, plan),
    }))
}

/// The header's note when the fleet's day is not the whole day, or `None` while a read the
/// page started is still out and when every asked machine is counted.
fn fleet_day_note(reads: &[Value], plan: &Value) -> Option<String> {
    let reading = |read: &Value, door: &str| {
        read.get(door)
            .and_then(|half| half.get("state"))
            .and_then(Value::as_str)
            == Some("reading")
    };
    if reads
        .iter()
        .any(|read| reading(read, "day") || reading(read, "page"))
    {
        return None;
    }
    let (asked, beyond, offline) = fleet_plan_parts(plan);
    let mut missing: Vec<String> = Vec::new();
    for device in &asked {
        let read = reads.iter().find(|entry| {
            line_field(entry.get("device").unwrap_or(&Value::Null), "id")
                == line_field(device, "id")
                && line_field(device, "id").is_some()
        });
        let why = match read {
            None => Some("did not answer"),
            Some(read) => fleet_day_missing(read),
        };
        if let Some(why) = why {
            missing.push(format!("{} ({})", fleet_label(device), why));
        }
    }
    for device in &offline {
        missing.push(format!("{} (offline)", fleet_label(device)));
    }
    for device in &beyond {
        missing.push(format!("{} (not asked)", fleet_label(device)));
    }
    if missing.is_empty() {
        return None;
    }
    if asked.is_empty() && !offline.is_empty() {
        return Some(
            "The direct calls were not counted: no machine in this fleet is online.".to_string(),
        );
    }
    let machines = if missing.len() == 1 {
        "1 machine".to_string()
    } else {
        format!("{} machines", missing.len())
    };
    Some(format!(
        "The direct calls of {} were not counted: {}.",
        machines,
        fleet_list_names(&missing)
    ))
}

/// The footer's line for a fleet window, or `None` when there is nothing to say.
fn fleet_sentence(reads: &[Value], plan: &Value, contributed: usize, cap: usize) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if contributed > 0 {
        let verb = if contributed == 1 { "is" } else { "are" };
        parts.push(format!(
            "{} of these calls {} on the machines' records, not this console's.",
            contributed, verb
        ));
    }
    let (_, beyond, offline) = fleet_plan_parts(plan);
    let mut unread: Vec<String> = Vec::new();
    for read in reads {
        let state = read
            .get("page")
            .and_then(|page| page.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("");
        if state == "reading" || state == "idle" {
            continue;
        }
        if fleet_page_answered(read) || fleet_journal_less(read) {
            continue;
        }
        let reason = if state == "failed" {
            "did not answer"
        } else {
            "does not offer its journal"
        };
        let device = read.get("device").unwrap_or(&Value::Null);
        unread.push(format!("{} ({})", fleet_label(device), reason));
    }
    for device in &offline {
        unread.push(format!("{} (offline)", fleet_label(device)));
    }
    if !unread.is_empty() {
        let machines = if unread.len() == 1 {
            "1 machine".to_string()
        } else {
            format!("{} machines", unread.len())
        };
        parts.push(format!(
            "The journal of {} was not read: {}.",
            machines,
            fleet_list_names(&unread)
        ));
    }
    if !beyond.is_empty() {
        let machines = if beyond.len() == 1 {
            "1 more machine was".to_string()
        } else {
            format!("{} more machines were", beyond.len())
        };
        parts.push(format!(
            "{} not asked (the page reads at most {}).",
            machines, cap
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

/// The fleet plan as JSON (`asked`/`beyond`/`offline` device arrays), at most `cap` asked.
#[wasm_bindgen]
pub fn fleet_plan_json(devices_json: &str, cap: usize) -> String {
    let devices = parse_line_array(devices_json);
    to_json_string(&fleet_plan(&devices, cap))
}

/// The fleet's day as JSON, or `null` when no machine answered.
#[wasm_bindgen]
pub fn fleet_day_json(reads_json: &str, plan_json: &str) -> String {
    let reads = parse_line_array(reads_json);
    let plan: Value = serde_json::from_str(plan_json).unwrap_or(Value::Null);
    to_json_string(&serde_json::to_value(fleet_day(&reads, &plan)).unwrap_or(Value::Null))
}

/// The day's missing-machines note as a JSON string, or `null` when there is nothing to say.
#[wasm_bindgen]
pub fn fleet_day_note_json(reads_json: &str, plan_json: &str) -> String {
    let reads = parse_line_array(reads_json);
    let plan: Value = serde_json::from_str(plan_json).unwrap_or(Value::Null);
    to_json_string(&json!(fleet_day_note(&reads, &plan)))
}

/// The footer's fleet sentence as a JSON string, or `null` when there is nothing to say.
#[wasm_bindgen]
pub fn fleet_sentence_json(
    reads_json: &str,
    plan_json: &str,
    contributed: usize,
    cap: usize,
) -> String {
    let reads = parse_line_array(reads_json);
    let plan: Value = serde_json::from_str(plan_json).unwrap_or(Value::Null);
    to_json_string(&json!(fleet_sentence(&reads, &plan, contributed, cap)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Fleet plan and day ───────────────────────────────────────────────────────────────────
    //
    // The same tables the TS dual-run (`fleetRecordWasm.test.ts`) drives through the wasm
    // boundary and the verbatim pre-migration oracle: same splits, sums and sentences.

    fn fleet_dev(id: &str, name: Option<&str>, online: bool) -> Value {
        json!({ "id": id, "name": name, "online": online, "version": null, "last_seen_ms": null })
    }

    fn fleet_page_answer(journal: bool, unknown: bool) -> Value {
        json!({ "device": "A", "journal": journal, "oldest_seq": 1, "last_seq": 10,
                "rows": [], "more": false, "read_at_ms": 1, "unknown": unknown })
    }

    fn fleet_day_answer(
        calls: f64,
        failed: f64,
        more: bool,
        journal: bool,
        unknown: bool,
    ) -> Value {
        json!({ "device": "A", "journal": journal, "day_start_ms": 1_000, "day_end_ms": 2_000,
                "oldest_seq": 1, "last_seq": 10, "scanned": 5, "more": more,
                "calls": { "console": { "calls": 0, "failed": 0 }, "panel": { "calls": 0, "failed": 0 },
                           "mesh": { "calls": 0, "failed": 0 },
                           "loopback": { "calls": calls, "failed": failed },
                           "unknown": { "calls": 0, "failed": 0 } },
                "read_at_ms": 1, "unknown": unknown })
    }

    fn fleet_read(
        device: &Value,
        page_state: &str,
        page_answer: Option<Value>,
        day_state: &str,
        day_answer: Option<Value>,
    ) -> Value {
        json!({ "device": device,
                "page": { "state": page_state, "answer": page_answer, "error": null },
                "day": { "state": day_state, "answer": day_answer, "error": null } })
    }

    fn fleet_good_read(device: &Value) -> Value {
        fleet_read(
            device,
            "read",
            Some(fleet_page_answer(true, false)),
            "read",
            Some(fleet_day_answer(0.0, 0.0, false, true, false)),
        )
    }

    #[test]
    fn fleet_plan_splits_online_at_the_cap() {
        let devices: Vec<Value> = (0..10)
            .map(|i| fleet_dev(&format!("D{}", i), None, true))
            .collect();
        let plan = fleet_plan(&devices, 8);
        let ids = |key: &str| {
            plan[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["id"].as_str().unwrap().to_string())
                .collect::<Vec<String>>()
        };
        assert_eq!(
            ids("asked"),
            (0..8).map(|i| format!("D{}", i)).collect::<Vec<String>>()
        );
        assert_eq!(ids("beyond"), vec!["D8".to_string(), "D9".to_string()]);
        assert!(ids("offline").is_empty());

        // Exactly at the cap: nobody is beyond.
        let eight: Vec<Value> = (0..8)
            .map(|i| fleet_dev(&format!("D{}", i), None, true))
            .collect();
        assert_eq!(fleet_plan(&eight, 8)["beyond"], json!([]));

        // Offline machines are their own fact, in fleet order, whatever the cap does.
        let mixed = vec![
            fleet_dev("A", None, true),
            fleet_dev("B", None, false),
            fleet_dev("C", None, true),
        ];
        let plan = fleet_plan(&mixed, 8);
        assert_eq!(plan["asked"].as_array().unwrap().len(), 2);
        assert_eq!(plan["offline"][0]["id"], json!("B"));
        assert_eq!(
            fleet_plan(&[], 8),
            json!({ "asked": [], "beyond": [], "offline": [] })
        );
    }

    #[test]
    fn fleet_day_sums_the_answered_loopback_bucket_only() {
        let a = fleet_dev("A", None, true);
        let b = fleet_dev("B", None, true);
        let mut a_day = fleet_day_answer(2.0, 1.0, false, true, false);
        a_day["calls"]["console"] = json!({ "calls": 7, "failed": 3 });
        let reads = vec![
            fleet_read(
                &a,
                "read",
                Some(fleet_page_answer(true, false)),
                "read",
                Some(a_day),
            ),
            fleet_read(
                &b,
                "read",
                Some(fleet_page_answer(true, false)),
                "read",
                Some(fleet_day_answer(3.0, 0.0, false, true, false)),
            ),
        ];
        let plan = fleet_plan(&[a, b], 8);
        assert_eq!(
            fleet_day(&reads, &plan),
            Some(json!({ "calls": 5.0, "failed": 1.0, "more": false, "unread": 0 }))
        );
    }

    #[test]
    fn fleet_day_counts_every_kind_of_machine_it_could_not_ask() {
        let a = fleet_dev("A", None, true);
        let b = fleet_dev("B", None, true);
        let c = fleet_dev("C", None, false);
        let reads = vec![
            fleet_read(
                &a,
                "read",
                Some(fleet_page_answer(true, false)),
                "read",
                Some(fleet_day_answer(1.0, 0.0, true, true, false)),
            ),
            fleet_read(
                &b,
                "read",
                Some(fleet_page_answer(true, false)),
                "failed",
                None,
            ),
        ];
        let plan = fleet_plan(&[a, b, c], 8);
        assert_eq!(
            fleet_day(&reads, &plan),
            Some(json!({ "calls": 1.0, "failed": 0.0, "more": true, "unread": 2 }))
        );
    }

    #[test]
    fn fleet_day_takes_a_journal_less_machine_from_either_answer() {
        let a = fleet_dev("A", None, true);
        let b = fleet_dev("B", None, true);
        // The page said B keeps no journal; its failed day read is complete, not missing.
        let reads = vec![
            fleet_good_read(&a),
            fleet_read(
                &b,
                "read",
                Some(fleet_page_answer(false, false)),
                "failed",
                None,
            ),
        ];
        let plan = fleet_plan(&[a.clone(), b.clone()], 8);
        assert_eq!(
            fleet_day(&reads, &plan),
            Some(json!({ "calls": 0.0, "failed": 0.0, "more": false, "unread": 0 }))
        );
        // And from the day answer alone.
        let reads = vec![
            fleet_read(
                &a,
                "read",
                Some(fleet_page_answer(true, false)),
                "read",
                Some(fleet_day_answer(2.0, 0.0, false, true, false)),
            ),
            fleet_read(
                &b,
                "read",
                Some(fleet_page_answer(true, false)),
                "read",
                Some(fleet_day_answer(0.0, 0.0, false, false, false)),
            ),
        ];
        assert_eq!(fleet_day(&reads, &plan).unwrap()["unread"], json!(0));
    }

    #[test]
    fn fleet_day_reading_keeps_its_answer_and_no_answer_yet_is_a_floor() {
        let a = fleet_dev("A", None, true);
        let b = fleet_dev("B", None, true);
        let c = fleet_dev("C", None, false);
        let reads = vec![
            fleet_read(
                &a,
                "read",
                Some(fleet_page_answer(true, false)),
                "reading",
                Some(fleet_day_answer(2.0, 0.0, false, true, false)),
            ),
            fleet_read(
                &b,
                "read",
                Some(fleet_page_answer(true, false)),
                "reading",
                None,
            ),
        ];
        let plan = fleet_plan(&[a, b, c], 8);
        assert_eq!(
            fleet_day(&reads, &plan),
            Some(json!({ "calls": 2.0, "failed": 0.0, "more": false, "unread": 2 }))
        );
        // No machine answered at all: no number to print.
        let failed = vec![fleet_read(
            &fleet_dev("A", None, true),
            "read",
            Some(fleet_page_answer(true, false)),
            "failed",
            None,
        )];
        let plan = fleet_plan(
            &[fleet_dev("A", None, true), fleet_dev("B", None, false)],
            8,
        );
        assert_eq!(fleet_day(&failed, &plan), None);
    }

    #[test]
    fn fleet_day_note_names_the_missing_and_stays_silent_while_reading() {
        let a = fleet_dev("A", Some("DESKTOP-A"), true);
        let b = fleet_dev("B", Some("DESKTOP-B"), true);
        let c = fleet_dev("C", Some("DESKTOP-C"), false);
        let reads = vec![
            fleet_good_read(&a),
            fleet_read(
                &b,
                "read",
                Some(fleet_page_answer(true, false)),
                "failed",
                None,
            ),
        ];
        let plan = fleet_plan(&[a.clone(), b.clone(), c], 8);
        assert_eq!(
            fleet_day_note(&reads, &plan).as_deref(),
            Some("The direct calls of 2 machines were not counted: DESKTOP-B (did not answer), DESKTOP-C (offline).")
        );

        // An `unknown` day is the machine not offering its journal.
        let reads = vec![fleet_read(
            &a,
            "read",
            Some(fleet_page_answer(true, false)),
            "read",
            Some(fleet_day_answer(0.0, 0.0, false, true, true)),
        )];
        let plan = fleet_plan(&[a.clone()], 8);
        assert_eq!(
            fleet_day_note(&reads, &plan).as_deref(),
            Some("The direct calls of 1 machine were not counted: DESKTOP-A (does not offer its journal).")
        );

        // Every machine counted, and a read still out, are both silent.
        assert_eq!(fleet_day_note(&[fleet_good_read(&a)], &plan), None);
        let reading = vec![fleet_read(
            &a,
            "read",
            Some(fleet_page_answer(true, false)),
            "reading",
            None,
        )];
        assert_eq!(fleet_day_note(&reading, &plan), None);
        let page_reading = vec![fleet_read(&a, "reading", None, "failed", None)];
        assert_eq!(fleet_day_note(&page_reading, &plan), None);

        // No online machine at all, and the empty fleet.
        let offline_plan = fleet_plan(
            &[fleet_dev("A", None, false), fleet_dev("B", None, false)],
            8,
        );
        assert_eq!(
            fleet_day_note(&[], &offline_plan).as_deref(),
            Some("The direct calls were not counted: no machine in this fleet is online.")
        );
        assert_eq!(fleet_day_note(&[], &fleet_plan(&[], 8)), None);

        // More than three missing: three names, then a count.
        let fleet = vec![
            fleet_dev("A", Some("DESKTOP-A"), true),
            fleet_dev("B", Some("DESKTOP-B"), false),
            fleet_dev("C", Some("DESKTOP-C"), false),
            fleet_dev("D", Some("DESKTOP-D"), false),
            fleet_dev("E", Some("DESKTOP-E"), false),
        ];
        let reads = vec![fleet_read(
            &fleet[0],
            "read",
            Some(fleet_page_answer(true, false)),
            "failed",
            None,
        )];
        let plan = fleet_plan(&fleet, 8);
        assert_eq!(
            fleet_day_note(&reads, &plan).as_deref(),
            Some("The direct calls of 5 machines were not counted: DESKTOP-A (did not answer), DESKTOP-B (offline), DESKTOP-C (offline) and 2 more.")
        );
    }

    #[test]
    fn fleet_sentence_names_what_the_fan_out_did_not_read() {
        let a = fleet_dev("A", None, true);
        let b = fleet_dev("B", None, true);
        let plan = fleet_plan(&[a.clone(), b.clone()], 8);
        let reads = vec![fleet_good_read(&a), fleet_good_read(&b)];
        assert_eq!(
            fleet_sentence(&reads, &plan, 7, 8).as_deref(),
            Some("7 of these calls are on the machines' records, not this console's.")
        );
        assert_eq!(
            fleet_sentence(&reads, &plan, 1, 8).as_deref(),
            Some("1 of these calls is on the machines' records, not this console's.")
        );
        assert_eq!(fleet_sentence(&reads, &plan, 0, 8), None);

        // Failed and `unknown` pages, and the machines beyond the cap.
        let devices: Vec<Value> = (0..10)
            .map(|i| fleet_dev(&format!("D{}", i), Some(&format!("DESKTOP-{}", i)), true))
            .collect();
        let plan = fleet_plan(&devices, 8);
        let reads = vec![
            fleet_read(
                &devices[0],
                "failed",
                None,
                "read",
                Some(fleet_day_answer(0.0, 0.0, false, true, false)),
            ),
            fleet_read(
                &devices[2],
                "read",
                Some(fleet_page_answer(true, true)),
                "read",
                Some(fleet_day_answer(0.0, 0.0, false, true, false)),
            ),
            fleet_good_read(&devices[8]),
        ];
        assert_eq!(
            fleet_sentence(&reads, &plan, 0, 8).as_deref(),
            Some("The journal of 2 machines was not read: DESKTOP-0 (did not answer), DESKTOP-2 (does not offer its journal). 2 more machines were not asked (the page reads at most 8).")
        );

        // Four offline machines: three names, then a count.
        let fleet = vec![
            fleet_dev("A", Some("DESKTOP-A"), true),
            fleet_dev("B", Some("DESKTOP-B"), false),
            fleet_dev("C", Some("DESKTOP-C"), false),
            fleet_dev("D", Some("DESKTOP-D"), false),
            fleet_dev("E", Some("DESKTOP-E"), false),
        ];
        let plan = fleet_plan(&fleet, 8);
        assert_eq!(
            fleet_sentence(&[fleet_good_read(&fleet[0])], &plan, 0, 8).as_deref(),
            Some("The journal of 4 machines was not read: DESKTOP-B (offline), DESKTOP-C (offline), DESKTOP-D (offline) and 1 more.")
        );

        // A read in flight or not yet started is not named; exactly one beyond the cap is singular.
        let a = fleet_dev("A", None, true);
        let b = fleet_dev("B", None, true);
        let plan = fleet_plan(&[a.clone(), b.clone()], 8);
        let reads = vec![
            fleet_good_read(&a),
            fleet_read(
                &b,
                "reading",
                None,
                "read",
                Some(fleet_day_answer(0.0, 0.0, false, true, false)),
            ),
        ];
        assert_eq!(fleet_sentence(&reads, &plan, 0, 8), None);
        let reads = vec![
            fleet_good_read(&a),
            fleet_read(&b, "idle", None, "idle", None),
        ];
        assert_eq!(fleet_sentence(&reads, &plan, 0, 8), None);

        let nine: Vec<Value> = (0..9)
            .map(|i| fleet_dev(&format!("D{}", i), None, true))
            .collect();
        let plan = fleet_plan(&nine, 8);
        assert_eq!(
            fleet_sentence(&[], &plan, 0, 8).as_deref(),
            Some("1 more machine was not asked (the page reads at most 8).")
        );
    }

    #[test]
    fn fleet_plan_family_json_boundaries_fail_closed() {
        assert_eq!(
            fleet_plan_json("not json", 8),
            "{\"asked\":[],\"beyond\":[],\"offline\":[]}"
        );
        assert_eq!(fleet_day_json("not json", "not json"), "null");
        assert_eq!(fleet_day_note_json("not json", "not json"), "null");
        assert_eq!(fleet_sentence_json("not json", "not json", 0, 8), "null");
    }
}
