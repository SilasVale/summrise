//! Local-page presence derived from active local `/events` SSE connections.
//!
//! The page has one live channel (`GET /events`); a pending approval can only be decided while at
//! least one local `/events` connection is open. There is no heartbeat POST: the connection set is
//! the presence signal (D10/D11). A request with no viewer returns `approval_unavailable`
//! immediately; when the last viewer closes, pending approvals are cancelled (`page_closed`) and
//! their transitions audited/published.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::mcp::Audit;
use crate::operator::events::{self, EmittedRow};
use crate::operator::OperatorState;

/// Active local `/events` viewers for this boot.
#[derive(Default)]
pub(crate) struct PagePresence {
    viewers: AtomicUsize,
}

impl PagePresence {
    pub(crate) fn new() -> Self {
        Self {
            viewers: AtomicUsize::new(0),
        }
    }

    /// How many local `/events` connections are currently open.
    pub(crate) fn count(&self) -> usize {
        self.viewers.load(Ordering::SeqCst)
    }

    /// Whether the local page can see and answer an approval right now.
    pub(crate) fn is_present(&self) -> bool {
        self.count() > 0
    }

    /// Record one opened viewer; `true` when it is the first.
    pub(crate) fn enter(&self) -> bool {
        self.viewers.fetch_add(1, Ordering::SeqCst) == 0
    }

    /// Record one closed viewer; `true` when it was the last.
    pub(crate) fn leave(&self) -> bool {
        let previous = self.viewers.fetch_sub(1, Ordering::SeqCst);
        if previous == 0 {
            // Defensive: a double drop must not wrap the counter.
            self.viewers.store(0, Ordering::SeqCst);
            return false;
        }
        previous == 1
    }
}

/// One active `/events` viewer's presence lease. Dropping it closes the viewer slot; the last drop
/// cancels pending approvals and spawns the audit/journal writes for those cancellations.
pub(crate) struct PageViewerGuard {
    state: Arc<OperatorState>,
    audit: Arc<Audit>,
    bus: Option<Arc<summrise_bus::Bus>>,
}

impl PageViewerGuard {
    pub(crate) fn new(
        state: Arc<OperatorState>,
        audit: Arc<Audit>,
        bus: Option<Arc<summrise_bus::Bus>>,
    ) -> Self {
        state.presence.enter();
        Self {
            state,
            audit,
            bus,
        }
    }
}

impl Drop for PageViewerGuard {
    fn drop(&mut self) {
        if !self.state.presence.leave() {
            return;
        }
        let now_ms = crate::http::now_ms();
        let cancelled = self
            .state
            .approvals
            .cancel_all("page_closed", now_ms);
        if cancelled.is_empty() {
            return;
        }
        let rows: Vec<EmittedRow> = cancelled.iter().map(|change| change.decided_row()).collect();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let audit = Arc::clone(&self.audit);
            let bus = self.bus.clone();
            handle.spawn(async move {
                for row in rows {
                    let _ = events::emit(audit.as_ref(), bus.as_deref(), row, now_ms).await;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_counts_connections_and_reports_the_last_drop() {
        let presence = PagePresence::new();
        assert!(!presence.is_present());
        assert!(presence.enter(), "first viewer transitions 0 -> 1");
        assert!(presence.is_present());
        assert!(!presence.enter(), "second viewer is not the first");
        assert_eq!(presence.count(), 2);
        assert!(!presence.leave());
        assert!(presence.is_present(), "one viewer still present");
        assert!(presence.leave(), "last viewer transitions 1 -> 0");
        assert!(!presence.is_present());
        assert!(!presence.leave(), "an extra leave never wraps");
        assert_eq!(presence.count(), 0);
    }
}
