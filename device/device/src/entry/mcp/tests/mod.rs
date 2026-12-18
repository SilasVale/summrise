//! Shared fakes and harness for the MCP handler tests (C3–C5).

//!
//! Real wire shapes, fake authorities: [`FakeControl`] signs real grants/routes with a test root
//! key so `check_route` and the target admission checks run unchanged; [`FakeDialer`] records the
//! frame attempt and returns a canned `{id, result|error}`; [`FakeSelf`] records a self execution.
//! Every handler test drives the handler through a real `Request<Body>` and reads the response.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderValue, Request};
use axum::response::Response;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};

use summrise_core::grant::{canonical_message, Grant};
use summrise_protocol::{
    GrantEnvelope, RouteGrantEnvelope, RouteGrantV1, ServiceName, ServiceRef, SubkeyCertificate,
    UriScheme,
};

use super::audit::tests::RecordedAudit;
use super::control::{
    BridgeMintRefusal, DeviceRef, GrantRefusalCode, IssuedRoute, McpControl, MintedAssertion,
    PageAuthority, PrepareRefusal, Prepared, Resolution, TokenFacts, TokenRefusal, WireRefusal,
};
use super::forward::{DialFailure, Dialed, ForwardError, GrantDialer};
use super::self_device::SelfExecutor;
use super::state::McpState;
use crate::entry::subkey::SubkeyTrust;
use crate::test_support::TempDir;

pub(crate) mod aggregate;
pub(crate) mod proxy;
pub(crate) mod standard;

/// The test root key seed (the S1/remote tests' seed).
pub(crate) const ROOT_SEED: [u8; 32] = [0x44; 32];

/// A device with distinct wire and peer ids: the wire id is what the operator sees, the peer id
/// is what the mesh authenticates. Tests assert both never swap.
pub(crate) fn device(wire_tag: &str, peer_tag: &str, name: Option<&str>) -> DeviceRef {
    DeviceRef {
        wire_id: wire_tag.repeat(32),
        name: name.map(str::to_owned),
        peer_id: peer_tag.repeat(32),
    }
}

/// A fleet token (opens `/mcp/all`); `devices` is the token's fleet scope.
pub(crate) fn fleet_facts(id: &str, devices: Vec<DeviceRef>, tools: &[&str]) -> TokenFacts {
    TokenFacts {
        id: id.to_owned(),
        fleet: true,
        device_ids: if devices.is_empty() {
            None
        } else {
            Some(
                devices
                    .iter()
                    .map(|device| device.wire_id.clone())
                    .collect(),
            )
        },
        device_id: String::new(),
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        allow_destructive: false,
        workspace_hex: "07".repeat(16),
        grant_epoch: 1,
        expires_at_ms: None,
        role: summrise_protocol::Role::Operator,
    }
}

/// A device token: `device_id = wire_id` and no fleet scope.
pub(crate) fn device_facts(id: &str, device: &DeviceRef, tools: &[&str]) -> TokenFacts {
    TokenFacts {
        id: id.to_owned(),
        fleet: false,
        device_ids: None,
        device_id: device.wire_id.clone(),
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        allow_destructive: false,
        workspace_hex: "07".repeat(16),
        grant_epoch: 1,
        expires_at_ms: None,
        role: summrise_protocol::Role::Operator,
    }
}

/// What one dial saw.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DialRecord {
    pub target: String,
    pub caller: String,
    pub mcp: Value,
    pub trace: String,
    pub certificate: bool,
    /// The answer wait the forward path handed the dial for this call.
    pub timeout: Duration,
    pub grant: Option<GrantEnvelope>,
    pub principal: Option<summrise_protocol::PrincipalCredential>,
}

/// A recording dialer: returns a canned `{id, result|error}` envelope or a transport failure.
#[derive(Default)]
pub(crate) struct FakeDialer {
    pub calls: Mutex<Vec<DialRecord>>,
    /// The inner JSON-RPC body a success envelope carries; `None` means the default success body.
    pub reply: Mutex<Option<Result<Value, ()>>>,
    /// A raw payload override (already the `{id, result|error}` envelope), for malformed-answer tests.
    pub raw_payload: Mutex<Option<Value>>,
    /// A typed dial failure (the answer wait expiring is `Timeout`, not `Unreachable`).
    pub failure: Mutex<Option<DialFailure>>,
    /// How long the simulated target takes to answer; the dial is cut at `answer_timeout` like the
    /// production `tokio::time::timeout` around `recv_frame`. Tests run on a paused clock, so a
    /// 43 s answer costs no real time.
    pub delay: Mutex<Option<Duration>>,
}

