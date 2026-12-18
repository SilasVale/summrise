//! The shapes a run is reported in: the limits enforced, the request accepted, the result
//! returned, and the history row written.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    DEFAULT_TIMEOUT_MS, HISTORY_LINES, MAX_COMMAND_BYTES, MAX_ENV_VALUE_BYTES, MAX_ENV_VARS,
    MAX_STDERR_BYTES, MAX_STDOUT_BYTES, MAX_TIMEOUT_MS,
};
use crate::runs_live::RunState;

/// The limits a registry enforces; they are data so a test can use a small history and a short cap
/// instead of writing ten thousand runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The bytes of stdout retained per run.
    pub stdout_bytes: usize,
    /// The bytes of stderr retained per run.
    pub stderr_bytes: usize,
    /// The timeout used when the request names none.
    pub default_timeout_ms: u64,
    /// The longest timeout a request may name.
    pub max_timeout_ms: u64,
    /// The most environment variables a request may set.
    pub max_env_vars: usize,
    /// The most bytes one environment value may carry.
    pub max_env_value_bytes: usize,
    /// The most bytes a command line and its arguments may carry together.
    pub max_command_bytes: usize,
    /// The rows the current history file holds before rotation.
    pub history_lines: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            stdout_bytes: MAX_STDOUT_BYTES,
            stderr_bytes: MAX_STDERR_BYTES,
            default_timeout_ms: DEFAULT_TIMEOUT_MS,
            max_timeout_ms: MAX_TIMEOUT_MS,
            max_env_vars: MAX_ENV_VARS,
            max_env_value_bytes: MAX_ENV_VALUE_BYTES,
            max_command_bytes: MAX_COMMAND_BYTES,
            history_lines: HISTORY_LINES,
        }
    }
}

/// What `runs.exec` was asked to run, after the wire has been parsed but before validation.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct ExecRequest {
    /// The program (`argv[0]`), or the whole shell command line when [`ExecRequest::shell`] is set.
    pub command: String,
    /// The program's arguments; unused when `shell` is set.
    pub args: Vec<String>,
    /// A directory relative to the files root, or `None` for the root itself.
    pub cwd: Option<String>,
    /// The timeout in milliseconds, or `None` for [`Limits::default_timeout_ms`].
    pub timeout_ms: Option<u64>,
    /// Environment variables set for this process, on top of the device's own environment.
    pub env: BTreeMap<String, String>,
    /// Run the command through the platform shell instead of executing it as an argv array.
    pub shell: bool,
    /// The executor-confirmed idempotency key. A retry that presents the same key and an identical
    /// canonical request replays the original run instead of spawning a second process. It is not
    /// part of the canonical request and never reaches the durable history.
    #[serde(default)]
    pub idempotency_key: Option<String>,
    /// Whether the call waits for the child and returns its result (`true`, the default) or only
    /// accepts the run and returns its id immediately (`false`). This is a delivery preference,
    /// not an accepted execution field: it is deliberately absent from the canonical request used
    /// for idempotency, so a retry may change `wait` without conflicting.
    #[serde(default)]
    pub wait: Option<bool>,
}

/// One run's result as the tool returns it.
///
/// `stdout` and `stderr` are the retained heads, decoded as UTF-8 with replacement for invalid
/// bytes; `truncated` is true when either cap was exceeded or capture lacks known clean EOF (including
/// a read error or detected reader panic/poison). A null `exit_code` with
/// `timed_out: true` means the timeout killed the process group; a null `exit_code` with
/// `timed_out: false` means the process ended from a signal rather than an exit status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ExecResult {
    /// The run's id, also the key `runs.get` takes.
    pub id: String,
    /// The process's exit status, or `None` when it was killed or timed out.
    pub exit_code: Option<i32>,
    /// Whether the timeout expired and the process group was killed.
    pub timed_out: bool,
    /// How long the run took, in milliseconds.
    pub duration_ms: u64,
    /// The retained head of standard output.
    pub stdout: String,
    /// The retained head of standard error.
    pub stderr: String,
    /// Whether a cap or incomplete capture may have omitted stream data.
    pub truncated: bool,
    /// Whether the history row was written. A false means the command ran and was captured but its
    /// row could not be appended; the failure is in `<data>/events.jsonl` as `runs_history_failed`.
    pub history_recorded: bool,
    /// Whether the caller's deadline/disconnect cancelled the run: the process group was killed
    /// and the live state is `cancelled`. Additive and omitted when false, so every existing wire
    /// result is byte-identical.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
}

/// What the executor's keyed entry point returns.
///
/// A replay carries only facts the executor already holds — the accepted id and the state it can
/// confirm. It has no exit code, duration or output of its own: inventing those would turn "the
/// answer was lost" into a fabricated result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ExecOutcome {
    /// This call reserved a run, spawned a child and reaped it.
    Completed(ExecResult),
    /// This call reserved a run and spawned a child, but answered before reaping it. A blocking
    /// worker still owns the child, drains both pipes, reaps on timeout and writes the durable row.
    Accepted {
        /// The id a client queries with `runs.status` / `runs.get`.
        id: String,
    },
    /// The key was already accepted for an identical request; no second process was spawned.
    Replayed {
        /// The id of the original, replayed run.
        id: String,
        /// The state the executor holds for that run.
        state: RunState,
    },
}

/// One run as the history records it: no output bodies, only their sizes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// The run's id.
    pub id: String,
    /// The program or shell command line that was run.
    pub command: String,
    /// The argv arguments; empty for a shell run.
    pub args: Vec<String>,
    /// The resolved working directory, an absolute path.
    pub cwd: String,
    /// The exit status, or `None` when killed or timed out.
    pub exit_code: Option<i32>,
    /// Whether the timeout killed the process group.
    pub timed_out: bool,
    /// How long the run took, in milliseconds.
    pub duration_ms: u64,
    /// When the run started, in Unix milliseconds.
    pub started_at_ms: u64,
    /// Standard output bytes observed before handoff, possibly a lower bound; no completeness field.
    pub stdout_bytes: u64,
    /// Standard error bytes observed before handoff, possibly a lower bound; no completeness field.
    pub stderr_bytes: u64,
    /// The first [`super::PREVIEW_CHARS`] characters of standard output, with common credential shapes
    /// replaced by `***`. Empty for rows written before the field existed.
    #[serde(default)]
    pub stdout_preview: String,
    /// The same for standard error.
    #[serde(default)]
    pub stderr_preview: String,
}
