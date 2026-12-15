//! The browser entry's tests: the shared fixture and one submodule per cluster.
//!
//! The assertions are the ones the pre-split inline module held, verbatim; only the module they
//! live in moved. A submodule's `use super::*;` reaches this module's fixture through the glob.

use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer, SigningKey};

use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::Json;
use axum::Router;
use serde_json::json;
use serde_json::Value;

use summrise_protocol::route::RouteGrantEnvelope;
use summrise_protocol::PrincipalCredential;
use summrise_protocol::ServiceName;
use summrise_protocol::SubkeyCertificate;

use crate::entry::directory::DirectoryStore;
use crate::entry::subkey::SubkeyTrust;
use crate::ops_console::PRINCIPAL_CREDENTIAL_HEADER;

use super::*;

const ROOT_SEED: [u8; 32] = [0x51; 32];
const HOLDER_SEED: [u8; 32] = [0x66; 32];

/// The door reads the process clock, so the fixture is minted at the same instant.
fn now() -> u64 {
    u64::try_from(crate::http::now_ms()).unwrap_or(0)
}

fn root() -> SigningKey {
    SigningKey::from_bytes(&ROOT_SEED)
}

fn workspace() -> String {
    "ab".repeat(16)
}

fn entry_peer() -> String {
    "ef".repeat(32)
}

fn target_peer() -> String {
    "cd".repeat(32)
}

fn pin() -> crate::node::WorkspacePin {
    crate::node::WorkspacePin::from_credential(&workspace(), 1)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn call_request(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": "state.get", "arguments": {} },
    })
}

/// A root-signed credential for `target`'s MCP door, bound to `request`.
fn credential_for(target: &str, request: &Value) -> PrincipalCredential {
    credential_signed_by(target, request, &root())
}

/// A credential for `target`'s MCP door, bound to `request`, signed by `signing`.
fn credential_signed_by(
    target: &str,
    request: &Value,
    signing: &SigningKey,
) -> PrincipalCredential {
    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, ProofEnvelope, Role,
        ASSERTION_VERSION, PROOF_VERSION,
    };
    let holder = SigningKey::from_bytes(&HOLDER_SEED);
    let claims = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: workspace(),
        principal: "00".repeat(16),
        role: Role::Operator,
        services: None,
        grant_epoch: 1,
        issued_at_ms: now().saturating_sub(1_000),
        expires_at_ms: now() + 60_000,
        audience: Audience::Device(target.to_owned()),
        policy: Policy::Open,
        holder: hex(holder.verifying_key().as_bytes()),
        allow_destructive: false,
        nonce: "aa".repeat(16),
    };
    let root_sig = hex(&signing
        .sign(claims.canonical_message().as_bytes())
        .to_bytes());
    let mut proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash: String::new(),
        nonce: "bb".repeat(16),
        issued_at_ms: now(),
        target: format!("mcp:{target}"),
        request_hash: crate::principal::RequestBinding::Mcp(request).hash(),
    };
    proof.assertion_hash = crate::principal::assertion_hash(&claims, &root_sig);
    let holder_sig = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
    PrincipalCredential {
        assertion: AssertionEnvelope {
            assertion: claims,
            signature: root_sig,
        },
        proof: ProofEnvelope {
            proof,
            signature: holder_sig,
        },
    }
}

/// A route the router would have signed, for this entry calling `target`.
fn route_to(target: &str) -> RouteGrantEnvelope {
    use summrise_protocol::route::{CandidateKind, RouteCandidate, RouteGrantV1};
    use summrise_protocol::{ServiceRef, UriScheme};

    let grant = RouteGrantV1 {
        v: 1,
        id: "0123456789abcdef".to_owned(),
        workspace: workspace(),
        caller: entry_peer(),
        target: target.to_owned(),
        service: ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse("state.get").expect("a service name"),
        ),
        grant_epoch: 1,
        issued_at_ms: now(),
        expires_at_ms: now() + 30_000,
        candidates: vec![
            RouteCandidate::new(CandidateKind::Tcp, "127.0.0.1:9").expect("a loopback candidate")
        ],
    };
    let signature = root().sign(grant.canonical_message().as_bytes());
    RouteGrantEnvelope {
        route_grant: grant,
        signature: hex(&signature.to_bytes()),
    }
}

/// The router leg a test decides: one fixed answer, and the requests it saw.
struct FixedRoute {
    answer: Result<BelievedRoute, RouteRefusal>,
    seen: Mutex<Vec<String>>,
}

impl FixedRoute {
    fn new(answer: Result<BelievedRoute, RouteRefusal>) -> Arc<FixedRoute> {
        Arc::new(FixedRoute {
            answer,
            seen: Mutex::new(Vec::new()),
        })
    }
}

#[axum::async_trait]
impl RouteSource for FixedRoute {
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal> {
        self.seen.lock().expect("the route record").push(format!(
            "{}:{}",
            request.workspace,
            request.service.as_str()
        ));
        self.answer.clone()
    }
}

/// The dial leg a test decides: it records what it was handed and answers a fixed body.
///
/// The recorded tuple is `(route target, credential proof target, mcp, call id, route
/// certificate, principal certificate)`: each certificate is carriage the dial leg must not
/// drop, appended last so the earlier indices keep their meaning for every reader. Both are
/// absent on the root path.
type RecordedCall = (
    String,
    String,
    Value,
    String,
    Option<SubkeyCertificate>,
    Option<SubkeyCertificate>,
);