impl FakeDialer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn set_reply(&self, reply: Result<Value, ()>) {
        *self.reply.lock().unwrap() = Some(reply);
    }

    pub(crate) fn set_raw_payload(&self, payload: Value) {
        *self.raw_payload.lock().unwrap() = Some(payload);
    }

    /// Make every dial fail with a typed failure (timeout vs unreachable).
    pub(crate) fn set_failure(&self, failure: DialFailure) {
        *self.failure.lock().unwrap() = Some(failure);
    }

    /// Simulate a target that takes `delay` to answer; the dial times out if it exceeds the wait.
    pub(crate) fn set_delay(&self, delay: Duration) {
        *self.delay.lock().unwrap() = Some(delay);
    }

    pub(crate) fn calls(&self) -> Vec<DialRecord> {
        self.calls.lock().unwrap().clone()
    }

    async fn answer(&self, mcp: &Value, answer_timeout: Duration) -> Result<Dialed, DialFailure> {
        if let Some(failure) = *self.failure.lock().unwrap() {
            return Err(failure);
        }
        let delay = *self.delay.lock().unwrap();
        let wait_ms = match delay {
            Some(delay) => {
                if tokio::time::timeout(answer_timeout, tokio::time::sleep(delay))
                    .await
                    .is_err()
                {
                    return Err(DialFailure::Timeout);
                }
                Some(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX))
            }
            None => None,
        };
        let id = mcp.get("id").cloned().unwrap_or(Value::Null);
        if let Some(payload) = self.raw_payload.lock().unwrap().clone() {
            return Ok(Dialed {
                payload,
                connect_ms: Some(0),
                wait_ms,
            });
        }
        let configured = self.reply.lock().unwrap().clone();
        match configured {
            Some(Err(())) => Err(DialFailure::Unreachable),
            Some(Ok(body)) => Ok(Dialed {
                payload: json!({"id": id, "result": body}),
                connect_ms: Some(0),
                wait_ms,
            }),
            None => Ok(Dialed {
                payload: json!({
                    "id": id,
                    "result": {
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": "ok" }] }
                    }
                }),
                connect_ms: Some(0),
                wait_ms,
            }),
        }
    }
}

#[axum::async_trait]
impl GrantDialer for FakeDialer {
    async fn dial_grant(
        &self,
        route: &RouteGrantEnvelope,
        grant: &GrantEnvelope,
        grant_subkey: Option<&SubkeyCertificate>,
        route_subkey: Option<&SubkeyCertificate>,
        mcp: Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialFailure> {
        self.calls.lock().unwrap().push(DialRecord {
            target: route.route_grant.target.clone(),
            caller: "grant".to_owned(),
            mcp: mcp.clone(),
            trace: trace.to_owned(),
            certificate: grant_subkey.is_some() || route_subkey.is_some(),
            timeout: answer_timeout,
            grant: Some(grant.clone()),
            principal: None,
        });
        self.answer(&mcp, answer_timeout).await
    }

    async fn dial_principal(
        &self,
        route: &RouteGrantEnvelope,
        principal: &summrise_protocol::PrincipalCredential,
        principal_subkey: Option<&SubkeyCertificate>,
        route_subkey: Option<&SubkeyCertificate>,
        mcp: Value,
        trace: &str,
        answer_timeout: Duration,
    ) -> Result<Dialed, DialFailure> {
        self.calls.lock().unwrap().push(DialRecord {
            target: route.route_grant.target.clone(),
            caller: "principal".to_owned(),
            mcp: mcp.clone(),
            trace: trace.to_owned(),
            certificate: principal_subkey.is_some() || route_subkey.is_some(),
            timeout: answer_timeout,
            grant: None,
            principal: Some(principal.clone()),
        });
        self.answer(&mcp, answer_timeout).await
    }
}

/// What one self execution saw.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SelfRecord {
    pub caller: String,
    pub mcp: Value,
    pub trace: String,
}

/// A recording self executor.
pub(crate) struct FakeSelf {
    pub wire: String,
    pub peer: String,
    pub calls: Mutex<Vec<SelfRecord>>,
    pub reply: Mutex<Option<Value>>,
}

