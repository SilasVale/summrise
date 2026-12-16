//! The in-process token interface the target MCP doors consume (S4) and the hub entry's route
//! issuance shares: token authentication and scope, directory resolution, online target
//! selection, child grant + route preparation, grant-shaped bearer verification, best-effort
//! last-use and denial recording.
//!
//! **No wire.** This module never writes a 401 body, a challenge header, a JSON-RPC envelope,
//! nor dials or forwards a frame; S4's doors own the 401/413/406 wire family and the one unary
//! mesh forwarder. It returns typed facts and closed refusals only. It also never signs with a
//! root seed: the child grant and the route are minted by the control role's subkey-only
//! wrappers, and a subkey that no longer chains refuses closed.
//!
//! Order mirrors the console:
//! - `authenticate_token`: unknown/revoked → expired → stale epoch → member (a row from before
//!   roles carried no claim and is admitted; a row that carried the member claim may not call).
//! - `opens_device` / `opens_aggregate`: the door the authenticated record opens.
//! - `scoped_devices`: the token's own list order, registered rows only, removed ids inert.
//! - `resolve`: id → unique name → service / `mcp://` URI, then revocation and workspace policy.
//! - `prepare`: 60 s child grant (token tools/consent, target peer) + 30 s one-shot route
//!   (caller = hub node id, target peer, `mcp://<peer>`), route omitted for the hub itself.

use summrise_protocol::{ServiceName, ServiceUri, ServiceUriError, SubkeyCertificate};

use crate::audit::{Caller, Entry};
use crate::grants::GrantEnvelope;
use crate::router::IssuedRoute;
use crate::serve::state::ControlState;
use crate::serve::wire::short_device_id;
use crate::tokens::{Token, TokenKind};
use crate::workspace::{Role, WorkspaceId};

/// The most devices one token's scope may enumerate (`/mcp/all` initialize bound).
pub const MAX_SCOPED_DEVICES: usize = 4096;

/// The child grant lifetime a token-door call is prepared with, in seconds (design: 60 s).
pub const CHILD_GRANT_TTL_S: u64 = 60;

/// One device as the token interface names it: the wire id the operator sees, its optional
/// name, and the mesh peer id a route and a grant target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRef {
    /// The device's id on the wire (the registry row's id).
    pub wire_id: String,
    /// The name the device registered, when it gave one.
    pub name: Option<String>,
    /// The mesh peer id the mesh authenticates (the registry row's public key; equal to the id
    /// for a valid enrollment).
    pub peer_id: String,
}

impl DeviceRef {
    fn from_device(device: &crate::devices::Device) -> Self {
        DeviceRef {
            wire_id: device.id.clone(),
            name: device.name.clone(),
            peer_id: device.public_key.clone(),
        }
    }
}

/// The authenticated token record, reduced to the facts a door may act on. No hash and no
/// secret: the record id is for audit only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenFacts {
    /// The record id: the audit's `token_id`, never a credential.
    pub id: String,
    /// The operator's label for the token.
    pub name: String,
    /// The door the record opens (`/mcp/all` for a fleet token, `/mcp/<device>` for a device).
    pub kind: TokenKind,
    /// The one device a device token opens; empty on a fleet token.
    pub device_id: String,
    /// The devices a fleet token opens; absent on a device token.
    pub device_ids: Option<Vec<String>>,
    /// The tools the minted child grant may name.
    pub tools: Vec<String>,
    /// The operator's signed consent to destructive tools.
    pub allow_destructive: bool,
    /// The workspace the token belongs to, 32 lowercase hex.
    pub workspace_hex: String,
    /// The workspace grant epoch the token was minted under; `None` is a legacy row (admitted).
    pub grant_epoch: Option<u64>,
    /// When the token stops being a credential; `None` means it never expires.
    pub expires_at_ms: Option<u64>,
    /// The role claim of the record; `None` is a legacy row (admitted as before).
    pub role: Option<Role>,
}

