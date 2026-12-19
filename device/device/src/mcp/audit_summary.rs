//! Audit-line summaries: what a call asked for and what it answered, with credentials removed.
//!
//! Pure functions over the tool name and the argument/answer text: no I/O, no server state.
//! This module was carved out of `mcp.rs` verbatim (first seam cut); the parent module
//! re-exports `summarize_args` and `end_line_facts` so existing paths
//! (`crate::mcp::summarize_args`, `super::summarize_args` in tests) are unchanged.

use serde_json::Value;

use super::MAX_AUDIT_TOOL_BYTES;

// At most [`MAX_AUDIT_TOOL_BYTES`] of a tool name, cut on a character boundary.
//
// The registry's names are short; only an unknown name can be long. Truncating it keeps one audit
// line bounded, which is what makes the file cap meaningful.

/// How much of a call's arguments the audit keeps. The line is read by an operator scanning a
/// timeline; a megabyte of JSON there is noise, and the full arguments are not the audit's job.
const ARGS_SUMMARY_MAX: usize = 200;
/// How much of an answer the `end` line keeps. Same reason, stricter: this is one glance.
const OUTCOME_SUMMARY_MAX: usize = 160;

/// One line of what a call asked for, with credentials removed.
///
/// Two scrubs, because either alone leaks: a key NAMED like a credential (`token`, `password`,
/// `authorization`) has its value replaced whatever it looks like, and a VALUE shaped like one
/// (`srm_…`, `sk-…`, `ghp_…`, a PEM header) is replaced whatever its key is called. The cap is on
/// characters, not bytes, so a multi-byte command cannot be cut mid-character.
pub(crate) fn summarize_args(
    tool: &str,
    args: &serde_json::Map<String, serde_json::Value>,
) -> Option<String> {
    if matches!(tool, "browser.open" | "browser.navigate") {
        let url = args.get("url").and_then(|value| value.as_str())?;
        let url = scrub_browser_url(url)?;
        return Some(cap_chars(&format!("url={url}"), ARGS_SUMMARY_MAX));
    }
    // A browser action names the element it acted on and how, never the payload. `browser.click`
    // keeps the selector and the button; `browser.type` keeps the selector and whether it
    // submitted — the typed text is payload and never enters an audit line, an event summary or a
    // card (the same rule action cards follow). A selector carrying control bytes is not a valid
    // selector and is not echoed at all.
    if matches!(tool, "browser.click" | "browser.type") {
        let selector = args.get("selector").and_then(|value| value.as_str())?;
        if selector.is_empty() || selector.chars().any(char::is_control) {
            return None;
        }
        let summary = if tool == "browser.click" {
            let button = match args.get("button").and_then(|value| value.as_str()) {
                Some("right") => "right",
                Some("middle") => "middle",
                _ => "left",
            };
            format!("selector={selector} button={button}")
        } else {
            let submit = args
                .get("submit")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            format!("selector={selector} submit={submit}")
        };
        return Some(cap_chars(&summary, ARGS_SUMMARY_MAX));
    }
    // THE AUDIT DOES NOT STORE ARGUMENT VALUES, and that rule is older than this field
    // (`the_audit_never_records_an_argument_value`). One exception is worth its risk: the command
    // line of `runs.exec`, because a transcript that says "ran a command" and not which command
    // answers nothing. Every other tool keeps the old silence — their arguments are payload
    // (memory text, file bodies), not an operation an operator can read at a glance.
    // **A GOAL'S ACTION IS PART OF THE FACT; ITS TEXT IS NOT.** Task 4's divider needs to know
    // whether the claim was set or cleared, and the row must never carry the sentence a client
    // wrote about itself. `terminal.goal` is the one terminal tool whose summary is more than the
    // session id.
    if tool == "terminal.goal" {
        let session = args.get("id").and_then(|value| value.as_str())?;
        let action = args
            .get("action")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        return Some(cap_chars(
            &format!("session={session} action={action}"),
            ARGS_SUMMARY_MAX,
        ));
    }
    // The purpose is the transaction's claim, and the audit is the only record that survives a
    // restart or a reap: an orphan group that cannot show what the work was for is a blank block.
    if tool == "txn.begin" {
        let purpose = args.get("purpose").and_then(|value| value.as_str())?;
        return Some(cap_chars(&format!("purpose={purpose}"), ARGS_SUMMARY_MAX));
    }
    // An abort's reason is the same kind of claim, recorded under the id the row carries.
    if tool == "txn.abort" {
        let reason = args.get("reason").and_then(|value| value.as_str())?;
        return Some(cap_chars(&format!("reason={reason}"), ARGS_SUMMARY_MAX));
    }
    // A WRITE'S PATH IS THE OPERATION FACT, NOT ITS PAYLOAD. A row that only says "wrote a file"
    // cannot answer "what changed" — the one question that makes the row worth keeping, and the
    // same fact the panel's diff control needs. The path is already visible in the panel Files
    // list, so naming it here reveals no new fact; the raw bytes never enter the audit, and the
    // optional host `root` is never echoed. The audit-no-values rule is unchanged for every payload
    // argument and for every other File tool (`files.read`, `files.list`, `files.mkdir` stay mute).
    // Only a bounded, normalized relative path survives: host paths, `..` climbs, control bytes,
    // whitespace and over-cap names are refused rather than echoed or truncated into a false name.
    if tool == "files.write" {
        let raw = args.get("path").and_then(|value| value.as_str())?;
        let path = scrub_write_path(raw)?;
        return Some(cap_chars(&format!("path={path}"), ARGS_SUMMARY_MAX));
    }
    if tool.starts_with("terminal.") {
        let session = args
            .get("session_id")
            .or_else(|| args.get("id"))
            .and_then(|value| value.as_str())?;
        return Some(cap_chars(&format!("session={session}"), ARGS_SUMMARY_MAX));
    }
    if tool != "runs.exec" {
        return None;
    }
    let command = args.get("command").and_then(|value| value.as_str())?;
    Some(cap_chars(
        &format!("command={}", scrub_command(command)),
        ARGS_SUMMARY_MAX,
    ))
}

