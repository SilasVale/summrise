//! In-flight operator call registry: every admitted call's `CallControl`, task/session binding and
//! a done signal so takeover/end can cancel and drain bounded work.
//!
//! Entries are registered once the call's task/session binding is known (before the pause/policy
//! gates) and removed by an RAII guard on every exit path. Cancellation is idempotent and first
//! reason wins (`CallControl`): operator cancel/takeover/end cancels the capability's control and
//! any pending approval of the trace; a capability that observes the control (e.g. `runs.exec`)
//! stops cleanly and the call ends as `cancelled` in the audit log.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::remote::{CallControl, CancelReason};

mod sessions;

/// One live call as the operator read model sees it.
#[derive(Clone)]
pub(crate) struct InFlightCall {
    pub(crate) trace: String,
    pub(crate) tool: String,
    pub(crate) task_id: Option<String>,
    pub(crate) session_ids: Vec<String>,
    pub(crate) holder_kind: String,
    pub(crate) started_ms: i64,
    pub(crate) approval_id: Option<String>,
    pub(crate) control: CallControl,
    done: tokio::sync::watch::Sender<bool>,
}

struct Inner {
    entries: HashMap<String, InFlightCall>,
    next_guard: u64,
}

/// The boot-scoped in-flight call table.
pub(crate) struct OperatorCalls {
    inner: Mutex<Inner>,
    next_guard: AtomicU64,
    /// Live stateful `/mcp` session bindings (stateful disconnect observation, D10).
    sessions: sessions::OperatorSessions,
}

