//! The control state the hub entry mounts: the opened [`ControlRole`] plus the seams the
//! console used to hold internally — audit, clock, presence, mesh readiness, route candidates
//! and daily counts — and the verified principal the entry's assertion gate inserts.
//!
//! **No second auth truth.** [`ControlCaller`] reads [`VerifiedPrincipal`] from the request
//! extensions the hub entry's gate inserted (cookie assertion verified once against the pinned
//! root, accepted epoch subkey chain, workspace match, time window). The control role holds no
//! session, cookie, Access or proxy authority: a handler never re-reads a header for authority.
//! A missing extension is `401 unauthorized`; a principal for another workspace (or a malformed
//! one) is a closed `403 workspace_denied`; a principal whose signed epoch is behind the
//! workspace's current epoch is a closed `403 stale_epoch` (the same revocation rule that makes
//! an old token stale). No check names the other workspace or the presented credential.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::StatusCode;
use serde_json::Value;
use summrise_protocol::principal::Role as ClaimRole;

use crate::audit::{ControlAudit, Entry, NoAudit};
use crate::directory::ServiceDirectory;
use crate::role::{ControlFactSink, ControlRole};
use crate::workspace::{owns, Principal, PrincipalId, Role, WorkspaceId};

use super::error::ApiError;
use super::health::{health_facts, HealthFacts};
use super::wire::{short_device_id, unknown_device};

/// The current Unix time in milliseconds.
pub fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// The one clock seam: every handler reads "now" here so tests reach expiry without waiting.
pub trait Clock: Send + Sync {
    /// Current Unix milliseconds.
    fn now_ms(&self) -> u64;
}

/// The wall clock.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        system_now_ms()
    }
}

/// One device's attempt note, as the live channel last reported it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetryFacts {
    pub attempts: u8,
    pub reason: String,
}

/// The live presence facts one device may have. Everything defaults to "no source": the
/// presence source (S3b/S4/hub-role) fills what it knows, and a default state never invents an
/// online row, a version or an outage.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PresenceFacts {
    /// Whether a live channel/frame is inside the presence window.
    pub online: bool,
    /// Service names the device's live channel registered, sorted.
    pub services: Vec<String>,
    /// The version the device announced, when it announced one.
    pub version: Option<String>,
    /// The machine facts the device last sent: the operator's host view.
    pub host: Option<Value>,
    /// The device's own update story, as the last frame carried it.
    pub update: Option<Value>,
    /// When the last frame arrived, when the source saw one.
    pub last_frame_ms: Option<u64>,
    /// When the current silence started, when the source knows it.
    pub last_left_ms: Option<u64>,
    /// How the attempt before the last one ended, when the device said so.
    pub last_attempt: Option<RetryFacts>,
    /// The tool names the device advertises in its live `tools/list`, when the source knows
    /// them. Plugin-tool token minting needs this device fact; with no source the list is empty
    /// and a plugin-tool scope is refused as unverifiable (the device is treated as not
    /// connected).
    pub advertised_tools: Vec<String>,
}

/// Where live presence comes from (S3b/S4/hub-role). The default answers "not online, nothing
/// known", never a fabricated row.
pub trait Presence: Send + Sync {
    /// The facts for one device of `workspace`.
    fn facts(&self, workspace: &WorkspaceId, device_id: &str) -> PresenceFacts;

    /// Whether the device is online now.
    fn is_online(&self, workspace: &WorkspaceId, device_id: &str) -> bool {
        self.facts(workspace, device_id).online
    }
}

/// The default presence: nothing is online and nothing is known.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoPresence;

impl Presence for NoPresence {
    fn facts(&self, _workspace: &WorkspaceId, _device_id: &str) -> PresenceFacts {
        PresenceFacts::default()
    }
}

/// The hub entry's self presence: the hub's own registered device row is online for exactly
/// the workspace and hub node id it was built for. It fabricates nothing else — no services,
/// version, host or advertised tools — and answers the closed default for every other device.
///
/// Remote presence (rendezvous freshness + mesh session path state) is not wired here: other
/// devices stay offline until it is. The online bit is also not `features.presence_view`, which
/// is the C4-6 applied-epoch/delivery-ledger pair and stays 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelfPresence {
    workspace: WorkspaceId,
    device_id: String,
}

