//! The production [`McpControl`] adapter: maps the S4 seam onto `summrise_control`.
//!
//! One adapter, one place where S4 names the control crate's token/route API. The handlers never
//! import `summrise_control`; tests use the in-memory fake. Every conversion here is a field move
//! or a closed-refusal mapping - no policy lives in the adapter.

use summrise_control::serve::ControlState;
use summrise_control::serve::RouteIssueRefusal;
use summrise_control::token as control_token;
use summrise_control::tokens::TokenKind;

use super::control::{
    BridgeMintRefusal, DeviceRef, GrantRefusalCode, IssuedRoute, McpControl, MintedAssertion,
    PageAuthority, PrepareRefusal, Prepared, Resolution, TokenFacts, TokenRefusal, WireRefusal,
};
use summrise_control::workspace::Role as ControlRole;

/// Map the protocol role the S4 facts carry onto the control role.
fn role_to_control(role: summrise_protocol::Role) -> ControlRole {
    match role {
        summrise_protocol::Role::Member => ControlRole::Member,
        summrise_protocol::Role::Operator => ControlRole::Operator,
        summrise_protocol::Role::Admin => ControlRole::Admin,
    }
}

/// Map the control role back onto the protocol role.
fn role_from_control(role: ControlRole) -> summrise_protocol::Role {
    match role {
        ControlRole::Member => summrise_protocol::Role::Member,
        ControlRole::Operator => summrise_protocol::Role::Operator,
        ControlRole::Admin => summrise_protocol::Role::Admin,
    }
}

/// The hub entry's control role behind the S4 seam.
pub(crate) struct ProductionControl {
    state: ControlState,
}

impl ProductionControl {
    /// Wrap the opened hub control state.
    pub(crate) fn new(state: ControlState) -> Self {
        ProductionControl { state }
    }

    /// The control crate's device view of one S4 device.
    fn device_in(device: &DeviceRef) -> control_token::DeviceRef {
        control_token::DeviceRef {
            wire_id: device.wire_id.clone(),
            name: device.name.clone(),
            peer_id: device.peer_id.clone(),
        }
    }

    /// The S4 device view of one control device.
    fn device_out(device: control_token::DeviceRef) -> DeviceRef {
        DeviceRef {
            wire_id: device.wire_id,
            name: device.name,
            peer_id: device.peer_id,
        }
    }

    /// The control crate's token view of one authenticated S4 token.
    ///
    /// The S4 facts are the door-facing reduction of the token record; the adapter restores the
    /// fields the control functions read. `name` is audit-only and unused by these calls; the
    /// legacy `grant_epoch`/`role` become ordinary present values because `authenticate_token`
    /// already admitted the record under the live epoch and refused a member role.
    fn facts_in(facts: &TokenFacts) -> control_token::TokenFacts {
        control_token::TokenFacts {
            id: facts.id.clone(),
            name: String::new(),
            kind: if facts.fleet {
                TokenKind::Fleet
            } else {
                TokenKind::Device
            },
            device_id: facts.device_id.clone(),
            device_ids: facts.device_ids.clone(),
            tools: facts.tools.clone(),
            allow_destructive: facts.allow_destructive,
            workspace_hex: facts.workspace_hex.clone(),
            grant_epoch: Some(facts.grant_epoch),
            expires_at_ms: facts.expires_at_ms,
            role: Some(role_to_control(facts.role)),
        }
    }

    /// Convert one control-issued route into the crate's route view.
    fn route_out(route: summrise_control::router::IssuedRoute) -> IssuedRoute {
        IssuedRoute {
            envelope: route.envelope,
            subkey: route.subkey,
        }
    }
}

fn map_token_refusal(refusal: control_token::TokenAuthRefusal) -> TokenRefusal {
    match refusal {
        control_token::TokenAuthRefusal::Unknown => TokenRefusal::Unknown,
        control_token::TokenAuthRefusal::Expired => TokenRefusal::Expired,
        control_token::TokenAuthRefusal::StaleEpoch => TokenRefusal::StaleEpoch,
        control_token::TokenAuthRefusal::Member => TokenRefusal::Member,
    }
}

