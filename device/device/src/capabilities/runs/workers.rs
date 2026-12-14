//! The `wait: false` worker face: spawning a worker behind an injectable seam, releasing an
//! accepted run no worker owns, and the bounded shutdown drain.

use std::io;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::runs_exit::ExitDisposition;

use super::executor::StartedRun;
use super::worker::RegisterError;
use super::{
    kill_and_reap, lock, DrainSummary, ExecOutcome, Runs, RunsError, DRAIN_POLL_INTERVAL_MS,
};

impl Runs {
    /// The single `wait: false` worker spawn, behind an injectable seam. The caller supplies the
    /// prepared builder and worker body to `spawn`: production calls `thread::Builder::spawn`, a
    /// test injects a deterministic failure.
    ///
    /// Capacity is reserved BEFORE the thread exists. A full registry therefore refuses without
    /// ever creating a worker: the accepted child is killed, reaped and closed
    /// `worker_unavailable`, every reservation this call made is released, and the caller gets a
    /// typed refusal: never `Completed`, never an id, never a panic. On success the worker and
    /// accepted answer are exactly as before.
    pub(super) fn spawn_worker_with<F>(
        &self,
        started: StartedRun,
        spawn: F,
    ) -> Result<ExecOutcome, RunsError>
    where
        F: FnOnce(
            thread::Builder,
            Box<dyn FnOnce() + Send + 'static>,
        ) -> io::Result<thread::JoinHandle<()>>,
    {
        let id = started.id.clone();
        // No worker thread may exist before the slot is promised: a worker spawned first could take
        // the child and run the command while this caller answers `worker_unavailable` ("no run was
        // started"). Reserve, spawn, then commit.
        let reservation = match self.workers.try_reserve() {
            Ok(reservation) => reservation,
            Err(RegisterError::Full) => {
                // No worker exists, so this caller still owns the accepted child: stop and reap it
                // and release every reservation before refusing.
                self.release_unstarted(&id, Some(started));
                return Err(RunsError::WorkerUnavailable);
            }
        };
        // The slot keeps the child recoverable if thread creation itself fails: dropping
        // a `Child` on Linux would leave a zombie and a pipe owner behind. The worker
        // takes it; only a failed spawn returns it to this caller.
        let slot = Arc::new(Mutex::new(Some(started)));
        let worker = self.clone();
        let worker_slot = Arc::clone(&slot);
        let worker_id = id.clone();
        let registry = Arc::clone(&worker.workers);
        let body: Box<dyn FnOnce() + Send + 'static> = Box::new(move || {
            let run = worker_slot
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            if let Some(run) = run {
                let _ = worker.finish(run);
            }
            // An ended worker removes its own handle: the registry must never hold a
            // run that already reached its terminal seam.
            let _ = registry.take(&worker_id);
        });
        let builder = thread::Builder::new().name(format!("runs-{id}"));
        match spawn(builder, body) {
            Ok(handle) => {
                // The reservation already proved capacity, so registering cannot be refused.
                reservation.commit(id.clone(), handle);
                Ok(ExecOutcome::Accepted { id })
            }
            Err(_) => {
                // Resource pressure prevented the worker. The child is still ours: take it and
                // release the reservation with it (the guard gives the slot back on drop).
                let run = slot
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .take();
                self.release_unstarted(&id, run);
                Err(RunsError::WorkerUnavailable)
            }
        }
    }

    /// Release one accepted run that no worker owns: stop and reap its child, close the opened row
    /// `worker_unavailable`, and drop the live and children reservations. The close is attempted
    /// only for the row `accept` opened; `PendingLog::close` refuses an unknown or already closed
    /// id, so no stray close is written and its error is never allowed to replace the refusal.
    fn release_unstarted(&self, id: &str, run: Option<StartedRun>) {
        if let Some(run) = run {
            kill_and_reap(&run.child);
            let _ = lock(&run.child).take();
        }
        let _ = self.pending.close(id, ExitDisposition::WorkerUnavailable);
        let _ = lock(&self.children).remove(id);
        let _removed = self.live.remove(id);
    }

    /// Join the registered `wait: false` workers within one bounded total deadline. A worker still
    /// live at the deadline owns a child: kill that group through the stored `(pid, child)` seam
    /// and close the pending row `interrupted` — with no exit code and no output. The worker is
    /// then detached; it sees the reaped child and ends, and its own close is refused so the
    /// `interrupted` line stays the last word. No shutdown path waits unbounded.
    pub(crate) fn drain_workers(&self, deadline_ms: u64) -> DrainSummary {
        let deadline = Instant::now() + Duration::from_millis(deadline_ms);
        let mut summary = DrainSummary::default();
        for (id, handle) in self.workers.take_all() {
            // A handle left behind by a worker that already ended is reaped silently: it is not a
            // live run being drained, so it must not inflate the joined count.
            if handle.is_finished() {
                let _ = handle.join();
                continue;
            }
            loop {
                if handle.is_finished() {
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(DRAIN_POLL_INTERVAL_MS));
            }
            // A worker that ended while the deadline was being checked is joined, not killed.
            if handle.is_finished() {
                let _ = handle.join();
                summary.joined += 1;
                continue;
            }
            let child = lock(&self.children).get(&id).cloned();
            if let Some(child) = child {
                kill_and_reap(&child);
            }
            let _ = self.pending.close(&id, ExitDisposition::Interrupted);
            summary.interrupted += 1;
            drop(handle);
        }
        summary
    }

    /// Close every still-open pending row `interrupted`, without spawning, killing or waiting for a
    /// worker. The supervised restart calls this on its pre-exit thread: by then the answer has been
    /// written, the process is about to disappear and no exit code was observed for any of these
    /// runs. There is deliberately no history row and no `finished` disposition here.
    pub(crate) fn close_open_pending(&self) -> usize {
        let mut closed = 0;
        for id in self.pending.open_ids() {
            if self
                .pending
                .close(&id, ExitDisposition::Interrupted)
                .is_ok()
            {
                closed += 1;
            }
        }
        closed
    }
}