impl SelfPresence {
    /// Self presence for `workspace`'s `device_id` (the hub's own node id).
    pub fn new(workspace: WorkspaceId, device_id: impl Into<String>) -> Self {
        Self {
            workspace,
            device_id: device_id.into(),
        }
    }
}

impl Presence for SelfPresence {
    fn facts(&self, workspace: &WorkspaceId, device_id: &str) -> PresenceFacts {
        if *workspace == self.workspace && device_id == self.device_id {
            PresenceFacts {
                online: true,
                ..PresenceFacts::default()
            }
        } else {
            PresenceFacts::default()
        }
    }
}

/// One machine's day counts, as the hub audit day reader reports them.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct DayView {
    pub client_calls: u64,
    pub failed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub bounded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_limit: Option<usize>,
}

/// Where the fleet's `today` counts come from (S4b's hub audit day reader). The default has no
/// source and the `today` member stays omitted.
pub trait FleetDay: Send + Sync {
    /// Today's counts for one device, or `None` when the source has no line naming it.
    fn day(&self, _workspace: &WorkspaceId, _device_id: &str) -> Option<DayView> {
        None
    }
}

/// The default day source: no counts, so the fleet omits `today`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoFleetDay;

impl FleetDay for NoFleetDay {}

/// One broker endpoint's live health, as the mesh-readiness source reports it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct BrokerHealth {
    pub url: String,
    pub reachable: bool,
}

/// What the mesh-readiness source says about one device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceMeshView {
    /// At least one configured broker knows the device with `candidates` live candidates.
    Reachable {
        candidates: usize,
        brokers: Vec<BrokerHealth>,
    },
    /// The source answered: no broker knows the device.
    Offline { brokers: Vec<BrokerHealth> },
}

/// Where `/mesh` and `/fleet/:id/mesh` readiness come from (S4/hub-role/S3's mesh-session
/// state). The default has no source: `/mesh` reports each configured endpoint unreachable and
/// `/fleet/:id/mesh` answers the typed offline state — never a fake reachable.
#[axum::async_trait]
pub trait MeshReadiness: Send + Sync {
    /// Per-endpoint health in configured order, or `None` when no source is wired.
    async fn broker_health(&self, _urls: &[String]) -> Option<Vec<BrokerHealth>> {
        None
    }

    /// One device's registration across the configured brokers, or `None` when no source is
    /// wired (typed offline) or the source does not know the device.
    async fn device_readiness(
        &self,
        _workspace: &WorkspaceId,
        _device_id: &str,
        _now_ms: u64,
    ) -> Option<DeviceMeshView> {
        None
    }
}

/// The default mesh readiness: no source (each endpoint offline, never reachable).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoMeshReadiness;

impl MeshReadiness for NoMeshReadiness {}

/// Why a candidate lookup through [`RouteBroker`] produced no candidates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteBrokerError {
    /// The broker did not answer in its bound.
    Timeout,
    /// The broker was unreachable or answered with a refusal.
    Unreachable(String),
}

/// Where a browser target route's candidates come from. Production is
/// [`MeshRouteBroker`] over `summrise_mesh::lookup_candidates`; tests inject a fake.
#[axum::async_trait]
pub trait RouteBroker: Send + Sync {
    /// The candidates the broker holds for `target`, in the target's order. The target peer
    /// id (64 lowercase hex) is the lookup key; `broker` is the configured origin and `trust`
    /// the pins/plaintext policy it is queried under.
    async fn candidates(
        &self,
        broker: &str,
        trust: &summrise_mesh::BrokerTrust,
        target: &str,
        now_ms: u64,
    ) -> Result<Vec<summrise_mesh::Candidate>, RouteBrokerError>;
}

/// The default route broker: no candidates. A route is never invented and no broker is dialed.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoRouteBroker;

