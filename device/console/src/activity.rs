//! The live activity in words: one sentence per event.
//!
//! The audit index records codes — a tool name, a status, an error kind — because it is a file a
//! machine reads. A person watching the console needs language, and the wording has to be the
//! console's, not the page's: two pages that say two different things about one call is how a
//! dashboard starts lying. Every event the live stream carries therefore gets its `sentence` here.
//!
//! Nothing in this module invents an event: it describes the call the console just proxied, from
//! that call's own arguments. When a call names no arguments it says less rather than guessing, and
//! when a tool has no template yet it says `Used \`tool.name\`` instead of pretending to know what
//! the tool did.
//!
//! The Ops merge substrate (master §4.3) lives in [`merge`] and is re-exported here, so every
//! `crate::activity::…` path over it still resolves.

use serde_json::{json, Value};

mod merge;

// The merge substrate's paths stay `crate::activity::…`: the re-export is the public surface even
// while a name has no caller outside its own module yet.
#[allow(unused_imports)]
pub(crate) use merge::{
    merge_rows, order_key, sort_merged, DedupKey, MergeOutcome, MergeRow, Provenance, RowSource,
};

mod sentence;

pub(crate) use sentence::describe;

mod detail;

pub(crate) use detail::detail;

/// A human sentence for one stored audit line, when the event's arguments are no longer available.
///
/// The snapshot that opens the live stream comes from the audit file, which never carried bodies, so
/// the sentence is the generic one for that kind. A live event always uses [`describe`] with the
/// call's own arguments instead of this.
pub(crate) fn line_sentence(line: &Value) -> String {
    let kind = line.get("kind").and_then(Value::as_str).unwrap_or("event");
    let tool = line.get("tool").and_then(Value::as_str);
    let status = line.get("status").and_then(Value::as_u64).unwrap_or(0);
    let failed = status >= 400;
    match kind {
        "mcp" => match tool {
            // A stored line has no arguments, so it gets the template's own generic sentence — never
            // the raw tool name, which is the index's language and not a person's.
            Some(tool) if failed => format!("`{tool}` failed"),
            Some(tool) => describe(tool, &Value::Null),
            None if failed => "A tools request failed".to_owned(),
            None => "Listed the machine's tools".to_owned(),
        },
        "grant" => "Issued a grant".to_owned(),
        "token" => "Issued a client token".to_owned(),
        "token_revoke" => "Revoked a client token".to_owned(),
        "register" => "A machine registered".to_owned(),
        "enroll" => "Created an enrollment code".to_owned(),
        // The channel's two boundaries are console facts, not calls; the audit table still draws
        // them, so they get a sentence a person reads rather than the generic operator action.
        "device" => match tool {
            Some(crate::audit::DEVICE_LEFT) => "The channel closed".to_owned(),
            Some(crate::audit::DEVICE_JOINED) => "The channel opened".to_owned(),
            _ => "The channel changed".to_owned(),
        },
        // A failed poll is a row the Activity Table draws; its sentence says who was reading and
        // that the read failed, so a reconnect window does not read as the AI's refusal.
        "poll" => match tool {
            Some(tool) if failed => format!("The console's `{tool}` poll failed"),
            Some(tool) => format!("The console polled `{tool}`"),
            None if failed => "A console poll failed".to_owned(),
            None => "The console polled the machine".to_owned(),
        },
        "denied" => match tool {
            Some(tool) => format!("Refused `{tool}`"),
            None => "Refused a request".to_owned(),
        },
        _ => "An operator action".to_owned(),
    }
}

#[cfg(test)]
mod merge_tests {
    use super::*;

    fn merge_row(source: RowSource, provenance: Provenance, row: Value) -> MergeRow {
        MergeRow {
            source,
            provenance,
            row,
        }
    }

    #[test]
    fn provenance_has_exactly_three_legal_values() {
        for (raw, expected) in [
            ("recorded", Provenance::Recorded),
            ("reported", Provenance::Reported),
            ("relayed", Provenance::Relayed),
        ] {
            assert_eq!(Provenance::parse(raw), Some(expected));
            assert_eq!(Provenance::parse(raw).map(Provenance::as_str), Some(raw));
        }
        for illegal in ["executed", "RECORDED", "recorded ", "", "device", "null"] {
            assert_eq!(Provenance::parse(illegal), None, "illegal label {illegal}");
            assert_eq!(Provenance::from_row(&json!({ "lifecycle": illegal })), None);
        }
        assert_eq!(
            Provenance::from_row(&json!({ "provenance": "relayed" })),
            Some(Provenance::Relayed)
        );
    }

