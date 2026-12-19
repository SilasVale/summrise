//! Production wiring: the hostless node/transport adapter, the slice-2 hook implementations and
//! the boot install hook.
//!
//! Slice 2 owns the ledger, sync, membership and transport; slice 3 only reads the canonical view,
//! merges caller-carried epoch proofs through the node, dials one `mcp.call` frame to the target
//! peer, and runs the local MCP server on the target. Nothing here reads `ledger.json` directly or
//! consults the legacy host.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::group::hostless::{
    self, CanonicalView, HostlessAuditHook, HostlessError, HostlessFuture, HostlessMcpHook,
};

use super::audit::GroupAuditStore;
use super::exec::{DeviceServerExecutor, DirectExecutor, DirectTarget};
use super::frame::{sign_page_grant_with_identity, PageGrant};
use super::{DirectBackend, DirectError, DirectFuture, DirectStateView};

static NEXT_FRAME_ID: AtomicU64 = AtomicU64::new(1);

fn next_frame_id() -> u64 {
    NEXT_FRAME_ID.fetch_add(1, Ordering::Relaxed)
}

fn view_from(view: CanonicalView) -> DirectStateView {
    DirectStateView {
        this_device_id: view.this_device_id,
        group_id: view.group_id,
        genesis_id: view.genesis_id,
        fence_id: view.fence_id,
        generation: view.generation,
        epoch: view.epoch,
        snapshot: view.snapshot,
        admin_conflict: view.admin_conflict,
        member_names: BTreeMap::new(),
    }
}

/// The production backend over the installed hostless node.
pub struct HostlessBackend {
    node: Arc<hostless::HostlessNode>,
    audit: Arc<GroupAuditStore>,
    identity: Option<summrise_mesh::Identity>,
}

impl HostlessBackend {
    /// Build the backend over one node. `identity` is this device's mesh key (for signing page
    /// grants); without it, page calls fail closed and fleet-token calls still work.
    pub fn new(
        node: Arc<hostless::HostlessNode>,
        audit: Arc<GroupAuditStore>,
        identity: Option<summrise_mesh::Identity>,
    ) -> Self {
        Self {
            node,
            audit,
            identity,
        }
    }
}

impl DirectBackend for HostlessBackend {
    fn view(&self) -> DirectFuture<'_, Option<DirectStateView>> {
        Box::pin(async move { self.node.canonical_view().await.map(view_from) })
    }

    fn merge_epoch_proof<'a>(
        &'a self,
        proof: Vec<crate::group::fence::FenceRecord>,
    ) -> DirectFuture<'a, Result<DirectStateView, DirectError>> {
        Box::pin(async move {
            self.node
                .merge_epoch_proof(proof)
                .await
                .map(view_from)
                .map_err(DirectError::from)
        })
    }

    fn call_peer<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget: Duration,
    ) -> DirectFuture<'a, Result<Value, DirectError>> {
        Box::pin(async move {
            let payload = hostless::protocol::request_envelope(op, params, next_frame_id());
            let budget_ms = budget.as_millis().max(100) as u64;
            self.node
                .call_peer_raw(peer, payload, budget_ms)
                .await
                .map_err(map_peer_error)
        })
    }

    /// R5: export the node's bounded canonical fence records so a lagging target can verify a
    /// newer caller epoch. A failed export never blocks the call — the frame goes without proof
    /// and a lagging target answers `stale_epoch` (target-behind advice).
    fn epoch_proof(
        &self,
        upto_epoch: u64,
    ) -> DirectFuture<'_, Vec<crate::group::fence::FenceRecord>> {
        Box::pin(async move {
            match self.node.epoch_proof_records(upto_epoch).await {
                Ok(records) => records,
                Err(error) => {
                    eprintln!(
                        "summrise-device: direct MCP epoch proof export unavailable ({})",
                        error.code
                    );
                    Vec::new()
                }
            }
        })
    }

    fn sign_page_grant(&self, grant: &mut PageGrant) -> Result<(), DirectError> {
        let Some(identity) = self.identity.as_ref() else {
            return Err(DirectError::new(
                "group_unavailable",
                "this device's identity key is unavailable, so it cannot sign a page grant",
            ));
        };
        sign_page_grant_with_identity(identity, grant)
    }

    fn audit(&self) -> Arc<GroupAuditStore> {
        Arc::clone(&self.audit)
    }

    fn now_ms(&self) -> u64 {
        super::now_ms()
    }
}