fn map_grant_refusal(refusal: control_token::GrantBearerRefusal) -> GrantRefusalCode {
    match refusal {
        control_token::GrantBearerRefusal::Malformed
        | control_token::GrantBearerRefusal::InvalidGrantSignature => {
            GrantRefusalCode::InvalidSignature
        }
        control_token::GrantBearerRefusal::GrantDeviceMismatch => GrantRefusalCode::DeviceMismatch,
        control_token::GrantBearerRefusal::GrantExpired => GrantRefusalCode::Expired,
        control_token::GrantBearerRefusal::StaleEpoch => GrantRefusalCode::StaleEpoch,
        control_token::GrantBearerRefusal::WorkspaceDenied => GrantRefusalCode::WorkspaceDenied,
    }
}

fn map_wire_refusal(refusal: control_token::WireRefusal) -> WireRefusal {
    match refusal {
        control_token::WireRefusal::Unknown => WireRefusal::Unknown,
        control_token::WireRefusal::PolicyDenied => WireRefusal::PolicyDenied,
    }
}

fn map_resolution(resolution: control_token::Resolution) -> Resolution {
    match resolution {
        control_token::Resolution::Resolved(device) => {
            Resolution::Resolved(ProductionControl::device_out(device))
        }
        control_token::Resolution::Unknown => Resolution::Unknown,
        control_token::Resolution::OutOfScope => Resolution::OutOfScope,
        control_token::Resolution::Ambiguous(devices) => Resolution::Ambiguous(
            devices
                .into_iter()
                .map(ProductionControl::device_out)
                .collect(),
        ),
        control_token::Resolution::AmbiguousService(devices) => Resolution::AmbiguousService(
            devices
                .into_iter()
                .map(ProductionControl::device_out)
                .collect(),
        ),
        control_token::Resolution::PolicyDenied { workspace_mismatch } => {
            Resolution::PolicyDenied { workspace_mismatch }
        }
        control_token::Resolution::Revoked => Resolution::Revoked,
    }
}

fn map_prepare_refusal(refusal: control_token::PrepareRefusal) -> PrepareRefusal {
    match refusal {
        control_token::PrepareRefusal::Unavailable => PrepareRefusal::Unavailable,
        control_token::PrepareRefusal::Malformed => PrepareRefusal::BadFacts,
    }
}

fn map_route_refusal(refusal: RouteIssueRefusal) -> PrepareRefusal {
    match refusal {
        RouteIssueRefusal::Revoked | RouteIssueRefusal::Unavailable => PrepareRefusal::Unavailable,
    }
}

#[axum::async_trait]
impl McpControl for ProductionControl {
    fn authenticate_token(&self, secret: &str, now_ms: u64) -> Result<TokenFacts, TokenRefusal> {
        let facts = control_token::authenticate_token(&self.state, secret, now_ms)
            .map_err(map_token_refusal)?;
        let role = role_from_control(facts.role_or_operator());
        Ok(TokenFacts {
            id: facts.id,
            fleet: facts.kind == TokenKind::Fleet,
            device_ids: facts.device_ids,
            device_id: facts.device_id,
            tools: facts.tools,
            allow_destructive: facts.allow_destructive,
            workspace_hex: facts.workspace_hex,
            grant_epoch: facts.grant_epoch.unwrap_or_default(),
            expires_at_ms: facts.expires_at_ms,
            role,
        })
    }

    fn opens_device(&self, facts: &TokenFacts) -> bool {
        !facts.fleet
    }

    fn opens_aggregate(&self, facts: &TokenFacts) -> bool {
        facts.fleet
    }

    fn scoped_devices(&self, facts: &TokenFacts, now_ms: u64) -> Vec<DeviceRef> {
        control_token::scoped_devices(&self.state, &Self::facts_in(facts), now_ms)
            .into_iter()
            .map(Self::device_out)
            .collect()
    }

