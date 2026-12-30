//! Server-derived action cards: what a call did, in one bounded line for the page, and the
//! bounded recent-call ring the task read endpoint serves.
//!
//! **A title is derived from the tool and its scrubbed arguments, never from AI prose.** Payload
//! text (`files.write` content, `memory.append` text, `browser.type` text, `browser.eval` script)
//! never reaches a title, a summary or a card: `browser.type` names only the selector and whether
//! it submits. URLs are stripped to scheme, host and path; commands are scrubbed of credential
//! shapes. The same functions build the auto-task title for a bare AI call.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde_json::{json, Map, Value};
use summrise_core::{TaskId, TASK_TITLE_MAX_CHARS};

use super::audit_summary::{scrub_browser_url, scrub_command};

/// Most action cards kept for page/task-detail reads.
pub(crate) const RECENT_CALLS_MAX: usize = 256;
/// Longest action-card title, in characters.
pub(crate) const ACTION_TITLE_MAX: usize = 120;
/// Longest argument fragment echoed inside a title.
const ARG_MAX: usize = 80;

/// One-line bounded text: control characters become spaces, whitespace collapses, the tail is
/// cut on a character boundary with an ellipsis.
fn one_line(raw: &str, max: usize) -> String {
    let mut out = String::new();
    let mut space = false;
    for ch in raw.chars() {
        if summrise_core::task::is_display_hazard(ch) || ch.is_whitespace() {
            if !space && !out.is_empty() {
                out.push(' ');
                space = true;
            }
            continue;
        }
        space = false;
        out.push(ch);
    }
    let trimmed = out.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_owned();
    }
    let mut cut: String = trimmed.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

fn arg<'a>(args: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn bounded_arg(args: &Map<String, Value>, key: &str) -> Option<String> {
    arg(args, key)
        .map(|value| one_line(value, ARG_MAX))
        .filter(|value| !value.is_empty())
}

fn url_arg(args: &Map<String, Value>) -> Option<String> {
    let raw = arg(args, "url")?;
    scrub_browser_url(raw).map(|url| one_line(&url, ARG_MAX))
}

fn command_title(raw: &str) -> String {
    let first_line = raw.lines().next().unwrap_or("");
    let scrubbed = scrub_command(first_line);
    one_line(&scrubbed, ARG_MAX)
}

fn host_port(args: &Map<String, Value>) -> Option<String> {
    let host = bounded_arg(args, "host")?;
    match args.get("port").and_then(Value::as_u64) {
        Some(port) => Some(format!("{host}:{port}")),
        None => Some(host),
    }
}

