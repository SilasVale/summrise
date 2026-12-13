//! The browser entry: the page this device serves posts its portable principal assertion, and the
//! entry node forwards the call over the mesh to the node the router names.
//!
//! The entry is a **forwarder**, never an authorization point. It verifies the assertion as a
//! fact (signature, holder proof, epoch, expiry, the request binding), writes one ingress/routing
//! row, dials the target and relays the answer. The target's one admission pass still runs the one
//! `authorize` and writes the one audit begin/end pair.
//!
//! The door is on by default (`SUMMRISE_P5_ENTRY=0` disables) when its facts exist, and the
//! entry's router answer is injected: the console issues the signed `RouteGrant` (P5-2's
//! `issue_route`), and this module only reads it. Without a console router leg the entry
//! directory (`super::directory`) still answers who offers a service — it never mints a route.

use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};

use summrise_protocol::route::RouteGrantEnvelope;
use summrise_protocol::{PrincipalCredential, ServiceName, SubkeyCertificate};

use crate::entry::subkey::SubkeyTrust;
use crate::ops_console::PRINCIPAL_CREDENTIAL_HEADER;

/// The documented flag. The browser call door is mounted by default when its facts exist
/// (pinned root key and mesh link, see [`from_config`]); only an explicit `=0` disables it,
/// the deployment rollback lever. There is no per-boot opt-in to remember.
pub(crate) const BROWSER_ENTRY_FLAG: &str = "SUMMRISE_P5_ENTRY";

/// The largest call body the door reads: the mesh's own frame ceiling, so a body the target could
/// never receive is refused before it is buffered.
const MAX_CALL_BYTES: usize = 1024 * 1024;

/// The flag's value as one pure decision, so a test never mutates the process environment.
pub(crate) fn p5_entry_from(value: Option<&str>) -> bool {
    value != Some("0")
}

/// Whether the browser entry is on in this process.
pub(crate) fn enabled() -> bool {
    p5_entry_from(std::env::var(BROWSER_ENTRY_FLAG).ok().as_deref())
}

/// What the entry asks the router: the service, the workspace the assertion claims, and the
/// credential the router verifies for itself before it issues a route.
pub(crate) struct RouteRequest<'a> {
    /// The page's portable credential, forwarded as it arrived.
    // The production router leg sends only the service to the console; a test route source
    // reads these to prove what the entry asked with.
    #[allow(dead_code)]
    pub credential: &'a PrincipalCredential,
    /// The service the call names (the one `ServiceName` rule, no second schema).
    #[allow(dead_code)]
    pub service: &'a ServiceName,
    /// The assertion's signed workspace claim; the router decides whether it admits it.
    #[allow(dead_code)]
    pub workspace: &'a str,
}

/// Why no route was issued. Closed, fieldless, and no variant carries a device id or a label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteRefusal {
    /// The router resolved no admitted device for this service.
    Unknown,
    /// The router could not be asked (not configured, offline, or not answering).
    Unavailable,
}

impl RouteRefusal {
    /// The bare wire code a page sees. It names nothing the page did not send.
    fn code(self) -> &'static str {
        match self {
            RouteRefusal::Unknown => "unknown",
            RouteRefusal::Unavailable => "unavailable",
        }
    }
}

/// The router leg: ask the console for a signed route to the service.
///
/// The production answer comes from the console's router (`issue_route`); tests inject one so the
/// entry's own behavior is provable without a live control plane.
#[axum::async_trait]
pub(crate) trait RouteSource: Send + Sync {
    /// Ask for one route. The credential is the page's, unmodified.
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal>;
}

/// One route answer the entry believes: the signed grant and, when the issuer signed with an
/// epoch subkey, the subkey its certificate chained to the pinned root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BelievedRoute {
    /// The signed route grant.
    pub grant: RouteGrantEnvelope,
    /// The verified epoch subkey; `None` when the grant is root-signed.
    pub subkey: Option<VerifyingKey>,
}

/// The dial leg: open one mesh channel to the route's target and carry one call frame.
#[axum::async_trait]
pub(crate) trait CallForwarder: Send + Sync {
    /// Forward one call. The implementation owns no caller-side audit row: the entry wrote it.
    async fn forward(
        &self,
        route: &RouteGrantEnvelope,
        credential: PrincipalCredential,
        mcp: Value,
        call: &str,
    ) -> Result<Value, ForwardRefusal>;
}

/// Why the call did not reach the target. Closed and fieldless.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ForwardRefusal {
    /// The mesh, the route or the target refused; the page gets one bare code.
    Unreachable,
}

impl ForwardRefusal {
    fn code(self) -> &'static str {
        match self {
            ForwardRefusal::Unreachable => "unreachable",
        }
    }
}

/// Everything one browser call reads. Built by `serve_entry` from the process facts, or by a test.
pub(crate) struct BrowserEntry {
    /// The key every assertion is verified against and the root an epoch subkey must chain to
    /// (the console grant key), with the subkey revocation floor.
    pub subkey: SubkeyTrust,
    /// The pin this call checks against, or `None` to read the boot's pin at request time.
    ///
    /// Production passes `None`: the entry door starts before the console channel seeds the pin,
    /// and a door that captured an absent pin at startup would refuse every call forever. A test
    /// passes one so the fixture is explicit.
    pub pin: Option<crate::node::WorkspacePin>,
    /// This entry node's mesh peer id: the `caller` a route must name.
    pub peer_id: String,
    /// The router leg.
    pub routes: Arc<dyn RouteSource>,
    /// The dial leg.
    pub calls: Arc<dyn CallForwarder>,
    /// The data directory the one ingress row is written to.
    pub data: PathBuf,
    /// One-shot holder proofs, so a replayed assertion is refused here too.
    pub replay: crate::principal::ReplayLog,
    /// The entry directory: offers learned from verified route grants, answered
    /// through the protocol directory wire (see `super::directory`).
    pub directory: Arc<super::directory::DirectoryStore>,
}

