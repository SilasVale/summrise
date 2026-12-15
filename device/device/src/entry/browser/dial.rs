//! The browser entry's dial leg: one mesh channel to the route's target, one call frame.
//!
//! A child of [`super`]: the entry forwarded the decision already - this module only carries
//! the call and reports whether it reached the target, with one closed refusal.

use serde_json::Value;

use summrise_protocol::{PrincipalCredential, SubkeyCertificate};

use super::route::BelievedRoute;
use crate::entry::subkey::SubkeyTrust;

/// The dial leg: open one mesh channel to the route's target and carry one call frame.
#[axum::async_trait]
pub(crate) trait CallForwarder: Send + Sync {
    /// Forward one call. The implementation owns no caller-side audit row: the entry wrote it.
    ///
    /// `certificate` is the epoch-subkey certificate the entry chain-checked beside the
    /// assertion: the dial leg carries it to the target as the frame's top-level `subkey`
    /// member, beside the route's own certificate, so the target's door chain-checks the
    /// same key this entry believed. `None` is the root path and byte-identical wire.
    async fn forward(
        &self,
        route: &BelievedRoute,
        credential: PrincipalCredential,
        certificate: Option<&SubkeyCertificate>,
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
    /// The root pin and epoch floor the carried certificate is derived against: no
    /// certificate is the root key, a present one is its chained subkey - the same one
    /// derivation `check_route` made, so the dial leg and the entry agree on the signer.
    pub(crate) subkey: SubkeyTrust,
}

#[axum::async_trait]
impl CallForwarder for MeshCall {
    async fn forward(
        &self,
        route: &BelievedRoute,
        credential: PrincipalCredential,
        certificate: Option<&SubkeyCertificate>,
        mcp: Value,
        call: &str,
    ) -> Result<Value, ForwardRefusal> {
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let key = self
            .subkey
            .assertion_key(
                route.certificate.as_ref(),
                route.grant.route_grant.grant_epoch,
                now,
            )
            .map_err(|_| ForwardRefusal::Unreachable)?;
        let mut dialer = self.dialer.lock().await;
        let dialed = dialer
            .dial_principal_for_entry(
                &route.grant,
                &key,
                route.certificate.as_ref(),
                certificate,
                mcp,
                credential,
                call,
            )
            .await
            .map_err(|_| ForwardRefusal::Unreachable)?;
        Ok(dialed.answer)
    }
}