impl FakeSelf {
    pub(crate) fn new(wire: &str, peer: &str) -> Self {
        FakeSelf {
            wire: wire.repeat(32),
            peer: peer.repeat(32),
            calls: Mutex::new(Vec::new()),
            reply: Mutex::new(None),
        }
    }

    pub(crate) fn set_reply(&self, body: Value) {
        *self.reply.lock().unwrap() = Some(body);
    }

    pub(crate) fn calls(&self) -> Vec<SelfRecord> {
        self.calls.lock().unwrap().clone()
    }

    fn answer(&self, mcp: &Value) -> Value {
        let id = mcp.get("id").cloned().unwrap_or(Value::Null);
        self.reply.lock().unwrap().clone().unwrap_or_else(|| {
            json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"self"}]}})
        })
    }
}

#[axum::async_trait]
impl SelfExecutor for FakeSelf {
    fn wire_id(&self) -> &str {
        &self.wire
    }

    fn peer_id(&self) -> &str {
        &self.peer
    }

    async fn execute_grant(
        &self,
        mcp: Value,
        _grant: &GrantEnvelope,
        _grant_subkey: Option<&SubkeyCertificate>,
        trace: &str,
    ) -> Result<Value, ForwardError> {
        self.calls.lock().unwrap().push(SelfRecord {
            caller: "grant".to_owned(),
            mcp: mcp.clone(),
            trace: trace.to_owned(),
        });
        Ok(self.answer(&mcp))
    }

    async fn execute_principal(
        &self,
        mcp: Value,
        _principal: &summrise_protocol::PrincipalCredential,
        _principal_subkey: Option<&SubkeyCertificate>,
        trace: &str,
    ) -> Result<Value, ForwardError> {
        self.calls.lock().unwrap().push(SelfRecord {
            caller: "principal".to_owned(),
            mcp: mcp.clone(),
            trace: trace.to_owned(),
        });
        Ok(self.answer(&mcp))
    }
}

/// One fake grant-bearer answer: the signed grant (+ certificate) or the closed refusal.
type GrantReply = Result<(GrantEnvelope, Option<SubkeyCertificate>), GrantRefusalCode>;

/// A fake control role: records every call, signs real grants and routes with the test root key.
pub(crate) struct FakeControl {
    pub root: SigningKey,
    pub own_peer: String,
    pub workspace: String,
    pub tokens: Mutex<HashMap<String, Result<TokenFacts, TokenRefusal>>>,
    pub scoped: Mutex<Vec<DeviceRef>>,
    pub online: Mutex<Option<DeviceRef>>,
    pub resolutions: Mutex<HashMap<String, Resolution>>,
    pub wire_devices: Mutex<HashMap<String, Result<DeviceRef, WireRefusal>>>,
    pub grants: Mutex<HashMap<String, GrantReply>>,
    pub prepare_override: Mutex<Option<Result<Prepared, PrepareRefusal>>>,
    /// How long `prepare` waits before answering: models a slow route lookup / broker on the
    /// forwarding path (e.g. 4 s over a DERP-relayed path) without a fake clock.
    pub prepare_delay: Mutex<Option<Duration>>,
    pub issue_override: Mutex<Option<Result<IssuedRoute, PrepareRefusal>>>,
    pub calls: Mutex<Vec<String>>,
    pub used: Mutex<Vec<String>>,
    pub denied: Mutex<Vec<(Option<String>, String)>>,
}

impl FakeControl {
    pub(crate) fn new(own_peer: &str) -> Self {
        FakeControl {
            root: SigningKey::from_bytes(&ROOT_SEED),
            own_peer: own_peer.to_owned(),
            workspace: "07".repeat(16),
            tokens: Mutex::new(HashMap::new()),
            scoped: Mutex::new(Vec::new()),
            online: Mutex::new(None),
            resolutions: Mutex::new(HashMap::new()),
            wire_devices: Mutex::new(HashMap::new()),
            grants: Mutex::new(HashMap::new()),
            prepare_override: Mutex::new(None),
            prepare_delay: Mutex::new(None),
            issue_override: Mutex::new(None),
            calls: Mutex::new(Vec::new()),
            used: Mutex::new(Vec::new()),
            denied: Mutex::new(Vec::new()),
        }
    }