/// A Browser URL safe to keep in the audit: scheme, host, optional port and path only.
/// Invalid or hostless URLs are not echoed at all; their payload may itself be private.
pub(super) fn scrub_browser_url(raw: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(raw).ok()?;
    url.host_str()?;
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_username("");
    let _ = url.set_password(None);
    Some(url.to_string())
}

/// A `files.write` path safe to keep in the audit: normalized, relative, printable and bounded.
///
/// The panel lifts `path=` out of whitespace-split args, so whitespace would cut the summary in two
/// there; control bytes must not reach a JSONL line at all. Traversal and host spellings are refused
/// on every host — a Windows drive or UNC path is a host path even when this build is Unix. An
/// over-cap name is refused, not capped: a prefix that names no file is worse than no summary.
fn scrub_write_path(raw: &str) -> Option<String> {
    const MAX_PATH_CHARS: usize = ARGS_SUMMARY_MAX - "path=".len();
    if raw.is_empty()
        || raw.chars().count() > MAX_PATH_CHARS
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let bytes = raw.as_bytes();
    if raw.starts_with('/')
        || raw.starts_with('\\')
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
    {
        return None;
    }
    let parts = raw
        .split(['/', '\\'])
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();
    if parts.is_empty() || parts.contains(&"..") {
        return None;
    }
    Some(parts.join("/"))
}

/// Remove the shapes a credential takes inside a command line. Key-name scrubbing does not reach
/// here — the command is ONE string — so the shapes are matched where they sit: a token with a
/// known prefix, an `Authorization: Bearer` pair, and `name=value` for credential-ish names.
pub(super) fn scrub_command(command: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut hide_next = false;
    for word in command.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if hide_next {
            out.push("***".to_owned());
            hide_next = false;
            continue;
        }
        if ["srm_", "sk-", "ghp_", "xoxb-", "akia"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
        {
            out.push("***".to_owned());
            continue;
        }
        if lower == "bearer" {
            out.push(word.to_owned());
            hide_next = true;
            continue;
        }
        if let Some((name, _value)) = word.split_once('=') {
            let name = name.to_ascii_lowercase();
            if [
                "token",
                "secret",
                "password",
                "passwd",
                "apikey",
                "api_key",
                "authorization",
            ]
            .iter()
            .any(|needle| name.contains(needle))
            {
                out.push(format!("{name}=***"));
                continue;
            }
        }
        if lower.ends_with("token") || lower.ends_with("secret") || lower.ends_with("password") {
            out.push(word.to_owned());
            hide_next = true;
            continue;
        }
        out.push(word.to_owned());
    }
    out.join(" ")
}