    #[test]
    fn a_call_pair_and_its_console_copy_are_one_row() {
        let begin = json!({
            "v": 1, "seq": 1, "type": "call.started", "at_ms": 10,
            "trace": { "call": "console-c1" }, "payload": { "door": "console" }
        });
        let end = json!({
            "seq": 2, "type": "call.finished", "at_ms": 20,
            "trace": { "call": "console-c1" }, "status": 200,
            "payload": { "ok": true, "duration_ms": 7 }
        });
        let console = json!({
            "ts_ms": 11, "kind": "mcp", "trace": "console-c1",
            "sentence": "Used `host.facts`"
        });
        let outcome = merge_rows(&[
            merge_row(RowSource::DeviceJournal, Provenance::Recorded, begin),
            merge_row(RowSource::DeviceJournal, Provenance::Recorded, end),
            merge_row(RowSource::ConsoleAudit, Provenance::Relayed, console),
        ]);
        assert_eq!(outcome.rows.len(), 1, "one call is one display row");
        assert_eq!(outcome.duplicates, 2);
        assert_eq!(outcome.unmatched_ends, 0);
        assert_eq!(outcome.rejected, 0);
        assert_eq!(outcome.rows[0]["lifecycle"], json!("recorded"));
        assert_eq!(outcome.rows[0]["source"], json!("device_journal"));
        assert_eq!(outcome.rows[0]["payload"]["ok"], json!(true));
        assert_eq!(outcome.rows[0]["payload"]["door"], json!("console"));
        assert_eq!(outcome.rows[0]["sentence"], json!("Used `host.facts`"));
        assert_eq!(outcome.rows[0]["type"], json!("call.started"));
        assert_eq!(
            outcome.rows[0]["seq"],
            json!(1),
            "the begin keeps the row's clock"
        );
    }

    #[test]
    fn an_end_without_a_begin_earns_no_outcome_row() {
        let outcome = merge_rows(&[merge_row(
            RowSource::DeviceJournal,
            Provenance::Recorded,
            json!({ "seq": 4, "type": "call.finished", "trace": { "call": "c4" } }),
        )]);
        assert!(outcome.rows.is_empty());
        assert_eq!(outcome.unmatched_ends, 1);
    }

