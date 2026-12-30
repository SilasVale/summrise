//! The repro-loops capability (`docs/CONNECT-MCP.md` "Repro loops").
//!
//! A loop is a device job: `loops.start` validates the record's `repro.actions` synchronously
//! (whitelist, credential/profile/policy permission without an approval prompt, tool-schema
//! validity, `workspace_root` containment), then returns while a background worker runs the
//! actions sequentially, iteration after iteration. One loop runs per device at a time; a loop is
//! not nested; it survives the ending of the task that started it; a restart marks it
//! `interrupted` and never resumes it; `loops.stop` and the operator's global pause/Stop AI Work
//! end it after the current action. Reports live in `<data>/loops.jsonl` (newest 50 loops, at most
//! 1 MiB) and carry only bounded summaries and a <= 1 KiB failure preview, never raw output.
//!
//! The worker never authorizes anything itself: every action goes through the [`LoopDriver`],
//! which is built from the calling credential and re-runs the same authorization, approval-policy
//! and dispatch path an ordinary tool call uses. The driver is supplied by the MCP layer, so this
//! module can be tested with a scripted driver and the device can be tested end to end.

mod store;
mod tools;
mod wire;
mod worker;

#[cfg(test)]
mod tests;

pub use store::Loops;
#[cfg(test)]
pub use tools::names;
pub use tools::{call, owns};

use std::future::Future;
use std::pin::Pin;

use crate::capabilities::records::ReproAction;
use serde_json::{json, Value};

/// The most bytes of a failure preview (or `last_error`) a report stores.
pub const FAILURE_PREVIEW_BYTES: usize = 1024;

/// A preflight refusal from the loop driver: a closed code, a sentence and structured facts.
#[derive(Clone, Debug)]
pub struct LoopRefusal {
    /// `loop_tool_denied`, `record_invalid` or `loop_not_ready`.
    pub code: &'static str,
    /// The cause, naming the action and the tool.
    pub message: String,
    /// Structured facts (`code`, `tool`, `reason`, `next`, `field`, ...).
    pub data: Value,
}

impl LoopRefusal {
    /// The action's tool is not in the loop whitelist, not allowed to this credential/profile,
    /// would require an approval prompt, or is otherwise not runnable unattended.
    pub fn tool_denied(tool: &str, reason: &str, detail: impl Into<String>) -> LoopRefusal {
        let detail = detail.into();
        LoopRefusal {
            code: "loop_tool_denied",
            message: format!("tool {tool} is not loopable ({reason}): {detail}"),
            data: json!({
                "code": "loop_tool_denied",
                "tool": tool,
                "reason": reason,
                "message": detail,
                "next": "use a tool in the loop whitelist that your current credential, profile and approval policy already allow (a tool that would need approval is refused, never prompted), or ask the operator to change the tool policy; changing the approval policy is never part of starting a loop",
            }),
        }
    }

    /// The action's arguments are invalid for its tool, or a path leaves `workspace_root`.
    pub fn invalid(index: usize, field: &str, message: impl Into<String>) -> LoopRefusal {
        let message = message.into();
        let field_name = format!("repro.actions[{index}].{field}");
        LoopRefusal {
            code: "record_invalid",
            message: format!("{field_name}: {message}"),
            data: json!({
                "code": "record_invalid",
                "field": field_name,
                "message": message,
                "next": "fix the record's repro action with records.update, then start the loop again; nothing ran",
            }),
        }
    }
}

/// The per-action context the worker hands the driver: which loop, who started it, under which
/// task, and which iteration.
#[derive(Clone, Debug)]
pub struct LoopExecMeta {
    /// The loop id the action runs under.
    pub loop_id: String,
    /// The task that started it, when one was bound.
    pub task_id: Option<String>,
    /// The 1-based iteration number.
    pub iteration: u64,
    /// The record's `repro.workspace_root` captured at start (the base the action paths resolve
    /// against before they are rewritten for the tool's own path convention).
    pub workspace_root: String,
}

/// What the driver observed from one action call. `call_ok` is whether the tool call itself
/// succeeded; `executed_ok` additionally requires a zero exit code for a `runs.exec` action.
#[derive(Clone, Debug, Default)]
pub struct LoopActionResult {
    /// The tool call returned success (no error).
    pub call_ok: bool,
    /// The call succeeded and (for `runs.exec`) the process exited 0.
    pub executed_ok: bool,
    /// The process exit code, when the tool was `runs.exec` and the process ran.
    pub exit_code: Option<i32>,
    /// The run id a `runs.exec` action produced.
    pub run_id: Option<String>,
    /// The text `expect.output_matches` / `output_not_matches` inspect: stdout+stderr for a run,
    /// the `content` field for `files.read`, or the raw tool answer.
    pub output: String,
    /// A bounded error sentence for the failure preview.
    pub error: Option<String>,
}

/// The future one action call returns.
pub type LoopFuture = Pin<Box<dyn Future<Output = LoopActionResult> + Send>>;

/// What the loop worker needs from the device: preflight one action under the starting holder's
/// authority, execute one action through the ordinary tool dispatch, and report whether the
/// operator's global pause/Stop AI Work is active.
pub trait LoopDriver: Send + Sync {
    /// Synchronously validate one action before any loop starts: whitelist, credential/profile,
    /// approval policy (a tool that would ask is denied, never prompted), the tool's argument
    /// schema/semantic rules, and `workspace_root` containment. Refuses with `loop_tool_denied`
    /// for permission/approval/whitelist reasons or `record_invalid` for argument/path reasons.
    fn preflight(
        &self,
        index: usize,
        action: &ReproAction,
        workspace_root: &str,
    ) -> Result<(), LoopRefusal>;

    /// Execute one action through the ordinary tool dispatch and audit path, returning a bounded
    /// observation. Must never prompt for approval: preflight already refused anything that would.
    fn execute(&self, action: ReproAction, meta: LoopExecMeta) -> LoopFuture;

    /// Whether the operator's global pause / Stop AI Work is active.
    fn globally_stopped(&self) -> bool;
}

/// The canonical hash of the captured action list, recorded in the report so a reader can tell
/// which revision of the actions a loop ran (traceability, not authorization).
pub fn actions_hash(actions: &[ReproAction]) -> String {
    let bytes = serde_json::to_vec(actions).unwrap_or_default();
    crate::capabilities::records::sha256_hex(&bytes)
}

/// A bounded preview of a failure: at most 1 KiB on a character boundary, with control
/// characters other than newlines/tabs made visible as spaces. The head is kept and a cut is
/// marked with an ellipsis.
pub fn failure_preview(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_control() && !matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            }
        })
        .collect();
    bound_bytes(cleaned.trim(), FAILURE_PREVIEW_BYTES)
}

/// Truncate a string to at most `max_bytes` on a character boundary (used for `last_error`).
pub fn bound_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    // The ellipsis is three UTF-8 bytes, so the kept prefix leaves room for it; the result is
    // never longer than `max_bytes`.
    if max_bytes < '…'.len_utf8() {
        return String::new();
    }
    let mut end = max_bytes - '…'.len_utf8();
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}