impl TokenFacts {
    fn from_token(record: &Token, workspace: &WorkspaceId) -> Self {
        TokenFacts {
            id: record.id.clone(),
            name: record.name.clone(),
            kind: record.kind(),
            device_id: record.device_id.clone(),
            device_ids: record.device_ids.clone(),
            tools: record.tools.clone(),
            allow_destructive: record.allow_destructive,
            workspace_hex: workspace.as_hex(),
            grant_epoch: record.grant_epoch,
            expires_at_ms: record.expires_at_ms,
            role: record.role,
        }
    }

    /// The devices this token's scope names, in order: its `device_ids` for a fleet token, its
    /// one `device_id` for a device token.
    pub fn device_scope(&self) -> Vec<String> {
        match &self.device_ids {
            Some(ids) => ids.clone(),
            None => vec![self.device_id.clone()],
        }
    }

    /// The door this token opens, as a 401 names it: `/mcp/all` or `/mcp/<short device id>`.
    pub fn door(&self) -> String {
        match self.kind {
            TokenKind::Fleet => "/mcp/all".to_owned(),
            TokenKind::Device => format!("/mcp/{}", short_device_id(&self.device_id)),
        }
    }

    /// The role this token acts under. A row from before roles carried no claim and keeps the
    /// operator level (the narrowest role that may call a service); a member claim is refused
    /// by [`authenticate_token`] before any door sees the facts.
    pub fn role_or_operator(&self) -> Role {
        self.role.unwrap_or(Role::Operator)
    }
}

/// Why a presented bearer was not accepted as a token, in the console's check order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenAuthRefusal {
    /// No record with this hash in this workspace (wrong, revoked, or another workspace's).
    Unknown,
    /// The record exists but its lifetime has passed.
    Expired,
    /// The workspace's grant epoch moved after the record was minted (revocation event).
    StaleEpoch,
    /// The record's role claim is `member`: a read-only token may not call a service.
    Member,
}

impl TokenAuthRefusal {
    /// The closed denial detail the console wrote for this refusal.
    pub fn detail(self) -> &'static str {
        match self {
            TokenAuthRefusal::Unknown => "unknown_api_token",
            TokenAuthRefusal::Expired => "expired_api_token",
            TokenAuthRefusal::StaleEpoch => "stale_epoch",
            TokenAuthRefusal::Member => "member_api_token",
        }
    }

    /// The wire status every token refusal answers with: 401.
    pub fn status(self) -> axum::http::StatusCode {
        axum::http::StatusCode::UNAUTHORIZED
    }
}

/// Why an authenticated token was refused at the door it was presented to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DoorRefusal {
    /// The token opens the other door (`/mcp/all` vs `/mcp/<device>`).
    WrongDoor {
        /// The door the token actually opens.
        door: String,
    },
    /// A device token was presented at another machine's endpoint.
    ForeignDevice {
        /// The door the token actually opens.
        door: String,
    },
}

impl DoorRefusal {
    /// The door the token actually opens.
    pub fn door(&self) -> &str {
        match self {
            DoorRefusal::WrongDoor { door } | DoorRefusal::ForeignDevice { door } => door,
        }
    }

    /// The console's closed wire code for this refusal.
    pub fn code(&self) -> &'static str {
        match self {
            DoorRefusal::WrongDoor { .. } => "api_token_wrong_endpoint",
            DoorRefusal::ForeignDevice { .. } => "api_token_device_mismatch",
        }
    }
}

/// Why a `device` argument resolved to no target (or to a refused one).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Exactly one admitted, permitted, non-revoked device.
    Resolved(DeviceRef),
    /// No machine in the fleet has this id or name (a typo or a removed machine).
    Unknown,
    /// A registered machine, but not one this token lists.
    OutOfScope,
    /// A device name two of the token's devices share.
    Ambiguous(Vec<DeviceRef>),
    /// A service offered by several of the token's devices.
    AmbiguousService(Vec<DeviceRef>),
    /// One device resolved and the workspace profile refused it.
    PolicyDenied {
        /// Whether the caller's workspace differed from the target's (always `false` for a
        /// token of this hosted workspace; kept for the door's one mapping site).
        workspace_mismatch: bool,
    },
    /// One device resolved but its identity is revoked: the caller sees the unknown collapse,
    /// its denial row names `revoked_peer`.
    Revoked,
}

