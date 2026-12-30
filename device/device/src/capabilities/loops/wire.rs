//! The repro-loop report shapes written to `<data>/loops.jsonl` and returned by `loops.*`.
//!
//! A report is bounded: identities, counters, timestamps, a per-iteration action log with tool
//! names, outcome words, exit codes, run ids and bounded errors, and a `failure_preview` of at
//! most 1 KiB. Raw stdout/stderr, screenshots and file bodies never enter a report; the run id is
//! the pointer to the full output in `runs.jsonl` / the terminal session.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One action's outcome inside one iteration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionLog {
    /// The tool the action named.
    pub tool: String,
    /// `ok` or `failed`.
    pub outcome: String,
    /// The process exit code a `runs.exec` action returned, when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    /// The run id a `runs.exec` action produced, when any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// A bounded error sentence when the call or an expectation failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// One iteration's result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IterationLog {
    /// 1-based iteration number.
    pub iteration: u64,
    /// When the iteration started (Unix ms).
    pub started_at_ms: i64,
    /// How long it took (ms).
    pub duration_ms: u64,
    /// Whether every action passed.
    pub ok: bool,
    /// Each action attempted so far, in order.
    pub actions: Vec<ActionLog>,
    /// A bounded preview (<= 1 KiB) of the first failing action's error/output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_preview: Option<String>,
}

/// One loop's report: its identity, requested parameters, state and bounded results.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopReport {
    /// `loop-<device16>-<boot>-<seq>`.
    pub loop_id: String,
    /// The operation record the actions came from.
    pub record_id: String,
    /// The record revision captured at start.
    pub record_revision: u64,
    /// The record title at start (for list/status headers).
    #[serde(default)]
    pub record_title: String,
    /// SHA-256 hex of the captured action list (`actions_hash`).
    pub actions_hash: String,
    /// `running`, `ok`, `failed`, `stopped` or `interrupted`.
    pub state: String,
    /// Requested iteration count.
    pub iterations: u64,
    /// Iterations finished so far.
    pub completed_iterations: u64,
    /// The iteration currently running (0 before the first starts).
    #[serde(default)]
    pub current_iteration: u64,
    /// Failed iterations so far.
    pub failures: u64,
    /// The first failed iteration, when any.
    #[serde(default)]
    pub failed_iteration: Option<u64>,
    /// The latest failure sentence (bounded).
    #[serde(default)]
    pub last_error: Option<String>,
    /// When the loop started (Unix ms).
    pub started_at_ms: i64,
    /// When it reached a terminal state.
    #[serde(default)]
    pub ended_at_ms: Option<i64>,
    /// Why it stopped (`stop_requested`, `operator_stopped`, `max_duration`, `failed`, ...).
    #[serde(default)]
    pub stop_reason: Option<String>,
    /// The holder identity that started it.
    pub started_by: String,
    /// The task that started it, when one was bound.
    #[serde(default)]
    pub task_id: Option<String>,
    /// Interval between iterations (ms).
    pub interval_ms: u64,
    /// Whether the first failed iteration stops the loop.
    pub stop_on_failure: bool,
    /// The overall time budget (ms).
    pub max_duration_ms: u64,
    /// How many actions one iteration runs.
    pub actions_count: u64,
    /// Per-iteration results (oldest first). Bounded by the loops file cap.
    #[serde(default)]
    pub iterations_log: Vec<IterationLog>,
    /// Whether old iteration rows were dropped to stay inside the file cap.
    #[serde(default)]
    pub iterations_truncated: bool,
    /// A <= 1 KiB preview of the latest failure, for `loops.list`.
    #[serde(default)]
    pub failure_preview: Option<String>,
    /// Idempotency key hash, when one was supplied (never the raw key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_hash: Option<String>,
    /// The canonical start parameters the key was first used with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_signature: Option<String>,
}

impl LoopReport {
    /// Whether this loop is still running.
    pub fn is_running(&self) -> bool {
        self.state == "running"
    }

    /// The `loops.status` / `loops.start` view: every design field plus the iteration log.
    pub fn status_json(&self) -> Value {
        let iteration = if self.state == "running" {
            self.current_iteration.max(self.completed_iterations)
        } else {
            self.completed_iterations
        };
        let mut value = json!({
            "loop_id": self.loop_id,
            "state": self.state,
            "iteration": iteration,
            "iterations": self.iterations,
            "completed_iterations": self.completed_iterations,
            "failures": self.failures,
            "failed_iteration": self.failed_iteration,
            "last_error": self.last_error,
            "started_at_ms": self.started_at_ms,
            "ended_at_ms": self.ended_at_ms,
            "stop_reason": self.stop_reason,
            "record_id": self.record_id,
            "record_title": self.record_title,
            "record_revision": self.record_revision,
            "actions_hash": self.actions_hash,
            "actions_count": self.actions_count,
            "started_by": self.started_by,
            "task_id": self.task_id,
            "interval_ms": self.interval_ms,
            "stop_on_failure": self.stop_on_failure,
            "max_duration_ms": self.max_duration_ms,
            "iterations_log": self.iterations_log,
            "iterations_truncated": self.iterations_truncated,
            "failure_preview": self.failure_preview,
        });
        if self.state == "running" {
            value["stop_requested"] = json!(false);
        }
        value
    }

    /// The compact `loops.list` summary: the header plus the latest iteration (for the page's
    /// failure action/preview), never the whole iteration log.
    pub fn summary_json(&self) -> Value {
        let mut value = self.status_json();
        if let Value::Object(map) = &mut value {
            map.remove("iterations_log");
            map.insert(
                "last_iteration".to_owned(),
                self.iterations_log
                    .last()
                    .and_then(|iteration| serde_json::to_value(iteration).ok())
                    .unwrap_or(Value::Null),
            );
            map.insert(
                "failed_iteration_log".to_owned(),
                self.failed_iteration
                    .and_then(|number| {
                        self.iterations_log
                            .iter()
                            .find(|iteration| iteration.iteration == number)
                    })
                    .and_then(|iteration| serde_json::to_value(iteration).ok())
                    .unwrap_or(Value::Null),
            );
        }
        value
    }
}

/// The `last_loop` object `records.get` derives for one record.
pub fn last_loop_json(report: &LoopReport) -> Value {
    let mut value = json!({
        "loop_id": report.loop_id,
        "state": report.state,
        "at_ms": report.ended_at_ms.unwrap_or(report.started_at_ms),
        "record_revision": report.record_revision,
    });
    if let Some(failed) = report.failed_iteration {
        value["failed_iteration"] = json!(failed);
    }
    value
}

/// The `active_loop` object `records.get` derives for one record.
pub fn active_loop_json(report: &LoopReport) -> Value {
    json!({
        "loop_id": report.loop_id,
        "state": report.state,
        "iteration": report.current_iteration.max(report.completed_iterations),
        "completed_iterations": report.completed_iterations,
        "failures": report.failures,
        "started_at_ms": report.started_at_ms,
        "record_revision": report.record_revision,
    })
}
