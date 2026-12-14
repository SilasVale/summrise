//! The evidence detail for one call: the typed fields a row can carry, and the terminal-write
//! helpers that decide whether a write is text a person typed.
//!
//! Moved verbatim out of `activity.rs`; `detail` is re-exported from the parent so
//! `crate::activity::detail` keeps its path.

use serde_json::{json, Value};

/// The longest piece of caller data quoted into a sentence.
const EXCERPT: usize = 64;

/// A short, single-line excerpt of caller data: no newlines, no control characters, bounded.
pub(super) fn excerpt(text: &str) -> String {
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
pub(super) fn bytes(count: u64) -> String {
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