    fn online_target(&self, facts: &TokenFacts, now_ms: u64) -> Option<DeviceRef> {
        control_token::online_target(&self.state, &Self::facts_in(facts), now_ms)
            .map(Self::device_out)
    }

    fn resolve(&self, facts: &TokenFacts, requested: &str, now_ms: u64) -> Resolution {
        map_resolution(control_token::resolve(
            &self.state,
            &Self::facts_in(facts),
            requested,
            now_ms,
        ))
    }

    fn resolve_wire_device(&self, wire_id: &str, now_ms: u64) -> Result<DeviceRef, WireRefusal> {
        control_token::resolve_wire_device(&self.state, wire_id, now_ms)
            .map(Self::device_out)
            .map_err(map_wire_refusal)
    }

    fn verify_grant_bearer(
        &self,
        bearer: &str,
        device_id: &str,
        now_ms: u64,
    ) -> Result<
        (
            summrise_protocol::GrantEnvelope,
            Option<summrise_protocol::SubkeyCertificate>,
        ),
        GrantRefusalCode,
    > {
        control_token::verify_grant_bearer(&self.state, bearer, device_id, now_ms)
            .map_err(map_grant_refusal)
    }

    async fn prepare(
        &self,
        facts: &TokenFacts,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<Prepared, PrepareRefusal> {
        let prepared = control_token::prepare(
            &self.state,
            &Self::facts_in(facts),
            &Self::device_in(target),
            now_ms,
        )
        .await
        .map_err(map_prepare_refusal)?;
        Ok(Prepared {
            grant: prepared.grant,
            grant_subkey: prepared.grant_subkey,
            route: prepared.route.map(Self::route_out),
            target: Self::device_out(prepared.target),
        })
    }

    async fn issue_route_for_browser(
        &self,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<IssuedRoute, PrepareRefusal> {
        summrise_control::serve::route_for_target(&self.state, &Self::device_in(target), now_ms)
            .await
            .map(Self::route_out)
            .map_err(map_route_refusal)
    }

    fn mint_page_bridge(
        &self,
        authority: &PageAuthority,
        target_peer: &str,
        holder_hex: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<MintedAssertion, BridgeMintRefusal> {
        let workspace = self.state.workspace_id();
        if authority.workspace != workspace.as_hex() {
            return Err(BridgeMintRefusal::Denied);
        }
        let principal_id = summrise_control::workspace::PrincipalId::from_hex(&authority.principal)
            .ok_or(BridgeMintRefusal::Denied)?;
        let caller = summrise_control::assertion::Caller {
            principal: summrise_control::workspace::Principal {
                workspace,
                role: role_to_control(authority.role),
                principal: principal_id,
            },
            services: authority.services.clone(),
            allow_destructive: authority.allow_destructive,
            // A page credential's signed audience is the workspace; the child narrows that to
            // the one resolved target device below, never wider.
            device_scope: None,
            credential_expires_at_ms: Some(authority.expires_at_ms),
        };
        let request = summrise_control::assertion::MintRequest {
            holder: holder_hex.to_owned(),
            audience: format!("device:{target_peer}"),
            ttl_ms: Some(ttl_ms),
        };
        let minted = self
            .state
            .role()
            // `ControlRole::mint_assertion` has no root arm: it mints under the current epoch
            // subkey only and refuses closed when that chain is not usable.
            .mint_assertion(&caller, &request, now_ms)
            .map_err(|refusal| match refusal {
                summrise_control::assertion::MintRefusal::SubkeyInvalid => {
                    BridgeMintRefusal::Unavailable
                }
                _ => BridgeMintRefusal::Denied,
            })?;
        Ok(MintedAssertion {
            envelope: minted.envelope,
            subkey: minted.subkey,
        })
    }

    fn record_used(&self, token_id: &str, now_ms: u64) {
        control_token::record_used(&self.state, token_id, now_ms);
    }

    async fn record_denied(&self, trace: &str, token_id: Option<&str>, detail: &str) {
        control_token::record_denied(&self.state, trace, token_id, detail).await;
    }
}