impl Resolution {
    /// The target this resolution names, when it resolved one.
    pub fn device(&self) -> Option<&DeviceRef> {
        match self {
            Resolution::Resolved(device) => Some(device),
            _ => None,
        }
    }
}

/// Why a path wire id did not resolve to a registered, policy-admitted device (`/mcp/:device`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WireRefusal {
    /// No registered device in this workspace has this id (unknown or removed).
    Unknown,
    /// The device is registered but the workspace profile refuses it.
    PolicyDenied,
}

impl WireRefusal {
    /// The closed wire code: 404 `unknown_device` or 403 `workspace_policy_denied`.
    pub fn code(self) -> &'static str {
        match self {
            WireRefusal::Unknown => "unknown_device",
            WireRefusal::PolicyDenied => "workspace_policy_denied",
        }
    }
}

/// Why a grant-shaped bearer was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantBearerRefusal {
    /// Malformed bearer (not hex, or not a grant envelope JSON).
    Malformed,
    /// The signature is absent, malformed, or not the hub's root/subkey.
    InvalidGrantSignature,
    /// The grant is authentic but names a different device than this request.
    GrantDeviceMismatch,
    /// The grant is authentic but has reached its expiry.
    GrantExpired,
    /// The grant is authentic and live, but was minted before the workspace's last revocation.
    StaleEpoch,
    /// The grant names a device of another workspace (or none).
    WorkspaceDenied,
}

impl GrantBearerRefusal {
    /// The console's closed wire code for this refusal.
    pub fn code(self) -> &'static str {
        match self {
            GrantBearerRefusal::Malformed | GrantBearerRefusal::InvalidGrantSignature => {
                "invalid_grant_signature"
            }
            GrantBearerRefusal::GrantDeviceMismatch => "grant_device_mismatch",
            GrantBearerRefusal::GrantExpired => "grant_expired",
            GrantBearerRefusal::StaleEpoch => "stale_epoch",
            GrantBearerRefusal::WorkspaceDenied => "workspace_mcp_denied",
        }
    }
}

/// The signed material one token-door call forwards: the child grant and its subkey
/// certificate, and the route (absent for the hub's own device).
pub struct PreparedCall {
    /// The child grant envelope: token tools/consent, 60 s, target device.
    pub grant: GrantEnvelope,
    /// The subkey certificate that signed the child grant, carried beside it.
    pub grant_subkey: Option<SubkeyCertificate>,
    /// The signed route to the target (caller = hub node id); `None` for the hub itself.
    pub route: Option<IssuedRoute>,
    /// The target the grant and route name.
    pub target: DeviceRef,
}

/// Why no prepared call could be assembled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrepareRefusal {
    /// The target is not registered in this workspace, is revoked, no broker/candidate names a
    /// way in, or the child grant/route could not be minted (subkey chain refused closed).
    Unavailable,
    /// A signed fact could not be assembled into its wire shape.
    Malformed,
}

impl PrepareRefusal {
    /// The wire code a door answers: `unavailable` (503) or `bad_gateway` (502).
    pub fn code(self) -> &'static str {
        match self {
            PrepareRefusal::Unavailable => "unavailable",
            PrepareRefusal::Malformed => "bad_gateway",
        }
    }

    /// The wire status a door answers: 503 or 502.
    pub fn status(self) -> axum::http::StatusCode {
        match self {
            PrepareRefusal::Unavailable => axum::http::StatusCode::SERVICE_UNAVAILABLE,
            PrepareRefusal::Malformed => axum::http::StatusCode::BAD_GATEWAY,
        }
    }
}

