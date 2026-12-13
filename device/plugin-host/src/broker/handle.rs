//! The broker's lifecycle handles: the audit guard, the running server handle and the bind error.
//!
//! These are the pieces `BrokerServer::bind` hands back and the process keeps: the guard records
//! one audit row on every exit path, the handle owns the listener task, and the error names the
//! endpoint that could not be created.

use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Instant;

use tokio::task::JoinHandle;

use super::{BrokerAudit, BrokerServer};

pub(super) struct AuditGuard<'a> {
    pub(super) server: &'a BrokerServer,
    pub(super) started: Instant,
    pub(super) audit: BrokerAudit,
}

impl Drop for AuditGuard<'_> {
    fn drop(&mut self) {
        if self.audit.duration_ms == 0 {
            self.audit.duration_ms = self.started.elapsed().as_millis();
        }
        if let Some(sink) = &self.server.audit {
            sink.record(self.audit.clone());
        }
    }
}

pub struct BrokerHandle {
    pub(super) endpoint: String,
    pub(super) task: Arc<JoinHandle<()>>,
}

impl BrokerHandle {
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub fn stop(&self) {
        self.task.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

impl Drop for BrokerHandle {
    fn drop(&mut self) {
        self.task.abort();
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.endpoint);
    }
}

/// The broker's listening endpoint could not be created, with the endpoint and the OS reason kept:
/// "could not bind" alone hides the actionable cases (a socket path over `sun_path`, a stale file).
#[derive(Debug)]
pub struct BrokerBindError {
    pub(super) endpoint: String,
    source: io::Error,
}

impl BrokerBindError {
    pub(super) fn new(endpoint: &str, source: io::Error) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            source,
        }
    }
}

impl fmt::Display for BrokerBindError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the plugin capability broker could not bind {}: {}",
            self.endpoint, self.source
        )
    }
}

impl std::error::Error for BrokerBindError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}