/// The browser call door: one bounded POST, and nothing else.
pub(crate) fn router(entry: Arc<BrowserEntry>) -> Router {
    Router::new()
        .route("/entry/mcp", post(call))
        .layer(DefaultBodyLimit::max(MAX_CALL_BYTES))
        .with_state(entry)
}

/// Build the door's state from the process facts, or `None` when the flag is off or a fact is
/// missing.
///
/// Every missing fact is one log line and no door: a half-armed public call door is worse than
/// none, and the flag-off process stays byte-for-byte what it was.
pub(crate) fn from_config(config: &crate::config::Config) -> Option<Arc<BrowserEntry>> {
    if !enabled() {
        return None;
    }
    let root_key = match crate::console::pinned_console_key() {
        Ok(key) => key,
        Err(error) => {
            eprintln!("summrise-device: the browser entry is off: {error}");
            return None;
        }
    };
    let link = match crate::mesh::MeshLink::from_config(config) {
        Ok(Some(link)) => link,
        Ok(None) => {
            eprintln!("summrise-device: the browser entry is off: no mesh broker is configured");
            return None;
        }
        Err(error) => {
            eprintln!("summrise-device: the browser entry is off: {error}");
            return None;
        }
    };
    let peer_id = link.peer_id();
    let directory = Arc::new(super::directory::DirectoryStore::new());
    let subkey = SubkeyTrust::from_process(root_key);
    Some(Arc::new(BrowserEntry {
        subkey,
        pin: None,
        peer_id,
        routes: route_source(config, directory.clone(), subkey),
        calls: Arc::new(MeshCall {
            dialer: tokio::sync::Mutex::new(crate::mesh::Dialer::new(
                link,
                crate::revocations::shared(&config.data),
            )),
            key: root_key,
        }),
        data: config.data.clone(),
        replay: crate::principal::ReplayLog::new(),
        directory,
    }))
}

/// The router leg this process can run: the console's peer door when the console URL and this
/// node's token are both configured, else the entry directory.
///
/// The token file is the console channel's own registration response, read by the channel's
/// loader so there is one parser and one private-file rule. A process without a console link has
/// nothing to ask the console and falls back to its own directory's refusal spelling.
fn route_source(
    config: &crate::config::Config,
    directory: Arc<super::directory::DirectoryStore>,
    subkey: SubkeyTrust,
) -> Arc<dyn RouteSource> {
    let endpoint = crate::console::ConsoleEndpoint::from_config(config)
        .ok()
        .flatten();
    match (
        config.console_url.as_deref().and_then(http_origin),
        endpoint,
    ) {
        (Some(origin), Some(endpoint)) => Arc::new(ConsoleRoute {
            origin,
            token: endpoint.token,
            client: route_client(),
            subkey,
        }),
        _ => Arc::new(DirectoryRoute { directory }),
    }
}

/// The HTTP client one router call uses: bounded, and a redirect is a refusal, never a second
/// host this node's token is sent to.
fn route_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(3))
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// The console's peer door as the router leg: one bounded POST for a signed route.
struct ConsoleRoute {
    /// The console's HTTP origin, no trailing slash (`http_origin`).
    origin: String,
    /// This node's console token, the same credential its channel authenticates with.
    token: String,
    client: reqwest::Client,
    /// The root pin and epoch floor a subkey certificate in the answer is checked against.
    subkey: SubkeyTrust,
}

#[axum::async_trait]
impl RouteSource for ConsoleRoute {
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal> {
        // Only what the router needs: the service. The browser's credential and workspace stay at
        // the entry - the console authenticates this node by its own token, and the entry already
        // refused a foreign workspace before asking.
        let answer = self
            .client
            .post(format!("{}/peer/resolve", self.origin))
            .bearer_auth(&self.token)
            .header("content-type", "application/json")
            .body(json!({ "service": request.service.as_str() }).to_string())
            .send()
            .await
            .map_err(|_| RouteRefusal::Unavailable)?;
        let status = answer.status().as_u16();
        let bytes = answer
            .bytes()
            .await
            .map_err(|_| RouteRefusal::Unavailable)?;
        let body: Value = serde_json::from_slice(&bytes).map_err(|_| RouteRefusal::Unavailable)?;
        let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
        route_from_answer(status, &body, &self.subkey, now)
    }
}

