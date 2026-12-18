//! Production wiring for the three hub MCP doors: the hub's `DeviceServer` handle, the mesh
//! grant/principal dialer and the control adapter assembled into one [`McpState`].
//!
//! `serve_entry` builds this once at boot; the hub process is the only caller. Unit tests in
//! `entry/mcp/tests` build the state directly with fakes and never touch this module's mesh or
//! `DeviceServer` seams.

use std::sync::Arc;
use std::time::Duration;

use super::audit::McpAuditSink;
use super::control::McpControl;
use super::forward::{DialFailure, Dialed, GrantDialer};
use super::production::ProductionControl;
use super::self_device::{SelfDevice, SelfExecutor};
use super::state::McpState;
use crate::config::Config;
use crate::entry::directory::DirectoryStore;
use crate::entry::subkey::SubkeyTrust;
use crate::entry::HubAuthFacts;

/// What the hub process hands the entry beyond its auth facts: the loopback router's one
/// `DeviceServer` for self-targeted calls, and the mesh link the entry dials with.
///
/// Both are `None` for direct `serve_entry` fixtures (a door still answers its gates and local
/// shapes, but a remote forward answers the closed `503 unavailable` and a self target does too).
#[derive(Default)]
pub(crate) struct McpWiring {
    /// The hub's own MCP server (the same instance the loopback `/mcp` serves).
    pub(crate) server: Option<Arc<crate::mcp::DeviceServer>>,
    /// The hub process's mesh link, cloned from the one the loopback router also serves.
    pub(crate) mesh: Option<crate::mesh::MeshLink>,
}

/// The production [`GrantDialer`]: one mesh dialer over the hub's mesh link, deriving the
/// route-verifying key from the same pinned root and epoch floor the entry's trust reads.
pub(crate) struct ProductionDialer {
    dialer: tokio::sync::Mutex<crate::mesh::Dialer>,
    trust: SubkeyTrust,
}

impl ProductionDialer {
    /// Build one dialer over `link`; the revocation pin is the process's shared pin for `data`.
    pub(crate) fn new(
        link: crate::mesh::MeshLink,
        trust: SubkeyTrust,
        data: &std::path::Path,
    ) -> Self {
        ProductionDialer {
            dialer: tokio::sync::Mutex::new(crate::mesh::Dialer::new(
                link,
                crate::revocations::shared(data),
            )),
            trust,
        }
    }

    /// The key that signed `route`: the root, or the route's epoch subkey certificate.
    fn route_key(
        &self,
        route_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        grant_epoch: u64,
    ) -> Result<ed25519_dalek::VerifyingKey, ()> {
        let now = crate::http::now_ms().max(0) as u64;
        self.trust
            .document_key(route_subkey, grant_epoch, now)
            .map_err(|_| ())
    }
}

