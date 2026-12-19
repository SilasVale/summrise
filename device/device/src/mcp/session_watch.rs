//! Stateful `/mcp` disconnect observation (D10): wraps rmcp's `LocalSessionManager` so a closed
//! session (DELETE, worker exit / idle) and an abandoned request stream (the client dropped its
//! POST-SSE before a response or error arrived) both reach
//! [`crate::mcp::operator::operator_session_gone`]: in-flight calls and pending approvals cancel,
//! and the connection's running task becomes `ai_detached` + `task.detached`.
//!
//! Not every stream drop is a disconnect: a normal request stream ends after its answer (the
//! response/error message marks it answered), and the standalone GET stream is a resumable push
//! channel whose drop is ignored here — rmcp resumes it with `Last-Event-ID` without the
//! connection being gone.

use std::pin::Pin;
use std::sync::{Arc, Weak};
use std::task::{Context, Poll};

use futures_util::Stream;
use rmcp::model::{ClientJsonRpcMessage, ServerJsonRpcMessage};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::session::{
    EventStore, RestoreOutcome, ServerSseMessage, SessionId, SessionManager,
};

use super::DeviceServer;

/// The cause recorded on `task.detached` and in the operator snapshot for a stateful connection
/// that went away (session closed or request stream abandoned).
pub(crate) const DISCONNECT_CAUSE: &str = "disconnect";

/// rmcp's local session manager with one observation hook around session close and request
/// streams. Everything else delegates unchanged.
pub(crate) struct ObservedSessionManager {
    inner: LocalSessionManager,
    server: Weak<DeviceServer>,
}

impl ObservedSessionManager {
    pub(crate) fn new(server: Weak<DeviceServer>) -> Self {
        Self {
            inner: LocalSessionManager::default(),
            server,
        }
    }

    /// Hand one gone session to the operator layer; the hook cancels its in-flight calls and
    /// marks its running task detached. Spawned so the transport teardown never waits on the
    /// audit/journal writes.
    fn gone(&self, sid: &str) {
        let Some(server) = self.server.upgrade() else {
            return;
        };
        let sid = sid.to_owned();
        tokio::spawn(async move {
            server.operator_session_gone(&sid, DISCONNECT_CAUSE).await;
        });
    }
}

impl SessionManager for ObservedSessionManager {
    type Error = <LocalSessionManager as SessionManager>::Error;
    type Transport = <LocalSessionManager as SessionManager>::Transport;

    async fn create_session(&self) -> Result<(SessionId, Self::Transport), Self::Error> {
        self.inner.create_session().await
    }

    async fn initialize_session(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<ServerJsonRpcMessage, Self::Error> {
        self.inner.initialize_session(id, message).await
    }

    async fn has_session(&self, id: &SessionId) -> Result<bool, Self::Error> {
        self.inner.has_session(id).await
    }

    async fn close_session(&self, id: &SessionId) -> Result<(), Self::Error> {
        let result = self.inner.close_session(id).await;
        // DELETE, or the session worker exiting (idle/termination): the stateful connection is
        // gone either way.
        self.gone(&id.to_string());
        result
    }

    async fn create_stream(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Self::Error> {
        let inner = self.inner.create_stream(id, message).await?;
        Ok(WatchStream {
            inner: Box::pin(inner),
            answered: false,
            sid: id.to_string(),
            server: Weak::clone(&self.server),
        })
    }

    async fn accept_message(
        &self,
        id: &SessionId,
        message: ClientJsonRpcMessage,
    ) -> Result<(), Self::Error> {
        self.inner.accept_message(id, message).await
    }

    async fn create_standalone_stream(
        &self,
        id: &SessionId,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Self::Error> {
        // The GET push channel is resumable; dropping it is not a disconnect.
        self.inner.create_standalone_stream(id).await
    }

    async fn resume(
        &self,
        id: &SessionId,
        last_event_id: String,
    ) -> Result<impl Stream<Item = ServerSseMessage> + Send + Sync + 'static, Self::Error> {
        self.inner.resume(id, last_event_id).await
    }

    async fn restore_session(
        &self,
        id: SessionId,
    ) -> Result<RestoreOutcome<Self::Transport>, Self::Error> {
        self.inner.restore_session(id).await
    }

    fn event_store(&self) -> Option<Arc<dyn EventStore>> {
        self.inner.event_store()
    }
}

/// One request-scoped SSE stream. A drop before the answer arrived means the caller abandoned
/// the request (its connection went away mid-call): the session hook cancels the call, cancels
/// its pending approval and marks the task detached. A stream that yielded a response/error (or
/// ended naturally) drops as a normal completion.
struct WatchStream<S> {
    inner: Pin<Box<S>>,
    answered: bool,
    sid: String,
    server: Weak<DeviceServer>,
}

impl<S: Stream<Item = ServerSseMessage>> Stream for WatchStream<S> {
    type Item = ServerSseMessage;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let polled = self.inner.as_mut().poll_next(cx);
        if let Poll::Ready(item) = &polled {
            match item {
                None => self.answered = true,
                Some(message) => {
                    if matches!(
                        message.message.as_deref(),
                        Some(ServerJsonRpcMessage::Response(_))
                            | Some(ServerJsonRpcMessage::Error(_))
                    ) {
                        self.answered = true;
                    }
                }
            }
        }
        polled
    }
}

impl<S> Drop for WatchStream<S> {
    fn drop(&mut self) {
        if self.answered {
            return;
        }
        let Some(server) = self.server.upgrade() else {
            return;
        };
        let sid = std::mem::take(&mut self.sid);
        if sid.is_empty() {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                server.operator_session_gone(&sid, DISCONNECT_CAUSE).await;
            });
        }
    }
}