#[axum::async_trait]
impl RouteBroker for NoRouteBroker {
    async fn candidates(
        &self,
        _broker: &str,
        _trust: &summrise_mesh::BrokerTrust,
        _target: &str,
        _now_ms: u64,
    ) -> Result<Vec<summrise_mesh::Candidate>, RouteBrokerError> {
        Err(RouteBrokerError::Unreachable(
            "no route broker is wired".to_owned(),
        ))
    }
}

/// The production route broker: the mesh rendezvous lookup the console's peer door used.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeshRouteBroker;

#[axum::async_trait]
impl RouteBroker for MeshRouteBroker {
    async fn candidates(
        &self,
        broker: &str,
        trust: &summrise_mesh::BrokerTrust,
        target: &str,
        now_ms: u64,
    ) -> Result<Vec<summrise_mesh::Candidate>, RouteBrokerError> {
        match summrise_mesh::lookup_candidates(
            broker,
            target,
            now_ms,
            ROUTE_LOOKUP_TIMEOUT,
            trust,
        )
        .await
        {
            Ok(candidates) => Ok(candidates),
            Err(summrise_mesh::RendezvousError::Timeout) => Err(RouteBrokerError::Timeout),
            Err(error) => Err(RouteBrokerError::Unreachable(error.to_string())),
        }
    }
}

/// The broker lookup timeout. The 2.2.0 canary topology measured 2.3–3.2 s per lookup across
/// Tailscale, so the earlier 3 s cap made healthy cold lookups flap into `unavailable`.
const ROUTE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

/// How long a fresh broker answer is served for route issuance without asking the broker again.
/// The canary measured one route lookup and one mesh-connect lookup per remote call; a short
/// fresh window removes the duplicate while keeping a target restart exposure to seconds.
pub const ROUTE_CANDIDATE_FRESH_MS: u64 = 15_000;

/// How long the last good answer may still serve when the broker fails or times out. This keeps
/// calls alive across a brief broker stall without hiding a dead peer indefinitely.
pub const ROUTE_CANDIDATE_STALE_MS: u64 = 120_000;

/// One cached broker answer.
struct CachedRouteCandidates {
    fetched_at_ms: u64,
    candidates: Vec<summrise_mesh::Candidate>,
}

/// A [`RouteBroker`] that remembers each target's last good answer.
///
/// A fresh answer is served without a broker round trip; once the fresh window passes, a broker
/// failure falls back to the last answer until the stale window expires. The cache is keyed by
/// `(broker origin, target peer id)` so a broker change or a second target never shares an entry.
/// Empty answers are not cached: route issuance refuses them, and a peer that registers moments
/// after an empty lookup must be seen immediately.
pub struct CachedRouteBroker {
    inner: Arc<dyn RouteBroker>,
    cache: Mutex<HashMap<(String, String), CachedRouteCandidates>>,
}

impl CachedRouteBroker {
    /// Wrap `inner` in a candidate cache.
    pub fn new(inner: Arc<dyn RouteBroker>) -> Self {
        Self {
            inner,
            cache: Mutex::new(HashMap::new()),
        }
    }
}

impl std::fmt::Debug for CachedRouteBroker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedRouteBroker")
            .field("cached_targets", &self.cache.lock().map_or(0, |cache| cache.len()))
            .finish_non_exhaustive()
    }
}

#[axum::async_trait]
impl RouteBroker for CachedRouteBroker {
    async fn candidates(
        &self,
        broker: &str,
        trust: &summrise_mesh::BrokerTrust,
        target: &str,
        now_ms: u64,
    ) -> Result<Vec<summrise_mesh::Candidate>, RouteBrokerError> {
        let key = (broker.to_owned(), target.to_owned());
        if let Some(cached) = self.cache.lock().unwrap().get(&key) {
            let age = now_ms.saturating_sub(cached.fetched_at_ms);
            if age < ROUTE_CANDIDATE_FRESH_MS {
                return Ok(cached.candidates.clone());
            }
        }
        match self
            .inner
            .candidates(broker, trust, target, now_ms)
            .await
        {
            Ok(candidates) => {
                if !candidates.is_empty() {
                    self.cache.lock().unwrap().insert(
                        key,
                        CachedRouteCandidates {
                            fetched_at_ms: now_ms,
                            candidates: candidates.clone(),
                        },
                    );
                }
                Ok(candidates)
            }
            Err(error) => {
                let stale = self
                    .cache
                    .lock()
                    .unwrap()
                    .get(&key)
                    .filter(|cached| {
                        now_ms.saturating_sub(cached.fetched_at_ms) < ROUTE_CANDIDATE_STALE_MS
                    })
                    .map(|cached| cached.candidates.clone());
                match stale {
                    Some(candidates) => Ok(candidates),
                    None => Err(error),
                }
            }
        }
    }
}

