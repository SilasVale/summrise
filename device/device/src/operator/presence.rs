//! Local-page presence derived from active local `/events` SSE connections.
//!
//! The page has one live channel (`GET /events`); a pending approval can only be decided while at
//! least one approval-capable local `/events` connection is open. There is no heartbeat POST: the
//! connection set is the presence signal (D10/D11). A viewer declares whether it can decide
//! approvals: `approval_ui=0` is the 2.2.14+ read-only workbench (no approval card), while an
//! absent flag or `approval_ui=1` keeps the legacy pending/allow/deny flow. A request with no
//! viewer returns `approval_unavailable` (`page_absent`) immediately; when viewers are present but
//! none can decide approvals it returns `approval_unavailable` (`no_approval_surface`) without
//! creating a pending approval; when the last approval-capable viewer closes, pending approvals
//! are cancelled (`page_closed`) and their transitions audited/published.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use crate::mcp::Audit;
use crate::operator::events::{self, EmittedRow};
use crate::operator::OperatorState;

/// Active local `/events` viewers for this boot.
#[derive(Default)]
pub(crate) struct PagePresence {
    viewers: AtomicUsize,
    approval_capable: AtomicUsize,
}

impl PagePresence {
    pub(crate) fn new() -> Self {
        Self {
            viewers: AtomicUsize::new(0),
            approval_capable: AtomicUsize::new(0),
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

    /// Whether at least one open local `/events` viewer can decide an approval right now.
    pub(crate) fn approval_capable(&self) -> bool {
        self.approval_capable.load(Ordering::SeqCst) > 0
    }

    /// Record one opened approval-capable viewer; `true` when it is the first (back-compat helper
    /// for tests and callers that predate the capability split).
    pub(crate) fn enter(&self) -> bool {
        self.enter_viewer(true)
    }

    /// Record one opened viewer; `true` when it is the first. `approval_capable` says whether this
    /// connection can decide an approval (the 2.2.14+ workbench cannot).
    pub(crate) fn enter_viewer(&self, approval_capable: bool) -> bool {
        // Count the capability before the viewer: once `is_present()` is true for this viewer,
        // `approval_capable()` must already reflect it.
        if approval_capable {
            self.approval_capable.fetch_add(1, Ordering::SeqCst);
        }
        self.viewers.fetch_add(1, Ordering::SeqCst) == 0
    }

    /// Record one closed approval-capable viewer; `true` when it was the last viewer overall
    /// (back-compat helper for tests and callers that predate the capability split).
    pub(crate) fn leave(&self) -> bool {
        self.leave_viewer(true).0
    }

    /// Record one closed viewer; answers `(last_viewer, last_approval_capable)`.
    pub(crate) fn leave_viewer(&self, approval_capable: bool) -> (bool, bool) {
        let previous = self.viewers.fetch_sub(1, Ordering::SeqCst);
        if previous == 0 {
            // Defensive: a double drop must not wrap the counter.
            self.viewers.store(0, Ordering::SeqCst);
            return (false, false);
        }
        let mut last_capable = false;
        if approval_capable {
            let previous_capable = self.approval_capable.fetch_sub(1, Ordering::SeqCst);
            if previous_capable == 0 {
                // Defensive: do not wrap the capable counter either.
                self.approval_capable.store(0, Ordering::SeqCst);
            } else {
                last_capable = previous_capable == 1;
            }
        }
        (previous == 1, last_capable)
    }
}

/// One active `/events` viewer's presence lease. Dropping it closes the viewer slot; the last drop
/// (or the last approval-capable drop, while a non-approval viewer remains) cancels pending
/// approvals and spawns the audit/journal writes for those cancellations.
pub(crate) struct PageViewerGuard {
    state: Arc<OperatorState>,
    audit: Arc<Audit>,
    bus: Option<Arc<summrise_bus::Bus>>,
    approval_capable: bool,
}

impl PageViewerGuard {
    pub(crate) fn new(
        state: Arc<OperatorState>,
        audit: Arc<Audit>,
        bus: Option<Arc<summrise_bus::Bus>>,
        approval_capable: bool,
    ) -> Self {
        state.presence.enter_viewer(approval_capable);
        Self {
            state,
            audit,
            bus,
            approval_capable,
        }
    }
}

impl Drop for PageViewerGuard {
    fn drop(&mut self) {
        let (last_viewer, last_capable) = self.state.presence.leave_viewer(self.approval_capable);
        // A pending approval exists only while an approval-capable viewer was present; when the
        // last capable viewer closes (even if a no-approval workbench viewer stays connected), no
        // page can decide it, so cancel instead of leaving it to park until its TTL.
        if !last_viewer && !last_capable {
            return;
        }
        let now_ms = crate::http::now_ms();
        let cancelled = self.state.approvals.cancel_all("page_closed", now_ms);
        if cancelled.is_empty() {
            return;
        }
        let rows: Vec<EmittedRow> = cancelled
            .iter()
            .map(|change| change.decided_row())
            .collect();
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

    #[test]
    fn approval_capability_tracks_only_approval_capable_viewers() {
        let presence = PagePresence::new();
        assert!(!presence.is_present());
        assert!(!presence.approval_capable());

        // A no-approval workbench viewer is present (it receives events) but cannot decide.
        assert!(presence.enter_viewer(false));
        assert!(!presence.enter_viewer(false));
        assert_eq!(presence.count(), 2);
        assert!(presence.is_present());
        assert!(!presence.approval_capable());

        // Any approval-capable viewer alongside them makes approvals decidable.
        assert!(!presence.enter_viewer(true));
        assert!(presence.approval_capable());
        assert_eq!(presence.count(), 3);
        assert_eq!(
            presence.leave_viewer(true),
            (false, true),
            "the capable viewer leaves while two non-approval viewers stay"
        );
        assert!(presence.is_present());
        assert!(!presence.approval_capable());

        // Back-compat enter/leave default to approval-capable viewers.
        assert!(!presence.enter());
        assert!(presence.approval_capable());
        assert!(
            !presence.leave(),
            "two non-approval viewers still keep the page present"
        );
        assert!(!presence.approval_capable());
        assert_eq!(presence.leave_viewer(false), (false, false));
        assert_eq!(presence.leave_viewer(false), (true, false));
        assert!(!presence.is_present());
        assert!(!presence.approval_capable());
        assert_eq!(presence.leave_viewer(false), (false, false));
    }
}
