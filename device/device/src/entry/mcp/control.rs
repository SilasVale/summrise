//! S4's seam to the hub's control role.
//!
//! Every decision the three MCP doors make about a token, a grant, a device or a route goes through
//! [`McpControl`]. The trait lives here so the handlers never name `summrise_control` directly: the
//! production adapter (C3) maps it to the C3 role, and tests use a small in-memory fake.
//!
//! Two identities are kept apart everywhere in S4: the **wire id** is what output, refusals and
//! audit rows call the device; the **peer id** is the 64-lower-hex mesh identity that a route,
//! frame, ingress target and admission name. A [`DeviceRef`] carries both.

use summrise_protocol::{
    AssertionEnvelope, GrantEnvelope, Role, RouteGrantEnvelope, ServiceName, SubkeyCertificate,
};

/// One device as S4's control facts describe it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeviceRef {
    /// The id the wire and the audit row use (`[0-9a-f]{64}`).
    pub wire_id: String,
    /// The operator-visible name, when the workspace registered one.
    pub name: Option<String>,
    /// The 64-lower-hex mesh identity a route, frame and ingress target name.
    pub peer_id: String,
}

impl DeviceRef {
    /// One device as instructions and refusal text write it: `id (name)` when named, else the id.
    pub(crate) fn label(&self) -> String {
        match self.name.as_deref() {
            Some(name) if !name.is_empty() => format!("{} ({name})", self.wire_id),
            _ => self.wire_id.clone(),
        }
    }
}

/// What the control role knows about a live token after a hash-only lookup.
///
/// The plaintext secret is never in this struct: only the record id, the scope and the authority.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TokenFacts {
    /// The token record's id (never the secret).
    pub id: String,
    /// Whether the record opens the aggregate door (`/mcp/all`): a fleet token. A device token
    /// opens `/mcp/<device_id>` only.
    pub fleet: bool,
    /// A fleet token's explicit device allow-list; absent on a device token. The control role's
    /// fleet tokens carry the list they were minted with (which may be empty only if the scope
    /// itself was); the door decision is [`TokenFacts::fleet`], never this shape.
    pub device_ids: Option<Vec<String>>,
    /// The one device a device token names; empty for a fleet token.
    pub device_id: String,
    /// The tools the token grants.
    pub tools: Vec<String>,
    /// Whether destructive tools are allowed.
    pub allow_destructive: bool,
    /// The workspace hex the token belongs to.
    pub workspace_hex: String,
    /// The workspace's grant epoch the token was minted under.
    pub grant_epoch: u64,
    /// Expiry instant when the token expires; `None` for no expiry.
    pub expires_at_ms: Option<u64>,
    /// The token's role.
    pub role: Role,
}

/// A prepared child grant plus its route for one forward attempt.
#[derive(Clone, Debug)]
pub(crate) struct Prepared {
    /// The child grant envelope forwarded to the target.
    pub grant: GrantEnvelope,
    /// The epoch-subkey certificate that signed the child grant, when one did.
    pub grant_subkey: Option<SubkeyCertificate>,
    /// The one-shot route, or `None` when the target is this entry node itself.
    pub route: Option<IssuedRoute>,
    /// The resolved target.
    pub target: DeviceRef,
}

/// A route issued by the control role, in the shape the device crate reads.
#[derive(Clone, Debug)]
pub(crate) struct IssuedRoute {
    /// The signed `RouteGrant v1` envelope.
    pub envelope: RouteGrantEnvelope,
    /// The epoch-subkey certificate the route signature chains to, when a subkey signed.
    pub subkey: Option<SubkeyCertificate>,
}

/// What `resolve` decided about a requested device argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Resolution {
    /// The argument named exactly one device in the token's scope.
    Resolved(DeviceRef),
    /// No such machine exists in the workspace.
    Unknown,
    /// The machine exists but this token's scope does not name it.
    OutOfScope,
    /// A bare name matched more than one machine in the token's scope.
    Ambiguous(Vec<DeviceRef>),
    /// A service name or URI is offered by more than one machine in scope.
    AmbiguousService(Vec<DeviceRef>),
    /// The workspace profile does not admit the resolved device.
    PolicyDenied {
        /// Whether the failure was a workspace mismatch rather than the profile's device list.
        workspace_mismatch: bool,
    },
    /// The resolved device's identity is revoked.
    Revoked,
}

/// Why a bearer token was not accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TokenRefusal {
    /// No live token has this secret's hash (never minted, or revoked).
    Unknown,
    /// The token is past its expiry.
    Expired,
    /// The workspace's grants were rotated after the token was minted.
    StaleEpoch,
    /// A read-only member token cannot call tools.
    Member,
}

impl TokenRefusal {
    /// The control audit detail the refusal records.
    pub(crate) fn detail(self) -> &'static str {
        match self {
            TokenRefusal::Unknown => "unknown_api_token",
            TokenRefusal::Expired => "expired_api_token",
            TokenRefusal::StaleEpoch => "stale_epoch",
            TokenRefusal::Member => "member_api_token",
        }
    }
}

/// Why a grant bearer was not accepted on `/mcp/:device`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrantRefusalCode {
    /// The grant's signature did not verify against the workspace key (root or chained subkey).
    InvalidSignature,
    /// The grant names a different device than the path asked for.
    DeviceMismatch,
    /// The grant is expired.
    Expired,
    /// The grant's epoch is stale.
    StaleEpoch,
    /// The grant names a device outside the hub's workspace.
    WorkspaceDenied,
}

