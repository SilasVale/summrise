//! The browser entry's dial leg: one mesh channel to the route's target, one call frame.
//!
//! A child of [`super`]: the entry forwarded the decision already - this module only carries
//! the call and reports whether it reached the target, with one closed refusal.

use ed25519_dalek::VerifyingKey;
use serde_json::Value;

use summrise_protocol::route::RouteGrantEnvelope;
use summrise_protocol::PrincipalCredential;

/// The dial leg: open one mesh channel to the route's target and carry one call frame.
#[axum::async_trait]
pub(crate) trait CallForwarder: Send + Sync {
    /// Forward one call. The implementation owns no caller-side audit row: the entry wrote it.
    async fn forward(
        &self,
        route: &RouteGrantEnvelope,
        credential: PrincipalCredential,
        mcp: Value,
        call: &str,
    ) -> Result<Value, ForwardRefusal>;
}

/// Why the call did not reach the target. Closed and fieldless.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForwardRefusal {
    /// The mesh, the route or the target refused; the page gets one bare code.
    Unreachable,
}

impl ForwardRefusal {
    pub(crate) fn code(self) -> &'static str {
        match self {
            ForwardRefusal::Unreachable => "unreachable",
        }
    }
}

/// The dial leg: one `Dialer` over this device's mesh link, one call at a time.
pub(crate) struct MeshCall {
    pub(crate) dialer: tokio::sync::Mutex<crate::mesh::Dialer>,
    pub(crate) key: VerifyingKey,
}

#[axum::async_trait]
impl CallForwarder for MeshCall {
    async fn forward(
        &self,
        route: &RouteGrantEnvelope,
        credential: PrincipalCredential,
        mcp: Value,
        call: &str,
    ) -> Result<Value, ForwardRefusal> {
        let mut dialer = self.dialer.lock().await;
        let dialed = dialer
            .dial_principal_for_entry(route, &self.key, mcp, credential, call)
            .await
            .map_err(|_| ForwardRefusal::Unreachable)?;
        Ok(dialed.answer)
    }
}