/// The verified browser principal the hub entry's assertion gate inserted into the request
/// extensions. Fields match the entry's own `Verified` (`entry/auth.rs`) exactly; the entry
/// converts one to the other at the mount.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VerifiedPrincipal {
    /// The 32-lowercase-hex workspace the signed assertion names.
    pub workspace: String,
    /// The principal's 32-lowercase-hex id (the owner is 32 zeros).
    pub principal_id: String,
    /// The role the signed assertion claims.
    pub role: ClaimRole,
    /// The workspace grant epoch the assertion names.
    pub epoch: u64,
    /// When the verified assertion stops being valid, Unix milliseconds.
    pub expires_at_ms: u64,
}

/// Map the signed claim's role onto the workspace store's role ladder.
pub fn store_role(role: ClaimRole) -> Role {
    match role {
        ClaimRole::Member => Role::Member,
        ClaimRole::Operator => Role::Operator,
        ClaimRole::Admin => Role::Admin,
    }
}

/// Map the workspace store's role ladder onto the signed claim's role.
pub fn claim_role(role: Role) -> ClaimRole {
    match role {
        Role::Member => ClaimRole::Member,
        Role::Operator => ClaimRole::Operator,
        Role::Admin => ClaimRole::Admin,
    }
}

/// The verified caller of one control request, extracted from the entry's extension.
///
/// The extractor is the only gate in front of every control handler: it resolves the extension
/// the hub entry inserted, checks it belongs to this hosted workspace and that its signed epoch
/// is not behind the workspace's current epoch, and hands the handler the verified principal.
/// Missing extension: `401 unauthorized`. Foreign or malformed principal: closed
/// `403 workspace_denied`. Stale epoch: closed `403 stale_epoch`. No credential, header or
/// body is consulted for authority and no second assertion verification happens here.
#[derive(Clone, Debug)]
pub struct ControlCaller {
    verified: VerifiedPrincipal,
    principal: Principal,
}

impl ControlCaller {
    /// Build a caller from an already-verified principal for `workspace`, applying the same
    /// workspace/epoch rules as the extractor.
    pub fn from_verified(
        verified: VerifiedPrincipal,
        workspace_id: WorkspaceId,
        current_epoch: u64,
    ) -> Result<Self, ApiError> {
        if verified.workspace != workspace_id.as_hex() {
            return Err(ApiError::forbidden("workspace_denied"));
        }
        let Some(principal_id) = PrincipalId::from_hex(&verified.principal_id) else {
            return Err(ApiError::forbidden("workspace_denied"));
        };
        if verified.epoch < current_epoch {
            return Err(ApiError::forbidden("stale_epoch"));
        }
        Ok(ControlCaller {
            principal: Principal {
                workspace: workspace_id,
                role: store_role(verified.role),
                principal: principal_id,
            },
            verified,
        })
    }

    /// The verified principal: the workspace, role and member the handlers act as.
    pub fn principal(&self) -> Principal {
        self.principal
    }

    /// The verified extension as inserted by the hub entry.
    pub fn verified(&self) -> &VerifiedPrincipal {
        &self.verified
    }

    /// The workspace the caller acts in.
    pub fn workspace(&self) -> WorkspaceId {
        self.principal.workspace
    }

    /// The role the caller acts with.
    pub fn role(&self) -> Role {
        self.principal.role
    }

    /// The verified principal id.
    pub fn principal_id(&self) -> PrincipalId {
        self.principal.principal
    }