impl GrantRefusalCode {
    /// The closed `{"error":"…"}` code the 403 carries.
    pub(crate) fn code(self) -> &'static str {
        match self {
            GrantRefusalCode::InvalidSignature => "invalid_grant_signature",
            GrantRefusalCode::DeviceMismatch => "grant_device_mismatch",
            GrantRefusalCode::Expired => "grant_expired",
            GrantRefusalCode::StaleEpoch => "stale_epoch",
            GrantRefusalCode::WorkspaceDenied => "workspace_mcp_denied",
        }
    }
}

/// Why resolving a wire id for `/mcp/:device` or `/mcp` did not name a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WireRefusal {
    /// No such live machine in the hub's workspace.
    Unknown,
    /// The machine exists but the workspace profile denies it.
    PolicyDenied,
}

/// Why preparing a child grant and route failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrepareRefusal {
    /// No candidate / route / broker material exists: the closed `503 unavailable`.
    Unavailable,
    /// Signed facts that were produced did not verify: the closed `502 bad_gateway`.
    BadFacts,
}

/// The authority a verified page-door credential carries into the bridge's child assertion.
///
/// Every field comes from the control-signed assertion the page proved; the bridge copies it
/// exactly and narrows only the `audience` to the one target device (and the lifetime to at most
/// the parent's expiry). No field is promoted here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PageAuthority {
    /// The 32-hex principal id the assertion names.
    pub principal: String,
    /// The role the assertion names.
    pub role: Role,
    /// The signed capability narrowing, preserved as-is.
    pub services: Option<Vec<ServiceName>>,
    /// The signed destructive consent, preserved as-is.
    pub allow_destructive: bool,
    /// The workspace pin the assertion verified under.
    pub workspace: String,
    /// The parent assertion's expiry: the child may not outlive it.
    pub expires_at_ms: u64,
}

/// A child assertion minted by the control role for the O18 page bridge.
#[derive(Clone, Debug)]
pub(crate) struct MintedAssertion {
    /// The signed assertion envelope.
    pub envelope: AssertionEnvelope,
    /// The epoch-subkey certificate that signed it, when a subkey signed.
    pub subkey: Option<SubkeyCertificate>,
}

/// Why the control role did not mint the bridge's child assertion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BridgeMintRefusal {
    /// The verified page authority could not be represented as a narrower child (policy,
    /// scope, lifetime or claims): closed as an authority refusal, never widened.
    Denied,
    /// The control role has no usable signing chain right now: closed as unavailable.
    Unavailable,
}

/// The control role S4 asks; the production adapter is in the hub wiring, tests use a fake.
#[axum::async_trait]
pub(crate) trait McpControl: Send + Sync {
    /// Hash the presented secret and look up the live token record.
    fn authenticate_token(&self, secret: &str, now_ms: u64) -> Result<TokenFacts, TokenRefusal>;
    /// Whether this token opens a device endpoint (`/mcp/:device`).
    fn opens_device(&self, facts: &TokenFacts) -> bool;
    /// Whether this token opens the aggregate endpoint (`/mcp/all`).
    fn opens_aggregate(&self, facts: &TokenFacts) -> bool;
    /// The registered devices in this token's scope, in stable order.
    fn scoped_devices(&self, facts: &TokenFacts, now_ms: u64) -> Vec<DeviceRef>;
    /// The first device in scope whose presence reports online, if any.
    fn online_target(&self, facts: &TokenFacts, now_ms: u64) -> Option<DeviceRef>;
    /// Resolve an aggregate `tools/call` device argument.
    fn resolve(&self, facts: &TokenFacts, requested: &str, now_ms: u64) -> Resolution;
    /// Resolve a wire device id for a device door.
    fn resolve_wire_device(&self, wire_id: &str, now_ms: u64) -> Result<DeviceRef, WireRefusal>;
    /// Verify a grant bearer for `device_id` and return the envelope and signing-key certificate.
    fn verify_grant_bearer(
        &self,
        bearer: &str,
        device_id: &str,
        now_ms: u64,
    ) -> Result<(GrantEnvelope, Option<SubkeyCertificate>), GrantRefusalCode>;
    /// Mint the child grant and one-shot route for a token's target; `route = None` for self.
    async fn prepare(
        &self,
        facts: &TokenFacts,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<Prepared, PrepareRefusal>;
    /// Issue a route only (presented grant / principal paths; no second grant).
    async fn issue_route_for_browser(
        &self,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<IssuedRoute, PrepareRefusal>;
    /// Mint one short-lived child assertion for the O18 page bridge, preserving the verified
    /// page authority and narrowing its audience to `target_peer`.
    fn mint_page_bridge(
        &self,
        authority: &PageAuthority,
        target_peer: &str,
        holder_hex: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<MintedAssertion, BridgeMintRefusal>;
    /// Record that a token was used; best-effort and never a response dependency.
    fn record_used(&self, token_id: &str, now_ms: u64);
    /// Record a control-decided denial; best-effort.
    async fn record_denied(&self, trace: &str, token_id: Option<&str>, detail: &str);
}