#[derive(Default)]
struct RecordingCall {
    seen: Mutex<Vec<RecordedCall>>,
}

#[axum::async_trait]
impl CallForwarder for RecordingCall {
    async fn forward(
        &self,
        route: &BelievedRoute,
        credential: PrincipalCredential,
        certificate: Option<&SubkeyCertificate>,
        mcp: Value,
        call: &str,
    ) -> Result<Value, ForwardRefusal> {
        self.seen.lock().expect("the call record").push((
            route.grant.route_grant.target.clone(),
            credential.proof.proof.target.clone(),
            mcp.clone(),
            call.to_owned(),
            route.certificate.clone(),
            certificate.cloned(),
        ));
        Ok(json!({ "id": mcp["id"].clone(), "result": { "content": "TARGET-BODY" } }))
    }
}

/// A browser entry over a temporary data directory and the two test legs.
fn entry(
    route: Result<RouteGrantEnvelope, RouteRefusal>,
) -> (
    Arc<BrowserEntry>,
    Arc<FixedRoute>,
    Arc<RecordingCall>,
    crate::test_support::TempDir,
) {
    entry_believed(route.map(|grant| BelievedRoute {
        grant,
        certificate: None,
    }))
}

/// A browser entry whose router leg answers one already-believed route.
fn entry_believed(
    route: Result<BelievedRoute, RouteRefusal>,
) -> (
    Arc<BrowserEntry>,
    Arc<FixedRoute>,
    Arc<RecordingCall>,
    crate::test_support::TempDir,
) {
    entry_believed_with_trust(route, trust())
}

/// A browser entry over a temporary data directory, with the subkey trust a test decides.
fn entry_believed_with_trust(
    route: Result<BelievedRoute, RouteRefusal>,
    subkey: SubkeyTrust,
) -> (
    Arc<BrowserEntry>,
    Arc<FixedRoute>,
    Arc<RecordingCall>,
    crate::test_support::TempDir,
) {
    let dir = crate::test_support::TempDir::new("entry-browser");
    let routes = FixedRoute::new(route);
    let calls = Arc::new(RecordingCall::default());
    let entry = Arc::new(BrowserEntry {
        subkey,
        pin: Some(pin()),
        peer_id: entry_peer(),
        routes: routes.clone(),
        calls: calls.clone(),
        data: dir.join("data"),
        replay: crate::principal::ReplayLog::new(),
        directory: Arc::new(DirectoryStore::new()),
    });
    (entry, routes, calls, dir)
}

/// The trust the door pins in tests: the root above, nothing revoked.
fn trust() -> SubkeyTrust {
    SubkeyTrust {
        root_key: root().verifying_key(),
        min_epoch: 0,
    }
}

const SUBKEY_SEED: [u8; 32] = [0x77; 32];

fn subkey_signing() -> SigningKey {
    SigningKey::from_bytes(&SUBKEY_SEED)
}

/// A `200` answer carrying one route and one certificate.
fn subkey_answer(grant: &RouteGrantEnvelope, certificate: &SubkeyCertificate) -> Value {
    json!({
        "route": serde_json::to_value(grant).expect("a wire shape"),
        "subkey": certificate.to_value(),
    })
}

/// A route signed by `epoch`'s subkey for this entry calling `target`, and the root-signed
/// certificate that chains that subkey to the pinned root.
fn subkey_route_to(target: &str, epoch: u64) -> (RouteGrantEnvelope, SubkeyCertificate) {
    let mut grant = route_to(target);
    grant.route_grant.grant_epoch = epoch;
    let signature = hex(&subkey_signing()
        .sign(grant.canonical_message().as_bytes())
        .to_bytes());
    let certificate =
        summrise_protocol::sign_subkey(&root(), epoch, &subkey_signing().verifying_key(), now());
    (RouteGrantEnvelope { signature, ..grant }, certificate)
}

/// One request through the browser router, with the headers a page would send.
async fn request(
    entry: Arc<BrowserEntry>,
    headers: &[(&str, String)],
    body: Value,
) -> (StatusCode, Value) {
    use tower::ServiceExt as _;

    let mut builder = axum::http::Request::builder()
        .method("POST")
        .uri("/entry/mcp")
        .header("content-type", "application/json");
    for (name, value) in headers {
        builder = builder.header(*name, value);
    }
    let response = router(entry)
        .oneshot(
            builder
                .body(axum::body::Body::from(body.to_string()))
                .expect("a request"),
        )
        .await
        .expect("the browser router answers");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("the answer body");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// The one credential header a page sends.
fn credential_header(credential: &PrincipalCredential) -> (&'static str, String) {
    (
        PRINCIPAL_CREDENTIAL_HEADER,
        serde_json::to_string(credential).expect("the credential serializes"),
    )
}

/// The credential header a page sends when its assertion was signed by an epoch subkey:
/// the credential document plus the certificate as a sibling member.
fn credential_header_with_subkey(
    credential: &PrincipalCredential,
    certificate: &SubkeyCertificate,
) -> (&'static str, String) {
    let mut value = credential.to_value();
    value["subkey"] = certificate.to_value();
    (PRINCIPAL_CREDENTIAL_HEADER, value.to_string())
}

mod call;
mod door;
mod route;
mod target;