    /// The audit actor: the verified role label (`session` for an admin, `operator`, `member`),
    /// never a request-supplied name.
    pub fn audit_actor(&self) -> &'static str {
        self.principal.label()
    }

    /// The admin guard shared by the workspace, token and member writes: an admin of this
    /// workspace may administer; a member or operator is refused with `workspace_policy_denied`
    /// and one audited `denied` row.
    pub async fn require_admin(&self, state: &ControlState) -> Result<(), ApiError> {
        if self.principal.role.may_administer() {
            return Ok(());
        }
        Err(state
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await)
    }

    /// The service-call guard: an operator or admin may ask for a grant; a member is refused
    /// with `operator_required` and one audited `denied` row.
    pub async fn require_operator(&self, state: &ControlState) -> Result<(), ApiError> {
        if self.principal.role.may_call_services() {
            return Ok(());
        }
        Err(state
            .deny(None, ApiError::forbidden("operator_required"))
            .await)
    }
}

#[axum::async_trait]
impl FromRequestParts<ControlState> for ControlCaller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ControlState,
    ) -> Result<Self, Self::Rejection> {
        let verified = parts
            .extensions
            .get::<VerifiedPrincipal>()
            .cloned()
            .ok_or_else(ApiError::unauthorized)?;
        let workspace = state.workspace();
        ControlCaller::from_verified(verified, workspace.id, workspace.grant_epoch)
    }
}

/// One control request's state: the opened role plus every seam the console used to read from
/// the process. Built by the hub entry (`ControlState::new(role)` then `with_*`), or by tests.
#[derive(Clone)]
pub struct ControlState {
    role: Arc<ControlRole>,
    audit: Arc<dyn ControlAudit>,
    clock: Arc<dyn Clock>,
    presence: Arc<dyn Presence>,
    mesh: Arc<dyn MeshReadiness>,
    broker: Arc<dyn RouteBroker>,
    fleet_day: Arc<dyn FleetDay>,
    directory: Arc<Mutex<ServiceDirectory>>,
    fact_sink: Option<Arc<dyn ControlFactSink>>,
}

impl ControlState {
    /// The state over one opened control role, with every seam at its closed default: a no-op
    /// audit, the wall clock, no presence, no mesh source, no broker, no day counts, an empty
    /// directory and no fact sink.
    pub fn new<R: Into<Arc<ControlRole>>>(role: R) -> Self {
        ControlState {
            role: role.into(),
            audit: Arc::new(NoAudit),
            clock: Arc::new(SystemClock),
            presence: Arc::new(NoPresence),
            mesh: Arc::new(NoMeshReadiness),
            broker: Arc::new(NoRouteBroker),
            fleet_day: Arc::new(NoFleetDay),
            directory: Arc::new(Mutex::new(ServiceDirectory::new())),
            fact_sink: None,
        }
    }

    /// Replace the audit sink.
    pub fn with_audit(mut self, audit: Arc<dyn ControlAudit>) -> Self {
        self.audit = audit;
        self
    }

    /// Replace the clock.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Replace the presence source.
    pub fn with_presence(mut self, presence: Arc<dyn Presence>) -> Self {
        self.presence = presence;
        self
    }

    /// Replace the mesh-readiness source.
    pub fn with_mesh_readiness(mut self, mesh: Arc<dyn MeshReadiness>) -> Self {
        self.mesh = mesh;
        self
    }

    /// Replace the route broker.
    pub fn with_route_broker(mut self, broker: Arc<dyn RouteBroker>) -> Self {
        self.broker = broker;
        self
    }

    /// Replace the fleet day source.
    pub fn with_fleet_day(mut self, fleet_day: Arc<dyn FleetDay>) -> Self {
        self.fleet_day = fleet_day;
        self
    }

    /// Replace the service directory (the in-memory registrations S3b/S4/hub-role feed).
    pub fn with_directory(mut self, directory: Arc<Mutex<ServiceDirectory>>) -> Self {
        self.directory = directory;
        self
    }

    /// Wire the control-fact sink (mesh/Step7/M5 delivery). The sink is also installed on the
    /// role so every bump/revocation publishes through it.
    pub fn with_fact_sink(mut self, sink: Arc<dyn ControlFactSink>) -> Self {
        self.role.set_fact_sink(Arc::clone(&sink));
        self.fact_sink = Some(sink);
        self
    }

