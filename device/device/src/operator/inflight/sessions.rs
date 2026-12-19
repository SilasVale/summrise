//! Stateful `/mcp` session bindings: which calls belong to one MCP transport session and which
//! connection handle holds its current task.
//!
//! The transport layer observes a session close (DELETE, idle/session worker exit) and an
//! abandoned request stream; both call [`crate::mcp::operator::operator_session_gone`] /
//! [`crate::mcp::operator::operator_request_stream_gone`] through
//! [`crate::operator::inflight::OperatorCalls`]: a close cancels all of the session's calls, while
//! a single request stream's drop cancels only that request's call (and detaches the task only
//! when it was the session's last in-flight call). The transport teardown itself lives in
//! [`crate::mcp::session_watch`].

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use crate::mcp::SessionHandle;
use crate::remote::CallControl;

/// One request-wise stream of a stateful session, registered when the stream is created (before
/// the handler runs) so an early drop still reaches the exact call.
struct RequestSlot {
    control: CallControl,
    /// Only `tools/call` requests carry a cancellable call; a `tools/list`/`ping` stream drop is
    /// not a call failure and never cancels siblings or detaches the task.
    is_call: bool,
    /// Whether the handler has taken this request's control yet.
    begun: bool,
}

/// One live stateful `/mcp` session as the operator layer observed it.
struct SessionBinding {
    /// The connection's binding handle (`DeviceServer` clone's per-session `SessionState`): its
    /// `current_task` is the task the AI was working on when the connection went away.
    handle: SessionHandle,
    /// Controls of calls this session currently has in flight (including a call whose stream is
    /// open but whose handler has not begun yet); cancelled on close so the tools stop and the
    /// audit rows end `cancelled`.
    controls: Vec<CallControl>,
    /// Open request-wise streams by normalized request id, registered at stream creation.
    requests: HashMap<String, RequestSlot>,
    /// Requests dropped before their handler took the control (fast drop): the late handler sees
    /// the tombstone, gets an already-cancelled control and does not run the call.
    dropped: HashSet<String>,
}

/// What one abandoned request-wise stream leaves for the operator hook.
pub(crate) struct GoneRequest {
    /// The dropped request's call control (only `is_call` streams produce a `GoneRequest`).
    pub(crate) control: CallControl,
    /// The control was already cancelled (e.g. an explicit `notifications/cancelled`): do not
    /// detach the task on top of that.
    pub(crate) already_cancelled: bool,
    /// No other call control remains on the session: this was the last in-flight call.
    pub(crate) last_call_on_session: bool,
    /// The connection's current task when the stream dropped (if any).
    pub(crate) current_task: Option<String>,
    /// In-flight `(task_id, trace)` pairs still registered for that control, filled by the caller.
    pub(crate) in_flight: Vec<(Option<String>, String)>,
}

/// What one closed session leaves for the operator hook to cancel and detach.
pub(crate) struct ClosedSession {
    /// The connection's current task when it closed (if any).
    pub(crate) current_task: Option<String>,
    /// Controls of calls still in flight at close: cancel them so the tools stop and the audit
    /// rows end `cancelled`.
    pub(crate) controls: Vec<CallControl>,
    /// In-flight `(task_id, trace)` pairs still registered for those controls, so a call that
    /// named a task via `_meta.task` different from `current_task` is detached too.
    pub(crate) in_flight: Vec<(Option<String>, String)>,
}

/// The boot-scoped map of live stateful `/mcp` sessions. Empty until the first request of a
/// session and drained on close.
#[derive(Default)]
pub(crate) struct OperatorSessions {
    inner: Mutex<HashMap<String, SessionBinding>>,
}

impl OperatorSessions {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, SessionBinding>> {
        self.inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Bind one dispatched call's control to the session (idempotent for the same control: a
    /// request registered at stream creation already pushed it).
    pub(crate) fn begin(&self, sid: &str, handle: SessionHandle, control: &CallControl) {
        let mut inner = self.lock();
        let entry = inner
            .entry(sid.to_owned())
            .or_insert_with(|| SessionBinding {
                handle: std::sync::Arc::clone(&handle),
                controls: Vec::new(),
                requests: HashMap::new(),
                dropped: HashSet::new(),
            });
        entry.handle = handle;
        if !entry
            .controls
            .iter()
            .any(|existing| existing.same_signal(control))
        {
            entry.controls.push(control.clone());
        }
    }

    /// Forget a finished call's control; the binding stays until the session closes so the
    /// connection's current task is still known when the client goes away between calls.
    pub(crate) fn end(&self, sid: &str, control: &CallControl) {
        let mut inner = self.lock();
        if let Some(entry) = inner.get_mut(sid) {
            entry
                .controls
                .retain(|existing| !existing.same_signal(control));
        }
    }

