//! The two halves of one run: `accept` spawns and answers without waiting, `finish` reaps,
//! publishes the terminal state and writes the durable row.

use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::capabilities::files;
use crate::runs_exit::disposition_of;
use crate::runs_live::{AcceptOutcome, RunState};
use crate::runs_pending::{PendingFact, PENDING_DIGEST_MAX_BYTES};

use super::executor::{AcceptDecision, StartedRun};
use super::types::{ExecRequest, ExecResult, Record};
use super::worker::ChildSlot;
use super::{
    configure_process_group, elapsed_ms, join_capture, kill_and_reap, lock, now_ms, platform_shell,
    preview_of, record_event, spawn_capture, validate, LiveSink, Runs, RunsError, POLL_INTERVAL_MS,
};
use crate::runs_live::text::decode_all;

impl Runs {
    /// The accept half of a run: validate, confirm dedupe, reserve the id, spawn the child and
    /// start both capture threads. No waiting happens here, so a caller that asked `wait: false`
    /// can be answered before the command finishes. Every refusal (validation, cwd, key, spawn)
    /// happens here and leaves no live run behind.
    #[allow(dead_code)] // test entry point; production passes the deadline control through accept_controlled
    pub(super) fn accept(&self, request: ExecRequest) -> Result<AcceptDecision, RunsError> {
        self.accept_controlled(request, None)
    }