#[axum::async_trait]
impl GrantDialer for ProductionDialer {
    async fn dial_grant(
        &self,
        route: &summrise_protocol::route::RouteGrantEnvelope,
        grant: &summrise_protocol::GrantEnvelope,
        grant_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        route_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        mcp: serde_json::Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialFailure> {
        let key = self
            .route_key(route_subkey, route.route_grant.grant_epoch)
            .map_err(|_| DialFailure::Unreachable)?;
        let mut dialer = self.dialer.lock().await;
        let dialed = dialer
            .dial_grant_for_entry(
                route,
                &key,
                route_subkey,
                grant,
                grant_subkey,
                mcp,
                trace,
                answer_timeout,
            )
            .await
            .map_err(dial_failure)?;
        Ok(Dialed {
            payload: dialed.answer,
            connect_ms: dialed.connect_ms,
            wait_ms: dialed.wait_ms,
        })
    }

    async fn dial_principal(
        &self,
        route: &summrise_protocol::route::RouteGrantEnvelope,
        principal: &summrise_protocol::PrincipalCredential,
        principal_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        route_subkey: Option<&summrise_protocol::SubkeyCertificate>,
        mcp: serde_json::Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialFailure> {
        let key = self
            .route_key(route_subkey, route.route_grant.grant_epoch)
            .map_err(|_| DialFailure::Unreachable)?;
        let mut dialer = self.dialer.lock().await;
        let dialed = dialer
            .dial_principal_for_entry_with_trace(
                route,
                &key,
                route_subkey,
                principal,
                principal_subkey,
                mcp,
                trace,
                answer_timeout,
            )
            .await
            .map_err(dial_failure)?;
        Ok(Dialed {
            payload: dialed.answer,
            connect_ms: dialed.connect_ms,
            wait_ms: dialed.wait_ms,
        })
    }
}

/// Map one mesh dial failure to the MCP forward path's closed failure: the answer wait expiring is
/// the structured timeout (the target may still be running), everything else is unreachable.
fn dial_failure(error: crate::mesh::DialError) -> DialFailure {
    match error {
        crate::mesh::DialError::Timeout => DialFailure::Timeout,
        _ => DialFailure::Unreachable,
    }
}

/// Assemble the hub entry's MCP state from the boot facts.
pub(crate) fn build_state(
    config: &Config,
    facts: &HubAuthFacts,
    control: Option<&summrise_control::serve::ControlState>,
    wiring: McpWiring,
    audit_sink: Arc<dyn McpAuditSink>,
    directory: Option<Arc<DirectoryStore>>,
    own_peer: &str,
) -> McpState {
    let workspace_pin = facts.workspace_pin.clone().or_else(|| {
        control.map(|state| (state.workspace_id().as_hex(), state.role().grant_epoch()))
    });
    let workspace_hex: Arc<str> = workspace_pin
        .as_ref()
        .map(|(workspace, _)| workspace.clone())
        .or_else(|| control.map(|state| state.workspace_id().as_hex()))
        .unwrap_or_default()
        .into();
    let route_trust = facts.root_key.map(|root_key| SubkeyTrust {
        root_key,
        min_epoch: facts.subkey_min_epoch,
    });
    let dialer: Option<Arc<dyn GrantDialer>> = wiring.mesh.and_then(|mesh| {
        route_trust.map(|trust| {
            Arc::new(ProductionDialer::new(mesh, trust, &config.data)) as Arc<dyn GrantDialer>
        })
    });
    let self_device: Option<Arc<dyn SelfExecutor>> = wiring.server.map(|server| {
        Arc::new(SelfDevice::new(
            server,
            facts.root_key,
            own_peer,
            own_peer,
            workspace_pin.as_ref().map(|(workspace, epoch)| {
                crate::node::WorkspacePin::from_credential(workspace, *epoch)
            }),
        )) as Arc<dyn SelfExecutor>
    });
    let control: Option<Arc<dyn McpControl>> =
        control.map(|state| Arc::new(ProductionControl::new(state.clone())) as Arc<dyn McpControl>);
    let release = config.release();
    let version: Arc<str> = Arc::from(release.version.as_str());
    let now = Arc::new(|| crate::http::now_ms().max(0) as u64);
    McpState::new(
        config.role.role,
        control,
        Arc::new(crate::mcp::Audit::new(&config.data)),
        audit_sink,
        version,
        Arc::from(own_peer),
        workspace_hex,
        workspace_pin,
        crate::principal::ReplayLog::new(),
        route_trust,
        directory,
        dialer,
        self_device,
        now,
    )
}

/// The `McpWiring`-independent gate answer for a router whose state was built without an MCP
/// state (the hub-entry test fixtures and a non-hub door): the role decides the closed answer.
pub(crate) fn gate_without_state(role: crate::config::Role) -> axum::response::Response {
    use axum::response::IntoResponse as _;
    if role != crate::config::Role::Hub {
        super::wire::WireError::forbidden("hub_only").into_response()
    } else {
        super::wire::WireError::unavailable("unavailable").into_response()
    }
}