/// Authenticate a presented token secret against the hosted workspace's hash-only store.
///
/// The checks run in the console's order: unknown/revoked → expired → stale epoch → member. A
/// token of another workspace is simply unknown here; no row of another workspace is consulted
/// and no workspace id is compared or returned.
pub fn authenticate_token(
    state: &ControlState,
    secret: &str,
    now_ms: u64,
) -> Result<TokenFacts, TokenAuthRefusal> {
    let workspace = state.workspace_id();
    let hash = crate::tokens::hash_token(secret);
    let record = {
        let tokens = state
            .role()
            .tokens
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tokens.find_by_hash_for(&hash, &workspace)
    };
    let Some(record) = record else {
        return Err(TokenAuthRefusal::Unknown);
    };
    if record
        .expires_at_ms
        .is_some_and(|expires_at| now_ms >= expires_at)
    {
        return Err(TokenAuthRefusal::Expired);
    }
    if record
        .grant_epoch
        .is_some_and(|epoch| epoch != state.role().grant_epoch())
    {
        return Err(TokenAuthRefusal::StaleEpoch);
    }
    if record.role == Some(Role::Member) {
        return Err(TokenAuthRefusal::Member);
    }
    Ok(TokenFacts::from_token(&record, &workspace))
}

/// Whether an authenticated token opens the aggregate door (`/mcp/all`): a fleet token only.
pub fn opens_aggregate(facts: &TokenFacts) -> Result<(), DoorRefusal> {
    match facts.kind {
        TokenKind::Fleet => Ok(()),
        TokenKind::Device => Err(DoorRefusal::WrongDoor { door: facts.door() }),
    }
}

/// Whether an authenticated token opens the device door for `device_id` (`/mcp/<device>`).
///
/// A fleet token is the wrong endpoint; a device token for another machine is a foreign
/// device. Neither refusal confirms whether the requested machine exists.
pub fn opens_device(facts: &TokenFacts, device_id: &str) -> Result<(), DoorRefusal> {
    match facts.kind {
        TokenKind::Fleet => Err(DoorRefusal::WrongDoor { door: facts.door() }),
        TokenKind::Device if facts.device_id != device_id => {
            Err(DoorRefusal::ForeignDevice { door: facts.door() })
        }
        TokenKind::Device => Ok(()),
    }
}

/// The devices a token's scope reaches, in the token's own list order.
///
/// Only workspace-registered rows are returned; an id the token lists that is no longer
/// registered (removed) is inert, and a fleet token's list is capped at [`MAX_SCOPED_DEVICES`].
pub fn scoped_devices(state: &ControlState, facts: &TokenFacts, _now_ms: u64) -> Vec<DeviceRef> {
    let workspace = state.workspace_id();
    let devices = state
        .role()
        .devices
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut scoped = Vec::new();
    for id in facts.device_scope() {
        if scoped.len() >= MAX_SCOPED_DEVICES {
            break;
        }
        if let Some(device) = devices.get_for(&id, &workspace) {
            scoped.push(DeviceRef::from_device(device));
        }
    }
    scoped
}

/// The first device in scope order that is online right now, from the presence seam.
///
/// With no presence source wired (the closed default state) this is `None`; a door answers 503
/// rather than falling back to an offline or "first scoped" device.
pub fn online_target(state: &ControlState, facts: &TokenFacts, now_ms: u64) -> Option<DeviceRef> {
    let workspace = state.workspace_id();
    scoped_devices(state, facts, now_ms)
        .into_iter()
        .find(|device| state.presence().is_online(&workspace, &device.wire_id))
}