    #[test]
    fn boot_seq_dedups_within_a_source() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::DeviceAudit,
                Provenance::Recorded,
                json!({
                    "boot": "b1", "seq": 7, "type": "StdoutChunk", "offset": 1
                }),
            ),
            merge_row(
                RowSource::DeviceAudit,
                Provenance::Recorded,
                json!({
                    "boot": "b1", "seq": 7, "type": "StdoutChunk", "note": "same source"
                }),
            ),
            merge_row(
                RowSource::ConsoleAudit,
                Provenance::Relayed,
                json!({
                    "boot": "b1", "seq": 7, "type": "StdoutChunk", "sentence": "Console copy"
                }),
            ),
            merge_row(
                RowSource::DeviceAudit,
                Provenance::Recorded,
                json!({
                    "boot": "b2", "seq": 7, "type": "StdoutChunk", "offset": 2
                }),
            ),
        ]);
        assert_eq!(
            outcome.rows.len(),
            3,
            "master §4.3 keys on <source>:<boot>:<seq>: a boot change or a different source is a different row"
        );
        assert_eq!(outcome.duplicates, 1);
        assert_eq!(outcome.rows[0]["note"], json!("same source"));
        assert_eq!(outcome.rows[0]["lifecycle"], json!("recorded"));
        assert_eq!(outcome.rows[1]["sentence"], json!("Console copy"));
        assert_eq!(outcome.rows[2]["boot"], json!("b2"));
    }

    #[test]
    fn illegal_provenance_and_keyless_rows_are_rejected_not_padded() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::ConsoleAudit,
                Provenance::Relayed,
                json!({ "trace": { "call": "c1" }, "lifecycle": "executed" }),
            ),
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "type": "Metric", "payload": {} }),
            ),
        ]);
        assert!(outcome.rows.is_empty());
        assert_eq!(outcome.rejected, 2);
    }

    #[test]
    fn no_row_is_invented_by_a_merge() {
        let inputs = [
            json!({ "seq": 1, "type": "call.started", "trace": { "call": "c1" }, "marker": "a" }),
            json!({ "seq": 2, "type": "call.finished", "trace": { "call": "c1" }, "marker": "b" }),
            json!({ "seq": 3, "type": "Metric", "marker": "c" }),
        ];
        let outcome = merge_rows(
            &inputs
                .iter()
                .map(|row| merge_row(RowSource::DeviceJournal, Provenance::Recorded, row.clone()))
                .collect::<Vec<_>>(),
        );
        let markers: Vec<&str> = inputs
            .iter()
            .map(|input| input["marker"].as_str().expect("a real row has a marker"))
            .collect();
        let kinds: Vec<&str> = inputs
            .iter()
            .map(|input| input["type"].as_str().expect("a real row has a kind"))
            .collect();
        for row in &outcome.rows {
            // A collapsed row may carry the begin's kind and the end's marker: every field still
            // comes from a real input, and no output row corresponds to a fabricated event.
            assert!(markers.contains(&row["marker"].as_str().expect("a real marker")));
            assert!(kinds.contains(&row["type"].as_str().expect("a real kind")));
        }
        assert_eq!(
            outcome.rows.len(),
            2,
            "the call pair collapsed; the metric stayed"
        );
    }

    #[test]
    fn source_rank_beats_clock_skew_and_seq_ties_use_the_clock() {
        let mut rows = vec![
            json!({ "source": "console_audit", "seq": 1, "at_ms": 100, "id": "console" }),
            json!({ "source": "device_journal", "seq": 2, "at_ms": 9_000, "id": "dev2" }),
            json!({ "source": "device_journal", "seq": 1, "at_ms": 9_001, "id": "dev1" }),
            json!({ "source": "device_journal", "seq": 3, "at_ms": 900, "id": "late" }),
            json!({ "source": "device_journal", "seq": 3, "at_ms": 100, "id": "early" }),
        ];
        sort_merged(&mut rows);
        let ids: Vec<&str> = rows.iter().map(|row| row["id"].as_str().unwrap()).collect();
        assert_eq!(
            ids,
            vec!["dev1", "dev2", "early", "late", "console"],
            "seq orders one source, an equal seq uses that source's clock, and a skewed console clock never reorders"
        );
    }

    #[test]
    fn an_id_alone_collapses_its_begin_and_late_end() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "id": "e1", "kind": "TxnBegin", "at_ms": 1, "purpose": "work" }),
            ),
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "id": "e1", "kind": "TxnEnd", "at_ms": 2, "status": "ok" }),
            ),
        ]);
        assert_eq!(outcome.rows.len(), 1, "master §4.1 id is the collapse key");
        assert_eq!(outcome.unmatched_ends, 0);
        assert_eq!(outcome.rows[0]["kind"], json!("TxnBegin"));
        assert_eq!(outcome.rows[0]["status"], json!("ok"));
    }

    #[test]
    fn recorded_beats_a_later_relayed_copy_for_truth() {
        let outcome = merge_rows(&[
            merge_row(
                RowSource::ConsoleAudit,
                Provenance::Relayed,
                json!({ "trace": { "call": "c1" }, "seq": 10, "sentence": "console copy" }),
            ),
            merge_row(
                RowSource::DeviceJournal,
                Provenance::Recorded,
                json!({ "trace": { "call": "c1" }, "seq": 2, "payload": { "ok": true } }),
            ),
        ]);
        assert_eq!(outcome.rows.len(), 1);
        assert_eq!(outcome.duplicates, 1);
        assert_eq!(outcome.rows[0]["lifecycle"], json!("recorded"));
        assert_eq!(outcome.rows[0]["payload"]["ok"], json!(true));
        assert_eq!(
            outcome.rows[0]["sentence"],
            json!("console copy"),
            "the losing copy enriches the winning row without adding one"
        );
    }
}
