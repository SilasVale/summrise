//! The page-host role's glue inside the control process.
//!
//! The routes themselves are the page crate ([`summrise_console_page`]): the static page, the icon
//! and the operator's event stream. What stays in the console is the part the page cannot own
//! because it needs control-role state - the reads handed over as [`PageSource`], the build-time
//! stamp, and the operator gate over `/events`. This module is that seam, split from `http.rs` so
//! the role boundary is a module boundary too: nothing here mints, checks or stores a credential.

use std::sync::Arc;

use axum::extract::{FromRequestParts, State};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use summrise_console_page::{Page, PageSource};

use crate::audit::Audit;
use crate::running::Running;
use crate::workspace::WorkspaceId;

use super::{AppState, Now, OperatorSession};

/// The page role's reads, over the control role's own handles.
///
/// This is the whole surface the page crate is handed: the live index it follows, the calls still
/// in flight, and the clock. It holds no decision and no credential - the gate, the registry and the
/// signing key stay in the control role.
pub(super) struct PageReads {
    audit: Audit,
    running: Arc<Running>,
    now: Now,
    /// The workspace the page's event cursor is served for: a request never names it.
    workspace: WorkspaceId,
}

impl PageSource for PageReads {
    fn follow(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.audit.follow()
    }

    /// The page's snapshot seam is synchronous by design, so this reads the record without awaiting.
    /// It is the same read as `Audit::newest`.
    fn newest(&self, limit: usize) -> Vec<Value> {
        self.audit.newest_blocking(limit)
    }

    fn running(&self, now_ms: u64) -> Vec<Value> {
        self.running.current(now_ms)
    }

    fn now_ms(&self) -> u64 {
        (self.now)()
    }

    fn events_after(&self, device: &str, seq: u64) -> Vec<Value> {
        // The page's cursor is owned by the local workspace, never adopted from the request.
        // A foreign owner is refused with no event bytes (`WS_AUDIT_DENIED`).
        self.audit
            .events_after_for(device, seq, &self.workspace)
            .unwrap_or_default()
    }

    fn sentence(&self, line: &Value) -> String {
        crate::activity::line_sentence(line)
    }
}

/// Build the page the console serves, stamped before the first request.
///
/// The page is stamped with this build's version before it is ever served (the
/// hundred-and-ninety-ninth list). `Page::new` is the one stamp: the page crate fixes the claim
/// before the first request. The ops rollout mode rides the same stamp: the page cannot read this
/// process's environment.
///
/// The page directory is an operator override: unset means the embedded build, exactly as before.
/// It lets a UI change deploy without rebuilding or restarting this console.
pub(super) fn build_page(
    version: &str,
    ops_mode: &str,
    audit: Audit,
    running: Arc<Running>,
    now: Now,
    workspace: WorkspaceId,
) -> Arc<Page> {
    let page_dir = std::env::var_os("SUMMRISE_CONSOLE_PAGE_DIR")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from);
    if let Some(dir) = &page_dir {
        eprintln!("console page served from {}", dir.display());
    }
    Arc::new(
        Page::new(
            Arc::new(PageReads {
                audit,
                running,
                now,
                workspace,
            }),
            version,
            ops_mode,
        )
        .with_page_dir(page_dir),
    )
}

/// The operator's gate over the page role's one authenticated route.
///
/// The page cannot authenticate a caller and holds no credential to try:
/// [`summrise_console_page::router`] mounts `/events` without a check, and this layer - installed by
/// the control router, where the identity lives - asks the same [`OperatorSession`] every other
/// operator route asks, on that path only. The page and its assets stay public by design; the audit
/// stream is not.
///
/// The request is rebuilt rather than cloned: `OperatorSession` reads the peer address out of the
/// extensions, so the parts it inspected are the parts the handler receives.
pub(super) async fn operator_gate(
    State(app): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if request.uri().path() != "/events" {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    match OperatorSession::from_request_parts(&mut parts, &app).await {
        Ok(_) => {
            next.run(axum::extract::Request::from_parts(parts, body))
                .await
        }
        Err(refusal) => refusal.into_response(),
    }
}