    /// The opened control role.
    pub fn role(&self) -> &ControlRole {
        &self.role
    }

    /// A shared handle to the role.
    pub fn role_arc(&self) -> Arc<ControlRole> {
        Arc::clone(&self.role)
    }

    /// The audit sink.
    pub fn audit(&self) -> &dyn ControlAudit {
        self.audit.as_ref()
    }

    /// The clock.
    pub fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    /// The current time, from the clock seam.
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// The presence source.
    pub fn presence(&self) -> &dyn Presence {
        self.presence.as_ref()
    }

    /// The mesh-readiness source.
    pub fn mesh_readiness(&self) -> &dyn MeshReadiness {
        self.mesh.as_ref()
    }

    /// The route broker.
    pub fn route_broker(&self) -> &dyn RouteBroker {
        self.broker.as_ref()
    }

    /// The fleet day source.
    pub fn fleet_day(&self) -> &dyn FleetDay {
        self.fleet_day.as_ref()
    }

    /// The in-memory service directory, locked for one read or registration.
    pub fn directory(&self) -> std::sync::MutexGuard<'_, ServiceDirectory> {
        self.directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The control-fact sink, when one is wired.
    pub fn fact_sink(&self) -> Option<&Arc<dyn ControlFactSink>> {
        self.fact_sink.as_ref()
    }

    /// The hosted workspace snapshot.
    pub fn workspace(&self) -> crate::workspace::Workspace {
        self.role.workspace()
    }

    /// The hosted workspace id.
    pub fn workspace_id(&self) -> WorkspaceId {
        self.role.workspace_id()
    }

    /// The hub's own node id (canonical 64 lowercase hex).
    pub fn hub_node_id(&self) -> &str {
        self.role.hub_node_id()
    }

    /// The control role's health facts (devices count, online count, feature stamps).
    pub fn health_facts(&self) -> HealthFacts {
        health_facts(self)
    }

    /// Register one device's live service names in the in-memory directory (fed by S3b/S4/
    /// hub-role when presence/directory facts arrive).
    pub fn register_services(
        &self,
        device_id: &str,
        names: &[summrise_protocol::ServiceName],
    ) -> Result<(), crate::directory::DirectoryError> {
        let workspace = self.workspace_id();
        self.directory().register(&workspace, device_id, names)
    }

    /// Forget one device's directory row (channel closed / device removed).
    pub fn clear_services(&self, device_id: &str) -> bool {
        let workspace = self.workspace_id();
        self.directory().remove(&workspace, device_id)
    }

    /// Resolve a caller-named device against the principal's workspace. An id this workspace
    /// does not hold is answered exactly like one that exists nowhere: the registry is keyed by
    /// (owner, id), so another workspace's row is simply absent, and telling the two apart would
    /// make every device-naming door an existence oracle.
    pub fn device_for(
        &self,
        principal: &Principal,
        device_id: &str,
        code: &'static str,
    ) -> Result<crate::devices::Device, ApiError> {
        let workspace = self.workspace_id();
        let found = self
            .role
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_for(device_id, &workspace)
            .cloned();
        if let Some(device) = found {
            if principal.workspace == workspace && owns(principal, &device.owner) {
                return Ok(device);
            }
            return Err(ApiError::forbidden(code));
        }
        Err(unknown_device(device_id))
    }

    /// The ownership/device gate many routes share: resolve the device or return the closed
    /// refusal (unknown device 404, another workspace's row the route's denied code).
    pub fn require_device(
        &self,
        principal: &Principal,
        device_id: &str,
        code: &'static str,
    ) -> Result<crate::devices::Device, ApiError> {
        self.device_for(principal, device_id, code)
    }

    /// Append one audit row to the control audit sink.
    pub async fn append_entry(&self, entry: &Entry<'_>) {
        self.audit.append(entry).await;
    }

