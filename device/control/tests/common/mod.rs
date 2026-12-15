//! Shared fixture for the control serve/token/preauth integration suites: one opened control
//! role in a temp directory, the in-memory audit recorder, a controllable clock, and fake
//! presence/mesh/broker/day seams so handlers are tested against verified facts instead of a
//! network.

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::Router;
use ed25519_dalek::{SigningKey, VerifyingKey};
use serde_json::{json, Value};
use summrise_control::audit::Audit;
use summrise_control::config::{ControlConfig, SubkeyConfig};
use summrise_control::role::{
    ControlFact, ControlFactKind, ControlFactSink, ControlRole, OpenMode,
};
use summrise_control::serve::{
    BrokerHealth, Clock, ControlState, DayView, DeviceMeshView, FleetDay, MeshReadiness, Presence,
    PresenceFacts, RouteBroker, RouteBrokerError, VerifiedPrincipal,
};
use summrise_control::tokens::{Draft, TokenMeta, TokenScope};
use summrise_control::workspace::{Principal, PrincipalId, Role, Workspace, WorkspaceId};
pub use summrise_control::{hex, tokens};
use summrise_protocol::principal::Role as ClaimRole;
use tower::ServiceExt as _;

pub const NOW: u64 = 1_700_000_000_000;
pub const ROOT_SEED: [u8; 32] = [0x31; 32];
pub const SUBKEY_SEED: [u8; 32] = [0x32; 32];
pub const HUB_SEED: [u8; 32] = [0x33; 32];
pub const DEVICE_A_SEED: [u8; 32] = [0x34; 32];
pub const DEVICE_B_SEED: [u8; 32] = [0x35; 32];
pub const DEVICE_C_SEED: [u8; 32] = [0x36; 32];