/// A replay of an unknown or failed run observed no exit code of its own: its end line is a
/// non-success, and the verdict reads only the answer's own `state`. It invents nothing.
///
/// `runs.status` is deliberately excluded: its answer names the run the client asked about, and
/// claiming that id on the status call's end line would be a second, false run-id claim.
fn end_line_verdict(tool: &str, text: &str) -> (bool, Option<&'static str>) {
    if tool != "runs.exec" {
        return (true, None);
    }
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        // An answer we cannot read cannot confirm a run's result. Never call it a success.
        return (false, Some("unknown_result"));
    };
    match value.get("state").and_then(Value::as_str) {
        Some("unknown") => (false, Some("unknown_result")),
        Some("failed" | "timed_out" | "signalled" | "cancelled") => (false, Some("run_failed")),
        _ => (true, None),
    }
}

/// The one set of end-line facts the audit `end` line and the `call.finished` journal row both
/// derive from. Because there is a single extraction, a journal-only reader cannot disagree with
/// the audit about whether a call actually succeeded. `error_kind` is a closed-set name, never a
/// message; `outcome` and `run_id` are only ever produced by their `runs.exec`-gated helpers.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct EndLineFacts {
    pub ok: bool,
    pub error_kind: Option<&'static str>,
    pub outcome: Option<String>,
    pub run_id: Option<String>,
}

/// Derive every end-line field from one successful tool answer: each helper is called exactly once.
/// A non-success verdict (a replay of an unknown or failed run, or an unreadable answer) observed no
/// exit code of its own, so its state word is suppressed rather than written as an outcome.
pub(crate) fn end_line_facts(tool: &str, text: &str) -> EndLineFacts {
    let (ok, error_kind) = end_line_verdict(tool, text);
    let outcome = summarize_outcome(tool, text).filter(|_| ok);
    let run_id = run_id_of(tool, text);
    EndLineFacts {
        ok,
        error_kind,
        outcome,
        run_id,
    }
}

/// One line of what the call returned: the exit code when the answer carries one, the state when it
/// says that instead, and otherwise the first words of the text.
/// The run id a `runs.exec` answer names, for the end line's `run_id`.
fn run_id_of(tool: &str, text: &str) -> Option<String> {
    if tool != "runs.exec" {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let id = value.get("id")?.as_str()?;
    Some(cap_chars(id, 64))
}

fn summarize_outcome(tool: &str, text: &str) -> Option<String> {
    // A transaction's declaration is what the end line must carry for an orphan group: `started`
    // when it began, `committed`/`aborted` when it ended (the receipt's own state, not a word the
    // caller asks us to write).
    if tool.starts_with("txn.") {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            if let Some(state) = value.get("state").and_then(|state| state.as_str()) {
                return Some(cap_chars(state, OUTCOME_SUMMARY_MAX));
            }
            if value.get("txn").is_some() {
                return Some("started".to_owned());
            }
        }
        return None;
    }
    // THE END LINE IS AS SENSITIVE AS THE BEGIN LINE. Only `runs.exec` reports an outcome here: its
    // answer is a run record (exit code, state). Every other tool's answer can be payload — a file's
    // text, a memory entry — and copying its first line into the audit would put that payload back
    // into the file the audit test forbids.
    if tool != "runs.exec" {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        if let Some(code) = value.get("exit_code").and_then(|code| code.as_i64()) {
            return Some(format!("exit {code}"));
        }
        if let Some(state) = value.get("state").and_then(|state| state.as_str()) {
            return Some(cap_chars(state, OUTCOME_SUMMARY_MAX));
        }
    }
    let first = text.lines().next().unwrap_or("").trim();
    Some(cap_chars(first, OUTCOME_SUMMARY_MAX))
}

pub(super) fn cap_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

pub(super) fn audit_tool(tool: &str) -> &str {
    if tool.len() <= MAX_AUDIT_TOOL_BYTES {
        return tool;
    }
    let mut end = MAX_AUDIT_TOOL_BYTES;
    while !tool.is_char_boundary(end) {
        end -= 1;
    }
    &tool[..end]
}

/// The keys [`forward_row`] serves, read from it rather than restated.
///
/// **THE TEST MUST NOT BUILD ITS OWN EXPECTED LIST.** A test that typed the nine names would go green
/// on the day a tenth was added to the `json!` and nobody updated it — which is the failure the test
/// exists to catch. Calling the same function means the answer and the assertion share one source.
#[cfg(test)]
pub(super) fn forward_list_keys() -> Vec<String> {
    crate::capabilities::forward::forward_row(crate::capabilities::forward::ForwardState::default())
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default()
}
