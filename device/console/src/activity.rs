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

/// The longest piece of caller data quoted into a sentence.
const EXCERPT: usize = 64;

/// A short, single-line excerpt of caller data: no newlines, no control characters, bounded.
fn excerpt(text: &str) -> String {
    let flat: String = text
        .chars()
        .map(|character| {
            if character.is_control() || character == '\n' || character == '\r' {
                ' '
            } else {
                character
            }
        })
        .collect();
    let trimmed = flat.trim();
    if trimmed.chars().count() <= EXCERPT {
        return trimmed.to_owned();
    }
    let cut: String = trimmed.chars().take(EXCERPT - 1).collect();
    format!("{cut}…")
}

/// Human bytes: `12 B`, `1.2 kB`, `3.4 MB`.
fn bytes(count: u64) -> String {
    if count < 1_000 {
        format!("{count} B")
    } else if count < 1_000_000 {
        format!("{:.1} kB", count as f64 / 1_000.0)
    } else {
        format!("{:.1} MB", count as f64 / 1_000_000.0)
    }
}

/// Whether a raw write carries text a person typed, judged before [`excerpt`] flattens it.
///
/// xterm sends the terminal's own reports through `onData` — `ESC[I` when the tab gains focus,
/// `ESC[O` when it loses it — and the cursor and function keys are escape sequences too. The
/// session must receive them (that is the terminal's job), but they are not keys a person typed. A
/// sequence's final byte is printable (`I`, `O`, `A`), so the sequence has to be removed whole
/// before asking whether the write has text at all; otherwise `ESC[I` reads as the keys `[I`. A
/// space is a keystroke; only control bytes without a printable remainder are not.
fn carries_typed_text(raw: &str) -> bool {
    let mut rest = raw;
    while let Some(character) = rest.chars().next() {
        if character == '\x1b' {
            rest = skip_escape(&rest[1..]);
        } else if character.is_control() {
            rest = &rest[character.len_utf8()..];
        } else {
            return true;
        }
    }
    false
}

/// Skips one escape sequence, given the text after its ESC.
///
/// The grammar is the input half of ANSI — CSI, SS3, OSC, the other string controls, and the
/// two-byte escapes — the same sequences the page's `typedText` removes.
fn skip_escape(rest: &str) -> &str {
    match rest.chars().next() {
        // CSI: parameter bytes 0x30–0x3f, intermediates 0x20–0x2f, then one final byte 0x40–0x7e.
        Some('[') => {
            let body = skip_bytes(&rest[1..], |byte| (0x30..=0x3f).contains(&byte));
            let body = skip_bytes(body, |byte| (0x20..=0x2f).contains(&byte));
            match body.as_bytes().first() {
                Some(&final_byte) if (0x40..=0x7e).contains(&final_byte) => &body[1..],
                // Without its final byte this is not a sequence the page would swallow whole
                // either: only the `ESC[` goes, and the bytes after it are read as text.
                _ => &rest[1..],
            }
        }
        // SS3: one final byte, used by the application cursor and function keys.
        Some('O') => match rest.as_bytes().get(1) {
            Some(&final_byte) if (0x40..=0x7e).contains(&final_byte) => &rest[2..],
            _ => &rest[1..],
        },
        // OSC ends at BEL or ST; the other string controls (DCS, SOS, PM, APC) end at ST.
        Some(']') => skip_osc(&rest[1..]),
        Some('P' | 'X' | '^' | '_') => skip_control_string(&rest[1..]),
        // Any other escape: optional intermediates, then one optional final byte. A character
        // outside both ranges (a multi-byte one, say) stays and is read as text.
        Some(_) => {
            let body = skip_bytes(rest, |byte| (0x20..=0x2f).contains(&byte));
            match body.as_bytes().first() {
                Some(&final_byte) if (0x40..=0x7e).contains(&final_byte) => &body[1..],
                _ => body,
            }
        }
        None => rest,
    }
}

/// Skips the run of ASCII bytes `allowed` accepts; the run always ends on a character boundary.
fn skip_bytes(rest: &str, allowed: impl Fn(u8) -> bool) -> &str {
    let count = rest
        .as_bytes()
        .iter()
        .take_while(|&&byte| allowed(byte))
        .count();
    &rest[count..]
}

/// An OSC payload runs to BEL or ST; an ESC that starts no ST is left for the next sequence.
fn skip_osc(rest: &str) -> &str {
    let end = rest.find(['\x07', '\x1b']).unwrap_or(rest.len());
    let tail = &rest[end..];
    if let Some(after) = tail.strip_prefix('\x07') {
        after
    } else {
        tail.strip_prefix("\x1b\\").unwrap_or(tail)
    }
}

