//! Approval-surface checks for the policy gate: whether a connected local `/events` viewer can
//! actually decide an Ask. The 2.2.14+ read-only workbench declares `approval_ui=0` and has no
//! approval card, so an Ask fails fast (`approval_unavailable` / `no_approval_surface`) instead of
//! parking until its TTL. Split from `mcp/operator.rs` to keep that module within the monolith
//! ratchet cap.

use serde_json::{json, Value};

use super::call::{CallAudit, GateAnswer};
use super::{DeviceServer, TxnResolution};
use crate::operator::approval::REASON_PAGE_CLOSED;

/// The refusal detail for an Ask when only no-approval viewers (the read-only workbench) are
/// present. It names the missing approval card and the policy to clear.
const NO_APPROVAL_SURFACE_DETAIL: &str = "the connected local page is a no-approval workbench (this build has no approval card), so no page can decide this call; clear the ask policy (`ask_tools` and `browser_actions=ask`) and retry";

impl DeviceServer {
    /// The pre-insert approval-capability refusal: viewers are present (`is_present()` is true)
    /// but none can decide an approval (`approval_ui=0`, the read-only workbench). Answers the
    /// closed `approval_unavailable`/`no_approval_surface` refusal without creating a pending
    /// approval, auditing an `approval.requested` row or waiting; `None` when a capable viewer is
    /// present.
    pub(super) async fn no_approval_surface_refusal(
        &self,
        audit: &CallAudit<'_>,
        resolution: &TxnResolution,
        subject: Option<Value>,
    ) -> Option<Box<GateAnswer>> {
        if self.operator.presence.approval_capable() {
            return None;
        }
        Some(
            self.refuse_gate(
                audit,
                resolution,
                subject,
                "ask",
                "approval_unavailable",
                NO_APPROVAL_SURFACE_DETAIL,
                "no_approval_surface",
                json!({ "retryable": false, "approval_required": false }),
            )
            .await,
        )
    }

    /// Re-check presence and approval capability after a pending approval was inserted and
    /// audited: a page that closed, or the last approval-capable page closing while a no-approval
    /// viewer stays, cancels the pending (`page_closed`) and refuses without a side effect.
    /// Answers `None` when an approval-capable viewer is still present.
    pub(super) async fn post_insert_surface_refusal(
        &self,
        audit: &CallAudit<'_>,
        resolution: &TxnResolution,
        subject: Option<Value>,
        approval_id: &str,
    ) -> Option<Box<GateAnswer>> {
        let page_present = self.operator.presence.is_present();
        let approval_capable = self.operator.presence.approval_capable();
        if page_present && approval_capable {
            return None;
        }
        let _ =
            self.operator
                .approvals
                .cancel(approval_id, REASON_PAGE_CLOSED, crate::http::now_ms());
        self.operator.calls.clear_approval(audit.trace);
        let (detail, cause, extra) = if page_present {
            (
                "the approval-capable local page closed (only a no-approval workbench remains) before it could decide this call; nothing ran",
                "no_approval_surface",
                json!({ "retryable": false, "approval_required": false }),
            )
        } else {
            (
                "the local page closed before it could decide this call; nothing ran",
                "page_absent",
                json!({ "retryable": true, "retry_after_ms": 1000, "approval_required": false }),
            )
        };
        Some(
            self.refuse_gate(
                audit,
                resolution,
                subject,
                "ask",
                "approval_unavailable",
                detail,
                cause,
                extra,
            )
            .await,
        )
    }
}
