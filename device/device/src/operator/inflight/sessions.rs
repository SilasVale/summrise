//! Stateful `/mcp` session bindings: which calls belong to one MCP transport session and which
//! connection handle holds its current task.
//!
//! The transport layer observes a session close (DELETE, idle/session worker exit) and an
//! abandoned request stream; both call [`crate::mcp::operator::operator_session_gone`] through
//! [`crate::operator::inflight::OperatorCalls::session_gone`], which cancels the session's
//! in-flight calls (and with them pending approvals) and marks its running task `ai_detached`.
//! The transport teardown itself lives in [`crate::mcp::session_watch`].

use std::collections::HashMap;
use std::sync::Mutex;

use crate::mcp::SessionHandle;
use crate::remote::CallControl;

/// One live stateful `/mcp` session as the operator layer observed it.
struct SessionBinding {
    /// The connection's binding handle (`DeviceServer` clone's per-session `SessionState`): its
    /// `current_task` is the task the AI was working on when the connection went away.
    handle: SessionHandle,
    /// Controls of calls this session currently has in flight; cancelled on close so the tools
    /// stop and the audit rows end `cancelled`.
    controls: Vec<CallControl>,
}

/// The boot-scoped map of live stateful `/mcp` sessions. Empty until the first tool call of a
/// session and drained on close; an idle session that never called a tool holds no entry.
#[derive(Default)]
pub(crate) struct OperatorSessions {
    inner: Mutex<HashMap<String, SessionBinding>>,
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

impl OperatorSessions {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record one dispatched call of a stateful session. The first call binds the connection's
    /// session handle; later calls of the same session reuse it and add their control.
    pub(crate) fn begin(&self, sid: &str, handle: SessionHandle, control: &CallControl) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let entry = inner
            .entry(sid.to_owned())
            .or_insert_with(|| SessionBinding {
                handle: std::sync::Arc::clone(&handle),
                controls: Vec::new(),
            });
        // Every call arrives on the same connection clone; refreshing keeps the newest handle
        // (they share `SessionState` through the Arc anyway).
        entry.handle = handle;
        if !entry
            .controls
            .iter()
            .any(|existing| existing.same_signal(control))
        {
            entry.controls.push(control.clone());
        }
    }

    /// Forget a finished call's control; an empty binding stays until the session closes so the
    /// connection's current task is still known when the client goes away between calls.
    pub(crate) fn end(&self, sid: &str, control: &CallControl) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(entry) = inner.get_mut(sid) {
            entry
                .controls
                .retain(|existing| !existing.same_signal(control));
        }
    }

    /// Take a session's binding at close. `None` when the session never dispatched a tool call
    /// (nothing was in flight and no task was bound through this connection).
    pub(crate) fn take(&self, sid: &str) -> Option<ClosedSession> {
        let entry = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            inner.remove(sid)?
        };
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