/// A DCS/SOS/PM/APC payload runs to ST; an unterminated one takes the rest of the write.
fn skip_control_string(rest: &str) -> &str {
    match rest.find('\x1b') {
        Some(index) => {
            let tail = &rest[index..];
            tail.strip_prefix("\x1b\\").unwrap_or(tail)
        }
        None => "",
    }
}

/// The evidence for one call: the few facts the page can show when a row is opened.
///
/// Only what the caller themselves sent, bounded and flattened — never the device's whole answer.
/// A tool with nothing worth showing returns `None` rather than an empty object, so the page can say
/// "this row has no evidence" instead of drawing an empty panel.
pub(crate) fn detail(tool: &str, arguments: &Value) -> Option<Value> {
    let text = |key: &str| {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(excerpt)
    };
    let mut out = serde_json::Map::new();
    match tool {
        "runs.exec" => {
            if let Some(command) = text("command") {
                out.insert("command".to_owned(), json!(command));
            }
            let args: Vec<String> = arguments
                .get("args")
                .and_then(Value::as_array)
                .map(|list| list.iter().filter_map(Value::as_str).map(excerpt).collect())
                .unwrap_or_default();
            if !args.is_empty() {
                out.insert("args".to_owned(), json!(args));
            }
            if let Some(timeout) = arguments.get("timeout_ms").and_then(Value::as_u64) {
                out.insert("timeout_ms".to_owned(), json!(timeout));
            }
        }
        "files.read" | "files.write" | "files.list" | "files.mkdir" => {
            if let Some(path) = text("path") {
                out.insert("path".to_owned(), json!(path));
            }
            if let Some(content) = arguments.get("content").and_then(Value::as_str) {
                out.insert("bytes".to_owned(), json!(content.len()));
            }
        }
        "terminal.create" => {
            if let Some(shell) = text("shell") {
                out.insert("shell".to_owned(), json!(shell));
            }
        }
        "terminal.write" => {
            if let Some(id) = text("id") {
                out.insert("session".to_owned(), json!(id));
            }
            // The raw write decides whether there was a keystroke; sanitizing first would turn
            // `ESC[I` into `[I` and record a focus report as typed text. The session stays.
            if let Some(raw) = arguments
                .get("data")
                .and_then(Value::as_str)
                .filter(|raw| carries_typed_text(raw))
            {
                out.insert("input".to_owned(), json!(excerpt(raw)));
            }
        }
        "terminal.read" | "terminal.resize" | "terminal.close" => {
            if let Some(id) = text("id") {
                out.insert("session".to_owned(), json!(id));
            }
        }
        "terminal.goal" => {
            if let Some(id) = text("id") {
                out.insert("session".to_owned(), json!(id));
            }
        }
        "txn.begin" => {
            if let Some(session) = text("session") {
                out.insert("session".to_owned(), json!(session));
            }
        }
        "browser.open" | "browser.navigate" => {
            if let Some(url) = text("url") {
                out.insert("url".to_owned(), json!(url));
            }
        }
        "system.net_test" => {
            if let Some(host) = text("host") {
                out.insert("host".to_owned(), json!(host));
            }
        }
        "memory.search" => {
            if let Some(query) = text("query") {
                out.insert("query".to_owned(), json!(query));
            }
        }
        _ => {}
    }
    // **THE ROW'S OWN FIELDS, NOT THE TOOL'S ARGUMENTS.** The console copies the fields the ledger
    // groups by onto the row it publishes, so the page never parses a command line or a request body
    // to decide what a row belongs to. Its class is not copied here: the device's live feed carries
    // the closed set's answer (`row_kind`), and an older console row is classified from the fields
    // it does carry rather than from a kind this build would have to guess.
    let action = arguments.get("action").and_then(Value::as_str);
    if let Some(txn) = text("txn") {
        out.insert("txn".to_owned(), json!(txn));
    }
    if tool == "txn.begin" {
        if let Some(purpose) = text("purpose") {
            out.insert("purpose".to_owned(), json!(purpose));
        }
    }
    let goal = match tool {
        "terminal.goal" => match action {
            Some("set") => text("goal").map(|goal| json!(goal)),
            Some("clear") => Some(Value::Null),
            _ => None,
        },
        "txn.begin" => text("goal").map(|goal| json!(goal)),
        _ => None,
    };
    if let Some(goal) = goal {
        out.insert("goal".to_owned(), goal);
    }
    if out.is_empty() {
        None
    } else {
        Some(Value::Object(out))
    }
}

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
mod detail_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_run_carries_its_command_and_arguments() {
        let detail = detail(
            "runs.exec",
            &json!({ "command": "cargo", "args": ["test", "-p", "console"] }),
        )
        .expect("a run has evidence");
        assert_eq!(detail["command"], json!("cargo"));
        assert_eq!(detail["args"], json!(["test", "-p", "console"]));
    }

    #[test]
    fn a_file_carries_its_path_and_size() {
        let detail = detail(
            "files.write",
            &json!({ "path": "a.txt", "content": "hello" }),
        )
        .unwrap();
        assert_eq!(detail["path"], json!("a.txt"));
        assert_eq!(detail["bytes"], json!(5));
    }

    #[test]
    fn a_terminal_write_carries_the_session_and_the_input() {
        let detail = detail(
            "terminal.write",
            &json!({ "id": "session-2", "data": "npm test" }),
        )
        .unwrap();
        assert_eq!(detail["session"], json!("session-2"));
        assert_eq!(detail["input"], json!("npm test"));
    }

    #[test]
    fn a_focus_report_keeps_the_session_but_records_no_input() {
        for data in ["\u{1b}[I", "\u{1b}[O"] {
            let detail = detail(
                "terminal.write",
                &json!({ "id": "session-1", "data": data }),
            )
            .expect("the session is still evidence");
            assert_eq!(detail["session"], json!("session-1"));
            assert!(
                detail.get("input").is_none(),
                "{data:?} is a focus report, not a keystroke: {detail}"
            );
        }
    }

    #[test]
    fn a_space_only_write_still_records_an_input() {
        let detail = detail("terminal.write", &json!({ "id": "session-1", "data": " " }))
            .expect("the session is still evidence");
        assert_eq!(detail["session"], json!("session-1"));
        // `excerpt` trims the write, so the recorded text is empty — the same evidence the console
        // wrote before this change; only control-only writes stop producing an `input`.
        assert_eq!(detail["input"], json!(""));
    }

    #[test]
    fn a_tool_with_nothing_to_show_has_no_evidence() {
        assert!(detail("tools/list", &json!({})).is_none());
    }

    /// **THE PAGE GROUPS BY THE ROW, NOT BY THE CALL'S ARGUMENTS.** The evidence carries the row's
    /// own fields — its class, its transaction, its purpose, its goal — so the ledger's grouping
    /// never has to parse a command line or trust a request body.
    #[test]
    fn a_transaction_begin_carries_the_row_fields_the_page_groups_by() {
        let detail = detail(
            "txn.begin",
            &json!({
                "session": "session-1",
                "purpose": "verify the suite",
                "goal": "ship the spine"
            }),
        )
        .expect("a transaction begin has row fields");
        assert_eq!(detail["session"], json!("session-1"));
        assert_eq!(detail["purpose"], json!("verify the suite"));
        assert_eq!(detail["goal"], json!("ship the spine"));
    }

    /// A goal row carries the sentence it set or the plain fact that it cleared one. `null` is the
    /// clear, not an empty string, so the page can draw the divider where the record changed.
    #[test]
    fn a_goal_row_carries_the_goal_or_the_clear() {
        let set = detail(
            "terminal.goal",
            &json!({ "id": "session-1", "action": "set", "goal": "ship the spine" }),
        )
        .expect("a set goal is a row field");
        assert_eq!(set["session"], json!("session-1"));
        assert_eq!(set["goal"], json!("ship the spine"));

        let clear = detail(
            "terminal.goal",
            &json!({ "id": "session-1", "action": "clear" }),
        )
        .expect("a cleared goal is a row field");
        assert_eq!(clear["goal"], Value::Null);
    }

    #[test]
    fn an_explicit_transaction_reaches_the_row() {
        let detail = detail(
            "files.write",
            &json!({ "path": "a.txt", "content": "hi", "txn": "txn-3" }),
        )
        .expect("the path is evidence");
        assert_eq!(detail["txn"], json!("txn-3"));
    }

    #[test]
    fn an_ending_row_carries_the_transaction_it_ends() {
        let detail = detail("txn.commit", &json!({ "txn": "txn-3" }))
            .expect("the transaction is the row's evidence");
        assert_eq!(detail["txn"], json!("txn-3"));
    }

    /// A tool with nothing to show still has no evidence: copying row fields did not turn every
    /// call into an empty panel the page would have to draw.
    #[test]
    fn a_tool_with_no_row_field_still_has_no_evidence() {
        assert!(detail("tools/list", &json!({})).is_none());
        assert!(detail("plugins.install", &json!({})).is_none());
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
