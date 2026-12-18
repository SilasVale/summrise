//! The runs executor handle and the accept-half shapes it hands to its blocking half.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::runs_live::{LiveRuns, RunState};
use crate::runs_pending::PendingLog;

use super::worker::{ChildSlot, WorkerRegistry};
use super::{CaptureTask, Limits};

/// The device's one runs registry: the files root `cwd` resolves against and the history file.
///
/// Every field is `Arc`-shared so a clone is a cheap handle to the *same* registry. `wait: false`
/// gives that clone to the blocking worker that reaps the child and writes the history row after
/// the caller has already been answered; the lock, counter and live store stay single and shared.
#[derive(Clone)]
pub struct Runs {
    /// The root `files` is sandboxed to.
    pub(super) files_root: Arc<PathBuf>,
    /// `<data>/runs.jsonl` and `<data>/runs.1.jsonl`.
    pub(super) data: Arc<PathBuf>,
    pub(super) limits: Arc<Limits>,
    /// Serializes appends, rotation and history reads, so a list never sees a half-rotated pair.
    pub(super) history_lock: Arc<Mutex<()>>,
    /// Makes an id unique within the process even when two runs start in the same millisecond.
    pub(super) next: Arc<AtomicU64>,
    /// The boot-scoped record of runs this executor accepted: their confirmed state and a bounded
    /// window of captured output. Shared by `Arc` so a caller can observe it after an exec returns.
    pub(super) live: Arc<LiveRuns>,
    /// The exit-durable acceptance ledger. `Arc`-shared so every clone writes to the same two
    /// files under one lock, including the worker that answers `wait: false`.
    pub(super) pending: Arc<PendingLog>,
    /// The bounded set of `wait: false` workers. A slot is reserved before its thread exists and
    /// ended threads are reaped before a new slot is handed out, so this holds only runs still
    /// being reaped.
    pub(super) workers: Arc<WorkerRegistry>,
    /// Every accepted child stays reachable here until it is reaped, so the shutdown drain can
    /// kill a still-live group without owning the worker that would otherwise reap it.
    pub(super) children: Arc<Mutex<HashMap<String, ChildSlot>>>,
}

/// What the accept half decided before any wait happens.
pub(super) enum AcceptDecision {
    /// A child was spawned and its capture threads started; the blocking half still owes a reap,
    /// a terminal state and a durable row.
    Started(StartedRun),
    /// A live key replayed an earlier run; no child was spawned by this call.
    Replayed { id: String, state: RunState },
}

/// Everything the blocking half owns after the accept half hands it a child. `Child` and the two
/// capture tasks are `Send`, so the worker can own this on a thread of its own.
pub(super) struct StartedRun {
    pub(super) id: String,
    pub(super) command: String,
    pub(super) args: Vec<String>,
    pub(super) cwd: PathBuf,
    pub(super) started_at_ms: u64,
    pub(super) started: Instant,
    pub(super) timeout_ms: u64,
    /// The child stays behind this shared lock so a shutdown drain can reach its group while the
    /// worker is still reaping it. The worker borrows it, never hides it.
    pub(super) child: ChildSlot,
    pub(super) pid: u32,
    pub(super) stdout_reader: Option<CaptureTask>,
    pub(super) stderr_reader: Option<CaptureTask>,
    /// The target-side deadline/cancel control of the forwarded call, when this run is a
    /// synchronous (`wait: true`) call. An async run carries `None` so a caller disconnect never
    /// cancels it.
    pub(super) control: Option<crate::remote::CallControl>,
}