    /// Register a request-wise stream as soon as the transport creates it, before the handler
    /// runs: a fast drop then still reaches this exact request. `is_call` marks a `tools/call`.
    pub(crate) fn open_request(
        &self,
        sid: &str,
        handle: SessionHandle,
        rid: &str,
        is_call: bool,
    ) {
        let mut inner = self.lock();
        let entry = inner
            .entry(sid.to_owned())
            .or_insert_with(|| SessionBinding {
                handle: std::sync::Arc::clone(&handle),
                controls: Vec::new(),
                requests: HashMap::new(),
                dropped: HashSet::new(),
            });
        entry.handle = handle;
        if entry.requests.contains_key(rid) {
            return;
        }
        let control = CallControl::new(u64::MAX);
        if is_call {
            entry.controls.push(control.clone());
        }
        entry.requests.insert(
            rid.to_owned(),
            RequestSlot {
                control,
                is_call,
                begun: false,
            },
        );
    }

    /// Take the control of a dispatched `tools/call` request. `abandoned` is true when the
    /// request's stream already dropped before the handler got here; the returned control is
    /// then already cancelled and the call must not run.
    pub(crate) fn begin_request(
        &self,
        sid: &str,
        rid: &str,
        handle: SessionHandle,
    ) -> (CallControl, bool) {
        let mut inner = self.lock();
        let entry = inner
            .entry(sid.to_owned())
            .or_insert_with(|| SessionBinding {
                handle: std::sync::Arc::clone(&handle),
                controls: Vec::new(),
                requests: HashMap::new(),
                dropped: HashSet::new(),
            });
        entry.handle = handle;
        if let Some(slot) = entry.requests.get_mut(rid) {
            if slot.is_call {
                slot.begun = true;
                return (slot.control.clone(), false);
            }
        }
        if entry.dropped.remove(rid) {
            let control = CallControl::new(u64::MAX);
            control.cancel(crate::remote::CancelReason::CallerDisconnected);
            return (control, true);
        }
        // No stream slot was observed (a direct/legacy caller): keep the per-call control shape.
        let control = CallControl::new(u64::MAX);
        if !entry
            .controls
            .iter()
            .any(|existing| existing.same_signal(&control))
        {
            entry.controls.push(control.clone());
        }
        entry.requests.insert(
            rid.to_owned(),
            RequestSlot {
                control: control.clone(),
                is_call: true,
                begun: true,
            },
        );
        (control, false)
    }

    /// Forget a finished request's slot and control; the binding stays until the session closes
    /// so the connection's current task is still known when the client goes away between calls.
    pub(crate) fn end_request(&self, sid: &str, rid: &str, control: &CallControl) {
        let mut inner = self.lock();
        let Some(entry) = inner.get_mut(sid) else {
            return;
        };
        entry.requests.remove(rid);
        entry.dropped.remove(rid);
        entry
            .controls
            .retain(|existing| !existing.same_signal(control));
    }

    /// One request-wise stream dropped before its answer arrived. Only a `tools/call` leaves
    /// something to cancel; a non-call stream (or an unknown request) returns `None` and touches
    /// nothing else on the session.
    pub(crate) fn drop_request(
        &self,
        sid: &str,
        rid: &str,
        is_call: bool,
    ) -> Option<GoneRequest> {
        if !is_call {
            // Remove the non-call slot, but do not cancel or detach anything.
            let mut inner = self.lock();
            if let Some(entry) = inner.get_mut(sid) {
                entry.requests.remove(rid);
            }
            return None;
        }
        let mut inner = self.lock();
        let entry = inner.get_mut(sid)?;
        let slot = entry.requests.remove(rid)?;
        if !slot.is_call {
            return None;
        }
        entry
            .controls
            .retain(|existing| !existing.same_signal(&slot.control));
        if !slot.begun {
            entry.dropped.insert(rid.to_owned());
        }
        let already_cancelled = slot.control.reason().is_some();
        let last_call_on_session = entry.controls.is_empty();
        let current_task = entry
            .handle
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .current_task
            .as_ref()
            .map(|task| task.as_str().to_owned());
        Some(GoneRequest {
            control: slot.control,
            already_cancelled,
            last_call_on_session,
            current_task,
            in_flight: Vec::new(),
        })
    }

    /// Take a session's binding at close. `None` when nothing was ever opened on the session.
    pub(crate) fn take(&self, sid: &str) -> Option<ClosedSession> {
        let entry = self.lock().remove(sid)?;
        let current_task = entry
            .handle
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .current_task
            .as_ref()
            .map(|task| task.as_str().to_owned());
        Some(ClosedSession {
            current_task,
            controls: entry.controls,
            in_flight: Vec::new(),
        })
    }
}
