//! The read seam over the control role: resolve a device, report presence, and prepare one read's
//! authority (a one-tool child grant plus the one-shot route when the target is remote).
//!
//! The production adapter is the only place that names `summrise_control`'s token/route/registry
//! API for reads; tests implement [`ReadControl`] with in-memory fakes (resolution table, presence
//! answer, canned grant/route failure) so the hub's read handlers and error mapping are proven
//! without a mesh or a control store.

use summrise_control::serve::{ControlState, RouteIssueRefusal};
use summrise_control::token::CHILD_GRANT_TTL_S;
use summrise_protocol::{GrantEnvelope, SubkeyCertificate};

use super::presence::ReadPresence;
use crate::entry::mcp::control::{DeviceRef, IssuedRoute};

/// What one admitted remote read needs before dialing: the child grant and the one-shot route.
#[derive(Clone, Debug)]
pub(crate) struct PreparedRead {
    /// The child grant minted for exactly the read's tool.
    pub(crate) grant: GrantEnvelope,
    /// The epoch subkey certificate that signed the child grant, when one did.
    pub(crate) grant_subkey: Option<SubkeyCertificate>,
    /// The one-shot route to the target; `None` only for the hub's own device.
    pub(crate) route: Option<IssuedRoute>,
}

/// Why a read could not be prepared: closed refusals before any dial and any row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrepareReadRefusal {
    /// No usable device/route material: the closed 503 `unavailable`.
    Unavailable,
    /// Produced facts did not verify: the closed 502 `bad_gateway`.
    #[allow(dead_code)]
    // the seam's typed variant; production refuses as Unavailable, tests inject it
    BadFacts,
}

/// The control seam the J reads ask. Every method is sync except the route mint, mirroring the
/// control role's own split between registry facts and signing.
#[axum::async_trait]
pub(crate) trait ReadControl: Send + Sync {
    /// Resolve one canonical wire id by ownership only. `None` is the uniform unknown-device 404.
    fn resolve_device(&self, wire_id: &str) -> Option<DeviceRef>;
    /// What the hub knows about this target's readiness before dialing (production: `Unknown`).
    fn presence(&self, target: &DeviceRef) -> ReadPresence;
    /// Mint the read's one-tool child grant and (for a remote target) its one-shot route.
    async fn prepare_read(
        &self,
        target: &DeviceRef,
        tool: &'static str,
        now_ms: u64,
    ) -> Result<PreparedRead, PrepareReadRefusal>;
    /// The hub's own mesh peer id: a target equal to it is served in-process, never dialed.
    fn own_peer(&self) -> &str;
}

/// The production [`ReadControl`]: registry resolution, the presence fact and control-role minting.
pub(crate) struct ControlRead {
    state: ControlState,
}

impl ControlRead {
    /// Wrap the hub's opened control state.
    pub(crate) fn new(state: ControlState) -> Self {
        ControlRead { state }
    }

    /// The control crate's device view of one S4 device.
    fn device_in(target: &DeviceRef) -> summrise_control::token::DeviceRef {
        summrise_control::token::DeviceRef {
            wire_id: target.wire_id.clone(),
            name: target.name.clone(),
            peer_id: target.peer_id.clone(),
        }
    }
}

#[axum::async_trait]
impl ReadControl for ControlRead {
    fn resolve_device(&self, wire_id: &str) -> Option<DeviceRef> {
        // Ownership only (R2): `get_for` is keyed by (device, workspace); call-policy is not a
        // read concern and was not the console's J-read rule.
        let role = self.state.role();
        let workspace = role.workspace_id();
        let devices = role
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let device = devices.get_for(wire_id, &workspace)?;
        Some(DeviceRef {
            wire_id: device.id.clone(),
            name: device.name.clone(),
            peer_id: device.public_key.clone(),
        })
    }

    fn presence(&self, _target: &DeviceRef) -> ReadPresence {
        // Production has no read-presence source wired at the hub entry yet (R1): the dial decides.
        ReadPresence::Unknown
    }

    async fn prepare_read(
        &self,
        target: &DeviceRef,
        tool: &'static str,
        now_ms: u64,
    ) -> Result<PreparedRead, PrepareReadRefusal> {
        let workspace = self.state.workspace_id();
        {
            let role = self.state.role();
            let devices = role
                .devices
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(registered) = devices.get_for(&target.wire_id, &workspace) else {
                return Err(PrepareReadRefusal::Unavailable);
            };
            if registered.public_key != target.peer_id {
                return Err(PrepareReadRefusal::Unavailable);
            }
            if role.revocations.is_revoked(&target.peer_id) {
                return Err(PrepareReadRefusal::Unavailable);
            }
        }
        let signed = self
            .state
            .role()
            .mint_grant(
                &target.peer_id,
                vec![tool.to_owned()],
                CHILD_GRANT_TTL_S,
                false,
                now_ms,
            )
            .map_err(|_| PrepareReadRefusal::Unavailable)?;
        let grant = GrantEnvelope {
            grant: signed.grant,
            signature: summrise_control::hex::encode(&signed.signature.to_bytes()),
        };
        let route = if target.peer_id == self.state.hub_node_id() {
            None
        } else {
            let issued = summrise_control::serve::route_for_target(
                &self.state,
                &Self::device_in(target),
                now_ms,
            )
            .await
            .map_err(|refusal| match refusal {
                RouteIssueRefusal::Revoked | RouteIssueRefusal::Unavailable => {
                    PrepareReadRefusal::Unavailable
                }
            })?;
            Some(IssuedRoute {
                envelope: issued.envelope,
                subkey: issued.subkey,
            })
        };
        Ok(PreparedRead {
            grant,
            grant_subkey: signed.subkey,
            route,
        })
    }

    fn own_peer(&self) -> &str {
        self.state.hub_node_id()
    }
}
