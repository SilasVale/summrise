//! A human sentence for one stored audit row: the console's `activity/describe.rs` ported with
//! the argument-taking `describe` dropped.
//!
//! A stored row never carried the call's arguments, so the no-argument form of each template is
//! the contract: `/audit` answers the same sentence for a row whichever surface draws it. The
//! retired `poll` and `device` boundary arms are gone (the hub writes neither); every other kind
//! and every declared tool keeps the console's wording.

use serde_json::Value;

/// The no-argument sentence for one tool, read from the stored row.
///
/// Every tool the registry declares has a template; an unknown name is named rather than invented.
fn tool_sentence(tool: &str) -> String {
    let sentence = match tool {
        "browser.cast" => "Took a frame of a live browser page",
        "browser.click" => "Clicked an element in the browser page",
        "browser.close" => "Closed a browser page",
        "browser.eval" => "Ran a script in the browser",
        "browser.list" => "Listed the browser's pages",
        "browser.navigate" => "Navigated the browser",
        "browser.open" => "Opened a browser page",
        "browser.screenshot" => "Took a screenshot of a browser page",
        "browser.shutdown" => "Stopped the browser",
        "browser.type" => "Typed into the browser page",
        "files.list" => "Listed a folder",
        "files.mkdir" => "Created a folder",
        "files.read" => "Read a file",
        "files.write" => "Wrote `a file`",
        "forward.add" => "Added a forward rule",
        "forward.list" => "Listed the forward rules",
        "forward.remove" => "Removed a forward rule",
        "host.facts" => "Read the machine's facts",
        "host.restart" => "Restarted the device's app",
        "journal.day" => "Counted the machine's day",
        "journal.get" => "Read the machine's journal",
        "journal.read" => "Read the machine's record",
        "memory.append" => "Wrote a memory entry",
        "memory.delete" => "Deleted a memory entry",
        "memory.export" => "Exported its memory",
        "memory.list" => "Read its memory",
        "memory.search" => "Searched its memory",
        "memory.update" => "Rewrote a memory entry",
        "monitor.add" => "Added a watch",
        "monitor.list" => "Listed the watched targets",
        "monitor.probe" => "Probed a watched target",
        "monitor.remove" => "Removed a watch",
        "monitor.status" => "Read a watch's status",
        "plugins.add" => "Installed a plugin",
        "plugins.inspect" => "Checked a plugin folder",
        "plugins.list" => "Listed the plugins",
        "plugins.logs" => "Read a plugin's log",
        "plugins.remove" => "Removed a plugin",
        "plugins.restart" => "Restarted a plugin",
        "records.delete" => "Moved an operation record to the recycle bin",
        "records.get" => "Read an operation record",
        "records.list" => "Listed operation records",
        "records.manage" => "Permanently deleted an operation record",
        "records.restore" => "Restored an operation record",
        "records.save" => "Saved an operation record",
        "records.search" => "Searched operation records",
        "records.update" => "Updated an operation record",
        "loops.list" => "Listed repro loops",
        "loops.start" => "Started a repro loop",
        "loops.status" => "Checked a repro loop",
        "loops.stop" => "Stopped a repro loop",
        "runs.exec" => "Ran a command",
        "runs.get" => "Read one run's record",
        "runs.list" => "Read the run history",
        "runs.status" => "Checked a run's status",
        "screen.capture" => "Took a screenshot of the screen",
        "state.get" => "Read the machine's state",
        "system.net_test" => "Tested a connection",
        "system.process_kill" => "Stopped a process",
        "system.process_list" => "Listed the machine's processes",
        "terminal.close" => "Closed a terminal session",
        "terminal.create" => "Opened a terminal session",
        "terminal.goal" => "Set the session's goal",
        "terminal.list" => "Listed the terminal sessions",
        "terminal.read" => "Read a terminal's output",
        "terminal.resize" => "Resized a terminal",
        "terminal.screen" => "Read the end of a terminal's output",
        "terminal.write" => "Typed into a terminal",
        "task.begin" => "Began a task",
        "task.end" => "Ended a task",
        "task.list" => "Listed the tasks",
        "task.status" => "Read a task",
        "task.update" => "Updated a task",
        "txn.abort" => "Aborted a transaction",
        "txn.begin" => "Began a transaction",
        "txn.commit" => "Committed a transaction",
        _ => return format!("Used `{tool}`"),
    };
    sentence.to_owned()
}

/// A human sentence for one stored audit row.
pub(crate) fn line_sentence(line: &Value) -> String {
    let kind = line.get("kind").and_then(Value::as_str).unwrap_or("event");
    let tool = line.get("tool").and_then(Value::as_str);
    let status = line.get("status").and_then(Value::as_u64).unwrap_or(0);
    let failed = status >= 400;
    match kind {
        "mcp" => match tool {
            // The stored row has no arguments, so it gets the template's no-argument sentence -
            // never the raw tool name, which is the index's language and not a person's.
            Some(tool) if failed => format!("`{tool}` failed"),
            Some(tool) => tool_sentence(tool),
            None if failed => "A tools request failed".to_owned(),
            None => "Listed the machine's tools".to_owned(),
        },
        "grant" => "Issued a grant".to_owned(),
        "token" => "Issued a client token".to_owned(),
        "token_revoke" => "Revoked a client token".to_owned(),
        "register" => "A machine registered".to_owned(),
        "enroll" => "Created an enrollment code".to_owned(),
        "denied" => match tool {
            Some(tool) => format!("Refused `{tool}`"),
            None => "Refused a request".to_owned(),
        },
        _ => "An operator action".to_owned(),
    }
}

#[cfg(test)]
pub(crate) fn tool_sentence_or_fallback(tool: &str) -> String {
    tool_sentence(tool)
}

#[cfg(test)]
pub(crate) fn sentence_table_source() -> &'static str {
    include_str!("sentence.rs")
}