/// The console's answer as a route.
///
/// A signed v1 envelope is consumed; a policy refusal is the bare `unknown` the door already
/// answered; anything else - the flag off, no broker view, an unreadable or absent route - is the
/// typed `unavailable`. No variant names a device or a workspace.
///
/// A certificate beside the route is verified before the route is believed: the root pin, the
/// epoch floor and the grant's own epoch decide, and a chain that does not verify is the same
/// typed `unavailable` - a subkey is never believed on its own say-so. An answer with no
/// certificate is the root-signed path, unchanged.
fn route_from_answer(
    status: u16,
    body: &Value,
    subkey: &SubkeyTrust,
    now_ms: u64,
) -> Result<BelievedRoute, RouteRefusal> {
    if status == 403 {
        return Err(RouteRefusal::Unknown);
    }
    if status != 200 {
        return Err(RouteRefusal::Unavailable);
    }
    let route = body.get("route").ok_or(RouteRefusal::Unavailable)?;
    let grant = RouteGrantEnvelope::from_value(route).map_err(|_| RouteRefusal::Unavailable)?;
    let subkey = match body.get("subkey") {
        None => None,
        Some(value) => {
            let certificate =
                SubkeyCertificate::from_value(value).map_err(|_| RouteRefusal::Unavailable)?;
            Some(
                subkey
                    .verify(&certificate, grant.route_grant.grant_epoch, now_ms)
                    .map_err(|_| RouteRefusal::Unavailable)?,
            )
        }
    };
    Ok(BelievedRoute { grant, subkey })
}

/// The console's HTTP origin from the channel URL: `ws` is `http`, `wss` is `https`, no trailing
/// slash. `None` for a value that is not a console URL (the channel loader refuses it too).
fn http_origin(console_url: &str) -> Option<String> {
    let base = console_url.trim().trim_end_matches('/');
    let (scheme, rest) = base.split_once("://")?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "ws" | "http" => "http",
        "wss" | "https" => "https",
        _ => return None,
    };
    if rest.is_empty() || rest.contains(char::is_whitespace) {
        return None;
    }
    Some(format!("{scheme}://{rest}"))
}

/// The router leg when this process cannot ask the console.
///
/// The entry directory decides only the refusal spelling: no known offerer in this
/// workspace is the closed `Unknown` (the same answer the console router gives an
/// unresolved name), and a known offerer is `Unavailable` — the entry cannot mint a
/// signed route (the signing key never travels to it), so a directory fact alone
/// never dials. A plaintext broker lookup is not a routing fact either.
struct DirectoryRoute {
    directory: Arc<super::directory::DirectoryStore>,
}

#[axum::async_trait]
impl RouteSource for DirectoryRoute {
    async fn route(&self, request: RouteRequest<'_>) -> Result<BelievedRoute, RouteRefusal> {
        // The epoch floor is 1: staleness against the caller's pin is enforced where
        // the pin lives (the signed grant's epoch floor and the assertion verify),
        // not by a router leg that holds no pin fact. The directory's own resolve
        // still drops every foreign-workspace entry before this spelling is chosen.
        let answer = self
            .directory
            .query(request.workspace, request.service.clone(), 1);
        if answer.candidates.is_empty() {
            Err(RouteRefusal::Unknown)
        } else {
            Err(RouteRefusal::Unavailable)
        }
    }
}

/// The dial leg: one `Dialer` over this device's mesh link, one call at a time.
struct MeshCall {
    dialer: tokio::sync::Mutex<crate::mesh::Dialer>,
    key: VerifyingKey,
}

#[axum::async_trait]
impl CallForwarder for MeshCall {
    async fn forward(
        &self,
        route: &RouteGrantEnvelope,
        credential: PrincipalCredential,
        mcp: Value,
        call: &str,
    ) -> Result<Value, ForwardRefusal> {
        let mut dialer = self.dialer.lock().await;
        let dialed = dialer
            .dial_principal_for_entry(route, &self.key, mcp, credential, call)
            .await
            .map_err(|_| ForwardRefusal::Unreachable)?;
        Ok(dialed.answer)
    }
}

/// One refusal answer: a status and a bare code, never a name or a path.
fn refuse(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

/// Read the one portable credential a request carries.
///
/// Only the principal header is an authority here. A cookie or an edge JWT is *not* read at all:
/// the entry has no console session to check one against, so presenting one is the same refusal
/// as presenting nothing.
fn principal(
    headers: &HeaderMap,
) -> Result<(PrincipalCredential, Option<SubkeyCertificate>), (&'static str, StatusCode)> {
    let mut values = headers.get_all(PRINCIPAL_CREDENTIAL_HEADER).iter();
    let Some(value) = values.next() else {
        return Err(("unauthorized", StatusCode::UNAUTHORIZED));
    };
    if values.next().is_some() {
        return Err(("malformed", StatusCode::BAD_REQUEST));
    }
    let text = value
        .to_str()
        .map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?;
    if text.len() > summrise_protocol::MAX_CREDENTIAL_BYTES {
        return Err(("malformed", StatusCode::BAD_REQUEST));
    }
    let body: Value =
        serde_json::from_str(text).map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?;
    // The epoch subkey certificate rides as an optional sibling member of the credential
    // document: `PrincipalCredential::from_value` reads only its own members and ignores it, so
    // the credential wire is unchanged and an old client simply sends none (the root path).
    let certificate = match body.get("subkey") {
        None => None,
        Some(value) => Some(
            SubkeyCertificate::from_value(value)
                .map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?,
        ),
    };
    let credential = PrincipalCredential::from_value(&body)
        .map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?;
    Ok((credential, certificate))
}

/// The call id shared by the entry's ingress row and the target's answer: the JSON-RPC id.
///
/// A request without one is refused: the entry cannot write a row a reader could join to the
/// target's record.
fn call_id(mcp: &Value) -> Option<String> {
    match mcp.get("id")? {
        Value::Number(number) => Some(number.to_string()),
        Value::String(name) => Some(name.clone()),
        _ => None,
    }
}

/// The service a call names: the tool name, under the one `ServiceName` rule.
fn requested_service(mcp: &Value) -> Option<ServiceName> {
    let name = mcp
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())?;
    ServiceName::parse(name).ok()
}