    pub(crate) fn verifying_key(&self) -> ed25519_dalek::VerifyingKey {
        self.root.verifying_key()
    }

    pub(crate) fn token(&self, secret: &str, facts: TokenFacts) {
        self.tokens
            .lock()
            .unwrap()
            .insert(secret.to_owned(), Ok(facts));
    }

    pub(crate) fn token_refused(&self, secret: &str, refusal: TokenRefusal) {
        self.tokens
            .lock()
            .unwrap()
            .insert(secret.to_owned(), Err(refusal));
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub(crate) fn used(&self) -> Vec<String> {
        self.used.lock().unwrap().clone()
    }

    pub(crate) fn denied(&self) -> Vec<(Option<String>, String)> {
        self.denied.lock().unwrap().clone()
    }

    pub(crate) fn grant_for(
        &self,
        target: &DeviceRef,
        facts: &TokenFacts,
        now_ms: u64,
    ) -> GrantEnvelope {
        let grant = Grant {
            device_id: target.peer_id.clone(),
            tools: facts.tools.clone(),
            expires_at_ms: now_ms + 60_000,
            allow_destructive: facts.allow_destructive,
            nonce: String::new(),
            grant_epoch: facts.grant_epoch,
        };
        let signature = self.root.sign(canonical_message(&grant).as_bytes());
        GrantEnvelope {
            grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    pub(crate) fn route_for(&self, target: &DeviceRef, now_ms: u64) -> IssuedRoute {
        let service = ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse(&target.peer_id).expect("a 64-hex service name"),
        );
        let body = RouteGrantV1 {
            v: 1,
            id: format!("{:016x}", now_ms),
            workspace: self.workspace.clone(),
            caller: self.own_peer.clone(),
            target: target.peer_id.clone(),
            service,
            grant_epoch: 1,
            issued_at_ms: now_ms,
            expires_at_ms: now_ms + 30_000,
            candidates: vec![],
        };
        let envelope = RouteGrantEnvelope {
            route_grant: body,
            signature: String::new(),
        };
        let signature = self.root.sign(envelope.canonical_message().as_bytes());
        IssuedRoute {
            envelope: RouteGrantEnvelope {
                signature: hex(&signature.to_bytes()),
                ..envelope
            },
            subkey: None,
        }
    }

    fn auto_prepare(&self, facts: &TokenFacts, target: &DeviceRef, now_ms: u64) -> Prepared {
        let route = if target.peer_id == self.own_peer {
            None
        } else {
            Some(self.route_for(target, now_ms))
        };
        Prepared {
            grant: self.grant_for(target, facts, now_ms),
            grant_subkey: None,
            route,
            target: target.clone(),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[axum::async_trait]
impl McpControl for FakeControl {
    fn authenticate_token(&self, secret: &str, _now_ms: u64) -> Result<TokenFacts, TokenRefusal> {
        self.calls
            .lock()
            .unwrap()
            .push("authenticate_token".to_owned());
        self.tokens
            .lock()
            .unwrap()
            .get(secret)
            .cloned()
            .unwrap_or(Err(TokenRefusal::Unknown))
    }

    fn opens_device(&self, facts: &TokenFacts) -> bool {
        !facts.fleet
    }

    fn opens_aggregate(&self, facts: &TokenFacts) -> bool {
        facts.fleet
    }

    fn scoped_devices(&self, _facts: &TokenFacts, _now_ms: u64) -> Vec<DeviceRef> {
        self.calls.lock().unwrap().push("scoped_devices".to_owned());
        self.scoped.lock().unwrap().clone()
    }

    fn online_target(&self, _facts: &TokenFacts, _now_ms: u64) -> Option<DeviceRef> {
        self.calls.lock().unwrap().push("online_target".to_owned());
        self.online.lock().unwrap().clone()
    }

    fn resolve(&self, _facts: &TokenFacts, requested: &str, _now_ms: u64) -> Resolution {
        self.calls
            .lock()
            .unwrap()
            .push(format!("resolve:{requested}"));
        self.resolutions
            .lock()
            .unwrap()
            .get(requested)
            .cloned()
            .unwrap_or(Resolution::Unknown)
    }

    fn resolve_wire_device(&self, wire_id: &str, _now_ms: u64) -> Result<DeviceRef, WireRefusal> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("resolve_wire_device:{wire_id}"));
        self.wire_devices
            .lock()
            .unwrap()
            .get(wire_id)
            .cloned()
            .unwrap_or(Err(WireRefusal::Unknown))
    }

    fn verify_grant_bearer(
        &self,
        bearer: &str,
        _device_id: &str,
        _now_ms: u64,
    ) -> Result<(GrantEnvelope, Option<SubkeyCertificate>), GrantRefusalCode> {
        self.calls
            .lock()
            .unwrap()
            .push("verify_grant_bearer".to_owned());
        self.grants
            .lock()
            .unwrap()
            .get(bearer)
            .cloned()
            .unwrap_or(Err(GrantRefusalCode::InvalidSignature))
    }

    async fn prepare(
        &self,
        facts: &TokenFacts,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<Prepared, PrepareRefusal> {
        self.calls.lock().unwrap().push("prepare".to_owned());
        let delay = *self.prepare_delay.lock().unwrap();
        if let Some(delay) = delay {
            tokio::time::sleep(delay).await;
        }
        if let Some(overridden) = self.prepare_override.lock().unwrap().clone() {
            return overridden;
        }
        Ok(self.auto_prepare(facts, target, now_ms))
    }

    async fn issue_route_for_browser(
        &self,
        target: &DeviceRef,
        now_ms: u64,
    ) -> Result<IssuedRoute, PrepareRefusal> {
        self.calls
            .lock()
            .unwrap()
            .push("issue_route_for_browser".to_owned());
        if let Some(overridden) = self.issue_override.lock().unwrap().clone() {
            return overridden;
        }
        if target.peer_id == self.own_peer {
            return Err(PrepareRefusal::BadFacts);
        }
        Ok(self.route_for(target, now_ms))
    }

    fn mint_page_bridge(
        &self,
        _authority: &PageAuthority,
        _target_peer: &str,
        _holder_hex: &str,
        _ttl_ms: u64,
        _now_ms: u64,
    ) -> Result<MintedAssertion, BridgeMintRefusal> {
        self.calls
            .lock()
            .unwrap()
            .push("mint_page_bridge".to_owned());
        Err(BridgeMintRefusal::Unavailable)
    }

    fn record_used(&self, token_id: &str, _now_ms: u64) {
        self.used.lock().unwrap().push(token_id.to_owned());
    }

    async fn record_denied(&self, _trace: &str, token_id: Option<&str>, detail: &str) {
        self.denied
            .lock()
            .unwrap()
            .push((token_id.map(str::to_owned), detail.to_owned()));
    }
}

/// One test harness: a hub-role MCP state over fake control/dialer/self and a recording sink.
pub(crate) struct Env {
    pub state: McpState,
    pub control: Arc<FakeControl>,
    pub dialer: Arc<FakeDialer>,
    pub self_device: Arc<FakeSelf>,
    pub sink: RecordedAudit,
    pub directory: Arc<crate::entry::directory::DirectoryStore>,
    pub own_peer: String,
    pub target: DeviceRef,
    pub now: u64,
    pub dir: TempDir,
}

impl Env {
    pub(crate) fn new() -> Self {
        let dir = TempDir::new("s4-mcp-handler");
        let own_peer = "aa".repeat(32);
        let target = device("bb", "cc", Some("Beta"));
        let control = Arc::new(FakeControl::new(&own_peer));
        control.scoped.lock().unwrap().push(target.clone());
        control.online.lock().unwrap().replace(target.clone());
        control
            .wire_devices
            .lock()
            .unwrap()
            .insert(target.wire_id.clone(), Ok(target.clone()));
        let dialer = Arc::new(FakeDialer::new());
        let self_device = Arc::new(FakeSelf::new("aa", &own_peer));
        let sink = RecordedAudit::new();
        let directory = Arc::new(crate::entry::directory::DirectoryStore::new());
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        let trust = SubkeyTrust {
            root_key: control.verifying_key(),
            min_epoch: 0,
        };
        let state = McpState::new(
            crate::config::Role::Hub,
            Some(control.clone()),
            Arc::new(crate::mcp::Audit::new(dir.as_ref())),
            Arc::new(sink.clone()),
            Arc::from("9.9.9"),
            Arc::from(own_peer.clone()),
            Arc::from("07".repeat(16)),
            Some(("07".repeat(16), 1)),
            crate::principal::ReplayLog::new(),
            Some(trust),
            Some(directory.clone()),
            Some(dialer.clone()),
            Some(self_device.clone()),
            Arc::new(move || now),
        );
        Env {
            state,
            control,
            dialer,
            self_device,
            sink,
            directory,
            own_peer,
            target,
            now,
            dir,
        }
    }

    /// The ingress rows written to this env's `events.jsonl`.
    /// The `entry_route` ingress rows: one per executed forward attempt. Newer `mcp_stage` rows
    /// (gateway refusals and target execute stages, O10) share the file but are not ingress rows.
    pub(crate) fn ingress_rows(&self) -> Vec<Value> {
        let contents = std::fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default();
        contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an ingress row is JSON"))
            .filter(|row: &Value| row["kind"] != "mcp_stage")
            .collect()
    }

    /// The `mcp_stage` rows recorded in the ingress audit file: gateway refusals and target
    /// execute stages (O10).
    pub(crate) fn stage_rows(&self) -> Vec<Value> {
        let contents = std::fs::read_to_string(self.dir.join("events.jsonl")).unwrap_or_default();
        contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("a stage row is JSON"))
            .filter(|row: &Value| row["kind"] == "mcp_stage")
            .collect()
    }

    /// The `mcp` audit rows recorded by the fake sink.
    pub(crate) fn mcp_rows(&self) -> Vec<Value> {
        self.sink
            .rows()
            .into_iter()
            .filter(|row| row["kind"] == "mcp")
            .collect()
    }

    /// The `denied` audit rows recorded by the fake sink.
    pub(crate) fn denied_rows(&self) -> Vec<Value> {
        self.sink
            .rows()
            .into_iter()
            .filter(|row| row["kind"] == "denied")
            .collect()
    }
}

/// Sign a real root-signed, holder-proven principal credential bound to `binding` for the env's
/// target and return the JSON header value the entry parses.
pub(crate) fn principal_header(
    env: &Env,
    target: &DeviceRef,
    binding: &crate::principal::RequestBinding<'_>,
) -> String {
    let target = format!("mcp:{}", target.peer_id);
    let credential = crate::remote::tests::signed_principal_with_epoch_bound_to(
        &target,
        summrise_protocol::Role::Operator,
        None,
        env.now,
        1,
        env.now + 60_000,
        binding,
    );
    serde_json::to_string(&credential).expect("a credential serializes")
}

/// Build a `POST` request with optional JSON body, content-type and headers.
pub(crate) fn request(path: &str, body: Option<Value>) -> axum::http::Request<Body> {
    let mut builder = Request::builder().method("POST").uri(path);
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    builder
        .body(body.map_or_else(Body::empty, |value| Body::from(value.to_string())))
        .expect("a valid request")
}

/// The same, with a principal credential header for `/mcp`.
pub(crate) fn request_with_principal(
    path: &str,
    body: Value,
    credential: &str,
) -> axum::http::Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .header("x-summrise-principal-credential", credential)
        .body(Body::from(body.to_string()))
        .expect("a valid request")
}

/// Replace the authorization header on a request.
pub(crate) fn with_bearer(
    mut request: axum::http::Request<Body>,
    bearer: &str,
) -> axum::http::Request<Body> {
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {bearer}")).expect("a header value"),
    );
    request
}

/// Lowercase hex of arbitrary bytes (for a grant-shaped bearer).
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A bearer-shaped valid token string (`srm_` + 64 lowercase hex).
pub(crate) fn token_string(tag: &str) -> String {
    // Tag bytes as hex, cycled to the exact 64-lower-hex token body: any test label works.
    let hex_tag: String = tag.bytes().map(|byte| format!("{byte:02x}")).collect();
    let mut body: String = hex_tag.chars().cycle().take(64).collect();
    while body.len() < 64 {
        body.push('0');
    }
    format!("srm_{body}")
}

/// Await one handler future, then read its response status, headers and body.
pub(crate) async fn read_response(
    future: impl std::future::Future<Output = Response>,
) -> (u16, HeaderMap, Bytes) {
    let response = future.await;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a response body");
    (status, headers, bytes)
}

/// Read a response body as JSON.
pub(crate) async fn json_body(future: impl std::future::Future<Output = Response>) -> Value {
    let (_, _, bytes) = read_response(future).await;
    serde_json::from_slice(&bytes).expect("a JSON response")
}

/// `Some` when the directory holds a registration for `peer`.
#[allow(dead_code)]
pub(crate) fn directory_has(env: &Env, peer: &str) -> bool {
    let query = summrise_protocol::directory::DirectoryQuery::new(
        &env.control.workspace,
        ServiceName::parse(peer).expect("a service name"),
        1,
    )
    .expect("a valid query");
    !env.directory.resolve(&query).candidates.is_empty()
}

/// L1: a local-admin (`local: true`, the hub's own page) `/mcp/all` forward is not token
/// authority. The hook still runs the aggregate door, which refuses an unknown fleet token with
/// its own 401 and records one denied row; no target is dialed and no ingress row is written.
#[tokio::test]
async fn a_local_admin_gateway_call_still_validates_the_fleet_token() {
    use super::group::GroupMcpHookImpl;
    use crate::group::hook::{GroupMcpCall, GroupMcpHook};
    use crate::group::store::{GroupRole, GroupSeed, GroupStore};

    let env = Env::new();
    let dir = env.dir.join("group-l1");
    std::fs::create_dir_all(&dir).expect("control dir");
    let seed = GroupSeed {
        name: "Home".to_owned(),
        hub_peer_id: env.own_peer.clone(),
        member_ids: vec![env.target.wire_id.clone()],
    };
    let (store, _) = GroupStore::open(&dir, &seed, env.now).expect("group store");
    let hook = GroupMcpHookImpl::new(env.state.clone(), Arc::new(store));
    let call = GroupMcpCall {
        caller_peer_id: env.own_peer.clone(),
        caller_role: GroupRole::Admin,
        local: true,
        device: None,
        fleet_token: Some(token_string("unknown-l1")),
        page: false,
        request: json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "state.get", "arguments": { "device": env.target.wire_id } },
        }),
    };
    let result = hook
        .call(call)
        .await
        .expect("a token refusal is a relayed aggregate answer, not a group error");
    assert_eq!(result["status"], 401, "{result}");
    assert_eq!(result["body"]["error"], "unauthorized", "{result}");
    assert!(
        env.dialer.calls().is_empty(),
        "no target dial for an unknown token"
    );
    assert!(
        env.ingress_rows().is_empty(),
        "no ingress row for an unknown token"
    );
    assert_eq!(
        env.control.denied().len(),
        1,
        "the aggregate wrote its one denied row"
    );
}