/// Resolve one `device` argument (an id, a name, a bare service name, or an `mcp://` URI)
/// inside the token's scope and workspace.
///
/// Precedence is the console's aggregate resolution: an exact id in the token's scope wins; a
/// name is matched among the token's registered devices (one is resolved, several ambiguous);
/// a value naming no machine at all may name a service, whose holders in the workspace are
/// narrowed to the token's scope (one resolved, several `AmbiguousService`, none unknown); an
/// `mcp://` URI addresses only the service namespace. A value that names a fleet device
/// outside the token's scope is `OutOfScope`; a service whose holders are all outside the
/// scope resolves as `Unknown` (no oracle). A resolved device is then checked against the
/// signed revocation snapshot (`Revoked`) and the workspace profile (`PolicyDenied`).
pub fn resolve(
    state: &ControlState,
    facts: &TokenFacts,
    requested: &str,
    _now_ms: u64,
) -> Resolution {
    let workspace_snapshot = state.workspace();
    let workspace = workspace_snapshot.id;
    let fleet: Vec<DeviceRef> = {
        let devices = state
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        devices
            .list_for(&workspace)
            .into_iter()
            .map(|device| DeviceRef::from_device(&device))
            .collect()
    };
    let allowed = facts.device_scope();
    // The token's registered devices, in the token's own order.
    let in_scope: Vec<DeviceRef> = allowed
        .iter()
        .filter_map(|id| fleet.iter().find(|device| &device.wire_id == id).cloned())
        .collect();

    let uri = match ServiceUri::parse(requested) {
        Ok(uri) => Some(uri),
        Err(ServiceUriError::NotAUri) => None,
        Err(_) => return Resolution::Unknown,
    };
    let offering: Vec<DeviceRef> = match &uri {
        Some(uri) => holders_in_scope(state, &workspace, uri.authority(), &in_scope),
        None => match ServiceName::parse(requested) {
            Ok(name) => holders_in_scope(state, &workspace, &name, &in_scope),
            Err(_) => Vec::new(),
        },
    };

    let resolution = match &uri {
        Some(_) => resolve_service_offering(&offering),
        None => resolve_aggregate_device(&allowed, &in_scope, &fleet, requested, &offering),
    };
    finish_resolution(state, &workspace_snapshot, resolution)
}

/// Apply the revocation snapshot and the workspace profile to one resolution.
fn finish_resolution(
    state: &ControlState,
    workspace: &crate::workspace::Workspace,
    resolution: Resolution,
) -> Resolution {
    match resolution {
        Resolution::Resolved(device) => {
            if state.role().revocations.is_revoked(&device.wire_id) {
                return Resolution::Revoked;
            }
            // The workspace profile is the second authorization rule after the token's own
            // allow-list: `open` admits a same-workspace member, `strict` needs an explicit
            // workspace grant, and the token list narrows both.
            if !workspace.permits_device(&device.wire_id) {
                return Resolution::PolicyDenied {
                    workspace_mismatch: false,
                };
            }
            Resolution::Resolved(device)
        }
        other => other,
    }
}

/// The workspace directory's holders of `name`, narrowed to the token's registered devices.
fn holders_in_scope(
    state: &ControlState,
    workspace: &WorkspaceId,
    name: &ServiceName,
    in_scope: &[DeviceRef],
) -> Vec<DeviceRef> {
    let directory = state.directory();
    let holders = directory.holders(workspace, name);
    in_scope
        .iter()
        .filter(|device| holders.iter().any(|id| *id == device.wire_id))
        .cloned()
        .collect()
}

/// Resolve a `device` value when it names an id, a name or a service: the console's legacy
/// aggregate precedence, unchanged.
fn resolve_aggregate_device(
    allowed: &[String],
    in_scope: &[DeviceRef],
    fleet: &[DeviceRef],
    requested: &str,
    offering: &[DeviceRef],
) -> Resolution {
    if let Some(device) = in_scope
        .iter()
        .find(|device| device.wire_id == requested && allowed.iter().any(|id| id == requested))
    {
        return Resolution::Resolved(device.clone());
    }
    let matches: Vec<&DeviceRef> = in_scope
        .iter()
        .filter(|device| device.name.as_deref() == Some(requested))
        .collect();
    match matches.as_slice() {
        [only] => Resolution::Resolved((*only).clone()),
        [] => {
            let exists = fleet.iter().any(|device| {
                device.wire_id == requested || device.name.as_deref() == Some(requested)
            });
            if exists {
                Resolution::OutOfScope
            } else {
                resolve_service_offering(offering)
            }
        }
        several => Resolution::Ambiguous(several.iter().map(|d| (*d).clone()).collect()),
    }
}

/// A service's holders within this token's scope: none unknown, one resolved, several
/// `AmbiguousService` with the bounded candidate list.
fn resolve_service_offering(offering: &[DeviceRef]) -> Resolution {
    match offering {
        [] => Resolution::Unknown,
        [only] => Resolution::Resolved(only.clone()),
        several => Resolution::AmbiguousService(several.to_vec()),
    }
}

