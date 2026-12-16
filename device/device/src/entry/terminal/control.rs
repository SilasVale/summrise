//! The terminal stream's seam over the hub control role (S2): resolve the path device by
//! ownership only, then prepare one stream's authority — a one-tool child grant for `terminal.read`
//! and, for a remote target, the one-shot route the mesh dial checks.
//!
//! This is the read-path precedent ([`crate::entry::reads::control`]) applied to a long-lived
//! stream: the stream open carries only the verified entry cookie, so the entry mints the same
//! one-tool, non-destructive child grant a read mints and the target admits it under
//! `terminal.read`. The hub's own device needs no route (`route: None`) and is served in-process by
//! the target admission/producer; a remote target gets one one-shot route from
//! `route_for_target`, exactly as `/mcp` and the J reads do.

use summrise_control::serve::{ControlState, RouteIssueRefusal};
use summrise_control::token::CHILD_GRANT_TTL_S;
use summrise_protocol::{GrantEnvelope, SubkeyCertificate};

use crate::entry::mcp::control::{DeviceRef, IssuedRoute};

/// The one tool a terminal stream is audited under and its child grant covers.
pub(crate) const STREAM_TOOL: &str = "terminal.read";

/// The matrix route id of the terminal stream (the entry's ingress row names it).
pub(crate) const STREAM_ROUTE: &str = "terminal.stream";

/// What one admitted stream needs before dialing: the child grant and the one-shot route.
#[derive(Clone, Debug)]
pub(crate) struct PreparedStream {
    /// The child grant minted for exactly [`STREAM_TOOL`].
    pub(crate) grant: GrantEnvelope,
    /// The epoch subkey certificate that signed the child grant, when one did.
    pub(crate) grant_subkey: Option<SubkeyCertificate>,
    /// The one-shot route to the target; `None` only for the hub's own device.
    pub(crate) route: Option<IssuedRoute>,
}

/// Why a stream could not be prepared: closed refusals before any dial and any row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrepareStreamRefusal {
    /// No usable device/grant/route material: the closed 503 `unavailable`.
    Unavailable,
    /// Produced facts did not verify: the seam's typed variant; production refuses as
    /// `Unavailable`, tests inject it to prove the closed mapping.
    #[allow(dead_code)]
    BadFacts,
}

/// The control seam the terminal stream opener asks. Every method is sync except the route mint,
/// mirroring the control role's own split between registry facts and signing.
#[axum::async_trait]
pub(crate) trait StreamControl: Send + Sync {
    /// Resolve one canonical wire id by ownership only. `None` is the uniform unknown device.
    fn resolve_device(&self, wire_id: &str) -> Option<DeviceRef>;
    /// Mint the stream's one-tool child grant and (for a remote target) its one-shot route.
    async fn prepare_stream(
        &self,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<PreparedStream, PrepareStreamRefusal>;
    /// The hub's own mesh peer id: a target equal to it is served in-process, never dialed.
    fn own_peer(&self) -> &str;
}

/// The production [`StreamControl`]: registry resolution and control-role minting.
pub(crate) struct ControlStreams {
    state: ControlState,
}

impl ControlStreams {
    /// Wrap the hub's opened control state.
    pub(crate) fn new(state: ControlState) -> Self {
        ControlStreams { state }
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
impl StreamControl for ControlStreams {
    fn resolve_device(&self, wire_id: &str) -> Option<DeviceRef> {
        // Ownership only (R2): `get_for` is keyed by (device, workspace); call-policy is not a
        // stream-read concern, exactly as the J reads resolve.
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

    async fn prepare_stream(
        &self,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<PreparedStream, PrepareStreamRefusal> {
        let workspace = self.state.workspace_id();
        {
            let role = self.state.role();
            let devices = role
                .devices
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(registered) = devices.get_for(&target.wire_id, &workspace) else {
                return Err(PrepareStreamRefusal::Unavailable);
            };
            if registered.public_key != target.peer_id {
                return Err(PrepareStreamRefusal::Unavailable);
            }
            if role.revocations.is_revoked(&target.peer_id) {
                return Err(PrepareStreamRefusal::Unavailable);
            }
        }
        // The child grant is exactly one non-destructive read tool: a stream observer has no
        // write or destructive authority, whatever role opened the SSE read.
        let signed = self
            .state
            .role()
            .mint_grant(
                &target.peer_id,
                vec![STREAM_TOOL.to_owned()],
                CHILD_GRANT_TTL_S,
                false,
                now_ms,
            )
            .map_err(|_| PrepareStreamRefusal::Unavailable)?;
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
                    PrepareStreamRefusal::Unavailable
                }
            })?;
            Some(IssuedRoute {
                envelope: issued.envelope,
                subkey: issued.subkey,
            })
        };
        Ok(PreparedStream {
            grant,
            grant_subkey: signed.subkey,
            route,
        })
    }

    fn own_peer(&self) -> &str {
        self.state.hub_node_id()
    }
}