    /// [`Runs::accept`] with a target-side deadline/cancel control: a call that is already
    /// cancelled or past its deadline is refused before any validation, spawn or reservation, so
    /// no process and no run id exist (O10 "not-yet-started tool refused").
    pub(super) fn accept_controlled(
        &self,
        request: ExecRequest,
        control: Option<crate::remote::CallControl>,
    ) -> Result<AcceptDecision, RunsError> {
        if let Some(control) = control.as_ref() {
            if control.reason().is_some() || control.deadline_passed(now_ms()) {
                return Err(RunsError::Cancelled);
            }
        }
        validate(&request, &self.limits)?;
        let cwd = files::resolve_dir(
            &self.files_root,
            Path::new(request.cwd.as_deref().unwrap_or("")),
        )
        .map_err(RunsError::Cwd)?;
        let timeout_ms = request.timeout_ms.unwrap_or(self.limits.default_timeout_ms);

        let started_at_ms = now_ms();
        // The millisecond plus a process-local counter keeps two runs that start together distinct,
        // while the timestamp is what makes an id from a previous process unlikely to collide.
        let id = format!(
            "run-{started_at_ms}-{}",
            self.next.fetch_add(1, Ordering::Relaxed)
        );

        // The canonical request is the deterministic JSON of the accepted fields. The key and
        // `wait` are deliberately absent: two callers must not share a replay merely because they
        // used the same key and changed only the delivery preference. No hash is used — the full
        // string is compared.
        let canonical_request = serde_json::to_string(&(
            &request.command,
            &request.args,
            &request.cwd,
            &request.timeout_ms,
            &request.env,
            &request.shell,
        ))
        .expect("the accepted request fields serialize");

        // Dedupe BEFORE the spawn. A retry after a lost response only gets a replay when the
        // executor confirms the same key and request; a changed request or an over-long key is
        // refused here, with no process and no live reservation.
        let id = match self
            .live
            .accept(&id, request.idempotency_key.as_deref(), &canonical_request)
        {
            AcceptOutcome::New(reserved) => reserved,
            AcceptOutcome::Replay(existing_id) => {
                let state = self
                    .live
                    .page(&existing_id, 0)
                    .map(|page| page.state)
                    .unwrap_or(RunState::Unknown);
                return Ok(AcceptDecision::Replayed {
                    id: existing_id,
                    state,
                });
            }
            AcceptOutcome::Conflict => return Err(RunsError::IdempotencyConflict),
            AcceptOutcome::InvalidKey => return Err(RunsError::InvalidIdempotencyKey),
            // An unavailable ledger refuses before any spawn, with a typed error so a caller
            // never has to parse the sentence to tell a ledger failure from a history failure.
            AcceptOutcome::StoreUnavailable => return Err(RunsError::DedupeUnavailable),
        };

        let mut command = if request.shell {
            platform_shell(&request.command)
        } else {
            let mut command = Command::new(&request.command);
            command.args(&request.args);
            command
        };
        command
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in &request.env {
            command.env(name, value);
        }
        configure_process_group(&mut command);

        let started = Instant::now();
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                // The reservation was made before the spawn so a duplicate could be refused
                // before any side effect. It must not survive a failed spawn: a later status
                // has to say `no_such_run`, and the key must remain usable by a corrected request.
                let _removed = self.live.remove(&id);
                return Err(if error.kind() == io::ErrorKind::NotFound {
                    RunsError::ProgramNotFound
                } else {
                    RunsError::Io(error)
                });
            }
        };
        let pid = child.id();
        self.live.set_state(&id, RunState::Running);

        // Both pipes are drained on their own threads from the first byte: capping what is *kept*
        // must never stop what is *read*, or a child writing past the cap blocks on a full pipe.
        let stdout_cap = self.limits.stdout_bytes;
        let stderr_cap = self.limits.stderr_bytes;
        // Both captures publish decoded text to this run's live row while they read, so the Run
        // window follows a command that is still running instead of waiting for its exit.
        let stdout_reader = child.stdout.take().map(|stream| {
            spawn_capture(
                stream,
                stdout_cap,
                Some(LiveSink {
                    live: Arc::clone(&self.live),
                    id: id.clone(),
                }),
            )
        });
        let stderr_reader = child.stderr.take().map(|stream| {
            spawn_capture(
                stream,
                stderr_cap,
                Some(LiveSink {
                    live: Arc::clone(&self.live),
                    id: id.clone(),
                }),
            )
        });

        // Keep the child reachable from the registry until it is reaped. Both the worker and a
        // shutdown drain borrow it through this one lock, so the drain can kill a live group.
        let child: ChildSlot = Arc::new(Mutex::new(Some((pid, child))));
        let _ = lock(&self.children).insert(id.clone(), Arc::clone(&child));

        // Acceptance is recorded BEFORE the answer leaves this method. The ledger stores only a
        // bounded lowercase hex digest of the canonical request — never the command, args, env
        // or key — and the digest is already at the journal's cap when it gets there.
        let canonical_bytes = canonical_request.as_bytes();
        let request_digest = summrise_mesh::keys::hex_encode(
            &canonical_bytes[..canonical_bytes.len().min(PENDING_DIGEST_MAX_BYTES / 2)],
        );
        let fact = PendingFact {
            id: id.clone(),
            started_at_ms,
            request_digest,
        };
        if self.pending.open(&fact).is_err() {
            // No open row means no accepted answer: kill and reap the child, then release the
            // reservation so a later status says `no_such_run` and the key stays usable.
            kill_and_reap(&child);
            let _ = lock(&child).take();
            let _ = lock(&self.children).remove(&id);
            let _removed = self.live.remove(&id);
            return Err(RunsError::PendingUnavailable);
        }

        Ok(AcceptDecision::Started(StartedRun {
            id,
            command: request.command,
            args: request.args,
            cwd,
            started_at_ms,
            started,
            timeout_ms,
            child,
            pid,
            stdout_reader,
            stderr_reader,
            control,
        }))
    }

    /// The cancel reason a control reports now, if any: an explicit cancel first, then a passed
    /// deadline. `now_ms` is this device's clock.
    fn observed_cancel(
        control: Option<&crate::remote::CallControl>,
    ) -> Option<crate::remote::CancelReason> {
        let control = control?;
        control.reason().or_else(|| {
            control
                .deadline_passed(now_ms())
                .then_some(crate::remote::CancelReason::Deadline)
        })
    }

    /// The blocking half of a run: reap the child (killing its process group on timeout), join the
    /// two bounded captures, publish the ONE terminal transition and write the same durable row.
    /// Both wait modes call this single seam, so neither can skip a state or a history write.
    pub(super) fn finish(&self, run: StartedRun) -> ExecResult {
        let StartedRun {
            id,
            command,
            args,
            cwd,
            started_at_ms,
            started,
            timeout_ms,
            child,
            pid: _pid,
            stdout_reader,
            stderr_reader,
            control,
        } = run;

        let deadline = started + Duration::from_millis(timeout_ms);
        let mut timed_out = false;
        let mut cancelled: Option<crate::remote::CancelReason> = None;
        let status = loop {
            // Borrow the shared child only for one operation. A shutdown drain takes the same
            // lock between polls, so it can kill a still-live group without owning this worker.
            let observed = {
                let mut guard = lock(&child);
                match guard.as_mut() {
                    Some((_, child)) => child.try_wait(),
                    // A drain already reaped the child: there is no local observation to make.
                    None => Ok(None),
                }
            };
            match observed {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {
                    if let Some(reason) = Self::observed_cancel(control.as_ref()) {
                        cancelled = Some(reason);
                        break None;
                    }
                    if Instant::now() >= deadline {
                        timed_out = true;
                        break None;
                    }
                    thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
                }
                Err(error) => {
                    // The process already ran; a wait that cannot report a status is recorded, not
                    // turned into a failed call. The result's exit_code is null and no timeout is
                    // claimed.
                    record_event(&self.data, "runs_wait_failed", &id, &error);
                    kill_and_reap(&child);
                    break None;
                }
            }
        };

        if timed_out || cancelled.is_some() {
            kill_and_reap(&child);
        }

        let stdout = join_capture(stdout_reader);
        let stderr = join_capture(stderr_reader);
        // The captured heads decode exactly as the live stream did, so the recorded result, the
        // history previews and the Run window tell the same text.
        let stdout_text = decode_all(&stdout.bytes);
        let stderr_text = decode_all(&stderr.bytes);
        let duration_ms = elapsed_ms(started);
        let exit_code = status.and_then(|status| status.code());

        // One terminal transition for every path after accept. The facts here are the executor's
        // own observations: a confirmed code is Succeeded(0) or Failed(code), a code-less status is
        // Signalled, the expired deadline is TimedOut, and a wait we could not confirm is Unknown
        // (never a fabricated success or failure). The bounded captured heads are published with
        // the terminal state. There is exactly one finish seam, so no early return can leave a run
        // stuck in Running on either the waiting or the accepted path.
        // Output already reached the live row through the capture threads; the terminal state is
        // the one transition this half publishes.
        let finish = |state: RunState| {
            self.live.set_state(&id, state);
        };
        let terminal = if cancelled.is_some() {
            // The caller's deadline or disconnect stopped the run: the process group was killed
            // above and the live row says so honestly.
            RunState::Cancelled
        } else if timed_out {
            RunState::TimedOut
        } else {
            match status {
                Some(exit_status) => match exit_status.code() {
                    Some(0) => RunState::Succeeded(0),
                    Some(code) => RunState::Failed(code),
                    None => RunState::Signalled,
                },
                // The wait itself failed; no terminal outcome was observed. Do not invent one.
                None => RunState::Unknown,
            }
        };
        finish(terminal);

        // The one terminal close. Every observed state — including Unknown — closes through
        // `disposition_of`, so no fabricated state and no fourth disposition is introduced.
        // `finished` is only a closure disposition: this line carries no exit code and no output,
        // and it never changes the observed `terminal` or the result built below.
        let _ = self.pending.close(&id, disposition_of(terminal));
        let _ = lock(&self.children).remove(&id);
        let _ = lock(&child).take();

        let record = Record {
            id: id.clone(),
            command,
            args,
            cwd: cwd.to_string_lossy().into_owned(),
            exit_code,
            timed_out,
            duration_ms,
            started_at_ms,
            stdout_bytes: stdout.total,
            stderr_bytes: stderr.total,
            stdout_preview: preview_of(&stdout_text),
            stderr_preview: preview_of(&stderr_text),
        };
        let history_recorded = match self.append(&record) {
            Ok(()) => true,
            Err(error) => {
                record_event(&self.data, "runs_history_failed", &id, &error);
                false
            }
        };

        ExecResult {
            id,
            exit_code,
            timed_out,
            duration_ms,
            stdout: stdout_text,
            stderr: stderr_text,
            truncated: stdout.truncated || stderr.truncated,
            history_recorded,
            cancelled: cancelled.is_some(),
        }
    }
}