/// The server-derived action-card title for one tool call: a short verb plus only the scrubbed
/// arguments an operator can read at a glance. Never includes payload text, AI copy or a URL
/// query/userinfo/secret.
pub(crate) fn action_title(tool: &str, args: &Map<String, Value>) -> String {
    let title = match tool {
        "browser.open" => match url_arg(args) {
            Some(url) => format!("Open {url}"),
            None => "Open browser page".to_owned(),
        },
        "browser.navigate" => match url_arg(args) {
            Some(url) => format!("Navigate to {url}"),
            None => "Navigate browser page".to_owned(),
        },
        "browser.click" => {
            let selector = bounded_arg(args, "selector").unwrap_or_else(|| "element".to_owned());
            match arg(args, "button") {
                Some("right") => format!("Right-click {selector}"),
                Some("middle") => format!("Middle-click {selector}"),
                _ => format!("Click {selector}"),
            }
        }
        "browser.type" => {
            // The typed text is payload: it never appears in a title, summary or card.
            let selector = bounded_arg(args, "selector").unwrap_or_else(|| "field".to_owned());
            if args.get("submit").and_then(Value::as_bool) == Some(true) {
                format!("Type into {selector} and submit")
            } else {
                format!("Type into {selector}")
            }
        }
        "browser.eval" => "Evaluate script in browser".to_owned(),
        "browser.screenshot" => match bounded_arg(args, "target") {
            Some(target) => format!("Screenshot browser tab {target}"),
            None => "Screenshot browser tab".to_owned(),
        },
        "browser.cast" => match bounded_arg(args, "target") {
            Some(target) => format!("Cast browser tab {target}"),
            None => "Cast browser tab".to_owned(),
        },
        "browser.close" => match bounded_arg(args, "target") {
            Some(target) => format!("Close browser tab {target}"),
            None => "Close browser tab".to_owned(),
        },
        "browser.list" => "List browser tabs".to_owned(),
        "browser.shutdown" => "Stop browser".to_owned(),
        "terminal.create" => match arg(args, "kind") {
            Some("ssh") => "Open SSH terminal".to_owned(),
            Some("serial") => "Open serial terminal".to_owned(),
            _ => "Open local terminal".to_owned(),
        },
        "terminal.write" => match arg(args, "data") {
            Some(command) => {
                let line = command_title(command);
                if line.is_empty() {
                    "Write to terminal".to_owned()
                } else {
                    format!("Run {line}")
                }
            }
            None => "Write to terminal".to_owned(),
        },
        "terminal.read" => format!(
            "Read terminal {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "terminal.screen" => format!(
            "Screen terminal {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "terminal.resize" => format!(
            "Resize terminal {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "terminal.close" => format!(
            "Close terminal {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "terminal.goal" => {
            let id = bounded_arg(args, "id").unwrap_or_default();
            match arg(args, "action") {
                Some("clear") => format!("Clear terminal goal {id}").trim_end().to_owned(),
                _ => format!("Set terminal goal {id}").trim_end().to_owned(),
            }
        }
        "terminal.list" => "List terminals".to_owned(),
        "runs.exec" => match arg(args, "command") {
            Some(command) => {
                let line = command_title(command);
                if line.is_empty() {
                    "Run command".to_owned()
                } else {
                    format!("Run {line}")
                }
            }
            None => "Run command".to_owned(),
        },
        "runs.status" => format!("Check run {}", bounded_arg(args, "id").unwrap_or_default())
            .trim_end()
            .to_owned(),
        "runs.get" => format!("Read run {}", bounded_arg(args, "id").unwrap_or_default())
            .trim_end()
            .to_owned(),
        "runs.list" => "List runs".to_owned(),
        "files.read" => format!("Read {}", bounded_arg(args, "path").unwrap_or_default())
            .trim_end()
            .to_owned(),
        "files.write" => format!("Write {}", bounded_arg(args, "path").unwrap_or_default())
            .trim_end()
            .to_owned(),
        "files.mkdir" => format!(
            "Create directory {}",
            bounded_arg(args, "path").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "files.list" => match bounded_arg(args, "path") {
            Some(path) => format!("List files {path}"),
            None => "List files".to_owned(),
        },
        "memory.append" => "Remember a memory".to_owned(),
        "memory.update" => format!(
            "Update memory {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "memory.delete" => format!(
            "Forget memory {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "memory.search" => "Search memory".to_owned(),
        "memory.list" => "List memory".to_owned(),
        "memory.export" => "Export memory".to_owned(),
        // Record content (title, scenario, steps, notes, repro) is payload: a card says what kind
        // of operation happened and which id it touched, never the recorded procedure or the
        // task.end record's body.
        "records.save" => "Save operation record".to_owned(),
        "records.update" => format!(
            "Update record {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "records.delete" => format!(
            "Delete record {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "records.restore" => format!(
            "Restore record {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "records.get" => format!(
            "Read record {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "records.search" => "Search records".to_owned(),
        "records.list" => "List records".to_owned(),
        "records.manage" => format!(
            "Purge record {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "loops.start" => format!(
            "Start repro loop for record {}",
            bounded_arg(args, "record_id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "loops.status" => format!(
            "Check loop {}",
            bounded_arg(args, "loop_id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "loops.stop" => format!(
            "Stop loop {}",
            bounded_arg(args, "loop_id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "loops.list" => "List loops".to_owned(),
        "monitor.add" => match host_port(args) {
            Some(target) => format!("Watch {target}"),
            None => "Watch host".to_owned(),
        },
        "monitor.remove" => format!(
            "Unwatch monitor {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "monitor.probe" => format!(
            "Probe monitor {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "monitor.status" => format!(
            "Check monitor {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "monitor.list" => "List monitors".to_owned(),
        "forward.add" => match bounded_arg(args, "listen") {
            Some(listen) => format!("Add forward {listen}"),
            None => "Add forward".to_owned(),
        },
        "forward.remove" => format!(
            "Remove forward {}",
            bounded_arg(args, "name").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "forward.list" => "List forwards".to_owned(),
        "plugins.list" => "List plugins".to_owned(),
        "plugins.inspect" => format!(
            "Inspect plugin {}",
            bounded_arg(args, "path").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "plugins.add" => format!(
            "Install plugin {}",
            bounded_arg(args, "path").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "plugins.remove" => format!(
            "Remove plugin {}",
            bounded_arg(args, "namespace").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "plugins.restart" => format!(
            "Restart plugin {}",
            bounded_arg(args, "namespace").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "plugins.logs" => format!(
            "Plugin logs {}",
            bounded_arg(args, "namespace").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "system.process_list" => "List processes".to_owned(),
        "system.process_kill" => format!(
            "Kill process {}",
            bounded_arg(args, "pid").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "system.net_test" => match host_port(args) {
            Some(target) => format!("Test network {target}"),
            None => "Test network reachability".to_owned(),
        },
        "host.facts" => "Read host facts".to_owned(),
        "host.restart" => "Restart host".to_owned(),
        "screen.capture" => "Capture screen".to_owned(),
        "state.get" => "Read device state".to_owned(),
        "journal.get" => format!(
            "Look up journal {}",
            bounded_arg(args, "id").unwrap_or_default()
        )
        .trim_end()
        .to_owned(),
        "journal.read" => "Read journal".to_owned(),
        "journal.day" => "Read journal day".to_owned(),
        "task.begin" => "Start task".to_owned(),
        "task.update" => "Update task".to_owned(),
        "task.end" => "End task".to_owned(),
        "task.status" => "Check task".to_owned(),
        "task.list" => "List tasks".to_owned(),
        "txn.begin" => "Begin transaction".to_owned(),
        "txn.commit" => "Commit transaction".to_owned(),
        "txn.abort" => "Abort transaction".to_owned(),
        other => one_line(other, ACTION_TITLE_MAX),
    };
    let cleaned = one_line(&title, ACTION_TITLE_MAX);
    if cleaned.is_empty() {
        one_line(tool, ACTION_TITLE_MAX)
    } else {
        cleaned
    }
}

/// The server-derived title for an ad-hoc task created for a bare AI call: first tool plus the
/// scrubbed argument title, bounded to the task-title length. Never AI copy, never payload text.
pub(crate) fn auto_task_title(tool: &str, args: &Map<String, Value>) -> String {
    let title = action_title(tool, args);
    let combined = if title == tool {
        tool.to_owned()
    } else {
        format!("{tool}: {title}")
    };
    let cleaned = one_line(&combined, TASK_TITLE_MAX_CHARS);
    if cleaned.is_empty() {
        one_line(tool, TASK_TITLE_MAX_CHARS)
    } else {
        cleaned
    }
}

/// The UI window an object a call touches lives in, for the page's action card (`None` for
/// machine-scope calls, `"browser"`/`"runs"`/`"files"` for those surfaces).
pub(crate) fn window_of(
    tool: &str,
    args: &Map<String, Value>,
    session_id: Option<&str>,
) -> Option<String> {
    if tool.starts_with("browser.") {
        return Some(
            bounded_arg(args, "target")
                .map(|target| format!("browser:{target}"))
                .unwrap_or_else(|| "browser".to_owned()),
        );
    }
    if tool.starts_with("runs.") {
        return Some("runs".to_owned());
    }
    if tool.starts_with("files.") || tool.starts_with("memory.") {
        return Some("files".to_owned());
    }
    if tool.starts_with("terminal.") {
        return session_id
            .map(|id| format!("terminal:{id}"))
            .or_else(|| Some("terminal".to_owned()));
    }
    None
}

/// One call's action card: the bounded, derived facts the page renders and the task read returns.
#[derive(Clone, Debug)]
pub(crate) struct CallCard {
    pub(crate) trace: String,
    pub(crate) tool: String,
    pub(crate) title: String,
    pub(crate) args_summary: Option<String>,
    pub(crate) task_id: Option<TaskId>,
    pub(crate) plan_step: Option<usize>,
    pub(crate) step_title: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) window: Option<String>,
    pub(crate) state: &'static str,
    pub(crate) started_at_ms: i64,
    pub(crate) ms: Option<u64>,
    pub(crate) ok: Option<bool>,
    pub(crate) error_kind: Option<String>,
    pub(crate) client_name: Option<String>,
    pub(crate) client_version: Option<String>,
}

impl CallCard {
    /// The stable JSON shape the page reads (`GET /api/local/tasks/:id`): every field is bounded
    /// and already scrubbed when the card was built.
    pub(crate) fn json(&self) -> Value {
        let mut card = json!({
            "trace": self.trace,
            "tool": self.tool,
            "title": self.title,
            "plan_step": self.plan_step,
            "step_title": self.step_title,
            "session_id": self.session_id,
            "window": self.window,
            "state": self.state,
            "started_at_ms": self.started_at_ms,
            "ms": self.ms,
            "ok": self.ok,
            "error_kind": self.error_kind,
        });
        if let Some(args) = &self.args_summary {
            card["args_summary"] = json!(args);
        }
        if let Some(task_id) = &self.task_id {
            card["task_id"] = json!(task_id.as_str());
        }
        if let Some(name) = &self.client_name {
            card["client_name"] = json!(name);
        }
        if let Some(version) = &self.client_version {
            card["client_version"] = json!(version);
        }
        card
    }
}

/// How one call's card ends: the state word, result, duration and any facts only the answer or
/// the gate knew at the end (a `task.begin`'s minted task, a created session, a resolved step).
#[derive(Clone, Debug, Default)]
pub(crate) struct CardFinish {
    pub(crate) state: Option<&'static str>,
    pub(crate) ok: Option<bool>,
    pub(crate) error_kind: Option<String>,
    pub(crate) ms: Option<u64>,
    pub(crate) task_id: Option<TaskId>,
    pub(crate) plan_step: Option<usize>,
    pub(crate) step_title: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) window: Option<String>,
}

/// The bounded recent-call ring shared by the MCP call path and the page's task read.
#[derive(Default)]
pub(crate) struct RecentCalls {
    inner: Mutex<VecDeque<CallCard>>,
}

impl RecentCalls {
    /// An empty ring.
    pub(crate) fn new() -> RecentCalls {
        RecentCalls::default()
    }

    /// Record the started card for one call, evicting the oldest when the ring is full.
    pub(crate) fn begin(&self, card: CallCard) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        inner.push_back(card);
        while inner.len() > RECENT_CALLS_MAX {
            inner.pop_front();
        }
    }

    /// Complete the newest running card with `trace` (a call has one started card), applying only
    /// the facts the ending supplied.
    pub(crate) fn finish(&self, trace: &str, finish: CardFinish) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let Some(card) = inner
            .iter_mut()
            .rev()
            .find(|card| card.trace == trace && card.state == "running")
        else {
            return;
        };
        if let Some(state) = finish.state {
            card.state = state;
        }
        if finish.ok.is_some() {
            card.ok = finish.ok;
        }
        if finish.error_kind.is_some() {
            card.error_kind = finish.error_kind;
        }
        if finish.ms.is_some() {
            card.ms = finish.ms;
        }
        if finish.task_id.is_some() {
            card.task_id = finish.task_id;
        }
        if finish.plan_step.is_some() {
            card.plan_step = finish.plan_step;
        }
        if finish.step_title.is_some() {
            card.step_title = finish.step_title;
        }
        if finish.session_id.is_some() {
            card.session_id = finish.session_id;
        }
        if finish.window.is_some() {
            card.window = finish.window;
        }
    }

    /// Bind the running card for `trace` to the auto task created for it. The card starts before
    /// the task exists (the task is created only after authorization, schema and audit preflight),
    /// so a running call and every failure branch that keeps its task need the id attached here;
    /// `finish` leaves an already-bound task id in place.
    pub(crate) fn bind_task(&self, trace: &str, task_id: &TaskId) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(card) = inner
            .iter_mut()
            .rev()
            .find(|card| card.trace == trace && card.state == "running")
        {
            card.task_id = Some(task_id.clone());
        }
    }

    /// Drop task attribution from a card whose auto task was rolled back: the card remains as the
    /// record of a failed attempt, but it must not point at a task that does not exist.
    pub(crate) fn clear_task(&self, trace: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(card) = inner
            .iter_mut()
            .rev()
            .find(|card| card.trace == trace && card.state == "running")
        {
            card.task_id = None;
        }
    }

    /// Drop every recent card bound to one of `task_ids` (an operator-cleared ended task no longer
    /// has a page record; its audit rows stay in the journal).
    pub(crate) fn remove_tasks(&self, task_ids: &[TaskId]) {
        if task_ids.is_empty() {
            return;
        }
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        inner.retain(|card| {
            card.task_id
                .as_ref()
                .is_none_or(|task_id| !task_ids.contains(task_id))
        });
    }

    /// The most recent cards bound to `task_id`, newest first, at most `limit`.
    pub(crate) fn for_task(&self, task_id: &TaskId, limit: usize) -> Vec<CallCard> {
        let inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        inner
            .iter()
            .rev()
            .filter(|card| card.task_id.as_ref() == Some(task_id))
            .take(limit)
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn browser_type_never_echoes_the_typed_text_and_urls_are_scrubbed() {
        let typed = args(json!({
            "selector": "#password",
            "text": "hunter2-SENTINEL",
            "submit": true
        }));
        let title = action_title("browser.type", &typed);
        assert_eq!(title, "Type into #password and submit");
        assert!(!title.contains("hunter2") && !title.contains("SENTINEL"));

        let clicked = action_title("browser.click", &args(json!({ "selector": "button.save" })));
        assert_eq!(clicked, "Click button.save");
        let right = action_title(
            "browser.click",
            &args(json!({ "selector": "a", "button": "right" })),
        );
        assert_eq!(right, "Right-click a");

        let open = action_title(
            "browser.open",
            &args(json!({ "url": "https://user:pw@example.com/a/b?token=SENTINEL#frag" })),
        );
        assert_eq!(open, "Open https://example.com/a/b");
        assert!(!open.contains("SENTINEL") && !open.contains("user") && !open.contains("pw"));
        let navigate = action_title(
            "browser.navigate",
            &args(json!({ "url": "https://example.com/x?secret=SENTINEL" })),
        );
        assert_eq!(navigate, "Navigate to https://example.com/x");
    }

    #[test]
    fn payload_arguments_and_commands_are_scrubbed_from_titles() {
        let write = action_title(
            "files.write",
            &args(json!({ "path": "src/a.rs", "content": "SENTINEL-BODY" })),
        );
        assert_eq!(write, "Write src/a.rs");
        let append = action_title("memory.append", &args(json!({ "text": "SENTINEL" })));
        assert_eq!(append, "Remember a memory");
        let eval = action_title("browser.eval", &args(json!({ "expression": "SENTINEL()" })));
        assert_eq!(eval, "Evaluate script in browser");

        let exec = action_title(
            "runs.exec",
            &args(json!({ "command": "curl -H 'Authorization: Bearer srm_SENTINEL' https://x" })),
        );
        assert!(exec.starts_with("Run curl"), "{exec}");
        assert!(!exec.contains("srm_SENTINEL"), "{exec}");
        assert!(!exec.contains("SENTINEL"), "{exec}");
        let terminal = action_title(
            "terminal.write",
            &args(json!({ "id": "pty-1", "data": "export TOKEN=abc\necho next" })),
        );
        assert_eq!(terminal, "Run export token=***");
    }

    #[test]
    fn auto_task_titles_are_bounded_tool_plus_summary_and_clean() {
        let title = auto_task_title(
            "browser.open",
            &args(json!({ "url": "https://example.com/very/long?q=SENTINEL" })),
        );
        assert_eq!(title, "browser.open: Open https://example.com/very/long");
        let long = auto_task_title(
            "files.write",
            &args(json!({ "path": "a".repeat(400), "content": "x" })),
        );
        assert!(
            long.chars().count() <= TASK_TITLE_MAX_CHARS,
            "{}",
            long.chars().count()
        );
        assert!(!long.contains('\n'));
        let plain = auto_task_title("browser.list", &Map::new());
        assert_eq!(plain, "browser.list: List browser tabs");
    }
}
