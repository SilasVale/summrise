//! The rmcp `/mcp` connection's own state: the `clientInfo` captured at `initialize` and the
//! connection-default current task (D4 C).
//!
//! One handler instance serves one streamable-HTTP session; `DeviceServer::clone` builds a
//! fresh, empty handle for each session so two `/mcp` connections never share a current task or
//! a client attribution. Stateless raw doors (`/api/local/mcp`, `/mcp/all` targets, mesh) do not
//! use this handle: their current task lives in the task store keyed by holder.

use std::sync::{Arc, Mutex};

use summrise_core::{ClientAttribution, TaskId};

/// One `/mcp` session's binding state.
#[derive(Default)]
pub(crate) struct SessionState {
    pub(crate) client: Option<ClientAttribution>,
    pub(crate) current_task: Option<TaskId>,
}

/// A shared handle to one `/mcp` session's binding state.
pub(crate) type SessionHandle = Arc<Mutex<SessionState>>;

/// A fresh, empty session handle.
pub(crate) fn new_session() -> SessionHandle {
    Arc::new(Mutex::new(SessionState::default()))
}