    /// Write one audit line for an action that succeeded, with the console's row shape.
    pub(crate) async fn record(
        &self,
        kind: &'static str,
        device_id: Option<&str>,
        status: StatusCode,
        detail: Option<&'static str>,
    ) {
        self.audit
            .append(&Entry {
                ts_ms: self.now_ms(),
                kind,
                device_id,
                status: status.as_u16(),
                detail,
                tool: None,
                token_id: None,
                caller: None,
                trace: None,
                txn: None,
                machine_seq: None,
                actor: None,
            })
            .await;
    }

    /// Audit an **authenticated** refusal as `denied` and hand the error back: the same row
    /// the console wrote for a handler denial (`kind: "denied"`, the error's status and code as
    /// the detail, no request data).
    pub(crate) async fn deny(&self, device_id: Option<&str>, error: ApiError) -> ApiError {
        self.audit
            .append(&Entry {
                ts_ms: self.now_ms(),
                kind: "denied",
                device_id,
                status: error.status.as_u16(),
                detail: Some(error.code),
                tool: None,
                token_id: None,
                caller: None,
                trace: None,
                txn: None,
                machine_seq: None,
                actor: None,
            })
            .await;
        error
    }

    /// The short device id a refusal sentence may name.
    pub fn short_device_id(device_id: &str) -> String {
        short_device_id(device_id)
    }
}

/// The type the token module names for `&ControlState`; re-exported so consumers can name the
/// state without reaching into `serve::state`.
pub type ControlStateRef<'a> = &'a ControlState;

/// A boxed future alias the seam traits use where an async trait object is needed.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[cfg(test)]
mod tests {
    use super::*;

    const HUB_ID: &str = "abababababababababababababababababababababababababababababababab";
    const OTHER_ID: &str = "cdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcdcd";

    #[test]
    fn self_presence_reports_only_the_hub_own_row_online_and_fabricates_nothing() {
        let workspace = WorkspaceId::from_seed(0x11);
        let foreign_workspace = WorkspaceId::from_seed(0x22);
        let presence = SelfPresence::new(workspace, HUB_ID);

        let own = presence.facts(&workspace, HUB_ID);
        assert_eq!(
            own,
            PresenceFacts {
                online: true,
                ..PresenceFacts::default()
            },
            "only the online bit is set: no services, version, host, tools or frame time"
        );
        assert!(presence.is_online(&workspace, HUB_ID));
        assert!(own.services.is_empty());
        assert!(own.version.is_none());
        assert!(own.host.is_none());
        assert!(own.advertised_tools.is_empty());

        // Another device in the hub's workspace, and the same id under another workspace, both
        // get the closed answer (the foreign id is never an existence oracle).
        for (workspace, device) in [
            (workspace, OTHER_ID),
            (foreign_workspace, HUB_ID),
            (foreign_workspace, OTHER_ID),
        ] {
            assert_eq!(
                presence.facts(&workspace, device),
                PresenceFacts::default(),
                "{device} in {workspace}"
            );
            assert!(!presence.is_online(&workspace, device));
        }
    }

    #[test]
    fn closed_presence_sources_stay_offline() {
        let workspace = WorkspaceId::from_seed(0x11);
        let absent = NoPresence;
        assert_eq!(absent.facts(&workspace, HUB_ID), PresenceFacts::default());
        assert!(!absent.is_online(&workspace, HUB_ID));
    }

    /// A route broker whose answer and call count the test controls.
    struct CountingRouteBroker {
        answer: Mutex<Result<Vec<summrise_mesh::Candidate>, RouteBrokerError>>,
        calls: Mutex<usize>,
    }

    impl Default for CountingRouteBroker {
        fn default() -> Self {
            Self {
                answer: Mutex::new(Ok(Vec::new())),
                calls: Mutex::new(0),
            }
        }
    }

    impl CountingRouteBroker {
        fn answer(&self, candidates: Vec<summrise_mesh::Candidate>) {
            *self.answer.lock().unwrap() = Ok(candidates);
        }

        fn fail(&self, error: RouteBrokerError) {
            *self.answer.lock().unwrap() = Err(error);
        }

        fn calls(&self) -> usize {
            *self.calls.lock().unwrap()
        }
    }

