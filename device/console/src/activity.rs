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
//! It also hosts the Ops merge substrate (master §4.3): device record/journal rows and console
//! activity rows are joined on `trace.call` **per call** (or on `boot.seq`, heartbeat step, frame
//! id where there is no call), deduplicated at ingestion, and ordered by `(source_rank, seq)` with
//! `at_ms` only as a tie inside one source. Every returned row is a real input row; a begin/end
//! pair collapses into one row and an end with no begin is not turned into an outcome row.

use serde_json::Value;

mod detail;

pub(crate) use detail::detail;

mod merge;

// M0-T4 wires this Ops substrate door; a router-free lib build sees the re-exports unused.
#[allow(unused_imports)]
pub(crate) use merge::{
    merge_rows, order_key, sort_merged, DedupKey, MergeOutcome, MergeRow, Provenance, RowSource,
};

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

fn quoted(key: &str, arguments: &Value) -> Option<String> {
    arguments
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(excerpt)
}

fn number(key: &str, arguments: &Value) -> Option<u64> {
    arguments.get(key).and_then(Value::as_u64)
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

/// Tool names the registry no longer declares but a device on an older release can still report.
///
/// A name listed here is an alias, not a current tool: its sentence in [`describe`] is kept only
/// because a shipped device can still send it, and the comment beside the name says which release
/// last declared it. The list is empty: every template that named a tool outside the registry
/// (`files.delete`, `system.restart`, …) named a tool no release ever declared, so none was kept.
#[cfg(test)]
const ALIASES: &[&str] = &[];

/// A human sentence for one live call.
pub(crate) fn describe(tool: &str, arguments: &Value) -> String {
    match tool {
        "files.read" => match quoted("path", arguments) {
            Some(path) => format!("Read `{path}`"),
            None => "Read a file".to_owned(),
        },
        "files.write" => {
            let path = quoted("path", arguments).unwrap_or_else(|| "a file".to_owned());
            match arguments.get("content").and_then(Value::as_str) {
                Some(content) => format!("Wrote `{path}` ({})", bytes(content.len() as u64)),
                None => format!("Wrote `{path}`"),
            }
        }
        "files.list" => match quoted("path", arguments) {
            Some(path) => format!("Listed `{path}`"),
            None => "Listed a folder".to_owned(),
        },
        "files.mkdir" => match quoted("path", arguments) {
            Some(path) => format!("Created the folder `{path}`"),
            None => "Created a folder".to_owned(),
        },
        "terminal.create" => match quoted("shell", arguments) {
            Some(shell) => format!("Opened a terminal with `{shell}`"),
            None => "Opened a terminal session".to_owned(),
        },
        "terminal.write" => match quoted("data", arguments) {
            Some(data) => format!("Typed `{data}` into a terminal"),
            None => "Typed into a terminal".to_owned(),
        },
        "terminal.read" => match number("wait_ms", arguments) {
            Some(wait) if wait > 0 => "Waited for a terminal's output".to_owned(),
            _ => "Read a terminal's output".to_owned(),
        },
        "terminal.resize" => "Resized a terminal".to_owned(),
        "terminal.close" => "Closed a terminal session".to_owned(),
        "terminal.list" => "Listed the terminal sessions".to_owned(),
        // The goal itself is a claim and renders with its author elsewhere; this sentence is the
        // record line's verb, not a restatement of what the client said about itself.
        "terminal.goal" => match quoted("action", arguments).as_deref() {
            Some("clear") => "Cleared the session's goal".to_owned(),
            _ => "Set the session's goal".to_owned(),
        },
        // The purpose is a claim and renders as the group's header, not in the call's verb; the
        // sentence says only that the unit of work opened (or ended), never restating the client.
        "txn.begin" => "Began a transaction".to_owned(),
        "txn.commit" => "Committed a transaction".to_owned(),
        "txn.abort" => "Aborted a transaction".to_owned(),
        "terminal.screen" => match number("lines", arguments) {
            Some(lines) if lines > 0 => format!("Read the last {lines} lines of a terminal"),
            _ => "Read the end of a terminal's output".to_owned(),
        },
        "runs.exec" => match quoted("command", arguments) {
            Some(command) => match arguments.get("args").and_then(Value::as_array) {
                Some(args) if !args.is_empty() => {
                    let joined: Vec<String> =
                        args.iter().filter_map(Value::as_str).map(excerpt).collect();
                    format!("Ran `{command} {}`", joined.join(" "))
                }
                _ => format!("Ran `{command}`"),
            },
            None => "Ran a command".to_owned(),
        },
        "runs.list" => "Read the run history".to_owned(),
        "runs.get" => "Read one run's record".to_owned(),
        // A read-only check of the executor's live state. It neither starts a run nor reports a
        // result of its own, so no execution or success wording belongs here.
        "runs.status" => "Checked a run's status".to_owned(),
        "state.get" => "Read the machine's state".to_owned(),
        "journal.get" => "Read the machine's journal".to_owned(),
        "journal.read" => "Read the machine's record".to_owned(),
        "journal.day" => "Counted the machine's day".to_owned(),
        "screen.capture" => "Took a screenshot of the screen".to_owned(),
        "system.process_list" => "Listed the machine's processes".to_owned(),
        "system.process_kill" => {
            match quoted("name", arguments).or_else(|| quoted("pid", arguments)) {
                Some(target) => format!("Stopped `{target}`"),
                None => "Stopped a process".to_owned(),
            }
        }
        "system.net_test" => match quoted("host", arguments) {
            Some(host) => format!("Tested the connection to `{host}`"),
            None => "Tested a connection".to_owned(),
        },
        "browser.list" => "Listed the browser's pages".to_owned(),
        "browser.open" => match quoted("url", arguments) {
            Some(url) => format!("Opened `{url}` in the browser"),
            None => "Opened a browser page".to_owned(),
        },
        "browser.navigate" => match quoted("url", arguments) {
            Some(url) => format!("Went to `{url}`"),
            None => "Navigated the browser".to_owned(),
        },
        "browser.eval" => "Ran a script in the browser".to_owned(),
        "browser.screenshot" => "Took a screenshot of a browser page".to_owned(),
        "browser.cast" => "Took a frame of a live browser page".to_owned(),
        "browser.close" => "Closed a browser page".to_owned(),
        "browser.shutdown" => "Stopped the browser".to_owned(),
        // A forward rule is the console's own subject, so the sentence names the RULE, not the
        // mechanism. The reader of an activity line wants to know which rule changed, and
        // `quoted("name", …)` is what carries that when the arguments have it. **THE PANEL DOES NOT
        // DRAW THESE ROWS** — this comment used to say it did, and the console's Machine tab
        // (`ForwardRules.tsx`) is where they actually are.
        "forward.add" => match quoted("name", arguments) {
            Some(name) => format!("Forwarded a route as `{name}`"),
            None => "Added a forward rule".to_owned(),
        },
        "forward.remove" => match quoted("name", arguments) {
            Some(name) => format!("Removed the forward rule `{name}`"),
            None => "Removed a forward rule".to_owned(),
        },
        "forward.list" => "Listed the forward rules".to_owned(),
        "monitor.add" => "Added a watch".to_owned(),
        "monitor.remove" => "Removed a watch".to_owned(),
        "monitor.list" => "Listed the watched targets".to_owned(),
        "monitor.probe" => "Probed a watched target".to_owned(),
        "monitor.status" => "Read a watch's status".to_owned(),
        "memory.append" => "Wrote a memory entry".to_owned(),
        "memory.update" => match quoted("id", arguments) {
            Some(id) => format!("Rewrote memory entry `{id}`"),
            None => "Rewrote a memory entry".to_owned(),
        },
        "memory.delete" => match quoted("id", arguments) {
            Some(id) => format!("Deleted memory entry `{id}`"),
            None => "Deleted a memory entry".to_owned(),
        },
        "memory.search" => match quoted("query", arguments) {
            Some(query) => format!("Searched its memory for `{query}`"),
            None => "Searched its memory".to_owned(),
        },
        "memory.list" => "Read its memory".to_owned(),
        "memory.export" => "Exported its memory".to_owned(),
        "plugins.list" => "Listed the plugins".to_owned(),
        "plugins.inspect" => match quoted("path", arguments) {
            Some(path) => format!("Checked the plugin folder `{path}`"),
            None => "Checked a plugin folder".to_owned(),
        },
        "plugins.add" => match quoted("path", arguments) {
            Some(path) => format!("Installed the plugin `{path}`"),
            None => "Installed a plugin".to_owned(),
        },
        "plugins.remove" => match quoted("namespace", arguments) {
            Some(namespace) => format!("Removed the plugin `{namespace}`"),
            None => "Removed a plugin".to_owned(),
        },
        "plugins.restart" => match quoted("namespace", arguments) {
            Some(namespace) => format!("Restarted the plugin `{namespace}`"),
            None => "Restarted a plugin".to_owned(),
        },
        "plugins.logs" => match quoted("namespace", arguments) {
            Some(namespace) => format!("Read the log of plugin `{namespace}`"),
            None => "Read a plugin's log".to_owned(),
        },
        "host.facts" => "Read the machine's facts".to_owned(),
        "host.restart" => "Restarted the device's app".to_owned(),
        _ => format!("Used `{tool}`"),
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
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_read_names_the_file() {
        let sentence = describe("files.read", &json!({ "path": "notes/todo.md" }));
        assert_eq!(sentence, "Read `notes/todo.md`");
    }

    /// **THE FORWARD SENTENCES NAME THE RULE, WHICH IS THE ONLY THING IN THE LINE WORTH READING.**
    /// `Used \`forward.add\`` would tell an operator that something was forwarded and nothing else;
    /// the name is what the panel and the rule table identify the row by, so it is what the line
    /// carries — and the no-argument form must still be a sentence rather than an empty tick.
    ///
    /// MUTATION (run, not asserted): with the `quoted("name", …)` arm replaced by the flat sentence
    /// (the shape `Used \`forward.add\`` has), this went `left: "Added a forward rule"` against
    /// `right: "Forwarded a route as \`work\`"`. Restored, it is green.
    #[test]
    fn a_forward_line_names_the_rule_that_changed() {
        assert_eq!(
            describe(
                "forward.add",
                &json!({ "name": "work", "listen": "1.2.3.4:443" })
            ),
            "Forwarded a route as `work`"
        );
        // A rule added without a name cannot happen through the tool (the schema requires one), but
        // `describe` is also the READER of old log lines, where the arguments are whatever was
        // written then — so the no-argument form is a sentence too.
        assert_eq!(
            describe("forward.add", &Value::Null),
            "Added a forward rule"
        );
        assert_eq!(
            describe("forward.remove", &json!({ "name": "work" })),
            "Removed the forward rule `work`"
        );
        assert_eq!(
            describe("forward.remove", &Value::Null),
            "Removed a forward rule"
        );
        assert_eq!(
            describe("forward.list", &Value::Null),
            "Listed the forward rules"
        );
    }

    #[test]
    fn a_run_names_the_command_and_its_arguments() {
        let sentence = describe(
            "runs.exec",
            &json!({ "command": "cargo", "args": ["test", "-p", "console"] }),
        );
        assert_eq!(sentence, "Ran `cargo test -p console`");
    }

    #[test]
    fn a_write_says_how_much() {
        let sentence = describe(
            "files.write",
            &json!({ "path": "a.txt", "content": "hello" }),
        );
        assert_eq!(sentence, "Wrote `a.txt` (5 B)");
    }

    #[test]
    fn caller_data_is_flattened_and_bounded() {
        let sentence = describe(
            "terminal.write",
            &json!({ "data": "echo hello\r\necho there\r\necho and-a-very-long-line-that-goes-on-and-on-and-on-past-the-limit" }),
        );
        assert!(!sentence.contains('\n'), "{sentence}");
        assert!(!sentence.contains('\r'), "{sentence}");
        assert!(
            sentence.ends_with("…` into a terminal") || sentence.contains("…"),
            "{sentence}"
        );
    }

    #[test]
    fn a_call_without_arguments_says_less_rather_than_guessing() {
        assert_eq!(describe("files.read", &json!({})), "Read a file");
        assert_eq!(
            describe("runs.exec", &json!({ "command": "hostname" })),
            "Ran `hostname`"
        );
    }

    #[test]
    fn a_status_check_is_not_reported_as_a_run() {
        let sentence = describe("runs.status", &json!({ "id": "run-1" }));
        assert_eq!(sentence, "Checked a run's status");
        for word in ["Ran", "Executed", "Succeeded", "Completed"] {
            assert!(
                !sentence.contains(word),
                "a read-only check must not claim execution or success: {sentence}"
            );
        }
    }

    #[test]
    fn an_unknown_tool_is_named_not_invented() {
        assert_eq!(
            describe("plugins.install", &json!({})),
            "Used `plugins.install`"
        );
    }

    #[test]
    fn a_stored_line_gets_the_sentence_for_its_tool_not_a_raw_name() {
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "runs.exec", "status": 200 })),
            "Ran a command"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "host.facts", "status": 200 })),
            "Read the machine's facts"
        );
    }

    #[test]
    fn a_stored_line_gets_the_generic_sentence_for_its_kind() {
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "terminal.list", "status": 200 })),
            "Listed the terminal sessions"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "mcp", "tool": "runs.exec", "status": 500 })),
            "`runs.exec` failed"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "grant", "status": 200 })),
            "Issued a grant"
        );
        assert_eq!(
            line_sentence(&json!({
                "kind": "poll",
                "tool": "terminal.read",
                "status": 503,
                "detail": "device reconnecting",
            })),
            "The console's `terminal.read` poll failed"
        );
    }

    #[test]
    fn a_channel_boundary_is_a_sentence_not_a_tool_call() {
        // The audit table draws the boundary lines even though the timeline hides them, so their
        // sentence names the channel rather than borrowing the tool template's "Used …".
        assert_eq!(
            line_sentence(&json!({ "kind": "device", "tool": "device.left", "status": 200 })),
            "The channel closed"
        );
        assert_eq!(
            line_sentence(&json!({ "kind": "device", "tool": "device.joined", "status": 200 })),
            "The channel opened"
        );
    }

    /// The tool names `describe` has a sentence for, read from this module's own source.
    ///
    /// The registry walk proves every declared tool gets a sentence (the fallback would show). This
    /// helper tests the other direction, which a `match` cannot enumerate at run time: the block
    /// between `describe` and `line_sentence` holds only the template table, so a lowercase literal
    /// with a dot or a slash there is a tool name.
    fn sentence_names() -> Vec<&'static str> {
        const SOURCE: &str = include_str!("activity.rs");
        let start = SOURCE
            .find("pub(crate) fn describe")
            .expect("describe is in this file");
        let rest = &SOURCE[start..];
        let end = rest
            .find("pub(crate) fn line_sentence")
            .expect("line_sentence follows describe");
        let table = &rest[..end];

        let mut names = Vec::new();
        let mut rest = table;
        while let Some(open) = rest.find('"') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('"') else { break };
            let literal = &after[..close];
            let namespaced = (literal.contains('.') || literal.contains('/'))
                && literal.chars().all(|character| {
                    character.is_ascii_lowercase()
                        || character.is_ascii_digit()
                        || character == '_'
                        || character == '.'
                        || character == '/'
                });
            if namespaced {
                names.push(literal);
            }
            rest = &after[close + 1..];
        }
        names.sort_unstable();
        names.dedup();
        names
    }

    #[test]
    fn every_registry_tool_has_a_sentence() {
        let missing: Vec<&str> = summrise_core::registry::CAPABILITIES
            .iter()
            .flat_map(|capability| capability.tools)
            .filter(|tool| describe(tool.name, &Value::Null) == format!("Used `{}`", tool.name))
            .map(|tool| tool.name)
            .collect();
        assert!(
            missing.is_empty(),
            "these tools are declared by the registry but describe has no sentence for them: {missing:?}"
        );
    }

    #[test]
    fn every_sentence_names_a_declared_tool_or_a_marked_alias() {
        let sentences = sentence_names();
        let extra: Vec<&str> = sentences
            .iter()
            .copied()
            .filter(|name| summrise_core::registry::tool(name).is_none())
            .filter(|name| !ALIASES.contains(name))
            .collect();
        assert!(
            extra.is_empty(),
            "describe has sentences for tools the registry does not declare; delete them or add them to ALIASES with the release that last declared them: {extra:?}"
        );
        for alias in ALIASES {
            assert!(
                summrise_core::registry::tool(alias).is_none(),
                "`{alias}` is an alias but the registry still declares it"
            );
            assert!(
                sentences.contains(alias),
                "`{alias}` is an alias but describe has no sentence for it"
            );
        }
    }
}