/// Map one hostless transport/peer error to the direct-path closed error: a transport failure is
/// marked `transport` (caller row `sent_unacked`); a target-answered refusal stays authoritative.
///
/// R5/R12: the target hook emits distinct closed wire codes for the two stale-epoch directions
/// and for a stale token (`target_behind`, `token_stale`); the caller maps them back to
/// `stale_epoch` plus the internal `cause` so page/HTTP codes stay `stale_epoch` while the
/// remediation advice names the right machine. `token_not_synced` stays its own retryable code so
/// `/mcp/all` advises syncing the target instead of looping on re-mint.
pub fn map_peer_error(error: HostlessError) -> DirectError {
    let retry = error.retry_after_ms;
    match error.code.as_str() {
        "no_mesh" | "unreachable" | "no_peer_route" | "unreachable_peer" => DirectError::transport(
            "target_unreachable",
            "the target machine could not be reached directly",
            Some(retry.unwrap_or(1_000)),
        ),
        "timeout" => DirectError::transport(
            "timeout",
            "the target did not answer before the caller's deadline",
            Some(retry.unwrap_or(1_000)),
        ),
        "protocol_error" => DirectError::transport(
            "bad_gateway",
            "the target answered with a frame this device could not read",
            Some(1_000),
        ),
        "payload_too_large" => DirectError::new("payload_too_large", error.message),
        "not_member" => DirectError::new(
            "not_a_member",
            "the target refused the caller as a non-member",
        ),
        "mcp_not_available" | "hostless_unavailable" => DirectError::retry(
            "group_unavailable",
            "the target does not serve direct group MCP",
            1_000,
        ),
        "target_timeout" => DirectError::new(
            "timeout",
            "the target did not finish the call before its deadline",
        ),
        "stale_epoch" => DirectError::new("stale_epoch", error.message).with_cause("caller_behind"),
        "target_behind" => {
            DirectError::new("stale_epoch", error.message).with_cause("target_behind")
        }
        "token_stale" => DirectError::new("stale_epoch", error.message).with_cause("token_stale"),
        "token_not_synced" => {
            DirectError::retry("token_not_synced", error.message, retry.unwrap_or(1_000))
        }
        _ => DirectError {
            code: error.code,
            message: error.message,
            retry_after_ms: error.retry_after_ms,
            transport: false,
            cause: None,
        },
    }
}

/// Map a direct target error to the hostless wire envelope: a direction-bearing `stale_epoch`
/// becomes its distinct closed wire code so the caller can name the right machine to sync; every
/// other code passes through unchanged.
fn target_error_to_hostless(error: DirectError) -> HostlessError {
    let code = match (error.code.as_str(), error.cause) {
        ("stale_epoch", Some("target_behind")) => "target_behind",
        ("stale_epoch", Some("token_stale")) => "token_stale",
        _ => error.code.as_str(),
    };
    let mut mapped = HostlessError::new(code, error.message);
    if let Some(ms) = error.retry_after_ms {
        mapped = mapped.with_retry_after_ms(ms);
    }
    mapped
}

/// The slice-2 hook implementations: `mcp.call` and `audit.read` both route to the installed
/// [`DirectTarget`]. Slice 2 authenticates the peer and wraps the result/error in the hostless
/// envelope; it does no authorization or audit for MCP.
pub struct HostlessTargetHooks {
    target: Arc<DirectTarget>,
}

impl HostlessTargetHooks {
    pub fn new(target: Arc<DirectTarget>) -> Self {
        Self { target }
    }
}

impl HostlessMcpHook for HostlessTargetHooks {
    fn handle_mcp_call<'a>(&'a self, peer: &'a str, params: &'a Value) -> HostlessFuture<'a> {
        Box::pin(async move {
            self.target
                .mcp_call(peer, params)
                .await
                .map_err(target_error_to_hostless)
        })
    }

    fn handle_mcp_call_controlled<'a>(
        &'a self,
        peer: &'a str,
        params: &'a Value,
        control: Option<crate::remote::CallControl>,
    ) -> HostlessFuture<'a> {
        Box::pin(async move {
            self.target
                .mcp_call_controlled(peer, params, control)
                .await
                .map_err(target_error_to_hostless)
        })
    }
}

impl HostlessAuditHook for HostlessTargetHooks {
    fn handle_audit_read<'a>(&'a self, peer: &'a str, params: &'a Value) -> HostlessFuture<'a> {
        Box::pin(async move {
            self.target
                .audit_read(peer, params)
                .await
                .map_err(target_error_to_hostless)
        })
    }
}

