//! The runs executor's construction and entry points: the limit-carrying constructors, the
//! blocking convenience wrapper and the keyed entry the wire calls.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use crate::runs_live::{LiveRuns, RunState};
use crate::runs_pending::PendingLog;

use super::executor::{AcceptDecision, Runs};
use super::types::{ExecOutcome, ExecRequest, ExecResult, Limits};
use super::worker::WorkerRegistry;
use super::{RunsError, MAX_WORKERS};

impl Runs {
    /// A registry with the production limits.
    pub fn new(data: &Path, files_root: &Path) -> Runs {
        Runs::with_limits(data, files_root, Limits::default())
    }

    /// A registry with the caller's limits; a test uses a small history and cap.
    ///
    /// Production opens the bounded private ledger over `data` here, so a lost-response retry
    /// after a restart replays the original id instead of spawning a second process. A ledger
    /// that cannot be opened is remembered by the store and refuses every accept before spawn.
    pub fn with_limits(data: &Path, files_root: &Path, limits: Limits) -> Runs {
        Runs::with_live(
            data,
            files_root,
            limits,
            std::sync::Arc::new(LiveRuns::load(data)),
        )
    }

    /// A registry over a caller-supplied live store. Production builds one store per boot; tests
    /// keep a handle to it so they can observe the lifecycle without reading a persisted file.
    pub(crate) fn with_live(
        data: &Path,
        files_root: &Path,
        limits: Limits,
        live: std::sync::Arc<LiveRuns>,
    ) -> Runs {
        Runs::with_exit(
            data,
            files_root,
            limits,
            live,
            Arc::new(PendingLog::new(data)),
        )
    }

    /// The exit-durable seam: a caller-supplied pending ledger, shared by every clone of the
    /// registry so the accept that answers and the worker that finishes write the same journal.
    pub(crate) fn with_exit(
        data: &Path,
        files_root: &Path,
        limits: Limits,
        live: std::sync::Arc<LiveRuns>,
        pending: std::sync::Arc<PendingLog>,
    ) -> Runs {
        Runs {
            files_root: Arc::new(files_root.to_path_buf()),
            data: Arc::new(data.to_path_buf()),
            limits: Arc::new(limits),
            history_lock: Arc::new(Mutex::new(())),
            next: Arc::new(AtomicU64::new(0)),
            live,
            pending,
            workers: Arc::new(WorkerRegistry::new(MAX_WORKERS)),
            children: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Run one command and record it in the history, returning the completed-result shape.
    ///
    /// Clients go through [`Runs::exec_with_key`]: it is the entry point that can answer a replay
    /// without spawning. This convenience wrapper exists for internal callers and tests that have
    /// no keyed wire answer to render; the wire path uses the outcome-returning method directly.
    #[allow(dead_code)]
    pub fn exec(&self, request: ExecRequest) -> Result<ExecResult, RunsError> {
        match self.exec_with_key(request)? {
            ExecOutcome::Completed(result) => Ok(result),
            ExecOutcome::Accepted { .. } => {
                // This blocking wrapper has no child of its own to wait on and must not invent a
                // result for one the worker still owns. Only wire clients ask for `wait: false`,
                // and they call `exec_with_key` directly, so this arm is unreachable in practice.
                panic!("Runs::exec cannot answer wait:false; use exec_with_key")
            }
            ExecOutcome::Replayed { id, state } => {
                // No process was spawned for this call. The executor's id and state are the only
                // replay facts; a missing duration is left at zero rather than invented, and a
                // run still running or unconfirmed carries no exit code. Wire clients use
                // `exec_with_key` directly, so these convenience fields never reach them.
                //
                // The live row is not guaranteed: a replay can be answered from the durable key
                // ledger after a restart or eviction, when no live page exists. Report that as the
                // typed missing-run error instead of panicking on a row the caller cannot see.
                let Some(page) = self.live.page(&id, 0) else {
                    return Err(RunsError::UnknownRun);
                };
                let history_recorded = self.get(&id).is_ok();
                Ok(ExecResult {
                    id,
                    exit_code: match state {
                        RunState::Succeeded(code) | RunState::Failed(code) => Some(code),
                        _ => None,
                    },
                    timed_out: state == RunState::TimedOut,
                    duration_ms: 0,
                    stdout: String::from_utf8_lossy(&page.output).into_owned(),
                    stderr: String::new(),
                    truncated: page.truncated,
                    history_recorded,
                    cancelled: false,
                })
            }
        }
    }

    /// Run one command with executor-confirmed dedupe. `wait: true` (or an absent field) keeps the
    /// original synchronous answer; `wait: false` answers with the accepted id at once while a
    /// blocking worker that owns a clone of this registry reaps the child and writes the row.
    pub(crate) fn exec_with_key(&self, request: ExecRequest) -> Result<ExecOutcome, RunsError> {
        self.exec_with_key_cancellable(request, None)
    }

    /// [`Runs::exec_with_key`] with a target-side deadline/cancel control (O10). A synchronous
    /// (`wait: true`) run observes the control and kills its process group on cancel; a
    /// `wait: false` run does not carry it, so an async run continues after the caller leaves.
    pub(crate) fn exec_with_key_cancellable(
        &self,
        request: ExecRequest,
        control: Option<crate::remote::CallControl>,
    ) -> Result<ExecOutcome, RunsError> {
        self.exec_with_key_cancellable_notified(request, control, |_| {})
    }

    /// [`Runs::exec_with_key_cancellable`] with an accept notification: `on_accept` sees the id of
    /// the run this call newly started *before* a synchronous run waits for its child. The MCP
    /// layer uses it to attribute the run's session to the task while the command is still
    /// running, so the desktop Run window can follow the live output. A replay starts no run and
    /// does not call it; a run that never got a worker does not call it either.
    pub(crate) fn exec_with_key_cancellable_notified(
        &self,
        request: ExecRequest,
        control: Option<crate::remote::CallControl>,
        on_accept: impl FnOnce(&str),
    ) -> Result<ExecOutcome, RunsError> {
        let wait = request.wait.unwrap_or(true);
        let control = if wait { control } else { None };
        match self.accept_controlled(request, control)? {
            AcceptDecision::Replayed { id, state } => Ok(ExecOutcome::Replayed { id, state }),
            AcceptDecision::Started(started) if wait => {
                on_accept(&started.id);
                Ok(ExecOutcome::Completed(self.finish(started)))
            }
            // The real worker spawn delegates to the seam below; production and the failure
            // witness differ only in whether the prepared worker body ever starts.
            AcceptDecision::Started(started) => {
                let outcome =
                    self.spawn_worker_with(started, |builder, body| builder.spawn(body))?;
                if let ExecOutcome::Accepted { id } = &outcome {
                    on_accept(id);
                }
                Ok(outcome)
            }
        }
    }
}