/// Check the route as a fact before anything in it is used.
///
/// The entry must know the target before it can verify a proof bound to it, so it reads the same
/// signed value the dialer will read again. These are two readings of one fact, never two
/// decisions: no authorization is made here, and the target still runs the one pass.
fn check_route(
    route: &BelievedRoute,
    subkey: &SubkeyTrust,
    own_peer: &str,
    now_ms: u64,
) -> Result<(), &'static str> {
    let grant = &route.grant;
    if !grant.understood() {
        return Err("bad_route");
    }
    let signature = hex_decode(&grant.signature).ok_or("bad_route")?;
    let signature = Signature::from_slice(&signature).map_err(|_| "bad_route")?;
    let message = grant.canonical_message();
    // The root's signature is the ordinary path; an epoch subkey is believed only when the
    // answer's certificate already chained it to that same root (checked by the route source).
    if subkey
        .root_key
        .verify_strict(message.as_bytes(), &signature)
        .is_err()
    {
        match route.subkey {
            Some(key) if key.verify_strict(message.as_bytes(), &signature).is_ok() => {}
            _ => return Err("bad_route"),
        }
    }
    let body = &grant.route_grant;
    if body.caller != own_peer || body.target == own_peer {
        return Err("bad_route");
    }
    if now_ms >= body.expires_at_ms {
        return Err("expired");
    }
    Ok(())
}

/// Decode one lowercase hex string into exactly the bytes its length names.
fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok())
        .collect()
}