/// Resolve one path wire id for the device door: a registered device of this workspace whose
/// workspace policy admits it. Unknown/removed and foreign ids are the same `Unknown`; a
/// registered but policy-refused device is `PolicyDenied`.
pub fn resolve_wire_device(
    state: &ControlState,
    wire_id: &str,
    _now_ms: u64,
) -> Result<DeviceRef, WireRefusal> {
    let workspace = state.workspace();
    let device = {
        let devices = state
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        devices.get_for(wire_id, &workspace.id).cloned()
    };
    let Some(device) = device else {
        return Err(WireRefusal::Unknown);
    };
    if !workspace.permits_device(&device.id) {
        return Err(WireRefusal::PolicyDenied);
    }
    Ok(DeviceRef::from_device(&device))
}

/// Verify a grant-shaped bearer (`Authorization: Bearer <hex of the GrantEnvelope JSON>`) for
/// one device request.
///
/// A presented grant is a bearer for one device: the envelope's device must belong to this
/// workspace (else `workspace_mcp_denied`), and the signature is checked against the root
/// anchor first (a legacy root-signed grant stays acceptable) and then against the configured
/// epoch subkey through its certificate at the grant's own epoch. Only the authority that
/// verified is returned beside the envelope for the forwarder to carry; the root seed is never
/// held or used. A malformed bearer is `Malformed`.
pub fn verify_grant_bearer(
    state: &ControlState,
    bearer: &str,
    device_id: &str,
    now_ms: u64,
) -> Result<(GrantEnvelope, Option<SubkeyCertificate>), GrantBearerRefusal> {
    let bytes = crate::hex::decode_bytes(bearer).ok_or(GrantBearerRefusal::Malformed)?;
    let envelope: GrantEnvelope =
        serde_json::from_slice(&bytes).map_err(|_| GrantBearerRefusal::Malformed)?;
    let workspace = state.workspace_id();
    {
        let devices = state
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if devices
            .get_for(&envelope.grant.device_id, &workspace)
            .is_none()
        {
            return Err(GrantBearerRefusal::WorkspaceDenied);
        }
    }
    let (_, certificate) = state
        .role()
        .verify_grant(&envelope, device_id, now_ms)
        .map_err(|error| match error {
            crate::grants::VerifyError::BadSignature => GrantBearerRefusal::InvalidGrantSignature,
            crate::grants::VerifyError::DeviceMismatch => GrantBearerRefusal::GrantDeviceMismatch,
            crate::grants::VerifyError::Expired => GrantBearerRefusal::GrantExpired,
            crate::grants::VerifyError::StaleEpoch => GrantBearerRefusal::StaleEpoch,
        })?;
    Ok((envelope, certificate))
}

/// Prepare one token-door call to `target`: a 60 s child grant (the token's tools and
/// destructive consent, target peer) and, for any target other than the hub itself, a signed
/// route (caller = hub node id, target peer, `mcp://<peer>`, one-shot, candidates from the
/// configured broker through the [`RouteBroker`](super::state::RouteBroker) seam, TTL from
/// `ControlConfig.route_ttl_ms`).
///
/// Every fact is verified control state: the target must be a registered device of the hosted
/// workspace with the peer id the registry row names, and its identity must not be revoked. The
/// child grant and route are minted by the subkey-only wrappers; a broken/stale subkey chain
/// refuses closed and never falls back to a root signature. The route is `None` for the hub's
/// own device (the entry serves it locally).
pub async fn prepare(
    state: &ControlState,
    facts: &TokenFacts,
    target: &DeviceRef,
    now_ms: u64,
) -> Result<PreparedCall, PrepareRefusal> {
    let workspace = state.workspace_id();
    {
        let devices = state
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(registered) = devices.get_for(&target.wire_id, &workspace) else {
            return Err(PrepareRefusal::Unavailable);
        };
        if registered.public_key != target.peer_id {
            return Err(PrepareRefusal::Unavailable);
        }
    }
    if state.role().revocations.is_revoked(&target.peer_id) {
        return Err(PrepareRefusal::Unavailable);
    }
    let grant_ttl_s = (state.role().config.token_grant_ttl_ms / 1_000).max(CHILD_GRANT_TTL_S);
    if grant_ttl_s != CHILD_GRANT_TTL_S {
        // The token door's child grant is a 60 s credential by design; a deployment value that
        // asks for another lifetime does not silently change the call's authority window.
        return Err(PrepareRefusal::Unavailable);
    }
    let signed = state
        .role()
        .mint_grant(
            &target.peer_id,
            facts.tools.clone(),
            CHILD_GRANT_TTL_S,
            facts.allow_destructive,
            now_ms,
        )
        .map_err(|_| PrepareRefusal::Unavailable)?;
    let grant = GrantEnvelope {
        grant: signed.grant,
        signature: crate::hex::encode(&signed.signature.to_bytes()),
    };
    let route = if target.peer_id == state.hub_node_id() {
        None
    } else {
        Some(
            crate::serve::handlers::peer::issue_route_for_target(state, target, now_ms)
                .await
                .map_err(|_| PrepareRefusal::Unavailable)?,
        )
    };
    Ok(PreparedCall {
        grant,
        grant_subkey: signed.subkey,
        route,
        target: target.clone(),
    })
}