    #[axum::async_trait]
    impl RouteBroker for CountingRouteBroker {
        async fn candidates(
            &self,
            _broker: &str,
            _trust: &summrise_mesh::BrokerTrust,
            _target: &str,
            _now_ms: u64,
        ) -> Result<Vec<summrise_mesh::Candidate>, RouteBrokerError> {
            *self.calls.lock().unwrap() += 1;
            self.answer.lock().unwrap().clone()
        }
    }

    fn route_candidate(addr: &str) -> summrise_mesh::Candidate {
        summrise_mesh::Candidate::new(summrise_mesh::CandidateKind::Udp, addr, 1_000)
    }

    async fn route_candidates(
        broker: &CachedRouteBroker,
        target: &str,
        now_ms: u64,
    ) -> Result<Vec<summrise_mesh::Candidate>, RouteBrokerError> {
        broker
            .candidates(
                "http://127.0.0.1:8080",
                &summrise_mesh::BrokerTrust::default(),
                target,
                now_ms,
            )
            .await
    }

    #[tokio::test]
    async fn cached_route_broker_serves_a_fresh_answer_without_asking_again() {
        let inner = Arc::new(CountingRouteBroker::default());
        inner.answer(vec![route_candidate("192.0.2.10:41000")]);
        let broker = CachedRouteBroker::new(inner.clone());

        let first = route_candidates(&broker, "target-a", 10_000).await.unwrap();
        let second = route_candidates(&broker, "target-a", 10_000 + ROUTE_CANDIDATE_FRESH_MS - 1)
            .await
            .unwrap();
        assert_eq!(first, second);
        assert_eq!(inner.calls(), 1, "a fresh answer is served from the cache");

        // At the fresh boundary the broker is asked again.
        route_candidates(&broker, "target-a", 10_000 + ROUTE_CANDIDATE_FRESH_MS)
            .await
            .unwrap();
        assert_eq!(inner.calls(), 2, "the fresh window is bounded");
    }

    #[tokio::test]
    async fn cached_route_broker_falls_back_to_a_stale_answer_when_the_broker_fails() {
        let inner = Arc::new(CountingRouteBroker::default());
        inner.answer(vec![route_candidate("192.0.2.10:41000")]);
        let broker = CachedRouteBroker::new(inner.clone());
        let first = route_candidates(&broker, "target-a", 10_000).await.unwrap();

        inner.fail(RouteBrokerError::Timeout);
        let stale = route_candidates(&broker, "target-a", 10_000 + ROUTE_CANDIDATE_FRESH_MS + 1)
            .await
            .expect("a stale answer covers a failing broker");
        assert_eq!(stale, first);
        assert_eq!(inner.calls(), 2);

        // The stale window is bounded too: once it is past, the failure is reported.
        let error = route_candidates(&broker, "target-a", 10_000 + ROUTE_CANDIDATE_STALE_MS + 1)
            .await
            .expect_err("an expired stale answer is not used");
        assert!(matches!(error, RouteBrokerError::Timeout));
        assert_eq!(inner.calls(), 3);
    }

    #[tokio::test]
    async fn cached_route_broker_keeps_targets_apart_and_does_not_cache_an_empty_answer() {
        let inner = Arc::new(CountingRouteBroker::default());
        inner.answer(vec![route_candidate("192.0.2.10:41000")]);
        let broker = CachedRouteBroker::new(inner.clone());

        route_candidates(&broker, "target-a", 10_000).await.unwrap();
        route_candidates(&broker, "target-b", 10_000).await.unwrap();
        route_candidates(&broker, "target-a", 11_000).await.unwrap();
        route_candidates(&broker, "target-b", 11_000).await.unwrap();
        assert_eq!(inner.calls(), 2, "one lookup per target inside the fresh window");

        // An empty answer is not remembered: a peer that registers moments later is seen at once.
        inner.answer(Vec::new());
        assert!(route_candidates(&broker, "target-c", 12_000)
            .await
            .unwrap()
            .is_empty());
        inner.answer(vec![route_candidate("192.0.2.10:42000")]);
        let late = route_candidates(&broker, "target-c", 12_500).await.unwrap();
        assert_eq!(late, vec![route_candidate("192.0.2.10:42000")]);
        assert_eq!(inner.calls(), 4, "the empty answer was not cached");
    }
}