/// Boot wiring: install the direct-MCP target hooks and caller backend over the hostless node
/// that `http::serve` installed and the device's existing `DeviceServer`.
///
/// Idempotent and safe to call on a non-hostless process (it does nothing when no hostless node
/// is installed, so the legacy host mode is untouched). The caller passes the same `Arc<DeviceServer>`
/// the local MCP doors use; the target executes through it directly, never over a second hop.
pub fn install_target(server: Arc<crate::mcp::DeviceServer>, data_dir: PathBuf) {
    let Some(node) = hostless::installed() else {
        return;
    };
    let audit = Arc::new(GroupAuditStore::new(&data_dir));
    let identity = match crate::identity::load_or_mint(&data_dir) {
        Ok(identity) => Some(identity),
        Err(error) => {
            eprintln!(
                "summrise-device: direct MCP page grants are unavailable: the device identity could not be loaded ({error}); fleet-token calls still work"
            );
            None
        }
    };
    let backend: Arc<dyn DirectBackend> =
        Arc::new(HostlessBackend::new(node, Arc::clone(&audit), identity));
    let executor: Arc<dyn DirectExecutor> = Arc::new(DeviceServerExecutor::new(server));
    let target = Arc::new(DirectTarget::new(Arc::clone(&backend), executor));
    let hooks = Arc::new(HostlessTargetHooks::new(Arc::clone(&target)));
    // Publish the caller-side backend/target first, then the slice-2 hooks, so a frame that
    // arrives the moment the hook is installed already has a wired target.
    super::install_backend(backend);
    super::install_target_instance(target);
    hostless::install_mcp_hook(hooks.clone());
    hostless::install_audit_hook(hooks);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_errors_are_marked_sent_unacked_and_target_errors_are_not() {
        let unreachable = map_peer_error(HostlessError::new("unreachable", "dial failed"));
        assert!(unreachable.transport);
        assert_eq!(unreachable.code, "target_unreachable");
        assert_eq!(unreachable.http_status(), 503);
        let timeout = map_peer_error(HostlessError::new("timeout", "no answer"));
        assert!(timeout.transport);
        assert_eq!(timeout.code, "timeout");
        assert_eq!(timeout.http_status(), 504);
        let refused = map_peer_error(HostlessError::new("stale_epoch", "old epoch"));
        assert!(!refused.transport);
        assert_eq!(refused.code, "stale_epoch");
        assert_eq!(refused.http_status(), 401);
        let target_timeout = map_peer_error(HostlessError::new("target_timeout", "too slow"));
        assert!(!target_timeout.transport);
        assert_eq!(target_timeout.code, "timeout");
        assert_eq!(target_timeout.http_status(), 504);

        // R5/R12 direction and not-synced mappings.
        let caller_behind = map_peer_error(HostlessError::new("stale_epoch", "caller behind"));
        assert_eq!(caller_behind.code, "stale_epoch");
        assert_eq!(caller_behind.cause, Some("caller_behind"));
        assert_eq!(caller_behind.http_status(), 401);
        let target_behind = map_peer_error(HostlessError::new("target_behind", "target behind"));
        assert_eq!(target_behind.code, "stale_epoch");
        assert_eq!(target_behind.cause, Some("target_behind"));
        assert_eq!(target_behind.http_status(), 401);
        let token_stale = map_peer_error(HostlessError::new("token_stale", "old mint epoch"));
        assert_eq!(token_stale.code, "stale_epoch");
        assert_eq!(token_stale.cause, Some("token_stale"));
        let not_synced = map_peer_error(HostlessError::new("token_not_synced", "mint not synced"));
        assert!(!not_synced.transport);
        assert_eq!(not_synced.code, "token_not_synced");
        assert_eq!(not_synced.http_status(), 503);
        assert_eq!(not_synced.retry_after_ms(), Some(1_000));

        // The hook maps a direction-bearing target error to its wire code; plain codes pass.
        let wire = target_error_to_hostless(
            DirectError::new("stale_epoch", "behind").with_cause("target_behind"),
        );
        assert_eq!(wire.code, "target_behind");
        let wire = target_error_to_hostless(
            DirectError::new("stale_epoch", "old mint").with_cause("token_stale"),
        );
        assert_eq!(wire.code, "token_stale");
        let wire = target_error_to_hostless(DirectError::new("stale_epoch", "caller behind"));
        assert_eq!(wire.code, "stale_epoch");
        let wire = target_error_to_hostless(DirectError::new("token_not_synced", "mint"));
        assert_eq!(wire.code, "token_not_synced");
    }
}