/// Record a token's last use, best effort: the in-memory fact always moves, the file at the
/// store's own throttle, and a failed write never fails the call.
pub fn record_used(state: &ControlState, token_id: &str, now_ms: u64) {
    let workspace = state.workspace_id();
    let mut tokens = state
        .role()
        .tokens
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _ = tokens.mark_used_by_id_for(token_id, now_ms, &workspace);
}

/// Record one authenticated token/resolution denial in the control audit (`kind: "denied"`),
/// never in a denial store (there is none at the hub). Best effort: the audit sink drops its
/// own failures. The status follows the detail: token credential refusals are 401, `unknown_device`
/// is 404, every authorization/policy refusal is 403. The trace, when given, joins the row.
pub async fn record_denied(
    state: &ControlState,
    trace: &str,
    token_id: Option<&str>,
    detail: &str,
) {
    let status = denied_status(detail);
    let trace = (!trace.is_empty()).then_some(trace);
    state
        .audit()
        .append(&Entry {
            ts_ms: state.now_ms(),
            kind: "denied",
            device_id: None,
            status,
            detail: Some(detail),
            tool: None,
            token_id,
            caller: token_id.map(|_| Caller::Client),
            trace,
            txn: None,
            machine_seq: None,
            actor: None,
        })
        .await;
}

/// The closed status map for a denial detail a token door reports.
fn denied_status(detail: &str) -> u16 {
    match detail {
        "unknown_api_token" | "expired_api_token" | "member_api_token" | "stale_epoch" => 401,
        "unknown_device" => 404,
        _ => 403,
    }
}

/// One resolution's audit detail, as a token door reports it.
pub fn resolution_detail(resolution: &Resolution) -> &'static str {
    match resolution {
        Resolution::Resolved(_) => "resolved",
        Resolution::Unknown => "unknown_device",
        Resolution::OutOfScope => "device_not_permitted",
        Resolution::Ambiguous(_) => "ambiguous_device",
        Resolution::AmbiguousService(_) => "ambiguous_service",
        Resolution::PolicyDenied { .. } => "workspace_policy_denied",
        Resolution::Revoked => "revoked_peer",
    }
}

/// The status one resolution answers with on the wire (`/mcp/all` table): 200 resolved, 404
/// unknown/out-of-scope/revoked, 403 policy/ambiguous.
pub fn resolution_status(resolution: &Resolution) -> axum::http::StatusCode {
    match resolution {
        Resolution::Resolved(_) => axum::http::StatusCode::OK,
        Resolution::Unknown | Resolution::OutOfScope | Resolution::Revoked => {
            axum::http::StatusCode::NOT_FOUND
        }
        Resolution::Ambiguous(_)
        | Resolution::AmbiguousService(_)
        | Resolution::PolicyDenied { .. } => axum::http::StatusCode::FORBIDDEN,
    }
}