/// One browser call: verify the assertion offline, ask the router, dial, relay.
///
/// The order is forced: the assertion's holder proof is bound to the target door, so the entry
/// learns the target from the signed route first, checks the route's signature before believing
/// it, and only then verifies the credential against `mcp:<target>`. The workspace claim is
/// compared with this device's pin *before* the router is asked, so a foreign workspace is the
/// same plain `unknown` as an unresolved name and no route is minted for it.
async fn call(State(entry): State<Arc<BrowserEntry>>, headers: HeaderMap, body: Bytes) -> Response {
    let (credential, certificate) = match principal(&headers) {
        Ok(parsed) => parsed,
        Err((code, status)) => return refuse(status, code),
    };
    let Some(pin) = entry.pin.clone().or_else(crate::node::current_pin) else {
        // Not enrolled yet: the same typed answer as a router that cannot be asked.
        return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    };
    let mcp: Value = match serde_json::from_slice(&body) {
        Ok(mcp) => mcp,
        Err(_) => return refuse(StatusCode::BAD_REQUEST, "malformed"),
    };
    let Some(call) = call_id(&mcp) else {
        return refuse(StatusCode::BAD_REQUEST, "malformed");
    };
    let Some(service) = requested_service(&mcp) else {
        return refuse(StatusCode::BAD_REQUEST, "malformed");
    };
    let claims = &credential.assertion.assertion;
    if claims.workspace != pin.workspace() {
        // Another workspace's principal is not this device's business: same answer as unknown,
        // and no route is asked for, so no name or id can travel back.
        return refuse(StatusCode::FORBIDDEN, "unknown");
    }

    let route = match entry
        .routes
        .route(RouteRequest {
            credential: &credential,
            service: &service,
            workspace: &claims.workspace,
        })
        .await
    {
        Ok(route) => route,
        Err(refusal) => {
            let status = match refusal {
                RouteRefusal::Unknown => StatusCode::FORBIDDEN,
                RouteRefusal::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            };
            return refuse(status, refusal.code());
        }
    };
    let now = u64::try_from(crate::http::now_ms()).unwrap_or(0);
    if let Err(code) = check_route(&route, &entry.subkey, &entry.peer_id, now) {
        return refuse(StatusCode::BAD_GATEWAY, code);
    }
    // The verified route is this entry's directory fact: who offers this service in
    // this workspace, at this epoch. Recorded before the credential is verified —
    // the signature is already believed, whatever the holder proof then decides.
    let grant = &route.grant.route_grant;
    if let Ok(registration) = summrise_protocol::directory::DirectoryRegistration::new(
        &grant.workspace,
        &grant.target,
        grant.service.name.clone(),
        &grant.target,
        grant.grant_epoch,
    ) {
        entry.directory.insert(registration);
    }
    let target = grant.target.clone();
    let door = format!("mcp:{target}");
    let request = crate::principal::RequestBinding::Mcp(&mcp);
    // The assertion's signature is checked with the root, or with the epoch subkey the
    // credential's certificate chains to it. A chain that does not verify is the same bare
    // `unauthorized` a bad signature is: which check failed names nothing to the caller.
    let verify_key = match entry
        .subkey
        .assertion_key(certificate.as_ref(), claims.grant_epoch, now)
    {
        Ok(key) => key,
        Err(_) => return refuse(StatusCode::FORBIDDEN, "unauthorized"),
    };
    let verified = crate::principal::verify_with_key_for_request(
        &credential,
        crate::principal::AssertionContext {
            workspace_pin: Some((pin.workspace(), pin.grant_epoch())),
            target: &door,
            now_ms: now,
            enforce_max_age: crate::remote::c4_max_age_enabled(),
            enforce_confirm: crate::remote::c4_epoch_confirm_enabled(),
            pin_confirmed: pin.is_confirmed(),
        },
        &request,
        &entry.replay,
        Some(&verify_key),
    );
    if verified.is_err() {
        // The closed code only: a refusal sentence could name an audience or a workspace.
        return refuse(StatusCode::FORBIDDEN, "unauthorized");
    }

    // One ingress/routing row, before the call: the entry is not the decision point, so the row
    // defers and the target's own admission writes the one begin/end pair. The answer body is
    // never written anywhere here.
    let audit = crate::mcp::Audit::new(&entry.data);
    crate::ops_console::ingress_row(&audit, &target, &call).await;

    match entry
        .calls
        .forward(&route.grant, credential, mcp, &call)
        .await
    {
        Ok(answer) => Json(answer).into_response(),
        Err(refusal) => refuse(StatusCode::BAD_GATEWAY, refusal.code()),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use ed25519_dalek::{Signer, SigningKey};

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
            AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, ProofEnvelope,
            Role, ASSERTION_VERSION, PROOF_VERSION,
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
            candidates: vec![RouteCandidate::new(CandidateKind::Tcp, "127.0.0.1:9")
                .expect("a loopback candidate")],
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
    #[derive(Default)]
    struct RecordingCall {
        seen: Mutex<Vec<(String, String, Value, String)>>,
    }

    #[axum::async_trait]
    impl CallForwarder for RecordingCall {
        async fn forward(
            &self,
            route: &RouteGrantEnvelope,
            credential: PrincipalCredential,
            mcp: Value,
            call: &str,
        ) -> Result<Value, ForwardRefusal> {
            self.seen.lock().expect("the call record").push((
                route.route_grant.target.clone(),
                credential.proof.proof.target.clone(),
                mcp.clone(),
                call.to_owned(),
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
            subkey: None,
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
            directory: Arc::new(super::super::directory::DirectoryStore::new()),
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

    /// A route signed by `epoch`'s subkey for this entry calling `target`, and the root-signed
    /// certificate that chains that subkey to the pinned root.
    fn subkey_route_to(target: &str, epoch: u64) -> (RouteGrantEnvelope, SubkeyCertificate) {
        let mut grant = route_to(target);
        grant.route_grant.grant_epoch = epoch;
        let signature = hex(&subkey_signing()
            .sign(grant.canonical_message().as_bytes())
            .to_bytes());
        let certificate = summrise_protocol::sign_subkey(
            &root(),
            epoch,
            &subkey_signing().verifying_key(),
            now(),
        );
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

    #[test]
    fn the_browser_entry_flag_is_on_unless_explicitly_disabled() {
        assert!(
            p5_entry_from(None),
            "unset is the default deployment: mounted"
        );
        assert!(p5_entry_from(Some("1")));
        assert!(p5_entry_from(Some("true")));
        assert!(p5_entry_from(Some("")));
        assert!(!p5_entry_from(Some("0")), "the explicit kill switch");
    }

    #[tokio::test]
    async fn a_signed_principal_assertion_verifies_offline_at_the_entry() {
        let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(7);
        let credential = credential_for(&target_peer(), &mcp);

        let (status, answer) = request(entry, &[credential_header(&credential)], mcp.clone()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["content"], "TARGET-BODY");
        let seen = calls.seen.lock().expect("the call record");
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, target_peer());
        assert_eq!(seen[0].1, format!("mcp:{}", target_peer()));
        assert_eq!(seen[0].2, mcp);
        assert_eq!(seen[0].3, "7");
    }

    /// C4: a call whose route verified leaves its directory fact behind — the entry
    /// learns who offers `state.get` in this workspace from the signed grant, with
    /// no console in the data plane of this door.
    #[tokio::test]
    async fn a_verified_route_registers_its_target_in_the_entry_directory() {
        let (entry, _, _, _dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(11);
        let credential = credential_for(&target_peer(), &mcp);
        let (status, _) = request(entry.clone(), &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::OK);

        let service = ServiceName::parse("state.get").expect("a service name");
        let answer = entry.directory.query(&workspace(), service, 1);
        assert_eq!(answer.candidates.len(), 1, "{answer:?}");
        assert_eq!(answer.candidates[0].peer_id, target_peer());
        assert_eq!(answer.candidates[0].epoch, 1);
    }

    /// C4: with no console router leg, the directory decides only the refusal
    /// spelling — `unknown` before any offerer is known, `unavailable` once one
    /// is, because a directory fact alone never mints the signed route a dial needs.
    #[tokio::test]
    async fn the_directory_route_answers_unknown_then_unavailable_without_a_router_leg() {
        use summrise_protocol::directory::DirectoryRegistration;

        let store = Arc::new(super::super::directory::DirectoryStore::new());
        let route = DirectoryRoute {
            directory: store.clone(),
        };
        let request_value = call_request(12);
        let credential = credential_for(&target_peer(), &request_value);
        let workspace = workspace();
        let service = ServiceName::parse("state.get").expect("a service name");
        assert_eq!(
            route
                .route(RouteRequest {
                    credential: &credential,
                    service: &service,
                    workspace: &workspace,
                })
                .await,
            Err(RouteRefusal::Unknown)
        );

        let registration = DirectoryRegistration::new(
            &workspace,
            &target_peer(),
            service.clone(),
            &target_peer(),
            1,
        )
        .expect("a registration");
        assert!(store.insert(registration));

        assert_eq!(
            route
                .route(RouteRequest {
                    credential: &credential,
                    service: &service,
                    workspace: &workspace,
                })
                .await,
            Err(RouteRefusal::Unavailable)
        );
    }

    #[tokio::test]
    async fn a_cookie_or_edge_jwt_is_refused_by_the_entry() {
        let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
        for headers in [
            vec![("cookie", "session=abc".to_owned())],
            vec![("authorization", "Bearer edge-jwt".to_owned())],
            vec![
                ("cookie", "session=abc".to_owned()),
                ("authorization", "Bearer edge-jwt".to_owned()),
            ],
        ] {
            let (status, answer) = request(entry.clone(), &headers, call_request(7)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{headers:?}: {answer}");
            assert_eq!(answer, json!({ "error": "unauthorized" }));
        }
        assert!(routes.seen.lock().expect("the route record").is_empty());
        assert!(calls.seen.lock().expect("the call record").is_empty());
    }

    // -------------------------------------------------------------------------------------------
    // The epoch subkey: a route signed by the control role's revocable subkey, believed only
    // when its certificate chains to the root the entry already pins.
    // -------------------------------------------------------------------------------------------

    /// A `200` answer carrying one route and one certificate.
    fn subkey_answer(grant: &RouteGrantEnvelope, certificate: &SubkeyCertificate) -> Value {
        json!({
            "route": serde_json::to_value(grant).expect("a wire shape"),
            "subkey": certificate.to_value(),
        })
    }

    #[test]
    fn a_subkey_signed_route_is_believed_after_its_chain_verifies() {
        let (grant, certificate) = subkey_route_to(&target_peer(), 2);
        let believed =
            route_from_answer(200, &subkey_answer(&grant, &certificate), &trust(), now())
                .expect("the chain verifies");
        assert_eq!(believed.grant, grant);
        assert_eq!(believed.subkey, Some(subkey_signing().verifying_key()));
        assert_eq!(
            check_route(&believed, &trust(), &entry_peer(), now()),
            Ok(()),
            "the subkey's signature is the route's"
        );
    }

    #[test]
    fn a_broken_subkey_chain_is_the_existing_unavailable() {
        let subkey = subkey_signing().verifying_key();
        let (grant, _) = subkey_route_to(&target_peer(), 2);
        let other_root = SigningKey::from_bytes(&[0x99; 32]);
        let cases = [
            (
                "bad root signature",
                summrise_protocol::sign_subkey(&other_root, 2, &subkey, now()),
                trust(),
            ),
            (
                "revoked epoch",
                summrise_protocol::sign_subkey(&root(), 2, &subkey, now()),
                SubkeyTrust {
                    root_key: root().verifying_key(),
                    min_epoch: 3,
                },
            ),
            (
                "epoch mismatch",
                summrise_protocol::sign_subkey(&root(), 3, &subkey, now()),
                trust(),
            ),
            (
                "expired",
                summrise_protocol::sign_subkey(&root(), 2, &subkey, 0),
                trust(),
            ),
        ];
        for (label, certificate, trust) in cases {
            assert_eq!(
                route_from_answer(200, &subkey_answer(&grant, &certificate), &trust, now()),
                Err(RouteRefusal::Unavailable),
                "{label}"
            );
        }
    }

    #[test]
    fn a_subkey_signed_grant_without_its_certificate_is_not_believed() {
        let (grant, _) = subkey_route_to(&target_peer(), 2);
        let route = BelievedRoute {
            grant,
            subkey: None,
        };
        assert_eq!(
            check_route(&route, &trust(), &entry_peer(), now()),
            Err("bad_route"),
            "a subkey is never believed without the chain that names it"
        );
    }

    #[tokio::test]
    async fn a_call_dials_a_subkey_signed_route_whose_chain_verified() {
        let (grant, certificate) = subkey_route_to(&target_peer(), 2);
        let believed =
            route_from_answer(200, &subkey_answer(&grant, &certificate), &trust(), now())
                .expect("the chain verifies");
        let (entry, _, _, _) = entry_believed(Ok(believed));
        let mcp = call_request(21);
        let credential = credential_for(&target_peer(), &mcp);
        let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["content"], "TARGET-BODY");
    }

    // -------------------------------------------------------------------------------------------
    // The epoch subkey on the principal path: an assertion signed by the control role's subkey
    // is believed only when the certificate beside it chains to the root the entry pins.
    // -------------------------------------------------------------------------------------------

    /// The certificate these tests chain: epoch 1, the epoch the fixture assertion names.
    fn assertion_certificate() -> SubkeyCertificate {
        summrise_protocol::sign_subkey(&root(), 1, &subkey_signing().verifying_key(), now())
    }

    #[tokio::test]
    async fn a_subkey_signed_assertion_is_believed_after_its_chain_verifies() {
        let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(31);
        let credential = credential_signed_by(&target_peer(), &mcp, &subkey_signing());
        let (status, answer) = request(
            entry,
            &[credential_header_with_subkey(
                &credential,
                &assertion_certificate(),
            )],
            mcp,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"]["content"], "TARGET-BODY");
        assert_eq!(calls.seen.lock().expect("the call record").len(), 1);
    }

    #[tokio::test]
    async fn a_subkey_signed_assertion_without_its_certificate_is_unauthorized() {
        let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(32);
        let credential = credential_signed_by(&target_peer(), &mcp, &subkey_signing());
        let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer, json!({ "error": "unauthorized" }));
        assert!(calls.seen.lock().expect("the call record").is_empty());
    }

    #[tokio::test]
    async fn a_broken_assertion_subkey_chain_is_unauthorized() {
        let other_root = SigningKey::from_bytes(&[0x99; 32]);
        let cases = [
            (
                "bad root signature",
                summrise_protocol::sign_subkey(
                    &other_root,
                    1,
                    &subkey_signing().verifying_key(),
                    now(),
                ),
                trust(),
            ),
            (
                "revoked epoch",
                assertion_certificate(),
                SubkeyTrust {
                    root_key: root().verifying_key(),
                    min_epoch: 2,
                },
            ),
            (
                "epoch mismatch",
                summrise_protocol::sign_subkey(
                    &root(),
                    2,
                    &subkey_signing().verifying_key(),
                    now(),
                ),
                trust(),
            ),
            (
                "expired",
                summrise_protocol::sign_subkey(&root(), 1, &subkey_signing().verifying_key(), 0),
                trust(),
            ),
        ];
        for (label, certificate, trust) in cases {
            let (entry, _, calls, _dir) = entry_believed_with_trust(
                Ok(BelievedRoute {
                    grant: route_to(&target_peer()),
                    subkey: None,
                }),
                trust,
            );
            let mcp = call_request(33);
            let credential = credential_signed_by(&target_peer(), &mcp, &subkey_signing());
            let (status, answer) = request(
                entry,
                &[credential_header_with_subkey(&credential, &certificate)],
                mcp,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{label}: {answer}");
            assert_eq!(answer, json!({ "error": "unauthorized" }), "{label}");
            assert!(
                calls.seen.lock().expect("the call record").is_empty(),
                "{label}"
            );
        }
    }

    #[tokio::test]
    async fn a_malformed_subkey_member_is_malformed() {
        let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(34);
        let credential = credential_for(&target_peer(), &mcp);
        let mut value = credential.to_value();
        value["subkey"] = json!({ "epoch": 1 });
        let (status, answer) = request(
            entry,
            &[(PRINCIPAL_CREDENTIAL_HEADER, value.to_string())],
            mcp,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer, json!({ "error": "malformed" }));
        assert!(routes.seen.lock().expect("the route record").is_empty());
        assert!(calls.seen.lock().expect("the call record").is_empty());
    }

    #[tokio::test]
    async fn the_entry_never_sees_a_target_tool_result_body() {
        let (entry, _, _, dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(8);
        let credential = credential_for(&target_peer(), &mcp);
        let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["result"]["content"], "TARGET-BODY");

        // The one row the entry wrote carries the routing facts only: no result body, no mcp.
        let contents = std::fs::read_to_string(dir.join("data").join("events.jsonl"))
            .expect("the ingress row is written");
        assert!(!contents.contains("TARGET-BODY"), "{contents}");
        assert!(!contents.contains("params"), "{contents}");
    }

    #[tokio::test]
    async fn the_entry_writes_an_ingress_row_with_the_target_call_id() {
        let (entry, _, _, dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(9);
        let credential = credential_for(&target_peer(), &mcp);
        let (status, _) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::OK);

        let contents = std::fs::read_to_string(dir.join("data").join("events.jsonl"))
            .expect("the ingress row is written");
        let lines: Vec<Value> = contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect();
        assert_eq!(lines.len(), 1, "one row, no end line: {lines:?}");
        assert_eq!(lines[0]["event"], "begin");
        assert_eq!(lines[0]["tool"], "mesh.dial");
        assert_eq!(lines[0]["decision"], "defer");
        assert_eq!(lines[0]["transport"], "mesh");
        assert_eq!(lines[0]["peer"], target_peer());
        assert_eq!(lines[0]["call"], "9", "the target call id");
    }

    #[tokio::test]
    async fn a_cross_workspace_assertion_is_unknown_without_a_name_disclosure() {
        let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(10);
        let mut credential = credential_for(&target_peer(), &mcp);
        let foreign = "cd".repeat(16);
        credential.assertion.assertion.workspace = foreign.clone();

        let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer, json!({ "error": "unknown" }));
        let text = answer.to_string();
        assert!(!text.contains(&foreign), "no foreign workspace: {text}");
        assert!(!text.contains(&target_peer()), "no target id: {text}");
        assert!(routes.seen.lock().expect("the route record").is_empty());
        assert!(calls.seen.lock().expect("the call record").is_empty());
    }

    #[tokio::test]
    async fn a_route_for_another_caller_is_not_believed() {
        let mut route = route_to(&target_peer());
        route.route_grant.caller = "aa".repeat(32);
        let (entry, _, calls, _dir) = entry(Ok(route));
        let mcp = call_request(11);
        let credential = credential_for(&target_peer(), &mcp);

        let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
        assert_eq!(answer, json!({ "error": "bad_route" }));
        assert!(calls.seen.lock().expect("the call record").is_empty());
    }

    #[tokio::test]
    async fn an_unresolved_service_is_a_bare_unknown() {
        let (entry, _, calls, _dir) = entry(Err(RouteRefusal::Unknown));
        let mcp = call_request(12);
        let credential = credential_for(&target_peer(), &mcp);
        let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(answer, json!({ "error": "unknown" }));
        assert!(calls.seen.lock().expect("the call record").is_empty());
    }

    #[tokio::test]
    async fn a_proof_for_another_request_does_not_forward() {
        let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
        let mcp = call_request(13);
        // A different call, not just a different correlation id: the binding hashes method and
        // params, and `id` is deliberately not part of it.
        let other = json!({ "jsonrpc": "2.0", "id": 14, "method": "tools/list", "params": {} });
        let credential = credential_for(&target_peer(), &other);
        let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer, json!({ "error": "unauthorized" }));
        assert!(calls.seen.lock().expect("the call record").is_empty());
    }

    // -------------------------------------------------------------------------------------------
    // The router leg: the console's answer becomes the route the dialer reads.
    // -------------------------------------------------------------------------------------------

    /// One recorded console request: the bearer it saw and the JSON body.
    type Seen = Arc<Mutex<Vec<(Option<String>, Value)>>>;

    /// A console peer door on loopback answering `answer`, recording every request.
    async fn console_door(answer: (u16, Value)) -> (String, Seen) {
        use axum::extract::State;
        use axum::http::HeaderMap;

        async fn resolve(
            State((seen, answer)): State<(Seen, (u16, Value))>,
            headers: HeaderMap,
            body: Bytes,
        ) -> Response {
            let bearer = headers
                .get("authorization")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            seen.lock()
                .expect("the request record")
                .push((bearer, request));
            let status = StatusCode::from_u16(answer.0).expect("a status");
            (status, Json(answer.1.clone())).into_response()
        }

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the door's address");
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let state = (seen.clone(), answer);
        tokio::spawn(async move {
            axum::serve(
                listener,
                Router::new()
                    .route("/peer/resolve", post(resolve))
                    .with_state(state),
            )
            .await
            .expect("the console door serves");
        });
        (format!("http://{address}"), seen)
    }

    /// The console origin a channel URL names, with the HTTP scheme a request needs.
    #[test]
    fn the_console_origin_is_the_channel_origin_with_an_http_scheme() {
        assert_eq!(
            http_origin("wss://work.example/").as_deref(),
            Some("https://work.example")
        );
        assert_eq!(
            http_origin("ws://127.0.0.1:7738").as_deref(),
            Some("http://127.0.0.1:7738")
        );
        assert_eq!(
            http_origin("https://work.example/prefix/").as_deref(),
            Some("https://work.example/prefix")
        );
        for bad in ["", "ftp://work.example", "work.example", "wss://"] {
            assert_eq!(http_origin(bad), None, "{bad:?} is not a console URL");
        }
    }

    /// **FLAG OFF IS THE TYPED `UNAVAILABLE`.** A resolved peer answer without a signed route is
    /// the console saying it cannot mint one; the entry has nothing to dial and says so.
    #[test]
    fn a_console_answer_without_a_route_is_unavailable() {
        let answer = json!({ "resolution": "resolved", "device": target_peer() });
        assert_eq!(
            route_from_answer(200, &answer, &trust(), now()),
            Err(RouteRefusal::Unavailable)
        );
    }

    /// A refusal keeps its bare code: the door's policy refusal is `unknown`, everything else is
    /// the router not being reachable.
    #[test]
    fn a_console_refusal_keeps_the_bare_code() {
        let refused = json!({ "error": "workspace_policy_denied" });
        assert_eq!(
            route_from_answer(403, &refused, &trust(), now()),
            Err(RouteRefusal::Unknown)
        );
        assert_eq!(
            route_from_answer(503, &json!({ "error": "unavailable" }), &trust(), now()),
            Err(RouteRefusal::Unavailable)
        );
    }

    /// A route this build cannot read whole is no route: never a partial grant.
    #[test]
    fn a_malformed_route_is_unavailable() {
        let answer = json!({ "route": { "route_grant": { "v": 2 }, "signature": "00" } });
        assert_eq!(
            route_from_answer(200, &answer, &trust(), now()),
            Err(RouteRefusal::Unavailable)
        );
    }

    /// **THE CONSOLE'S SIGNED ROUTE IS THE ROUTE THE DIALER READS.** One POST, the service the call
    /// names and this node's own bearer - never the browser's credential or workspace.
    #[tokio::test]
    async fn a_console_answer_with_a_signed_grant_is_consumed_as_a_route() {
        let grant = route_to(&target_peer());
        let (origin, seen) = console_door((
            200,
            json!({
                "resolution": "resolved",
                "device": target_peer(),
                "route": serde_json::to_value(&grant).expect("a wire shape"),
            }),
        ))
        .await;
        let routes = ConsoleRoute {
            origin,
            token: "srm_test".to_owned(),
            client: reqwest::Client::new(),
            subkey: trust(),
        };
        let service = ServiceName::parse("state.get").expect("a service name");
        let credential = credential_for(&target_peer(), &call_request(1));

        let route = routes
            .route(RouteRequest {
                credential: &credential,
                service: &service,
                workspace: &workspace(),
            })
            .await
            .expect("a signed route");
        assert_eq!(route.grant.route_grant.target, target_peer());
        assert_eq!(route.grant.signature, grant.signature);

        let seen = seen.lock().expect("the request record");
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0.as_deref(), Some("Bearer srm_test"));
        assert_eq!(seen[0].1, json!({ "service": "state.get" }));
        let body = seen[0].1.to_string();
        assert!(
            !body.contains(&workspace()),
            "the browser's workspace never leaves the entry: {body}"
        );
        assert!(
            !body.contains("proof"),
            "the browser's credential never leaves the entry: {body}"
        );
    }
}