impl OperatorCalls {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                entries: HashMap::new(),
                next_guard: 0,
            }),
            next_guard: AtomicU64::new(1),
            sessions: sessions::OperatorSessions::new(),
        }
    }

    /// Record one dispatched stateful `/mcp` call under its transport session id.
    pub(crate) fn session_begin(
        &self,
        sid: &str,
        handle: &crate::mcp::SessionHandle,
        control: &CallControl,
    ) {
        self.sessions
            .begin(sid, std::sync::Arc::clone(handle), control);
    }

    /// Forget a finished call's control (the session binding stays until close).
    pub(crate) fn session_end(&self, sid: &str, control: &CallControl) {
        self.sessions.end(sid, control);
    }

    /// Register a request-wise stream as soon as the transport creates it, before its handler
    /// runs, so a fast drop reaches the exact request. `is_call` marks a `tools/call` request.
    pub(crate) fn request_open(
        &self,
        sid: &str,
        handle: &crate::mcp::SessionHandle,
        rid: &str,
        is_call: bool,
    ) {
        self.sessions
            .open_request(sid, std::sync::Arc::clone(handle), rid, is_call);
    }

    /// Take a dispatched `tools/call` request's control. `abandoned` is true when its stream
    /// dropped before the handler got here: the call must not run.
    pub(crate) fn request_begin(
        &self,
        sid: &str,
        rid: &str,
        handle: &crate::mcp::SessionHandle,
    ) -> (CallControl, bool) {
        self.sessions
            .begin_request(sid, rid, std::sync::Arc::clone(handle))
    }

    /// Forget a finished request's control; the session binding stays until close.
    pub(crate) fn request_end(&self, sid: &str, rid: &str, control: &CallControl) {
        self.sessions.end_request(sid, rid, control);
    }

    /// One abandoned request-wise stream: cancel only that request's call, and look up the
    /// in-flight call still registered for its control.
    pub(crate) fn request_gone(
        &self,
        sid: &str,
        rid: &str,
        is_call: bool,
    ) -> Option<sessions::GoneRequest> {
        let mut gone = self.sessions.drop_request(sid, rid, is_call)?;
        let inner = self.lock();
        for entry in inner.entries.values() {
            if entry.control.same_signal(&gone.control) {
                gone.in_flight
                    .push((entry.task_id.clone(), entry.trace.clone()));
            }
        }
        Some(gone)
    }

    /// Take a closed stateful session's binding plus the in-flight calls still on its controls.
    /// The caller cancels those controls and marks the affected running tasks `ai_detached`.
    pub(crate) fn session_gone(&self, sid: &str) -> Option<sessions::ClosedSession> {
        let mut closed = self.sessions.take(sid)?;
        let inner = self.lock();
        for entry in inner.entries.values() {
            if closed
                .controls
                .iter()
                .any(|control| entry.control.same_signal(control))
            {
                closed
                    .in_flight
                    .push((entry.task_id.clone(), entry.trace.clone()));
            }
        }
        Some(closed)
    }

    /// Register one dispatched call. The returned guard removes it and signals its `done` watch on
    /// drop, so a drain waiter never hangs on a finished call.
    pub(crate) fn register(
        self: &Arc<Self>,
        trace: &str,
        tool: &str,
        task_id: Option<&str>,
        session_ids: Vec<String>,
        holder_kind: &str,
        control: &CallControl,
        started_ms: i64,
    ) -> CallGuard {
        let (done, _) = tokio::sync::watch::channel(false);
        let guard_id = self.next_guard.fetch_add(1, Ordering::Relaxed);
        let entry = InFlightCall {
            trace: trace.to_owned(),
            tool: tool.to_owned(),
            task_id: task_id.map(str::to_owned),
            session_ids,
            holder_kind: holder_kind.to_owned(),
            started_ms,
            approval_id: None,
            control: control.clone(),
            done,
        };
        self.lock().entries.insert(trace.to_owned(), entry);
        CallGuard {
            calls: Arc::clone(self),
            trace: trace.to_owned(),
            guard_id,
        }
    }

    /// Record the pending approval id on the trace's in-flight entry (operator snapshot only).
    pub(crate) fn set_approval(&self, trace: &str, approval_id: &str) {
        if let Some(entry) = self.lock().entries.get_mut(trace) {
            entry.approval_id = Some(approval_id.to_owned());
        }
    }

    /// Attach the task to an in-flight call that registered before its auto task existed, so a
    /// later takeover/drain sees the call under the task (cancellation already reaches it through
    /// its own control).
    pub(crate) fn set_task(&self, trace: &str, task_id: &str) {
        if let Some(entry) = self.lock().entries.get_mut(trace) {
            entry.task_id = Some(task_id.to_owned());
        }
    }

    pub(crate) fn clear_approval(&self, trace: &str) {
        if let Some(entry) = self.lock().entries.get_mut(trace) {
            entry.approval_id = None;
        }
    }

    /// Cancel one in-flight call by its trace. Answers the cancelled call's summary when a live
    /// entry existed (its `CallControl` is cancelled; the waiter/capability observes it).
    pub(crate) fn cancel_trace(
        &self,
        trace: &str,
        reason: CancelReason,
    ) -> Option<InFlightSummary> {
        let inner = self.lock();
        let entry = inner.entries.get(trace)?;
        entry.control.cancel(reason);
        Some(InFlightSummary::of(entry, crate::http::now_ms()))
    }

    /// Cancel every in-flight call bound to `task_id`. Answers what was cancelled.
    pub(crate) fn cancel_task(&self, task_id: &str, reason: CancelReason) -> Vec<InFlightSummary> {
        let inner = self.lock();
        let now = crate::http::now_ms();
        let mut cancelled = Vec::new();
        for entry in inner.entries.values() {
            if entry.task_id.as_deref() == Some(task_id) {
                entry.control.cancel(reason);
                cancelled.push(InFlightSummary::of(entry, now));
            }
        }
        cancelled
    }

    /// Wait until no in-flight call of `task_id` remains, up to `timeout`. Answers the calls still
    /// in flight when the deadline passed (the 409 `calls_in_flight` body).
    pub(crate) async fn drain_task(
        &self,
        task_id: &str,
        timeout: Duration,
    ) -> Vec<InFlightSummary> {
        let mut waiters: Vec<tokio::sync::watch::Receiver<bool>> = {
            let inner = self.lock();
            inner
                .entries
                .values()
                .filter(|entry| entry.task_id.as_deref() == Some(task_id))
                .map(|entry| entry.done.subscribe())
                .collect()
        };
        if waiters.is_empty() {
            return Vec::new();
        }
        let wait_all = async {
            for receiver in &mut waiters {
                while !*receiver.borrow() {
                    if receiver.changed().await.is_err() {
                        break;
                    }
                }
            }
        };
        if tokio::time::timeout(timeout, wait_all).await.is_err() {
            return self.in_flight_for_task(task_id);
        }
        Vec::new()
    }

    /// The calls of `task_id` still in flight right now.
    pub(crate) fn in_flight_for_task(&self, task_id: &str) -> Vec<InFlightSummary> {
        let inner = self.lock();
        let now = crate::http::now_ms();
        inner
            .entries
            .values()
            .filter(|entry| entry.task_id.as_deref() == Some(task_id))
            .map(|entry| InFlightSummary::of(entry, now))
            .collect()
    }

    /// Every live call's bounded summary (operator read model / tests).
    pub(crate) fn list(&self) -> Vec<InFlightSummary> {
        let inner = self.lock();
        let now = crate::http::now_ms();
        inner
            .entries
            .values()
            .map(|entry| InFlightSummary::of(entry, now))
            .collect()
    }

    pub(crate) fn count(&self) -> usize {
        self.lock().entries.len()
    }

    /// Whether `trace` is still registered as in flight.
    pub(crate) fn contains(&self, trace: &str) -> bool {
        self.lock().entries.contains_key(trace)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

/// One in-flight call's operator-facing summary (closed fields; never arguments).
#[derive(Clone)]
pub(crate) struct InFlightSummary {
    pub(crate) trace: String,
    pub(crate) tool: String,
    pub(crate) task_id: Option<String>,
    pub(crate) session_ids: Vec<String>,
    pub(crate) holder_kind: String,
    pub(crate) elapsed_ms: u64,
    pub(crate) approval_id: Option<String>,
}

impl InFlightSummary {
    fn of(entry: &InFlightCall, now_ms: i64) -> Self {
        Self {
            trace: entry.trace.clone(),
            tool: entry.tool.clone(),
            task_id: entry.task_id.clone(),
            session_ids: entry.session_ids.clone(),
            holder_kind: entry.holder_kind.clone(),
            elapsed_ms: now_ms.saturating_sub(entry.started_ms).max(0) as u64,
            approval_id: entry.approval_id.clone(),
        }
    }

    /// The `calls_in_flight` body entry: `{trace, tool, session_id, elapsed_ms}`.
    pub(crate) fn conflict_json(&self) -> Value {
        json!({
            "trace": self.trace,
            "tool": self.tool,
            "session_id": self.session_ids.first(),
            "elapsed_ms": self.elapsed_ms,
        })
    }
}

/// Removes one in-flight entry and signals its `done` watch on drop.
pub(crate) struct CallGuard {
    calls: Arc<OperatorCalls>,
    trace: String,
    guard_id: u64,
}

impl CallGuard {
    pub(crate) fn trace(&self) -> &str {
        &self.trace
    }

    /// The unique registration id (tests use it to prove a replay did not replace a live entry).
    pub(crate) fn guard_id(&self) -> u64 {
        self.guard_id
    }
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        let removed = self.calls.lock().entries.remove(&self.trace);
        if let Some(entry) = removed {
            let _ = entry.done.send(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registered_guard_is_removed_and_signals_done_on_drop() {
        let calls = Arc::new(OperatorCalls::new());
        let control = CallControl::new(u64::MAX);
        let guard = calls.register(
            "call-1",
            "runs.exec",
            Some("task-a"),
            vec!["terminal:s1".to_owned()],
            "install",
            &control,
            1_000,
        );
        assert_eq!(calls.count(), 1);
        assert!(calls.contains("call-1"));
        let summary = calls.in_flight_for_task("task-a");
        assert_eq!(summary.len(), 1);
        assert_eq!(summary[0].trace, "call-1");
        assert_eq!(summary[0].tool, "runs.exec");
        assert_eq!(
            summary[0].conflict_json()["session_id"],
            Value::String("terminal:s1".to_owned())
        );
        drop(guard);
        assert_eq!(calls.count(), 0);
        assert!(!calls.contains("call-1"));
    }

    #[test]
    fn cancel_trace_cancels_only_the_named_live_call() {
        let calls = Arc::new(OperatorCalls::new());
        let one = CallControl::new(u64::MAX);
        let two = CallControl::new(u64::MAX);
        let _g1 = calls.register("t1", "runs.exec", None, Vec::new(), "install", &one, 0);
        let _g2 = calls.register("t2", "runs.exec", None, Vec::new(), "install", &two, 0);
        let cancelled = calls.cancel_trace("t1", CancelReason::CallerCancelled);
        assert!(cancelled.is_some());
        assert_eq!(one.reason(), Some(CancelReason::CallerCancelled));
        assert_eq!(two.reason(), None);
        assert!(calls
            .cancel_trace("missing", CancelReason::CallerCancelled)
            .is_none());
    }

    #[tokio::test]
    async fn drain_task_waits_for_every_call_of_the_task_and_reports_a_stuck_one() {
        let calls = Arc::new(OperatorCalls::new());
        let one = CallControl::new(u64::MAX);
        let two = CallControl::new(u64::MAX);
        let g1 = calls.register(
            "t1",
            "runs.exec",
            Some("task-a"),
            Vec::new(),
            "install",
            &one,
            0,
        );
        let g2 = calls.register(
            "t2",
            "runs.exec",
            Some("task-a"),
            Vec::new(),
            "install",
            &two,
            0,
        );
        let g3 = calls.register(
            "t3",
            "runs.exec",
            Some("task-b"),
            Vec::new(),
            "install",
            &two,
            0,
        );
        // A drain that can finish: drop both task-a guards while the drain is waiting.
        let calls_clone = Arc::clone(&calls);
        let dropper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            drop(g1);
            drop(g2);
            assert!(
                calls_clone.contains("t3"),
                "another task's call is untouched"
            );
        });
        let remaining = calls.drain_task("task-a", Duration::from_millis(500)).await;
        dropper.await.unwrap();
        assert!(
            remaining.is_empty(),
            "the drain completed when both calls ended"
        );

        // A drain that cannot finish reports the call still in flight.
        let remaining = calls.drain_task("task-b", Duration::from_millis(30)).await;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].trace, "t3");
        drop(g3);
    }

    #[test]
    fn cancel_task_cancels_exactly_that_tasks_calls() {
        let calls = Arc::new(OperatorCalls::new());
        let a = CallControl::new(u64::MAX);
        let b = CallControl::new(u64::MAX);
        let _ga = calls.register(
            "ta",
            "runs.exec",
            Some("task-a"),
            Vec::new(),
            "install",
            &a,
            0,
        );
        let _gb = calls.register(
            "tb",
            "runs.exec",
            Some("task-b"),
            Vec::new(),
            "install",
            &b,
            0,
        );
        let cancelled = calls.cancel_task("task-a", CancelReason::CallerCancelled);
        assert_eq!(cancelled.len(), 1);
        assert_eq!(a.reason(), Some(CancelReason::CallerCancelled));
        assert_eq!(b.reason(), None);
    }
}