/// A temp directory removed on drop.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "summrise-control-test-{}-{}-{}",
            std::process::id(),
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        TempDir { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A controllable clock.
pub struct TestClock {
    now: AtomicU64,
}

impl TestClock {
    pub fn new(now: u64) -> Self {
        TestClock {
            now: AtomicU64::new(now),
        }
    }

    pub fn set(&self, now: u64) {
        self.now.store(now, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
}

/// Presence facts per device id; a missing row is "not online, nothing known".
#[derive(Default)]
pub struct TestPresence {
    facts: Mutex<HashMap<String, PresenceFacts>>,
}

impl TestPresence {
    pub fn set(&self, device_id: &str, facts: PresenceFacts) {
        self.facts
            .lock()
            .unwrap()
            .insert(device_id.to_owned(), facts);
    }

    pub fn online(&self, device_id: &str) {
        self.set(
            device_id,
            PresenceFacts {
                online: true,
                ..Default::default()
            },
        );
    }
}

impl Presence for TestPresence {
    fn facts(&self, _workspace: &WorkspaceId, device_id: &str) -> PresenceFacts {
        self.facts
            .lock()
            .unwrap()
            .get(device_id)
            .cloned()
            .unwrap_or_default()
    }
}

/// Mesh readiness the test sets explicitly.
#[derive(Default)]
pub struct TestMesh {
    health: Mutex<Option<Vec<BrokerHealth>>>,
    device: Mutex<Option<DeviceMeshView>>,
}

impl TestMesh {
    pub fn set_health(&self, health: Option<Vec<BrokerHealth>>) {
        *self.health.lock().unwrap() = health;
    }

    pub fn set_device(&self, view: Option<DeviceMeshView>) {
        *self.device.lock().unwrap() = view;
    }
}

#[axum::async_trait]
impl MeshReadiness for TestMesh {
    async fn broker_health(&self, _urls: &[String]) -> Option<Vec<BrokerHealth>> {
        self.health.lock().unwrap().clone()
    }

    async fn device_readiness(
        &self,
        _workspace: &WorkspaceId,
        _device_id: &str,
        _now_ms: u64,
    ) -> Option<DeviceMeshView> {
        self.device.lock().unwrap().clone()
    }
}

/// Route-broker candidates the test sets explicitly, recording every lookup.
pub struct TestBroker {
    answer: Mutex<Result<Vec<summrise_mesh::Candidate>, RouteBrokerError>>,
    calls: Mutex<Vec<(String, String)>>,
}

impl Default for TestBroker {
    fn default() -> Self {
        TestBroker {
            answer: Mutex::new(Ok(Vec::new())),
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl TestBroker {
    pub fn answer(&self, candidates: Vec<summrise_mesh::Candidate>) {
        *self.answer.lock().unwrap() = Ok(candidates);
    }

    pub fn fail(&self, error: RouteBrokerError) {
        *self.answer.lock().unwrap() = Err(error);
    }

    pub fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().clone()
    }
}

#[axum::async_trait]
impl RouteBroker for TestBroker {
    async fn candidates(
        &self,
        broker: &str,
        _trust: &summrise_mesh::BrokerTrust,
        target: &str,
        _now_ms: u64,
    ) -> Result<Vec<summrise_mesh::Candidate>, RouteBrokerError> {
        self.calls
            .lock()
            .unwrap()
            .push((broker.to_owned(), target.to_owned()));
        self.answer.lock().unwrap().clone()
    }
}

/// Fleet day counts the test sets explicitly.
#[derive(Default)]
pub struct TestDay {
    days: Mutex<HashMap<String, DayView>>,
}

impl TestDay {
    pub fn set(&self, device_id: &str, day: DayView) {
        self.days.lock().unwrap().insert(device_id.to_owned(), day);
    }
}

impl FleetDay for TestDay {
    fn day(&self, _workspace: &WorkspaceId, device_id: &str) -> Option<DayView> {
        self.days.lock().unwrap().get(device_id).cloned()
    }
}

/// Control facts published through the role's sink, in order.
#[derive(Default)]
pub struct TestFacts {
    facts: Mutex<Vec<ControlFact>>,
}

impl TestFacts {
    pub fn facts(&self) -> Vec<ControlFact> {
        self.facts.lock().unwrap().clone()
    }

    pub fn kinds(&self) -> Vec<ControlFactKind> {
        self.facts.lock().unwrap().iter().map(|f| f.kind).collect()
    }
}

impl ControlFactSink for TestFacts {
    fn publish(&self, fact: ControlFact) {
        self.facts.lock().unwrap().push(fact);
    }
}

/// One open control role plus every seam and test handle.
pub struct Fixture {
    pub dir: TempDir,
    pub cfg: ControlConfig,
    pub workspace: Workspace,
    pub workspace_id: WorkspaceId,
    pub role: Arc<ControlRole>,
    pub state: ControlState,
    pub audit: Arc<Audit>,
    pub clock: Arc<TestClock>,
    pub presence: Arc<TestPresence>,
    pub mesh: Arc<TestMesh>,
    pub broker: Arc<TestBroker>,
    pub day: Arc<TestDay>,
    pub facts: Arc<TestFacts>,
    pub root: SigningKey,
    pub subkey: SigningKey,
    pub hub_id: String,
    pub device_a: String,
    pub device_b: String,
    pub device_c: String,
    pub member_id: String,
}

impl Fixture {
    /// Open a fresh hub control role bound to the test hub key, at epoch 1, with the default
    /// fallback mesh broker configured (so routes can be issued).
    pub async fn new(tag: &str, mesh_broker: Option<&str>) -> Fixture {
        let dir = TempDir::new(tag);
        let files = dir.path.join("cfg");
        std::fs::create_dir_all(&files).unwrap();
        let key_file = files.join("subkey.seed");
        write_private(&key_file, &format!("{}\n", hex::encode(&SUBKEY_SEED)));
        let certificate_file = files.join("subkey.json");
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let subkey = SigningKey::from_bytes(&SUBKEY_SEED);
        let cert = summrise_protocol::sign_subkey(&root, 1, &subkey.verifying_key(), NOW - 1_000);
        write_private(
            &certificate_file,
            &serde_json::to_string(&cert.to_value()).unwrap(),
        );
        let mut cfg = ControlConfig::for_store(
            dir.path.join("data"),
            SubkeyConfig {
                key_file,
                certificate_file,
                min_epoch: 1,
            },
        );
        cfg.mesh_broker = mesh_broker.map(str::to_owned);
        let workspace_root = cfg.data_dir.join("workspace.server");
        // `for_store` puts workspace.json under control_dir; data_dir is the hub's data root.
        let _ = workspace_root;
        let hub_seed = SigningKey::from_bytes(&HUB_SEED);
        let hub_id = hex::encode(&hub_seed.verifying_key().to_bytes());
        let role = ControlRole::open(
            &cfg.control_dir,
            &cfg,
            &hub_id,
            &root.verifying_key(),
            OpenMode::Open,
            NOW,
        )
        .expect("the fresh control role opens");
        let role = Arc::new(role);
        let workspace = role.workspace();
        let workspace_id = workspace.id;
        let audit = Arc::new(Audit::new(&cfg.control_dir, 1 << 20));
        let clock = Arc::new(TestClock::new(NOW));
        let presence = Arc::new(TestPresence::default());
        let mesh = Arc::new(TestMesh::default());
        let broker = Arc::new(TestBroker::default());
        let day = Arc::new(TestDay::default());
        let facts = Arc::new(TestFacts::default());
        role.set_fact_sink(facts.clone());
        let state = ControlState::new(Arc::clone(&role))
            .with_audit(audit.clone())
            .with_clock(clock.clone())
            .with_presence(presence.clone())
            .with_mesh_readiness(mesh.clone())
            .with_route_broker(broker.clone())
            .with_fleet_day(day.clone())
            .with_fact_sink(facts.clone());
        let device_a = public_hex(&SigningKey::from_bytes(&DEVICE_A_SEED));
        let device_b = public_hex(&SigningKey::from_bytes(&DEVICE_B_SEED));
        let device_c = public_hex(&SigningKey::from_bytes(&DEVICE_C_SEED));
        let member_id = hex::encode(&[0x77u8; 16]);
        Fixture {
            dir,
            cfg,
            workspace,
            workspace_id,
            role,
            state,
            audit,
            clock,
            presence,
            mesh,
            broker,
            day,
            facts,
            root,
            subkey,
            hub_id,
            device_a,
            device_b,
            device_c,
            member_id,
        }
    }

    pub fn root_vk(&self) -> VerifyingKey {
        self.root.verifying_key()
    }

    /// Install (on disk only) a root-signed subkey certificate for `epoch`, so the next
    /// `reload_subkey` picks up the N+1 leaf while the in-memory subkey stays the old one.
    pub fn install_epoch_certificate(&self, epoch: u64) {
        let cert =
            summrise_protocol::sign_subkey(&self.root, epoch, &self.subkey.verifying_key(), NOW);
        write_private(
            &self.cfg.subkey.certificate_file,
            &serde_json::to_string(&cert.to_value()).unwrap(),
        );
    }

    pub fn control_dir(&self) -> PathBuf {
        self.cfg.control_dir.clone()
    }

    /// Seed one additional registered device directly (channel token arbitrary).
    pub fn seed_device(&self, device_id: &str, name: Option<&str>) {
        let token = [0x11u8; 32];
        self.role
            .devices
            .lock()
            .unwrap()
            .register(device_id, device_id, name.map(str::to_owned), &token, NOW)
            .expect("device registers");
    }

    /// Create one token for the fixture workspace and return its metadata + plaintext.
    pub fn create_token(
        &self,
        name: &str,
        scope: TokenScope,
        tools: &[&str],
        grant_epoch: Option<u64>,
        role: Option<Role>,
        expires_in_s: Option<u64>,
    ) -> (TokenMeta, String) {
        self.role
            .tokens
            .lock()
            .unwrap()
            .create_for(
                Draft {
                    name: name.to_owned(),
                    scope,
                    tools: tools.iter().map(|t| (*t).to_owned()).collect(),
                    advertised_tools: Default::default(),
                    allow_destructive: false,
                    expires_in_s,
                    grant_epoch,
                    role,
                },
                |_| true,
                NOW,
                &self.workspace_id,
            )
            .expect("token creates")
    }

    /// Mint one enrollment code in the fixture workspace.
    pub fn enrollment_code(&self) -> String {
        let (code, _) = self
            .role
            .codes
            .lock()
            .unwrap()
            .issue_for(NOW, &self.workspace_id)
            .expect("code issues");
        code
    }

    /// A verified principal extension for the fixture workspace at `role` and the current epoch.
    pub fn verified(&self, role: ClaimRole) -> VerifiedPrincipal {
        self.verified_as(role, self.workspace_id.as_hex(), self.role.grant_epoch())
    }

    pub fn verified_as(&self, role: ClaimRole, workspace: String, epoch: u64) -> VerifiedPrincipal {
        let (principal_id, principal) = match role {
            ClaimRole::Admin => (PrincipalId::OWNER.as_hex(), PrincipalId::OWNER),
            _ => (
                self.member_id.clone(),
                PrincipalId::from_hex(&self.member_id).unwrap(),
            ),
        };
        let _ = principal;
        VerifiedPrincipal {
            workspace,
            principal_id,
            role,
            epoch,
            expires_at_ms: NOW + 30 * 24 * 3600 * 1000,
        }
    }

    pub fn admin(&self) -> VerifiedPrincipal {
        self.verified(ClaimRole::Admin)
    }

    pub fn operator(&self) -> VerifiedPrincipal {
        self.verified(ClaimRole::Operator)
    }

    pub fn member(&self) -> VerifiedPrincipal {
        self.verified(ClaimRole::Member)
    }

    /// The audit rows, newest first.
    pub async fn rows(&self) -> Vec<Value> {
        self.audit.newest(200).await
    }

    pub fn events(&self) -> Vec<&'static str> {
        self.audit.events()
    }
}

fn public_hex(key: &SigningKey) -> String {
    hex::encode(&key.verifying_key().to_bytes())
}

fn write_private(path: &std::path::Path, text: &str) {
    std::fs::write(path, text).expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }
}

/// One HTTP call's answer: status, parsed JSON body (Null when empty) and headers.
pub struct Answer {
    pub status: StatusCode,
    pub body: Value,
    pub headers: HeaderMap,
}

/// Drive one request through a router with an optional verified-principal extension, exactly as
/// the entry's gate would insert it.
pub async fn send(
    router: &Router,
    method: Method,
    path: &str,
    body: Option<Value>,
    principal: Option<VerifiedPrincipal>,
    extra_headers: &[(&str, &str)],
) -> Answer {
    let mut builder = Request::builder().method(method).uri(path);
    let mut has_content_type = false;
    for (name, value) in extra_headers {
        if name.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        builder = builder.header(*name, *value);
    }
    let body = match body {
        Some(value) => {
            if !has_content_type {
                builder = builder.header("content-type", "application/json");
            }
            Body::from(serde_json::to_vec(&value).unwrap())
        }
        None => Body::empty(),
    };
    let mut request = builder.body(body).unwrap();
    if let Some(principal) = principal {
        request.extensions_mut().insert(principal);
    }
    let response = router
        .clone()
        .oneshot(request)
        .await
        .expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({ "raw": String::from_utf8_lossy(&bytes) }))
    };
    Answer {
        status,
        body,
        headers,
    }
}

/// A convenient GET with an admin extension.
pub async fn admin_get(fixture: &Fixture, path: &str) -> Answer {
    let router = summrise_control::serve::router(fixture.state.clone());
    send(&router, Method::GET, path, None, Some(fixture.admin()), &[]).await
}

/// A convenient POST with an admin extension.
pub async fn admin_post(fixture: &Fixture, path: &str, body: Value) -> Answer {
    let router = summrise_control::serve::router(fixture.state.clone());
    send(
        &router,
        Method::POST,
        path,
        Some(body),
        Some(fixture.admin()),
        &[],
    )
    .await
}

/// Sign a `register` proof with a device key.
pub fn sign_register(key: &SigningKey, id: &str, code: &str, ts_ms: u64) -> String {
    use ed25519_dalek::Signer;
    let message = format!("register\n{id}\n{code}\n{ts_ms}");
    hex::encode(&key.sign(message.as_bytes()).to_bytes())
}

/// A token helper: create one device token for `device_id` and return `(meta, plaintext)`.
pub fn device_token(
    fixture: &Fixture,
    device_id: &str,
    tools: &[&str],
    grant_epoch: Option<u64>,
) -> (TokenMeta, String) {
    fixture.create_token(
        "device-token",
        TokenScope::Device(device_id.to_owned()),
        tools,
        grant_epoch,
        Some(Role::Admin),
        None,
    )
}

/// The canonical `srm_` plaintext handling the token module expects.
pub fn bearer(secret: &str) -> String {
    secret.to_owned()
}

/// The hash a token store keeps, for assertions.
pub fn token_hash(secret: &str) -> String {
    tokens::hash_token(secret)
}

/// The default `Principal` of the admin owner for the fixture workspace.
pub fn admin_principal(fixture: &Fixture) -> Principal {
    Principal::admin(fixture.workspace_id)
}

/// One mesh candidate for the route-broker seam.
pub fn candidate(kind: summrise_mesh::CandidateKind, addr: &str) -> summrise_mesh::Candidate {
    summrise_mesh::Candidate::new(kind, addr, NOW)
}

/// Parse service names for the directory seam.
pub fn service_names(list: &[&str]) -> Vec<summrise_protocol::ServiceName> {
    list.iter()
        .map(|name| summrise_protocol::ServiceName::parse(name).expect("test service name"))
        .collect()
}