/// The host side of the 1 MiB frame limit: a page request that reaches the forward path (its
/// group frame fit, so the hook resolved and prepared it) but whose target grant/route frame
/// exceeds 1 MiB is a closed `payload_too_large` (413 on the member route), never a retryable
/// `unreachable`/503; it dials nothing and writes no ingress row.
#[tokio::test]
async fn a_page_call_over_the_target_frame_budget_is_payload_too_large() {
    use super::group::GroupMcpHookImpl;
    use crate::group::hook::{GroupMcpCall, GroupMcpHook};
    use crate::group::store::{GroupRole, GroupSeed, GroupStore};

    let env = Env::new();
    let dir = env.dir.join("group-oversize");
    std::fs::create_dir_all(&dir).expect("control dir");
    let seed = GroupSeed {
        name: "Home".to_owned(),
        hub_peer_id: env.own_peer.clone(),
        member_ids: vec![env.target.wire_id.clone()],
    };
    let (store, _) = GroupStore::open(&dir, &seed, env.now).expect("group store");
    env.control.resolutions.lock().unwrap().insert(
        env.target.wire_id.clone(),
        Resolution::Resolved(env.target.clone()),
    );
    let hook = GroupMcpHookImpl::new(env.state.clone(), Arc::new(store));
    let request = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "state.get", "arguments": { "pad": "x".repeat(1024 * 1024) } },
    });
    let call = GroupMcpCall {
        caller_peer_id: "dd".repeat(32),
        caller_role: GroupRole::Member,
        local: false,
        device: Some(env.target.wire_id.clone()),
        fleet_token: None,
        page: true,
        request,
    };
    let error = hook
        .call(call)
        .await
        .expect_err("the target grant/route frame is over 1 MiB");
    assert_eq!(error.code, "payload_too_large", "{error:?}");
    assert!(
        env.dialer.calls().is_empty(),
        "the oversize frame never dials"
    );
    assert!(
        env.ingress_rows().is_empty(),
        "the oversize frame writes no ingress row"
    );
}
