//! The console's HTTP surface, driven in-process: no socket is bound for the HTTP routes and every
//! temporary file lives under this test binary's own directory. The device channel is a real
//! WebSocket, so those tests bind an ephemeral loopback listener and drive it with a fake device.

use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use summrise_console::{AccessConfig, Config, Console, LoginCode, OpsPolicy, ACCESS_HEADER};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message as WsMessage};
use tower::ServiceExt;

const OPERATOR_TOKEN: [u8; 32] = [0x11; 32];
const GRANT_SEED: [u8; 32] = [0x22; 32];

/// The throwaway Access team the unit tests under `src/access.rs` already use: this file signs its
/// own assertions with the same fixture key, so a page test meets the verifier the deployment runs.
const ACCESS_AUDIENCE: &str = "test-audience-tag";
const ACCESS_ISSUER: &str = "https://test-team.cloudflareaccess.com";
const ACCESS_KEY_PEM: &str = include_str!("fixtures/access-test-key.pem");
const ACCESS_JWKS: &str = include_str!("fixtures/access-test-jwks.json");
const START_MS: u64 = 1_000_000;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const MINUTE_MS: u64 = 60 * 1000;
const ENROLLMENT_TTL_MS: u64 = 15 * MINUTE_MS;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A uniquely named directory under the system temp directory, removed when dropped.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "summrise-console-test-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the test directory is creatable");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct Fixture {
    _dir: TempDir,
    config: Config,
    console: Console,
    clock: Arc<AtomicU64>,
}

impl Fixture {
    fn new(label: &str) -> Self {
        Self::with_options(label, Duration::from_secs(30), None)
    }

    /// A console whose `/mcp` wait is short enough for a test to observe the timeout.
    fn with_timeout(label: &str, mcp_timeout: Duration) -> Self {
        Self::with_options(label, mcp_timeout, None)
    }

    /// A console whose audit rotates after a few lines instead of 8 MiB.
    fn with_audit_cap(label: &str, audit_max_bytes: u64) -> Self {
        Self::with_options(label, Duration::from_secs(30), Some(audit_max_bytes))
    }

    fn with_options(label: &str, mcp_timeout: Duration, audit_max_bytes: Option<u64>) -> Self {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");

        let token_file = dir.join("operator.token");
        write_key(&token_file, &OPERATOR_TOKEN);
        let grant_key_file = dir.join("grant.key");
        write_key(&grant_key_file, &GRANT_SEED);

        let config = Config {
            operator_token_file: token_file,
            grant_key_file,
            data,
            bind: std::net::Ipv4Addr::LOCALHOST.into(),
            port: 0,
            version: env!("CARGO_PKG_VERSION").to_owned(),
            entry_listener: false,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: None,
            ops_device_token_file: None,
            ops_frame_device: None,
        };
        let clock = Arc::new(AtomicU64::new(START_MS));
        let reader = clock.clone();
        let console = match audit_max_bytes {
            Some(cap) => Console::load_with_clock_timeout_and_audit_cap(
                &config,
                move || reader.load(Ordering::Relaxed),
                mcp_timeout,
                cap,
            ),
            None => Console::load_with_clock_and_timeout(
                &config,
                move || reader.load(Ordering::Relaxed),
                mcp_timeout,
            ),
        }
        .expect("the fixture console loads");
        Self {
            _dir: dir,
            console,
            clock,
            config,
        }
    }

    /// A console with a mesh broker configured: the readiness route's live case.
    fn with_mesh_broker(label: &str, broker: &str) -> Self {
        let mut fixture = Self::new(label);
        let mut config = fixture.config.clone();
        config.mesh_broker = Some(broker.to_owned());
        let reader = fixture.clock.clone();
        fixture.console = Console::load_with_clock(&config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads with the broker");
        fixture.config = config;
        fixture
    }

    /// A console with Cloudflare Access configured the way the deployment has it: three facts and a
    /// pinned JWKS on disk. The key that signs the tests' assertions is the one the JWKS names.
    fn with_access(label: &str) -> Self {
        let mut fixture = Self::new(label);
        let jwks = fixture._dir.join("access-jwks.json");
        fs::write(&jwks, ACCESS_JWKS).expect("the pinned JWKS is written");
        let mut config = fixture.config.clone();
        config.access = Some(AccessConfig {
            jwks,
            audience: ACCESS_AUDIENCE.to_owned(),
            issuer: ACCESS_ISSUER.to_owned(),
        });
        let reader = fixture.clock.clone();
        fixture.console = Console::load_with_clock(&config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads with Access");
        fixture.config = config;
        fixture
    }

    /// A console that believes one reverse proxy's `X-Forwarded-User`: the tailnet deployment.
    fn with_trusted_proxy(label: &str, proxy: Ipv4Addr) -> Self {
        let mut fixture = Self::new(label);
        let mut config = fixture.config.clone();
        config.trusted_proxy = Some(proxy.into());
        let reader = fixture.clock.clone();
        fixture.console = Console::load_with_clock(&config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads with the trusted proxy");
        fixture.config = config;
        fixture
    }

    fn app(&self) -> Router {
        self.console.router()
    }

    fn now_ms(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    fn advance_ms(&self, milliseconds: u64) {
        self.clock.fetch_add(milliseconds, Ordering::Relaxed);
    }

    /// Reload from the same files with the same injected clock: a restart must not move time.
    fn restart(&self) -> Console {
        let reader = self.clock.clone();
        Console::load_with_clock(&self.config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads from its own files")
    }

    async fn authenticate(&self) -> String {
        authenticate_on(&self.console).await
    }

    /// A real member session: mint a join code as the admin, then spend it on `/join`.
    async fn member_session(&self) -> String {
        let admin = self.authenticate().await;
        let (status, body) = send(
            self.app(),
            post_json_bearer("/members/join-codes", &admin, json!({ "role": "member" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "join code: {body}");
        let code = body["code"].as_str().expect("a join code").to_owned();
        let (status, body) = send(self.app(), post_json("/join", json!({ "code": code }))).await;
        assert_eq!(status, StatusCode::OK, "join: {body}");
        body["token"]
            .as_str()
            .expect("a member session token")
            .to_owned()
    }

    /// `POST /enroll`, asserting the operator session is enough and returning the code.
    async fn enroll(&self, session: &str) -> (String, u64) {
        let (status, body) =
            send(self.app(), post_json_bearer("/enroll", session, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "enrollment: {body}");
        let code = body["code"]
            .as_str()
            .expect("an enrollment code is a string")
            .to_owned();
        let expires_at_ms = body["expires_at_ms"]
            .as_u64()
            .expect("an enrollment code has an expiry");
        (code, expires_at_ms)
    }

    /// Register a device end to end: operator session, one-time code, signed registration.
    async fn register(&self, key: &SigningKey) -> (String, String) {
        let session = self.authenticate().await;
        let (code, _) = self.enroll(&session).await;
        let (status, body) = self.register_with_code(key, &code, self.now_ms()).await;
        assert_eq!(status, StatusCode::OK, "registration: {body}");
        let id = body["id"].as_str().expect("an id").to_owned();
        let token = body["token"].as_str().expect("a device token").to_owned();
        (id, token)
    }

    async fn register_with_code(
        &self,
        key: &SigningKey,
        code: &str,
        ts_ms: u64,
    ) -> (StatusCode, Value) {
        send(
            self.app(),
            post_json("/devices", registration_body(key, code, ts_ms)),
        )
        .await
    }

    async fn create_grant(&self, session: &str, device_id: &str, expires_in_s: u64) -> Value {
        self.create_grant_with_tools(session, device_id, &["files.read"], expires_in_s)
            .await
    }

    async fn create_grant_with_tools(
        &self,
        session: &str,
        device_id: &str,
        tools: &[&str],
        expires_in_s: u64,
    ) -> Value {
        self.create_grant_with_flag(session, device_id, tools, expires_in_s, false)
            .await
    }

    async fn create_grant_with_flag(
        &self,
        session: &str,
        device_id: &str,
        tools: &[&str],
        expires_in_s: u64,
        allow_destructive: bool,
    ) -> Value {
        let (status, body) = send(
            self.app(),
            post_json_bearer(
                "/grants",
                session,
                json!({
                    "device_id": device_id,
                    "tools": tools,
                    "expires_in_s": expires_in_s,
                    "allow_destructive": allow_destructive,
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "grant: {body}");
        body
    }

    /// `POST /tokens`: the operator's permanent-token mint, with every field named.
    async fn create_token(
        &self,
        session: &str,
        device_id: &str,
        name: &str,
        tools: &[&str],
        allow_destructive: bool,
    ) -> (StatusCode, Value) {
        self.create_token_with_expiry(session, device_id, name, tools, allow_destructive, None)
            .await
    }

    /// `POST /tokens` with an explicit lifetime, or with the field absent entirely when `None`:
    /// permanence is the body's silence, not a sentinel.
    async fn create_token_with_expiry(
        &self,
        session: &str,
        device_id: &str,
        name: &str,
        tools: &[&str],
        allow_destructive: bool,
        expires_in_s: Option<u64>,
    ) -> (StatusCode, Value) {
        let mut body = json!({
            "name": name,
            "device_id": device_id,
            "tools": tools,
            "allow_destructive": allow_destructive,
        });
        if let Some(seconds) = expires_in_s {
            body["expires_in_s"] = json!(seconds);
        }
        send(self.app(), post_json_bearer("/tokens", session, body)).await
    }

    /// `POST /tokens` for one aggregate token: an explicit device list, no single device.
    async fn create_aggregate_token(
        &self,
        session: &str,
        name: &str,
        device_ids: &[String],
        tools: &[&str],
    ) -> (StatusCode, Value) {
        send(
            self.app(),
            post_json_bearer(
                "/tokens",
                session,
                json!({
                    "name": name,
                    "device_ids": device_ids,
                    "tools": tools,
                    "allow_destructive": false,
                }),
            ),
        )
        .await
    }

    /// `POST /tokens/:id/rotate`: replace one token's secret, keeping its scope.
    async fn rotate_token(&self, session: &str, id: &str) -> (StatusCode, Value) {
        send(
            self.app(),
            post_json_bearer(&format!("/tokens/{id}/rotate"), session, json!({})),
        )
        .await
    }
}

/// The connection's peer address, exactly as axum's connect-info service inserts it before routing.
fn from_peer(request: Request<Body>, peer: Ipv4Addr) -> Request<Body> {
    let mut request = request;
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((peer, 40_000))));
    request
}

/// The header a configured reverse proxy sets after it authenticated the operator.
fn forwarded_user(request: Request<Body>, login: &str) -> Request<Body> {
    let (mut parts, body) = request.into_parts();
    parts.headers.insert(
        "x-forwarded-user",
        login.parse().expect("the login is a header value"),
    );
    Request::from_parts(parts, body)
}

fn get(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("GET").uri(uri);
    if let Some(session) = session {
        request = request.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    request.body(Body::empty()).expect("the request builds")
}

fn delete(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("DELETE").uri(uri);
    if let Some(session) = session {
        request = request.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    request.body(Body::empty()).expect("the request builds")
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("the request builds")
}

/// `POST` with an empty body, as the page's best-effort logout sends it.
fn post(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("POST").uri(uri);
    if let Some(session) = session {
        request = request.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    request.body(Body::empty()).expect("the request builds")
}

fn post_json_bearer(uri: &str, session: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::from(body.to_string()))
        .expect("the request builds")
}

async fn authenticate_on(console: &Console) -> String {
    let (status, body) = send(
        console.router(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the fixture token must authenticate"
    );
    body["token"].as_str().expect("a session token").to_owned()
}

async fn send(app: Router, request: Request<Body>) -> (StatusCode, Value) {
    let (status, _headers, value) = send_with_headers(app, request).await;
    (status, value)
}

/// [`send`] with the response headers, for the one refusal that carries `Retry-After`.
async fn send_with_headers(
    app: Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Value) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("the body is readable");
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("the body is JSON")
    };
    (status, headers, value)
}

/// How large a response this suite will read.
///
/// **A PRODUCT THAT GREW PAST ITS OWN TEST.** The bound was 1 MiB, chosen when the embedded page was
/// well under it; the page passed 1,047,739 bytes at the join item and the three tests that read the
/// HTML began failing on `LengthLimitError` — a green product and a red suite, with nothing wrong
/// but the reader. The ceiling is the page's own order of magnitude, not a byte budget the product
/// enforces: a response larger than this is a page nobody could ship, not a page that got a feature.
const BODY_LIMIT: usize = 8 << 20;

/// [`send_with_headers`] for a response that is not JSON: the operator page is HTML.
async fn send_text(
    app: Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .expect("the body is readable");
    (
        status,
        headers,
        String::from_utf8(bytes.to_vec()).expect("the page is UTF-8"),
    )
}

fn fixture_config(dir: &TempDir, token: Option<&Path>, grant_key: Option<&Path>) -> Config {
    Config {
        operator_token_file: token
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dir.join("operator.token")),
        grant_key_file: grant_key
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dir.join("grant.key")),
        data: dir.join("data"),
        bind: std::net::Ipv4Addr::LOCALHOST.into(),
        port: 0,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        entry_listener: false,
        access: None,
        trusted_proxy: None,
        ops_policy: OpsPolicy::default(),
        mesh_broker: None,
        mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
        ops_frame_upstream: None,
        ops_device_token_file: None,
        ops_frame_device: None,
    }
}

fn write_key(path: &Path, bytes: &[u8; 32]) {
    fs::write(path, format!("{}\n", hex(bytes))).expect("the key file is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .expect("the test key is private");
    }
}

fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public_hex(key: &SigningKey) -> String {
    hex(&key.verifying_key().to_bytes())
}

/// The exact body a device sends to register: a code, its clock, and a signature over
/// `register\n{id}\n{code}\n{ts_ms}`.
fn registration_body(key: &SigningKey, code: &str, ts_ms: u64) -> Value {
    let id = public_hex(key);
    registration_body_signed_by(key, &id, code, ts_ms)
}

fn registration_body_signed_by(signer: &SigningKey, id: &str, code: &str, ts_ms: u64) -> Value {
    let message = format!("register\n{id}\n{code}\n{ts_ms}");
    json!({
        "id": id,
        "public_key": public_hex(signer),
        "code": code,
        "ts_ms": ts_ms,
        "signature": hex(&signer.sign(message.as_bytes()).to_bytes()),
    })
}

#[tokio::test]
async fn a_wrong_operator_token_is_401() {
    let fixture = Fixture::new("wrong-token");

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json("/auth", json!({ "token": "00".repeat(32) })),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        !headers.contains_key(header::WWW_AUTHENTICATE),
        "the sign-in form is not a bearer door; a challenge would name a scheme it does not take"
    );
    assert_eq!(body["error"], json!("unauthorized"));
    let message = body["message"]
        .as_str()
        .expect("a refused sign-in says what to type");
    assert!(message.contains("that token was not accepted"), "{message}");
    assert!(
        message.contains("64 hex characters") && message.contains("--operator-token-file"),
        "the sentence names the value and where it lives: {message}"
    );
}

#[tokio::test]
async fn the_operator_token_yields_a_session_that_expires_in_a_month() {
    let fixture = Fixture::new("right-token");

    let (status, body) = send(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    let session = body["token"].as_str().expect("a session token");
    assert_eq!(session.len(), 64, "a session token is 32 bytes of hex");
    assert_ne!(session, hex(&OPERATOR_TOKEN), "a session is not the secret");
    assert_eq!(body["expires_at_ms"], json!(START_MS + 30 * DAY_MS));
}

#[tokio::test]
async fn an_expired_session_is_401() {
    let fixture = Fixture::new("expired-session");
    let session = fixture.authenticate().await;

    let (status, _) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the session starts out valid");

    fixture.advance_ms(30 * DAY_MS);
    let (status, body) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn operator_routes_refuse_a_missing_or_malformed_session() {
    let fixture = Fixture::new("no-session");

    let (status, _) = send(fixture.app(), get("/fleet", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(fixture.app(), get("/fleet", Some("not-a-token"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = send(fixture.app(), get("/fleet", Some(&"ab".repeat(32)))).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a well-formed token that was never issued is not a session"
    );
}

#[tokio::test]
async fn logout_ends_only_the_session_that_presented_its_token() {
    let fixture = Fixture::new("logout-one-session");
    let first = fixture.authenticate().await;
    let second = fixture.authenticate().await;
    assert_ne!(first, second, "two sign-ins are two sessions");

    let (status, body) = send(fixture.app(), post("/logout", Some(&first))).await;
    assert_eq!(status, StatusCode::OK);
    // The console cookie is ours; without Access there is no edge session to end, and the answer
    // says so instead of inventing a URL.
    assert!(body["access_logout"].is_null(), "{body}");

    let (status, body) = send(fixture.app(), get("/fleet", Some(&first))).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the logged-out token is gone"
    );
    assert_eq!(body, json!({ "error": "unauthorized" }));

    // A second logout is 401 because the extractor refuses the token: it was removed from the
    // in-memory list, not merely marked. A flag would answer 204 again here.
    let (status, _) = send(fixture.app(), post("/logout", Some(&first))).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the session left the list"
    );

    let (status, _) = send(fixture.app(), get("/fleet", Some(&second))).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the other operator session still works"
    );
}

#[tokio::test]
async fn logout_without_a_session_is_401() {
    let fixture = Fixture::new("logout-no-session");

    let (status, body) = send(fixture.app(), post("/logout", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));

    let (status, _) = send(fixture.app(), post("/logout", Some("not-a-token"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn enrollment_requires_an_operator_session() {
    let fixture = Fixture::new("enroll-no-session");

    let (status, body) = send(fixture.app(), post_json("/enroll", json!({}))).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn enrollment_status_requires_an_operator_session() {
    let fixture = Fixture::new("enroll-status-no-session");

    let (status, body) = send(fixture.app(), get("/enroll/status", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[cfg(unix)]
fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .expect("the file exists")
        .permissions()
        .mode()
        & 0o777
}

#[tokio::test]
async fn enrollment_codes_are_stored_hashed_and_never_in_cleartext() {
    let fixture = Fixture::new("codes-hashed");
    let session = fixture.authenticate().await;
    let (code, expires_at_ms) = fixture.enroll(&session).await;

    let on_disk = fs::read_to_string(fixture.config.data.join("codes.json"))
        .expect("the codes file is readable");
    assert!(
        !on_disk.contains(&code),
        "the issued code must not be persisted: {on_disk}"
    );
    let digest = sha2::Sha256::digest(code.as_bytes());
    assert!(
        on_disk.contains(&hex(&digest)),
        "the file stores sha256(code) as its key: {on_disk}"
    );
    assert!(
        on_disk.contains(&format!("\"expires_at_ms\":{expires_at_ms}")),
        "the expiry stays alongside the hash: {on_disk}"
    );

    // A restart re-reads the hash, not the code, and the code still spends exactly once.
    let restarted = fixture.restart();
    let (status, body) = send(
        restarted.router(),
        post_json(
            "/devices",
            registration_body(&signing_key(0x87), &code, fixture.now_ms()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "registration: {body}");
}

#[cfg(unix)]
#[tokio::test]
async fn the_registry_and_enrollment_file_are_written_mode_0600() {
    let fixture = Fixture::new("private-files");
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;
    fixture.register(&signing_key(0x88)).await;

    for name in ["codes.json", "devices.json"] {
        let path = fixture.config.data.join(name);
        assert_eq!(
            mode_of(&path),
            0o600,
            "{name} holds a credential-grade secret and must not be readable by others"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_world_readable_codes_file_is_refused_at_startup() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-codes");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let codes = data.join("codes.json");
    fs::write(&codes, "[]").expect("the codes fixture is written");
    fs::set_permissions(&codes, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable codes file must not start");
    let message = error.to_string();

    assert!(
        message.contains(&codes.display().to_string()) && message.contains("0600"),
        "the error names the file and the required mode: {message}"
    );
}

#[cfg(unix)]
#[test]
fn a_world_readable_registry_is_refused_at_startup() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-registry");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let registry = data.join("devices.json");
    fs::write(&registry, "[]").expect("the registry fixture is written");
    fs::set_permissions(&registry, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable registry must not start");
    let message = error.to_string();

    assert!(
        message.contains(&registry.display().to_string()) && message.contains("0600"),
        "the error names the file and the required mode: {message}"
    );
}

#[cfg(unix)]
#[test]
fn an_operator_token_readable_by_others_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-operator-token");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    fs::set_permissions(&token, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable operator token must not start");
    let message = error.to_string();

    assert!(
        message.contains("--operator-token-file")
            && message.contains(&token.display().to_string())
            && message.contains("0600"),
        "the error names the flag, the file and the required mode: {message}"
    );
}

#[cfg(unix)]
#[test]
fn a_new_data_directory_is_created_mode_0700() {
    let dir = TempDir::new("private-data-dir");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    let config = fixture_config(&dir, None, None);

    Console::load(&config).expect("the console creates its data directory");

    assert_eq!(
        mode_of(&config.data),
        0o700,
        "the directory that holds the registry and codes is not world-readable"
    );
}

#[test]
fn a_missing_operator_token_file_is_a_startup_error_naming_the_flag() {
    let dir = TempDir::new("missing-token");
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let missing = dir.join("does-not-exist");
    let config = fixture_config(&dir, Some(&missing), None);

    let error = Console::load(&config)
        .err()
        .expect("a missing token file must not start");
    let message = error.to_string();

    assert!(
        message.contains("--operator-token-file"),
        "the error names the flag: {message}"
    );
    assert!(
        message.contains(&missing.display().to_string()),
        "the error names the path: {message}"
    );
}

#[test]
fn a_missing_grant_key_file_is_a_startup_error_naming_the_flag() {
    let dir = TempDir::new("missing-grant-key");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let missing = dir.join("does-not-exist");
    let config = fixture_config(&dir, None, Some(&missing));

    let error = Console::load(&config)
        .err()
        .expect("a missing grant key must not start");
    let message = error.to_string();

    assert!(
        message.contains("--grant-key-file"),
        "the error names the flag: {message}"
    );
}

#[cfg(unix)]
#[test]
fn a_grant_key_file_that_is_readable_by_others_is_refused() {
    use std::os::unix::fs::PermissionsExt;

    let dir = TempDir::new("world-readable-grant-key");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::set_permissions(&grant_key, fs::Permissions::from_mode(0o644))
        .expect("the test can loosen the mode");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a world-readable grant key must not start");
    let message = error.to_string();

    assert!(
        message.contains("--grant-key-file") && message.contains("0600"),
        "the error names the flag and the required mode: {message}"
    );
}

#[test]
fn a_malformed_operator_token_file_is_a_startup_error_naming_the_flag() {
    let dir = TempDir::new("bad-token");
    let token = dir.join("operator.token");
    fs::write(&token, "not hex\n").expect("the token fixture is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&token, fs::Permissions::from_mode(0o600))
            .expect("the malformed fixture is still private");
    }
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let config = fixture_config(&dir, None, None);

    let error = Console::load(&config)
        .err()
        .expect("a malformed token must not start");

    assert!(
        error.to_string().contains("--operator-token-file"),
        "the error names the flag: {error}"
    );
}

#[test]
fn the_grant_key_file_stays_parseable_after_a_restart() {
    let dir = TempDir::new("grant-key-reload");
    let token = dir.join("operator.token");
    write_key(&token, &OPERATOR_TOKEN);
    let grant_key = dir.join("grant.key");
    write_key(&grant_key, &GRANT_SEED);
    fs::create_dir_all(dir.join("data")).expect("the data directory is creatable");
    let config = fixture_config(&dir, None, None);

    Console::load(&config).expect("the fixture key loads on the first start");
    Console::load(&config).expect("the same key loads on a restart");
}

#[tokio::test]
async fn enrollment_codes_are_random_and_expire_after_fifteen_minutes() {
    let fixture = Fixture::new("enroll");
    let session = fixture.authenticate().await;

    let (code, expires_at_ms) = fixture.enroll(&session).await;
    assert_eq!(code.len(), 64, "an enrollment code is 32 bytes of hex");
    assert!(
        code.chars().all(|character| character.is_ascii_hexdigit()),
        "an enrollment code is hex: {code}"
    );
    assert_eq!(expires_at_ms, START_MS + ENROLLMENT_TTL_MS);

    let (other, _) = fixture.enroll(&session).await;
    assert_ne!(code, other, "every enrollment code is fresh randomness");

    fixture.advance_ms(ENROLLMENT_TTL_MS);
    let key = signing_key(0x80);
    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));
}

#[tokio::test]
async fn at_most_sixteen_enrollment_codes_are_outstanding() {
    let fixture = Fixture::new("enroll-cap");
    let session = fixture.authenticate().await;

    for _ in 0..16 {
        fixture.enroll(&session).await;
    }

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], json!("too_many_codes"));

    fixture.advance_ms(ENROLLMENT_TTL_MS);
    let (status, _) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "expired codes stop counting toward the cap"
    );
}

#[tokio::test]
async fn enrollment_success_keeps_the_code_and_adds_outstanding_metadata() {
    let fixture = Fixture::new("enroll-success-metadata");
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "enrollment: {body}");
    let code = body["code"]
        .as_str()
        .expect("the successful response still carries the one-time code");
    assert_eq!(code.len(), 64, "the code is still 32 bytes of hex");
    assert!(
        code.chars().all(|character| character.is_ascii_hexdigit()),
        "the code is still hex: {code}"
    );
    let expires_at_ms = START_MS + ENROLLMENT_TTL_MS;
    let mut expected = json!({
        "expires_at_ms": expires_at_ms,
        "outstanding_codes": 1,
        "earliest_expires_at_ms": expires_at_ms,
    });
    expected["code"] = json!(code);
    assert_eq!(
        body, expected,
        "the response adds only count and earliest expiry; it never adds a hash"
    );
}

#[tokio::test]
async fn enrollment_status_ignores_expired_codes_and_decrements_after_consumption() {
    let fixture = Fixture::new("enroll-status-live");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({ "outstanding_codes": 0, "earliest_expires_at_ms": null }),
        "an empty status has exactly two non-secret fields"
    );

    let (first, first_expiry) = fixture.enroll(&session).await;
    fixture.advance_ms(1_000);
    let (_second, second_expiry) = fixture.enroll(&session).await;
    assert_eq!(first_expiry, START_MS + ENROLLMENT_TTL_MS);
    assert_eq!(second_expiry, START_MS + 1_000 + ENROLLMENT_TTL_MS);

    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({
            "outstanding_codes": 2,
            "earliest_expires_at_ms": first_expiry,
        }),
        "status names the earliest live code without exposing either code or hash"
    );

    let (status, _) = fixture
        .register_with_code(&signing_key(0x85), &first, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::OK, "the first code is consumed");
    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({
            "outstanding_codes": 1,
            "earliest_expires_at_ms": second_expiry,
        }),
        "spending one code frees exactly one slot"
    );

    fixture.advance_ms(second_expiry - fixture.now_ms());
    let (status, body) = send(fixture.app(), get("/enroll/status", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "status: {body}");
    assert_eq!(
        body,
        json!({ "outstanding_codes": 0, "earliest_expires_at_ms": null }),
        "a code at its exact expiry no longer holds a slot"
    );
}

#[tokio::test]
async fn enrollment_cap_refusal_carries_recovery_metadata_and_a_matching_retry_after() {
    let fixture = Fixture::new("enroll-cap-metadata");
    let session = fixture.authenticate().await;

    for _ in 0..16 {
        fixture.enroll(&session).await;
    }

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"], json!("too_many_codes"));
    let message = body["message"]
        .as_str()
        .expect("the cap refusal explains how to recover");
    assert!(message.contains("16 pairing codes"), "{message}");
    assert!(message.contains("next one frees"), "{message}");
    assert!(
        message.contains("sooner if a machine spends one"),
        "{message}"
    );
    let earliest_expiry = START_MS + ENROLLMENT_TTL_MS;
    assert_eq!(
        body,
        json!({
            "error": "too_many_codes",
            "message": message,
            "retry_after_ms": ENROLLMENT_TTL_MS,
            "outstanding_codes": 16,
            "earliest_expires_at_ms": earliest_expiry,
        }),
        "the refusal adds only recovery metadata, never a code or hash"
    );
    assert_eq!(
        headers
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("900"),
        "the HTTP header advertises the same wait in whole seconds"
    );

    fixture.advance_ms(ENROLLMENT_TTL_MS);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/enroll", &session, json!({})),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the expired codes stop counting at their exact expiry: {body}"
    );
    assert_eq!(body["outstanding_codes"], json!(1));
    assert_eq!(
        body["earliest_expires_at_ms"],
        json!(START_MS + 2 * ENROLLMENT_TTL_MS)
    );
}

#[tokio::test]
async fn a_spent_enrollment_code_is_refused_and_does_not_survive_a_restart() {
    let fixture = Fixture::new("spent-code");
    let key = signing_key(0x81);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (unspent, _) = fixture.enroll(&session).await;

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::OK);
    let token = body["token"].as_str().expect("a device token").to_owned();
    assert_eq!(token.len(), 64, "a device token is 32 bytes of hex");
    let on_disk = fs::read_to_string(fixture.config.data.join("devices.json"))
        .expect("the registry is readable");
    assert!(
        on_disk.contains("token_hash"),
        "the registry stores the token's hash: {on_disk}"
    );
    assert!(
        !on_disk.contains(&token),
        "the registry never stores the device token itself"
    );

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));

    let restarted = fixture.restart();
    let (status, body) = send(
        restarted.router(),
        post_json("/devices", registration_body(&key, &code, fixture.now_ms())),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a restart must not resurrect a spent code"
    );
    assert_eq!(body["error"], json!("unknown_code"));

    let (status, _) = send(
        restarted.router(),
        post_json(
            "/devices",
            registration_body(&signing_key(0x86), &unspent, fixture.now_ms()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "an unspent code survives a restart");
}

#[tokio::test]
async fn a_registration_with_an_unknown_code_is_403() {
    let fixture = Fixture::new("unknown-code");
    let key = signing_key(0x82);

    let (status, body) = fixture
        .register_with_code(&key, &"cd".repeat(32), fixture.now_ms())
        .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));
}

#[tokio::test]
async fn a_registration_timestamp_outside_five_minutes_is_refused() {
    let fixture = Fixture::new("stale-timestamp");
    let key = signing_key(0x83);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let now = fixture.now_ms();

    for ts_ms in [now + 5 * MINUTE_MS + 1, now - 5 * MINUTE_MS - 1] {
        let (status, body) = fixture.register_with_code(&key, &code, ts_ms).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "ts_ms={ts_ms} must be outside the ±5 min window"
        );
        assert_eq!(body["error"], json!("stale_timestamp"));
    }

    // The refused attempts must not have spent the code.
    let (status, _) = fixture
        .register_with_code(&key, &code, now + 5 * MINUTE_MS)
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "exactly five minutes of skew is inside the window"
    );
}

#[tokio::test]
async fn a_registration_signature_from_another_key_is_refused() {
    let fixture = Fixture::new("wrong-signature");
    let key = signing_key(0x84);
    let impostor = signing_key(0x85);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let now = fixture.now_ms();
    let id = public_hex(&key);

    let body = registration_body_signed_by(&impostor, &id, &code, now);
    // The public key is the device's; only the signature comes from the impostor.
    let mut body = body;
    body["public_key"] = json!(id);
    let (status, response) = send(fixture.app(), post_json("/devices", body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(response["error"], json!("bad_signature"));

    let (status, _) = fixture.register_with_code(&key, &code, now).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a refused signature must not spend the code"
    );
}

#[tokio::test]
async fn a_device_registers_under_its_own_public_key() {
    let fixture = Fixture::new("register");
    let key = signing_key(0x33);
    let public_key = public_hex(&key);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["id"], json!(public_key));
    assert_eq!(body["public_key"], json!(public_key));
    assert_eq!(body["registered_at_ms"], json!(START_MS));
    assert_eq!(body["last_seen_ms"], json!(START_MS));
    assert_eq!(
        body["token"].as_str().expect("a device token").len(),
        64,
        "registration returns the device token once"
    );

    let (status, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("a list").len(), 1);
    assert_eq!(list[0]["id"], json!(public_key));
    assert_eq!(list[0]["last_seen_ms"], json!(START_MS));
    assert!(
        list[0].get("token").is_none() && list[0].get("token_hash").is_none(),
        "the token and its hash never leave the registry: {list}"
    );
}

#[tokio::test]
async fn re_registering_updates_last_seen_and_keeps_registered_at() {
    let fixture = Fixture::new("re-register");
    let key = signing_key(0x44);

    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (status, _) = fixture.register_with_code(&key, &code, START_MS).await;
    assert_eq!(status, StatusCode::OK);

    fixture.advance_ms(5_000);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["registered_at_ms"], json!(START_MS));
    assert_eq!(body["last_seen_ms"], json!(START_MS + 5_000));

    let (_, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(
        list.as_array().expect("a list").len(),
        1,
        "no duplicate entry"
    );
}

/// **THE FLEET COMPARES THE WORK, NOT ONLY THE PRESENCE.** Each row carries the AI's calls in the
/// local calendar day, by the same rule the hub's day line and Activity's header use:
/// `caller: "client"`, or no caller with a token; never the console's own read, a failed poll, a
/// channel boundary, or an unattributed line. The counts come from the day read `/audit/day`
/// serves, so a route the page polls cannot pay two rules for one day.
#[tokio::test]
async fn the_fleet_states_each_machines_day_from_the_days_read() {
    let fixture = Fixture::new("fleet-day");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let beta = register_fixture_device(&fixture, &signing_key(0xb2)).await;
    let gamma = register_fixture_device(&fixture, &signing_key(0xc3)).await;
    let delta = register_fixture_device(&fixture, &signing_key(0xd4)).await;
    let token = "ab".repeat(32);

    // The file's first line is exactly local midnight: the day is whole, not a `since` read.
    let midnight = json!({
        "ts_ms": local_midnight(START_MS), "kind": "mcp", "device_id": gamma,
        "status": 200, "tool": "terminal.list", "caller": "console",
    });

    // One line of each kind the rule has to tell apart. Alpha gets the mixed window; beta's two
    // calls are a plain client's; gamma has only the console's read; delta has no line at all.
    let lines = vec![
        midnight,
        json!({
            "ts_ms": 900, "kind": "mcp", "device_id": alpha, "status": 200,
            "tool": "files.read", "caller": "client",
        }),
        json!({
            "ts_ms": 800, "kind": "mcp", "device_id": alpha, "status": 424,
            "tool": "runs.exec", "caller": "client",
        }),
        // No caller + a token is a client call from before the field, and this one failed inside
        // an HTTP 200 (the device's own JSON-RPC error).
        json!({
            "ts_ms": 700, "kind": "mcp", "device_id": alpha, "status": 200,
            "tool": "files.write", "token_id": token, "detail": "jsonrpc error -32002",
        }),
        // The console's own read, unattributed line, failed poll and boundary are not work.
        json!({
            "ts_ms": 600, "kind": "mcp", "device_id": alpha, "status": 500,
            "tool": "terminal.list", "caller": "console",
        }),
        json!({
            "ts_ms": 550, "kind": "mcp", "device_id": alpha, "status": 200,
            "tool": "files.list",
        }),
        json!({
            "ts_ms": 500, "kind": "poll", "device_id": alpha, "status": 502,
            "detail": "device offline",
        }),
        json!({
            "ts_ms": 450, "kind": "device", "device_id": alpha, "status": 200,
            "tool": "device.left", "caller": "console",
        }),
        json!({
            "ts_ms": 400, "kind": "mcp", "device_id": beta, "status": 200,
            "tool": "files.read", "caller": "client",
        }),
        json!({
            "ts_ms": 350, "kind": "mcp", "device_id": beta, "status": 200,
            "tool": "files.read", "caller": "client",
        }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let rows = fleet.as_array().expect("a list");
    assert_eq!(rows.len(), 4, "one row per registered machine: {fleet}");
    let row = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == json!(id))
            .unwrap_or_else(|| panic!("{id} is a row: {fleet}"))
    };

    assert_eq!(
        row(&alpha)["today"],
        json!({ "client_calls": 3, "failed": 2 }),
        "two `client` calls and the proven token call, two of them failed: {fleet}"
    );
    assert_eq!(
        row(&beta)["today"],
        json!({ "client_calls": 2, "failed": 0 }),
        "the failed half is a count, not a sentence, at the route: {fleet}"
    );
    assert_eq!(
        row(&gamma)["today"],
        json!({ "client_calls": 0, "failed": 0 }),
        "a machine the window holds only console reads for has a day of zero calls: {fleet}"
    );
    assert!(
        row(&delta).get("today").is_none(),
        "a machine with no line in the window serves no day rather than a zero: {fleet}"
    );
    for id in [&alpha, &beta, &gamma] {
        assert!(
            row(id)["today"]["client_calls"].is_u64() && row(id)["today"]["failed"].is_u64(),
            "a present day always carries both numbers: {fleet}"
        );
    }

    // The hub's day is the same read under the same rule: `/audit/day` is what the page's header
    // counts, and the fleet's `today` is one row of it.
    let (status, day) = send(
        fixture.app(),
        get(&format!("/audit/day?device={alpha}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        day["client_calls"],
        row(&alpha)["today"]["client_calls"],
        "the row's calls and the day route are one read: {day}"
    );
    assert_eq!(day["failed"], row(&alpha)["today"]["failed"]);
}

/// The local midnight this test's fixture clock cuts at, computed the way the console computes it:
/// the page and the console share the operator's timezone, so a test that runs in UTC and one that
/// runs in +08 both put the fixtures on the same side of the cut.
fn local_midnight(now_ms: u64) -> u64 {
    use chrono::{Local, TimeZone};
    let now = Local
        .timestamp_millis_opt(now_ms as i64)
        .single()
        .expect("the fixture clock is a local instant");
    let midnight = now
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .expect("a date has a midnight");
    Local
        .from_local_datetime(&midnight)
        .earliest()
        .expect("the local day has a first instant")
        .timestamp_millis()
        .max(0) as u64
}

/// **TODAY IS THE DAY, NOT THE WINDOW IN HAND.** The measured defect: at 21:23 DESKTOP-14RJCR8's
/// fleet row said `554 calls · 53 failed`, and half an hour later `529 calls · 53 failed`; the
/// newest 2,000-line window slid forward and took the day's earlier calls with it. The day read
/// starts at local midnight, so the window may hold only three of the day's ten calls while the row
/// still says ten.
#[tokio::test]
async fn the_fleet_serves_the_whole_day_not_the_newest_window() {
    let fixture = Fixture::new("fleet-day-not-window");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let beta = register_fixture_device(&fixture, &signing_key(0xb2)).await;
    let now = fixture.now_ms();

    // Alpha's ten calls are the day's first; beta's 1,997 newer calls push seven of them out of the
    // fleet's 2,000-line window. The window holds three; the day holds ten.
    // The file's first line is exactly local midnight: the day is whole, so no `since` is served.
    let mut lines: Vec<Value> = vec![json!({
        "ts_ms": local_midnight(now),
        "kind": "device",
        "device_id": beta.as_str(),
        "status": 200,
        "tool": "device.joined",
        "caller": "console",
    })];
    lines.extend((0..10).map(|index| {
        json!({
        "ts_ms": now - 40_000 + index * 1_000,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        })
    }));
    for index in 0..1_997 {
        lines.push(json!({
            "ts_ms": now - 20_000 + index * 10,
            "kind": "mcp",
            "device_id": beta.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }));
    }
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let row = fleet
        .as_array()
        .expect("a list")
        .iter()
        .find(|row| row["id"] == json!(alpha))
        .expect("alpha's row");
    assert_eq!(
        row["today"],
        json!({ "client_calls": 10, "failed": 0 }),
        "the day is ten; the window held three: {fleet}"
    );

    let (status, day) = send(
        fixture.app(),
        get(&format!("/audit/day?device={alpha}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");
    assert_eq!(
        day,
        json!({
            "day_start_ms": local_midnight(fixture.now_ms()),
            "client_calls": 10,
            "failed": 0,
            "console": 0,
            "console_failed": 0,
            "poll": 0,
            "poll_failed": 0,
            "unattributed": 0,
            "unattributed_failed": 0,
            // The scan read the whole day: a boundary and the two machines' calls.
            "lines_read": 2_008,
        }),
        "the day route and the fleet's today are one read: {day}"
    );
}

/// A file that starts after midnight is a partial day, and says where its coverage starts: the
/// rotation's oldest line, not a whole day the read cannot prove.
#[tokio::test]
async fn a_file_that_starts_after_midnight_says_since() {
    let fixture = Fixture::new("fleet-day-since");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let now = fixture.now_ms();
    // Ten minutes after local midnight, the shape a rotation leaves behind.
    let since = local_midnight(now) + 10 * MINUTE_MS;
    let lines = vec![
        json!({
            "ts_ms": since,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }),
        json!({
            "ts_ms": since + MINUTE_MS,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 500,
            "tool": "files.read",
            "caller": "client",
        }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let row = fleet
        .as_array()
        .expect("a list")
        .iter()
        .find(|row| row["id"] == json!(alpha))
        .expect("alpha's row");
    assert_eq!(
        row["today"],
        json!({ "client_calls": 2, "failed": 1, "since_ms": since }),
        "the row states the time its coverage starts: {fleet}"
    );

    let (status, day) = send(
        fixture.app(),
        get(&format!("/audit/day?device={alpha}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");
    assert_eq!(day["since_ms"], json!(since));
    assert_eq!(day["client_calls"], json!(2));
    assert_eq!(day["failed"], json!(1));
}

/// A machine whose only line is yesterday's has no day today, even though the newest window still
/// holds the yesterday line. A zero would be a fact about a window, not about today.
#[tokio::test]
async fn a_machine_with_no_line_today_serves_no_day() {
    let fixture = Fixture::new("fleet-day-yesterday");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let beta = register_fixture_device(&fixture, &signing_key(0xb2)).await;
    fixture.advance_ms(DAY_MS);
    let now = fixture.now_ms();
    let lines = vec![
        // Alpha worked yesterday, inside the newest window.
        json!({
            "ts_ms": now - DAY_MS + MINUTE_MS,
            "kind": "mcp",
            "device_id": alpha.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }),
        // Beta worked today.
        json!({
            "ts_ms": now - MINUTE_MS,
            "kind": "mcp",
            "device_id": beta.as_str(),
            "status": 200,
            "tool": "files.read",
            "caller": "client",
        }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    let rows = fleet.as_array().expect("a list");
    let row = |id: &str| {
        rows.iter()
            .find(|row| row["id"] == json!(id))
            .unwrap_or_else(|| panic!("{id} is a row: {fleet}"))
    };
    assert!(
        row(&alpha).get("today").is_none(),
        "yesterday is not today: a day may not be borrowed from the window: {fleet}"
    );
    assert_eq!(
        row(&beta)["today"],
        json!({ "client_calls": 1, "failed": 0 })
    );
}

/// **THE DAY'S ANSWER IS CHECKABLE FROM THE WINDOW IT SITS ABOVE (the forty-fourth list, item 2).**
///
/// The item that opened this work claimed the day "read 302 lines to answer a day the window shows
/// holding 1,000+" and that the read was partial while saying it was whole. The measurement that
/// disproved it is arithmetic anyone can repeat: take the window, keep the lines at or after the
/// answer's own `day_start_ms`, count them by the server's own client rule, and compare with
/// `lines_read` and `client_calls`. 689 of the 1,000 were BEFORE the cut; the 311 at or after it are
/// the day, and 312 = 311 + the one line that proved the cut.
///
/// This test seeds that shape and refuses a day whose scan is not the rows at or after its cut.
#[tokio::test]
async fn the_day_scan_covers_exactly_the_rows_at_or_after_its_cut() {
    let fixture = Fixture::new("day-scan-coverage");
    // **A CLOCK WITH A DAY IN IT, SET BEFORE THE SESSION IS MINTED.** The fixture starts at
    // 1,000,000 ms (1970), whose local midnight is the epoch — a clock with no day to read. Advancing
    // after `authenticate` would expire the cookie the session was minted with (measured: a 401).
    fixture.advance_ms(1_700_000_000_000);
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let now = fixture.now_ms();
    let midnight = local_midnight(now);
    // A fixture whose local midnight is the epoch has no day to test; say so rather than assert
    // against a clock that cannot have one.
    assert!(midnight > 0, "the fixture's clock has no local day: {now}");
    let mut lines = Vec::new();
    // Three rows from the day before: they are NOT the day, and the scan must not count them.
    // `saturating_sub` because a fixture whose clock is minutes after epoch has no day before it,
    // and a test that panics on arithmetic proves nothing about the read.
    for offset in [86_400_000u64, 90_000_000, 120_000_000] {
        let Some(before) = midnight.checked_sub(offset) else {
            continue;
        };
        lines.push(json!({
            "ts_ms": before,
            "kind": "mcp",
            "device_id": alpha,
            "status": 200,
            "tool": "files.read",
            "caller": "client"
        }));
    }
    // Five rows inside the day: two client calls, two console reads, one boundary.
    lines.push(json!({ "ts_ms": midnight + 1_000, "kind": "device", "device_id": alpha, "status": 200, "tool": "device.joined", "caller": "console" }));
    lines.push(json!({ "ts_ms": midnight + 60_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.read", "caller": "client" }));
    lines.push(json!({ "ts_ms": midnight + 120_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "runs.exec", "caller": "client" }));
    lines.push(json!({ "ts_ms": midnight + 180_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "state.get", "caller": "console" }));
    lines.push(json!({ "ts_ms": midnight + 240_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "plugins.list", "caller": "console" }));
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, day) = send(fixture.app(), get("/audit/day", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");

    // THE ANSWER'S OWN CUT decides which rows are the day; anything else is a second convention.
    let cut = day["day_start_ms"]
        .as_u64()
        .expect("the answer names its cut");
    let inside: Vec<_> = lines
        .iter()
        .filter(|line| line["ts_ms"].as_u64().unwrap_or(0) >= cut)
        .collect();
    assert_eq!(
        day["client_calls"],
        json!(2),
        "two client calls inside the day: {day}"
    );
    // **THE BOUNDARY IS A FACT ABOUT THE MACHINE, NOT WORK.** `is_channel_boundary` drops
    // `device.joined` / `device.left` from every bucket, so the join line is in none of the day's
    // numbers while still being one of the lines the scan read — the two reads are the console's 2.
    assert_eq!(
        day["console"],
        json!(2),
        "the two reads are the console's lines; the boundary is in no bucket: {day}"
    );
    // **THE SCAN TOUCHED THE WHOLE DAY, NOT A SLICE OF IT.** `lines_read` is every line examined,
    // which is the day's rows plus the one older line that proved where the day starts.
    assert_eq!(
        day["lines_read"],
        json!(inside.len() + 1),
        "the scan examined the day's {} rows and one proving line, not a slice: {day}",
        inside.len()
    );
    // And a whole day says so: `since_ms` is absent, because the scan did reach midnight.
    assert!(
        day.get("since_ms").is_none() || day["since_ms"].is_null(),
        "a whole day must not name a coverage start: {day}"
    );
}

#[tokio::test]
async fn the_day_route_counts_the_pages_four_buckets_from_midnight() {
    let fixture = Fixture::new("day-buckets");
    let session = fixture.authenticate().await;
    let alpha = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    let now = fixture.now_ms();
    let token = "ab".repeat(32);
    let lines = vec![
        // The file's first line is exactly local midnight: the day is whole.
        json!({ "ts_ms": local_midnight(now), "kind": "device", "device_id": alpha, "status": 200, "tool": "device.joined", "caller": "console" }),
        json!({ "ts_ms": now - 60_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.read", "caller": "client" }),
        json!({ "ts_ms": now - 50_000, "kind": "mcp", "device_id": alpha, "status": 424, "tool": "runs.exec", "caller": "client" }),
        // A token with no caller is a client call; its JSON-RPC error is a failure inside a 200.
        json!({ "ts_ms": now - 40_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.write", "token_id": token, "detail": "jsonrpc error -32002" }),
        json!({ "ts_ms": now - 30_000, "kind": "mcp", "device_id": alpha, "status": 500, "tool": "terminal.list", "caller": "console" }),
        json!({ "ts_ms": now - 20_000, "kind": "poll", "device_id": alpha, "status": 502, "detail": "device offline" }),
        json!({ "ts_ms": now - 15_000, "kind": "mcp", "device_id": alpha, "status": 200, "tool": "files.list" }),
        json!({ "ts_ms": now - 10_000, "kind": "device", "device_id": alpha, "status": 200, "tool": "device.left", "caller": "console" }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, day) = send(fixture.app(), get("/audit/day", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the day read: {day}");
    assert_eq!(
        day,
        json!({
            "day_start_ms": local_midnight(now),
            "client_calls": 3,
            "failed": 2,
            "console": 1,
            "console_failed": 1,
            "poll": 1,
            "poll_failed": 1,
            "unattributed": 1,
            "unattributed_failed": 0,
            // The midnight boundary is read too: it is what proves the day is whole.
            "lines_read": 8,
        }),
        "one line per bucket, and the boundary in none of them: {day}"
    );
}

#[tokio::test]
async fn an_id_that_is_not_the_public_key_is_400() {
    let fixture = Fixture::new("id-mismatch");
    let key = signing_key(0x55);
    let other = signing_key(0x56);
    let now = fixture.now_ms();

    let (status, body) = send(
        fixture.app(),
        post_json(
            "/devices",
            registration_body_signed_by(&key, &public_hex(&other), &"00".repeat(32), now),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("id_mismatch"));

    let (status, _) = send(
        fixture.app(),
        post_json(
            "/devices",
            json!({
                "id": "not-hex",
                "public_key": public_hex(&key),
                "code": "00".repeat(32),
                "ts_ms": now,
                "signature": "00".repeat(64),
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_public_key_that_is_not_an_ed25519_point_is_400() {
    let fixture = Fixture::new("bad-key");

    let (status, body) = send(
        fixture.app(),
        post_json(
            "/devices",
            json!({
                "id": "zz".repeat(32),
                "public_key": "zz".repeat(32),
                "code": "00".repeat(32),
                "ts_ms": fixture.now_ms(),
                "signature": "00".repeat(64),
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("invalid_public_key"));
}

#[tokio::test]
async fn the_registry_is_persisted_atomically_and_survives_a_restart() {
    let fixture = Fixture::new("persist");
    let key = signing_key(0x66);

    let (_, _) = fixture.register(&key).await;

    let path = fixture.config.data.join("devices.json");
    assert!(
        path.is_file(),
        "the registry is written where the flag says"
    );
    assert!(
        !fixture.config.data.join("devices.json.tmp").exists(),
        "the atomic write leaves no temporary file behind"
    );

    let on_disk: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    assert_eq!(on_disk.len(), 1);
    assert_eq!(on_disk[0]["public_key"], json!(public_hex(&key)));

    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let (status, list) = send(restarted.router(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("a list").len(), 1);
}

fn decode_signature(hex_signature: &str) -> ed25519_dalek::Signature {
    let bytes: Vec<u8> = (0..hex_signature.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex_signature[index..index + 2], 16).expect("hex"))
        .collect();
    let array: [u8; 64] = bytes.try_into().expect("a 64-byte signature");
    ed25519_dalek::Signature::from_bytes(&array)
}

async fn register_fixture_device(fixture: &Fixture, key: &SigningKey) -> String {
    fixture.register(key).await.0
}

#[tokio::test]
async fn a_valid_grant_verifies_with_the_console_grant_key() {
    let fixture = Fixture::new("grant");
    let device_key = signing_key(0x77);
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = pinned_device(&fixture, &server, &device_key).await;
    let session = fixture.authenticate().await;
    let tools = vec!["files.read".to_owned(), "terminal.create".to_owned()];

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": tools,
                "expires_in_s": 600,
                "allow_destructive": true,
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["grant"]["device_id"], json!(device_id));
    assert_eq!(body["grant"]["tools"], json!(tools));
    assert_eq!(body["grant"]["expires_at_ms"], json!(START_MS + 600_000));
    assert_eq!(
        body["grant"]["allow_destructive"],
        json!(true),
        "the console returns the fact it signed"
    );

    let nonce = body["grant"]["nonce"]
        .as_str()
        .expect("the grant carries the nonce it signed")
        .to_owned();
    assert_eq!(nonce.len(), 32, "sixteen bytes of hex: {nonce}");
    let epoch = body["grant"]["grant_epoch"]
        .as_u64()
        .expect("the grant carries the epoch it signed");
    let canonical = summrise_console::canonical_message(&summrise_console::Grant {
        device_id: device_id.clone(),
        tools: tools.clone(),
        expires_at_ms: START_MS + 600_000,
        allow_destructive: true,
        nonce: nonce.clone(),
        grant_epoch: epoch,
    });
    assert_eq!(
        canonical,
        format!(
            "grant\n{device_id}\n{}\n{}\ntrue\n{nonce}\n{epoch}",
            tools.join(","),
            START_MS + 600_000
        ),
        "the signed document is the five-line message plus the epoch"
    );
    let signature = decode_signature(body["signature"].as_str().expect("a hex signature"));
    let grant_key = SigningKey::from_bytes(&GRANT_SEED);
    grant_key
        .verifying_key()
        .verify_strict(canonical.as_bytes(), &signature)
        .expect("the signature verifies over the canonical message");
}

#[tokio::test]
async fn a_grant_that_does_not_ask_for_destruction_gets_false() {
    let fixture = Fixture::new("grant-default-destructive");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = pinned_device(&fixture, &server, &signing_key(0x7e)).await;
    let session = fixture.authenticate().await;

    // No `allow_destructive` field at all: destructive consent must be off.
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    assert_eq!(grant["grant"]["allow_destructive"], json!(false));
    let canonical = summrise_console::canonical_message(&summrise_console::Grant {
        device_id,
        tools: vec!["files.read".to_owned()],
        expires_at_ms: START_MS + 60_000,
        allow_destructive: false,
        nonce: grant["grant"]["nonce"]
            .as_str()
            .expect("the grant carries a nonce")
            .to_owned(),
        grant_epoch: grant["grant"]["grant_epoch"]
            .as_u64()
            .expect("the grant carries an epoch"),
    });
    let signature = decode_signature(grant["signature"].as_str().expect("a hex signature"));
    SigningKey::from_bytes(&GRANT_SEED)
        .verifying_key()
        .verify_strict(canonical.as_bytes(), &signature)
        .expect("the signature covers the implicit `false`");
}

#[test]
fn the_canonical_message_is_exactly_the_agreed_string() {
    let tools = vec!["files.read".to_owned(), "terminal.create".to_owned()];
    assert_eq!(
        summrise_console::canonical_message(&summrise_console::Grant {
            device_id: "abc123".to_owned(),
            tools,
            expires_at_ms: 1_700_000_000_000,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        }),
        "grant\nabc123\nfiles.read,terminal.create\n1700000000000\nfalse"
    );
}

#[tokio::test]
async fn a_grant_for_an_unknown_device_is_404() {
    let fixture = Fixture::new("grant-unknown-device");
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": "ab".repeat(32),
                "tools": ["files.read"],
                "expires_in_s": 60,
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_device"));
}

#[tokio::test]
async fn a_grant_with_an_unknown_tool_is_400() {
    let fixture = Fixture::new("grant-unknown-tool");
    let device_id = register_fixture_device(&fixture, &signing_key(0x78)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read", "shell.everything"],
                "expires_in_s": 60,
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("unknown_tool"));
}

#[tokio::test]
async fn a_grant_with_no_tools_is_400() {
    let fixture = Fixture::new("grant-no-tools");
    let device_id = register_fixture_device(&fixture, &signing_key(0x79)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({ "device_id": device_id, "tools": [], "expires_in_s": 60 }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], json!("empty_tools"));
}

#[tokio::test]
async fn an_expiry_over_seven_days_is_400_and_an_epoch_grant_is_bounded() {
    let fixture = Fixture::new("grant-expiry");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = pinned_device(&fixture, &server, &signing_key(0x7a)).await;
    let session = fixture.authenticate().await;

    let over = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 7 * 24 * 60 * 60 + 1,
            }),
        ),
    )
    .await;
    assert_eq!(over.0, StatusCode::BAD_REQUEST);
    assert_eq!(over.1["error"], json!("expiry_too_long"));

    // The workspace opens at epoch 1, so every grant it signs is epoch-bearing: the seven-day
    // ceiling is the legacy bound, and the one maximum credential age is what applies here.
    let at_the_old_limit = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 7 * 24 * 60 * 60,
            }),
        ),
    )
    .await;
    assert_eq!(at_the_old_limit.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        at_the_old_limit.1["error"],
        json!("epoch_lifetime_too_long")
    );

    let at_the_max = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 600,
            }),
        ),
    )
    .await;
    assert_eq!(at_the_max.0, StatusCode::OK);
    assert_eq!(
        at_the_max.1["grant"]["expires_at_ms"],
        json!(START_MS + 600_000)
    );
}

#[tokio::test]
async fn grant_signing_requires_an_operator_session() {
    let fixture = Fixture::new("grant-no-session");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7b)).await;

    let (status, _) = send(
        fixture.app(),
        post_json(
            "/grants",
            json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// **EVERY ANSWER CARRIES THE BROWSER MITIGATIONS.** Measured on the live console before this
/// test: `x-frame-options`, `cache-control` and `content-type` — nothing about sniffing, referrers
/// or what the page may embed. The middleware that sets them is one layer, so one test reads them.
#[tokio::test]
async fn every_answer_carries_the_browser_mitigations() {
    let fixture = Fixture::new("security-headers");

    let (status, headers, _) = send_with_headers(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers.get("x-frame-options").and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        headers
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        headers.get("referrer-policy").and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        headers
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("frame-ancestors 'none'; object-src 'none'; base-uri 'self'")
    );
    assert_eq!(
        headers.get("cache-control").and_then(|v| v.to_str().ok()),
        Some("no-store"),
        "a cached page is yesterday's page"
    );
}

#[tokio::test]
async fn health_reports_status_device_count_and_uptime_without_auth() {
    let fixture = Fixture::new("health");

    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], json!("ok"));
    assert_eq!(body["devices"], json!(0));
    assert_eq!(body["online"], json!(0), "nothing is connected yet: {body}");
    assert_eq!(
        body["version"],
        json!(env!("CARGO_PKG_VERSION")),
        "the endpoint an operator checks answers which build is running"
    );
    assert!(
        body["uptime_s"].as_u64().is_some(),
        "uptime is a whole number of seconds: {body}"
    );

    register_fixture_device(&fixture, &signing_key(0x7c)).await;
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["devices"], json!(1));
    // Registered is not connected: the count that answers "is anything up" stays 0 until a channel
    // opens, which is the distinction a known-device count cannot make.
    assert_eq!(body["online"], json!(0), "{body}");
}

/// **ONLINE IS THE QUESTION.** `devices` counts the registry and stays the same whether anything is
/// connected; `online` counts the channels that are open at this instant. This opens one.
#[tokio::test]
async fn health_counts_a_connected_device_as_online() {
    let fixture = Fixture::new("health-online");
    let server = TestServer::start(&fixture.console).await;
    let (_device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0x7b)).await;

    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["devices"], json!(1), "{body}");
    assert_eq!(
        body["online"],
        json!(1),
        "the channel the test opened is counted: {body}"
    );
}

/// **THE FIELD MOVES BOTH WAYS.** The incident of 2026-10-29 was a channel that went away; the test
/// above proves an open channel counts. This one proves a channel that drops stops counting — the
/// state an operator (or a supervisor) needs to see, and the one the old `devices` count could not
/// express.
#[tokio::test]
async fn health_stops_counting_a_device_whose_channel_closed() {
    let fixture = Fixture::new("health-offline");
    let server = TestServer::start(&fixture.console).await;
    let (_device_id, _token, device) = present_device(&fixture, &server, &signing_key(0x7a)).await;

    let (_, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(body["online"], json!(1), "the channel is open: {body}");

    drop(device);

    // The close is asynchronous: the channel task notices the socket ended.
    let mut last = body;
    for _ in 0..40 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let (_, body) = send(fixture.app(), get("/health", None)).await;
        if body["online"] == json!(0) {
            assert_eq!(
                body["devices"],
                json!(1),
                "the device is still known: {body}"
            );
            return;
        }
        last = body;
    }
    panic!("the dropped channel still counts as online: {last}");
}

/// **A SOCKET IS NOT PRESENCE.** The live finding (2026-11-05): DESKTOP-14RJCR8 was offline on the
/// tailnet for 7+ minutes (`tailscale status` said "offline, last seen 7m ago") while `/fleet`
/// served `"online": true`, because the console asked whether a channel existed instead of whether
/// the device had said anything on it. A half-open socket to a sleeping machine kept claiming it was
/// there. This is the same shape with the clock under our hand: a channel that opened and sent no
/// frame is offline, and the console omits a moment it never observed.
#[tokio::test]
async fn a_channel_that_has_sent_no_frame_is_not_online() {
    let fixture = Fixture::new("presence-no-frame");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x61)).await;
    let session = fixture.authenticate().await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");

    // The upgrade callback registers the channel asynchronously. Wait for its join boundary rather
    // than guessing with a sleep: once the line is on disk, the socket exists and only a frame is
    // missing.
    wait_until_joined(&fixture, 1).await;
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["online"],
        json!(false),
        "an open socket with no frame is not presence: {listed}"
    );
    assert!(
        listed.get("last_frame_ms").is_none(),
        "the console has never seen a frame, so it has no moment to serve: {listed}"
    );

    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");

    let listed = wait_until_online(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_frame_ms"],
        json!(START_MS),
        "the frame is the moment the console saw: {listed}"
    );
}

/// **SILENCE IS OFFLINE, AND THE MOMENT IS NOT ROUNDED AWAY.** A device that reported and then
/// stopped (the sleeping machine behind a half-open TCP connection) keeps its place in the channel
/// map. The row says offline after the presence window, keeps the exact moment it was last heard,
/// and does not explain silence as a reconnect: `last_attempt` describes a real reconnect and this
/// channel never had one.
#[tokio::test]
async fn a_silent_channel_is_offline_and_keeps_the_moment_it_was_last_heard() {
    let fixture = Fixture::new("presence-silent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0x62)).await;
    let session = fixture.authenticate().await;

    let heard = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(heard["online"], json!(true), "{heard}");
    let heard_at = heard["last_frame_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("a frame was seen, so the moment is served: {heard}"));

    // Seven minutes is the measured live silence; this test uses 200 s because it is past the
    // window and on the injected clock, so the numbers are deterministic.
    fixture.advance_ms(200_000);
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["online"],
        json!(false),
        "a channel silent past the window is offline: {listed}"
    );
    assert_eq!(
        listed["last_frame_ms"],
        json!(heard_at),
        "the moment is unchanged, not moved to now: {listed}"
    );
    assert!(
        listed.get("last_attempt").is_none(),
        "silence is not a reconnect, so the attempt line has nothing to say: {listed}"
    );
    assert!(
        listed.get("last_outage").is_none(),
        "a silent channel has not closed, so there is no outage: {listed}"
    );

    let (_, health) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(health["online"], json!(0), "{health}");

    // A frame on the SAME socket brings it back without a reconnect.
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    let listed = wait_until_online(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_frame_ms"],
        json!(START_MS + 200_000),
        "the new frame moves the moment forward: {listed}"
    );
}

/// **A REOPENED CHANNEL HAS AN EMPTY PRESENCE CLOCK.** The old socket's frames are not evidence for
/// the new one: a device can open a channel and go silent before its first report. The console still
/// remembers when it last heard the device, because that moment happened and is not a claim about
/// the new socket; `online` alone is decided by frames on the channel that is live now.
#[tokio::test]
async fn a_reopened_channel_is_offline_until_it_sends_a_frame() {
    let fixture = Fixture::new("presence-reopened");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, device) = present_device(&fixture, &server, &signing_key(0x63)).await;
    let session = fixture.authenticate().await;
    let heard = fleet_row(fixture.app(), &session, &device_id).await;
    let heard_at = heard["last_frame_ms"]
        .as_u64()
        .unwrap_or_else(|| panic!("a frame was seen, so the moment is served: {heard}"));

    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;

    let mut again = open_channel(&server, &device_id, &token)
        .await
        .expect("the device reconnects");
    wait_until_joined(&fixture, 2).await;

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["online"],
        json!(false),
        "the replacement socket has proved nothing yet: {listed}"
    );
    assert_eq!(
        listed["last_frame_ms"],
        json!(heard_at),
        "the last frame the console saw is a fact about the past, not about the new socket: {listed}"
    );

    fixture.advance_ms(1_000);
    again
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    let listed = wait_until_online(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_frame_ms"],
        json!(START_MS + 1_000),
        "a frame on the new channel is what makes it online: {listed}"
    );
}

/// **THE FRAME'S UPDATE SECTION IS THE DEVICE'S OWN ACCOUNT.** The fleet row already says whether a
/// machine is online; this is what the machine says about its last start and the updater's last
/// answer. The console carries the section unchanged, per device, and the newest frame is the one
/// served — a machine that came back on the new build must not keep the refusal from before.
#[tokio::test]
async fn a_host_frame_carries_the_devices_own_update_story_to_the_fleet() {
    let fixture = Fixture::new("fleet-update-story");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x71)).await;
    let session = fixture.authenticate().await;

    let refused = json!({
        "current": "0.3.275",
        "verdict": { "outcome": "ok", "detail": "started 0.3.275" },
        "last_update": { "to": "0.3.276", "outcome": "refused", "at_ms": START_MS },
    });
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" }, "update": refused }).to_string(),
        ))
        .await
        .expect("the host frame with its update section is sent");

    let listed = wait_until_update(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["update"], refused,
        "the device's own section is carried unchanged: {listed}"
    );

    let applied = json!({
        "current": "0.3.276",
        "verdict": { "outcome": "ok", "detail": "started 0.3.276" },
        "last_update": { "to": "0.3.276", "outcome": "applied", "at_ms": START_MS + 60_000 },
    });
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop" }, "update": applied }).to_string(),
        ))
        .await
        .expect("the newer host frame is sent");

    let listed = wait_until_update_value(fixture.app(), &session, &device_id, &applied).await;
    assert_eq!(
        listed["update"], applied,
        "the newest frame's story is the one served: {listed}"
    );
}

/// A device that has sent no update section (an older build) leaves the row without one. The output
/// must not invent `current: null` or a verdict, and the page draws nothing new for it.
#[tokio::test]
async fn a_frame_without_an_update_section_leaves_the_fleet_row_without_one() {
    let fixture = Fixture::new("fleet-update-absent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0x72)).await;
    let session = fixture.authenticate().await;

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("update").is_none(),
        "a device that sent nothing gets no section: {listed}"
    );
}

/// Wait until a frame carrying an update section has been recorded for this device.
async fn wait_until_update(app: Router, session: &str, device_id: &str) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed.get("update").is_some() {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the device's update section never reached the fleet");
}

/// Wait until the row serves exactly this update section (the newest frame wins).
async fn wait_until_update_value(
    app: Router,
    session: &str,
    device_id: &str,
    expected: &Value,
) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed["update"] == *expected {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the fleet never served the newer update section");
}

/// One device's row from `/fleet`, or a failure that shows the whole answer.
async fn fleet_row(app: Router, session: &str, device_id: &str) -> Value {
    let (status, fleet) = send(app, get("/fleet", Some(session))).await;
    assert_eq!(status, StatusCode::OK, "the fleet read: {fleet}");
    fleet
        .as_array()
        .expect("the fleet is a list")
        .iter()
        .find(|entry| entry["id"] == json!(device_id))
        .cloned()
        .unwrap_or_else(|| panic!("the device {device_id} is listed: {fleet}"))
}

/// Wait until the console has processed the dropped socket and the row says offline.
async fn wait_until_offline(app: Router, session: &str, device_id: &str) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed["online"] == json!(false) {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the dropped channel still counts as online");
}

/// Wait until a frame has been recorded and the row says online.
async fn wait_until_online(app: Router, session: &str, device_id: &str) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed["online"] == json!(true) {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the channel never carried a frame");
}

/// Wait until `joins` `device.joined` boundary lines are on disk.
///
/// The upgrade callback registers a socket in a spawned task, so a test that needs "the socket
/// exists but no frame has arrived" must wait for an observable boundary rather than a sleep. The
/// line is written by `open`, before the socket is served.
async fn wait_until_joined(fixture: &Fixture, joins: usize) {
    for _ in 0..100 {
        let seen = audit_lines(fixture)
            .iter()
            .filter(|line| line["tool"] == json!("device.joined"))
            .count();
        if seen >= joins {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the channel never wrote its device.joined line");
}

/// Wait until the reconnect's `device.joined` line is on disk and the row reads it back.
async fn wait_until_outage(app: Router, session: &str, device_id: &str) -> Value {
    for _ in 0..100 {
        let listed = fleet_row(app.clone(), session, device_id).await;
        if listed.get("last_outage").is_some() {
            return listed;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the reconnect never left an outage");
}

/// **THE OUTAGE THAT IS OVER IS STILL A FACT.** A fleet row says `online` again the moment a device
/// comes back; the pair of moments the console observed is what lets a menu line say "back 2h ago
/// after 41m" without opening the machine. The names are the duration and the return, because those
/// are the two a reader compares.
///
/// The two moments are audit lines now (`device.left`, `device.joined`), and the duration is their
/// difference on the console's clock. The test moves that clock between the close and the reopen so
/// the numbers are deterministic rather than a measured wall-clock race.
#[tokio::test]
async fn a_reconnect_records_how_long_the_device_was_away() {
    let fixture = Fixture::new("outage-record");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, device) = present_device(&fixture, &server, &signing_key(0x78)).await;
    let session = fixture.authenticate().await;

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_outage").is_none(),
        "a device that has never gone away omits the key, rather than inventing a zero: {listed}"
    );

    let gone_at = fixture.now_ms();
    drop(device);
    // The outage starts when the console notices the close, not when the socket was dropped: wait
    // for the offline row, then measure the gap it stayed away.
    wait_until_offline(fixture.app(), &session, &device_id).await;
    fixture.advance_ms(80);
    let back_at = fixture.now_ms();

    let _again = open_channel(&server, &device_id, &token)
        .await
        .expect("the device reconnects");

    let listed = wait_until_outage(fixture.app(), &session, &device_id).await;
    let outage = listed
        .get("last_outage")
        .unwrap_or_else(|| panic!("the reconnect leaves an outage: {listed}"));
    assert_eq!(outage["away_ms"], json!(80), "{listed}");
    assert_eq!(outage["back_at_ms"], json!(back_at), "{listed}");
    assert_eq!(
        outage["back_at_ms"].as_u64().unwrap_or(0) - outage["away_ms"].as_u64().unwrap_or(0),
        gone_at,
        "the absence began when the console saw the close: {listed}"
    );

    // The two moments are audit lines, marked as the console's own facts rather than a tool call.
    // The initial connect, the close and the reopen are the three: the outage is the last two.
    let boundaries: Vec<Value> = audit_lines(&fixture)
        .into_iter()
        .filter(|line| line["kind"] == json!("device"))
        .collect();
    assert_eq!(boundaries.len(), 3, "{boundaries:?}");
    for line in &boundaries {
        assert_eq!(line["device_id"], json!(device_id));
        assert_eq!(line["caller"], json!("console"));
        assert_eq!(line["status"], json!(200));
        assert!(
            line.get("token_id").is_none(),
            "a channel boundary is not a client call: {line}"
        );
    }
    assert_eq!(boundaries[0]["tool"], json!("device.joined"));
    assert_eq!(boundaries[0]["ts_ms"], json!(START_MS));
    assert_eq!(boundaries[1]["tool"], json!("device.left"));
    assert_eq!(boundaries[1]["ts_ms"], json!(gone_at));
    assert_eq!(boundaries[2]["tool"], json!("device.joined"));
    assert_eq!(boundaries[2]["ts_ms"], json!(back_at));
}

/// **THE ABSENCE OUTLIVES THE CONSOLE THAT WATCHED IT.** The record is the audit, not a map in the
/// process: a console restarted mid-outage still reads the close the dead process wrote and the
/// open the new one wrote, and the pair is the interval between them.
#[tokio::test]
async fn an_absence_outlives_a_console_restart() {
    let fixture = Fixture::new("outage-audit-restart");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, device) = present_device(&fixture, &server, &signing_key(0x79)).await;
    let session = fixture.authenticate().await;

    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    fixture.advance_ms(41 * MINUTE_MS);
    let _again = open_channel(&server, &device_id, &token)
        .await
        .expect("the device reconnects");

    let listed = wait_until_outage(fixture.app(), &session, &device_id).await;
    let outage = listed["last_outage"].clone();
    assert_eq!(outage["away_ms"], json!(41 * MINUTE_MS), "{listed}");

    let on_disk = fs::read_to_string(fixture.config.data.join("devices.json"))
        .expect("the device registry is readable");
    assert!(
        !on_disk.contains("last_outage") && !on_disk.contains("away_ms"),
        "the outage is not written to the device registry: {on_disk}"
    );
    let audit = serde_json::to_string(&audit_lines(&fixture)).expect("the audit serializes");
    assert!(
        audit.contains("\"tool\":\"device.left\"") && audit.contains("\"tool\":\"device.joined\""),
        "the two boundaries are audit lines: {audit}"
    );

    // A new process: the channel map is empty, the audit is not.
    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let listed = fleet_row(restarted.router(), &session, &device_id).await;
    assert_eq!(
        listed.get("last_outage"),
        Some(&outage),
        "the pair is read back from the audit, not from the dead process: {listed}"
    );
}

/// **THE AUDIT ALONE PROVES AN ABSENCE.** Seeded lines, no channel ever opened in this console: a
/// `device.left` with no return yet is not an absence; adding the `device.joined` makes it one.
#[tokio::test]
async fn a_channel_pair_in_the_audit_is_the_last_outage() {
    let fixture = Fixture::new("outage-audit-pair");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7a)).await;
    let session = fixture.authenticate().await;
    let left_at = START_MS + 1_000;
    let joined_at = START_MS + 171 * MINUTE_MS;
    let left = json!({
        "ts_ms": left_at,
        "kind": "device",
        "device_id": device_id,
        "status": 200,
        "tool": "device.left",
        "caller": "console",
    });

    seed_audit_file(&fixture, "audit.jsonl", std::slice::from_ref(&left));
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_outage").is_none(),
        "a drop with no return is still away, so it is not a completed absence: {listed}"
    );

    let joined = json!({
        "ts_ms": joined_at,
        "kind": "device",
        "device_id": device_id,
        "status": 200,
        "tool": "device.joined",
        "caller": "console",
    });
    seed_audit_file(&fixture, "audit.jsonl", &[left, joined]);
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed.get("last_outage"),
        Some(&json!({
            "away_ms": joined_at - left_at,
            "back_at_ms": joined_at,
            "source": "console",
        })),
        "the pair is the absence: {listed}"
    );
}

/// **THE SILENCE'S START IS THE CLOSE THE OLD PROCESS WROTE.** The measured DESKTOP-14RJCR8 case:
/// the console restarted, so it has no `last_frame_ms`; the registry's `last_seen_ms` is the previous
/// channel's open (08:06:04) while the audit holds the close that started the silence (08:18:06).
/// `/fleet` serves that newest still-open `device.left` as `last_left_ms`, so an offline row can be
/// aged from the newest evidence the console actually has.
#[tokio::test]
async fn a_device_still_away_serves_the_close_that_started_its_silence() {
    let fixture = Fixture::new("fleet-last-left");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7b)).await;
    let session = fixture.authenticate().await;
    let left_at = START_MS + 1_000;
    let left = |ts_ms: u64| {
        json!({
            "ts_ms": ts_ms,
            "kind": "device",
            "device_id": device_id,
            "status": 200,
            "tool": "device.left",
            "caller": "console",
        })
    };

    // No boundary at all: the device has never dropped in this window, so nothing is invented.
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_left_ms").is_none(),
        "a device that has not dropped has no silence start: {listed}"
    );

    seed_audit_file(
        &fixture,
        "audit.jsonl",
        std::slice::from_ref(&left(left_at)),
    );
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_left_ms"],
        json!(left_at),
        "the open close is the silence's start: {listed}"
    );
    assert!(
        listed.get("last_outage").is_none(),
        "a close with no return is still away, not a completed absence: {listed}"
    );

    // A close followed by a join is a completed absence: the silence is over, so the close is not
    // served as the current one — `last_outage` carries it instead.
    let joined_at = left_at + 41 * MINUTE_MS;
    let joined = json!({
        "ts_ms": joined_at,
        "kind": "device",
        "device_id": device_id,
        "status": 200,
        "tool": "device.joined",
        "caller": "console",
    });
    seed_audit_file(&fixture, "audit.jsonl", &[left(left_at), joined.clone()]);
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert!(
        listed.get("last_left_ms").is_none(),
        "a close the join answered is not the current silence: {listed}"
    );
    assert_eq!(
        listed["last_outage"]["back_at_ms"],
        json!(joined_at),
        "{listed}"
    );

    // A second close after the return: the newest open close is the one that started this silence.
    let later_left = joined_at + 2 * MINUTE_MS;
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[left(left_at), joined, left(later_left)],
    );
    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["last_left_ms"],
        json!(later_left),
        "the newest open close starts the current silence: {listed}"
    );
}

/// **THE CONSOLE'S ATTEMPTS SURVIVE ITS OWN RESTART IN THE AUDIT.** The measured 84T: its panel
/// carried 14 failed console attempts, but `last_attempt` lives only in the console process, so a
/// console restarted since the device last connected has forgotten it. The audit file has not: the
/// newest window's `device.joined` / `device.left` rows are the tally `/fleet` serves, with the
/// lines it read and the span they cover, so an operator can tell a healthy link from one that keeps
/// being accepted and dropped. A machine with no boundary in the window gets no count — never a zero.
#[tokio::test]
async fn the_fleet_counts_each_devices_channel_joins_and_leaves_in_its_window() {
    let fixture = Fixture::new("fleet-channel-activity");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7e)).await;
    let quiet_id = register_fixture_device(&fixture, &signing_key(0x7f)).await;
    let session = fixture.authenticate().await;
    let other = "ef".repeat(32);
    let boundary = |device: &str, tool: &str, ts_ms: u64| {
        json!({
            "ts_ms": ts_ms,
            "kind": "device",
            "device_id": device,
            "status": 200,
            "tool": tool,
            "caller": "console",
        })
    };

    // 24 joins and 2 leaves for the machine, interleaved with another machine's joins and a call,
    // oldest first as the writer appends them.
    let mut lines = Vec::new();
    for index in 0..24u64 {
        lines.push(boundary(&device_id, "device.joined", START_MS + index * 3));
        if index < 2 {
            lines.push(boundary(
                &device_id,
                "device.left",
                START_MS + index * 3 + 1,
            ));
        }
        lines.push(boundary(&other, "device.joined", START_MS + index * 3 + 2));
    }
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    // The window is the 50 lines this read returned (not the 2,000-line cap), and its newest and
    // oldest lines are 71 ms apart: the sentence dates the window the counts came from.
    assert_eq!(
        listed["channel_activity"],
        json!({ "joined": 24, "left": 2, "window": 50, "span_ms": 71 }),
        "the window's joins and leaves are the console's own record: {listed}"
    );
    // A machine with no boundary in the window has no count to serve — never a zero. The other
    // machine's boundaries are its own (the unit test pins the per-device split).
    let quiet = fleet_row(fixture.app(), &session, &quiet_id).await;
    assert!(
        quiet.get("channel_activity").is_none(),
        "a machine with no boundary in the window has no count to serve: {quiet}"
    );
}

/// **AN UNDATED WINDOW KEEPS ITS COUNT AND STATES NO DURATION.** The audit's writer stamps every
/// line, but a line written before the field (or a synthetic one) cannot prove the window's ends.
/// `/fleet` omits `span_ms` rather than serving a duration the trace does not hold, and the page
/// then says the lines and no duration (task 76's second ruling).
#[tokio::test]
async fn a_channel_window_without_moments_on_its_ends_serves_no_span() {
    let fixture = Fixture::new("fleet-channel-undated");
    let device_id = register_fixture_device(&fixture, &signing_key(0x80)).await;
    let session = fixture.authenticate().await;
    let boundary = |tool: &str, ts_ms: Option<u64>| {
        let mut line = json!({
            "kind": "device",
            "device_id": device_id.as_str(),
            "status": 200,
            "tool": tool,
            "caller": "console",
        });
        if let Some(ts_ms) = ts_ms {
            line["ts_ms"] = json!(ts_ms);
        }
        line
    };
    // The oldest line carries no moment: the join and the left are counted, but the window's two
    // ends cannot be subtracted.
    let lines = vec![
        boundary("device.joined", None),
        boundary("device.left", Some(START_MS + 2)),
        boundary("device.joined", Some(START_MS + 3)),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let listed = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(
        listed["channel_activity"],
        json!({ "joined": 1, "left": 1, "window": 3 }),
        "the lines are counted; no span is served for an undated end: {listed}"
    );
}

#[tokio::test]
async fn a_grant_shorter_than_a_minute_is_400_and_a_minute_is_fine() {
    let fixture = Fixture::new("grant-minimum-expiry");
    let device_id = register_fixture_device(&fixture, &signing_key(0x7d)).await;
    let session = fixture.authenticate().await;

    for expires_in_s in [0, 59] {
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({
                    "device_id": device_id,
                    "tools": ["files.read"],
                    "expires_in_s": expires_in_s,
                }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "expires_in_s={expires_in_s}"
        );
        assert_eq!(body["error"], json!("expiry_too_short"));
    }

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({
                "device_id": device_id,
                "tools": ["files.read"],
                "expires_in_s": 60,
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["grant"]["expires_at_ms"], json!(START_MS + 60_000));
}

// ---- the device channel and the operator's /mcp proxy -------------------------------------------

type DeviceSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The real listener the WebSocket tests need: axum's upgrade hands the socket to a task, which a
/// tower `oneshot` cannot do.
struct TestServer {
    addr: std::net::SocketAddr,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    handle: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start(console: &Console) -> Self {
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("a loopback listener");
        let addr = listener.local_addr().expect("a bound address");
        let (shutdown, stopped) = tokio::sync::oneshot::channel();
        let router = console.router();
        let handle = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .expect("the test server serves");
        });
        Self {
            addr,
            shutdown: Some(shutdown),
            handle,
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        self.handle.abort();
    }
}

async fn open_channel(
    server: &TestServer,
    device_id: &str,
    token: &str,
) -> Result<DeviceSocket, Box<tungstenite::Error>> {
    let mut request = format!("ws://{}/devices/{}/channel", server.addr, device_id)
        .into_client_request()
        .expect("a websocket request");
    request.headers_mut().insert(
        tungstenite::http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("a header value"),
    );
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(socket, _)| socket)
        .map_err(Box::new)
}

fn http_status(error: &tungstenite::Error) -> Option<u16> {
    match error {
        tungstenite::Error::Http(response) => Some(response.status().as_u16()),
        _ => None,
    }
}

async fn next_message(socket: &mut DeviceSocket) -> WsMessage {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("a frame arrives")
            .expect("the socket stays open")
            .expect("a websocket message");
        // The console subscribes to the device's journal as soon as the channel opens (S1). That
        // frame is not a call, an answer or the close a test is waiting for; skip it here so every
        // test that reads the next meaningful frame does not have to know it exists.
        if let WsMessage::Text(text) = &message {
            if let Ok(frame) = serde_json::from_str::<Value>(text.as_str()) {
                if frame.get("events").is_some() || frame.get("unsubscribe").is_some() {
                    continue;
                }
            }
        }
        return message;
    }
}

/// The next frame a device side received, exactly as it crossed the socket.
///
/// This is the reader a test uses when it must see the console's own transaction work: the
/// `txn.begin` probe, a commit, or a frame the console must NOT have tagged. [`next_json`] layers a
/// 2.0.12 device's automatic answer over it, so a test about something other than transactions does
/// not have to know that every Required call begins one.
async fn next_json_raw(socket: &mut DeviceSocket) -> Value {
    loop {
        let text = next_message(socket)
            .await
            .into_text()
            .expect("a text frame");
        let frame: Value = serde_json::from_str(text.as_str()).expect("the frame is JSON");
        // The channel subscribes to the device's journal as soon as it opens (S1); that frame is not
        // a call, and a test that reads the next call must not mistake it for one.
        if frame.get("events").is_some() || frame.get("unsubscribe").is_some() {
            continue;
        }
        return frame;
    }
}

/// The next call-shaped frame, after answering any `txn.begin` the console sent to open one.
///
/// **A 2.0.12 DEVICE ANSWERS THE CONSOLE'S OWN TRANSACTION PROBE.** The console begins one
/// device-scope transaction lazily and one session-bound transaction when a person uses a session,
/// so the first Required call on a channel is preceded by a `txn.begin`. A test about a tool's
/// behavior should not have to script that; a test about the transaction itself reads
/// [`next_json_raw`] instead.
async fn next_json(socket: &mut DeviceSocket) -> Value {
    loop {
        let frame = next_json_raw(socket).await;
        if frame_tool(&frame) == Some("txn.begin") {
            static NEXT: AtomicU64 = AtomicU64::new(1);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            answer(
                socket,
                &frame,
                tools_call_answer(
                    frame["id"].clone(),
                    &json!({ "txn": format!("txn-auto-{n}"), "started_at_ms": START_MS })
                        .to_string(),
                    false,
                ),
            )
            .await;
            continue;
        }
        return frame;
    }
}

/// The tool a `tools/call` frame names, or `None` for any other request.
fn frame_tool(frame: &Value) -> Option<&str> {
    if frame.get("mcp")?.get("method")?.as_str()? != "tools/call" {
        return None;
    }
    frame.get("mcp")?.get("params")?.get("name")?.as_str()
}

/// The arguments object of a `tools/call` frame.
fn frame_arguments(frame: &Value) -> &Value {
    frame
        .get("mcp")
        .and_then(|mcp| mcp.get("params"))
        .and_then(|params| params.get("arguments"))
        .unwrap_or(&Value::Null)
}

/// The transaction a call frame carries, when it carries one.
fn frame_txn(frame: &Value) -> Option<&str> {
    frame_arguments(frame).get("txn")?.as_str()
}

/// The next frame must be the console beginning a transaction; returns it and its purpose.
async fn expect_begin(socket: &mut DeviceSocket) -> (Value, String) {
    let frame = next_json_raw(socket).await;
    assert_eq!(
        frame_tool(&frame),
        Some("txn.begin"),
        "the console opens its transaction first: {frame}"
    );
    let purpose = frame_arguments(&frame)["purpose"]
        .as_str()
        .expect("a begin names its purpose")
        .to_owned();
    (frame, purpose)
}

/// Answer a `txn.begin` with the id the device minted.
async fn answer_begin(socket: &mut DeviceSocket, frame: &Value, txn: &str) {
    answer(
        socket,
        frame,
        tools_call_answer(
            frame["id"].clone(),
            &json!({ "txn": txn, "started_at_ms": START_MS, "goal_at_start": Value::Null })
                .to_string(),
            false,
        ),
    )
    .await;
}

/// A forwarded call's arguments without the transaction the console attached.
///
/// The console tags every Required call it makes on a person's behalf; a test about the tool's own
/// arguments should assert those and leave the tag to the transaction tests.
fn untagged_arguments(frame: &Value) -> Value {
    let mut arguments = frame_arguments(frame).clone();
    if let Some(object) = arguments.as_object_mut() {
        object.remove("txn");
    }
    arguments
}

/// Answer a `txn.begin` with the device's already-open refusal, naming the record it kept.
///
/// A restart leaves the console's holder on the device; the refusal carries the open id and the
/// purpose it declared in `structuredContent`, which is what lets a restarted console recover.
async fn answer_already_open(socket: &mut DeviceSocket, frame: &Value, txn: &str, purpose: &str) {
    let mut answer_body = tools_call_answer(
        frame["id"].clone(),
        "txn.begin: txn_already_open: a transaction is already open for that scope; commit or \
         abort it first",
        true,
    );
    answer_body["result"]["structuredContent"] = json!({ "txn": txn, "purpose": purpose });
    answer(socket, frame, answer_body).await;
}

/// The next frame must be a `tools/call` naming `tool`.
async fn expect_call(socket: &mut DeviceSocket, tool: &str) -> Value {
    let frame = next_json_raw(socket).await;
    assert_eq!(
        frame_tool(&frame),
        Some(tool),
        "the device expected {tool}: {frame}"
    );
    frame
}

/// The device must receive nothing further in a short window: a path that ends its work once.
async fn expect_no_more(socket: &mut DeviceSocket) {
    let extra = tokio::time::timeout(Duration::from_millis(150), next_json_raw(socket)).await;
    assert!(extra.is_err(), "nothing further is sent: {extra:?}");
}

/// Answer a `tools/call` with a successful text result.
async fn answer_tool(socket: &mut DeviceSocket, frame: &Value, body: Value) {
    answer(
        socket,
        frame,
        tools_call_answer(frame["id"].clone(), &body.to_string(), false),
    )
    .await;
}

/// The device's answer with MCP's structured output beside its text: the page reads
/// `result.structuredContent` for the id a begin minted and the receipt a commit returned.
fn with_structured(mut answer: Value, structured: Value) -> Value {
    answer["result"]["structuredContent"] = structured;
    answer
}

/// Answer a `tools/call` with MCP's tool-level failure (`isError: true`), as a device refuses.
async fn answer_refused(socket: &mut DeviceSocket, frame: &Value, sentence: &str) {
    answer(
        socket,
        frame,
        tools_call_answer(frame["id"].clone(), sentence, true),
    )
    .await;
}

async fn answer(socket: &mut DeviceSocket, frame: &Value, result: Value) {
    let reply = json!({ "id": frame["id"].clone(), "result": result });
    socket
        .send(WsMessage::Text(reply.to_string()))
        .await
        .expect("the device answers");
}

/// The `tools/call` answer a real device sends: its whole JSON-RPC response.
///
/// `summrise-device` answers `tools/call` with `{"jsonrpc","id","result":{content,isError}}`, and its
/// console channel carries that response whole under the channel's `result`. The console forwards it
/// unchanged to `/mcp`, where the page reads `body.result.isError`; a test that hands the console a
/// bare `{content,isError}` is testing a shape no device emits.
fn tools_call_answer(id: Value, text: &str, is_error: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        },
    })
}

#[tokio::test]
async fn an_unregistered_device_cannot_open_a_channel() {
    let fixture = Fixture::new("channel-unregistered");
    let server = TestServer::start(&fixture.console).await;

    let error = open_channel(&server, &"ab".repeat(32), &"cd".repeat(32))
        .await
        .expect_err("an unregistered device is refused");

    assert_eq!(http_status(&error), Some(401));
}

#[tokio::test]
async fn a_channel_requires_the_device_token() {
    let fixture = Fixture::new("channel-token");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x90)).await;

    let wrong = open_channel(&server, &device_id, &"cd".repeat(32)).await;
    let error = wrong.expect_err("a wrong token is refused");
    assert_eq!(http_status(&error), Some(401));

    let (other_id, other_token) = fixture.register(&signing_key(0x99)).await;
    let foreign = open_channel(&server, &other_id, &token).await;
    let error = foreign.expect_err("a token only opens its own device's channel");
    assert_eq!(http_status(&error), Some(401));

    open_channel(&server, &device_id, &token)
        .await
        .expect("the issued token opens the channel");
    open_channel(&server, &other_id, &other_token)
        .await
        .expect("each device has its own token");
}

#[tokio::test]
async fn a_second_channel_replaces_the_first() {
    let fixture = Fixture::new("channel-replace");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x91)).await;

    let mut first = open_channel(&server, &device_id, &token)
        .await
        .expect("the first channel");
    let _second = open_channel(&server, &device_id, &token)
        .await
        .expect("the second channel");

    match next_message(&mut first).await {
        WsMessage::Close(Some(frame)) => {
            assert_eq!(
                frame.code,
                tungstenite::protocol::frame::coding::CloseCode::Again
            );
            assert_eq!(frame.reason, "replaced by a new channel");
        }
        other => panic!("the replaced channel must be closed with a reason, got {other:?}"),
    }
}

/// A frame the device received may already have executed, even when the operator revokes it
/// before its answer. Drive the actual WebSocket producer and the normal HTTP failure mapper.
#[tokio::test]
async fn revoking_an_accepted_run_preserves_an_unknown_http_outcome() {
    let fixture = Fixture::new("revoke-accepted-run");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x92)).await;
    let session = fixture.authenticate().await;
    let proxy = send_with_headers(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": { "jsonrpc": "2.0", "id": 73, "method": "tools/call",
                    "params": { "name": "runs.exec", "arguments": { "command": "stub-only" } } },
            }),
        ),
    );
    let revoke_after_receipt = async {
        // Reading the complete run frame proves more than an outbound queue insertion.
        // This fake device does not execute it and deliberately sends no answer.
        let frame = next_json(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("runs.exec"), "{frame}");
        assert_eq!(frame_arguments(&frame)["command"], json!("stub-only"));
        let (status, body) = send(
            fixture.app(),
            delete(&format!("/fleet/{device_id}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    };
    let ((status, headers, body), ()) = tokio::join!(proxy, revoke_after_receipt);
    assert!(
        body.get("delivery").is_none(),
        "the device received this run; revocation cannot certify not_sent: {status} {body}"
    );
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["error"], json!("device disconnected"));
    assert!(!headers.contains_key(header::RETRY_AFTER));
    assert!(body.get("retry_after_ms").is_none());
}

#[tokio::test]
async fn a_device_channel_carries_an_mcp_round_trip() {
    let fixture = Fixture::new("mcp-round-trip");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x92)).await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");
    // Let the upgrade callback register the channel before the proxy looks for it.
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
    let response = json!({ "jsonrpc": "2.0", "id": 7, "result": { "tools": [] } });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        // An answer nobody asked for is logged and dropped; it must not be mistaken for the reply.
        device
            .send(WsMessage::Text(
                json!({ "id": 999_999, "result": { "stray": true } }).to_string(),
            ))
            .await
            .expect("the stray frame is sent");
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, response.clone()).await;
    };

    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body, response);
}

#[tokio::test]
async fn a_read_only_grant_refuses_a_destructive_tool_call() {
    let fixture = Fixture::new("mcp-tool-denied");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xc1)).await;
    let session = fixture.authenticate().await;
    // The grant permits files.read only.
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {
            "name": "files.write",
            "arguments": { "path": "denied-body-marker-3f1a" },
        },
    });

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "refusal: {body}");
    assert_eq!(body["jsonrpc"], json!("2.0"));
    assert_eq!(body["id"], json!(9), "the JSON-RPC id is echoed");
    assert_eq!(
        body["error"]["code"],
        json!(-32001),
        "an authorization refusal is a JSON-RPC server error"
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("an error message")
            .contains("not permitted"),
        "the message names the refusal: {body}"
    );

    assert!(
        tokio::time::timeout(Duration::from_millis(200), device.next())
            .await
            .is_err(),
        "a call the grant does not permit must never reach the device"
    );

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(403));
    assert_eq!(denied["device_id"], json!(device_id));
    assert_eq!(denied["tool"], json!("files.write"));
    assert!(
        !audit_text(&fixture).contains("denied-body-marker-3f1a"),
        "the audit records the tool, never its arguments"
    );
}

/// **A TOKEN THAT DID NOT CONSENT CANNOT ADD A FORWARD RULE, AND THE REFUSAL IS THE DEVICE'S.**
///
/// **THE CONSOLE DOES NOT REFUSE A DESTRUCTIVE CALL LOCALLY FOR A TOKEN.** `a_destructive_call_
/// without_token_consent_is_refused_immediately` shows the mechanism: the frame IS forwarded, the
/// DEVICE answers `-32002` from `authorize`, and the console rewrites the sentence so the operator
/// reads how to consent (`mint one with destructive consent`). A GRANT is refused before the frame
/// leaves; a token is not, because the token's consent travels with the call and the device is the
/// one that holds the flag.
///
/// So this asserts the shape `forward.add` actually has: the frame reaches the device, the device
/// refuses it by name, the operator gets the sentence, and `forward.list` — the same token, no
/// destructive flag — passes. The point is that `forward.add` is in the destructive set, which is a
/// row in the registry that can be forgotten; if it were absent, this test's device answer would be
/// never asked for and the call would succeed.
#[tokio::test]
async fn a_token_without_consent_cannot_add_a_forward_rule_but_can_list_them() {
    let fixture = Fixture::new("forward-destructive-consent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xd4)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "no-consent",
            &["forward.add", "forward.list"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();

    // 1. THE DESTRUCTIVE CALL REACHES THE DEVICE, WHICH REFUSES IT BY NAME.
    let call = json!({
        "jsonrpc": "2.0",
        "id": 71,
        "method": "tools/call",
        "params": {
            "name": "forward.add",
            "arguments": {
                "name": "denied",
                "listen": "127.0.0.1:18700",
                "target": "127.0.0.1:18701",
                "via": "u@127.0.0.1:22",
                "auth": { "kind": "password", "password": "never-recorded" }
            }
        },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, call.clone());
    let client = tokio::spawn(async move { send(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"], call,
        "the frame is the one that was sent: {frame}"
    );
    answer_error(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 71, "error": { "code": -32002, "message": "'forward.add' is destructive and needs approval" } }),
    )
    .await;

    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32002), "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("does not allow destructive calls")),
        "the operator reads how to consent: {body}"
    );
    // AND THE PASSWORD IS NOT IN THE RECORD, only the tool.
    assert!(
        !audit_text(&fixture).contains("never-recorded"),
        "the audit records the tool, never its arguments"
    );

    // 2. THE NON-DESTRUCTIVE CALL PASSES THE SAME TOKEN, so the refusal above is a consent check
    //    rather than a block on everything that names `forward`.
    let listing = json!({
        "jsonrpc": "2.0",
        "id": 72,
        "method": "tools/call",
        "params": { "name": "forward.list", "arguments": {} },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, listing.clone());
    let client = tokio::spawn(async move { send(app, request).await });
    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"], listing, "{frame}");
    answer(
        &mut device,
        &frame,
        json!({ "content": [{ "type": "text", "text": "[]" }] }),
    )
    .await;
    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["error"].is_null(), "the read is permitted: {body}");
}

#[tokio::test]
async fn the_forwarded_grant_reverifies_over_the_canonical_bytes() {
    let fixture = Fixture::new("mcp-forwarded-grant");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        pinned_device(&fixture, &server, &signing_key(0xc2)).await;
    let session = fixture.authenticate().await;
    let tools = vec!["files.read", "terminal.create"];
    let grant = fixture
        .create_grant_with_flag(&session, &device_id, &tools, 120, true)
        .await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": {} },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        // Advertising the pin lets the console push its owed epoch fact first; that control
        // frame is not the call this test is about.
        let frame = loop {
            let frame = next_json(&mut device).await;
            if frame.get("control").is_none() {
                break frame;
            }
        };
        assert_eq!(frame["mcp"], request);

        // The device receives the verified grant and can reconstruct the bytes with nothing but
        // this frame: the same field names, the same order and the same separators the console signs.
        let forwarded = &frame["grant"];
        let facts = forwarded["grant"]
            .as_object()
            .expect("the granted facts are an object");
        assert_eq!(
            facts.len(),
            6,
            "exactly the six canonical fields: {facts:?}"
        );
        let delivered_nonce = facts["nonce"]
            .as_str()
            .expect("a nonce in the forwarded grant")
            .to_owned();
        let delivered_device = facts["device_id"]
            .as_str()
            .expect("a device id in the forwarded grant");
        let delivered_tools: Vec<String> = facts["tools"]
            .as_array()
            .expect("tools in the forwarded grant")
            .iter()
            .map(|tool| tool.as_str().expect("a tool name").to_owned())
            .collect();
        let delivered_expiry = facts["expires_at_ms"]
            .as_u64()
            .expect("an expiry in the forwarded grant");
        let delivered_consent = facts["allow_destructive"]
            .as_bool()
            .expect("a destructive-consent flag in the forwarded grant");
        let delivered_epoch = facts["grant_epoch"]
            .as_u64()
            .expect("a grant epoch in the forwarded grant");
        assert_eq!(delivered_device, device_id);
        assert_eq!(delivered_tools, tools);
        assert_eq!(delivered_expiry, START_MS + 120_000);
        assert!(delivered_consent, "the operator's consent is forwarded");

        let canonical = format!(
            "grant\n{delivered_device}\n{}\n{delivered_expiry}\n{delivered_consent}\n{delivered_nonce}\n{delivered_epoch}",
            delivered_tools.join(","),
        );
        let signature = decode_signature(
            forwarded["signature"]
                .as_str()
                .expect("a signature in the forwarded grant"),
        );
        SigningKey::from_bytes(&GRANT_SEED)
            .verifying_key()
            .verify_strict(canonical.as_bytes(), &signature)
            .expect("the forwarded grant re-verifies over exactly the canonical bytes");

        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 11, "result": { "ok": true } }),
        )
        .await;
    };

    let ((status, body), ()) = tokio::join!(proxy, device_side);
    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body["result"], json!({ "ok": true }));
}

#[tokio::test]
async fn a_tool_call_without_a_tool_name_is_a_json_rpc_error() {
    let fixture = Fixture::new("mcp-tool-missing");
    let (device_id, _token) = fixture.register(&signing_key(0xc3)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": { "arguments": {} },
    });

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "refusal: {body}");
    assert_eq!(body["id"], json!(12));
    assert_eq!(body["error"]["code"], json!(-32602));

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(400));
    assert_eq!(denied["detail"], json!("invalid_tool_call"));
}

#[tokio::test]
async fn a_device_json_rpc_error_is_forwarded_as_200_unchanged() {
    let fixture = Fixture::new("mcp-error");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x9a)).await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "files.read",
        "params": { "path": "nope" },
    });
    let error = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {
            "code": -32601,
            "message": "no such tool",
            "data": { "tool": "files.nope" },
        },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let reply = json!({ "id": frame["id"].clone(), "error": error.clone() });
        device
            .send(WsMessage::Text(reply.to_string()))
            .await
            .expect("the device answers with an error envelope");
    };

    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(
        status,
        StatusCode::OK,
        "a JSON-RPC error is an answer, not a gateway failure"
    );
    assert_eq!(
        body, error,
        "the JSON-RPC error body is forwarded unchanged"
    );
}

#[tokio::test]
async fn an_mcp_call_requires_an_operator_session() {
    let fixture = Fixture::new("mcp-no-session");

    let (status, body) = send(
        fixture.app(),
        post_json(
            "/mcp",
            json!({
                "device_id": "ab".repeat(32),
                "grant": {
                    "grant": {
                        "device_id": "ab".repeat(32),
                        "tools": ["files.read"],
                        "expires_at_ms": START_MS + 60_000,
                        "allow_destructive": false,
                    },
                    "signature": "00".repeat(64),
                },
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn an_mcp_call_to_an_unregistered_device_is_404() {
    let fixture = Fixture::new("mcp-unknown-device");
    let session = fixture.authenticate().await;
    let device_id = "ab".repeat(32);

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "grant": {
                    "grant": {
                        "device_id": device_id,
                        "tools": ["files.read"],
                        "expires_at_ms": START_MS + 60_000,
                        "allow_destructive": false,
                    },
                    "signature": "00".repeat(64),
                },
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], json!("unknown_device"));
    let message = body["message"]
        .as_str()
        .expect("a missing machine says to check the id");
    assert!(message.contains("no machine"), "{message}");
    assert!(message.contains("Machines page"), "{message}");
}

#[tokio::test]
async fn a_request_with_no_channel_waits_then_is_503_device_reconnecting() {
    let fixture = Fixture::new("mcp-reconnecting");
    let (device_id, _token) = fixture.register(&signing_key(0x93)).await;
    let session = fixture.authenticate().await;

    let started = std::time::Instant::now();
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;
    let elapsed = started.elapsed();

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        headers
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("1"),
        "a missing channel is safe to retry, and the header says so"
    );
    assert_eq!(
        body,
        json!({
            "error": "device reconnecting",
            "message": "this machine is reconnecting; try again in a moment",
            "retry_after_ms": 1000,
            "delivery": "not_sent",
        }),
        "a missing channel is retryable, never a silent drop"
    );
    assert!(
        elapsed >= Duration::from_millis(1900),
        "the request waits for a replacement channel before giving up: {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "the wait is bounded at two seconds: {elapsed:?}"
    );

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(503));
    assert_eq!(denied["detail"], json!("device reconnecting"));
}

#[tokio::test]
async fn an_expired_grant_is_refused() {
    let fixture = Fixture::new("mcp-expired-grant");
    let (device_id, _token) = fixture.register(&signing_key(0x94)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    fixture.advance_ms(60_000);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({ "error": "grant_expired" }));
}

#[tokio::test]
async fn a_grant_that_names_another_device_is_refused() {
    let fixture = Fixture::new("mcp-foreign-grant");
    let (device_id, _token) = fixture.register(&signing_key(0x95)).await;
    let (other_id, _) = fixture.register(&signing_key(0x96)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &other_id, 60).await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({ "error": "grant_device_mismatch" }));
}

#[tokio::test]
async fn a_tampered_grant_is_refused() {
    let fixture = Fixture::new("mcp-tampered-grant");
    let (device_id, _token) = fixture.register(&signing_key(0x97)).await;
    let session = fixture.authenticate().await;
    let mut grant = fixture.create_grant(&session, &device_id, 60).await;
    grant["grant"]["tools"] = json!(["files.write"]);

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({ "error": "invalid_grant_signature" }));
}

#[tokio::test]
async fn two_hundred_requests_against_a_wedged_device_stay_bounded_and_busy() {
    // The bounds the proxy promises: 64 frames may be queued for one socket, and no more than 32
    // requests may be in flight for one device. A wedged device cannot turn either into memory the
    // console holds without limit.
    const CHANNEL_CAP: u64 = 64;
    const IN_FLIGHT_CAP: usize = 32;

    let fixture = Fixture::with_timeout("mcp-bounded", Duration::from_millis(500));
    let server = TestServer::start(&fixture.console).await;
    // The device opens its channel and then never reads: the socket is wedged.
    let (device_id, _token, _device) =
        connected_device(&fixture, &server, &signing_key(0xc4)).await;
    let session = fixture.authenticate().await;

    let mut calls = Vec::new();
    for _ in 0..200 {
        let app = fixture.app();
        let request = post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        );
        calls.push(tokio::spawn(async move {
            send_with_headers(app, request).await
        }));
    }

    let mut busy = 0;
    let mut timed_out = 0;
    for call in calls {
        let (status, headers, body) = call.await.expect("the proxy task finishes");
        match status {
            StatusCode::SERVICE_UNAVAILABLE => {
                assert_eq!(
                    body,
                    json!({ "error": "device busy", "retry_after_ms": 250, "delivery": "not_sent" }),
                    "an over-cap request is refused, not queued"
                );
                assert_eq!(
                    headers
                        .get(header::RETRY_AFTER)
                        .and_then(|value| value.to_str().ok()),
                    Some("1"),
                    "the busy refusal is retryable and says so in the header too"
                );
                busy += 1;
            }
            StatusCode::GATEWAY_TIMEOUT => {
                assert_eq!(body, json!({ "error": "device timeout" }));
                timed_out += 1;
            }
            other => panic!("unexpected status {other}: {body}"),
        }
    }
    assert_eq!(
        busy,
        200 - IN_FLIGHT_CAP,
        "the excess is refused rather than retained"
    );
    assert_eq!(
        timed_out, IN_FLIGHT_CAP,
        "only the capped in-flight requests wait for an answer"
    );

    let (status, health) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    let peak = health["max_queued_frames"]
        .as_u64()
        .expect("health reports the queue high-water mark");
    assert!(
        peak <= CHANNEL_CAP,
        "the channel depth never exceeds its cap: {peak} > {CHANNEL_CAP}"
    );
    assert!(
        peak <= IN_FLIGHT_CAP as u64,
        "the in-flight cap keeps the queue below the channel cap: {peak}"
    );
}

#[tokio::test]
async fn a_device_that_never_answers_is_a_504() {
    let fixture = Fixture::with_timeout("mcp-timeout", Duration::from_millis(100));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0x98)).await;
    let _device = open_channel(&server, &device_id, &token)
        .await
        .expect("the device channel");
    let session = fixture.authenticate().await;

    let mut outcome = None;
    for _ in 0..40 {
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                        "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
                }),
            ),
        )
        .await;
        if status != StatusCode::SERVICE_UNAVAILABLE {
            outcome = Some((status, body));
            break;
        }
        // The upgrade callback may not have registered the channel yet; retry the cheap way.
        tokio::task::yield_now().await;
    }

    let (status, body) = outcome.expect("the channel registers and then times out");
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(body, json!({ "error": "device timeout" }));

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(504));
    assert_eq!(denied["detail"], json!("device timeout"));
}

// ---- the audit index --------------------------------------------------------------------------

/// Every audit line across the one rotation and the current file, oldest first.
fn audit_lines(fixture: &Fixture) -> Vec<Value> {
    jsonl_lines(fixture, "audit")
}

/// Every denial line across the one rotation and the current file, oldest first.
fn denial_lines(fixture: &Fixture) -> Vec<Value> {
    jsonl_lines(fixture, "denials")
}

/// Every line of one of the console's records (`audit.db`, `denials.db`), oldest first.
fn jsonl_lines(fixture: &Fixture, stem: &str) -> Vec<Value> {
    let path = fixture.config.data.join(format!("{stem}.db"));
    if !path.exists() {
        return Vec::new();
    }
    let record =
        summrise_record::Record::open_file(&path, u64::MAX).expect("the console record opens");
    record
        .read_from(0)
        .expect("the record is readable")
        .iter()
        .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
        .collect()
}

#[tokio::test]
async fn the_audit_route_requires_an_operator_session() {
    let fixture = Fixture::new("audit-no-session");

    let (status, body) = send(fixture.app(), get("/audit", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

#[tokio::test]
async fn the_audit_lists_the_newest_lines_first() {
    let fixture = Fixture::new("audit-newest-first");
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;
    let device_id = register_fixture_device(&fixture, &signing_key(0xa1)).await;
    fixture.create_grant(&session, &device_id, 60).await;

    let (status, body) = send(fixture.app(), get("/audit?limit=2", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let newest = body.as_array().expect("a list of audit lines");
    assert_eq!(newest.len(), 2);
    assert_eq!(newest[0]["kind"], json!("grant"));
    assert_eq!(newest[1]["kind"], json!("register"));
    assert_eq!(newest[0]["status"], json!(200));
    assert_eq!(newest[0]["ts_ms"], json!(START_MS));

    let (_, all) = send(fixture.app(), get("/audit", Some(&session))).await;
    let kinds: Vec<Value> = all
        .as_array()
        .expect("a list")
        .iter()
        .map(|line| line["kind"].clone())
        .collect();
    assert_eq!(
        kinds,
        vec![
            json!("grant"),
            json!("register"),
            json!("enroll"),
            json!("auth"),
            json!("enroll"),
            json!("auth")
        ],
        "one line per operator action, newest first, sign-ins included"
    );
}

// ---- the denial index -------------------------------------------------------------------------

/// Write `lines` into the console's record without going through the writer. The name is the old
/// JSONL name (`audit.jsonl` or `audit.1.jsonl`); both name the one record now.
fn seed_audit_file(fixture: &Fixture, name: &str, lines: &[Value]) {
    let stem = name.trim_end_matches(".jsonl").trim_end_matches(".1");
    let path = fixture.config.data.join(format!("{stem}.db"));
    let record =
        summrise_record::Record::open_file(&path, u64::MAX).expect("the console record opens");
    // A seed replaces what the running console has written so far, exactly as writing the old file
    // did; a second seed call for the same stem appends, as the two generations did.
    if record.meta("test_seed").expect("meta reads").is_none() {
        record.clear().expect("the seed clears the record");
        record
            .set_meta("test_seed", "1")
            .expect("the seed marker writes");
    }
    let entries: Vec<(i64, String)> = lines
        .iter()
        .map(|line| (line["ts_ms"].as_u64().unwrap_or(0) as i64, line.to_string()))
        .collect();
    record
        .append_many(&entries)
        .expect("the lines are recorded");
}

/// The audit window can be one machine's: a device filter is applied during the read, so another
/// machine's newer traffic cannot push this machine's lines out of the returned window.
#[tokio::test]
async fn the_audit_window_can_be_one_machines() {
    let fixture = Fixture::new("audit-one-machine");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let beta = "b2".repeat(32);

    // Alpha's six lines are the older generation; beta has written eight newer ones. A fleet read
    // capped at three stops inside beta's traffic, so a filter applied *after* the cap would return
    // nothing for alpha — exactly the bug the device read has to avoid.
    let alpha_lines: Vec<Value> = (0..6)
        .map(|index| {
            json!({
                "ts_ms": START_MS + index,
                "kind": "mcp",
                "device_id": alpha.as_str(),
                "status": 200,
                "tool": "terminal.list",
            })
        })
        .collect();
    let beta_lines: Vec<Value> = (0..8)
        .map(|index| {
            json!({
                "ts_ms": START_MS + 100 + index,
                "kind": "mcp",
                "device_id": beta.as_str(),
                "status": 200,
                "tool": "files.read",
            })
        })
        .collect();
    seed_audit_file(&fixture, "audit.1.jsonl", &alpha_lines);
    seed_audit_file(&fixture, "audit.jsonl", &beta_lines);

    // Without `device` the answer is the fleet's newest three, unchanged: beta's.
    let (status, body) = send(fixture.app(), get("/audit?limit=3", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let fleet = body.as_array().expect("a list of audit lines");
    assert_eq!(fleet.len(), 3);
    assert!(
        fleet.iter().all(|line| line["device_id"] == json!(beta)),
        "{fleet:?}"
    );

    // With `device`, alpha gets three of its own lines even though eight newer beta lines exist, and
    // they come newest first from the rotated generation.
    let (status, body) = send(
        fixture.app(),
        get(&format!("/audit?device={alpha}&limit=3"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mine = body.as_array().expect("a list of audit lines");
    assert_eq!(mine.len(), 3, "{mine:?}");
    assert!(
        mine.iter().all(|line| line["device_id"] == json!(alpha)),
        "{mine:?}"
    );
    let times: Vec<u64> = mine
        .iter()
        .filter_map(|line| line["ts_ms"].as_u64())
        .collect();
    assert_eq!(times, vec![START_MS + 5, START_MS + 4, START_MS + 3]);

    // More than alpha has: the scan crosses the rotation and stops at what exists.
    let (_, body) = send(
        fixture.app(),
        get(&format!("/audit?device={alpha}&limit=100"), Some(&session)),
    )
    .await;
    assert_eq!(
        body.as_array().expect("a list").len(),
        6,
        "the rotation is read when the current file has fewer matches"
    );
}

/// One audit line as a range test seeds it: the moment, the machine and the tool that tell it apart.
fn seeded_call(ts_ms: u64, device: &str, tool: &str) -> Value {
    json!({
        "ts_ms": ts_ms,
        "kind": "mcp",
        "device_id": device,
        "status": 200,
        "tool": tool,
        "caller": "client",
    })
}

/// The `ts_ms` of every line a range answer holds, newest first.
fn range_times(body: &Value) -> Vec<u64> {
    body["lines"]
        .as_array()
        .expect("a range answer holds its lines")
        .iter()
        .filter_map(|line| line["ts_ms"].as_u64())
        .collect()
}

/// **A RANGE IS A SET, NOT A FILTER.** The route returns the lines whose `ts_ms` is in `[from, to)`:
/// a line exactly at `from` belongs, a line exactly at `to` does not, and a line one millisecond
/// outside either end is not drawn. The device filter is applied to the same answer.
#[tokio::test]
async fn the_audit_range_answers_only_the_lines_inside_it() {
    let fixture = Fixture::new("audit-range");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let beta = "b2".repeat(32);
    let at = |offset: u64| START_MS + offset;
    let lines = vec![
        seeded_call(at(999), &alpha, "before-range"),
        seeded_call(at(1_000), &alpha, "at-from"),
        seeded_call(at(1_999), &beta, "inside-range"),
        seeded_call(at(2_000), &alpha, "at-to"),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}", at(1_000), at(2_000)),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        range_times(&body),
        vec![at(1_999), at(1_000)],
        "from is included, to is excluded, and the answer is newest first: {body}"
    );
    assert!(
        body.get("since_ms").is_none(),
        "the file starts before `from`, so the range is whole: {body}"
    );
    assert!(
        !body
            .get("bounded")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        "a four-line file cannot hit the scan bound: {body}"
    );
    assert_eq!(
        body["lines_read"],
        json!(4),
        "the scan reads through the line at `to` and stops on the one that proves `from`: {body}"
    );

    // The same range for one machine: the filter is the route's `device` rule, not the caller's.
    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}&device={alpha}", at(1_000), at(2_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        range_times(&body),
        vec![at(1_000)],
        "another machine's in-range line is not this machine's answer: {body}"
    );
}

/// **A RANGE OLDER THAN THE FILE SAYS WHERE COVERAGE STARTS.** A rotation keeps one older
/// generation, but a range read is current-file-only (the day read's rule): the answer names the
/// file's oldest moment as `since_ms` instead of stitching two generations into a whole.
#[tokio::test]
async fn a_range_that_starts_before_the_file_says_since_its_oldest_line() {
    let fixture = Fixture::new("audit-range-since");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let at = |offset: u64| START_MS + offset;
    // The file starts an hour after the requested start: a rotation, or a console started later.
    let file_start = at(3_600_000);
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[
            seeded_call(file_start, &alpha, "first"),
            seeded_call(file_start + 1_000, &alpha, "second"),
        ],
    );

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}", at(0), at(7_200_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(range_times(&body), vec![file_start + 1_000, file_start]);
    assert_eq!(
        body["since_ms"],
        json!(file_start),
        "the sentence can say since the file's oldest line: {body}"
    );

    // A range entirely before the file: no lines can be served, and the same start is stated
    // rather than a zero with no explanation.
    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit?from={}&to={}", at(0), at(1_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(range_times(&body), Vec::<u64>::new());
    assert_eq!(
        body["since_ms"],
        json!(file_start),
        "an empty old range says where the file begins: {body}"
    );
}

/// **THE SCAN BOUND IS STATED, NOT HIDDEN.** More than 50,000 lines sit after `from`, so the
/// backwards scan stops at its bound before proving the range's start: the answer says `bounded`
/// and names the line its coverage begins at. The HTTP limit then takes the newest slice, and
/// `at_limit` says the range held more than the window asked for.
#[tokio::test]
async fn a_range_the_scan_bound_cut_says_so() {
    let fixture = Fixture::new("audit-range-bound");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let count = 50_001u64;
    let lines: Vec<Value> = (0..count)
        .map(|index| seeded_call(START_MS + index * 1_000, &alpha, "files.read"))
        .collect();
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, body) = send(
        fixture.app(),
        get(
            &format!(
                "/audit?from={START_MS}&to={}&limit=1000",
                START_MS + 100_000_000
            ),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body.get("bounded").and_then(Value::as_bool),
        Some(true),
        "the bound stopped the scan before `from` was proven"
    );
    assert_eq!(body["scan_limit"], json!(50_000));
    assert_eq!(body["lines_read"], json!(50_000));
    assert_eq!(
        body["since_ms"],
        json!(START_MS + 1_000),
        "coverage starts at the oldest line the bound let the scan read"
    );
    assert_eq!(
        body.get("at_limit").and_then(Value::as_bool),
        Some(true),
        "the range held more lines than the 1,000-line window"
    );
    let times = range_times(&body);
    assert_eq!(times.len(), 1_000, "the HTTP limit is the drawn window");
    assert_eq!(times[0], START_MS + (count - 1) * 1_000);
    assert_eq!(times[999], START_MS + (count - 1_000) * 1_000);
}

/// A malformed range is the console's JSON refusal: one endpoint is not a range, a start at or
/// after the end is not one either, and a value that is not a moment names no range.
#[tokio::test]
async fn a_malformed_range_is_a_json_refusal() {
    let fixture = Fixture::new("audit-range-bad");
    let session = fixture.authenticate().await;

    for query in [
        "from=1000",
        "to=2000",
        "from=2000&to=1000",
        "from=abc&to=1000",
        "from=1000&to=abc",
    ] {
        let (status, body) = send(
            fixture.app(),
            get(&format!("/audit?{query}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body, json!({ "error": "invalid_range" }), "{query}");
    }
}

/// **A RANGE LEAVES AS A FILE, NOT AS A PAGE.** `GET /audit/export` answers the range's own lines as
/// JSON Lines, oldest first, with a filename that names both bounds and the headers that state what
/// the read actually covered. There is no header line in the body: every line is an audit line.
#[tokio::test]
async fn the_audit_export_is_chronological_ndjson_with_its_bounds_in_the_filename() {
    let fixture = Fixture::new("audit-export");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let beta = "b2".repeat(32);
    let at = |offset: u64| START_MS + offset;
    let lines = vec![
        seeded_call(at(999), &alpha, "before-range"),
        seeded_call(at(1_000), &alpha, "at-from"),
        seeded_call(at(1_999), &beta, "other-machine"),
        seeded_call(at(2_999), &alpha, "inside-range"),
        seeded_call(at(4_000), &alpha, "at-to"),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, headers, bytes) = send_bytes(
        fixture.app(),
        get(
            &format!(
                "/audit/export?from={}&to={}&device={alpha}",
                at(1_000),
                at(4_000)
            ),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/x-ndjson"),
        "the export is JSON Lines, not JSON and not text/plain"
    );
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some(
            "attachment; filename=\"summrise-audit-19700101T001641.000Z_to_\
             19700101T001644.000Z_a1a1a1a1a1a1.ndjson\""
        ),
        "the filename names the requested bounds and the machine's short id"
    );
    assert_eq!(
        headers
            .get("x-audit-range")
            .and_then(|value| value.to_str().ok()),
        Some("from=1001000; to=1004000"),
        "the header states the bounds the read was asked for"
    );
    assert!(
        headers.get("x-audit-since").is_none(),
        "the file starts before `from`, so there is no late start to report"
    );
    assert!(
        headers.get("x-audit-bounded").is_none(),
        "the scan reached `from`, so the bound did not cut this answer"
    );

    let text = String::from_utf8(bytes.clone()).expect("the export is UTF-8");
    assert!(
        text.ends_with('\n'),
        "every line, including the last, ends with a newline"
    );
    let exported: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("every body line is a JSON audit line"))
        .collect();
    assert_eq!(
        exported
            .iter()
            .filter_map(|line| line["ts_ms"].as_u64())
            .collect::<Vec<_>>(),
        vec![at(1_000), at(2_999)],
        "oldest first, and the other machine's in-range line is filtered out: {text}"
    );
    assert!(
        exported.iter().all(|line| line.get("sentence").is_some()),
        "the file carries the same human sentence the range query serves: {text}"
    );

    // THE SAME LINES THE RANGE QUERY RETURNS. The export is not a second selection: reverse the
    // query's newest-first answer and it must equal the file's chronological one object for object.
    let (status, range) = send(
        fixture.app(),
        get(
            &format!(
                "/audit?from={}&to={}&device={alpha}&limit=1000",
                at(1_000),
                at(4_000)
            ),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let mut newest_first = range["lines"]
        .as_array()
        .expect("the range's lines")
        .clone();
    newest_first.reverse();
    assert_eq!(
        exported, newest_first,
        "the file is the range query's lines, chronological"
    );

    // The device's short id is in the name; a fleet export has no device suffix.
    let (status, headers, _) = send_bytes(
        fixture.app(),
        get(
            &format!("/audit/export?from={}&to={}", at(1_000), at(4_000)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some(
            "attachment; filename=\"summrise-audit-19700101T001641.000Z_to_\
             19700101T001644.000Z.ndjson\""
        ),
        "a fleet export names no machine"
    );
}

/// **A FILE THAT STARTS LATE SAYS WHERE IT STARTS.** The range's start is older than the current
/// file (a rotation), so the export carries the lines the file proves and `X-Audit-Since` names the
/// moment coverage begins. The filename still names the bounds that were asked for.
#[tokio::test]
async fn an_audit_export_that_starts_before_the_file_names_its_since() {
    let fixture = Fixture::new("audit-export-since");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let at = |offset: u64| START_MS + offset;
    let file_start = at(3_600_000);
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[
            seeded_call(file_start, &alpha, "first"),
            seeded_call(file_start + 1_000, &alpha, "second"),
        ],
    );

    let (status, headers, bytes) = send_bytes(
        fixture.app(),
        get(
            &format!("/audit/export?from={}&to={}", at(0), at(7_200_000)),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get("x-audit-range")
            .and_then(|value| value.to_str().ok()),
        Some("from=1000000; to=8200000")
    );
    assert_eq!(
        headers
            .get("x-audit-since")
            .and_then(|value| value.to_str().ok()),
        Some(file_start.to_string().as_str()),
        "the header states the oldest moment the current file proves"
    );
    assert!(headers.get("x-audit-bounded").is_none());
    let text = String::from_utf8(bytes).expect("the export is UTF-8");
    let times: Vec<u64> = text
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line).expect("a JSON line")["ts_ms"]
                .as_u64()
                .expect("a moment")
        })
        .collect();
    assert_eq!(
        times,
        vec![file_start, file_start + 1_000],
        "what the file holds, in chronological order"
    );
}

/// **A RANGE THE BOUND CANNOT COVER IS REFUSED, NOT SILENTLY SHORTENED.** The scan stops at 50,000
/// lines before proving the range's start, so the route answers 413 and names the bound; a file that
/// begins in the middle of the range would be a partial history wearing the range's name.
#[tokio::test]
async fn an_audit_export_the_scan_bound_cut_is_refused_and_names_the_bound() {
    let fixture = Fixture::new("audit-export-bound");
    let session = fixture.authenticate().await;
    let alpha = "a1".repeat(32);
    let count = 50_001u64;
    let lines: Vec<Value> = (0..count)
        .map(|index| seeded_call(START_MS + index * 1_000, &alpha, "files.read"))
        .collect();
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, headers, bytes) = send_bytes(
        fixture.app(),
        get(
            &format!(
                "/audit/export?from={START_MS}&to={}",
                START_MS + 100_000_000
            ),
            Some(&session),
        ),
    )
    .await;

    assert_eq!(
        status,
        StatusCode::PAYLOAD_TOO_LARGE,
        "a range the scan bound cannot prove is refused"
    );
    assert_eq!(
        headers
            .get("x-audit-bounded")
            .and_then(|value| value.to_str().ok()),
        Some("50000"),
        "the refusal names the line bound it hit"
    );
    assert_eq!(
        headers
            .get("x-audit-range")
            .and_then(|value| value.to_str().ok()),
        Some("from=1000000; to=101000000")
    );
    assert!(
        headers.get(header::CONTENT_DISPOSITION).is_none(),
        "a refusal is not a downloadable file"
    );
    let refusal: Value =
        serde_json::from_slice(&bytes).expect("the refusal is the console's JSON error");
    assert_eq!(refusal["error"], json!("range_too_large"));
    assert!(
        refusal["message"]
            .as_str()
            .is_some_and(|message| message.contains("50,000-line scan bound")),
        "the sentence names the bound: {refusal}"
    );
}

/// The export parses its range exactly as `/audit` does: one endpoint is not a range, and a start at
/// or after the end is not one either.
#[tokio::test]
async fn a_malformed_export_range_is_a_json_refusal() {
    let fixture = Fixture::new("audit-export-bad");
    let session = fixture.authenticate().await;

    for query in [
        "from=1000",
        "to=2000",
        "from=2000&to=1000",
        "from=abc&to=1000",
    ] {
        let (status, _, bytes) = send_bytes(
            fixture.app(),
            get(&format!("/audit/export?{query}"), Some(&session)),
        )
        .await;
        let body: Value = serde_json::from_slice(&bytes).expect("a JSON refusal");
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body, json!({ "error": "invalid_range" }), "{query}");
    }
}

/// Write `count` denial lines to the current file, oldest first, without going through the writer.
fn seed_denials(fixture: &Fixture, count: usize) {
    let lines: Vec<Value> = (0..count)
        .map(|index| {
            json!({
                "ts_ms": START_MS + index as u64,
                "kind": "denied",
                "status": 401,
                "detail": format!("seeded-{index}"),
            })
        })
        .collect();
    seed_audit_file(fixture, "denials.jsonl", &lines);
}

#[tokio::test]
async fn the_denials_route_requires_an_operator_session() {
    let fixture = Fixture::new("denials-no-session");

    let (status, body) = send(fixture.app(), get("/denials", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
    let denied = denial_lines(&fixture)
        .pop()
        .expect("the refused read is itself a denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("unauthorized"));
    assert!(
        audit_lines(&fixture).is_empty(),
        "an unauthenticated read never reaches the authenticated audit"
    );
}

#[tokio::test]
async fn the_denials_list_the_newest_lines_first() {
    let fixture = Fixture::new("denials-newest-first");

    let (status, _) = send(
        fixture.app(),
        post_json("/auth", json!({ "token": "00".repeat(32) })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = send(fixture.app(), get("/fleet", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let session = fixture.authenticate().await;
    let (status, body) = send(fixture.app(), get("/denials", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let newest = body.as_array().expect("a list of denial lines");
    assert_eq!(newest.len(), 2);
    assert_eq!(newest[0]["kind"], json!("denied"));
    assert_eq!(newest[0]["detail"], json!("unauthorized"));
    assert_eq!(newest[1]["detail"], json!("bad_operator_token"));
    assert_eq!(newest[0]["ts_ms"], json!(START_MS));
}

#[tokio::test]
async fn a_denials_limit_of_one_is_the_newest_line() {
    let fixture = Fixture::new("denials-limit-one");
    let session = fixture.authenticate().await;
    seed_denials(&fixture, 2);

    let (status, body) = send(fixture.app(), get("/denials?limit=1", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let lines = body.as_array().expect("a list of denial lines");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["detail"], json!("seeded-1"));
}

#[tokio::test]
async fn a_denials_zero_limit_is_empty() {
    let fixture = Fixture::new("denials-limit-zero");
    let session = fixture.authenticate().await;
    seed_denials(&fixture, 2);

    let (status, body) = send(fixture.app(), get("/denials?limit=0", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn a_malformed_denials_limit_is_a_json_refusal() {
    let fixture = Fixture::new("denials-bad-limit");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/denials?limit=abc", Some(&session))).await;

    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        body,
        json!({ "error": "invalid_limit" }),
        "the console's JSON refusal, not axum's plain rejection"
    );
}

#[tokio::test]
async fn a_denials_limit_above_the_max_is_clamped() {
    let fixture = Fixture::new("denials-limit-clamp");
    let session = fixture.authenticate().await;
    seed_denials(&fixture, 1001);

    let (status, body) = send(fixture.app(), get("/denials?limit=100000", Some(&session))).await;

    assert_eq!(status, StatusCode::OK);
    let lines = body.as_array().expect("a list of denial lines");
    assert_eq!(lines.len(), 1000, "the index is not an unbounded read");
    assert_eq!(lines[0]["detail"], json!("seeded-1000"));
    assert_eq!(
        lines[999]["detail"],
        json!("seeded-1"),
        "the newest 1000 lines, not the oldest"
    );
}

#[tokio::test]
async fn a_missing_or_empty_denial_log_is_an_empty_list() {
    let fixture = Fixture::new("denials-empty");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/denials", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]), "no denial file has been written yet");

    seed_audit_file(&fixture, "denials.jsonl", &[]);
    let (status, body) = send(fixture.app(), get("/denials", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!([]));
}

#[tokio::test]
async fn the_grant_audit_line_records_the_destructive_flag() {
    let fixture = Fixture::new("audit-grant-destructive");
    let session = fixture.authenticate().await;
    let device_id = register_fixture_device(&fixture, &signing_key(0xa3)).await;

    fixture.create_grant(&session, &device_id, 60).await;
    fixture
        .create_grant_with_flag(&session, &device_id, &["files.write"], 60, true)
        .await;

    let lines = audit_lines(&fixture);
    let grants: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("grant"))
        .collect();
    assert_eq!(grants.len(), 2);
    assert_eq!(grants[0]["detail"], json!("allow_destructive=false"));
    assert_eq!(grants[1]["detail"], json!("allow_destructive=true"));
}

/// The audit lines as text, for "no body was logged" checks.
fn audit_text(fixture: &Fixture) -> String {
    let mut text = String::new();
    for line in audit_lines(fixture) {
        text.push_str(&line.to_string());
        text.push('\n');
    }
    text
}

/// Open a registered device's channel and wait until the upgrade callback has registered it.
///
/// **IT SENDS NO FRAME.** Since `online` means "a frame arrived recently", a socket alone is offline;
/// tests about answers and replacements want exactly that one variable. Use [`present_device`] when
/// the scenario depends on presence.
async fn connected_device(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
) -> (String, String, DeviceSocket) {
    let (device_id, token) = fixture.register(key).await;
    let mut device = open_channel(server, &device_id, &token)
        .await
        .expect("the device channel");
    // The upgrade callback registers the channel in a spawned task; give it one turn.
    tokio::task::yield_now().await;
    // The console subscribes to the device's journal as soon as the channel opens (S1). Consume that
    // first frame here so a test's next read is the traffic it is about — and a test that asserts
    // nothing reached the device is not defeated by the subscription itself.
    let first = tokio::time::timeout(Duration::from_secs(2), device.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    match &first {
        WsMessage::Text(text) if text.as_str().contains("\"events\"") => {}
        other => panic!("the first frame is the journal subscription: {other:?}"),
    }
    (device_id, token, device)
}

/// Open a registered device's channel, send the host frame a real device sends on connect, and wait
/// until the console calls it online.
///
/// The wait reads `/fleet` as an operator, so this helper creates a session; the auth line it writes
/// is why a test that counts the audit's every line keeps using [`connected_device`] instead.
async fn present_device(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
) -> (String, String, DeviceSocket) {
    let (device_id, token, mut device) = connected_device(fixture, server, key).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": [] } }).to_string(),
        ))
        .await
        .expect("the first host frame is sent");
    let session = fixture.authenticate().await;
    wait_until_online(fixture.app(), &session, &device_id).await;
    (device_id, token, device)
}

/// A device whose status frame advertises the epoch pin (`features.control_state: 1`).
///
/// The compatibility branch signs an epoch-bearing grant only for a device that advertised the
/// pin, so tests about the six-line grant bytes and epoch staleness need this setup. Waiting for
/// `/fleet` to say online is the barrier: the console records the capability in the same status
/// frame handler that makes the device online.
async fn pinned_device(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
) -> (String, String, DeviceSocket) {
    let (device_id, token, mut device) = connected_device(fixture, server, key).await;
    device
        .send(WsMessage::Text(
            json!({
                "host": { "machine": "workshop", "caps": [] },
                "features": { "control_state": 1 }
            })
            .to_string(),
        ))
        .await
        .expect("the status frame is sent");
    let session = fixture.authenticate().await;
    wait_until_online(fixture.app(), &session, &device_id).await;
    (device_id, token, device)
}

/// A device whose status frame advertises the revocation snapshot capability.
/// The three revocation tests below flip the process-wide `SUMMRISE_NODE` flag around a
/// removal; serialized so one test's cleanup cannot pull the flag out from under another's
/// removal running beside it in the same binary.
static NODE_ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn revocation_device(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
) -> (String, DeviceSocket) {
    let (device_id, _token, mut device) = connected_device(fixture, server, key).await;
    device
        .send(WsMessage::Text(
            json!({
                "host": { "machine": "workshop", "caps": [] },
                "features": { "revocations": 1 }
            })
            .to_string(),
        ))
        .await
        .expect("the status frame is sent");
    let session = fixture.authenticate().await;
    wait_until_online(fixture.app(), &session, &device_id).await;
    (device_id, device)
}

/// The persisted revocation snapshot under a fixture's data directory.
fn stored_revocations(fixture: &Fixture) -> Value {
    let text = fs::read_to_string(fixture.config.data.join("peer-revocations.json"))
        .expect("the revocation snapshot is persisted");
    serde_json::from_str(&text).expect("the snapshot is JSON")
}

/// **REMOVING A DEVICE REVOKES ITS PEER ID ONCE.** The snapshot is signed, persisted, delivered to
/// a live device that advertised it, and a second removal (404) appends nothing.
#[tokio::test]
async fn removing_a_device_revokes_its_peer_id_once() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-remove");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, mut device) = revocation_device(&fixture, &server, &signing_key(0x93)).await;
    let session = fixture.authenticate().await;

    // The node identity check is the deployment rule that makes the device id the mesh peer id.
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, body) = send(
        fixture.app(),
        delete(&format!("/fleet/{device_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let stored = stored_revocations(&fixture);
    assert_eq!(stored["v"], 1);
    assert_eq!(stored["revocation_epoch"], 1);
    assert_eq!(stored["peers"], json!([device_id]));

    // The live device received the control-only frame before its close.
    let delivered = loop {
        let value = next_json(&mut device).await;
        if value.get("revocations").is_some() {
            break value;
        }
    };
    assert!(
        delivered.get("mcp").is_none(),
        "a control frame is not a call"
    );
    assert_eq!(delivered["revocations"]["revocation_epoch"], 1);
    assert_eq!(delivered["revocations"]["peers"], json!([device_id]));

    // A second removal is a 404: the id is gone, and the snapshot does not move.
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{device_id}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let again = stored_revocations(&fixture);
    assert_eq!(again["revocation_epoch"], 1, "one removal, one bump");
    assert_eq!(again["peers"], json!([device_id]), "one entry");

    // A channel opened after the revoke is owed the snapshot on open, once it advertises it.
    let (_late_id, mut late) = revocation_device(&fixture, &server, &signing_key(0x97)).await;
    let late_frame = loop {
        let value = next_json(&mut late).await;
        if value.get("revocations").is_some() {
            break value;
        }
    };
    assert_eq!(
        late_frame["revocations"]["revocation_epoch"], 1,
        "the snapshot is delivered on open too"
    );
}

/// **AN OLD DEVICE GETS NO REVOCATION FRAME.** It never advertised the capability, so the
/// unknown control member is never sent to it: its next message after a removal is the close.
#[tokio::test]
async fn an_old_device_gets_no_revocation_frame() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-old-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x94)).await;
    let session = fixture.authenticate().await;
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{device_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT);
    loop {
        let next = tokio::time::timeout(Duration::from_secs(5), device.next())
            .await
            .expect("a frame arrives or the socket closes");
        match next {
            Some(Ok(WsMessage::Text(text))) => {
                let value: Value = serde_json::from_str(&text).expect("json");
                assert!(
                    value.get("revocations").is_none(),
                    "an old device must never see the unknown frame: {value}"
                );
            }
            Some(Ok(WsMessage::Close(_))) | None => break,
            Some(Ok(_)) => {}
            Some(Err(error)) => panic!("the socket failed: {error}"),
        }
    }
}

/// **A REVOKED IDENTITY ROTATES TO A NEW KEY AND RE-ENROLS.** The old id stays in the snapshot; a
/// new key registers under a new id and its channel opens.
#[tokio::test]
async fn a_revoked_identity_rotates_to_a_new_key_and_re_enrols() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-rotate");
    let server = TestServer::start(&fixture.console).await;
    let old_id = fixture.register(&signing_key(0x95)).await.0;
    let session = fixture.authenticate().await;
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{old_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT);

    let revoked = |id: &str| {
        stored_revocations(&fixture)["peers"]
            .as_array()
            .expect("peers")
            .iter()
            .any(|peer| peer == &json!(id))
    };
    assert!(revoked(&old_id), "the removed identity is revoked");

    let (new_id, new_token) = fixture.register(&signing_key(0x96)).await;
    assert_ne!(new_id, old_id, "a rotation is a new key, hence a new id");
    open_channel(&server, &new_id, &new_token)
        .await
        .expect("the rotated identity re-enrols and opens its channel");
    assert!(revoked(&old_id), "the old id cannot be un-revoked");
    assert!(!revoked(&new_id), "the new identity is not in the snapshot");
}

/// **A REVOKED IDENTITY CANNOT RE-REGISTER UNDER THE SAME KEY.** Removal put the id in the
/// signed snapshot; the rotation rule then in force is a new key, so the same key with a fresh
/// enrollment code is refused before the code is spent.
#[tokio::test]
async fn a_revoked_identity_cannot_re_register_under_the_same_key() {
    let _node_guard = NODE_ENV_LOCK.lock().await;
    let fixture = Fixture::new("revocation-reregister");
    let key = signing_key(0x98);
    let (old_id, _token) = fixture.register(&key).await;
    let session = fixture.authenticate().await;
    std::env::set_var("SUMMRISE_NODE", "1");
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/fleet/{old_id}"), Some(&session)),
    )
    .await;
    std::env::remove_var("SUMMRISE_NODE");
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (code, _) = fixture.enroll(&session).await;
    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("revoked_peer"));
}

/// Seed a signed snapshot naming `peers` into the fixture's data directory and reload the
/// console over it: after the reload the snapshot is the console's own loaded fact, while the
/// registrations and tokens written before the reload are still on disk.
fn seed_revoked_snapshot(fixture: &mut Fixture, peers: &[String]) {
    let stored: Value = serde_json::from_slice(
        &fs::read(fixture.config.data.join("workspace.json")).expect("the workspace file"),
    )
    .expect("the workspace is JSON");
    let workspace = stored["id"].as_str().expect("the workspace id").to_owned();
    let key = SigningKey::from_bytes(&GRANT_SEED);
    let mut snapshot = summrise_protocol::revocations::PeerRevocationsV1::new(
        &workspace,
        1,
        fixture.now_ms(),
        peers.to_vec(),
        &"00".repeat(64),
    )
    .expect("a valid revocation body");
    snapshot.signature = hex(&key.sign(snapshot.canonical_message().as_bytes()).to_bytes());
    fs::write(
        fixture.config.data.join("peer-revocations.json"),
        serde_json::to_string(&snapshot).expect("the snapshot serializes"),
    )
    .expect("the snapshot is seeded");
    fixture.console = fixture.restart();
}

/// Any audit or denial row reporting a `revoked_peer` refusal.
fn revoked_refusal_rows(fixture: &Fixture) -> Vec<Value> {
    audit_lines(fixture)
        .into_iter()
        .chain(denial_lines(fixture))
        .filter(|line| line["detail"] == json!("revoked_peer"))
        .collect()
}

/// **THE LEGACY AGGREGATE DOOR IS NOT A REVOCATION BYPASS.** A revoked peer named through an
/// aggregate token's legacy resolution gets the unknown-device wire answer, one denial row
/// saying `revoked_peer`, and no forwarded call.
#[tokio::test]
async fn a_revoked_peer_is_unknown_at_the_legacy_aggregate_door() {
    let mut fixture = Fixture::new("revoked-aggregate-door");
    let session = fixture.authenticate().await;
    let (victim, _) = fixture.register(&signing_key(0xa1)).await;
    let (_other, _other_token) = fixture.register(&signing_key(0xa2)).await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&victim),
        &["files.read"],
    )
    .await;

    seed_revoked_snapshot(&mut fixture, std::slice::from_ref(&victim));
    assert_eq!(
        stored_revocations(&fixture)["peers"],
        json!([victim]),
        "the seeded snapshot is the console's list"
    );

    let (status, body) = send(fixture.app(), aggregate_call(&token, 21, &victim)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("unknown device"),
        "the wire answer is the unknown-device one, never a revocation oracle: {message}"
    );
    let rows = revoked_refusal_rows(&fixture);
    assert!(
        rows.iter()
            .any(|line| line["device_id"] == json!(victim) && line["token_id"] == json!(token_id)),
        "one denial row says revoked_peer for the named machine: {rows:?}"
    );
    assert!(
        !audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("mcp")),
        "no call was forwarded to the revoked peer"
    );
}

/// **THE PEER DOOR GRANTS NO ROUTE TO A REVOKED PEER.** A service name that resolves to a
/// revoked peer is the bare `workspace_policy_denied` answer with a `revoked_peer` denial row,
/// and no device id or `RouteGrant` leaves the door.
#[tokio::test]
async fn a_revoked_peer_is_denied_at_the_peer_resolve_door() {
    let mut fixture = Fixture::new("revoked-peer-resolve-door");
    let (victim, victim_token) = fixture.register(&signing_key(0xb1)).await;
    let (caller_id, _) = fixture.register(&signing_key(0xb2)).await;
    let session = fixture.authenticate().await;
    let (_, created) = fixture
        .create_token(
            &session,
            &caller_id,
            "node",
            &["terminal.read", "terminal.write"],
            false,
        )
        .await;
    let caller = created["token"].as_str().expect("the secret").to_owned();

    seed_revoked_snapshot(&mut fixture, std::slice::from_ref(&victim));
    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &victim, &victim_token)
        .await
        .expect("the revoked peer's already-registered channel still opens");
    register_services(&mut device, &["terminal.read"]).await;

    let ask = json!({ "service": "terminal.read" });
    // The service registration must reach the directory before the door can resolve the name.
    for _ in 0..100 {
        let _ = send(
            fixture.app(),
            post_json_bearer("/peer/resolve", &caller, ask.clone()),
        )
        .await;
        if !revoked_refusal_rows(&fixture).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        body,
        json!({ "error": "workspace_policy_denied" }),
        "the wire answer is the bare refusal: no device id, no RouteGrant"
    );
    assert!(body.get("device").is_none(), "no device id leaves the door");
    assert!(body.get("route").is_none(), "no RouteGrant is minted");
    let rows = revoked_refusal_rows(&fixture);
    assert!(
        rows.iter()
            .any(|line| line["tool"] == json!("terminal.read")),
        "the denial row says revoked_peer for the asked service: {rows:?}"
    );
}

/// The `services` field `/fleet` serves for `device_id`, or `None` when the row omits it.
async fn fleet_services(fixture: &Fixture, session: &str, device_id: &str) -> Option<Vec<String>> {
    let row = fleet_row(fixture.app(), session, device_id).await;
    row.get("services").and_then(Value::as_array).map(|names| {
        names
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

/// Wait until `/fleet` serves exactly `expected` as the device's services.
async fn wait_for_services(
    fixture: &Fixture,
    session: &str,
    device_id: &str,
    expected: Option<&[&str]>,
) -> Option<Vec<String>> {
    let expected: Option<Vec<String>> =
        expected.map(|names| names.iter().map(|name| (*name).to_owned()).collect());
    for _ in 0..100 {
        let served = fleet_services(fixture, session, device_id).await;
        if served == expected {
            return served;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the services never became {expected:?}");
}

/// Register `names` on a device's channel, as a real device does.
async fn register_services(device: &mut DeviceSocket, names: &[&str]) {
    device
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": names } }).to_string(),
        ))
        .await
        .expect("the registration is sent");
}

/// **REGISTER ON THE CHANNEL, FORGET WITH IT.** The device's own frame fills the console's service
/// directory, a malformed one is refused whole, a replacement channel is the only claim, and a
/// dropped socket takes the names with it. An older device that sends no section stays readable.
#[tokio::test]
async fn a_device_registers_services_on_its_channel_and_they_leave_with_it() {
    let fixture = Fixture::new("services-lifecycle");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, mut device) =
        present_device(&fixture, &server, &signing_key(0x7e)).await;
    let session = fixture.authenticate().await;

    // An older device sends no section: the row is the same row, with nothing invented.
    assert_eq!(fleet_services(&fixture, &session, &device_id).await, None);

    device
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["browser", "files"] } }).to_string(),
        ))
        .await
        .expect("the registration is sent");
    assert_eq!(
        wait_for_services(&fixture, &session, &device_id, Some(&["browser", "files"])).await,
        Some(vec!["browser".to_owned(), "files".to_owned()])
    );

    // One malformed name refuses the whole registration. The marker host frame is processed
    // after it on the same socket, so waiting for the marker proves the refusal was handled.
    device
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["browser", "Nope"] } }).to_string(),
        ))
        .await
        .expect("the malformed registration is sent");
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "marker" } }).to_string(),
        ))
        .await
        .expect("the marker frame is sent");
    for _ in 0..100 {
        let row = fleet_row(fixture.app(), &session, &device_id).await;
        if row.pointer("/host/machine") == Some(&json!("marker")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        fleet_services(&fixture, &session, &device_id).await,
        Some(vec!["browser".to_owned(), "files".to_owned()]),
        "a malformed registration changes nothing"
    );

    // A replacement channel is the device's only claim: what it registers replaces the old set.
    let mut second = open_channel(&server, &device_id, &token)
        .await
        .expect("the replacement channel");
    let subscribe = tokio::time::timeout(Duration::from_secs(2), second.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    assert!(matches!(&subscribe, WsMessage::Text(text) if text.as_str().contains("\"events\"")));
    second
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": ["terminal"] } }).to_string(),
        ))
        .await
        .expect("the replacement registration is sent");
    assert_eq!(
        wait_for_services(&fixture, &session, &device_id, Some(&["terminal"])).await,
        Some(vec!["terminal".to_owned()]),
        "the replacement's claim is the whole set"
    );

    drop(second);
    assert_eq!(
        wait_for_services(&fixture, &session, &device_id, None).await,
        None,
        "a closed channel serves nothing"
    );
}

/// **A SERVICE NAME IS A ROUTE, NOT A GUESS.** An aggregate token's `device` argument may name a
/// service: exactly one machine in scope offering it is that machine, several are refused with the
/// candidates named, and none is the unknown-device refusal.
#[tokio::test]
async fn an_aggregate_device_argument_routes_a_service_name() {
    let fixture = Fixture::new("aggregate-service-route");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd1)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xd2)).await;
    let session = fixture.authenticate().await;

    // Only A offers `files` at first.
    da.send(WsMessage::Text(
        json!({ "services": { "v": 1, "names": ["files"] } }).to_string(),
    ))
    .await
    .expect("the registration is sent");
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    // One machine offers it: the call is forwarded to A and the device never sees `device`.
    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "routed", "device": "files"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("routed"));
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        answer(
            &mut da,
            &frame,
            json!({"jsonrpc": "2.0", "id": 7, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "the routed call is audited on the machine that served it: {audit:?}"
    );

    // B registers the same name: the argument is ambiguous, refused, and names both candidates.
    db.send(WsMessage::Text(
        json!({ "services": { "v": 1, "names": ["files"] } }).to_string(),
    ))
    .await
    .expect("the second registration is sent");
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "routed", "device": "files"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("ambiguous") && message.contains(&a) && message.contains(&b),
        "an ambiguous service names its bounded candidates: {message}"
    );

    // A name nobody registered stays the unknown-device refusal, not a scope refusal.
    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "routed", "device": "terminal"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown device")),
        "{body}"
    );
}

/// **A URI IS A SPELLING, NOT A NEW ROUTE.** `mcp://<service>` resolves exactly like the bare
/// service name - one holder is that machine, the argument is stripped before forwarding - and it
/// never falls back to the id/name paths, even when its authority is a device id.
#[tokio::test]
async fn a_service_uri_routes_to_the_one_machine_offering_it() {
    let fixture = Fixture::new("aggregate-service-uri-route");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe1)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xe2)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["terminal"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["terminal"])).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    // The canonical spelling and a case-insensitive scheme both reach A; the device never sees
    // the `device` argument.
    for (id, device) in [(7u64, "mcp://files"), (8, "MCP://files")] {
        let http = send(fixture.app(), aggregate_call(&token, id, device));
        let device_side = async {
            let frame = next_json(&mut da).await;
            assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("routed"));
            assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
            answer(
                &mut da,
                &frame,
                json!({"content": [{"type": "text", "text": "ok"}]}),
            )
            .await;
        };
        let ((status, body), ()) = tokio::join!(http, device_side);
        assert_eq!(status, StatusCode::OK, "{device}: {body}");
    }

    // The bare name keeps the legacy path to the same machine.
    let http = send(fixture.app(), aggregate_call(&token, 9, "files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    // A device id is not a service: the URI authority is looked up in the directory only.
    let (status, body) = send(
        fixture.app(),
        aggregate_call(&token, 10, &format!("mcp://{a}")),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["data"]["service"]["name"], json!(a));

    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "the routed calls are audited on the machine that served them: {audit:?}"
    );
}

/// Several machines in scope offering one service are never resolved by order, and a URI refusal
/// carries the versioned `ServiceRef` beside the bounded candidates.
#[tokio::test]
async fn a_service_uri_offered_by_several_machines_is_ambiguous_and_bounded() {
    let fixture = Fixture::new("aggregate-service-uri-ambiguous");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe3)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xe4)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 8, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    assert_eq!(body["error"]["data"]["device"], json!("mcp://files"));
    assert_eq!(
        body["error"]["data"]["service"],
        json!({ "v": 1, "scheme": "mcp", "name": "files" })
    );
    assert_eq!(
        body["error"]["data"]["next"]["action"],
        json!("use_machine_id")
    );
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("ambiguous") && message.contains(&a) && message.contains(&b),
        "an ambiguous service URI names its bounded candidates: {message}"
    );
}

/// A URI that names no service is the unknown-device refusal, and a holder that goes offline
/// leaves the directory exactly as the bare name does - no new offline answer is invented.
#[tokio::test]
async fn a_service_uri_names_no_machine_when_nobody_offers_it() {
    let fixture = Fixture::new("aggregate-service-uri-unknown");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe5)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xe6)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 9, "mcp://terminal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602));
    assert_eq!(body["error"]["data"]["device"], json!("mcp://terminal"));
    assert_eq!(
        body["error"]["data"]["service"],
        json!({ "v": 1, "scheme": "mcp", "name": "terminal" })
    );
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown device")),
        "{body}"
    );

    drop(da);
    wait_for_services(&fixture, &session, &a, None).await;
    let (status, body) = send(fixture.app(), aggregate_call(&token, 10, "mcp://files")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

/// **THE SCHEME BELONGS TO A DOOR.** At the MCP door `panel://` is a 400 that names the panel
/// door, and a `://` value that does not parse is a URI refusal, never a device lookup.
#[tokio::test]
async fn a_panel_uri_at_the_mcp_door_is_refused_with_the_door_that_serves_it() {
    let fixture = Fixture::new("aggregate-service-uri-door");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xe7)).await;
    let session = fixture.authenticate().await;
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let panel = format!("panel://{a}");
    let (status, body) = send(fixture.app(), aggregate_call(&token, 11, &panel)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602));
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("panel://")
            && message.contains("mcp://")
            && message.contains("device panel"),
        "the wrong-door refusal names the door that serves it: {message}"
    );
    assert_eq!(body["error"]["data"]["device"], json!(panel));
    assert_eq!(
        body["error"]["data"]["service"],
        json!({ "v": 1, "scheme": "panel", "name": a })
    );

    // Each malformed marker value is a 400 about the URI, with the value as sent and no
    // `service` member: nothing parsed.
    for (id, device) in [
        (12u64, "http://files"),
        (13, "mcp://"),
        (14, "mcp://files/read"),
    ] {
        let (status, body) = send(fixture.app(), aggregate_call(&token, id, device)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{device}: {body}");
        assert_eq!(body["error"]["code"], json!(-32602), "{device}");
        assert_eq!(body["error"]["data"]["device"], json!(device), "{device}");
        assert!(
            body["error"]["data"].get("service").is_none(),
            "{device}: {body}"
        );
    }
}

/// **A URI IS A SPELLING, NOT A CREDENTIAL.** The token's allow-list still decides which holders
/// count: an out-of-scope machine offering the name is the unknown refusal (never a hint), and a
/// service held by an allowed machine resolves even when another machine also offers it.
#[tokio::test]
async fn a_service_uri_adds_no_reach_beyond_the_tokens_allow_list() {
    let fixture = Fixture::new("aggregate-service-uri-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xe8)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xe9)).await;
    let session = fixture.authenticate().await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    // A is the token's only device; B is registered in the workspace but not in scope.
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 15, "mcp://files")).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an out-of-scope holder is not a hint: {body}"
    );
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        !message.contains(&b),
        "the refusal names no machine outside the token: {message}"
    );
    assert_eq!(body["error"]["data"]["service"]["name"], json!("files"));

    // A offers the same name: the allowed holder wins, and the other machine is not ambiguous.
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let http = send(fixture.app(), aggregate_call(&token, 16, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// **NOTHING OUTSIDE THE CALLER'S WORKSPACE IS NAMED.** A registry row owned by another
/// workspace is not a holder and not a hint: a URI that resolves nothing answers exactly like an
/// unknown name, and the refusal carries neither that machine's id nor its workspace's.
#[tokio::test]
async fn a_service_uri_never_names_another_workspaces_machine() {
    let mut fixture = Fixture::new("aggregate-service-uri-foreign");
    let session = fixture.authenticate().await;
    let (a, ta) = fixture.register(&signing_key(0xeb)).await;
    let (b, _tb) = fixture.register(&signing_key(0xec)).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    // Move B's row to another workspace, as an external registry edit would: the token still
    // lists B, but the registry no longer serves B to this workspace.
    let path = fixture.config.data.join("devices.json");
    let foreign = "f0".repeat(16);
    let rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|mut row| {
            if row["id"] == json!(b) {
                row["owner"] = json!(foreign);
            }
            row
        })
        .collect();
    assert_eq!(rows.len(), 2, "both rows are kept");
    fs::write(
        &path,
        serde_json::to_vec(&rows).expect("the registry serializes"),
    )
    .expect("the registry is writable");
    fixture.console = fixture.restart();

    let server = TestServer::start(&fixture.console).await;
    let mut da = open_channel(&server, &a, &ta)
        .await
        .expect("the device channel");
    tokio::task::yield_now().await;
    let first = tokio::time::timeout(Duration::from_secs(2), da.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    assert!(
        matches!(&first, WsMessage::Text(text) if text.as_str().contains("\"events\"")),
        "the first frame is the journal subscription: {first:?}"
    );
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;

    // `files` routes to A; a name nobody here offers is unknown, and neither answer names B.
    let http = send(fixture.app(), aggregate_call(&token, 19, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = send(fixture.app(), aggregate_call(&token, 20, "mcp://terminal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let rendered = body.to_string();
    assert!(
        !rendered.contains(&b),
        "the foreign machine is not named: {rendered}"
    );
    assert!(
        !rendered.contains(&foreign),
        "its workspace is not named: {rendered}"
    );
}

/// The workspace profile is checked on the device a URI resolved to, exactly as for a bare name:
/// `strict` refuses it until the workspace grants that device.
#[tokio::test]
async fn a_service_uri_is_still_checked_by_the_workspace_policy() {
    let fixture = Fixture::new("aggregate-service-uri-policy");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xea)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, body) = send(fixture.app(), aggregate_call(&token, 17, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));

    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/grants", &session, json!({ "device_id": a })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let http = send(fixture.app(), aggregate_call(&token, 18, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn an_operator_mcp_call_is_one_audit_line_without_its_payload() {
    let fixture = Fixture::new("audit-mcp");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa2)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "files.read",
            "arguments": { "path": "request-body-marker-7c1f" },
        },
    });
    let response = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "result": { "content": "response-body-marker-9d2e" },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, response.clone()).await;
    };
    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body, response);

    let lines = audit_lines(&fixture);
    let kinds: Vec<Value> = lines.iter().map(|line| line["kind"].clone()).collect();
    assert_eq!(
        kinds,
        vec![
            json!("auth"),
            json!("enroll"),
            json!("register"),
            // The channel's own join: a console fact, not a call, and not what this test counts.
            json!("device"),
            json!("auth"),
            json!("grant"),
            json!("mcp")
        ],
        "one line per operator action, plus the channel boundary"
    );
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["status"], json!(200));
    assert_eq!(mcp["device_id"], json!(device_id));
    assert_eq!(mcp["ts_ms"], json!(START_MS));
    assert_eq!(
        mcp["tool"],
        json!("files.read"),
        "the audit names the tool a forwarded call used"
    );
    assert!(
        mcp.get("detail").is_none(),
        "a result needs no detail: {mcp}"
    );
    assert!(
        mcp.get("token_id").is_none(),
        "the operator route names no token: {mcp}"
    );

    let text = audit_text(&fixture);
    for marker in ["request-body-marker-7c1f", "response-body-marker-9d2e"] {
        assert!(
            !text.contains(marker),
            "the audit must never carry a payload body, found {marker}: {text}"
        );
    }
}

/// **A TOOL-CALL ERROR ENVELOPE IS ALSO A REFUSAL.** A device that predates MCP's `isError` answers
/// a refused `tools/call` with a JSON-RPC error envelope. The caller still reads it unchanged (HTTP
/// 200), but the audit must not draw it green: the envelope's message is the bounded reason, and its
/// `data` is still not the audit's.
#[tokio::test]
async fn a_tool_call_error_envelope_is_a_refusal_in_the_audit() {
    let fixture = Fixture::new("audit-mcp-error");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa3)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "files.read",
            "arguments": { "path": "error-request-marker-4f8a" },
        },
    });
    let error = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {
            "code": -32601,
            "message": "files.read: no such file",
            "data": { "detail": "error-data-marker-2e5d" },
        },
    });

    let proxy = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({ "device_id": device_id, "grant": grant, "request": request }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        let reply = json!({ "id": frame["id"].clone(), "error": error.clone() });
        device
            .send(WsMessage::Text(reply.to_string()))
            .await
            .expect("the device answers with an error envelope");
    };
    let ((status, body), ()) = tokio::join!(proxy, device_side);

    assert_eq!(status, StatusCode::OK, "a JSON-RPC error is an answer");
    assert_eq!(body, error);

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["kind"], json!("mcp"));
    assert_eq!(
        mcp["status"],
        json!(424),
        "a refused tool call is refused: {mcp}"
    );
    assert_eq!(mcp["tool"], json!("files.read"));
    assert_eq!(
        mcp["detail"],
        json!("files.read: no such file"),
        "the envelope's message is the bounded reason: {mcp}"
    );

    let text = audit_text(&fixture);
    for marker in ["error-request-marker-4f8a", "error-data-marker-2e5d"] {
        assert!(
            !text.contains(marker),
            "the audit must never carry a payload body, found {marker}: {text}"
        );
    }
}

/// A JSON-RPC error envelope on a method that is not a `tools/call` is an answer the caller reads,
/// not a tool refusal: `ping`, `initialize` and `tools/list` keep their 200 line and their code.
#[tokio::test]
async fn a_non_tool_error_envelope_keeps_a_200_audit_line() {
    let fixture = Fixture::new("audit-mcp-protocol-error");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa4)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    for (id, method) in [(21u64, "ping"), (22, "initialize"), (23, "tools/list")] {
        let request = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": {},
        });
        let error = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": "no such method" },
        });
        let proxy = send(
            fixture.app(),
            post_json_bearer(
                "/mcp",
                &session,
                json!({ "device_id": device_id, "grant": grant.clone(), "request": request }),
            ),
        );
        let device_side = async {
            let frame = next_json(&mut device).await;
            let reply = json!({ "id": frame["id"].clone(), "error": error.clone() });
            device
                .send(WsMessage::Text(reply.to_string()))
                .await
                .expect("the device answers with an error envelope");
        };
        let ((status, body), ()) = tokio::join!(proxy, device_side);
        assert_eq!(status, StatusCode::OK, "{method}: {body}");

        let lines = audit_lines(&fixture);
        let mcp = lines.last().expect("the mcp line");
        assert_eq!(mcp["kind"], json!("mcp"), "{method}: {mcp}");
        assert_eq!(
            mcp["status"],
            json!(200),
            "{method} is not a tool call: {mcp}"
        );
        assert_eq!(
            mcp["detail"],
            json!("jsonrpc error -32601"),
            "{method}: {mcp}"
        );
        assert!(mcp.get("tool").is_none(), "{method}: {mcp}");
    }
}

/// **A TOOL-LEVEL FAILURE IS NOT A GREEN ROW.** MCP carries it inside a successful exchange —
/// `isError: true` in a 200 result, with the reason in the text — so the old "a result is ok" rule
/// recorded a program that never started as a success. The audit must name the call as failed and
/// keep the device's reason, bounded like every other detail.
#[tokio::test]
async fn a_run_that_cannot_start_is_a_failed_audit_line_with_its_reason() {
    let fixture = Fixture::new("audit-run-missing-program");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5a)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 9,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "audit5-no-such-program" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("runs.exec"),
        "{frame}"
    );
    let reason = "runs.exec: program not found";
    // The device's actual answer to a missing program: a tool-level `isError` result inside the
    // JSON-RPC response, not an error envelope.
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(9), reason, true),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(
        status,
        StatusCode::OK,
        "a tool refusal is still an MCP result: {body}"
    );
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    assert_eq!(
        body["result"]["content"][0]["text"],
        json!(reason),
        "{body}"
    );

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["kind"], json!("mcp"));
    assert_eq!(mcp["tool"], json!("runs.exec"));
    assert_eq!(mcp["status"], json!(424), "not a green row: {mcp}");
    assert_eq!(
        mcp["detail"],
        json!(reason),
        "the audit keeps the device's own reason: {mcp}"
    );
    assert_eq!(
        body["result"]["content"][0]["text"], mcp["detail"],
        "the form shows the reason the audit keeps: the same text, prefixed by the same sentence"
    );
}

/// The device's actual answer for a run that exits 2: a tool-level `isError` whose text is the
/// device's own exited sentence. The audit must record the same verdict and the same reason.
#[tokio::test]
async fn a_run_that_exits_non_zero_is_a_failed_audit_line_from_the_device_iserror() {
    let fixture = Fixture::new("audit-run-exit-2-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5e)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 13,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "sh", "args": ["-c", "exit 2"] },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let reason = "runs.exec: run run-2 exited 2 in 7 ms";
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(13), reason, true),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    assert_eq!(
        body["result"]["content"][0]["text"],
        json!(reason),
        "{body}"
    );

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["tool"], json!("runs.exec"));
    assert_eq!(mcp["status"], json!(424), "exit 2 is not a success: {mcp}");
    assert_eq!(
        mcp["detail"],
        json!(reason),
        "the audit keeps the device's exited sentence: {mcp}"
    );
}

/// A device older than the `isError` rule answers a failed run as an ordinary value; the console
/// reads the exit code itself, so the record is right before the fleet upgrades.
#[tokio::test]
async fn a_run_that_exits_non_zero_is_a_failed_audit_line_even_without_iserror() {
    let fixture = Fixture::new("audit-run-exit-2");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5b)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 10,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "false" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let run = json!({
        "id": "run-2",
        "exit_code": 2,
        "timed_out": false,
        "duration_ms": 7,
        "stdout": "",
        "stderr": "",
        "truncated": false,
        "history_recorded": true,
    });
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(10), &run.to_string(), false),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["isError"],
        json!(false),
        "the old device did not mark it: {body}"
    );

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["tool"], json!("runs.exec"));
    assert_eq!(mcp["status"], json!(424), "exit 2 is not a success: {mcp}");
    assert_eq!(
        mcp["detail"],
        json!("run run-2 exited 2 in 7 ms"),
        "the reason names the exit status: {mcp}"
    );
}

/// A run that exits zero is the one success a run can report: 200, its own sentence, and its exit
/// fact as the detail.
#[tokio::test]
async fn a_run_that_exits_zero_stays_a_successful_line() {
    let fixture = Fixture::new("audit-run-exit-0");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5c)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 11,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "true" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let run = json!({
        "id": "run-0",
        "exit_code": 0,
        "timed_out": false,
        "duration_ms": 3,
        "stdout": "",
        "stderr": "",
        "truncated": false,
        "history_recorded": true,
    });
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(11), &run.to_string(), false),
    )
    .await;

    let (status, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(false), "{body}");

    let lines = audit_lines(&fixture);
    let mcp = lines.last().expect("the mcp line");
    assert_eq!(mcp["status"], json!(200), "a zero exit is a success: {mcp}");
    assert_eq!(mcp["detail"], json!("run run-0 exited 0 in 3 ms"));
}

/// The live row says the same thing the audit file will: the failure sentence, the failed flag and
/// the reason. The form prefixes the same reason with the same sentence.
#[tokio::test]
async fn a_failed_run_reaches_the_stream_as_a_failure_with_its_reason() {
    let fixture = Fixture::new("activity-run-failure");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5d)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let request_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &request_session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 12,
                        "method": "tools/call",
                        "params": {
                            "name": "runs.exec",
                            "arguments": { "command": "audit5-no-such-program" },
                        },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let reason = "runs.exec: program not found";
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(12), reason, true),
    )
    .await;
    let (status, _) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "Could not run the command").await;
    assert!(
        seen.contains("\"sentence\":\"Could not run the command\""),
        "the row says the same thing the form does: {seen}"
    );
    assert!(
        seen.contains("\"ok\":false"),
        "a tool refusal is a failure: {seen}"
    );
    assert!(
        seen.contains("\"status\":424"),
        "the live row carries the audit's status: {seen}"
    );
    assert!(
        seen.contains(&format!("\"detail\":\"{reason}\"")),
        "the reason reaches the page: {seen}"
    );
}

#[tokio::test]
async fn a_bad_operator_token_is_a_denial_line_not_an_audit_line() {
    let fixture = Fixture::new("denial-bad-operator-token");

    let (status, _) = send(
        fixture.app(),
        post_json("/auth", json!({ "token": "00".repeat(32) })),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("bad_operator_token"));
    assert!(
        denied.get("device_id").is_none(),
        "a token refusal names no device: {denied}"
    );
    assert!(
        audit_lines(&fixture).is_empty(),
        "an unauthenticated refusal never reaches the authenticated audit"
    );
}

#[tokio::test]
async fn a_request_without_an_operator_session_is_a_denial_line() {
    let fixture = Fixture::new("denial-bad-session");

    let (status, _) = send(
        fixture.app(),
        post_json(
            "/mcp",
            json!({
                "device_id": "ab".repeat(32),
                "grant": {
                    "grant": {
                        "device_id": "ab".repeat(32),
                        "tools": ["files.read"],
                        "expires_at_ms": START_MS + 60_000,
                        "allow_destructive": false,
                    },
                    "signature": "00".repeat(64),
                },
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("unauthorized"));
    assert!(audit_lines(&fixture).is_empty());
}

#[tokio::test]
async fn a_spent_enrollment_code_is_a_denial_with_the_device_id() {
    let fixture = Fixture::new("denial-spent-code");
    let key = signing_key(0xa4);
    let session = fixture.authenticate().await;
    let (code, _) = fixture.enroll(&session).await;
    let (status, _) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = fixture
        .register_with_code(&key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("unknown_code"));

    // The successful registration is an authenticated action; the replay proves no credential and
    // is a denial.
    let audit = audit_lines(&fixture);
    let kinds: Vec<Value> = audit.iter().map(|line| line["kind"].clone()).collect();
    assert_eq!(
        kinds,
        vec![json!("auth"), json!("enroll"), json!("register")],
        "the sign-in, then the actions it bought"
    );

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(403));
    assert_eq!(denied["detail"], json!("unknown_code"));
    assert_eq!(
        denied["device_id"],
        json!(public_hex(&key)),
        "the denied registration names the key it tried to use"
    );
}

#[tokio::test]
async fn an_expired_grant_is_audited_as_denied_with_its_reason() {
    let fixture = Fixture::new("audit-expired-grant");
    let (device_id, _token) = fixture.register(&signing_key(0xa5)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    fixture.advance_ms(60_000);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
            "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "tools/list" },
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], json!("grant_expired"));

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(403));
    assert_eq!(denied["detail"], json!("grant_expired"));
    assert_eq!(denied["device_id"], json!(device_id));
}

#[tokio::test]
async fn a_channel_with_a_bad_device_token_is_a_denial_line() {
    let fixture = Fixture::new("denial-bad-device-token");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token) = fixture.register(&signing_key(0xa6)).await;

    let error = open_channel(&server, &device_id, &"cd".repeat(32))
        .await
        .expect_err("a wrong device token is refused");
    assert_eq!(http_status(&error), Some(401));

    let denied = denial_lines(&fixture).pop().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(401));
    assert_eq!(denied["detail"], json!("bad_device_token"));
    assert_eq!(denied["device_id"], json!(device_id));
    assert_eq!(
        audit_lines(&fixture).len(),
        3,
        "the registration's sign-in, enroll and register lines are the audit lines"
    );
}

#[tokio::test]
async fn the_audit_cap_prunes_the_oldest_lines_and_keeps_the_newest() {
    const CAP: u64 = 200;
    let fixture = Fixture::with_audit_cap("audit-retention", CAP);
    let session = fixture.authenticate().await;
    for _ in 0..40 {
        let (status, _) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({
                    "device_id": "ab".repeat(32),
                    "tools": ["files.read"],
                    "expires_in_s": 60,
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    let record = summrise_record::Record::open_file(fixture.config.data.join("audit.db"), u64::MAX)
        .expect("the audit record opens");
    assert!(
        record.last_seq() >= 40,
        "every action was recorded: {}",
        record.last_seq()
    );
    assert!(
        record.oldest_seq() > 1,
        "the cap pruned the oldest lines: {}",
        record.oldest_seq()
    );
    assert!(
        !fixture.config.data.join("audit.1.jsonl").exists(),
        "a record has no rotated generation"
    );

    let (status, body) = send(fixture.app(), get("/audit?limit=1000", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let lines = body.as_array().expect("a list of audit lines");
    assert!(!lines.is_empty());
    assert!(
        lines.len() < 40,
        "the pruned lines are not accumulated: {} lines",
        lines.len()
    );
    let newest = record.newest(1).expect("the newest row");
    let newest: Value = serde_json::from_str(&newest[0].json).expect("the newest row is JSON");
    assert_eq!(
        lines[0]["ts_ms"], newest["ts_ms"],
        "the answer starts at the record's newest row"
    );
    assert_eq!(lines[0]["kind"], newest["kind"]);
}

// ---- the audit source -------------------------------------------------------------------------

/// `/audit/source` names the file it reads, its size and the moments of its first and last lines,
/// and the retention rule as the fixture configured it. With no `audit.1.jsonl`, the rotated
/// predecessor is omitted: a page must not draw an older generation the disk does not have.
#[tokio::test]
async fn the_audit_source_reports_the_record_and_omits_a_rotation() {
    const CAP: u64 = 4096;
    let fixture = Fixture::with_audit_cap("audit-source-current", CAP);
    let session = fixture.authenticate().await;
    let lines = vec![
        json!({ "ts_ms": START_MS + 1_000, "kind": "auth", "status": 200 }),
        json!({ "ts_ms": START_MS + 2_000, "kind": "auth", "status": 200 }),
    ];
    seed_audit_file(&fixture, "audit.jsonl", &lines);

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["file"], json!("audit.db"));
    assert!(
        body["bytes"].as_u64().is_some_and(|bytes| bytes > 0),
        "the record has a size: {body}"
    );
    assert_eq!(body["oldest_ts_ms"], json!(START_MS + 1_000));
    assert_eq!(body["newest_ts_ms"], json!(START_MS + 2_000));
    assert_eq!(
        body["max_bytes"],
        json!(CAP),
        "the cap is the fixture's configured one, not the 8 MiB default: {body}"
    );
    assert_eq!(
        body["rotations"],
        json!(0),
        "a record has no generations: {body}"
    );
    assert!(
        body.get("rotated").is_none(),
        "no predecessor exists, so the answer must omit it: {body}"
    );
}

/// The size `/audit/source` reports is the quantity the cap governs: the retained rows' JSON
/// bytes, never the SQLite file's page overhead. The budget is a row budget, so a file whose pages
/// push it past `max_bytes` while its rows fit must not read as an over-cap audit.
#[tokio::test]
async fn the_audit_source_size_is_within_its_cap() {
    const CAP: u64 = 2_048;
    let fixture = Fixture::with_audit_cap("audit-source-cap", CAP);
    let session = fixture.authenticate().await;
    for _ in 0..40 {
        let (status, _) = send(
            fixture.app(),
            post_json_bearer(
                "/grants",
                &session,
                json!({
                    "device_id": "ab".repeat(32),
                    "tools": ["files.read"],
                    "expires_in_s": 60,
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    let file_bytes = std::fs::metadata(fixture.config.data.join("audit.db"))
        .expect("the record exists")
        .len();
    assert!(
        file_bytes > CAP,
        "the fixture overflows the cap in pages: {file_bytes} > {CAP}"
    );

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["max_bytes"], json!(CAP));
    let bytes = body["bytes"].as_u64().expect("the answer has a size");
    assert!(bytes > 0, "a record with rows has a size: {body}");
    assert!(
        bytes <= CAP,
        "the reported size is the capped rows, not the file's pages: {body}"
    );

    let record = summrise_record::Record::open_file(fixture.config.data.join("audit.db"), u64::MAX)
        .expect("the audit record opens");
    assert!(
        record.last_seq() >= 40,
        "the sequence is monotonic: {}",
        record.last_seq()
    );
    assert!(
        record.oldest_seq() > 1,
        "the oldest rows were pruned, not the newest: {}",
        record.oldest_seq()
    );
    assert!(
        !record.newest(1).expect("the newest row reads").is_empty(),
        "the newest row is still readable"
    );
}

/// The record's span is its own oldest and newest row, not a generation's: the page states one
/// history, and there is no older file to name.
#[tokio::test]
async fn the_audit_source_reports_the_records_span() {
    let fixture = Fixture::new("audit-source-span");
    let session = fixture.authenticate().await;
    seed_audit_file(
        &fixture,
        "audit.1.jsonl",
        &[
            json!({ "ts_ms": START_MS - 5_000, "kind": "auth", "status": 200 }),
            json!({ "ts_ms": START_MS - 4_000, "kind": "auth", "status": 200 }),
        ],
    );
    seed_audit_file(
        &fixture,
        "audit.jsonl",
        &[json!({ "ts_ms": START_MS + 1_000, "kind": "auth", "status": 200 })],
    );

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(
        body["oldest_ts_ms"],
        json!(START_MS - 5_000),
        "the record's oldest row, across both old names: {body}"
    );
    assert_eq!(body["newest_ts_ms"], json!(START_MS + 1_000));
    assert!(body.get("rotated").is_none(), "there is one record: {body}");
}

/// A record with rows reports its file; there is no "unreadable generation" to omit, because the
/// record is opened once and its facts come from the handle.
#[tokio::test]
async fn the_audit_source_reports_the_record_it_reads() {
    let fixture = Fixture::new("audit-source-fresh");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/audit/source", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the source read: {body}");
    assert_eq!(body["file"], json!("audit.db"));
    assert_eq!(
        body["max_bytes"],
        json!(8 * 1024 * 1024),
        "the retention rule is configured, not read from the record: {body}"
    );
    assert_eq!(body["rotations"], json!(0));
}

#[tokio::test]
async fn a_request_that_arrives_between_channels_waits_for_the_next_one() {
    let fixture = Fixture::new("channel-reconnect-wait");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token) = fixture.register(&signing_key(0xb1)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id.clone(),
            "request": { "jsonrpc": "2.0", "id": 7, "method": "tools/list" },
        }),
    );
    let started = std::time::Instant::now();
    let proxy = tokio::spawn(async move { send(app, request).await });

    // No channel is live when the request arrives. The device dials back in well inside the
    // two-second bound, and the queued exchange runs on the channel that replaces it.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut device = open_channel(&server, &device_id, &token)
        .await
        .expect("the replacement channel");
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 7, "result": { "ok": true } }),
    )
    .await;

    let (status, body) = proxy.await.expect("the proxy task finishes");
    assert_eq!(status, StatusCode::OK, "mcp: {body}");
    assert_eq!(body["result"], json!({ "ok": true }));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the new channel was found inside the bound: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_replaced_channel_fails_an_in_flight_request_as_502_without_retry_after() {
    let fixture = Fixture::new("channel-replaced-in-flight");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id.clone(),
            "request": { "jsonrpc": "2.0", "id": 7, "method": "tools/list" },
        }),
    );
    let started = std::time::Instant::now();
    let proxy = tokio::spawn(async move { send_with_headers(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["method"],
        json!("tools/list"),
        "the request really was written to the old channel"
    );

    let _replacement = open_channel(&server, &device_id, &token)
        .await
        .expect("the replacement channel");

    let (status, headers, body) = proxy.await.expect("the proxy task finishes");
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "a frame that was written and never answered is a gateway fault"
    );
    assert!(
        headers.get(header::RETRY_AFTER).is_none(),
        "the device may have executed it: the answer must not tell the client to retry"
    );
    assert_eq!(
        body,
        json!({ "error": "device disconnected" }),
        "an unanswered frame is not falsely retryable"
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the in-flight request failed inside the bound: {:?}",
        started.elapsed()
    );

    let lines = audit_lines(&fixture);
    let denied = lines.last().expect("the denial line");
    assert_eq!(denied["kind"], json!("denied"));
    assert_eq!(denied["status"], json!(502));
    assert_eq!(denied["detail"], json!("device disconnected"));
}

#[tokio::test]
async fn a_channel_that_dies_mid_request_is_502() {
    let fixture = Fixture::new("channel-dies-in-flight");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb3)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id,
            "request": { "jsonrpc": "2.0", "id": 7, "method": "tools/list" },
        }),
    );
    let proxy = tokio::spawn(async move { send_with_headers(app, request).await });

    let _frame = next_json(&mut device).await;
    drop(device);

    let (status, headers, body) = tokio::time::timeout(Duration::from_secs(5), proxy)
        .await
        .expect("the proxy returns when its channel dies")
        .expect("the proxy task finishes");
    assert_eq!(
        status,
        StatusCode::BAD_GATEWAY,
        "a channel that closed is an unknown outcome, not a retryable outage"
    );
    assert!(
        headers.get(header::RETRY_AFTER).is_none(),
        "the outcome is unknown; no retry hint"
    );
    assert_eq!(body, json!({ "error": "device disconnected" }));
}

#[tokio::test]
async fn unauthenticated_denials_are_rated_and_cannot_rotate_the_audit() {
    const CAP: u64 = 200;
    let fixture = Fixture::with_audit_cap("denial-rate-limit", CAP);
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;

    for _ in 0..200 {
        let (status, _) = send(fixture.app(), get("/fleet", None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    // The authenticated index is untouched: one enroll line, no rotation, no denial text.
    let audit = audit_lines(&fixture);
    assert_eq!(
        audit.len(),
        2,
        "the sign-in and the enroll: authenticated actions, no denial"
    );
    assert_eq!(audit[0]["kind"], json!("auth"));
    assert_eq!(audit[1]["kind"], json!("enroll"));
    assert!(
        !fixture.config.data.join("audit.1.jsonl").exists(),
        "unauthenticated traffic must not rotate the audit"
    );
    assert!(!audit_text(&fixture).contains("unauthorized"));

    // The denial log holds the first window and suppresses the rest.
    let denials = denial_lines(&fixture);
    assert_eq!(
        denials.len(),
        100,
        "one window holds at most 100 lines; the summary arrives with the next window"
    );
    for line in &denials {
        assert_eq!(line["kind"], json!("denied"));
        assert_eq!(line["status"], json!(401));
        assert_eq!(line["detail"], json!("unauthorized"));
    }

    // The window rolls on the injected clock: one summary accounts for the 100 suppressed, then the
    // new window's first line is written.
    fixture.advance_ms(60_000);
    let (status, _) = send(fixture.app(), get("/fleet", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denials = denial_lines(&fixture);
    assert_eq!(denials.len(), 102);
    let summary = &denials[100];
    assert_eq!(summary["kind"], json!("denied"));
    assert_eq!(summary["status"], json!(429));
    assert_eq!(summary["detail"], json!("suppressed 100"));
    assert_eq!(summary["ts_ms"], json!(START_MS + 60_000));
    assert_eq!(denials[101]["status"], json!(401));
}

// ---- the root and the login link ----------------------------------------------------------------

#[tokio::test]
async fn the_root_is_the_react_workspace_unless_a_login_code_is_riding_on_it() {
    let fixture = Fixture::new("root-react");

    let (status, _, page) = send_text(fixture.app(), get("/", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("id=\"root\""),
        "the root is the React workspace"
    );

    // `--login-link` puts a one-time code in the query; the `/next` shim redeems it, so that
    // request must keep going there with the query intact.
    let (status, headers, _) = send_text(fixture.app(), get("/?code=one-time", None)).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/next?code=one-time")
    );
}

#[tokio::test]
async fn the_served_tool_catalogue_is_the_registry() {
    // The page fetches /tools instead of carrying a copy; this is the route it fetches. The list must be
    // the device's own registry — 38 tools, same order, same sentences — or the grant form would offer
    // a surface the device does not have (or miss one it does).
    let fixture = Fixture::new("page-tools");
    let session = fixture.authenticate().await;
    let (status, tools) = send(fixture.app(), get("/tools", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let served: Vec<&str> = tools
        .as_array()
        .expect("a list")
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name"))
        .collect();
    let declared: Vec<&str> = summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| tool.name)
        .collect();
    assert_eq!(served, declared, "the console serves the device's registry");
    for tool in tools.as_array().expect("a list") {
        let name = tool["name"].as_str().expect("a name");
        let expected = summrise_core::registry::tool(name).expect("the tool is in the registry");
        assert_eq!(tool["description"], expected.description, "{name}");
        assert_eq!(tool["destructive"], expected.destructive, "{name}");
    }

    // The React page fetches this route; there is no second copy of the registry in the console.
}

#[tokio::test]
async fn the_tool_catalogue_is_not_served_without_an_operator() {
    let fixture = Fixture::new("page-tools-gate");
    let (status, _) = send(fixture.app(), get("/tools", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_react_page_is_served_as_one_embedded_html_file() {
    let fixture = Fixture::new("page-react");
    // `/app` is the React page during the migration; it is one file and carries no data of its own.
    let (status, _, page) = send_text(fixture.app(), get("/app", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("id=\"root\""));
    assert!(page.contains("<title>Summrise console"));
}

#[tokio::test]
async fn the_session_probe_says_what_it_made_of_the_access_header() {
    let fixture = Fixture::new("session-access-report");

    let (status, body) = send(fixture.app(), get("/session", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], false);
    assert_eq!(body["access"]["configured"], false);
    assert_eq!(body["access"]["header"], false);

    // A header that is present but cannot be verified must not read as "no header": the page's
    // sentence differs, and so does the thing the operator should do about it.
    let request = Request::builder()
        .method("GET")
        .uri("/session")
        .header("cf-access-jwt-assertion", "not-a-jwt")
        .body(Body::empty())
        .expect("the request builds");
    let (status, body) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["access"]["configured"], false);
    assert_eq!(body["access"]["header"], true);
}

/// Cloudflare Access is the identity in front of the console. An operator the edge already
/// authenticated was never given a token to type, so a verified header on the login-link shim must
/// mint the same session cookie the React page reads.
#[tokio::test]
async fn a_verified_access_request_signs_in_without_a_token() {
    let fixture = Fixture::with_access("access-sign-in");
    let request = Request::builder()
        .method("GET")
        .uri("/next")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");

    let (status, headers, _) = send_text(fixture.app(), request).await;

    assert_eq!(status, StatusCode::SEE_OTHER);
    let cookie = headers
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("the answer sets the session it just minted");
    assert!(cookie.starts_with("summrise_session="), "{cookie}");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
}

/// Signing out behind Access has to end the edge's session too: the page cannot, so a request that
/// carried an Access assertion is answered with the edge's logout URL. A token-or-cookie-only
/// sign-out gets `null` even on an Access-configured console: the edge never owned that session, and
/// Cloudflare's logout would be a dead end. Without Access there is no edge session at all.
#[tokio::test]
async fn signing_out_names_the_edge_logout_only_when_the_request_carried_access() {
    let with_edge = Fixture::with_access("sign-out-edge");
    let cookie = sign_in_cookie(&with_edge).await;
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _, body) = send_text(with_edge.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body).expect("the answer is JSON");
    let url = body["access_logout"]
        .as_str()
        .expect("the edge logout is named");
    assert!(url.ends_with("/cdn-cgi/access/logout"), "{url}");

    // The same console, the same Access configuration, but this sign-out carries a session alone: it
    // never came through the edge, so the answer must not name an edge session to end.
    let cookie = sign_in_cookie(&with_edge).await;
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .body(Body::empty())
        .expect("the request builds");
    let (status, _, body) = send_text(with_edge.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body).expect("the answer is JSON");
    assert!(body["access_logout"].is_null(), "{body}");

    let plain = Fixture::new("sign-out-plain");
    let cookie = sign_in_cookie(&plain).await;
    let request = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, &cookie)
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .body(Body::empty())
        .expect("the request builds");
    let (status, _, body) = send_text(plain.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let body: Value = serde_json::from_str(&body).expect("the answer is JSON");
    assert!(body["access_logout"].is_null(), "{body}");
}

/// The middleware mints only for GET `/next`; a POST carrying a verified Access header is not an
/// identity. The old page's test for this died with the page, and the guard it proved is still live.
#[tokio::test]
async fn a_post_carrying_only_an_access_header_mints_nothing() {
    let fixture = Fixture::with_access("access-post");
    let request = Request::builder()
        .method("POST")
        .uri("/next")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");

    let (_, headers, _) = send_text(fixture.app(), request).await;

    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a POST must not mint a session"
    );
}

/// A header that does not verify is not an identity: the request goes to the React page signed out,
/// and nothing is minted for whoever sent it.
#[tokio::test]
async fn an_access_header_that_does_not_verify_signs_nothing_in() {
    let fixture = Fixture::with_access("access-refused");
    let request = Request::builder()
        .method("GET")
        .uri("/next")
        .header(ACCESS_HEADER, "not-a-jwt")
        .body(Body::empty())
        .expect("the request builds");

    let (status, headers, _) = send_text(fixture.app(), request).await;

    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/")
    );
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a refused identity mints nothing"
    );
}

/// `--login-link` prints `<page>?code=…` and promises two minutes' way in. The page has to spend
/// that code, or the only recovery left when Access misbehaves is a secret in a file on the host.
#[tokio::test]
async fn an_unknown_path_is_a_plain_404() {
    let fixture = Fixture::new("not-found");
    // Unauthenticated: the 404 is the same answer whoever asks, so a typo never becomes a login wall.
    let (status, headers, body) = send_text(fixture.app(), get("/next/no-such-page", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        None,
        "there is no fallback page: {body}"
    );
    assert!(body.is_empty(), "the path is not echoed: {body}");
}

#[tokio::test]
async fn a_login_link_code_signs_in_exactly_once() {
    let fixture = Fixture::new("login-link");
    let code = LoginCode {
        code: "a".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(&fixture.config.data, &code).expect("the code is written");
    let uri = format!("/next?code={}", code.code);

    let (status, headers, _) = send_text(fixture.app(), get(&uri, None)).await;

    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "a link signs in and redirects"
    );
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/"),
        "the code leaves the URL with the redirect, and the React page is where it lands"
    );
    let cookie = headers
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .expect("the link mints a session");
    assert!(cookie.starts_with("summrise_session="), "{cookie}");
    let pair = cookie.split(';').next().expect("the name=value pair");

    // The session the link bought is an operator session, not just a cookie: the probe says so.
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", pair)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(true), "{body}");

    // A link is one use: a second visit says so instead of minting another session.
    let (status, headers, _) = send_text(fixture.app(), get(&uri, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(headers.get(header::SET_COOKIE).is_none());
}

/// A code that does not match is refused like an expired one, and no session is minted.
#[tokio::test]
async fn a_login_link_that_does_not_match_is_refused() {
    let fixture = Fixture::new("login-link-refused");
    let code = LoginCode {
        code: "b".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(&fixture.config.data, &code).expect("the code is written");

    let (status, headers, body) =
        send_text(fixture.app(), get("/next?code=not-the-code", None)).await;

    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("not accepted"), "{body}");
    assert!(headers.get(header::SET_COOKIE).is_none());
}

/// `/session` is a probe a client can call with the sign-in cookie; before this it could only see a
/// bearer token, so `via: "session"` was unreachable and a signed-in browser read as signed out.
#[tokio::test]
async fn the_session_probe_sees_a_sign_in_cookie() {
    let fixture = Fixture::new("session-probe-cookie");
    let cookie = sign_in_cookie(&fixture).await;
    let request = Request::builder()
        .method("GET")
        .uri("/session")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("the request builds");

    let (status, body) = send(fixture.app(), request).await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["via"], "session");
}

/// Every way in leaves an audit line naming the way, and nothing about the credential. The console
/// could not previously answer "did the edge deliver the header?" from its own record — a question
/// that cost an operator an hour when the old page fell back to the token box.
#[tokio::test]
async fn each_way_in_writes_an_auth_line() {
    let fixture = Fixture::with_access("auth-audit");

    // 1. Cloudflare Access: a verified assertion and no cookie.
    let request = Request::builder()
        .method("GET")
        .uri("/next")
        .header(ACCESS_HEADER, access_token(60))
        .body(Body::empty())
        .expect("the request builds");
    send_text(fixture.app(), request).await;

    // 2. The API's token exchange, whose session then reads the log.
    let session = fixture.authenticate().await;

    // 3. A `--login-link` code.
    let code = LoginCode {
        code: "f".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(&fixture.config.data, &code).expect("the code is written");
    send_text(
        fixture.app(),
        get(&format!("/next?code={}", code.code), None),
    )
    .await;

    let (status, rows) = send(fixture.app(), get("/audit", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{rows}");
    let details: Vec<&str> = rows
        .as_array()
        .expect("the audit is a list")
        .iter()
        .filter(|row| row["kind"] == "auth")
        .filter_map(|row| row["detail"].as_str())
        .collect();

    for way in ["access", "token", "login-link"] {
        assert!(
            details.contains(&way),
            "a {way} sign-in is in the audit: {details:?}"
        );
    }
    // The row names the way in, never the secret it came with.
    let text = rows.to_string();
    assert!(!text.contains(&hex(&OPERATOR_TOKEN)), "{text}");
    assert!(!text.contains(&code.code), "{text}");
}

/// `/health` is what a supervisor and a human check first; whether Access is configured is the fact
/// that explains why the page behaves the way it does, and it is not a secret.
#[tokio::test]
async fn health_says_whether_access_is_configured() {
    let plain = Fixture::new("health-no-access");
    let (status, body) = send(plain.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["access_configured"], false);

    let trusted = Fixture::with_access("health-access");
    let (status, body) = send(trusted.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["access_configured"], true);
}

/// The page reads `features.service_uri` from this answer to decide whether the aggregate `device`
/// argument accepts `mcp://<service>` (ADR `arch-a3-namespace-design.md` N3). It is a versioned
/// capability number, not a boolean: `1` is the first version, and a page ignores a number it does
/// not know. An answer without the member is the older-console path, which the page's own test
/// covers (`App.test.tsx`, "sends the bare service name when the console does not advertise the
/// URI capability").
#[tokio::test]
async fn health_advertises_the_service_uri_capability() {
    // The P4 router flag adds an optional member to this same answer; hold the process-wide
    // lock so this test pins the flag-off shape whatever else runs in parallel.
    let _env = router_env();
    let fixture = Fixture::new("health-features");
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["features"],
        json!({ "service_uri": 1, "cutover": 0, "data_plane": 0, "presence_view": 1, "control_ack": 1 }),
        "the page compares the versioned number: {body}"
    );
    // Adding a member is the compatible direction: every field an older client reads is still
    // there, under the same name.
    for field in [
        "status",
        "devices",
        "online",
        "uptime_s",
        "access_configured",
        "max_queued_frames",
        "version",
    ] {
        assert!(
            body.get(field).is_some(),
            "the older field {field} is gone: {body}"
        );
    }
}

/// P4-4: `features.resolve` is the router's capability member - present as the versioned number
/// `1` only while `SUMMRISE_P4_ROUTER` is exactly `1`, absent otherwise. A page that does not see
/// it keeps today's behavior, and `service_uri` is unaffected either way.
#[tokio::test]
async fn the_health_capability_is_absent_when_the_flag_is_off() {
    let env = router_env();
    let fixture = Fixture::new("health-resolve-feature");
    let features = || async {
        let (status, body) = send(fixture.app(), get("/health", None)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["features"].clone()
    };

    env.set(false);
    let off = features().await;
    assert!(
        off.get("resolve").is_none(),
        "the flag off advertises no router capability: {off}"
    );
    assert_eq!(off["service_uri"], json!(1));

    env.set(true);
    let on = features().await;
    assert_eq!(on["resolve"], json!(1), "the flag on advertises it: {on}");
    assert_eq!(on["service_uri"], json!(1));

    // Exactly `1`, like the door's own parse: a truthy spelling is not the flag.
    std::env::set_var("SUMMRISE_P4_ROUTER", "true");
    let truthy = features().await;
    assert!(
        truthy.get("resolve").is_none(),
        "\"true\" does not enable the router: {truthy}"
    );
}

/// C1: `features.assertion` is the page's capability member for the holder start - present as the
/// versioned number `1` only while `SUMMRISE_C1_ASSERTIONS` is on (the mint route is mounted), and
/// absent otherwise. A page that does not see it never starts a holder, so the default console
/// keeps its cookie path byte for byte.
#[tokio::test]
async fn health_advertises_the_principal_assertion_capability() {
    let off = c1_assertions(false);
    let fixture = Fixture::new("health-assertion-feature-off");
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body["features"].get("assertion").is_none(),
        "the flag off advertises no assertion capability: {body}"
    );
    assert_eq!(body["features"]["service_uri"], json!(1));
    drop(fixture);
    drop(off);

    let _on = c1_assertions(true);
    let fixture = Fixture::new("health-assertion-feature-on");
    let (status, body) = send(fixture.app(), get("/health", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["features"]["assertion"],
        json!(1),
        "the flag on advertises it: {body}"
    );
}

#[tokio::test]
async fn the_session_store_keeps_at_most_thirty_two_sessions() {
    let fixture = Fixture::new("session-cap");
    let mut newest = String::new();
    for _ in 0..=32 {
        let (status, headers, _) = send_text(
            fixture.app(),
            post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        newest = headers
            .get(header::SET_COOKIE)
            .expect("a session cookie")
            .to_str()
            .expect("a cookie is ASCII")
            .to_owned();
    }

    let text = fs::read_to_string(fixture.config.data.join("sessions.json"))
        .expect("the sessions file is written");
    let rows: Vec<Value> = serde_json::from_str(&text).expect("the file is JSON");
    assert_eq!(rows.len(), 32, "the store is bounded");

    let cookie = newest.split(';').next().expect("the name=value pair");
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(
        probe["authenticated"],
        json!(true),
        "the newest session is the one kept: {body}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_session_file_is_readable_only_by_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = Fixture::new("session-mode");
    let _ = sign_in_cookie(&fixture).await;

    let mode = fs::metadata(fixture.config.data.join("sessions.json"))
        .expect("the sessions file exists")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "a session hash is credential-grade");
}

/// A one-time code must not outlive itself in the recovery copy: minting a second link must not
/// leave the first code on disk, and spending one must clear a leftover copy from an older build.
#[tokio::test]
async fn a_login_code_leaves_no_recovery_copy() {
    let fixture = Fixture::new("login-code-backup");
    let data = &fixture.config.data;
    let first = LoginCode {
        code: "d".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    let second = LoginCode {
        code: "e".repeat(64),
        expires_at_ms: fixture.now_ms() + MINUTE_MS,
    };
    summrise_console::write_login_code(data, &first).expect("the first code is written");
    summrise_console::write_login_code(data, &second).expect("the second code is written");

    let backup = data.join("login.json.bak");
    assert!(
        !backup.exists(),
        "the previous code must not survive in a copy"
    );

    fs::write(&backup, "a leftover from an older build").expect("the leftover exists");
    let (status, _, _) = send_text(
        fixture.app(),
        get(&format!("/next?code={}", second.code), None),
    )
    .await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(!backup.exists(), "spending the code removes the copy too");
}

#[tokio::test]
async fn no_console_answer_is_cacheable() {
    // A cached page outlives a deploy and a cached `/session` outlives a login: both were possible
    // while these routes carried no `Cache-Control`.
    let fixture = Fixture::new("no-store");

    // The page is HTML, so it is read off the response rather than through the JSON helper.
    let response = fixture
        .app()
        .oneshot(get("/", None))
        .await
        .expect("the page is served");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "the page is the build, and a cached copy outlives a deploy"
    );

    // The login-link shim is an answer too, and a cached redirect outlives the code it spends.
    let shim = fixture
        .app()
        .oneshot(get("/next", None))
        .await
        .expect("the shim is served");
    assert_eq!(shim.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        shim.headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );

    for (uri, request) in [
        ("/session", get("/session", None)),
        ("/health", get("/health", None)),
    ] {
        let (status, headers, _) = send_with_headers(fixture.app(), request).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(
            headers
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "{uri} is an answer for one request"
        );
    }
}

#[tokio::test]
async fn the_fleet_namespace_is_the_operators_and_the_device_namespace_is_not() {
    let fixture = Fixture::new("fleet-split");
    let key = signing_key(0x11);
    let (id, _token) = fixture.register(&key).await;
    let session = fixture.authenticate().await;

    let (status, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        list.as_array()
            .expect("a list")
            .iter()
            .any(|device| device["id"] == json!(id)),
        "the operator's list is under /fleet: {list}"
    );

    // `/devices` is the device namespace: a registration POST and a channel. An operator GET there
    // is not a route — and, more to the point, it is inside Cloudflare Access's bypass prefix, so
    // the page must never call it with an operator identity.
    let (status, _) = send(fixture.app(), get("/devices", Some(&session))).await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

    let (status, renamed) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{id}/name"),
            &session,
            json!({ "name": "the renamed canary" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "rename: {renamed}");
    assert_eq!(renamed["name"], json!("the renamed canary"));

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{id}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(fixture.app(), get("/fleet", Some(&session))).await;
    assert!(
        list.as_array()
            .expect("a list")
            .iter()
            .all(|device| device["id"] != json!(id)),
        "the removed device is gone from the fleet list"
    );
}

#[tokio::test]
async fn a_saved_connection_is_per_device_and_carries_no_credential() {
    let fixture = Fixture::new("saved-connections");
    let key = signing_key(0x21);
    let (id, _token) = fixture.register(&key).await;
    let session = fixture.authenticate().await;

    let (status, saved) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{id}/connections"),
            &session,
            json!({
                "name": "the db host",
                "kind": "ssh",
                "host": "db.internal",
                "port": 22,
                "user": "operator"
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "save: {saved}");
    let connection_id = saved["id"].as_str().expect("an id").to_owned();
    assert_eq!(saved["host"], json!("db.internal"));

    // A preset that cannot become a session is refused now, not when the operator is waiting for a
    // prompt: an ssh preset with no host is the shape the device would reject later.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{id}/connections"),
            &session,
            json!({ "name": "no host", "kind": "ssh", "port": 22, "user": "operator" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // A device that does not exist has no list to read or write.
    let (status, _) = send(
        fixture.app(),
        get("/fleet/not-a-device/connections", Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, list) = send(
        fixture.app(),
        get(&format!("/fleet/{id}/connections"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list.as_array().expect("a list").len(), 1, "{list}");

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{id}/connections/{connection_id}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(
        fixture.app(),
        get(&format!("/fleet/{id}/connections"), Some(&session)),
    )
    .await;
    assert!(list.as_array().expect("a list").is_empty(), "{list}");
}

/// A real mesh broker on an ephemeral loopback port, for the readiness route.
struct TestBroker {
    url: String,
}

async fn start_broker() -> TestBroker {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a broker listener");
    let address = listener.local_addr().expect("the broker's address");
    tokio::spawn(async move {
        axum::serve(listener, summrise_mesh::Broker::new().router())
            .await
            .expect("the test broker serves");
    });
    TestBroker {
        url: format!("http://{address}"),
    }
}

#[tokio::test]
async fn the_mesh_view_is_absent_without_a_broker() {
    let fixture = Fixture::new("mesh-absent");
    let session = fixture.authenticate().await;
    let (status, body) = send(fixture.app(), get("/mesh", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], json!(false));
    assert_eq!(body["broker"], Value::Null);
}

#[tokio::test]
async fn the_readiness_route_asks_the_broker_about_a_registered_device() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("mesh-ready", &broker.url);
    let key = SigningKey::from_bytes(&[0x33; 32]);
    let (device_id, _token) = fixture.register(&key).await;

    // The device id IS the mesh peer id: register the same key at the broker.
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    summrise_mesh::Rendezvous::new(peer, Vec::new(), 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");

    let session = fixture.authenticate().await;
    let (status, body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/mesh"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["configured"], json!(true));
    assert_eq!(body["reachable"], json!(true), "{body}");
}

#[tokio::test]
async fn the_readiness_route_refuses_an_unregistered_device() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("mesh-unregistered", &broker.url);
    let session = fixture.authenticate().await;
    let (status, _) = send(
        fixture.app(),
        get(&format!("/fleet/{}/mesh", "ab".repeat(32)), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // And without an operator session the route is not a public probe.
    let (status, _) = send(
        fixture.app(),
        get(&format!("/fleet/{}/mesh", "ab".repeat(32)), None),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// `SUMMRISE_P5_ROUTE` is process-wide and read per request; every test in this section holds this
/// lock for its whole fixture lifetime and clears the flag on drop.
static ROUTE_ENV_LOCK: Mutex<()> = Mutex::new(());

struct RouteEnv {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl RouteEnv {
    fn set(&self, on: bool) {
        if on {
            std::env::set_var("SUMMRISE_P5_ROUTE", "1");
        } else {
            std::env::remove_var("SUMMRISE_P5_ROUTE");
        }
    }
}

impl Drop for RouteEnv {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_P5_ROUTE");
    }
}

fn route_env() -> RouteEnv {
    let lock = ROUTE_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::env::remove_var("SUMMRISE_P5_ROUTE");
    RouteEnv { _lock: lock }
}

/// **THE PEER DOOR ANSWERS A SIGNED ROUTE, OFF BY DEFAULT, AND NEVER FOR A REFUSAL.**
///
/// The route is additive to the door's one tenancy decision and one audit row: a signed
/// `RouteGrant v1` naming the caller, the target and the target's broker candidates, so an entry
/// node can dial instead of answering the typed `unavailable`. With the flag off the answer is
/// exactly what it was. An unknown name, an offline node or a token that may not ask stays the
/// existing bare refusal, with no route minted and no extra row.
#[tokio::test]
async fn the_peer_door_answers_a_signed_route_only_when_the_flag_is_on() {
    use summrise_protocol::route::RouteGrantEnvelope;

    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("peer-route", &broker.url);
    let server = TestServer::start(&fixture.console).await;
    let key = signing_key(0x6d);
    let (device_id, _token, mut device) = present_device(&fixture, &server, &key).await;
    register_services(&mut device, &["terminal.read"]).await;

    // The device id IS the mesh peer id: the broker registration is what the grant signs.
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    let candidate = summrise_mesh::rendezvous::Candidate::new(
        summrise_mesh::rendezvous::CandidateKind::Udp,
        "127.0.0.1:51820",
        fixture.now_ms(),
    );
    summrise_mesh::Rendezvous::new(peer, vec![candidate], 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");

    let (caller_id, _) = fixture.register(&signing_key(0x6e)).await;
    let session = fixture.authenticate().await;
    let (_, created) = fixture
        .create_token(
            &session,
            &caller_id,
            "node",
            &["terminal.read", "terminal.write"],
            false,
        )
        .await;
    let caller = created["token"].as_str().expect("the secret").to_owned();
    let ask = json!({ "service": "terminal.read" });

    // The serving node's registration must reach the directory before the door resolves it.
    let mut resolved = None;
    for _ in 0..100 {
        let answer = send(
            fixture.app(),
            post_json_bearer("/peer/resolve", &caller, ask.clone()),
        )
        .await;
        if answer.0 == StatusCode::OK {
            resolved = Some(answer.1);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let body = resolved.expect("the service registration reached the directory");
    assert_eq!(body["resolution"], json!("resolved"));
    assert_eq!(body["device"], json!(device_id));
    assert!(body.get("route").is_none(), "off by default: {body}");

    let env = route_env();
    env.set(true);
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_id), "the answer is unchanged");
    let route = RouteGrantEnvelope::from_value(&body["route"]).expect("a v1 route envelope");
    assert_eq!(route.route_grant.caller, caller_id);
    assert_eq!(route.route_grant.target, device_id);
    assert_eq!(route.route_grant.service.name.as_str(), "terminal.read");
    assert_eq!(route.route_grant.candidates.len(), 1, "{route:?}");
    assert_eq!(route.route_grant.candidates[0].addr, "127.0.0.1:51820");
    // The workspace and epoch are the console's own verified facts, not the request's.
    let stored: Value = serde_json::from_slice(
        &fs::read(fixture.config.data.join("workspace.json")).expect("the workspace file"),
    )
    .expect("the workspace is JSON");
    assert_eq!(route.route_grant.workspace, stored["id"]);
    assert_eq!(route.route_grant.grant_epoch, stored["grant_epoch"]);
    // Signed by the grant key every device pins.
    let signature: Vec<u8> = (0..route.signature.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&route.signature[index..index + 2], 16).expect("lowercase hex")
        })
        .collect();
    SigningKey::from_bytes(&GRANT_SEED)
        .verifying_key()
        .verify_strict(
            route.canonical_message().as_bytes(),
            &ed25519_dalek::Signature::from_slice(&signature).expect("a signature"),
        )
        .expect("the console grant key signed the route");

    // A name nobody serves is still the same bare refusal, and it carries no route.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/peer/resolve",
            &caller,
            json!({ "service": "terminal.write" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(!body.to_string().contains(&device_id), "no name disclosure");

    // The channel goes away: the directory row drops even though the broker registration is
    // fresh, so the door refuses with the same bare answer and mints nothing.
    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/peer/resolve", &caller, ask),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body, json!({ "error": "workspace_policy_denied" }));
    assert!(body.get("route").is_none());

    // One row per resolved call: the route is a second member of the answer, never a second row.
    let rows = audit_lines(&fixture)
        .iter()
        .filter(|line| line["kind"] == json!("peer.resolve"))
        .count();
    assert_eq!(
        rows, 2,
        "one row for the flag-off call and one for the flag-on call"
    );
}

/// **MESH REGISTRATION IS CANDIDATE LIVENESS, NOT PRESENCE.** The broker knowing a peer is
/// registered right now answers "can a dial reach it", never "is this machine present". The page's
/// presence answer is the console's own directory + live channel, so a fresh registration must
/// leave the fleet row exactly as it was: offline until a channel carries a frame.
#[tokio::test]
async fn a_mesh_registration_does_not_change_the_page_presence_answer() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("presence-mesh", &broker.url);
    let key = signing_key(0x5b);
    let (device_id, _token) = fixture.register(&key).await;

    // The device id IS the mesh peer id: the same key is registered at the broker, fresh.
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    summrise_mesh::Rendezvous::new(peer, Vec::new(), 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");
    let session = fixture.authenticate().await;

    // The readiness route (a broker lookup) sees the registration ...
    let (status, readiness) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/mesh"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{readiness}");
    assert_eq!(readiness["reachable"], json!(true), "{readiness}");

    // ... and the page's presence answer is unchanged: no channel has carried a frame.
    let row = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(row["online"], json!(false), "{row}");
}

/// **A FRESH REGISTRATION DOES NOT KEEP A ROW ONLINE.** Once the device channel goes away the
/// directory row is dropped even though the broker registration is still fresh: presence is the
/// live channel, and the registration is only what a dial would use.
#[tokio::test]
async fn an_offline_channel_drops_the_directory_row_even_if_the_registration_is_fresh() {
    let broker = start_broker().await;
    let fixture = Fixture::with_mesh_broker("presence-offline", &broker.url);
    let server = TestServer::start(&fixture.console).await;
    let key = signing_key(0x5c);

    let (device_id, _token, device) = present_device(&fixture, &server, &key).await;
    let peer = summrise_mesh::Identity::from_private_bytes(key.to_bytes());
    summrise_mesh::Rendezvous::new(peer, Vec::new(), 30_000)
        .register(&broker.url)
        .await
        .expect("the device registers at the broker");
    let session = fixture.authenticate().await;

    // A live channel is presence; the row is online.
    let row = fleet_row(fixture.app(), &session, &device_id).await;
    assert_eq!(row["online"], json!(true), "{row}");

    // The socket goes away; the registration is untouched.
    drop(device);
    let row = wait_until_offline(fixture.app(), &session, &device_id).await;
    assert_eq!(row["online"], json!(false), "{row}");

    let (status, readiness) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/mesh"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{readiness}");
    assert_eq!(
        readiness["reachable"],
        json!(true),
        "the registration is still fresh: {readiness}"
    );
}

// ---- the standard MCP endpoint -------------------------------------------------------------------

/// Lowercase hex, as the grant header carries it.
fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn standard_request(
    device_id: &str,
    authorization: Option<&str>,
    content_type: Option<&str>,
    accept: Option<&str>,
    body: Body,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("/mcp/{device_id}"));
    if let Some(value) = authorization {
        builder = builder.header(header::AUTHORIZATION, value);
    }
    if let Some(value) = content_type {
        builder = builder.header(header::CONTENT_TYPE, value);
    }
    if let Some(value) = accept {
        builder = builder.header(header::ACCEPT, value);
    }
    builder.body(body).expect("the request builds")
}

/// One standard MCP request with the grant in the header and the JSON-RPC body the endpoint reads.
fn post_standard(device_id: &str, grant: &Value, body: Value) -> Request<Body> {
    let bytes = serde_json::to_vec(grant).expect("the grant serializes");
    let authorization = format!("Bearer {}", hex_encode(&bytes));
    standard_request(
        device_id,
        Some(&authorization),
        Some("application/json"),
        Some("application/json, text/event-stream"),
        Body::from(body.to_string()),
    )
}

/// One standard MCP request with a permanent token in the header.
fn post_token(device_id: &str, token: &str, body: Value) -> Request<Body> {
    standard_request(
        device_id,
        Some(&format!("Bearer {token}")),
        Some("application/json"),
        Some("application/json, text/event-stream"),
        Body::from(body.to_string()),
    )
}

fn aggregate_request(token: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/mcp/all")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .body(Body::from(body.to_string()))
        .expect("the aggregate request builds")
}

/// One aggregate `tools/call` whose `device` argument is `device`.
fn aggregate_call(token: &str, id: u64, device: &str) -> Request<Body> {
    aggregate_request(
        token,
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "files.read", "arguments": {"path": "routed", "device": device}}
        }),
    )
}

async fn aggregate_token_for(
    fixture: &Fixture,
    session: &str,
    ids: &[String],
    tools: &[&str],
) -> (String, String) {
    let (status, created) = fixture
        .create_aggregate_token(session, "aggregate", ids, tools)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    (
        created["id"].as_str().expect("a token id").to_owned(),
        created["token"]
            .as_str()
            .expect("the one-time secret")
            .to_owned(),
    )
}

fn ping_request() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" })
}

async fn answer_error(socket: &mut DeviceSocket, frame: &Value, error: Value) {
    let reply = json!({ "id": frame["id"].clone(), "error": error });
    socket
        .send(WsMessage::Text(reply.to_string()))
        .await
        .expect("the device answers");
}

#[tokio::test]
async fn a_standard_client_initializes_with_a_grant() {
    let fixture = Fixture::new("standard-initialize");
    let (device_id, _token) = fixture.register(&signing_key(0xd1)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, body) = send(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "0" },
                },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["protocolVersion"], json!("2025-06-18"));
    assert_eq!(
        body["result"]["serverInfo"]["name"],
        json!("summrise-console")
    );
    assert_eq!(
        body["result"]["serverInfo"]["version"],
        json!(env!("CARGO_PKG_VERSION"))
    );
    assert_eq!(
        body["result"]["capabilities"]["tools"]["listChanged"],
        json!(false)
    );
    assert!(
        body["result"]["instructions"]
            .as_str()
            .expect("instructions")
            .contains(device_id.as_str()),
        "{body}"
    );
}

#[tokio::test]
async fn an_initialize_is_not_an_audited_action() {
    let fixture = Fixture::new("standard-initialize-audit");
    let (device_id, _token) = fixture.register(&signing_key(0xd4)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let before = audit_lines(&fixture).len();

    let (status, _) = send(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        audit_lines(&fixture).len(),
        before,
        "initialize is a local transport fact, not an operator action"
    );
}

#[tokio::test]
async fn an_initialized_notification_is_accepted_without_a_device_frame() {
    let fixture = Fixture::new("standard-initialized");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xd2)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, body) = send(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    assert_eq!(body, Value::Null);
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(frame.is_err(), "a notification must not reach the device");
}

#[tokio::test]
async fn a_missing_or_malformed_grant_is_unauthorized_and_denied() {
    let fixture = Fixture::new("standard-unauthorized");
    let (device_id, _token) = fixture.register(&signing_key(0xd3)).await;

    for authorization in [None, Some("Bearer zz"), Some("Basic abcd")] {
        let (status, body) = send(
            fixture.app(),
            standard_request(
                &device_id,
                authorization,
                Some("application/json"),
                Some("application/json"),
                Body::from(ping_request().to_string()),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{authorization:?}: {body}"
        );
        assert_eq!(body["error"], json!("unauthorized"));
    }

    let denials = denial_lines(&fixture);
    assert_eq!(denials.len(), 3, "{denials:?}");
    assert!(denials.iter().all(|line| line["kind"] == json!("denied")));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().all(|line| line["kind"] != json!("denied")),
        "a missing credential is a denial, not an audited action: {audit:?}"
    );
}

#[tokio::test]
async fn an_unknown_device_without_a_grant_is_unauthorized_not_not_found() {
    let fixture = Fixture::new("standard-unknown-unauthenticated");
    let unknown = "ab".repeat(32);

    let (status, body) = send(
        fixture.app(),
        standard_request(
            &unknown,
            None,
            Some("application/json"),
            Some("application/json"),
            Body::from(ping_request().to_string()),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body["error"],
        json!("unauthorized"),
        "the route must not confirm which ids are registered"
    );
}

#[tokio::test]
async fn a_grant_for_a_removed_device_is_stale_and_denied() {
    let fixture = Fixture::new("standard-removed-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = pinned_device(&fixture, &server, &signing_key(0xd5)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, _) = send(
        fixture.app(),
        Request::builder()
            .method("DELETE")
            .uri(format!("/fleet/{device_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {session}"))
            .body(Body::empty())
            .expect("the request builds"),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, body) = send(
        fixture.app(),
        post_standard(&device_id, &grant, ping_request()),
    )
    .await;

    // The removal bumped the workspace's grant epoch, so the grant is stale even inside its own
    // expiry: a closed-set refusal, checked before any registry lookup.
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("stale_epoch"));
    assert!(
        body.get("device").is_none() && body.get("workspace").is_none(),
        "the refusal names nothing: {body}"
    );
    let denials = denial_lines(&fixture);
    assert!(
        denials
            .iter()
            .any(|line| line["kind"] == json!("denied") && line["detail"] == json!("stale_epoch")),
        "the stale refusal is recorded: {denials:?}"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit
            .iter()
            .any(|line| line["kind"] == json!("workspace.epoch")),
        "the removal recorded the epoch change: {audit:?}"
    );
}

#[tokio::test]
async fn a_bad_expired_or_mismatched_grant_is_forbidden_and_denied() {
    let fixture = Fixture::new("standard-grant-refusals");
    let (device_a, _token_a) = fixture.register(&signing_key(0xd6)).await;
    let (device_b, _token_b) = fixture.register(&signing_key(0xd7)).await;
    let session = fixture.authenticate().await;
    let grant_a = fixture.create_grant(&session, &device_a, 60).await;
    let grant_b = fixture.create_grant(&session, &device_b, 60).await;

    let mut tampered = grant_a.clone();
    tampered["signature"] = json!("00".repeat(64));
    let (status, body) = send(
        fixture.app(),
        post_standard(&device_a, &tampered, ping_request()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("invalid_grant_signature"));

    let (status, body) = send(
        fixture.app(),
        post_standard(&device_a, &grant_b, ping_request()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("grant_device_mismatch"));

    fixture.advance_ms(61_000);
    let (status, body) = send(
        fixture.app(),
        post_standard(&device_a, &grant_a, ping_request()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("grant_expired"));

    let denials = denial_lines(&fixture);
    for code in [
        "invalid_grant_signature",
        "grant_device_mismatch",
        "grant_expired",
    ] {
        assert!(
            denials.iter().any(|line| line["detail"] == json!(code)),
            "{code} is missing from {denials:?}"
        );
    }
    let audit = audit_lines(&fixture);
    for code in [
        "invalid_grant_signature",
        "grant_device_mismatch",
        "grant_expired",
    ] {
        assert!(
            audit.iter().all(|line| line["detail"] != json!(code)),
            "{code} must not be in the audit: {audit:?}"
        );
    }
}

#[tokio::test]
async fn tools_list_is_filtered_to_the_grants_tools() {
    let fixture = Fixture::new("standard-tools-list");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xd8)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let response = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": { "tools": [
            { "name": "files.read", "description": "read" },
            { "name": "files.write", "description": "write" },
        ]},
    });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, response.clone()).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["tools"],
        json!([{ "name": "files.read", "description": "read" }])
    );
}

#[tokio::test]
async fn a_tool_call_round_trips_through_the_channel() {
    let fixture = Fixture::new("standard-tool-call");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xd9)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let response = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "result": { "content": [{ "type": "text", "text": "hello" }] },
    });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, response.clone()).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, response);
}

#[tokio::test]
async fn a_tool_outside_the_grant_is_refused_and_the_device_sees_nothing() {
    let fixture = Fixture::new("standard-tool-denied");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xda)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": { "name": "files.write", "arguments": { "path": "denied" } },
    });

    let (status, body) = send(fixture.app(), post_standard(&device_id, &grant, request)).await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("a message")
            .contains("not permitted"),
        "{body}"
    );
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(frame.is_err(), "a refused call must not reach the device");

    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["tool"] == json!("files.write")
            && line["detail"] == json!("tool_not_permitted")),
        "{audit:?}"
    );
}

#[tokio::test]
async fn a_device_error_envelope_is_a_json_rpc_answer_at_http_200() {
    let fixture = Fixture::new("standard-device-error");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xdb)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let error = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "error": { "code": -32000, "message": "the device said no" },
    });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer_error(&mut device, &frame, error.clone()).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body, error,
        "a JSON-RPC error is an answer, not a transport failure"
    );
}

#[tokio::test]
async fn a_standard_call_is_one_audit_line_without_its_payload() {
    let fixture = Fixture::new("standard-audit");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xdc)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let marker = "marker-standard-audit-7f3a";
    let request = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": marker } },
    });
    let response = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "result": { "content": [{ "type": "text", "text": "ok" }] },
    });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        answer(&mut device, &frame, response.clone()).await;
    };
    let ((status, _body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK);

    let audit = audit_lines(&fixture);
    let rows: Vec<_> = audit
        .iter()
        .filter(|line| line["kind"] == json!("mcp") && line["tool"] == json!("files.read"))
        .collect();
    assert_eq!(rows.len(), 1, "{audit:?}");
    let text = serde_json::to_string(&audit).expect("the audit serializes");
    assert!(
        !text.contains(marker),
        "the audit must not carry the argument"
    );
}

#[tokio::test]
async fn a_wrong_content_type_is_refused() {
    let fixture = Fixture::new("standard-content-type");
    let (device_id, _token) = fixture.register(&signing_key(0xdd)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let bytes = serde_json::to_vec(&grant).expect("the grant serializes");
    let authorization = format!("Bearer {}", hex_encode(&bytes));

    let (status, body) = send(
        fixture.app(),
        standard_request(
            &device_id,
            Some(&authorization),
            Some("text/plain"),
            Some("application/json"),
            Body::from(ping_request().to_string()),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{body}");
    assert_eq!(body["error"], json!("unsupported_media_type"));

    // The media type is checked before the credential: without a grant the answer is still 415,
    // and no denial is written for a request that never presented one.
    let (status, _) = send(
        fixture.app(),
        standard_request(
            &device_id,
            None,
            Some("text/plain"),
            Some("application/json"),
            Body::from(ping_request().to_string()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert!(denial_lines(&fixture).is_empty());
}

#[tokio::test]
async fn a_get_on_the_standard_endpoint_is_method_not_allowed() {
    let fixture = Fixture::new("standard-get");
    let (device_id, _token) = fixture.register(&signing_key(0xe5)).await;

    let (status, _) = send(
        fixture.app(),
        Request::builder()
            .method("GET")
            .uri(format!("/mcp/{device_id}"))
            .header(header::ACCEPT, "text/event-stream")
            .body(Body::empty())
            .expect("the request builds"),
    )
    .await;

    // The official client opens a standalone SSE stream after initialize and tolerates this; the
    // endpoint has nothing to say on such a stream.
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn an_accept_header_without_json_is_not_acceptable() {
    let fixture = Fixture::new("standard-accept");
    let (device_id, _token) = fixture.register(&signing_key(0xde)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let bytes = serde_json::to_vec(&grant).expect("the grant serializes");
    let authorization = format!("Bearer {}", hex_encode(&bytes));

    let (status, body) = send(
        fixture.app(),
        standard_request(
            &device_id,
            Some(&authorization),
            Some("application/json"),
            Some("text/event-stream"),
            Body::from(ping_request().to_string()),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::NOT_ACCEPTABLE, "{body}");
    assert_eq!(body["error"], json!("not_acceptable"));
}

#[tokio::test]
async fn a_malformed_body_is_a_parse_error() {
    let fixture = Fixture::new("standard-parse-error");
    let (device_id, _token) = fixture.register(&signing_key(0xdf)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let bytes = serde_json::to_vec(&grant).expect("the grant serializes");
    let authorization = format!("Bearer {}", hex_encode(&bytes));

    let (status, body) = send(
        fixture.app(),
        standard_request(
            &device_id,
            Some(&authorization),
            Some("application/json"),
            Some("application/json"),
            Body::from("{"),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!(-32700));
    assert_eq!(body["id"], Value::Null);
}

#[tokio::test]
async fn a_batch_is_an_invalid_request() {
    let fixture = Fixture::new("standard-batch");
    let (device_id, _token) = fixture.register(&signing_key(0xe0)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let bytes = serde_json::to_vec(&grant).expect("the grant serializes");
    let authorization = format!("Bearer {}", hex_encode(&bytes));

    let (status, body) = send(
        fixture.app(),
        standard_request(
            &device_id,
            Some(&authorization),
            Some("application/json"),
            Some("application/json"),
            Body::from("[]"),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!(-32600));
}

#[tokio::test]
async fn an_unknown_method_is_method_not_found() {
    let fixture = Fixture::new("standard-unknown-method");
    let (device_id, _token) = fixture.register(&signing_key(0xe1)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, body) = send(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 5, "method": "resources/list" }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32601));
    assert_eq!(body["id"], json!(5));
}

#[tokio::test]
async fn a_body_over_the_cap_is_refused() {
    let fixture = Fixture::new("standard-body-cap");
    let (device_id, _token) = fixture.register(&signing_key(0xe2)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let bytes = serde_json::to_vec(&grant).expect("the grant serializes");
    let authorization = format!("Bearer {}", hex_encode(&bytes));
    let body = Body::from(vec![b' '; 9 * 1024 * 1024]);

    let (status, answer) = send(
        fixture.app(),
        standard_request(
            &device_id,
            Some(&authorization),
            Some("application/json"),
            Some("application/json"),
            body,
        ),
    )
    .await;

    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
    assert_eq!(answer["error"], json!("payload_too_large"));
}

#[tokio::test]
async fn an_offline_device_is_a_retryable_503() {
    let fixture = Fixture::new("standard-offline");
    let (device_id, _token) = fixture.register(&signing_key(0xe3)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, body) = send(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device reconnecting"));
    assert_eq!(body["retry_after_ms"], json!(1_000));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["detail"] == json!("device reconnecting")),
        "{audit:?}"
    );
}

#[tokio::test]
async fn a_tool_call_without_a_name_is_a_json_rpc_error_at_http_200() {
    let fixture = Fixture::new("standard-invalid-tool-call");
    let (device_id, _token) = fixture.register(&signing_key(0xe4)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, body) = send(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {} }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602));
    let audit = audit_lines(&fixture);
    assert!(
        audit
            .iter()
            .any(|line| line["kind"] == json!("denied")
                && line["detail"] == json!("invalid_tool_call")),
        "{audit:?}"
    );
}

// ---- permanent API tokens -------------------------------------------------------------------------

/// The create response is the only plaintext; the list and the audit never carry it, and the file
/// keeps only its hash.
#[tokio::test]
async fn an_aggregate_token_is_created_and_listed_without_a_secret() {
    let fixture = Fixture::new("aggregate-token-create");
    let session = fixture.authenticate().await;
    let (a, _) = fixture.register(&signing_key(0x70)).await;
    let (b, _) = fixture.register(&signing_key(0x71)).await;
    let (status, created) = fixture
        .create_aggregate_token(&session, "all", &[a.clone(), b.clone()], &["files.read"])
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created["kind"],
        json!("fleet"),
        "the metadata names the fleet door"
    );
    assert_eq!(created["device_ids"], json!([a.clone(), b.clone()]));
    assert_eq!(created["device_id"], json!(""));
    assert!(created["token"].as_str().unwrap().starts_with("srm_"));

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list[0]["kind"], json!("fleet"));
    assert_eq!(list[0]["device_ids"], json!([a, b]));
    assert!(list[0].get("token").is_none());
}

/// Removing a device takes the tokens that could reach it — including an aggregate token that
/// merely LISTS it, which its per-device page never shows, so nobody could revoke it by hand.
#[tokio::test]
async fn removing_a_device_revokes_the_aggregate_tokens_that_list_it() {
    let fixture = Fixture::new("aggregate-token-device-removal");
    let session = fixture.authenticate().await;
    let (a, _) = fixture.register(&signing_key(0x73)).await;
    let (b, _) = fixture.register(&signing_key(0x74)).await;
    let (status, created) = fixture
        .create_aggregate_token(&session, "all", &[a.clone(), b.clone()], &["files.read"])
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{a}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list.as_array().expect("a list").is_empty(),
        "the aggregate token went with the device it could reach: {list}"
    );
}

#[tokio::test]
async fn a_token_create_requires_exactly_one_scope() {
    let fixture = Fixture::new("aggregate-token-scope");
    let session = fixture.authenticate().await;
    let (device, _) = fixture.register(&signing_key(0x72)).await;
    let body = json!({ "name": "x", "tools": ["files.read"] });
    let (status, _) = send(fixture.app(), post_json_bearer("/tokens", &session, body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let body = json!({
        "name": "x", "device_id": device, "device_ids": [device], "tools": ["files.read"]
    });
    let (status, _) = send(fixture.app(), post_json_bearer("/tokens", &session, body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn an_aggregate_token_validates_every_device_in_its_scope() {
    let fixture = Fixture::new("aggregate-token-validate");
    let session = fixture.authenticate().await;
    let (device, _) = fixture.register(&signing_key(0x73)).await;
    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/tokens",
            &session,
            json!({ "name": "x", "device_ids": [], "tools": ["files.read"] }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an empty scope is refused");

    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/tokens",
            &session,
            json!({ "name": "x", "device_ids": [device.clone(), device], "tools": ["files.read"] }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a duplicate device is refused"
    );

    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/tokens",
            &session,
            json!({ "name": "x", "device_ids": ["ff".repeat(32)], "tools": ["files.read"] }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "an unknown device is refused"
    );
}

#[tokio::test]
async fn an_aggregate_token_with_one_device_lists_tools_with_an_optional_device() {
    let fixture = Fixture::new("aggregate-list");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _device_token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa7)).await;
    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["method"], json!("tools/list"));
        answer(
            &mut device,
            &frame,
            json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": [{
                "name": "files.read",
                "inputSchema": {"type": "object", "properties": {}, "required": []}
            }]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let tool = &body["result"]["tools"][0];
    assert_eq!(tool["name"], "files.read");
    let description = tool["inputSchema"]["properties"]["device"]["description"]
        .as_str()
        .expect("the device argument is described");
    assert!(description.contains("defaults"), "{description}");
    assert!(
        !tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "device"),
        "one device is filled in, so the schema must not demand it: {tool}"
    );
}

#[tokio::test]
async fn an_aggregate_call_reaches_the_named_device_and_audits_it() {
    let fixture = Fixture::new("aggregate-call");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xa8)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xa9)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": b.clone()}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut db).await;
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        answer(
            &mut db,
            &frame,
            json!({"jsonrpc": "2.0", "id": 2, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(b)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// A token that reaches one device is a fleet token with one answer: a call that omits `device`
/// reaches it, and the audit names it.
#[tokio::test]
async fn an_aggregate_call_without_a_device_reaches_the_only_one_in_scope() {
    let fixture = Fixture::new("aggregate-default-one");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xc4)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        answer(
            &mut da,
            &frame,
            json!({"jsonrpc": "2.0", "id": 4, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// Several devices are several answers: the console refuses rather than guessing, and the refusal
/// names every candidate so the caller can pick one.
#[tokio::test]
async fn an_aggregate_call_without_a_device_is_refused_when_several_are_in_scope() {
    let fixture = Fixture::new("aggregate-default-many");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xc5)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xc6)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 5, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x"}}
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602), "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains(&a), "{message}");
    assert!(message.contains(&b), "{message}");
    assert!(message.contains("params.arguments.device"), "{message}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["detail"] == json!("missing_device")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **A REGISTERED DEVICE OUTSIDE THE TOKEN IS STILL OUTSIDE THE TOKEN.** The second device is
/// registered (so it is in the console's fleet, not a typo) but the token names only the first:
/// the call is the scope refusal, not a 404, and the in-scope device is not reached either.
#[tokio::test]
async fn an_aggregate_call_to_a_second_registered_device_outside_the_scope_is_forbidden() {
    let fixture = Fixture::new("aggregate-second-out-of-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd2)).await;
    let (b, _tb) = fixture.register(&signing_key(0xd3)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 21, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": b.clone()}}
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001), "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains("not permitted by this token"), "{message}");
    assert_eq!(body["error"]["data"]["device"], json!(b));
    assert!(
        tokio::time::timeout(Duration::from_millis(250), next_json(&mut da))
            .await
            .is_err(),
        "the in-scope device must not be reached by a call that named another"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!(b)
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **A MALFORMED `device` IS THE INVALID-PARAMS REFUSAL, NOT A DEFAULT.** An empty string and a
/// number are present-but-not-a-device-name: the console refuses them with the same -32602 it has
/// always used, and never falls back to the only device in scope.
#[tokio::test]
async fn an_aggregate_call_with_a_malformed_device_argument_is_refused() {
    let fixture = Fixture::new("aggregate-malformed-device");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd4)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    for (id, device) in [(22, json!("")), (23, json!(7))] {
        let (status, body) = send(
            fixture.app(),
            aggregate_request(
                &token,
                json!({
                    "jsonrpc": "2.0", "id": id, "method": "tools/call",
                    "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": device}}
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["error"]["code"], json!(-32602), "{body}");
        let message = body["error"]["message"].as_str().expect("a reason");
        assert!(
            message.contains("requires params.arguments.device"),
            "{message}"
        );
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(250), next_json(&mut da))
            .await
            .is_err(),
        "a malformed device argument is never replaced by the only device in scope"
    );
    let audit = audit_lines(&fixture);
    assert_eq!(
        audit
            .iter()
            .filter(|line| line["kind"] == json!("denied")
                && line["detail"] == json!("missing_device")
                && line["token_id"] == json!(token_id))
            .count(),
        2,
        "{audit:?}"
    );
}

/// **`arguments: null` IS AN OMITTED `arguments`.** JSON null is how some clients spell "no
/// arguments": it defaults to the only device in scope, and the forwarded request keeps the null
/// the caller sent (the console removes only a `device` it found).
#[tokio::test]
async fn an_aggregate_call_with_null_arguments_defaults_to_the_only_device() {
    let fixture = Fixture::new("aggregate-null-arguments");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xd5)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 24, "method": "tools/call",
                "params": {"name": "files.read", "arguments": null}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert!(frame["mcp"]["params"]["arguments"].is_null(), "{frame}");
        answer(
            &mut da,
            &frame,
            json!({"jsonrpc": "2.0", "id": 24, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **THE DEFAULT IS THE REGISTERED COUNT, NOT THE TOKEN'S LIST LENGTH.** A token that names two
/// devices, only one of which is registered here, is the one-device case: omission reaches A.
/// No HTTP route can leave that state behind (creation validates every id and removal revokes the
/// token: `an_aggregate_token_validates_every_device_in_its_scope`,
/// `removing_a_device_revokes_the_aggregate_tokens_that_list_it`), so the second row is retired on
/// disk between restarts, exactly as an external registry edit would.
#[tokio::test]
async fn an_aggregate_call_defaults_to_the_only_registered_of_two_allowed_devices() {
    let mut fixture = Fixture::new("aggregate-allowed-two-registered-one");
    let session = fixture.authenticate().await;
    let (a, ta) = fixture.register(&signing_key(0xd6)).await;
    let (b, _tb) = fixture.register(&signing_key(0xd7)).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let path = fixture.config.data.join("devices.json");
    let rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    let kept: Vec<Value> = rows
        .into_iter()
        .filter(|row| row["id"] != json!(b))
        .collect();
    assert_eq!(kept.len(), 1, "one device row is retired");
    fs::write(
        &path,
        serde_json::to_vec(&kept).expect("the registry serializes"),
    )
    .expect("the registry is writable");
    let restarted = fixture.restart();
    fixture.console = restarted;

    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &a, &ta)
        .await
        .expect("the device channel");
    tokio::task::yield_now().await;
    let first = tokio::time::timeout(Duration::from_secs(2), device.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    assert!(
        matches!(&first, WsMessage::Text(text) if text.as_str().contains("\"events\"")),
        "the first frame is the journal subscription: {first:?}"
    );

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 25, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        answer(
            &mut device,
            &frame,
            json!({"jsonrpc": "2.0", "id": 25, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(a)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

/// **A READ'S WAIT IS THE CLIENT'S WAIT.** A `terminal.read` long poll with a legal `wait_ms` must
/// not be cut by the console's general `/mcp` bound: the device spends its own wait and the client
/// sees that answer. The fixture's general bound is 300 ms, well under the 1.5 s wait this call
/// asks for, so the general bound is what would answer if the read were not given its own.
#[tokio::test]
async fn a_read_long_poll_waits_past_the_general_bound_for_its_wait_ms() {
    let fixture = Fixture::with_timeout("aggregate-read-wait", Duration::from_millis(300));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _device_token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["terminal.read"],
    )
    .await;

    let started = std::time::Instant::now();
    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 12, "method": "tools/call",
                "params": {
                    "name": "terminal.read",
                    "arguments": {
                        "device": device_id,
                        "id": "session-1",
                        "cursor": 4,
                        "wait_ms": 1_500,
                    },
                },
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        assert_eq!(frame["mcp"]["params"]["arguments"]["wait_ms"], json!(1_500));
        // The device spends part of its legal wait, then answers.
        tokio::time::sleep(Duration::from_millis(700)).await;
        answer(
            &mut device,
            &frame,
            json!({
                "jsonrpc": "2.0", "id": 12,
                "result": tool_result(json!({
                    "data": "answered-after-its-wait", "cursor": 9, "alive": true
                })),
            }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("the device's read text: {body}"));
    assert!(text.contains("answered-after-its-wait"), "{text}");
    assert!(
        started.elapsed() >= Duration::from_millis(600),
        "the console answered before the device's wait ended: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn an_aggregate_call_resolves_a_unique_name_and_strips_it() {
    let fixture = Fixture::new("aggregate-name");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xae)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xaf)).await;
    let session = fixture.authenticate().await;
    let (status, renamed) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{b}/name"),
            &session,
            json!({ "name": "bench" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "rename: {renamed}");
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[a, b.clone()], &["files.read"]).await;

    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "bench"}}
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut db).await;
        assert!(frame["mcp"]["params"]["arguments"].get("device").is_none());
        assert_eq!(frame["mcp"]["params"]["arguments"]["path"], json!("C:\\x"));
        answer(
            &mut db,
            &frame,
            json!({"jsonrpc": "2.0", "id": 2, "result": {"content": [{"type": "text", "text": "ok"}]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("mcp")
            && line["device_id"] == json!(b)
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn an_out_of_scope_name_is_audited_as_requested() {
    let fixture = Fixture::new("aggregate-name-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xb0)).await;
    let (c, _tc, _dc) = connected_device(&fixture, &server, &signing_key(0xb1)).await;
    let session = fixture.authenticate().await;
    let (status, renamed) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{c}/name"),
            &session,
            json!({ "name": "attic" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "rename: {renamed}");
    let (token_id, token) = aggregate_token_for(&fixture, &session, &[a], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "attic"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("attic")
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn an_ambiguous_name_is_refused_with_the_scope_error_and_audited_as_requested() {
    let fixture = Fixture::new("aggregate-name-ambiguous");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xb3)).await;
    let session = fixture.authenticate().await;
    for id in [&a, &b] {
        let (status, renamed) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/fleet/{id}/name"),
                &session,
                json!({ "name": "bench" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "rename: {renamed}");
    }
    let (token_id, token) = aggregate_token_for(&fixture, &session, &[a, b], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "bench"}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("ambiguous") && message.contains("use the machine id"),
        "an ambiguous name says how to disambiguate: {message}"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("bench")
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn an_aggregate_token_cannot_reach_another_device() {
    let fixture = Fixture::new("aggregate-scope");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, _da) = connected_device(&fixture, &server, &signing_key(0xaa)).await;
    let (b, _tb, _db) = connected_device(&fixture, &server, &signing_key(0xab)).await;
    let (c, _tc, _dc) = connected_device(&fixture, &server, &signing_key(0xac)).await;
    let session = fixture.authenticate().await;
    let (token_id, token) = aggregate_token_for(&fixture, &session, &[a, b], &["files.read"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": c.clone()}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains("not permitted by this token"), "{message}");
    assert!(message.contains("not in the token's fleet"), "{message}");
    assert!(message.contains("Mint a token"), "{message}");
    assert_eq!(body["error"]["data"]["device"], json!(c));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!(c)
            && line["detail"] == json!("device_not_permitted")
            && line["token_id"] == json!(token_id)),
        "{audit:?}"
    );
}

#[tokio::test]
async fn a_device_token_is_refused_on_the_aggregate_route() {
    let fixture = Fixture::new("aggregate-device-token");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xad)).await;
    let (_, created) = fixture
        .create_token(&session, &device_id, "one", &["files.read"], false)
        .await;
    let token = created["token"].as_str().expect("the secret").to_owned();

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        aggregate_request(&token, json!({"jsonrpc": "2.0", "id": 4, "method": "ping"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\""),
        "a live token at the wrong door is still a bearer challenge"
    );
    let door = format!("/mcp/{}…", &device_id[..12]);
    let message = body["message"]
        .as_str()
        .expect("a live token's refusal names the door it opens");
    assert!(
        message.contains(&door),
        "the 401 named {message:?}, not the device door {door:?}"
    );
    assert!(
        message.contains("/mcp/all takes a fleet token"),
        "the 401 did not name the fleet door that accepts a fleet token: {message:?}"
    );

    let (status, body) = send(
        fixture.app(),
        post_token(&device_id, &token, ping_request()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the same token still opens its own door: {body}"
    );
}

#[tokio::test]
async fn an_aggregate_token_is_refused_on_a_device_route() {
    let fixture = Fixture::new("aggregate-on-device");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xae)).await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["files.read"],
    )
    .await;

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            json!({"jsonrpc": "2.0", "id": 5, "method": "ping"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\"")
    );
    let message = body["message"]
        .as_str()
        .expect("a live token's refusal names the door it opens");
    assert!(
        message.contains("this token is for /mcp/all"),
        "the 401 did not name the fleet door the token opens: {message:?}"
    );
    assert!(
        message.contains("device endpoint takes a device token"),
        "the 401 did not say what this endpoint takes: {message:?}"
    );

    let (status, body) = send(fixture.app(), aggregate_request(&token, ping_request())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the same token still opens the fleet door: {body}"
    );
}

#[tokio::test]
async fn an_empty_aggregate_list_is_a_retryable_503() {
    let fixture = Fixture::new("aggregate-offline");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xaf)).await;
    let (_id, token) = aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;

    let (status, _) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({"jsonrpc": "2.0", "id": 6, "method": "tools/list"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn an_aggregate_token_initializes_without_a_device() {
    let fixture = Fixture::new("aggregate-initialize");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xb1)).await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["files.read"],
    )
    .await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({"jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["serverInfo"]["name"],
        json!("summrise-console")
    );
    assert!(body["result"]["instructions"]
        .as_str()
        .unwrap()
        .contains(&device_id));
}

#[tokio::test]
async fn a_created_token_is_shown_once_and_only_its_hash_is_stored() {
    let fixture = Fixture::new("token-create");
    let (device_id, _token) = fixture.register(&signing_key(0xb0)).await;
    let session = fixture.authenticate().await;
    let now = fixture.now_ms();

    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "  laptop-dsh  ",
            &["files.read", "memory.search"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"]
        .as_str()
        .expect("the create response carries the token")
        .to_owned();
    assert!(plaintext.starts_with("srm_"), "{plaintext}");
    assert_eq!(plaintext.len(), 68, "srm_ plus 64 hex: {plaintext}");
    assert!(
        plaintext[4..]
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "the body is 64 lowercase hex: {plaintext}"
    );
    assert_eq!(created["name"], json!("laptop-dsh"), "the name is trimmed");
    assert_eq!(
        created["kind"],
        json!("device"),
        "the metadata names the door the token opens"
    );
    assert_eq!(created["device_id"], json!(device_id));
    assert_eq!(created["tools"], json!(["files.read", "memory.search"]));
    assert_eq!(created["allow_destructive"], json!(false));
    assert_eq!(created["created_at_ms"], json!(now));
    let id = created["id"].as_str().expect("an id").to_owned();

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let list = list.as_array().expect("a list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], json!(id));
    assert_eq!(list[0]["name"], json!("laptop-dsh"));
    assert_eq!(list[0]["kind"], json!("device"));
    assert_eq!(list[0]["device_id"], json!(device_id));
    assert_eq!(list[0]["tools"], json!(["files.read", "memory.search"]));
    assert!(
        list[0].get("token").is_none(),
        "the list never repeats the secret: {}",
        list[0]
    );
    assert!(
        list[0].get("hash").is_none(),
        "the list carries no hash: {}",
        list[0]
    );

    let on_disk = fs::read_to_string(fixture.config.data.join("tokens.json"))
        .expect("the tokens file is readable");
    let hash = hex_encode(&Sha256::digest(plaintext.as_bytes()));
    assert!(
        on_disk.contains(&hash),
        "the file keeps the hash: {on_disk}"
    );
    assert!(
        on_disk.contains("\"kind\":\"device\""),
        "the file writes the door it opens: {on_disk}"
    );
    assert!(
        !on_disk.contains(&plaintext),
        "the file must never hold the token: {on_disk}"
    );
    let audit_on_disk =
        serde_json::to_string(&audit_lines(&fixture)).expect("the audit serializes");
    assert!(
        !audit_on_disk.contains(&plaintext),
        "no audit line carries the token: {audit_on_disk}"
    );
    assert!(
        audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("token") && line["device_id"] == json!(device_id)),
        "the mint is an audited operator action"
    );

    // Newest first, and it survives a restart.
    fixture.advance_ms(1_000);
    let (status, second) = fixture
        .create_token(&session, &device_id, "desktop", &["files.read"], true)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{second}");
    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list[0]["id"], second["id"], "newest first: {list}");
    assert_eq!(list[1]["id"], json!(id));

    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let (status, list) = send(restarted.router(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list.as_array().expect("a list").len(),
        2,
        "a restart still lists the tokens: {list}"
    );
}

/// Rotation is one replacement: the old secret is refused at once, the new one reaches the same
/// device with the same scope, and the answer is the only place the new secret appears.
#[tokio::test]
async fn a_rotated_token_kills_the_old_one_and_keeps_the_scope() {
    let fixture = Fixture::new("token-rotate");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read", "memory.search"],
            true,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let old_plaintext = created["token"]
        .as_str()
        .expect("the create response carries the token")
        .to_owned();
    let old_id = created["id"].as_str().expect("an id").to_owned();

    fixture.advance_ms(5_000);
    let rotated_at = fixture.now_ms();
    let (status, rotated) = fixture.rotate_token(&session, &old_id).await;

    assert_eq!(status, StatusCode::CREATED, "{rotated}");
    let plaintext = rotated["token"]
        .as_str()
        .expect("the rotate response carries the new token")
        .to_owned();
    let id = rotated["id"].as_str().expect("the new id").to_owned();
    assert!(plaintext.starts_with("srm_"), "{plaintext}");
    assert_eq!(plaintext.len(), 68, "srm_ plus 64 hex: {plaintext}");
    assert_ne!(plaintext, old_plaintext, "a rotation mints a new secret");
    assert_ne!(id, old_id, "a rotation mints a new id");
    assert_eq!(rotated["name"], created["name"], "the name is kept");
    assert_eq!(
        rotated["device_id"], created["device_id"],
        "the device is kept"
    );
    assert_eq!(rotated["tools"], created["tools"], "the tools are kept");
    assert_eq!(
        rotated["allow_destructive"], created["allow_destructive"],
        "the destructive consent is kept"
    );
    assert_eq!(
        rotated["created_at_ms"],
        json!(rotated_at),
        "the new record is created now"
    );
    assert!(
        rotated.get("last_used_ms").is_none(),
        "the new record has never been used: {rotated}"
    );
    let mut rotated_fields: Vec<&String> = rotated
        .as_object()
        .expect("the rotate answer is an object")
        .keys()
        .collect();
    let mut created_fields: Vec<&String> = created
        .as_object()
        .expect("the create answer is an object")
        .keys()
        .collect();
    rotated_fields.sort();
    created_fields.sort();
    assert_eq!(
        rotated_fields, created_fields,
        "rotation answers in the create shape"
    );

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let list = list.as_array().expect("a list");
    assert_eq!(
        list.len(),
        1,
        "rotation replaced the record instead of adding one: {list:?}"
    );
    assert_eq!(list[0]["id"], json!(id));
    assert!(
        list[0].get("token").is_none() && list[0].get("hash").is_none(),
        "the list stays metadata only: {}",
        list[0]
    );

    let (status, body) = send(
        fixture.app(),
        post_token(&device_id, &old_plaintext, ping_request()),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the old token is dead at once: {body}"
    );
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("not one this console issued, or it was revoked"),
        "the old secret reads as a revoked token: {body}"
    );

    let request = json!({ "jsonrpc": "2.0", "id": 31, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let token = &frame["token"];
        assert!(
            token["token_id"].as_str().is_some(),
            "the frame carries a token scope"
        );
        assert_eq!(
            token["scopes"],
            json!(["files.read", "memory.search"]),
            "the new token keeps the same tools"
        );
        assert_eq!(
            token["allow_destructive"],
            json!(true),
            "the new token keeps the destructive consent"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 31, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "the new token works: {body}");

    let on_disk = fs::read_to_string(fixture.config.data.join("tokens.json"))
        .expect("the tokens file is readable");
    let old_hash = hex_encode(&Sha256::digest(old_plaintext.as_bytes()));
    let new_hash = hex_encode(&Sha256::digest(plaintext.as_bytes()));
    assert!(
        !on_disk.contains(&old_hash),
        "the old hash is gone from the file: {on_disk}"
    );
    assert!(
        on_disk.contains(&new_hash),
        "the new hash is on disk: {on_disk}"
    );
    assert!(
        !on_disk.contains(&plaintext) && !on_disk.contains(&old_plaintext),
        "the file never holds a secret: {on_disk}"
    );
    let records: Vec<Value> = serde_json::from_str(&on_disk).expect("the file is a JSON list");
    assert_eq!(records.len(), 1, "one record after rotation: {records:?}");
    assert_eq!(records[0]["id"], json!(id));

    let audit = audit_text(&fixture);
    assert!(
        !audit.contains(&plaintext) && !audit.contains(&old_plaintext),
        "no audit line carries either secret: {audit}"
    );
}

/// A rotation reads as a creation and a revocation in the audit: the replacement's consent and the
/// old record's withdrawal, both naming the device.
#[tokio::test]
async fn a_rotation_is_audited_as_a_creation_and_a_revocation() {
    let fixture = Fixture::new("token-rotate-audit");
    let (device_id, _token) = fixture.register(&signing_key(0xb9)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.write"], true)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("an id").to_owned();

    fixture.advance_ms(1_000);
    let (status, rotated) = fixture.rotate_token(&session, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated}");

    let lines = audit_lines(&fixture);
    let token_lines: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("token"))
        .collect();
    assert_eq!(
        token_lines.len(),
        2,
        "the mint and the rotation are both creations: {lines:?}"
    );
    let replacement = token_lines[1];
    assert_eq!(replacement["device_id"], json!(device_id));
    assert_eq!(
        replacement["detail"],
        json!("allow_destructive=true"),
        "the replacement's consent is recorded: {replacement}"
    );
    assert_eq!(replacement["status"], json!(201));

    let revocations: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("token_revoke"))
        .collect();
    assert_eq!(
        revocations.len(),
        1,
        "the old record is revoked in the same story: {lines:?}"
    );
    assert_eq!(revocations[0]["device_id"], json!(device_id));
    assert_eq!(revocations[0]["detail"], json!("rotated"));
    assert_eq!(revocations[0]["status"], json!(201));
    assert!(
        !audit_text(&fixture).contains("srm_"),
        "the audit never carries the secret"
    );
}

/// Rotating an id the console does not hold is the same typed 404 as revoking one.
#[tokio::test]
async fn rotating_an_unknown_token_is_404() {
    let fixture = Fixture::new("token-rotate-404");
    let session = fixture.authenticate().await;

    let (status, body) = fixture.rotate_token(&session, &"ee".repeat(32)).await;

    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body, json!({ "error": "no_such_token" }));
}

/// A token request reaches the device as a grant with exactly the token's tools and consent, a
/// sixty-second life and the console's signature — the device verifies it as any grant.
#[tokio::test]
async fn a_token_mints_a_sixty_second_grant_with_the_tokens_tools_and_consent() {
    let fixture = Fixture::new("token-mint");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb1)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read", "memory.search"],
            true,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let request = json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let token = &frame["token"];
        assert!(
            token["token_id"].as_str().is_some(),
            "the frame carries a token scope"
        );
        assert_eq!(token["device_id"], json!(device_id));
        assert_eq!(
            token["scopes"],
            json!(["files.read", "memory.search"]),
            "the scope names exactly the token's tools"
        );
        assert_eq!(
            token["allow_destructive"],
            json!(true),
            "the consent is the token's, not the caller's"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 11, "result": { "tools": [
                { "name": "files.read", "description": "read" },
                { "name": "files.write", "description": "write" },
            ]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["tools"],
        json!([{ "name": "files.read", "description": "read" }]),
        "the device's list is filtered to the token's tools: {body}"
    );
}

/// The token's tools are the grant's tools: a call outside them never reaches the device.
#[tokio::test]
async fn a_tool_outside_the_token_never_reaches_the_device() {
    let fixture = Fixture::new("token-tool-denied");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "reader", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let request = json!({
        "jsonrpc": "2.0",
        "id": 12,
        "method": "tools/call",
        "params": { "name": "files.write", "arguments": { "path": "denied.txt" } },
    });
    let (status, body) = send(fixture.app(), post_token(&device_id, &token, request)).await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(frame.is_err(), "a refused call must not reach the device");
    assert!(
        audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("denied")
                && line["tool"] == json!("files.write")
                && line["detail"] == json!("tool_not_permitted")),
        "the refusal is audited"
    );
}

/// **THE CONTROL PLANE IS NEVER WITHHELD.** A token minted before `txn.*` existed names only a
/// capability; it can still begin, work and commit through the console, because the gate groups
/// work and a record cannot be asked to name what did not exist when it was minted.
#[tokio::test]
async fn an_old_shaped_token_begins_works_and_commits_through_the_console() {
    let fixture = Fixture::new("old-token-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "dsh-old", &["files.write"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let begin = json!({ "jsonrpc": "2.0", "id": 21, "method": "tools/call",
        "params": { "name": "txn.begin", "arguments": { "purpose": "a record that predates txn" } } });
    let http = send(fixture.app(), post_token(&device_id, &token, begin));
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("txn.begin"), "{frame}");
        assert_eq!(
            frame_arguments(&frame)["purpose"],
            json!("a record that predates txn"),
            "{frame}"
        );
        assert_eq!(
            frame["token"]["scopes"],
            json!(["files.write"]),
            "the frame carries the old record's list"
        );
        assert!(
            frame["token"].get("v").is_none(),
            "a token frame is the legacy shape: a 2.0.47 device reads it unchanged: {frame}"
        );
        answer(
            &mut device,
            &frame,
            with_structured(
                tools_call_answer(
                    frame["id"].clone(),
                    &json!({ "txn": "txn-old", "started_at_ms": START_MS }).to_string(),
                    false,
                ),
                json!({ "txn": "txn-old", "started_at_ms": START_MS }),
            ),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(
        status,
        StatusCode::OK,
        "the control plane reaches the device: {body}"
    );
    assert_eq!(
        body["result"]["structuredContent"]["txn"], "txn-old",
        "{body}"
    );

    // The capability the record does name still works, forwarded as before: the control plane is
    // not a licence to reach anything else.
    let work = json!({ "jsonrpc": "2.0", "id": 22, "method": "tools/call",
        "params": { "name": "files.write", "arguments": { "path": "old.txt", "content": "ok" } } });
    let http = send(fixture.app(), post_token(&device_id, &token, work));
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("files.write"), "{frame}");
        answer_tool(&mut device, &frame, json!({ "path": "old.txt" })).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(false), "{body}");

    let commit = json!({ "jsonrpc": "2.0", "id": 23, "method": "tools/call",
        "params": { "name": "txn.commit", "arguments": { "txn": "txn-old" } } });
    let http = send(fixture.app(), post_token(&device_id, &token, commit));
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&frame), Some("txn.commit"), "{frame}");
        assert_eq!(frame_arguments(&frame)["txn"], json!("txn-old"), "{frame}");
        let receipt = json!({ "txn": "txn-old", "state": "committed",
            "observed": { "calls": 1, "failures": 0, "refusals": 0, "duration_ms": 5 } });
        answer(
            &mut device,
            &frame,
            with_structured(
                tools_call_answer(frame["id"].clone(), &receipt.to_string(), false),
                receipt,
            ),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["structuredContent"]["state"], "committed",
        "{body}"
    );
}

/// A revoked record is not a credential: it cannot begin a transaction either.
#[tokio::test]
async fn a_revoked_token_cannot_begin_a_transaction() {
    let fixture = Fixture::new("revoked-token-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb9)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "dsh-revoked", &["files.write"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let id = created["id"].as_str().expect("an id").to_owned();
    let (status, _) = send(
        fixture.app(),
        delete(&format!("/tokens/{id}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let begin = json!({ "jsonrpc": "2.0", "id": 31, "method": "tools/call",
        "params": { "name": "txn.begin", "arguments": { "purpose": "revoked" } } });
    let (status, body) = send(fixture.app(), post_token(&device_id, &token, begin)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"), "{body}");
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(
        frame.is_err(),
        "a revoked record must not reach the device: {frame:?}"
    );
}

/// **A CLIENT'S BARE `runs.exec` NEEDS NO SESSION OR TXN (MCP P2).** The console opens one session
/// and one session-bound transaction under the caller's grant, tags the call with it, commits it,
/// and hands both ids back in the result. A failed run aborts the record and closes the session; an
/// explicit txn opens nothing; a record already holding the caller's slot is a clear refusal, and
/// the console never aborts work it did not begin.
#[tokio::test]
async fn a_bare_runs_exec_rides_an_implicit_session_bound_transaction() {
    let fixture = Fixture::new("runs-exec-one-shot");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbb)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "dsh-one-shot",
            &["runs.exec", "terminal.create"],
            true,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let exec = |id: u64, arguments: Value| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": { "name": "runs.exec", "arguments": arguments } })
    };
    // 1. Success: create -> begin{session} -> tagged exec -> one commit, and the ids come back.
    let http = send(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            exec(41, json!({ "command": "hostname" })),
        ),
    );
    let device_side = async {
        let create = expect_call(&mut device, "terminal.create").await;
        assert_eq!(frame_arguments(&create)["kind"], json!("pty"), "{create}");
        answer_tool(
            &mut device,
            &create,
            json!({ "id": "session-41", "kind": "pty" }),
        )
        .await;

        let (begin, purpose) = expect_begin(&mut device).await;
        assert_eq!(
            frame_arguments(&begin)["session"],
            json!("session-41"),
            "the implicit transaction is session-bound: {begin}"
        );
        assert!(
            purpose.contains("runs.exec"),
            "the purpose says what it is for: {purpose}"
        );
        answer_begin(&mut device, &begin, "txn-41").await;

        let run = expect_call(&mut device, "runs.exec").await;
        assert_eq!(frame_txn(&run), Some("txn-41"), "{run}");
        answer_tool(
            &mut device,
            &run,
            json!({ "id": "run-41", "exit_code": 0, "timed_out": false, "duration_ms": 1 }),
        )
        .await;

        let commit = expect_call(&mut device, "txn.commit").await;
        assert_eq!(frame_arguments(&commit)["txn"], json!("txn-41"), "{commit}");
        answer_tool(
            &mut device,
            &commit,
            json!({ "txn": "txn-41", "state": "committed" }),
        )
        .await;
        // One commit, not two: the success path ends the record exactly once.
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    let run_body: Value = serde_json::from_str(
        body["result"]["content"][0]["text"]
            .as_str()
            .expect("the run's text"),
    )
    .expect("the run's JSON");
    assert_eq!(run_body["txn"], json!("txn-41"), "{body}");
    assert_eq!(run_body["session"], json!("session-41"), "{body}");
    assert_eq!(run_body["auto"], json!(true), "{body}");
    assert_eq!(run_body["id"], json!("run-41"), "the run's facts are kept");

    // 2. Failure: the run refuses, so the record is aborted and its session closed, never committed.
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, exec(42, json!({ "command": "false" }))),
    );
    let device_side = async {
        let create = expect_call(&mut device, "terminal.create").await;
        answer_tool(
            &mut device,
            &create,
            json!({ "id": "session-42", "kind": "pty" }),
        )
        .await;
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-42").await;

        let run = expect_call(&mut device, "runs.exec").await;
        assert_eq!(frame_txn(&run), Some("txn-42"), "{run}");
        answer_refused(&mut device, &run, "runs.exec: the command failed").await;

        let abort = expect_call(&mut device, "txn.abort").await;
        assert_eq!(frame_arguments(&abort)["txn"], json!("txn-42"), "{abort}");
        answer_tool(
            &mut device,
            &abort,
            json!({ "txn": "txn-42", "state": "aborted" }),
        )
        .await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(
            frame_arguments(&close)["id"],
            json!("session-42"),
            "the session is closed with the record: {close}"
        );
        answer_tool(&mut device, &close, json!({ "id": "session-42" })).await;
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["result"]["isError"], json!(true), "{body}");

    // 3. An explicit txn keeps today's behavior exactly: the frame is forwarded, nothing opens.
    let http = send(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            exec(43, json!({ "command": "hostname", "txn": "txn-explicit" })),
        ),
    );
    let device_side = async {
        let run = expect_call(&mut device, "runs.exec").await;
        assert_eq!(frame_txn(&run), Some("txn-explicit"), "{run}");
        answer_tool(&mut device, &run, json!({ "id": "run-43", "exit_code": 0 })).await;
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        body["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| !text.contains("\"auto\"")),
        "an explicit call is not decorated: {body}"
    );

    // 4. The caller's slot is already held (two working records can do this): the device's refusal
    // is the answer, the session is closed again, and the open record is left alone.
    let http = send(
        fixture.app(),
        post_token(
            &device_id,
            &token,
            exec(44, json!({ "command": "hostname" })),
        ),
    );
    let device_side = async {
        let create = expect_call(&mut device, "terminal.create").await;
        answer_tool(
            &mut device,
            &create,
            json!({ "id": "session-44", "kind": "pty" }),
        )
        .await;
        let (begin, _) = expect_begin(&mut device).await;
        answer_already_open(&mut device, &begin, "txn-held", "someone else's purpose").await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(
            frame_arguments(&close)["id"],
            json!("session-44"),
            "{close}"
        );
        answer_tool(&mut device, &close, json!({ "id": "session-44" })).await;
        // No abort: the record is not this call's to end.
        expect_no_more(&mut device).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["error"], json!("transaction_unavailable"), "{body}");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("txn_already_open")),
        "the device's own sentence is the refusal: {body}"
    );
}

/// A made-up token is refused before the control plane is considered.
#[tokio::test]
async fn an_unknown_token_cannot_begin_a_transaction() {
    let fixture = Fixture::new("unknown-token-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xba)).await;
    let unknown = format!("srm_{}", "11".repeat(32));
    let begin = json!({ "jsonrpc": "2.0", "id": 32, "method": "tools/call",
        "params": { "name": "txn.begin", "arguments": { "purpose": "unknown" } } });
    let (status, body) = send(fixture.app(), post_token(&device_id, &unknown, begin)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"), "{body}");
    assert!(
        denial_lines(&fixture)
            .iter()
            .any(|line| line["detail"] == json!("unknown_api_token")),
        "the refusal names the credential, not the tool"
    );
    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(
        frame.is_err(),
        "an unissued record must not reach the device: {frame:?}"
    );
}

/// **THE TOOLS/LIST CONTRACT NAMES THE CONTROL PLANE.** A record that predates `txn.*` is shown
/// the three verbs its client must call to group work, and nothing else it was not granted.
#[tokio::test]
async fn a_tokens_tool_list_names_the_transaction_tools() {
    let fixture = Fixture::new("token-tool-list-control-plane");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbb)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "reader", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let request = json!({ "jsonrpc": "2.0", "id": 41, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, request.clone()),
    );
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(frame["mcp"], request, "{frame}");
        assert_eq!(
            frame["token"]["scopes"],
            json!(["files.read"]),
            "the device is asked with the record's own list"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 41, "result": { "tools": [
                { "name": "files.read", "description": "read" },
                { "name": "files.write", "description": "write" },
                { "name": "txn.begin", "description": "begin" },
                { "name": "txn.commit", "description": "commit" },
                { "name": "txn.abort", "description": "abort" },
            ]}}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<&str> = body["result"]["tools"]
        .as_array()
        .expect("a tools array")
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name"))
        .collect();
    assert_eq!(
        names,
        ["files.read", "txn.begin", "txn.commit", "txn.abort"],
        "the list names the record's tool and the control plane: {body}"
    );
    assert!(
        !names.contains(&"files.write"),
        "a capability the record does not name stays withheld: {body}"
    );
}

/// A token-authenticated call is attributed to the record — the id, never the secret — and moves the
/// token's last use, which the operator's list shows.
#[tokio::test]
async fn a_token_call_moves_last_used_and_names_the_token_in_the_audit() {
    let fixture = Fixture::new("token-last-used");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb6)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read", "memory.search"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();
    let id = created["id"].as_str().expect("an id").to_owned();

    fixture.advance_ms(5_000);
    let listed_at = fixture.now_ms();
    let list_request = json!({ "jsonrpc": "2.0", "id": 21, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, list_request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], list_request);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 21, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list[0]["last_used_ms"],
        json!(listed_at),
        "the list shows when the token was used: {list}"
    );

    // A tools/call carries the tool as well as the token.
    fixture.advance_ms(1_000);
    let call_at = fixture.now_ms();
    let call = json!({
        "jsonrpc": "2.0",
        "id": 22,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, call.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], call);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 22, "result": { "content": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let lines = audit_lines(&fixture);
    let mcp: Vec<&Value> = lines
        .iter()
        .filter(|line| line["kind"] == json!("mcp"))
        .collect();
    assert_eq!(mcp.len(), 2, "one line per call: {lines:?}");
    assert_eq!(
        mcp[0]["token_id"],
        json!(id),
        "the tools/list line names the token: {}",
        mcp[0]
    );
    assert!(
        mcp[0].get("tool").is_none(),
        "tools/list names no tool: {}",
        mcp[0]
    );
    assert_eq!(
        mcp[1]["token_id"],
        json!(id),
        "the tools/call line names the token too: {}",
        mcp[1]
    );
    assert_eq!(mcp[1]["tool"], json!("files.read"));

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(
        list[0]["last_used_ms"],
        json!(call_at),
        "a second call moves the use even inside the save window: {list}"
    );

    let audit = audit_text(&fixture);
    assert!(
        !audit.contains("srm_") && !audit.contains(&plaintext),
        "the audit must never carry the secret: {audit}"
    );
}

/// A grant-authenticated call has no token record to name, so its audit line carries no token_id.
#[tokio::test]
async fn a_grant_call_has_no_token_id() {
    let fixture = Fixture::new("grant-no-token-id");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb7)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let lines = audit_lines(&fixture);
    let mcp = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert!(
        mcp.get("token_id").is_none(),
        "a grant has no token record to name: {mcp}"
    );
}

/// A grant on the standard route is a client's call with no token record. `token_id` cannot tell a
/// client from the console — the operator's own `/mcp` carries none either — so the caller is a
/// separate fact, and this is the case that proves it.
#[tokio::test]
async fn a_grant_authenticated_call_is_still_a_client() {
    let fixture = Fixture::new("grant-caller");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

    let http = send(
        fixture.app(),
        post_standard(&device_id, &grant, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert!(
        line.get("token_id").is_none(),
        "a grant has no token record to name: {line}"
    );
    assert_eq!(
        line["caller"],
        json!("client"),
        "the audience is the route, not the credential's token record: {line}"
    );
}

/// The console's own page calls `/mcp` on the operator session. That call is the console's, not the
/// AI's, and both the line and the live event say so.
#[tokio::test]
async fn a_console_call_names_the_console_on_its_line_and_event() {
    let fixture = Fixture::new("caller-console");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb9)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.list", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": [] }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "\"caller\":\"console\"").await;
    assert!(
        seen.contains("\"caller\":\"console\""),
        "the live event names the console: {seen}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert_eq!(line["caller"], json!("console"), "{line}");
}

/// An AI client's call through `/mcp/:id` is the client's, on the line and on the event.
#[tokio::test]
async fn a_client_call_names_the_client_on_its_line_and_event() {
    let fixture = Fixture::new("caller-client");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xba)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    read_until(&mut socket, &mut seen, "\"caller\":\"client\"").await;
    assert!(
        seen.contains("\"caller\":\"client\""),
        "the live event names the client: {seen}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the mcp line");
    assert_eq!(line["caller"], json!("client"), "{line}");
}

/// The live event names the token record that made a client's call, not only the line read back from
/// `/audit`: the newest rows are the live ones, so a tokenless event would hide the token behind the
/// call exactly where the page looks first.
#[tokio::test]
async fn a_token_call_publishes_its_token_on_the_live_event() {
    let fixture = Fixture::new("token-live-event");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xc3)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token_id = created["id"]
        .as_str()
        .expect("the token's record id")
        .to_owned();
    let plaintext = created["token"].as_str().expect("the token").to_owned();

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
    });
    let http = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let needle = format!("\"token_id\":\"{token_id}\"");
    read_until(&mut socket, &mut seen, &needle).await;
    assert!(
        seen.contains(&needle),
        "the live event carries the token record that made the call: {seen}"
    );
    assert!(
        seen.contains("\"caller\":\"client\""),
        "the event still names the audience: {seen}"
    );
}

/// The operator's own `/mcp` call has no token record, and the live event must not invent one: a
/// `token_id` on a console row would name a credential that did not make the call.
#[tokio::test]
async fn a_console_call_publishes_no_token_on_the_live_event() {
    let fixture = Fixture::new("console-live-event");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xc4)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.list", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": [] }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "\"caller\":\"console\"").await;
    assert!(
        seen.contains("\"caller\":\"console\""),
        "the live event names the console: {seen}"
    );
    assert!(
        !seen.contains("\"token_id\""),
        "the console's own call carries no token record: {seen}"
    );
}

/// An unknown token, a revoked one and one used against another device are all 401; the live
/// mismatch names the door it opens (the caller proved that credential), while an unknown or
/// withdrawn one stays bare. The denial log keeps the difference, and none of them can rotate the
/// audit.
#[tokio::test]
async fn an_unknown_revoked_or_mismatched_token_is_unauthorized() {
    let fixture = Fixture::new("token-unauthorized");
    let (device_a, _token_a) = fixture.register(&signing_key(0xb3)).await;
    let (device_b, _token_b) = fixture.register(&signing_key(0xb4)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_a, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let id = created["id"].as_str().expect("an id").to_owned();

    let (status, body) = send(fixture.app(), post_token(&device_b, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    let door = format!("/mcp/{}…", &device_a[..12]);
    let message = body["message"]
        .as_str()
        .expect("the live token's refusal names the door it opens");
    assert!(
        message.contains(&door),
        "the 401 named {message:?}, not the token's own door {door:?}"
    );
    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list[0].get("last_used_ms").is_none(),
        "a foreign-device attempt is not a use: {list}"
    );

    let unknown = format!("srm_{}", "00".repeat(32));
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_token(&device_a, &unknown, ping_request()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\""),
        "an unissued bearer gets the challenge, not a bare 401"
    );
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("not one this console issued, or it was revoked"),
        "{body}"
    );

    let (status, _) = send(
        fixture.app(),
        delete(&format!("/tokens/{id}"), Some(&session)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the operator revokes the token"
    );
    let (status, body) = send(fixture.app(), post_token(&device_a, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("not one this console issued, or it was revoked"),
        "a revoked token is not distinguished from an unissued one on the wire: {body}"
    );

    let denials = denial_lines(&fixture);
    assert!(
        denials.iter().any(
            |line| line["detail"] == json!("unknown_api_token") && line["status"] == json!(401)
        ),
        "the unknown/revoked credential is a denial line: {denials:?}"
    );
    assert!(
        denials
            .iter()
            .all(|line| line["detail"] != json!("api_token_device_mismatch")),
        "a live token used elsewhere is authenticated, so it is not a denial line"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["detail"] == json!("api_token_device_mismatch")
            && line["device_id"] == json!(device_b)
            && line.get("token_id").is_none()),
        "the foreign-device attempt is in the operator's audit and names no token: {audit:?}"
    );

    for request in [
        get("/tokens", None),
        post_json("/tokens", json!({})),
        post_json(&format!("/tokens/{id}/rotate"), json!({})),
        delete(&format!("/tokens/{id}"), None),
    ] {
        let (status, _) = send(fixture.app(), request).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "management needs the operator"
        );
    }
}

/// **A 401 TELLS THE CLIENT WHICH DOOR AND WHY.** Missing, non-bearer and unreadable credentials all
/// name the endpoint and carry the HTTP challenge; the body keeps the stable `unauthorized` code.
#[tokio::test]
async fn a_refused_bearer_names_the_door_and_the_challenge() {
    let fixture = Fixture::new("mcp-401-shape");
    let (device_id, _token) = fixture.register(&signing_key(0xc1)).await;
    let door = format!("/mcp/{}…", &device_id[..12]);

    for (authorization, reason) in [
        (None, "carried no bearer token"),
        (Some("Basic abcd"), "is not a Bearer token"),
    ] {
        let (status, headers, body) = send_with_headers(
            fixture.app(),
            standard_request(
                &device_id,
                authorization,
                Some("application/json"),
                Some("application/json"),
                Body::from(ping_request().to_string()),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{authorization:?}: {body}"
        );
        assert_eq!(body["error"], json!("unauthorized"));
        let message = body["message"].as_str().expect("a reason");
        assert!(message.contains(&door), "{authorization:?}: {message}");
        assert!(message.contains(reason), "{authorization:?}: {message}");
        assert!(
            message.contains("Authorization: Bearer"),
            "the sentence names the header to send: {message}"
        );
        assert_eq!(
            headers
                .get(header::WWW_AUTHENTICATE)
                .and_then(|value| value.to_str().ok()),
            Some("Bearer realm=\"summrise-console\""),
            "no credential at all gets the bare challenge"
        );
    }

    // A Bearer value that is not a token or a grant is a presented-but-invalid credential, and the
    // challenge says so.
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        standard_request(
            &device_id,
            Some("Bearer zz"),
            Some("application/json"),
            Some("application/json"),
            Body::from(ping_request().to_string()),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("neither a grant nor a token this console issued"),
        "{body}"
    );
    assert_eq!(
        headers
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok()),
        Some("Bearer realm=\"summrise-console\", error=\"invalid_token\"")
    );

    // The fleet door names itself too, and says which credential it takes.
    let (status, _, body) = send_with_headers(
        fixture.app(),
        Request::builder()
            .method("POST")
            .uri("/mcp/all")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(Body::from(ping_request().to_string()))
            .expect("the request builds"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let message = body["message"].as_str().expect("a reason");
    assert!(message.contains("/mcp/all"), "{message}");
    assert!(message.contains("fleet token"), "{message}");
}

/// **A REFUSED BEARER IS ATTRIBUTABLE, AND A VALID TOKEN IS STILL NAMED BY ID.**
///
/// The denial line carries a one-way fingerprint of the presented value, its length class, the
/// route and the peer, never the value. The fingerprint is stable for one credential and differs
/// for another, which is what lets an operator match a line to the token store. The valid token's
/// refused call stays in the operator's audit, named by its record id, exactly as before.
#[tokio::test]
async fn a_denial_is_fingerprinted_and_a_valid_token_is_still_named_by_id() {
    let fixture = Fixture::new("denial-attribution");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(0xc4)).await;
    let (token_id, token) =
        aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;
    let peer = Ipv4Addr::new(203, 0, 113, 7);

    let bogus = format!("srm_{}", "11".repeat(32));
    let (status, _) = send(
        fixture.app(),
        from_peer(aggregate_request(&bogus, ping_request()), peer),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let denials = denial_lines(&fixture);
    let line = denials.last().expect("the refusal is a denial line");
    assert_eq!(line["kind"], json!("denied"));
    assert_eq!(line["status"], json!(401));
    assert_eq!(line["detail"], json!("unknown_api_token"));
    assert_eq!(line["route"], json!("/mcp/all"));
    assert_eq!(line["source"], json!("203.0.113.7"));
    assert_eq!(line["credential_len"], json!("64-127"));
    let fingerprint = line["credential_fp"]
        .as_str()
        .expect("a fingerprint for a presented credential")
        .to_owned();
    assert_eq!(fingerprint.len(), 8);
    assert!(fingerprint.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(
        !line.to_string().contains(&bogus),
        "the token is never stored: {line}"
    );

    let newest_fingerprint = || -> String {
        denial_lines(&fixture)
            .last()
            .and_then(|line| line["credential_fp"].as_str().map(str::to_owned))
            .expect("the newest denial carries a fingerprint")
    };
    // The same credential fingerprints the same; a different one does not.
    let (status, _) = send(
        fixture.app(),
        from_peer(aggregate_request(&bogus, ping_request()), peer),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        newest_fingerprint(),
        fingerprint,
        "the same credential fingerprints the same"
    );
    let other = format!("srm_{}", "22".repeat(32));
    let (status, _) = send(
        fixture.app(),
        from_peer(aggregate_request(&other, ping_request()), peer),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_ne!(
        newest_fingerprint(),
        fingerprint,
        "a different credential fingerprints differently"
    );

    // The valid token's call that failed authorization is still the audit's, by record id.
    let (status, _) = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {
                    "name": "files.read",
                    "arguments": { "device": "deadbeef" },
                },
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["token_id"] == json!(token_id)),
        "the valid token is still named by id: {audit:?}"
    );
}

/// A valid token at a machine that does not exist is answered exactly like one at another
/// machine: the registry is not consulted for an id the credential does not name, so the console
/// cannot be used to learn which ids exist. The 401 names only the token's own door.
#[tokio::test]
async fn a_valid_token_at_an_unknown_machine_is_not_a_registry_probe() {
    let fixture = Fixture::new("token-unknown-machine");
    let (device_id, _token) = fixture.register(&signing_key(0xc2)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "reader", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    let missing = "cd".repeat(32);
    let (status, body) = send(fixture.app(), post_token(&missing, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    let message = body["message"].as_str().expect("a reason");
    assert!(
        message.contains(&format!("/mcp/{}…", &device_id[..12])),
        "the refusal names the door the token opens: {message}"
    );
    assert!(
        !message.contains(&missing),
        "the guessed id is never named beyond its bounded door echo: {message}"
    );
    assert!(
        !message.contains("no machine") && !message.contains("Machines page"),
        "the registry never answered, so it is never quoted: {message}"
    );
}

/// An unknown `device` in an aggregate call is a bad argument, not a token-scope refusal: the
/// operator is sent to check the id, not to mint another token.
#[tokio::test]
async fn an_unknown_device_in_an_aggregate_call_is_not_a_scope_refusal() {
    let fixture = Fixture::new("aggregate-unknown-machine");
    let (device_id, _token) = fixture.register(&signing_key(0xc3)).await;
    let session = fixture.authenticate().await;
    let (_token_id, fleet) =
        aggregate_token_for(&fixture, &session, &[device_id], &["state.get"]).await;

    let (status, body) = send(
        fixture.app(),
        aggregate_request(
            &fleet,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {
                    "name": "state.get",
                    "arguments": { "device": "deadbeefdeadbeef" }
                }
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(
        body["error"]["code"],
        json!(-32602),
        "an unknown machine is invalid params, not the token's -32001: {body}"
    );
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(message.contains("unknown device"), "{message}");
    assert!(message.contains("deadbeefdeadbeef"), "{message}");
    assert!(message.contains("Machines page"), "{message}");
    assert_eq!(body["error"]["data"]["device"], json!("deadbeefdeadbeef"));
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("deadbeefdeadbeef")
            && line["detail"] == json!("unknown_device")),
        "{audit:?}"
    );
}

/// Removing a device removes its tokens with it: no token outlives the machine it was scoped to.
#[tokio::test]
async fn removing_a_device_revokes_its_tokens() {
    let fixture = Fixture::new("token-device-removed");
    let (device_id, _channel) = fixture.register(&signing_key(0xb5)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");

    let request = Request::builder()
        .method("DELETE")
        .uri(format!("/fleet/{device_id}"))
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("the request builds");
    let (status, _) = send(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list, json!([]), "the device's token is gone: {list}");
    assert!(
        audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("token_revoke")
                && line["device_id"] == json!(device_id)
                && line["detail"] == json!("device_removed")),
        "the removal is audited with the device"
    );
}

/// Every refusal is the console's typed code, not a prose error.
#[tokio::test]
async fn token_management_refusals_are_typed() {
    let fixture = Fixture::new("token-refusals");
    let (device_id, _token) = fixture.register(&signing_key(0xb5)).await;
    let session = fixture.authenticate().await;

    let long = "n".repeat(81);
    let cases = [
        ("   ", StatusCode::BAD_REQUEST, "name_empty"),
        (long.as_str(), StatusCode::BAD_REQUEST, "invalid_name"),
    ];
    for (name, expected, code) in cases {
        let (status, body) = fixture
            .create_token(&session, &device_id, name, &["files.read"], false)
            .await;
        assert_eq!(status, expected, "{code}: {body}");
        assert_eq!(body["error"], json!(code));
    }

    let (status, body) = fixture
        .create_token(&session, &device_id, "no-tools", &[], false)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("empty_tools"));

    let (status, body) = fixture
        .create_token(
            &session,
            &device_id,
            "unknown-tool",
            &["no.such.tool"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));

    let unknown_device = "cd".repeat(32);
    let (status, body) = fixture
        .create_token(&session, &unknown_device, "ghost", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], json!("unknown_device"));

    let (status, body) = send(
        fixture.app(),
        delete(&format!("/tokens/{}", "ee".repeat(32)), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], json!("no_such_token"));

    for index in 0..64 {
        let (status, body) = fixture
            .create_token(
                &session,
                &device_id,
                &format!("client-{index}"),
                &["files.read"],
                false,
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "token {index}: {body}");
    }
    let (status, body) = fixture
        .create_token(&session, &device_id, "one-too-many", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert_eq!(body["error"], json!("too_many_tokens"));
}

/// A token minted with a lifetime reports the absolute date in its answer, in the list and after a
/// restart: the operator can see when it will stop working.
#[tokio::test]
async fn a_token_created_with_a_lifetime_reports_when_it_expires() {
    let fixture = Fixture::new("token-expiry-create");
    let (device_id, _token) = fixture.register(&signing_key(0xba)).await;
    let session = fixture.authenticate().await;
    let now = fixture.now_ms();
    let thirty_days_s = 30 * 24 * 3_600;
    let thirty_days_ms = thirty_days_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(thirty_days_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(
        created["expires_at_ms"],
        json!(now + thirty_days_ms),
        "the create answer carries the date"
    );

    let (status, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(now + thirty_days_ms),
        "the list shows the date: {list}"
    );

    let restarted = fixture.restart();
    let session = authenticate_on(&restarted).await;
    let (status, list) = send(restarted.router(), get("/tokens", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(now + thirty_days_ms),
        "a restart keeps the date: {list}"
    );
}

/// Absent is permanent and stays absent: a create without the field, its list row, and a rotation
/// all carry no expiry fact.
#[tokio::test]
async fn a_token_created_without_a_lifetime_is_permanent() {
    let fixture = Fixture::new("token-expiry-default");
    let (device_id, _token) = fixture.register(&signing_key(0xbb)).await;
    let session = fixture.authenticate().await;

    let (status, created) = fixture
        .create_token(&session, &device_id, "laptop-dsh", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert!(
        created.get("expires_at_ms").is_none(),
        "an absent lifetime is no fact: {created}"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list[0].get("expires_at_ms").is_none(),
        "the list omits the absent fact: {list}"
    );

    let id = created["id"].as_str().expect("an id").to_owned();
    fixture.advance_ms(1_000);
    let (status, rotated) = fixture.rotate_token(&session, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated}");
    assert!(
        rotated.get("expires_at_ms").is_none(),
        "rotation keeps a permanent token permanent: {rotated}"
    );
}

/// At `now == expires_at_ms` the token is expired: 401, a denial detail naming expiry, no grant, no
/// last use and no audit line. The check comes before the scope check, so a foreign device sees the
/// same expiry refusal rather than a device mismatch.
#[tokio::test]
async fn an_expired_token_is_refused_as_expired_without_a_grant_or_an_audit() {
    // A short `/mcp` wait, so the pre-implementation run fails fast instead of waiting for a device
    // that was never meant to answer.
    let fixture = Fixture::with_timeout("token-expired", Duration::from_millis(200));
    let server = TestServer::start(&fixture.console).await;
    let (device_a, _token_a, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbc)).await;
    let (device_b, _token_b) = fixture.register(&signing_key(0xbd)).await;
    let session = fixture.authenticate().await;
    let created_at = fixture.now_ms();
    let one_hour_s = 3_600;
    let one_hour_ms = one_hour_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_a,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(one_hour_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();
    let expires_at_ms = created_at + one_hour_ms;
    assert_eq!(created["expires_at_ms"], json!(expires_at_ms));

    fixture.advance_ms(one_hour_ms);
    assert_eq!(fixture.now_ms(), expires_at_ms, "the clock is at the edge");
    let audit_before = audit_lines(&fixture).len();
    let denials_before = denial_lines(&fixture).len();

    let (status, body) = send(fixture.app(), post_token(&device_a, &token, ping_request())).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "an expired token is a credential failure: {body}"
    );
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("bearer token has expired"),
        "{body}"
    );

    let (status, body) = send(fixture.app(), post_token(&device_b, &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(
        body["error"],
        json!("unauthorized"),
        "the wire code does not distinguish the reasons"
    );
    assert!(
        body["message"]
            .as_str()
            .expect("a reason")
            .contains("bearer token has expired"),
        "the sentence names expiry even on the foreign device: {body}"
    );

    let frame = tokio::time::timeout(Duration::from_millis(100), device.next()).await;
    assert!(frame.is_err(), "an expired token must not mint a grant");

    let denials: Vec<Value> = denial_lines(&fixture)
        .into_iter()
        .skip(denials_before)
        .collect();
    assert_eq!(
        denials.len(),
        2,
        "each attempt is a denial line: {denials:?}"
    );
    assert!(
        denials.iter().all(
            |line| line["detail"] == json!("expired_api_token") && line["status"] == json!(401)
        ),
        "the detail names expiry, even on the foreign device: {denials:?}"
    );
    assert_eq!(
        audit_lines(&fixture).len(),
        audit_before,
        "neither attempt touches the operator's audit"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert!(
        list[0].get("last_used_ms").is_none(),
        "an expired token is not marked used: {list}"
    );
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(expires_at_ms),
        "the list still shows the date: {list}"
    );
}

/// One millisecond before expiry the token still mints a grant: the boundary belongs to the refusal.
#[tokio::test]
async fn a_token_works_one_millisecond_before_it_expires() {
    let fixture = Fixture::new("token-almost-expired");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xbe)).await;
    let session = fixture.authenticate().await;
    let created_at = fixture.now_ms();
    let one_hour_s = 3_600;
    let one_hour_ms = one_hour_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(one_hour_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    fixture.advance_ms(one_hour_ms - 1);
    assert_eq!(fixture.now_ms(), created_at + one_hour_ms - 1);
    let request = json!({ "jsonrpc": "2.0", "id": 41, "method": "tools/list" });
    let http = send(
        fixture.app(),
        post_token(&device_id, &token, request.clone()),
    );
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"], request);
        let token = &frame["token"];
        assert!(
            token["token_id"].as_str().is_some(),
            "the frame carries a token scope"
        );
        assert_eq!(
            token["expires_at_ms"],
            json!(created_at + one_hour_ms),
            "the scope carries the token's own expiry"
        );
        answer(
            &mut device,
            &frame,
            json!({ "jsonrpc": "2.0", "id": 41, "result": { "tools": [] } }),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);

    assert_eq!(
        status,
        StatusCode::OK,
        "one millisecond before expiry is valid: {body}"
    );
    assert_eq!(body["result"]["tools"], json!([]));
}

/// Rotation starts a fresh version of the old policy: a thirty-day token rotates to now plus thirty
/// days, not the old absolute date, and a permanent one stays permanent.
#[tokio::test]
async fn rotation_carries_the_tokens_lifetime() {
    let fixture = Fixture::new("token-rotate-expiry");
    let (device_id, _token) = fixture.register(&signing_key(0xbf)).await;
    let session = fixture.authenticate().await;
    let created_at = fixture.now_ms();
    let thirty_days_s = 30 * 24 * 3_600;
    let thirty_days_ms = thirty_days_s * 1_000;

    let (status, created) = fixture
        .create_token_with_expiry(
            &session,
            &device_id,
            "laptop-dsh",
            &["files.read"],
            false,
            Some(thirty_days_s),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let id = created["id"].as_str().expect("an id").to_owned();
    assert_eq!(created["expires_at_ms"], json!(created_at + thirty_days_ms));

    fixture.advance_ms(5_000);
    let rotated_at = fixture.now_ms();
    let (status, rotated) = fixture.rotate_token(&session, &id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated}");
    assert_eq!(rotated["created_at_ms"], json!(rotated_at));
    assert_eq!(
        rotated["expires_at_ms"],
        json!(rotated_at + thirty_days_ms),
        "the policy is thirty days from the rotation, not the old date"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(
        list[0]["expires_at_ms"],
        json!(rotated_at + thirty_days_ms),
        "the list shows the new date: {list}"
    );

    let (status, permanent) = fixture
        .create_token(&session, &device_id, "permanent", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{permanent}");
    let permanent_id = permanent["id"].as_str().expect("an id").to_owned();
    let (status, rotated_permanent) = fixture.rotate_token(&session, &permanent_id).await;
    assert_eq!(status, StatusCode::CREATED, "{rotated_permanent}");
    assert!(
        rotated_permanent.get("expires_at_ms").is_none(),
        "a permanent token stays permanent: {rotated_permanent}"
    );
}

/// A lifetime outside one hour to one year is the console's typed 400, and mints nothing.
#[tokio::test]
async fn a_token_expiry_outside_the_window_is_a_typed_400() {
    let fixture = Fixture::new("token-expiry-bounds");
    let (device_id, _token) = fixture.register(&signing_key(0xc0)).await;
    let session = fixture.authenticate().await;

    for (expires_in_s, code) in [(3_599, "expiry_too_short"), (31_536_001, "expiry_too_long")] {
        let (status, body) = fixture
            .create_token_with_expiry(
                &session,
                &device_id,
                "bounds",
                &["files.read"],
                false,
                Some(expires_in_s),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{code}: {body}");
        assert_eq!(body["error"], json!(code));
    }

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list, json!([]), "a refused expiry mints nothing: {list}");
}

// ---- the live catalogue and plugin-tool token scopes (capability hub B1/B2) --------------------

/// `GET /fleet/:id/tools` is a real `tools/list` over the device channel, under the operator's own
/// scope. The console adds only the source/capability classification; the device's list is the
/// list.
#[tokio::test]
async fn the_live_catalogue_reads_the_devices_own_tools_list() {
    let fixture = Fixture::new("live-catalogue");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xb6)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/fleet/{device_id}/tools");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/list"), "{frame}");
    assert_eq!(
        frame["token"]["token_id"],
        json!("operator"),
        "the live read uses the operator's existing scope, not a second credential"
    );
    assert_eq!(frame["token"]["device_id"], json!(device_id));
    assert_eq!(frame["token"]["scopes"], json!(["*"]));
    answer(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [
                {
                    "name": "terminal.create",
                    "description": "Start a session.",
                    "inputSchema": { "type": "object", "properties": {} },
                },
                {
                    "name": "hello.greet",
                    "description": "Greet someone.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "who": { "type": "string" } },
                        "required": ["who"],
                    },
                    "annotations": { "destructiveHint": false },
                },
            ]},
        }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({ "tools": [
            {
                "name": "terminal.create",
                "description": "Start a session.",
                "inputSchema": { "type": "object", "properties": {} },
                "source": "builtin",
                "capability": "terminal",
                "destructive": true,
            },
            {
                "name": "hello.greet",
                "description": "Greet someone.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "who": { "type": "string" } },
                    "required": ["who"],
                },
                "source": "plugin:hello",
                "capability": "hello",
                "destructive": false,
            },
        ]}),
        "the page's contract is name/description/inputSchema/source/capability/destructive"
    );
}

/// An empty advertisement is a 200 with `[]`: the page uses the empty list to detect an older
/// build, so it must not be an error.
#[tokio::test]
async fn the_live_catalogue_serves_an_empty_device_list_as_200() {
    let fixture = Fixture::new("live-catalogue-empty");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xb7)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/fleet/{device_id}/tools");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, json!({ "tools": [] }));
}

/// A device with no channel is 503 with a sentence, never a cached or static list.
#[tokio::test]
async fn the_live_catalogue_is_503_when_the_device_is_offline() {
    let fixture = Fixture::new("live-catalogue-offline");
    let (device_id, _token) = fixture.register(&signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    // The device was registered 5 h 21 m ago and never opened a channel: the age is the silence
    // since the console's last evidence, not a reconnect it cannot observe.
    fixture.advance_ms((5 * 60 + 21) * 60_000);

    let (status, body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device not connected"));
    assert_eq!(
        body["message"],
        json!("this machine is not connected since 5h 21m ago; connect it, then try again")
    );
    assert!(
        body.get("retry_after_ms").is_none(),
        "a five-hour silence is not a retry-in-a-second: {body}"
    );
    assert!(
        body["message"]
            .as_str()
            .expect("a sentence")
            .contains("connect"),
        "the sentence names the action"
    );
}

/// **ONE SILENCE, ONE SENTENCE.** The tool read and both MCP doors derive the same state from the
/// same last frame: five hours after the machine was heard, none of them promises a reconnect.
#[tokio::test]
async fn the_mcp_door_and_the_tool_read_state_the_same_silence() {
    let fixture = Fixture::new("silence-one-sentence");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, device) = present_device(&fixture, &server, &signing_key(0xbf)).await;
    let session = fixture.authenticate().await;
    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    fixture.advance_ms((5 * 60 + 21) * 60_000);

    let grant = fixture.create_grant(&session, &device_id, 600).await;
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device not connected"));
    assert_eq!(
        body["message"],
        json!("this machine is not connected since 5h 21m ago; connect it, then try again")
    );
    assert!(
        body.get("retry_after_ms").is_none(),
        "a five-hour silence is not a retry-in-a-second: {body}"
    );
    assert!(
        !headers.contains_key(header::RETRY_AFTER),
        "the HTTP half must not promise a retry either"
    );

    let (read_status, read_body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;
    assert_eq!(read_status, status);
    let mut expected_read_body = body.clone();
    assert_eq!(
        expected_read_body
            .as_object_mut()
            .expect("the MCP transport error is an object")
            .remove("delivery"),
        Some(json!("not_sent")),
        "the MCP request separately proves it was not sent"
    );
    assert_eq!(
        read_body, expected_read_body,
        "the operator's read and the MCP door say the same thing about the same silence"
    );

    let (_token_id, fleet) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["state.get"],
    )
    .await;
    let (status, headers, aggregate_body) = send_with_headers(
        fixture.app(),
        aggregate_request(
            &fleet,
            json!({
                "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": "state.get", "arguments": {"device": device_id}}
            }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{aggregate_body}");
    assert_eq!(
        aggregate_body, body,
        "/mcp/all's state.get repeats the tool read's sentence for the same machine"
    );
    assert!(!headers.contains_key(header::RETRY_AFTER));
}

/// **"RECONNECTING" IS ONLY FOR A RECENT ATTEMPT.** A channel that closed a moment ago is between
/// connections; the same facts, read by both doors, still say reconnecting and still invite a retry.
#[tokio::test]
async fn a_device_heard_moments_ago_is_reconnecting_on_both_doors() {
    let fixture = Fixture::new("reconnect-recent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, device) = present_device(&fixture, &server, &signing_key(0xc0)).await;
    let session = fixture.authenticate().await;
    drop(device);
    wait_until_offline(fixture.app(), &session, &device_id).await;
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_standard(
            &device_id,
            &grant,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device reconnecting"));
    assert_eq!(
        body["message"],
        json!("this machine is reconnecting; try again in a moment")
    );
    assert_eq!(body["retry_after_ms"], json!(1_000));
    assert_eq!(
        headers
            .get(header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok()),
        Some("1")
    );

    let (read_status, read_body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;
    assert_eq!(read_status, status);
    let mut expected_read_body = body.clone();
    assert_eq!(
        expected_read_body
            .as_object_mut()
            .expect("the MCP transport error is an object")
            .remove("delivery"),
        Some(json!("not_sent")),
        "the MCP request separately proves it was not sent"
    );
    assert_eq!(read_body, expected_read_body);
}

/// A device that takes the frame and does not answer inside the console's bound is 504.
#[tokio::test]
async fn the_live_catalogue_is_504_when_the_device_does_not_answer() {
    let fixture = Fixture::with_timeout("live-catalogue-timeout", Duration::from_millis(50));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0xb9)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        get(&format!("/fleet/{device_id}/tools"), Some(&session)),
    )
    .await;

    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
    assert_eq!(body["error"], json!("device timeout"));
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("did not answer")),
        "the refusal says what happened: {body}"
    );
}

/// An answer that is not a tool list is a 500 upstream fault, not an empty catalogue.
#[tokio::test]
async fn the_live_catalogue_is_500_when_the_device_answers_malformed() {
    let fixture = Fixture::new("live-catalogue-malformed");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xba)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/fleet/{device_id}/tools");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": "not a list" } }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    assert_eq!(body["error"], json!("malformed_tools"));
}

/// A token may name a plugin tool only when the target device's live `tools/list` advertises it.
/// The stored record is the existing shape; the plugin name is just another tool string.
#[tokio::test]
async fn a_token_can_scope_a_plugin_tool_the_device_advertises() {
    let fixture = Fixture::new("plugin-token-online");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _device_token, mut device) =
        present_device(&fixture, &server, &signing_key(0xd0)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let session_for_create = session.clone();
    let device_for_create = device_id.clone();
    let create = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/tokens",
                &session_for_create,
                json!({
                    "name": "hello",
                    "device_id": device_for_create,
                    "tools": ["files.read", "hello.greet"],
                    "allow_destructive": false,
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/list"), "{frame}");
    assert_eq!(frame["token"]["token_id"], json!("operator"));
    answer(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [{
                "name": "hello.greet",
                "description": "Greet someone.",
                "inputSchema": { "type": "object", "properties": {} },
            }]},
        }),
    )
    .await;

    let (status, created) = create.await.expect("the create finishes");
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["tools"], json!(["files.read", "hello.greet"]));
    assert!(created["token"]
        .as_str()
        .expect("the plaintext is returned once")
        .starts_with("srm_"));

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list[0]["tools"], json!(["files.read", "hello.greet"]));

    // The plugin name is a string in the existing `tools` list; the fields a plugin token adds are
    // the door every token now carries and the owner every token is bound to.
    let text = fs::read_to_string(fixture.config.data.join("tokens.json"))
        .expect("the token file is written");
    let stored: Value = serde_json::from_str(&text).expect("the token file is JSON");
    let mut keys: Vec<&str> = stored[0]
        .as_object()
        .expect("a stored record")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "allow_destructive",
            "created_at_ms",
            "device_id",
            "grant_epoch",
            "hash",
            "id",
            "kind",
            "name",
            "owner_hex",
            "role",
            "tools"
        ],
        "a plugin tool adds no field to the record (the epoch and the role are credential claims): \
         {stored}"
    );
}

/// Offline with a plugin tool is a 400 that names the action, not a token minted against a list
/// the console never read.
#[tokio::test]
async fn a_plugin_tool_is_refused_while_the_device_is_offline() {
    let fixture = Fixture::new("plugin-token-offline");
    let (device_id, _token) = fixture.register(&signing_key(0xd1)).await;
    let session = fixture.authenticate().await;

    let (status, body) = fixture
        .create_token(&session, &device_id, "hello", &["hello.greet"], false)
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));
    let message = body["message"]
        .as_str()
        .expect("the refusal has a sentence");
    assert!(message.contains("hello.greet"), "{message}");
    assert!(
        message.contains("connect the machine, then mint the token"),
        "the sentence names the action: {message}"
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list, json!([]), "a refused mint writes nothing: {list}");
}

/// Online but not advertising the name is still a 400: the live list is the authority, so a typo
/// cannot become a token scope.
#[tokio::test]
async fn a_plugin_tool_the_device_does_not_advertise_is_refused() {
    let fixture = Fixture::new("plugin-token-unknown");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xd2)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let session_for_create = session.clone();
    let device_for_create = device_id.clone();
    let create = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/tokens",
                &session_for_create,
                json!({
                    "name": "typo",
                    "device_id": device_for_create,
                    "tools": ["hello.nope"],
                    "allow_destructive": false,
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/list"), "{frame}");
    answer(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [{
                "name": "hello.greet",
                "inputSchema": { "type": "object", "properties": {} },
            }]},
        }),
    )
    .await;

    let (status, body) = create.await.expect("the create finishes");
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));
    assert_eq!(
        body["message"],
        json!("the device does not advertise hello.nope; connect it and try again")
    );

    let (_, list) = send(fixture.app(), get("/tokens", Some(&session))).await;
    assert_eq!(list, json!([]), "a refused mint writes nothing: {list}");
}

/// An aggregate token's scope is one list for every device, so v1 keeps it registry-only and says
/// plugin tools are per-device rather than minting a scope most of the fleet cannot honour.
#[tokio::test]
async fn an_aggregate_token_cannot_scope_a_plugin_tool() {
    let fixture = Fixture::new("plugin-token-aggregate");
    let (device_id, _token) = fixture.register(&signing_key(0xd3)).await;
    let session = fixture.authenticate().await;

    let (status, body) = fixture
        .create_aggregate_token(&session, "all", &[device_id], &["hello.greet"])
        .await;

    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("unknown_tool"));
    let message = body["message"]
        .as_str()
        .expect("the refusal has a sentence");
    assert!(
        message.contains("per-device"),
        "the sentence names the v1 rule: {message}"
    );
}

/// The manual canary for the design's real-client claim.
///
/// It is `#[ignore]`d because it waits for a process outside this test (an official MCP client) and
/// prints the endpoint and a short-lived grant for that process to use. Run it with
/// `--ignored --nocapture`, copy the two `CANARY ...` lines, point the client at them, then stop the
/// test. CI's `cargo test` skips it.
#[tokio::test]
#[ignore = "manual canary: waits for an external MCP client"]
async fn the_official_mcp_client_can_connect() {
    let fixture = Fixture::new("official-client-canary");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xf0)).await;
    let session = fixture.authenticate().await;
    let grant = fixture
        .create_grant_with_tools(&session, &device_id, &["files.read"], 300)
        .await;
    let grant_hex = hex_encode(&serde_json::to_vec(&grant).expect("the grant serializes"));

    println!(
        "CANARY URL http://127.0.0.1:{}/mcp/{device_id}",
        server.addr.port()
    );
    println!("CANARY GRANT {grant_hex}");

    let deadline = tokio::time::sleep(Duration::from_secs(120));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            message = device.next() => {
                let Some(Ok(WsMessage::Text(text))) = message else { break };
                let frame: Value = serde_json::from_str(&text).expect("a device frame");
                let id = frame["mcp"]["id"].clone();
                let result = match frame["mcp"]["method"].as_str() {
                    Some("tools/list") => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "tools": [{
                            "name": "files.read",
                            "description": "Read a file.",
                            "inputSchema": {
                                "type": "object",
                                "properties": { "path": { "type": "string" } },
                                "required": ["path"],
                            },
                        }]},
                    }),
                    Some("tools/call") => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": { "content": [{ "type": "text", "text": "canary-ok" }] },
                    }),
                    _ => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": { "code": -32601, "message": "method not found" },
                    }),
                };
                let reply = json!({ "id": frame["id"].clone(), "result": result });
                device
                    .send(WsMessage::Text(reply.to_string()))
                    .await
                    .expect("the canary device answers");
            }
        }
    }
}

/// The manual UI canary: serves the real page with one registered device and prints the URL and the
/// operator token for a browser to sign in with. It is `#[ignore]`d because it waits for a process
/// outside this test; CI skips it.
#[tokio::test]
#[ignore = "manual UI canary: waits for a browser"]
async fn the_console_page_canary() {
    let fixture = Fixture::new("console-page-canary");
    // A real clock, so the card's expiry sentence is the one an operator would see rather than the
    // fixture's 1970 epoch.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_millis() as u64;
    fixture.clock.store(now, Ordering::Relaxed);
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token) = fixture.register(&signing_key(0xf1)).await;

    println!("UI CANARY URL http://127.0.0.1:{}/", server.addr.port());
    println!("UI CANARY DEVICE {device_id}");
    println!("UI CANARY TOKEN {}", hex(&OPERATOR_TOKEN));

    tokio::time::sleep(Duration::from_secs(300)).await;
}

fn get_with_cookie(uri: &str, cookie: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("the request builds")
}

/// A real Access assertion for the fixture team, expiring `seconds` from now. Signed with the same
/// throwaway key the pinned JWKS publishes, so `Access::verify` is what accepts it.
fn access_token(seconds: u64) -> String {
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
    header.kid = Some("test-key".to_owned());
    let key = jsonwebtoken::EncodingKey::from_rsa_pem(ACCESS_KEY_PEM.as_bytes())
        .expect("the fixture key loads");
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_secs()
        + seconds;
    let claims = json!({
        "aud": ACCESS_AUDIENCE,
        "iss": ACCESS_ISSUER,
        "exp": exp,
        "email": "operator@example.test",
    });
    jsonwebtoken::encode(&header, &claims, &key).expect("the token is signed")
}

/// The JSON sign-in is the page's door too: it sets the same page cookie, and a request carrying only
/// that cookie is an operator session. This is what keeps a bearer out of the page's JavaScript and a
/// reload from asking for the 64-character operator token again.
#[tokio::test]
async fn the_api_sign_in_sets_the_session_cookie_and_a_cookie_alone_is_a_session() {
    let fixture = Fixture::new("api-signin-cookie");
    let (status, headers, _) = send_text(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("the sign-in sets the page cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");
    assert!(
        cookie.contains("Path=/"),
        "the page and its JSON API share one cookie: {cookie}"
    );
    let pair = cookie
        .split(';')
        .next()
        .expect("the name=value pair")
        .to_owned();

    // No Authorization header in anything below: the cookie is the credential.
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", &pair)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(true), "{body}");

    let (status, _, _) = send_text(fixture.app(), get_with_cookie("/fleet", &pair)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "an operator route accepts the cookie alone"
    );

    let logout = Request::builder()
        .method("POST")
        .uri("/logout")
        .header(header::COOKIE, pair.as_str())
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .body(Body::empty())
        .expect("the request builds");
    let (status, headers, _) = send_text(fixture.app(), logout).await;
    assert_eq!(status, StatusCode::OK);
    let cleared = headers
        .get(header::SET_COOKIE)
        .expect("the sign-out clears the cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    let (status, _, _) = send_text(fixture.app(), get_with_cookie("/fleet", &pair)).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the ended session is not a session"
    );
}

/// The session cookie a JSON sign-in sets; the cookie is the credential every operator route takes.
async fn sign_in_cookie(fixture: &Fixture) -> String {
    let (status, headers, _) = send_text(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    headers
        .get(header::SET_COOKIE)
        .expect("a session cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .split(';')
        .next()
        .expect("the name=value pair")
        .to_owned()
}

#[tokio::test]
async fn the_session_cookie_is_secure_by_default_except_plain_loopback() {
    let fixture = Fixture::new("session-cookie-secure");
    let mut request = post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) }));
    request.headers_mut().insert(
        axum::http::HeaderName::from_static("x-forwarded-proto"),
        axum::http::HeaderValue::from_static("https"),
    );
    let (status, headers, _) = send_text(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("a cookie")
        .to_str()
        .expect("ASCII");
    assert!(cookie.contains("Secure"), "{cookie}");

    // CSRF-1 G-SEC2/G-SEC8: automatic mode is Secure by default now, even with
    // no forwarded-proto signal and no Host to recognise as loopback. A
    // plaintext deployment that loses the cookie sets
    // SUMMRISE_CONSOLE_SECURE_COOKIE=0 (the startup-warned escape hatch).
    let (status, headers, _) = send_text(
        fixture.app(),
        post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("a cookie")
        .to_str()
        .expect("ASCII");
    assert!(
        cookie.contains("Secure"),
        "automatic mode fails closed without an https signal: {cookie}"
    );

    // The one automatic exception: plain-HTTP loopback development (G-SEC3).
    let mut request = post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) }));
    request
        .headers_mut()
        .insert(header::HOST, "localhost:7738".parse().unwrap());
    let (status, headers, _) = send_text(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("a cookie")
        .to_str()
        .expect("ASCII");
    assert!(
        !cookie.contains("Secure"),
        "plain loopback development keeps working without Secure: {cookie}"
    );
}

#[tokio::test]
async fn the_console_refuses_framing_on_the_page_and_the_sign_in() {
    let fixture = Fixture::new("rust-page-frame");
    for uri in ["/", "/next"] {
        let (status, headers, _) = send_text(fixture.app(), get(uri, None)).await;
        assert!(
            status == StatusCode::OK || status == StatusCode::SEE_OTHER,
            "{uri}: {status}"
        );
        assert_eq!(
            headers
                .get("x-frame-options")
                .expect("the header")
                .to_str()
                .expect("ASCII"),
            "DENY",
            "{uri}"
        );
    }
}

/// The operator's own scope is `["*"]`, and the proxy must read that as a wildcard: an exact
/// comparison here silently refused every grantless `tools/call` while the page had already stopped
/// signing grants.
#[tokio::test]
async fn an_operator_mcp_call_without_a_grant_reaches_the_device() {
    let fixture = Fixture::new("mcp-operator-scope");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xe4)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let request = post_json_bearer(
        "/mcp",
        &session,
        json!({
            "device_id": device_id,
            "request": {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "files.read", "arguments": { "path": "notes.txt" } }
            }
        }),
    );
    let call = tokio::spawn(async move { send_with_headers(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("files.read"),
        "the frame carries the call, not a refusal: {frame}"
    );
    answer(
        &mut device,
        &frame,
        json!({
            "content": [{ "type": "text", "text": "hello" }],
            "isError": false,
        }),
    )
    .await;

    let (status, _, body) = call.await.expect("the call finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["content"][0]["text"], json!("hello"));
}

/// A token that already consents is never asked again: a device answering -32002 to it is refusing
/// for its own reasons, and the console must not stall the caller for the whole deadline.
#[tokio::test]
async fn a_consenting_token_is_not_asked_for_approval() {
    let fixture = Fixture::new("approval-consenting");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xca)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "trusted", &["terminal.create"], true)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();
    let call = json!({
        "jsonrpc": "2.0",
        "id": 65,
        "method": "tools/call",
        "params": { "name": "terminal.create", "arguments": { "kind": "pty" } },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, call.clone());
    let client = tokio::spawn(async move { send(app, request).await });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"], call, "{frame}");
    answer_error(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 65, "error": { "code": -32002, "message": "the device refuses this one" } }),
    )
    .await;

    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32002), "{body}");
}

/// A token that did not consent to destruction is refused immediately, with a sentence that says
/// how to authorize it. There is no ninety-second hold for the operator to answer.
#[tokio::test]
async fn a_destructive_call_without_token_consent_is_refused_immediately() {
    let fixture = Fixture::new("approval-no-consent");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xcb)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(
            &session,
            &device_id,
            "cautious",
            &["terminal.create"],
            false,
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the token").to_owned();
    let call = json!({
        "jsonrpc": "2.0",
        "id": 66,
        "method": "tools/call",
        "params": { "name": "terminal.create", "arguments": { "kind": "pty" } },
    });
    let app = fixture.app();
    let request = post_token(&device_id, &plaintext, call.clone());
    let client = tokio::spawn(async move { send(app, request).await });

    let frame = next_json(&mut device).await;
    answer_error(
        &mut device,
        &frame,
        json!({ "jsonrpc": "2.0", "id": 66, "error": { "code": -32002, "message": "'terminal.create' is destructive and needs approval" } }),
    )
    .await;

    let (status, body) = client.await.expect("the client finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["error"]["code"], json!(-32002), "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("does not allow destructive calls")),
        "{body}"
    );
}

/// A refused Access token leaves a line. "Was the edge's header there, and did the console accept
/// it?" must be answerable from the audit, not only from the sign-in page.
#[tokio::test]
async fn a_refused_access_token_is_audited() {
    let fixture = Fixture::with_access("access-refusal-audited");
    let mut request = get("/next", None);
    request.headers_mut().insert(
        "cf-access-jwt-assertion",
        "not-a-jwt".parse().expect("a header value"),
    );
    let (status, _, _) = send_text(fixture.app(), request).await;
    assert_eq!(status, StatusCode::SEE_OTHER);

    let lines = audit_lines(&fixture);
    let refused = lines
        .iter()
        .find(|line| line["kind"] == "auth" && line["status"] == 401)
        .unwrap_or_else(|| panic!("a refusal line: {lines:#?}"));
    assert_eq!(refused["detail"], "access refused");
}

#[tokio::test]
async fn the_conventional_favicon_path_answers_with_the_icon() {
    // A browser asks for /favicon.ico on every page it opens; a 404 there is a console error on
    // every page that does not declare an icon.
    let fixture = Fixture::new("favicon");
    let response = fixture
        .app()
        .oneshot(get("/favicon.ico", None))
        .await
        .expect("the icon is served");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("image/png")
    );
}

#[tokio::test]
async fn a_session_survives_a_console_restart() {
    // Every deploy used to sign the operator out, because sessions were memory only. A session is
    // written to `<data>/sessions.json` now, and the token itself never is.
    let fixture = Fixture::new("session-restart");
    let cookie = sign_in_cookie(&fixture).await;

    let restarted = fixture.restart();
    let (status, _, body) =
        send_text(restarted.router(), get_with_cookie("/session", &cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(
        probe["authenticated"],
        json!(true),
        "the restarted console accepts the cookie: {body}"
    );

    // The session file holds hashes, not tokens.
    let file =
        std::fs::read_to_string(fixture.config.data.join("sessions.json")).expect("the file");
    assert!(
        !file.contains(&cookie["summrise_session=".len()..]),
        "{file}"
    );
    assert!(file.contains("token_hash"), "{file}");
}

#[tokio::test]
async fn a_session_expires_after_its_lifetime() {
    let fixture = Fixture::new("session-expiry");
    let cookie = sign_in_cookie(&fixture).await;

    // One minute short of the month: the session still works.
    fixture.advance_ms(30 * 24 * 60 * 60 * 1000 - 60_000);
    let (_, _, body) = send_text(fixture.app(), get_with_cookie("/session", &cookie)).await;
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(true), "{body}");

    // A minute past it: the session is no longer an identity.
    fixture.advance_ms(120_000);
    let (_, _, body) = send_text(fixture.app(), get_with_cookie("/session", &cookie)).await;
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    assert_eq!(probe["authenticated"], json!(false), "{body}");
}

/// A tailnet deployment trusts one address to say who the operator is. The same header from any
/// other peer is only a string, and the token is still the way in: the flag removes a password,
/// not the identity check.
#[tokio::test]
async fn a_trusted_proxy_names_the_operator_and_only_from_its_own_address() {
    const PROXY: Ipv4Addr = Ipv4Addr::new(100, 85, 163, 159);
    const ELSEWHERE: Ipv4Addr = Ipv4Addr::new(100, 79, 123, 140);
    let fixture = Fixture::with_trusted_proxy("proxy-identity", PROXY);

    // Through the proxy: no token, and the page is already signed in as the name it sent.
    let (status, body) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/session", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], json!(true));
    assert_eq!(body["via"], json!("proxy"));
    assert_eq!(body["email"], json!("operator@example.com"));

    // A real route opens on the same word, not only the probe the page asks first.
    let (status, devices) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/fleet", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        devices.as_array().map(Vec::is_empty),
        Some(true),
        "the proxy's identity passed the extractor, not just the probe"
    );

    // The same header from another peer proves nothing, even on a console that trusts a proxy.
    let (status, body) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/session", None), "operator@example.com"),
            ELSEWHERE,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["authenticated"],
        json!(false),
        "the address is what makes the claim, not the header"
    );

    let (status, _) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/fleet", None), "operator@example.com"),
            ELSEWHERE,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Without the flag the header is an ordinary string: a console that was never told to trust one
/// cannot be talked into trusting one.
#[tokio::test]
async fn a_console_without_a_trusted_proxy_does_not_believe_the_header() {
    const PROXY: Ipv4Addr = Ipv4Addr::new(100, 85, 163, 159);
    let fixture = Fixture::new("proxy-unconfigured");

    let (status, body) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/session", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], json!(false));

    let (status, _) = send(
        fixture.app(),
        from_peer(
            forwarded_user(get("/fleet", None), "operator@example.com"),
            PROXY,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// An empty name is not a person: a proxy that authenticated nobody says so by sending nothing.
#[tokio::test]
async fn an_empty_forwarded_user_is_not_an_identity() {
    const PROXY: Ipv4Addr = Ipv4Addr::new(100, 85, 163, 159);
    let fixture = Fixture::with_trusted_proxy("proxy-empty", PROXY);

    let (status, body) = send(
        fixture.app(),
        from_peer(forwarded_user(get("/session", None), "   "), PROXY),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["authenticated"], json!(false));
}

// ---- the join across the two records ----------------------------------------------------------

/// `GET /audit/join` asks the device's own `journal.get` over the channel: one proxied call is a
/// console line and a machine journal pair, and only the machine can say which of those pairs it
/// still holds. The route relays the device's arrays unchanged; the only fact it adds is the moment
/// it read them.
#[tokio::test]
async fn the_join_route_names_the_traces_the_machine_still_holds() {
    let fixture = Fixture::new("join-held");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0x8c)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/audit/join?device={device_id}&traces=a,b");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/call"), "{frame}");
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("journal.get"),
        "{frame}"
    );
    assert_eq!(
        frame["mcp"]["params"]["arguments"]["traces"],
        json!(["a", "b"]),
        "the traces leave in the order the caller asked them: {frame}"
    );
    assert_eq!(
        frame_txn(&frame),
        None,
        "a new device answers an untagged journal read: {frame}"
    );
    assert!(
        frame["trace"]
            .as_str()
            .is_some_and(|trace| !trace.is_empty()),
        "the frame carries a minted trace, so the relay drops the pair it provokes: {frame}"
    );

    answer(
        &mut device,
        &frame,
        tools_call_answer(
            json!(5),
            &json!({
                "journal": true,
                "oldest_seq": 4,
                "last_seq": 9,
                "scanned": 9,
                "bounded": false,
                "traces": ["a"],
                "missing": ["b"],
            })
            .to_string(),
            false,
        ),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_id), "the canonical id: {body}");
    assert_eq!(body["asked"], json!(2));
    assert_eq!(body["joined"], json!(["a"]));
    assert_eq!(body["missing"], json!(["b"]));
    assert_eq!(body["journal"], json!(true));
    assert_eq!(body["bounded"], json!(false));
    assert_eq!(body["oldest_seq"], json!(4));
    assert_eq!(body["last_seq"], json!(9));
    assert_eq!(body["unknown"], json!(false));
    assert!(
        body["read_at_ms"].as_u64().is_some(),
        "the answer names when it was read: {body}"
    );
    assert!(
        body.get("reason").is_none(),
        "an answered join carries no reason: {body}"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), next_json_raw(&mut device))
            .await
            .is_err(),
        "one journal read is one frame: the console opens and commits no transaction"
    );
}

/// A device too old to offer `journal.get` is unknown, never missing: the page must not mark a row
/// as gone when the machine was never asked a question it could answer.
#[tokio::test]
async fn a_machine_that_does_not_offer_the_join_is_unknown_rather_than_missing() {
    let fixture = Fixture::new("join-unknown-tool");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0x8d)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/audit/join?device={device_id}&traces=a,b");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    answer_error(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32602, "message": "unknown tool: journal.get" },
        }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(
        status,
        StatusCode::OK,
        "an older device is a fact about the join, not a refusal: {body}"
    );
    assert_eq!(body["unknown"], json!(true), "{body}");
    assert_eq!(body["reason"], json!("unknown_tool"), "{body}");
    assert_eq!(body["asked"], json!(2), "what was asked is still stated");
    assert_eq!(body["joined"], json!([]));
    assert_eq!(body["missing"], json!([]));
    assert_eq!(body["journal"], json!(false));
    assert_eq!(body["bounded"], json!(false));
    assert_eq!(body["oldest_seq"], json!(0));
    assert_eq!(body["last_seq"], json!(0));
}

/// A device that carries a tool-level failure inside a 200 result is refusing the read, not sending a
/// body this console could not parse: MCP puts the sentence in `isError`, and the page still reads
/// `unknown` without accusing any row.
#[tokio::test]
async fn a_join_the_device_refuses_in_a_result_is_unknown_too() {
    let fixture = Fixture::new("join-refused");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xed)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/audit/join?device={device_id}&traces=a");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        tools_call_answer(
            json!(8),
            "this machine's journal is switched off in its configuration",
            true,
        ),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unknown"], json!(true), "{body}");
    assert_eq!(body["reason"], json!("refused"), "{body}");
    assert_eq!(body["joined"], json!([]));
    assert_eq!(body["missing"], json!([]));
}

/// An answer that is not the join object is unknown too: a console that read half an answer must
/// not mark every row as rotated away on the strength of it.
#[tokio::test]
async fn a_join_answer_this_console_cannot_read_is_unknown_rather_than_missing() {
    let fixture = Fixture::new("join-malformed");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xea)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/audit/join?device={device_id}&traces=a");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(7), "not the join object", false),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unknown"], json!(true), "{body}");
    assert_eq!(body["reason"], json!("malformed"), "{body}");
    assert_eq!(body["joined"], json!([]));
    assert_eq!(body["missing"], json!([]));
}

/// A device that takes the frame and does not answer inside the console's bound is the same 504 the
/// tool catalogue answers, with the same sentence: one silence reads one way everywhere.
#[tokio::test]
async fn a_join_that_waits_out_the_console_bound_is_a_504() {
    let fixture = Fixture::with_timeout("join-timeout", Duration::from_millis(50));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0xeb)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit/join?device={device_id}&traces=a"),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
    assert_eq!(body["error"], json!("device timeout"));
    assert_eq!(
        body["message"],
        json!("the device did not answer; it may still be working, so try again")
    );
}

/// **THE JOIN IS NOT AN OPERATOR ACT.** It asks the machine what its journal holds so the page can
/// mark the deviation; a read that audited itself would grow the very window it describes, and one
/// Activity row per window would be noise about the console reading itself.
#[tokio::test]
async fn a_join_read_writes_no_audit_line() {
    let fixture = Fixture::new("join-no-audit");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0x8e)).await;
    let session = fixture.authenticate().await;

    let (status, before) = send(fixture.app(), get("/audit", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let before_count = before.as_array().expect("the audit window").len();

    let app = fixture.app();
    let uri = format!("/audit/join?device={device_id}&traces=join-a,join-b");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });
    let frame = next_json(&mut device).await;
    let trace = frame["trace"]
        .as_str()
        .expect("the frame carries a trace")
        .to_owned();
    answer(
        &mut device,
        &frame,
        tools_call_answer(
            json!(6),
            &json!({
                "journal": true,
                "oldest_seq": 1,
                "last_seq": 6,
                "scanned": 6,
                "bounded": false,
                "traces": ["join-a"],
                "missing": ["join-b"],
            })
            .to_string(),
            false,
        ),
    )
    .await;
    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, after) = send(fixture.app(), get("/audit", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        after.as_array().expect("the audit window").len(),
        before_count,
        "the join adds no line: {after}"
    );
    let text = audit_text(&fixture);
    assert!(
        !text.contains("journal.get"),
        "no line names the tool the join called: {text}"
    );
    assert!(
        !text.contains(&trace),
        "no line carries the trace the join minted: {text}"
    );
}

#[tokio::test]
async fn a_join_of_an_empty_trace_set_is_refused() {
    let fixture = Fixture::new("join-empty");
    let (device_id, _token) = fixture.register(&signing_key(0x8f)).await;
    let session = fixture.authenticate().await;

    // Absent, empty, only commas, and a list with a hole in it: each names no complete trace, and
    // the route's sentence says so rather than forwarding a set the device would read as empty.
    for traces in ["", ",", "a,,b"] {
        let (status, body) = send(
            fixture.app(),
            get(
                &format!("/audit/join?device={device_id}&traces={traces}"),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "traces={traces}: {body}");
        assert_eq!(body["error"], json!("invalid_traces"), "{body}");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains("trace")),
            "the sentence names the rule: {body}"
        );
    }

    let (status, body) = send(
        fixture.app(),
        get(&format!("/audit/join?device={device_id}"), Some(&session)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a join with no traces parameter asks about nothing: {body}"
    );
    assert_eq!(body["error"], json!("invalid_traces"), "{body}");
}

/// One trace is bounded like a trace the console mints: a longer string is not a call this console
/// recorded, so it is the caller's mistake to name rather than a device scan to run.
#[tokio::test]
async fn a_join_of_a_trace_longer_than_a_hundred_and_twenty_eight_characters_is_refused() {
    let fixture = Fixture::new("join-long-trace");
    let (device_id, _token) = fixture.register(&signing_key(0xec)).await;
    let session = fixture.authenticate().await;
    let long = "t".repeat(129);

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit/join?device={device_id}&traces={long}"),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("invalid_traces"));
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("128")),
        "the sentence names the bound: {body}"
    );
}

#[tokio::test]
async fn a_join_of_more_than_a_hundred_and_twenty_eight_traces_is_refused() {
    let fixture = Fixture::new("join-oversized");
    let (device_id, _token) = fixture.register(&signing_key(0x89)).await;
    let session = fixture.authenticate().await;
    let traces: Vec<String> = (0..129).map(|index| format!("trace-{index}")).collect();

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit/join?device={device_id}&traces={}", traces.join(",")),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("invalid_traces"));
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("128")),
        "the sentence names the bound: {body}"
    );
}

#[tokio::test]
async fn a_join_names_an_unknown_device() {
    let fixture = Fixture::new("join-unknown-device");
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit/join?device={}&traces=a", "ab".repeat(32)),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], json!("unknown_device"));
    let message = body["message"].as_str().expect("a reason");
    assert!(message.contains("no machine"), "{message}");
    assert!(message.contains("Machines page"), "{message}");
}

/// The join reads one machine, so a device with no open channel is the link refusal every other
/// per-device read answers with, in the same words.
#[tokio::test]
async fn an_offline_machine_cannot_be_joined() {
    let fixture = Fixture::new("join-offline");
    let (device_id, _token) = fixture.register(&signing_key(0x8a)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        get(
            &format!("/audit/join?device={device_id}&traces=a"),
            Some(&session),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device reconnecting"), "{body}");
    assert_eq!(
        body["message"],
        json!("this machine is reconnecting; try again in a moment")
    );
    assert_eq!(body["retry_after_ms"], json!(1_000));
}

#[tokio::test]
async fn the_join_route_requires_an_operator_session() {
    let fixture = Fixture::new("join-no-session");
    let (device_id, _token) = fixture.register(&signing_key(0x8b)).await;

    let (status, body) = send(
        fixture.app(),
        get(&format!("/audit/join?device={device_id}&traces=a"), None),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

// ---- the machine's own record, and the window the page draws of it ------------------------------

/// One `journal.read` answer as the device sends it: both ends of the retained journal, the window's
/// rows, and whether an older retained row exists.
fn journal_read_answer(oldest_seq: u64, last_seq: u64, rows: Value, more: bool) -> Value {
    json!({
        "journal": true,
        "oldest_seq": oldest_seq,
        "last_seq": last_seq,
        "rows": rows,
        "more": more,
    })
}

/// The names one row carries, sorted: the route relays named fields, never the device's own blob.
fn row_keys(row: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = row
        .as_object()
        .expect("a row")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

/// `GET /journal/read` asks the machine's own `journal.read` over the channel and relays its window
/// row by row: a summary field the console cannot read as the type it names is left out, and a row
/// with no identity is dropped rather than drawn as blanks.
#[tokio::test]
async fn the_journal_read_route_relays_the_machine_s_window_field_by_field() {
    let fixture = Fixture::new("journal-read-window");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf2)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/journal/read?device={device_id}");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    assert_eq!(frame["mcp"]["method"], json!("tools/call"), "{frame}");
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("journal.read"),
        "{frame}"
    );
    assert_eq!(
        untagged_arguments(&frame),
        json!({ "limit": 200 }),
        "an absent limit asks for the newest page, and a read from the newest row names no before: \
         {frame}"
    );
    assert_eq!(
        frame_txn(&frame),
        None,
        "a new device's window read needs no console transaction: {frame}"
    );
    assert!(
        frame["trace"]
            .as_str()
            .is_some_and(|trace| !trace.is_empty()),
        "the frame carries a minted trace, so the relay drops the pair it provokes: {frame}"
    );

    answer(
        &mut device,
        &frame,
        tools_call_answer(
            json!(5),
            &journal_read_answer(
                41,
                52,
                json!([
                    {
                        "seq": 52,
                        "ts": "2026-11-13T08:00:00.000Z",
                        "type": "call.finished",
                        "trace": "52-0",
                        "tool": "files.write",
                        "ok": true,
                        "door": "panel",
                        "payload_bytes": 210,
                        "payload": { "path": "payload-marker-6c1d" },
                    },
                    {
                        "seq": 51,
                        "ts": "2026-11-13T07:59:00.000Z",
                        "type": "call.denied",
                        "trace": "51-0",
                        "tool": "files.read",
                        "ok": "yes",
                        "reason": "the grant does not cover it",
                        "door": "mesh",
                        "payload_bytes": 90,
                    },
                    // A row on a device that logged no payload size: the summary keeps the facts it
                    // was given, and zero would be the claim that the payload was empty.
                    { "seq": 50, "ts": "2026-11-13T07:58:00.000Z", "type": "call.started" },
                    // Neither of these identifies a row the page could draw.
                    { "seq": 49, "type": "call.started", "payload_bytes": 12 },
                    "not a row",
                ]),
                true,
            )
            .to_string(),
            false,
        ),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_id), "the canonical id: {body}");
    assert_eq!(body["journal"], json!(true));
    assert_eq!(body["oldest_seq"], json!(41));
    assert_eq!(body["last_seq"], json!(52));
    assert_eq!(body["more"], json!(true));
    assert_eq!(body["unknown"], json!(false));
    assert!(body.get("reason").is_none(), "{body}");
    assert!(body["read_at_ms"].as_u64().is_some(), "{body}");

    let rows = body["rows"].as_array().expect("the window's rows");
    assert_eq!(
        rows.iter()
            .map(|row| row["seq"].clone())
            .collect::<Vec<Value>>(),
        vec![json!(52), json!(51), json!(50)],
        "the device's order is the page's order, and the row without a ts is not drawn: {body}"
    );
    assert_eq!(
        row_keys(&rows[0]),
        [
            "door",
            "ok",
            "payload_bytes",
            "seq",
            "tool",
            "trace",
            "ts",
            "type"
        ],
        "a summary field by field, never the device's payload blob: {body}"
    );
    assert_eq!(rows[0]["ok"], json!(true));
    assert_eq!(rows[0]["payload_bytes"], json!(210));
    assert_eq!(rows[0]["door"], json!("panel"));
    assert_eq!(rows[0]["type"], json!("call.finished"));

    assert_eq!(
        row_keys(&rows[1]),
        [
            "door",
            "payload_bytes",
            "reason",
            "seq",
            "tool",
            "trace",
            "ts",
            "type"
        ],
        "an `ok` that is a string is left out rather than relayed: {body}"
    );
    assert_eq!(rows[1]["reason"], json!("the grant does not cover it"));
    assert_eq!(rows[1]["door"], json!("mesh"));

    assert_eq!(
        row_keys(&rows[2]),
        ["seq", "ts", "type"],
        "a device that logged no payload size says nothing rather than zero: {body}"
    );
    assert!(
        !body.to_string().contains("payload-marker-6c1d"),
        "the read relays summaries, never payload bodies: {body}"
    );
}

/// `before` pages backwards from a row the page already drew: the frame names the sequence, and the
/// answer is only the older window the machine sends back.
#[tokio::test]
async fn a_journal_read_before_a_sequence_pages_older_than_it() {
    let fixture = Fixture::new("journal-read-before");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf3)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/journal/read?device={device_id}&before=48&limit=2");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        untagged_arguments(&frame),
        json!({ "limit": 2, "before_seq": 48 }),
        "the page's page-forward is the device's before_seq: {frame}"
    );
    assert_eq!(
        frame_txn(&frame),
        None,
        "the older window is read without a console transaction: {frame}"
    );
    answer(
        &mut device,
        &frame,
        tools_call_answer(
            json!(2),
            &journal_read_answer(
                41,
                52,
                json!([
                    { "seq": 47, "ts": "2026-11-13T07:57:00.000Z", "type": "call.started" },
                    { "seq": 46, "ts": "2026-11-13T07:56:00.000Z", "type": "call.started" },
                ]),
                false,
            )
            .to_string(),
            false,
        ),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["rows"]
            .as_array()
            .expect("the older window")
            .iter()
            .map(|row| row["seq"].clone())
            .collect::<Vec<Value>>(),
        vec![json!(47), json!(46)],
        "the answer is the window the device sent: {body}"
    );
    assert_eq!(body["more"], json!(false));
}

/// The page draws one bounded window, so the read defaults to the newest 200 rows, accepts both
/// edges of the bound, and refuses a limit outside it with the rule in the sentence.
#[tokio::test]
async fn a_journal_read_defaults_to_two_hundred_rows_and_refuses_a_limit_outside_the_bound() {
    let fixture = Fixture::new("journal-read-limit");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf4)).await;
    let session = fixture.authenticate().await;

    for limit in [None, Some(1_usize), Some(200_usize)] {
        let requested = limit.unwrap_or(200);
        let uri = match limit {
            None => format!("/journal/read?device={device_id}"),
            Some(limit) => format!("/journal/read?device={device_id}&limit={limit}"),
        };
        let app = fixture.app();
        let session_for_read = session.clone();
        let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

        let frame = next_json(&mut device).await;
        assert_eq!(
            untagged_arguments(&frame),
            json!({ "limit": requested }),
            "limit={limit:?}: {frame}"
        );
        assert_eq!(
            frame_txn(&frame),
            None,
            "limit={limit:?} needs no console transaction: {frame}"
        );
        answer(
            &mut device,
            &frame,
            tools_call_answer(
                json!(1),
                &journal_read_answer(4, 9, json!([]), false).to_string(),
                false,
            ),
        )
        .await;

        let (status, body) = read.await.expect("the read finishes");
        assert_eq!(status, StatusCode::OK, "limit={limit:?}: {body}");
        assert_eq!(body["rows"], json!([]), "limit={limit:?}: {body}");
        assert_eq!(
            body["unknown"],
            json!(false),
            "a machine with no retained rows answers that fact, not an unknown: {body}"
        );
        assert_eq!(body["oldest_seq"], json!(4), "limit={limit:?}");
        assert_eq!(body["last_seq"], json!(9), "limit={limit:?}");
    }

    for limit in ["0", "201", "-1", "many", ""] {
        let (status, body) = send(
            fixture.app(),
            get(
                &format!("/journal/read?device={device_id}&limit={limit}"),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "limit={limit}: {body}");
        assert_eq!(body["error"], json!("invalid_limit"), "{body}");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains("1 to 200")),
            "the sentence names the rule: {body}"
        );
    }
}

/// `before` is the seq of the last row already drawn, so it is a positive sequence number: zero,
/// a negative number and a word all name no row and are refused before anything is asked.
#[tokio::test]
async fn a_journal_read_refuses_a_before_that_is_not_a_positive_sequence() {
    let fixture = Fixture::new("journal-read-before-invalid");
    let (device_id, _token) = fixture.register(&signing_key(0xf5)).await;
    let session = fixture.authenticate().await;

    for before in ["0", "-3", "half", ""] {
        let (status, body) = send(
            fixture.app(),
            get(
                &format!("/journal/read?device={device_id}&before={before}"),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "before={before}: {body}");
        assert_eq!(body["error"], json!("invalid_before"), "{body}");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains("positive")),
            "the sentence names the rule: {body}"
        );
    }
}

/// One `journal.day` answer as the device sends it: five doors, the retained bounds, and whether the
/// scan was cut. The extra `payload` field is the device's own and must not be relayed.
fn journal_day_answer() -> Value {
    json!({
        "journal": true,
        "day_start_ms": 1_000,
        "day_end_ms": 2_000,
        "oldest_seq": 3,
        "last_seq": 9,
        "oldest_ts": "1970-01-01T00:00:03Z",
        "scanned": 6,
        "more": true,
        "calls": {
            "console": { "calls": 1, "failed": 0 },
            "panel": { "calls": 2, "failed": 1 },
            "mesh": { "calls": 0, "failed": 0 },
            "loopback": { "calls": 3, "failed": 1 },
            "unknown": { "calls": 0, "failed": 0 },
        },
        "payload": "not relayed",
    })
}

/// `GET /journal/day` asks the machine's own `journal.day` for the two instants the page counts and
/// relays the five doors' counts, the retained bounds and the read's own cut — never the device's
/// other fields, and never an audit line of its own.
#[tokio::test]
async fn the_journal_day_route_relays_the_day_it_asked_for() {
    let fixture = Fixture::new("journal-day-relay");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf7)).await;
    let session = fixture.authenticate().await;
    let before = audit_lines(&fixture).len();

    let uri = format!("/journal/day?device={device_id}&from=1000&to=2000");
    let app = fixture.app();
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("journal.day"),
        "{frame}"
    );
    assert_eq!(
        untagged_arguments(&frame),
        json!({ "day_start_ms": 1000, "day_end_ms": 2000 }),
        "the two instants are relayed as whole milliseconds: {frame}"
    );
    assert_eq!(
        frame_txn(&frame),
        None,
        "the day read needs no console transaction: {frame}"
    );
    assert!(
        frame["trace"]
            .as_str()
            .is_some_and(|trace| !trace.is_empty()),
        "the frame carries a minted trace, so the relay drops the pair it provokes: {frame}"
    );

    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(7), &journal_day_answer().to_string(), false),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["device"], json!(device_id));
    assert_eq!(body["journal"], json!(true), "{body}");
    assert_eq!(body["day_start_ms"], json!(1_000));
    assert_eq!(body["day_end_ms"], json!(2_000));
    assert_eq!(body["oldest_seq"], json!(3));
    assert_eq!(body["oldest_ts"], json!("1970-01-01T00:00:03Z"));
    assert_eq!(body["last_seq"], json!(9));
    assert_eq!(body["scanned"], json!(6));
    assert_eq!(body["more"], json!(true));
    assert_eq!(
        body["calls"]["loopback"],
        json!({ "calls": 3, "failed": 1 })
    );
    assert_eq!(body["calls"]["panel"], json!({ "calls": 2, "failed": 1 }));
    assert_eq!(body["unknown"], json!(false));
    assert!(
        body.get("payload").is_none(),
        "the device's extra fields are not relayed: {body}"
    );
    assert_eq!(
        audit_lines(&fixture).len(),
        before,
        "a day read is a read: it writes no audit line"
    );
}

/// A range the console cannot ask about is refused before the machine is asked: each end is a whole
/// millisecond, the range is half-open and ordered, and it is no longer than a day can be.
#[tokio::test]
async fn a_journal_day_range_that_is_not_a_day_is_refused() {
    let fixture = Fixture::new("journal-day-range");
    let (device_id, _token) = fixture.register(&signing_key(0xf8)).await;
    let session = fixture.authenticate().await;

    for (query, code, needle) in [
        (
            format!("device={device_id}&from=1000"),
            "invalid_day_to",
            "to is required",
        ),
        (
            format!("device={device_id}&to=2000"),
            "invalid_day_from",
            "from is required",
        ),
        (
            format!("device={device_id}&from=abc&to=2000"),
            "invalid_day_from",
            "from is required",
        ),
        (
            format!("device={device_id}&from=2000&to=2000"),
            "invalid_day_range",
            "to must be after from",
        ),
        (
            format!("device={device_id}&from=0&to={}", 27_u64 * 3_600_000),
            "invalid_day_span",
            "26 hours",
        ),
    ] {
        let (status, body) = send(
            fixture.app(),
            get(&format!("/journal/day?{query}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body["error"], json!(code), "{query}: {body}");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains(needle)),
            "{query}: the sentence names the rule: {body}"
        );
    }
}

/// A machine that answers the day question with a refusal leaves the day unknown, not empty: the
/// page must not print a precise zero it did not measure.
#[tokio::test]
async fn a_journal_day_a_machine_cannot_answer_is_unknown_not_zero() {
    let fixture = Fixture::new("journal-day-unknown");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf9)).await;
    let session = fixture.authenticate().await;

    let uri = format!("/journal/day?device={device_id}&from=1000&to=2000");
    let app = fixture.app();
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        tools_call_answer(json!(7), "not a day", true),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unknown"], json!(true), "{body}");
    assert_eq!(body["journal"], json!(false));
    assert_eq!(body["day_start_ms"], json!(1_000));
    assert_eq!(
        body["calls"]["loopback"],
        json!({ "calls": 0, "failed": 0 })
    );
}

/// The route reads one machine, and both refusals happen before the machine is asked: an absent
/// `device` names the parameter, and an id this console does not hold is the shared 404.
#[tokio::test]
async fn a_journal_read_requires_a_device_and_names_an_unknown_one() {
    let fixture = Fixture::new("journal-read-device");
    let session = fixture.authenticate().await;

    let (status, body) = send(fixture.app(), get("/journal/read", Some(&session))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"], json!("device_required"), "{body}");
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|message| message.contains("?device=")),
        "the sentence names the parameter: {body}"
    );

    let absent = "ab".repeat(32);
    for presented in [absent.as_str(), "not-a-device"] {
        let (status, body) = send(
            fixture.app(),
            get(&format!("/journal/read?device={presented}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{presented}: {body}");
        assert_eq!(body["error"], json!("unknown_device"), "{body}");
        let message = body["message"].as_str().expect("a reason");
        assert!(message.contains("no machine"), "{message}");
        assert!(message.contains("Machines page"), "{message}");
    }
}

/// A machine too old to offer `journal.read` is unknown, never empty: the page must not read a tool
/// that was never there as a machine that recorded nothing.
#[tokio::test]
async fn a_machine_that_does_not_offer_the_journal_read_is_unknown_rather_than_empty() {
    let fixture = Fixture::new("journal-read-unknown-tool");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf6)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/journal/read?device={device_id}");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    answer_error(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32602, "message": "unknown tool: journal.read" },
        }),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(
        status,
        StatusCode::OK,
        "an older device is a fact about the window, not a refusal: {body}"
    );
    assert_eq!(body["device"], json!(device_id), "{body}");
    assert_eq!(body["unknown"], json!(true), "{body}");
    assert_eq!(body["reason"], json!("unknown_tool"), "{body}");
    assert_eq!(body["rows"], json!([]));
    assert_eq!(body["journal"], json!(false));
    assert_eq!(body["oldest_seq"], json!(0));
    assert_eq!(body["last_seq"], json!(0));
    assert_eq!(body["more"], json!(false));
    assert!(body["read_at_ms"].as_u64().is_some(), "{body}");
}

/// A device that carries a tool-level failure inside a 200 result is refusing the read, not sending a
/// body this console could not parse: MCP puts the sentence in `isError`, and the page still reads
/// `unknown` rather than an empty record.
#[tokio::test]
async fn a_journal_read_the_device_refuses_in_a_result_is_unknown_too() {
    let fixture = Fixture::new("journal-read-refused");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf7)).await;
    let session = fixture.authenticate().await;

    let app = fixture.app();
    let uri = format!("/journal/read?device={device_id}");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        tools_call_answer(
            json!(8),
            "this machine's journal is switched off in its configuration",
            true,
        ),
    )
    .await;

    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unknown"], json!(true), "{body}");
    assert_eq!(body["reason"], json!("refused"), "{body}");
    assert_eq!(body["rows"], json!([]));
    assert_eq!(body["journal"], json!(false));
    assert_eq!(body["more"], json!(false));
}

/// An answer that is not a journal window is unknown too: never an empty one. That includes the
/// right envelope with the wrong `rows` type and one missing an end of the journal, because a console
/// that read half an answer must not draw it as a machine with nothing retained.
#[tokio::test]
async fn a_journal_answer_this_console_cannot_read_is_unknown_rather_than_empty() {
    let fixture = Fixture::new("journal-read-malformed");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xf8)).await;
    let session = fixture.authenticate().await;

    let answers = [
        "not the journal object".to_owned(),
        json!({
            "journal": true,
            "oldest_seq": 1,
            "last_seq": 2,
            "rows": "none",
            "more": false,
        })
        .to_string(),
        json!({ "journal": true, "oldest_seq": 1, "rows": [], "more": false }).to_string(),
    ];
    for (index, text) in answers.into_iter().enumerate() {
        let app = fixture.app();
        let uri = format!("/journal/read?device={device_id}");
        let session_for_read = session.clone();
        let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });

        let frame = next_json(&mut device).await;
        answer(
            &mut device,
            &frame,
            tools_call_answer(json!(index + 1), &text, false),
        )
        .await;

        let (status, body) = read.await.expect("the read finishes");
        assert_eq!(status, StatusCode::OK, "answer {index}: {body}");
        assert_eq!(body["unknown"], json!(true), "answer {index}: {body}");
        assert_eq!(body["reason"], json!("malformed"), "answer {index}: {body}");
        assert_eq!(body["rows"], json!([]), "answer {index}: {body}");
        assert_eq!(body["journal"], json!(false), "answer {index}: {body}");
        assert_eq!(body["oldest_seq"], json!(0), "answer {index}: {body}");
        assert_eq!(body["last_seq"], json!(0), "answer {index}: {body}");
        assert_eq!(body["more"], json!(false), "answer {index}: {body}");
    }
}

/// The read goes to one machine, so a device with no open channel is the link refusal every other
/// per-device read answers with, in the same words.
#[tokio::test]
async fn an_offline_machine_cannot_be_read() {
    let fixture = Fixture::new("journal-read-offline");
    let (device_id, _token) = fixture.register(&signing_key(0xf9)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        get(&format!("/journal/read?device={device_id}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"], json!("device reconnecting"), "{body}");
    assert_eq!(
        body["message"],
        json!("this machine is reconnecting; try again in a moment")
    );
    assert_eq!(body["retry_after_ms"], json!(1_000));
}

/// A device that takes the frame and does not answer inside the console's bound is the same 504 the
/// tool catalogue and the join answer, with the same sentence: one silence reads one way everywhere.
#[tokio::test]
async fn a_journal_read_that_waits_out_the_console_bound_is_a_504() {
    let fixture = Fixture::with_timeout("journal-read-timeout", Duration::from_millis(50));
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, _device) = present_device(&fixture, &server, &signing_key(0xfa)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        get(&format!("/journal/read?device={device_id}"), Some(&session)),
    )
    .await;
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT, "{body}");
    assert_eq!(body["error"], json!("device timeout"));
    assert_eq!(
        body["message"],
        json!("the device did not answer; it may still be working, so try again")
    );
}

#[tokio::test]
async fn the_journal_read_route_requires_an_operator_session() {
    let fixture = Fixture::new("journal-read-no-session");
    let (device_id, _token) = fixture.register(&signing_key(0xfb)).await;

    let (status, body) = send(
        fixture.app(),
        get(&format!("/journal/read?device={device_id}"), None),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({ "error": "unauthorized" }));
}

/// **THE READ IS NOT AN OPERATOR ACT.** It asks the machine what its journal holds so the page can
/// draw the rows the console never saw; a read that audited itself would grow the very window it
/// describes, and one Activity row per page would be noise about the console reading itself.
#[tokio::test]
async fn a_journal_read_writes_no_audit_line() {
    let fixture = Fixture::new("journal-read-no-audit");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xfc)).await;
    let session = fixture.authenticate().await;

    let (status, before) = send(fixture.app(), get("/audit", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    let before_count = before.as_array().expect("the audit window").len();

    let app = fixture.app();
    let uri = format!("/journal/read?device={device_id}&limit=20");
    let session_for_read = session.clone();
    let read = tokio::spawn(async move { send(app, get(&uri, Some(&session_for_read))).await });
    let frame = next_json(&mut device).await;
    let trace = frame["trace"]
        .as_str()
        .expect("the frame carries a trace")
        .to_owned();
    answer(
        &mut device,
        &frame,
        tools_call_answer(
            json!(6),
            &journal_read_answer(
                1,
                6,
                json!([{ "seq": 6, "ts": "2026-11-13T08:00:00.000Z", "type": "call.started" }]),
                false,
            )
            .to_string(),
            false,
        ),
    )
    .await;
    let (status, body) = read.await.expect("the read finishes");
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, after) = send(fixture.app(), get("/audit", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        after.as_array().expect("the audit window").len(),
        before_count,
        "the read adds no line: {after}"
    );
    let text = audit_text(&fixture);
    assert!(
        !text.contains("journal.read"),
        "no line names the tool the read called: {text}"
    );
    assert!(
        !text.contains(&trace),
        "no line carries the trace the read minted: {text}"
    );
}

// ---- the terminal stream: the page's one open connection per session --------------------------

/// A raw HTTP/1.1 GET whose body is read as it arrives.
///
/// The SSE route never ends on its own while a session is live, so a tower `oneshot` (which waits
/// for the whole body) cannot see it; this is the smallest client that can, and it reads the same
/// socket the browser does.
async fn raw_get(server: &TestServer, path: &str, headers: &str, until: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut socket = tokio::net::TcpStream::connect(server.addr)
        .await
        .expect("a connection to the test server");
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\nConnection: close\r\n{headers}\r\n"
    );
    socket
        .write_all(request.as_bytes())
        .await
        .expect("the request is written");
    let mut seen: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        match tokio::time::timeout_at(deadline, socket.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => break,
            Ok(Ok(read)) => {
                seen.extend_from_slice(&chunk[..read]);
                if String::from_utf8_lossy(&seen).contains(until) {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&seen).into_owned()
}

fn bearer(session: &str) -> String {
    format!("Authorization: Bearer {session}\r\n")
}

/// One tool's text answer, as a device sends it: the MCP content envelope around JSON.
fn tool_result(value: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": value.to_string() }], "isError": false })
}

/// The page subscribes once and each read's bytes arrive on that connection; the device sees the
/// same `terminal.read` it would have answered for a poll.
#[tokio::test]
async fn a_terminal_stream_pushes_each_read_down_one_connection() {
    let fixture = Fixture::new("terminal-stream-output");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x31)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=7");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "hello-stream");
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        assert_eq!(frame["mcp"]["params"]["arguments"]["cursor"], json!(7));
        assert_eq!(
            frame["mcp"]["params"]["arguments"]["wait_ms"],
            json!(20_000)
        );
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "hello-stream", "cursor": 19, "alive": true })),
        )
        .await;
        // The stream reads again at once; leaving it parked is what a quiet session looks like.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("hello-stream"), "{body}");
    assert!(body.contains("\"cursor\":19"), "{body}");
}

/// A device from before `wait_ms` refuses the field once; the stream drops it and keeps going, and
/// a read with no wait is paced so the console does not spin against it.
#[tokio::test]
async fn a_stream_drops_wait_ms_for_a_device_that_refuses_it() {
    let fixture = Fixture::new("terminal-stream-nowait");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x32)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "after-the-refusal");
    let device_side = async {
        let first = next_json(&mut device).await;
        assert!(first["mcp"]["params"]["arguments"]["wait_ms"].is_number());
        device
            .send(WsMessage::Text(
                json!({
                    "id": first["id"].clone(),
                    "error": { "code": -32602, "message": "unknown field `wait_ms`" },
                })
                .to_string(),
            ))
            .await
            .expect("the refusal is sent");
        let second = next_json(&mut device).await;
        assert!(
            second["mcp"]["params"]["arguments"]["wait_ms"].is_null(),
            "a refusal must not be followed by the same field: {second}"
        );
        answer(
            &mut device,
            &second,
            tool_result(json!({ "data": "after-the-refusal", "cursor": 17, "alive": true })),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("after-the-refusal"), "{body}");
}

/// The session's end is a fact the stream carries, with the device's own exit facts.
#[tokio::test]
async fn a_stream_reports_the_end_of_a_session() {
    let fixture = Fixture::new("terminal-stream-end");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x33)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "event: end");
    let device_side = async {
        let frame = next_json(&mut device).await;
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 3, "alive": false, "exit_code": 3 })),
        )
        .await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: end"), "{body}");
    assert!(body.contains("\"exit_code\":3"), "{body}");
}

/// A refused read is the page's fault sentence, on the same connection.
#[tokio::test]
async fn a_stream_carries_a_refused_read_as_a_fault() {
    let fixture = Fixture::new("terminal-stream-fault");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x34)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "no such session");
    let device_side = async {
        let frame = next_json(&mut device).await;
        device
            .send(WsMessage::Text(
                json!({
                    "id": frame["id"].clone(),
                    "error": { "code": -32000, "message": "no such session" },
                })
                .to_string(),
            ))
            .await
            .expect("the refusal is sent");
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: fault"), "{body}");
    assert!(body.contains("no such session"), "{body}");
}

/// The stream is an operator route: no session is no stream.
#[tokio::test]
async fn a_terminal_stream_needs_an_operator_session() {
    let fixture = Fixture::new("terminal-stream-auth");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token) = fixture.register(&signing_key(0x35)).await;

    let path = format!("/terminal/{device_id}/session-1/stream");
    let body = raw_get(&server, &path, "", "401").await;
    assert!(body.starts_with("HTTP/1.1 401"), "{body}");
}

/// A device that names the stream capability is followed, not polled: the console sends one
/// subscribe frame, the ack is the first read, and every later chunk arrives unprompted.
#[tokio::test]
async fn a_stream_follows_a_device_that_advertises_it() {
    let fixture = Fixture::new("terminal-stream-follow");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x36)).await;
    // The capability arrives in the host frame, the same way a new build announces it.
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=4");
    let auth = bearer(&session);
    let body = raw_get(&server, &path, &auth, "pushed-chunk");
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert_eq!(frame["subscribe"]["session_id"], json!("session-1"));
        assert_eq!(frame["subscribe"]["from"], json!(4));
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        assert_eq!(frame["mcp"]["params"]["arguments"]["cursor"], json!(4));
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "hello-ack", "cursor": 9, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "data": "pushed-chunk", "cursor": 21, "alive": true }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed frame is sent");
        // The client leaves after reading; the console's unsubscribe is the next thing it hears.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(body, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("hello-ack"), "{body}");
    assert!(body.contains("pushed-chunk"), "{body}");
}

/// **A TOOL ANSWER IS NOT QUEUED BEHIND A LIVE STREAM.** With a terminal subscription open and
/// pushing, a read through `/mcp/all` is written and answered on the same device channel; the
/// console's pending map routes it by its own envelope id, so the client sees the read's answer
/// while the stream's bytes are still crossing the connection.
#[tokio::test]
async fn a_read_answer_resolves_while_a_terminal_stream_is_open() {
    let fixture = Fixture::new("terminal-stream-and-read");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3d)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&device_id),
        &["terminal.read"],
    )
    .await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=4");
    let auth = bearer(&session);
    let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();

    let stream = raw_get(&server, &path, &auth, "stream-still-open");
    let device_side = async {
        // The stream's subscribe is the first frame; its ack is an empty, still-alive read.
        let subscribe = next_json(&mut device).await;
        assert_eq!(subscribe["subscribe"]["session_id"], json!("session-1"));
        let sub = subscribe["id"].clone();
        answer(
            &mut device,
            &subscribe,
            tool_result(json!({ "data": "", "cursor": 4, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "data": "stream-open", "cursor": 9, "alive": true }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed frame is sent");
        // The read is a second request on the same channel; the stream stays open across it.
        let _ = ready_tx.send(());
        let read = next_json(&mut device).await;
        assert_eq!(read["mcp"]["params"]["name"], json!("terminal.read"));
        tokio::time::sleep(Duration::from_millis(100)).await;
        answer(
            &mut device,
            &read,
            json!({
                "jsonrpc": "2.0", "id": 13,
                "result": tool_result(json!({
                    "data": "answered-while-streaming", "cursor": 9, "alive": true
                })),
            }),
        )
        .await;
        // The final marker exists only if the subscription survived the interleaved tool exchange.
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "data": "stream-still-open", "cursor": 10, "alive": true }
                })
                .to_string(),
            ))
            .await
            .expect("the final pushed frame is sent");
    };
    let http = async {
        ready_rx
            .await
            .expect("the stream is subscribed before the read is sent");
        send(
            fixture.app(),
            aggregate_request(
                &token,
                json!({
                    "jsonrpc": "2.0", "id": 13, "method": "tools/call",
                    "params": {
                        "name": "terminal.read",
                        "arguments": {
                            "device": device_id,
                            "id": "session-1",
                            "cursor": 4,
                            "wait_ms": 1_000,
                        },
                    },
                }),
            ),
        )
        .await
    };
    let (stream_body, (), (status, body)) = tokio::join!(stream, device_side, http);

    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .expect("the device's read text");
    assert!(text.contains("answered-while-streaming"), "{text}");
    assert!(stream_body.contains("stream-open"), "{stream_body}");
    assert!(stream_body.contains("stream-still-open"), "{stream_body}");
}

/// The subscription's ack for an up-to-date cursor is an empty, still-alive read. It is not the
/// stream's end: the output the device pushes next must arrive on the same connection.
#[tokio::test]
async fn a_stream_does_not_end_on_an_empty_ack() {
    let fixture = Fixture::new("terminal-stream-empty-ack");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3c)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=4");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "after-the-empty-ack");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 4, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": {
                        "sub": sub,
                        "data": "after-the-empty-ack",
                        "cursor": 22,
                        "alive": true,
                    }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed frame is sent");
        // The client leaves after reading; the console's unsubscribe is the next thing it hears.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(
        body.contains("event: output"),
        "an empty ack must not end the stream: {body}"
    );
    assert!(body.contains("after-the-empty-ack"), "{body}");
}

/// An empty read that is still alive can also be pushed between two chunks: it is skipped, and the
/// second chunk still arrives.
#[tokio::test]
async fn a_stream_skips_an_empty_alive_frame_between_outputs() {
    let fixture = Fixture::new("terminal-stream-empty-middle");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3d)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "second-chunk");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "first-chunk", "cursor": 11, "alive": true })),
        )
        .await;
        for term in [
            json!({ "sub": sub.clone(), "data": "", "cursor": 11, "alive": true }),
            json!({ "sub": sub, "data": "second-chunk", "cursor": 23, "alive": true }),
        ] {
            device
                .send(WsMessage::Text(json!({ "term": term }).to_string()))
                .await
                .expect("the pushed frame is sent");
        }
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("first-chunk"), "{body}");
    assert!(
        body.contains("second-chunk"),
        "an empty alive frame must be skipped, not end the stream: {body}"
    );
}

/// A pushed `alive:false` frame is the session's end, with the device's exit facts.
#[tokio::test]
async fn a_pushed_end_frame_yields_end() {
    let fixture = Fixture::new("terminal-stream-pushed-end");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3e)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "event: end");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 7, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": {
                        "sub": sub,
                        "alive": false,
                        "cursor": 7,
                        "exit_code": 9,
                    }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed end is sent");
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: end"), "{body}");
    assert!(body.contains("\"exit_code\":9"), "{body}");
}

/// A follow failure is a pushed `error` frame; the stream carries it as `fault`.
#[tokio::test]
async fn a_pushed_fault_frame_yields_fault() {
    let fixture = Fixture::new("terminal-stream-pushed-fault");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3f)).await;
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": ["terminal.stream"] } }).to_string(),
        ))
        .await
        .expect("the host frame is sent");
    tokio::task::yield_now().await;

    let session = fixture.authenticate().await;
    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "the follow failed");
    let device_side = async {
        let frame = next_json(&mut device).await;
        let sub = frame["id"].clone();
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "", "cursor": 7, "alive": true })),
        )
        .await;
        device
            .send(WsMessage::Text(
                json!({
                    "term": { "sub": sub, "error": "the follow failed" }
                })
                .to_string(),
            ))
            .await
            .expect("the pushed fault is sent");
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    assert!(body.contains("event: fault"), "{body}");
    assert!(body.contains("the follow failed"), "{body}");
}

/// Without the capability the console keeps the parked-read pump: the page cannot tell the
/// difference, and an old device never sees a frame it cannot parse.
#[tokio::test]
async fn a_stream_polls_a_device_that_does_not_advertise_it() {
    let fixture = Fixture::new("terminal-stream-polls");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x37)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let body = raw_get(&server, &path, &auth, "polled-chunk");
    let device_side = async {
        let frame = next_json(&mut device).await;
        assert!(
            frame["subscribe"].is_null(),
            "a device without the capability must not be sent a subscribe frame: {frame}"
        );
        assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "polled-chunk", "cursor": 12, "alive": true })),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(body, device_side);

    assert!(body.contains("event: output"), "{body}");
    assert!(body.contains("polled-chunk"), "{body}");
}

/// **A POLLING READ IS NOT THE RECORD.** The page's parked `terminal.read` is the console showing
/// the screen it already shows; it leaves no audit line and no live event. The same tool at a
/// person's action is recorded, which is the rule this pair pins from both sides.
#[tokio::test]
async fn a_polling_terminal_read_is_not_audited_and_does_not_reach_the_live_stream() {
    let fixture = Fixture::new("terminal-poll-not-audited");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x38)).await;
    let session = fixture.authenticate().await;

    let mut events = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut events, &mut seen, "event: snapshot").await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "quiet-read");
    let device_side = async {
        let frame = next_json(&mut device).await;
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "quiet-read", "cursor": 10, "alive": true })),
        )
        .await;
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);
    assert!(body.contains("quiet-read"), "{body}");

    let mut live = String::new();
    read_for(&mut events, &mut live, Duration::from_millis(400)).await;
    assert!(
        !live.contains("terminal.read"),
        "a polling read must not publish a live event: {live}"
    );

    let lines = audit_lines(&fixture);
    assert!(
        lines
            .iter()
            .all(|line| line["tool"] != json!("terminal.read")),
        "a polling read must not write an audit line: {lines:?}"
    );
}

/// The other half of the pair: the same `terminal.read` from the UI — the operator route, no poll
/// marker — is the AI page's own call and is recorded on both the file and the stream.
#[tokio::test]
async fn the_same_terminal_read_from_the_ui_is_recorded() {
    let fixture = Fixture::new("terminal-ui-audited");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x39)).await;
    let session = fixture.authenticate().await;

    let mut events = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut events, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.read", "arguments": { "id": "s-1", "cursor": 0 } },
                    },
                }),
            ),
        )
        .await
    });
    let frame = next_json(&mut device).await;
    answer(
        &mut device,
        &frame,
        tool_result(json!({ "data": "ui-read", "cursor": 6, "alive": true })),
    )
    .await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut events, &mut seen, "\"tool\":\"terminal.read\"").await;
    assert!(
        seen.contains("\"tool\":\"terminal.read\""),
        "the UI's read reaches the live stream: {seen}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .find(|line| line["tool"] == json!("terminal.read"))
        .expect("the UI's read is in the audit");
    assert_eq!(line["kind"], json!("mcp"), "{line}");
    assert_eq!(line["caller"], json!("console"), "{line}");
}

/// The page's automatic list read sends `poll: true`; that read is not the record either.
#[tokio::test]
async fn a_poll_marked_read_is_not_audited() {
    let fixture = Fixture::new("mcp-poll-success");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x3a)).await;
    let session = fixture.authenticate().await;

    let mut events = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut events, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "poll": true,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": "terminal.list", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });
    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": [] }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    let mut live = String::new();
    read_for(&mut events, &mut live, Duration::from_millis(400)).await;
    assert!(
        !live.contains("terminal.list"),
        "a polled read must not publish a live event: {live}"
    );
    let lines = audit_lines(&fixture);
    assert!(
        lines
            .iter()
            .all(|line| line["tool"] != json!("terminal.list")),
        "a polled read must not write an audit line: {lines:?}"
    );
}

/// A poll that cannot reach the device is a `poll` line: the machine's silence is not the AI's
/// failure and must not read as a refusal of its call. The line keeps the status and the reason.
#[tokio::test]
async fn a_failed_poll_is_a_poll_line_and_not_a_denial() {
    let fixture = Fixture::new("mcp-poll-failure");
    let (device_id, _token) = fixture.register(&signing_key(0x3b)).await;
    let session = fixture.authenticate().await;

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "poll": true,
                "request": {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "id": "s-1", "cursor": 0 } },
                },
            }),
        ),
    )
    .await;

    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let lines = audit_lines(&fixture);
    let line = lines.last().expect("the poll line");
    assert_eq!(line["kind"], json!("poll"), "{line}");
    assert_eq!(line["status"], json!(503), "{line}");
    assert_eq!(line["detail"], json!("device reconnecting"), "{line}");
    assert_eq!(line["tool"], json!("terminal.read"), "{line}");
    assert_eq!(line["caller"], json!("console"), "{line}");
}

// ---- the live activity stream: a person reads what the AI did --------------------------------

/// Read an open SSE connection until `needle` appears (or five seconds pass).
async fn read_until(socket: &mut tokio::net::TcpStream, seen: &mut String, needle: &str) {
    use tokio::io::AsyncReadExt;
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if seen.contains(needle) {
            return;
        }
        match tokio::time::timeout_at(deadline, socket.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => return,
            Ok(Ok(read)) => seen.push_str(&String::from_utf8_lossy(&chunk[..read])),
        }
    }
}

/// Read whatever arrives for `window`, without waiting for a needle: the negative half of
/// [`read_until`], for proving a stream stayed quiet.
async fn read_for(socket: &mut tokio::net::TcpStream, seen: &mut String, window: Duration) {
    use tokio::io::AsyncReadExt;
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + window;
    loop {
        match tokio::time::timeout_at(deadline, socket.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => return,
            Ok(Ok(read)) => seen.push_str(&String::from_utf8_lossy(&chunk[..read])),
        }
    }
}

/// Like [`read_until`], but only after `from`: one capture's event, not the previous capture's.
///
/// The stream is one connection for the page's life, so a needle that was already consumed once
/// would otherwise satisfy every later wait.
async fn read_until_after(
    socket: &mut tokio::net::TcpStream,
    seen: &mut String,
    needle: &str,
    from: usize,
) {
    use tokio::io::AsyncReadExt;
    let mut chunk = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if seen.get(from..).is_some_and(|tail| tail.contains(needle)) {
            return;
        }
        match tokio::time::timeout_at(deadline, socket.read(&mut chunk)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => return,
            Ok(Ok(read)) => seen.push_str(&String::from_utf8_lossy(&chunk[..read])),
        }
    }
}

/// One SSE event's JSON body by name: the last one in the buffer.
///
/// The stream carries `event: <name>\ndata: <json>\n\n`; a test that needs the started frame's id
/// parses the body rather than matching a field inside a buffer that also holds the snapshot.
fn last_event(seen: &str, name: &str) -> Value {
    // The stream carries an `id:` line between the event name and its data (S1). Older buffers in
    // this file predate it, so find the data line rather than assuming it directly follows.
    let marker = format!("event: {name}\n");
    let start = seen
        .rfind(&marker)
        .unwrap_or_else(|| panic!("the buffer holds a {name} event: {seen}"))
        + marker.len();
    let rest = &seen[start..];
    let data_at = rest
        .find("data: ")
        .unwrap_or_else(|| panic!("the {name} event carries data: {seen}"));
    let after = &rest[data_at + "data: ".len()..];
    let end = after.find('\n').unwrap_or(after.len());
    serde_json::from_str(&after[..end])
        .unwrap_or_else(|error| panic!("the {name} event's data is JSON: {error}: {seen}"))
}

/// The newest `evidence.shot` path in an SSE buffer, without pulling a JSON parser into a test that
/// only needs the one string.
fn last_shot(seen: &str) -> Option<String> {
    let marker = "\"shot\":\"";
    let start = seen.rfind(marker)? + marker.len();
    let rest = &seen[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_owned())
}

/// A response that is not JSON: an image's exact bytes and headers.
async fn send_bytes(
    app: Router,
    request: Request<Body>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("the body is readable")
        .to_vec();
    (status, headers, bytes)
}

/// A 1×1 PNG, as the device's `screen.capture` answers: 68 bytes, valid chunks, a real signature.
const ONE_PIXEL_PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

/// The bytes behind [`ONE_PIXEL_PNG`], for byte-for-byte comparisons without a base64 dependency.
fn one_pixel_png() -> Vec<u8> {
    let text = "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082";
    (0..text.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&text[index..index + 2], 16).expect("the fixture is lowercase hex")
        })
        .collect()
}

/// One successful `screen.capture` from the fake device: the real channel carries the JSON-RPC
/// envelope, whose `result` is the MCP content list.
fn screen_capture_result(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{
                "type": "text",
                "text": json!({
                    "format": "png",
                    "data": ONE_PIXEL_PNG,
                    "width": 1,
                    "height": 1,
                }).to_string()
            }],
            "isError": false
        }
    })
}

async fn open_events(server: &TestServer, session: &str) -> tokio::net::TcpStream {
    use tokio::io::AsyncWriteExt;
    let mut socket = tokio::net::TcpStream::connect(server.addr)
        .await
        .expect("a connection to the test server");
    let request = format!(
        "GET /events HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n{}\r\n",
        bearer(session)
    );
    socket
        .write_all(request.as_bytes())
        .await
        .expect("the request is written");
    socket
}

#[tokio::test]
async fn the_activity_stream_opens_with_a_humanised_snapshot() {
    let fixture = Fixture::new("activity-snapshot");
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    fixture.enroll(&session).await;
    register_fixture_device(&fixture, &signing_key(0x51)).await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    assert!(seen.contains("event: snapshot"), "{seen}");
    assert!(
        seen.contains("A machine registered"),
        "the snapshot is sentences, not codes: {seen}"
    );
    assert!(seen.contains("\"sentence\""), "{seen}");
}

#[tokio::test]
async fn a_line_written_after_the_connection_arrives_live() {
    let fixture = Fixture::new("activity-live");
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let device_id = register_fixture_device(&fixture, &signing_key(0x52)).await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;
    assert!(
        !seen.contains("Issued a grant"),
        "the grant is not written yet: {seen}"
    );

    fixture.create_grant(&session, &device_id, 60).await;
    read_until(&mut socket, &mut seen, "Issued a grant").await;

    assert!(seen.contains("event: activity"), "{seen}");
    assert!(seen.contains("Issued a grant"), "{seen}");
}

#[tokio::test]
async fn a_proxied_call_reaches_the_stream_as_a_sentence() {
    let fixture = Fixture::new("activity-call");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x53)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "Read `notes.txt`").await;
    assert!(seen.contains("Read `notes.txt`"), "{seen}");
    assert!(seen.contains("\"ok\":true"), "{seen}");
}

/// **THE LIVE EVENT CARRIES THE JOIN KEY.** The page's merge keeps the live copy of a row over the
/// audit line it replaces, so a live event without `trace` would erase the one value that joins the
/// row to the machine's journal exactly where the page reads first.
#[tokio::test]
async fn a_proxied_calls_live_event_carries_the_trace() {
    let fixture = Fixture::new("activity-call-trace");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5f)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 21,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "traced.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    let sent_trace = frame["trace"]
        .as_str()
        .expect("the frame carries a trace")
        .to_owned();
    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "traced.txt").await;
    let activity = last_event(&seen, "activity");
    let live_trace = activity["trace"]
        .as_str()
        .expect("the live copy of the row carries the trace");
    assert!(!live_trace.is_empty(), "{activity}");

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .rev()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the call's audit line");
    assert_eq!(
        line["trace"],
        json!(live_trace),
        "the live event and the line name the same exchange: {line}"
    );
    assert_eq!(
        live_trace, sent_trace,
        "and it is the trace the frame carried to the machine"
    );
}

/// **THE AUDIT LINE NAMES THE MACHINE'S OWN POSITION (round 9).** The device's answer frame carries
/// the outcome half's journal `seq` beside the JSON-RPC body; the console writes it on the audit line
/// and the live event, and the body the client received is unchanged. That sequence is what lets the
/// page read the machine's own row back instead of guessing from two clocks.
#[tokio::test]
async fn a_proxied_calls_line_carries_the_machines_sequence() {
    let fixture = Fixture::new("activity-call-machine-seq");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x61)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 31,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "positioned.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    // The real device puts this beside the body (`summrise-device`, console.rs), never inside it.
    let reply = json!({
        "id": frame["id"].clone(),
        "result": tools_call_answer(json!(31), "positioned", false),
        "journal_seq": 814,
    });
    device
        .send(WsMessage::Text(reply.to_string()))
        .await
        .expect("the device answers with its position");

    let (status, body) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.get("journal_seq").is_none(),
        "the client's body carries no Summrise field: {body}"
    );

    read_until(&mut socket, &mut seen, "814").await;
    let activity = last_event(&seen, "activity");
    assert_eq!(
        activity["machine_seq"],
        json!(814),
        "the live copy names the machine's position: {activity}"
    );

    let lines = audit_lines(&fixture);
    let line = lines
        .iter()
        .rev()
        .find(|line| line["kind"] == json!("mcp"))
        .expect("the call's audit line");
    assert_eq!(
        line["machine_seq"],
        json!(814),
        "the line names the machine's position: {line}"
    );
}

/// A call that is still waiting is announced before its answer, and the announcement is not a line
/// in the audit: the record holds finished calls, while the band is what says one is running.
#[tokio::test]
async fn a_held_call_is_announced_before_its_answer_and_never_audited() {
    let fixture = Fixture::new("activity-started");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5a)).await;
    let session = fixture.authenticate().await;
    // The standard route is the AI client's: the started frame names `client`, not `console`.
    let grant = fixture.create_grant(&session, &device_id, 60).await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;
    let audited_before = audit_lines(&fixture).len();

    let request = json!({
        "jsonrpc": "2.0",
        "id": 11,
        "method": "tools/call",
        "params": { "name": "files.read", "arguments": { "path": "held.txt" } },
    });
    let call_device = device_id.clone();
    let call_grant = grant.clone();
    let app = fixture.app();
    let call =
        tokio::spawn(
            async move { send(app, post_standard(&call_device, &call_grant, request)).await },
        );

    let frame = next_json(&mut device).await;
    read_until(&mut socket, &mut seen, "event: started").await;

    let started = last_event(&seen, "started");
    assert_eq!(started["caller"], json!("client"), "{started}");
    assert_eq!(started["started"]["device_id"], json!(device_id));
    assert_eq!(started["started"]["tool"], json!("files.read"));
    assert_eq!(started["started"]["at_ms"], json!(fixture.now_ms()));
    let call_id = started["started"]["id"]
        .as_str()
        .expect("the started frame names the call")
        .to_owned();
    assert!(!call_id.is_empty(), "{started}");
    assert!(
        !seen.contains("event: activity"),
        "the activity frame waits for the device's answer: {seen}"
    );

    // The announcement is a live frame, not an audit line: the file has not grown while the call is
    // held, and it never gains a `started` line.
    assert_eq!(
        audit_lines(&fixture).len(),
        audited_before,
        "the started frame must never be written to the audit"
    );

    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until(&mut socket, &mut seen, "event: finished").await;
    let finished = last_event(&seen, "finished");
    assert_eq!(finished["finished"]["id"], json!(call_id));
    let activity_at = seen
        .find("event: activity")
        .unwrap_or_else(|| panic!("the answer is the activity frame: {seen}"));
    let finished_at = seen
        .rfind("event: finished")
        .unwrap_or_else(|| panic!("the clear follows the answer: {seen}"));
    assert!(
        activity_at < finished_at,
        "the finished frame follows the reply: {seen}"
    );

    let lines = audit_lines(&fixture);
    assert_eq!(lines.len(), audited_before + 1, "{lines:?}");
    let text = audit_text(&fixture);
    for word in ["started", "finished"] {
        assert!(
            !text.contains(word),
            "a {word} frame is live, never an audit line: {text}"
        );
    }
}

/// A `finished` frame that never arrives cannot leave a running call forever. The snapshot applies
/// the proxy's own ninety-second cut, so a reconnect cannot resurrect the entry either.
#[tokio::test]
async fn a_started_entry_older_than_the_cut_is_dropped() {
    let fixture = Fixture::new("activity-started-cut");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x5b)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let call_device = device_id.clone();
    let call_session = session.clone();
    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &call_session,
                json!({
                    "device_id": call_device,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 12,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "held.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    read_until(&mut socket, &mut seen, "event: started").await;
    let call_id = last_event(&seen, "started")["started"]["id"]
        .as_str()
        .expect("the started frame names the call")
        .to_owned();

    // A page that reconnects while the call is fresh sees it in the snapshot: the registry is the
    // in-flight call, not the audit file (which holds nothing until the answer).
    let mut fresh = open_events(&server, &session).await;
    let mut fresh_seen = String::new();
    read_until(&mut fresh, &mut fresh_seen, "event: snapshot").await;
    let snapshot = last_event(&fresh_seen, "snapshot");
    assert!(
        snapshot["running"]
            .as_array()
            .expect("the snapshot carries the calls still running")
            .iter()
            .any(|entry| entry["id"] == json!(call_id)),
        "a fresh page is told the call is running: {snapshot}"
    );

    // Past the proxy's cut a dropped `finished` may not leave the entry running forever.
    fixture.advance_ms(90_001);
    let mut stale = open_events(&server, &session).await;
    let mut stale_seen = String::new();
    read_until(&mut stale, &mut stale_seen, "event: snapshot").await;
    let snapshot = last_event(&stale_seen, "snapshot");
    assert_eq!(
        snapshot["running"],
        json!([]),
        "an entry older than the proxy's cut is dropped: {snapshot}"
    );

    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_proxied_call_carries_its_evidence_to_the_stream() {
    let fixture = Fixture::new("activity-evidence");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x54)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 4,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer(&mut device, &frame, tool_result(json!({ "content": "hi" }))).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    // The row's proof rides on the event itself: the call's own arguments, bounded at proxy time and
    // never written to the audit file. The path the caller sent is what the row will open to.
    read_until(&mut socket, &mut seen, "\"evidence\"").await;
    assert!(seen.contains("\"evidence\""), "{seen}");
    assert!(
        seen.contains("\"evidence\":{\"path\":\"notes.txt\"}"),
        "the live event carries the arguments the caller sent: {seen}"
    );
}

/// A screen capture is evidence, not only a sentence: the row names a path, the same operator session
/// that reads the page can open it, and the bytes are the device's own PNG.
#[tokio::test]
async fn a_screen_capture_carries_a_shot_the_operator_can_open() {
    let fixture = Fixture::new("activity-shot");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x58)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let from = seen.len();
    let app = fixture.app();
    let call_device = device_id.clone();
    let call_session = session.clone();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &call_session,
                json!({
                    "device_id": call_device,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 5,
                        "method": "tools/call",
                        "params": { "name": "screen.capture", "arguments": {} },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    assert_eq!(
        frame["mcp"]["params"]["name"],
        json!("screen.capture"),
        "{frame}"
    );
    answer(&mut device, &frame, screen_capture_result(5)).await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK);

    read_until_after(&mut socket, &mut seen, "\"shot\"", from).await;
    let shot = last_shot(&seen).unwrap_or_else(|| panic!("the event carries a shot: {seen}"));
    let prefix = format!("/activity/shot/{device_id}/");
    assert!(shot.starts_with(&prefix), "{shot}");
    assert!(
        shot.len() > prefix.len(),
        "the path names an image id: {shot}"
    );
    assert!(
        seen.get(from..).is_some_and(
            |event| event.contains(&format!("\"captured_at_ms\":{}", fixture.now_ms()))
        ),
        "the event says when the frame was taken: {seen}"
    );

    // The operator's own session is the gate: with it, the exact bytes and a private, short cache.
    let (status, headers, bytes) = send_bytes(fixture.app(), get(&shot, Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("image/png")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("private, max-age=60")
    );
    assert_eq!(bytes, one_pixel_png(), "the served image is the device's");

    // Without a credential the route must not hand out the image at all.
    let (anonymous, _, _) = send_bytes(fixture.app(), get(&shot, None)).await;
    assert!(
        matches!(anonymous, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
        "an unauthenticated shot is refused, not a broken image: {anonymous}"
    );
}

/// Four frames per device is the bound, and the fifth capture evicts the first one's id. The evicted
/// id stays a 404 with a JSON error rather than a broken image.
#[tokio::test]
async fn five_screen_captures_keep_four_and_evict_the_first() {
    let fixture = Fixture::new("activity-shot-eviction");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x59)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let mut shots = Vec::new();
    for capture in 0..5u64 {
        let from = seen.len();
        let app = fixture.app();
        let request = post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": &device_id,
                "request": {
                    "jsonrpc": "2.0",
                    "id": 10 + capture,
                    "method": "tools/call",
                    "params": { "name": "screen.capture", "arguments": {} },
                },
            }),
        );
        let call = tokio::spawn(async move { send(app, request).await });

        let frame = next_json(&mut device).await;
        answer(&mut device, &frame, screen_capture_result(10 + capture)).await;
        let (status, _) = call.await.expect("the call finished");
        assert_eq!(status, StatusCode::OK);

        read_until_after(&mut socket, &mut seen, "\"shot\"", from).await;
        shots.push(last_shot(&seen).unwrap_or_else(|| panic!("capture {capture}: {seen}")));
    }
    assert_eq!(shots.len(), 5);

    let (evicted, body) = send(fixture.app(), get(&shots[0], Some(&session))).await;
    assert_eq!(
        evicted,
        StatusCode::NOT_FOUND,
        "the first frame was evicted"
    );
    assert!(
        body.get("error").and_then(Value::as_str).is_some(),
        "an evicted id is a JSON error, never a broken image: {body}"
    );
    for shot in &shots[1..] {
        let (status, _, bytes) = send_bytes(fixture.app(), get(shot, Some(&session))).await;
        assert_eq!(status, StatusCode::OK, "{shot}");
        assert_eq!(bytes, one_pixel_png(), "{shot}");
    }
}

/// A device refusal is HTTP 200 with a JSON-RPC error body, so the status alone would make a refused
/// call look green. The live event carries the device's own reason and says it was not a success.
#[tokio::test]
async fn a_device_refusal_reaches_the_stream_as_a_failure_with_its_reason() {
    let fixture = Fixture::new("activity-refusal");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x57)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let app = fixture.app();
    let call = tokio::spawn(async move {
        send(
            app,
            post_json_bearer(
                "/mcp",
                &session,
                json!({
                    "device_id": device_id,
                    "request": {
                        "jsonrpc": "2.0",
                        "id": 8,
                        "method": "tools/call",
                        "params": { "name": "files.read", "arguments": { "path": "notes.txt" } },
                    },
                }),
            ),
        )
        .await
    });

    let frame = next_json(&mut device).await;
    answer_error(
        &mut device,
        &frame,
        json!({
            "jsonrpc": "2.0",
            "id": 8,
            "error": { "code": -32001, "message": "tool not permitted by grant" }
        }),
    )
    .await;
    let (status, _) = call.await.expect("the call finished");
    assert_eq!(status, StatusCode::OK, "a JSON-RPC error stays HTTP 200");

    read_until(&mut socket, &mut seen, "\"ok\":false").await;
    assert!(
        seen.contains("\"ok\":false"),
        "the refusal is a failure: {seen}"
    );
    assert!(
        seen.contains("not permitted"),
        "the device's own reason reaches the page: {seen}"
    );
    assert!(
        seen.contains("\"live\":true"),
        "a proxied call is a live event, not an audit row: {seen}"
    );
}

// ---- the release installer the console was given ---------------------------------------------

/// The bytes a test installer carries: not JSON, so a route that parsed them would fail loudly.
const INSTALLER_BYTES: &[u8] = b"MZ\x90\x00summrise setup fixture";

/// Place one installer in the fixture's data directory, exactly where the deployment puts it.
fn write_installer(data: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let directory = data.join("installer");
    fs::create_dir_all(&directory).expect("the installer directory is creatable");
    let path = directory.join(name);
    fs::write(&path, bytes).expect("the fixture installer is written");
    path
}

/// Set a fixture's modification time. The selection rule is the newest mtime, and a test that
/// depended on the filesystem clock ticking between two writes would be a race.
fn set_modified(path: &Path, seconds: u64) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("the fixture opens for its mtime");
    file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)))
        .expect("the fixture's mtime is settable");
}

/// `/installer` states the file, its version from the filename and the hash of the bytes it would
/// serve; `/installer/download` serves exactly those bytes, as an attachment, behind the operator's
/// session and under the console's `no-store`.
#[tokio::test]
async fn the_installer_routes_report_and_serve_the_file_the_console_was_given() {
    let fixture = Fixture::new("installer-facts");
    let session = fixture.authenticate().await;
    write_installer(
        &fixture.config.data,
        "SummriseSetup-0.3.9.exe",
        INSTALLER_BYTES,
    );

    let (status, headers, body) =
        send_with_headers(fixture.app(), get("/installer", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the facts: {body}");
    assert_eq!(body["available"], json!(true), "{body}");
    assert_eq!(body["filename"], json!("SummriseSetup-0.3.9.exe"));
    assert_eq!(
        body["version"],
        json!("0.3.9"),
        "the version is the filename's, never the bytes'"
    );
    assert_eq!(body["size_bytes"], json!(INSTALLER_BYTES.len()));
    let digest = Sha256::digest(INSTALLER_BYTES);
    assert_eq!(
        body["sha256"],
        json!(hex(&digest)),
        "the hash is over the bytes the download serves"
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "an installer's facts are as fresh as the directory"
    );

    let (status, headers, bytes) =
        send_bytes(fixture.app(), get("/installer/download", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, INSTALLER_BYTES, "the download is the exact file");
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()),
        Some("application/octet-stream")
    );
    assert_eq!(
        headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| value.to_str().ok()),
        Some("attachment; filename=\"SummriseSetup-0.3.9.exe\"")
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
    // One file was read twice: the facts and the bytes describe the same answer.
    assert_eq!(body["size_bytes"], json!(bytes.len()));
}

/// No installer directory is the normal state of a console whose deployment has not staged one:
/// the facts say so and the download is a JSON 404, never a 500 or an empty file.
#[tokio::test]
async fn with_no_installer_the_routes_say_so_instead_of_failing() {
    let fixture = Fixture::new("installer-missing");
    let session = fixture.authenticate().await;

    let (status, _, body) =
        send_with_headers(fixture.app(), get("/installer", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({ "available": false }));

    let (status, headers, body) =
        send_with_headers(fixture.app(), get("/installer/download", Some(&session))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body, json!({ "error": "no_installer" }));
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "a refusal is never what a browser shows after the operator signs in"
    );
}

/// Two staged releases are one answer: the newest modification time wins, even when its filename
/// would sort or compare older, and the download serves that same file.
#[tokio::test]
async fn the_newest_installer_by_mtime_is_the_one_both_routes_answer_with() {
    let fixture = Fixture::new("installer-newest");
    let session = fixture.authenticate().await;
    let older = write_installer(
        &fixture.config.data,
        "SummriseSetup-9.9.9.exe",
        b"the older release",
    );
    let newer = write_installer(
        &fixture.config.data,
        "SummriseSetup-0.0.1.exe",
        b"the newer release",
    );
    set_modified(&older, 1_000);
    set_modified(&newer, 2_000);

    let (status, _, body) =
        send_with_headers(fixture.app(), get("/installer", Some(&session))).await;
    assert_eq!(status, StatusCode::OK, "the facts: {body}");
    assert_eq!(body["filename"], json!("SummriseSetup-0.0.1.exe"));
    assert_eq!(body["version"], json!("0.0.1"));
    assert_eq!(body["size_bytes"], json!(b"the newer release".len()));

    let (status, _, bytes) =
        send_bytes(fixture.app(), get("/installer/download", Some(&session))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(bytes, b"the newer release");
}

/// Both routes are the operator's: an unauthenticated read of either gets no facts and no bytes.
#[tokio::test]
async fn the_installer_routes_need_the_operator_session() {
    let fixture = Fixture::new("installer-auth");
    write_installer(
        &fixture.config.data,
        "SummriseSetup-0.3.9.exe",
        INSTALLER_BYTES,
    );

    let (status, _, body) = send_with_headers(fixture.app(), get("/installer", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], json!("unauthorized"));

    let (status, _, _) = send_bytes(fixture.app(), get("/installer/download", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

// ---- the console's context transaction and every forwarded call (round 22, task 5) ---------------

/// One page call over the operator's own `/mcp` door: no grant, so it is the console's own action.
async fn page_call(
    fixture: &Fixture,
    session: &str,
    device_id: &str,
    request: Value,
) -> (StatusCode, Value) {
    send(
        fixture.app(),
        post_json_bearer(
            "/mcp",
            session,
            json!({ "device_id": device_id, "request": request }),
        ),
    )
    .await
}

fn tools_call(id: u64, name: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    })
}

/// **ONE SESSION, ONE TRANSACTION.** A person typing in a terminal: the console opens one
/// session-bound `by: console` transaction for that session, tags every write and the close with it,
/// and commits it when the close succeeds. The device sees exactly one begin.
#[tokio::test]
async fn terminal_close_on_an_old_device_commits_the_session_transaction() {
    let fixture = Fixture::new("txn-one-console-session");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa4)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let (begin, purpose) = expect_begin(&mut device).await;
        assert_eq!(
            begin["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "a session-bound transaction names its session: {begin}"
        );
        assert!(
            purpose.contains("session-1"),
            "the purpose says which session this is: {purpose}"
        );
        answer_begin(&mut device, &begin, "txn-1").await;

        let first = expect_call(&mut device, "terminal.write").await;
        assert_eq!(frame_txn(&first), Some("txn-1"), "{first}");
        answer_tool(
            &mut device,
            &first,
            json!({ "id": "session-1", "written": 8 }),
        )
        .await;

        let second = expect_call(&mut device, "terminal.write").await;
        assert_eq!(
            frame_txn(&second),
            Some("txn-1"),
            "a second write rides the same transaction, never a second begin: {second}"
        );
        answer_tool(
            &mut device,
            &second,
            json!({ "id": "session-1", "written": 8 }),
        )
        .await;

        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(frame_txn(&close), Some("txn-1"), "{close}");
        answer_tool(&mut device, &close, json!({ "id": "session-1" })).await;

        let commit = expect_call(&mut device, "txn.commit").await;
        assert_eq!(
            frame_arguments(&commit)["txn"],
            json!("txn-1"),
            "closing the session commits the transaction it ran under: {commit}"
        );
        answer_tool(
            &mut device,
            &commit,
            json!({ "txn": "txn-1", "state": "committed" }),
        )
        .await;
    };

    let page = async {
        for (id, data) in [(1u64, "echo one\n"), (2, "echo two\n")] {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "terminal.write",
                    json!({ "id": "session-1", "data": data }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "write {id}: {body}");
        }
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(3, "terminal.close", json!({ "id": "session-1" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "close: {body}");
    };

    tokio::join!(page, device_side);
}

/// A new device has already aborted the session transaction when it answers `terminal.close`.
/// The console forgets that cached id without committing an ended record, and the next call for the
/// same session begins a fresh transaction.
#[tokio::test]
async fn terminal_close_on_a_new_device_forgets_the_aborted_session_transaction() {
    let fixture = Fixture::new("txn-terminal-close-new-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa7)).await;
    let session = fixture.authenticate().await;

    let page = async {
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(1, "terminal.close", json!({ "id": "session-1" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "close: {body}");
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                2,
                "terminal.write",
                json!({ "id": "session-1", "data": "again" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "next write: {body}");
    };

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(frame_txn(&close), Some("txn-1"), "{close}");
        answer_tool(
            &mut device,
            &close,
            json!({ "closed": true, "txn_aborted": "txn-1" }),
        )
        .await;
        let next = expect_begin(&mut device).await;
        assert_eq!(
            next.0["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "the next call opens a fresh transaction for the same session: {next:?}"
        );
        answer_begin(&mut device, &next.0, "txn-2").await;
        let write = expect_call(&mut device, "terminal.write").await;
        assert_eq!(frame_txn(&write), Some("txn-2"), "{write}");
        answer_tool(
            &mut device,
            &write,
            json!({ "id": "session-1", "written": 5 }),
        )
        .await;
    };

    tokio::join!(page, device_side);
}

/// `txn_aborted: null` still carries the new-device cleanup fact. The console forgets the cached
/// session transaction without committing it, and the next call opens a fresh transaction.
#[tokio::test]
async fn terminal_close_with_null_txn_aborted_still_forgets_the_cached_transaction() {
    let fixture = Fixture::new("txn-terminal-close-null-abort");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa8)).await;
    let session = fixture.authenticate().await;

    let page = async {
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(1, "terminal.close", json!({ "id": "session-1" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "close: {body}");
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                2,
                "terminal.write",
                json!({ "id": "session-1", "data": "again" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "next write: {body}");
    };

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let close = expect_call(&mut device, "terminal.close").await;
        assert_eq!(frame_txn(&close), Some("txn-1"), "{close}");
        answer_tool(
            &mut device,
            &close,
            json!({ "closed": true, "txn_aborted": null }),
        )
        .await;
        let next = expect_begin(&mut device).await;
        assert_eq!(
            next.0["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "the null cleanup fact still clears the old cache: {next:?}"
        );
        answer_begin(&mut device, &next.0, "txn-2").await;
        let write = expect_call(&mut device, "terminal.write").await;
        assert_eq!(frame_txn(&write), Some("txn-2"), "{write}");
        answer_tool(
            &mut device,
            &write,
            json!({ "id": "session-1", "written": 5 }),
        )
        .await;
    };

    tokio::join!(page, device_side);
}

/// A second call on the same session never opens a second transaction: the working record is the
/// session's, and replacing it would invent a boundary the person never made.
#[tokio::test]
async fn a_second_begin_is_never_sent_for_one_session() {
    let fixture = Fixture::new("txn-no-second-begin");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa5)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        for index in 0..3 {
            let call = expect_call(&mut device, "terminal.write").await;
            assert_eq!(frame_txn(&call), Some("txn-1"), "write {index}: {call}");
            answer_tool(
                &mut device,
                &call,
                json!({ "id": "session-1", "written": 1 }),
            )
            .await;
        }
    };

    let page = async {
        for id in 0..3u64 {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "terminal.write",
                    json!({ "id": "session-1", "data": "x" }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "write {id}: {body}");
        }
    };

    tokio::join!(page, device_side);
}

/// The terminal's stream is a `terminal.read` like any other: it carries the session's transaction,
/// so the device admits the parked read the page opened before anyone typed.
#[tokio::test]
async fn the_terminal_stream_and_poll_carry_the_session_transaction() {
    let fixture = Fixture::new("txn-stream-poll");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa6)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let auth = bearer(&session);
    let stream = raw_get(&server, &path, &auth, "txn-stream");

    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        assert_eq!(
            begin["mcp"]["params"]["arguments"]["session"],
            json!("session-1"),
            "the stream's transaction is the session's: {begin}"
        );
        answer_begin(&mut device, &begin, "txn-1").await;
        let read = expect_call(&mut device, "terminal.read").await;
        assert_eq!(
            frame_txn(&read),
            Some("txn-1"),
            "the parked read carries the session transaction: {read}"
        );
        answer_tool(
            &mut device,
            &read,
            json!({ "data": "txn-stream", "cursor": 10, "alive": true }),
        )
        .await;
        // Leave the next read parked: a quiet session is not an error.
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
    };

    let (body, ()) = tokio::join!(stream, device_side);
    assert!(body.contains("txn-stream"), "{body}");
}

/// New devices exempt journal diagnostics, so consecutive page reads neither open nor reuse a
/// console-owned device transaction.
#[tokio::test]
async fn the_journal_reads_are_untagged_and_cache_no_device_transaction() {
    let fixture = Fixture::new("txn-journal-untagged");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa7)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let join = expect_call(&mut device, "journal.get").await;
        assert_eq!(frame_txn(&join), None, "the join is untagged: {join}");
        answer_tool(
            &mut device,
            &join,
            json!({
                "traces": ["a"],
                "missing": [],
                "journal": true,
                "bounded": false,
                "oldest_seq": 1,
                "last_seq": 2,
            }),
        )
        .await;

        let read = expect_call(&mut device, "journal.read").await;
        assert_eq!(
            frame_txn(&read),
            None,
            "the next read neither carries nor opens a cached transaction: {read}"
        );
        answer_tool(
            &mut device,
            &read,
            json!({
                "journal": true,
                "oldest_seq": 1,
                "last_seq": 2,
                "rows": [],
                "more": false,
            }),
        )
        .await;
        assert!(
            tokio::time::timeout(Duration::from_millis(100), next_json_raw(&mut device))
                .await
                .is_err(),
            "the reads leave no transaction begin or commit behind"
        );
    };

    let page = async {
        let (status, body) = send(
            fixture.app(),
            get(
                &format!("/audit/join?device={device_id}&traces=a"),
                Some(&session),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "join: {body}");
        assert_eq!(body["joined"], json!(["a"]), "{body}");

        let (status, body) = send(
            fixture.app(),
            get(&format!("/journal/read?device={device_id}"), Some(&session)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "window: {body}");
        assert_eq!(body["journal"], json!(true), "{body}");
    };

    tokio::join!(page, device_side);
}

/// An older device still requires a transaction for journal reads. Only that explicit refusal opens
/// the console's existing tagged fallback; the first probe remains untagged.
#[tokio::test]
async fn an_old_device_journal_read_falls_back_to_a_tagged_retry() {
    let fixture = Fixture::new("txn-journal-old-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        present_device(&fixture, &server, &signing_key(0xa8)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        let untagged = expect_call(&mut device, "journal.read").await;
        assert_eq!(frame_txn(&untagged), None, "probe first: {untagged}");
        answer_refused(
            &mut device,
            &untagged,
            "journal.read: txn_required: this call needs a working transaction",
        )
        .await;

        let (begin, _purpose) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-old-device").await;
        let tagged = expect_call(&mut device, "journal.read").await;
        assert_eq!(
            frame_txn(&tagged),
            Some("txn-old-device"),
            "only txn_required activates the old-device fallback: {tagged}"
        );
        answer_tool(
            &mut device,
            &tagged,
            journal_read_answer(1, 2, json!([]), false),
        )
        .await;
    };

    let page = send(
        fixture.app(),
        get(&format!("/journal/read?device={device_id}"), Some(&session)),
    );
    let ((status, body), ()) = tokio::join!(page, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["journal"], json!(true), "{body}");
}

/// A page call that names no session — Files, Browser, Monitor, Plugins, Forward — rides the one
/// device-scope transaction the console opened for that machine. One begin, five calls.
#[tokio::test]
async fn a_session_less_page_call_rides_the_device_scope_transaction() {
    let fixture = Fixture::new("txn-device-scope");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa8)).await;
    let session = fixture.authenticate().await;
    let short = &device_id[..12];

    let tools = [
        (
            "files.write",
            json!({ "path": "notes.txt", "content": "hi" }),
        ),
        ("browser.open", json!({ "url": "https://example.test" })),
        (
            "monitor.add",
            json!({ "host": "example.test", "port": 443, "kind": "tcp", "interval_ms": 5000 }),
        ),
        ("plugins.logs", json!({ "namespace": "hello" })),
        (
            "forward.add",
            json!({
                "name": "a-rule",
                "listen": "127.0.0.1:9000",
                "target": "127.0.0.1:9001",
                "via": "user@example.test:22",
                "auth": { "kind": "key", "path": "/tmp/key" },
            }),
        ),
    ];

    let device_side = async {
        let (begin, purpose) = expect_begin(&mut device).await;
        assert_eq!(
            purpose,
            format!("your console on {short}…"),
            "the console names the machine it is acting on"
        );
        answer_begin(&mut device, &begin, "txn-1").await;
        for (index, (tool, _)) in tools.iter().enumerate() {
            let call = expect_call(&mut device, tool).await;
            assert_eq!(
                frame_txn(&call),
                Some("txn-1"),
                "{tool} ({index}) rides the device-scope transaction: {call}"
            );
            answer_tool(&mut device, &call, json!({ "ok": true })).await;
        }
    };

    let page = async {
        for (index, (tool, arguments)) in tools.iter().enumerate() {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(index as u64, tool, arguments.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{tool}: {body}");
        }
    };

    tokio::join!(page, device_side);
}

/// **NO PTY IS CREATED TO SATISFY THE GATE.** A Files-only visit never calls `terminal.create`; the
/// session list the page reads is the machine's own, unchanged by the console's bookkeeping.
#[tokio::test]
async fn no_pty_is_created_for_the_gate() {
    let fixture = Fixture::new("txn-no-pty");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xa9)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        // The page's session list: an exempt read, so it is never tagged and opens nothing.
        let list = expect_call(&mut device, "terminal.list").await;
        assert_eq!(
            frame_arguments(&list).get("txn"),
            None,
            "the read-only catalogue is exempt: {list}"
        );
        answer_tool(&mut device, &list, json!({ "sessions": [] })).await;

        // The Files write opens the device transaction on demand — not a PTY.
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let write = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&write), Some("txn-1"), "{write}");
        answer_tool(
            &mut device,
            &write,
            json!({ "path": "notes.txt", "bytes": 2 }),
        )
        .await;

        // Nothing a gate needed may look like a session: no create, no read.
        let _ = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
    };

    let page = async {
        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(1, "terminal.list", json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let listed: Value = serde_json::from_str(
            body["result"]["content"][0]["text"]
                .as_str()
                .expect("the device's list text"),
        )
        .expect("the list is JSON");
        assert_eq!(
            listed["sessions"],
            json!([]),
            "the machine's own list: {body}"
        );

        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                2,
                "files.write",
                json!({ "path": "notes.txt", "content": "hi" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    };

    tokio::join!(page, device_side);
}

/// A client token's call is the device's gate to meet, never the console's: the console forwards it
/// untouched, with no begin of its own. The console holds no authority to open work for a token.
#[tokio::test]
async fn the_console_never_auto_opens_for_a_client_token() {
    let fixture = Fixture::new("txn-client-token");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb0)).await;
    let session = fixture.authenticate().await;
    let (status, created) = fixture
        .create_token(&session, &device_id, "a client", &["files.write"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let plaintext = created["token"].as_str().expect("the secret").to_owned();

    let request = tools_call(
        31,
        "files.write",
        json!({ "path": "token.txt", "content": "hi" }),
    );
    let device_side = async {
        let frame = next_json_raw(&mut device).await;
        assert_eq!(
            frame_tool(&frame),
            Some("files.write"),
            "a token's call is never preceded by the console's begin: {frame}"
        );
        assert_eq!(
            frame_arguments(&frame).get("txn"),
            None,
            "the console adds no transaction to a client's call: {frame}"
        );
        answer_tool(&mut device, &frame, json!({ "path": "token.txt" })).await;
    };

    let call = send(
        fixture.app(),
        post_token(&device_id, &plaintext, request.clone()),
    );
    let ((status, body), ()) = tokio::join!(call, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["result"]["isError"],
        json!(false),
        "the device's answer crosses unchanged: {body}"
    );
}

/// The exempt and bootstrap tools are read from the registry table, never tagged: `terminal.create`
/// is what makes a transaction possible, and the catalogue, the goal and the transaction tools need
/// none. No begin is sent for any of them.
#[tokio::test]
async fn an_exempt_or_bootstrap_tool_is_not_tagged() {
    let fixture = Fixture::new("txn-exempt");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb1)).await;
    let session = fixture.authenticate().await;

    let script = [
        (
            "terminal.create",
            json!({ "kind": "pty" }),
            json!({ "id": "session-1", "kind": "pty" }),
        ),
        ("terminal.list", json!({}), json!({ "sessions": [] })),
        (
            "txn.begin",
            json!({ "purpose": "the page's own claim" }),
            json!({ "txn": "txn-9", "started_at_ms": 1 }),
        ),
        (
            "terminal.goal",
            json!({ "id": "session-1", "action": "clear" }),
            json!({ "id": "session-1", "goal": null }),
        ),
    ];

    let device_side = async {
        for (index, (tool, _, answer_body)) in script.iter().enumerate() {
            let frame = next_json_raw(&mut device).await;
            if frame_tool(&frame) == Some("txn.begin") && *tool != "txn.begin" {
                panic!("{tool} must not be preceded by a begin: {frame}");
            }
            assert_eq!(frame_tool(&frame), Some(*tool), "{tool}: {frame}");
            assert_eq!(
                frame_arguments(&frame).get("txn"),
                None,
                "{tool} ({index}) is not tagged: {frame}"
            );
            answer_tool(&mut device, &frame, answer_body.clone()).await;
        }
    };

    let page = async {
        for (index, (tool, arguments, _)) in script.iter().enumerate() {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(index as u64, tool, arguments.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{tool}: {body}");
        }
    };

    tokio::join!(page, device_side);
}

/// A device older than the transaction tools gets no tag and is never called a liar for it: the
/// console asks once, reads the device's own "no such tool", and forwards the call untouched. The
/// page's record says nothing rather than inventing a transaction — "not recorded", not a fiction.
#[tokio::test]
async fn a_device_without_txn_tools_gets_no_tag_and_says_not_recorded() {
    let fixture = Fixture::new("txn-old-device");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb2)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        // The one probe: an old build does not offer `txn.begin`, and says so as an unknown tool.
        let probe = next_json_raw(&mut device).await;
        assert_eq!(frame_tool(&probe), Some("txn.begin"), "{probe}");
        answer_error(
            &mut device,
            &probe,
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32602, "message": "unknown tool: txn.begin" },
            }),
        )
        .await;

        let first = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_arguments(&first).get("txn"),
            None,
            "an old device is forwarded untagged: {first}"
        );
        answer_tool(&mut device, &first, json!({ "path": "notes.txt" })).await;

        // The device said it once; the console does not ask again.
        let second = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_arguments(&second).get("txn"),
            None,
            "no second probe, no invented tag: {second}"
        );
        answer_tool(&mut device, &second, json!({ "path": "notes.txt" })).await;
    };

    let page = async {
        for id in [1u64, 2] {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "files.write",
                    json!({ "path": "notes.txt", "content": "hi" }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
    };

    tokio::join!(page, device_side);

    // The console's own record does not claim a transaction it never had.
    let lines = audit_lines(&fixture);
    let calls: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == json!("files.write"))
        .collect();
    assert_eq!(calls.len(), 2, "{lines:?}");
    for line in calls {
        assert!(
            line.get("txn").is_none(),
            "a device that records no transaction leaves the console's row unrecorded: {line}"
        );
    }
}

/// A cached transaction the device no longer holds is re-begun **once** and the call retried once;
/// if the retry is refused too, the device's own sentence is what the caller reads.
#[tokio::test]
async fn a_refused_cached_txn_re_begins_once() {
    let fixture = Fixture::new("txn-rebegin-once");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb3)).await;
    let session = fixture.authenticate().await;

    let device_side = async {
        // First call: the console opens txn-1 and the call succeeds.
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let first = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&first), Some("txn-1"), "{first}");
        answer_tool(&mut device, &first, json!({ "path": "one.txt" })).await;

        // Second call: the device restarted and no longer holds txn-1.
        let stale = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&stale), Some("txn-1"), "{stale}");
        answer_refused(
            &mut device,
            &stale,
            "files.write: txn_unknown: no transaction with that id is open on this device",
        )
        .await;

        // Exactly one re-begin, then the same call retried under the new id.
        let (rebegun, _) = expect_begin(&mut device).await;
        assert_eq!(
            rebegun["mcp"]["params"]["arguments"].get("session"),
            None,
            "the replacement is the same scope: {rebegun}"
        );
        answer_begin(&mut device, &rebegun, "txn-2").await;
        let retried = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_txn(&retried),
            Some("txn-2"),
            "the retry rides the transaction the device just minted: {retried}"
        );
        answer_tool(&mut device, &retried, json!({ "path": "two.txt" })).await;

        // Third call: the device is gone again, and refuses the retry too. The console stops after
        // one re-begin and hands the device's sentence to the caller.
        let stale_again = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&stale_again), Some("txn-2"), "{stale_again}");
        answer_refused(
            &mut device,
            &stale_again,
            "files.write: txn_unknown: no transaction with that id is open on this device",
        )
        .await;
        let (last_begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &last_begin, "txn-3").await;
        let last = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&last), Some("txn-3"), "{last}");
        answer_refused(
            &mut device,
            &last,
            "files.write: txn_unknown: no transaction with that id is open on this device",
        )
        .await;

        // No fourth begin: the refusal is surfaced, not retried forever.
        let extra = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
        assert!(
            extra.is_err(),
            "the console re-begins once and then stops: {extra:?}"
        );
    };

    let page = async {
        for id in [1u64, 2] {
            let (status, body) = page_call(
                &fixture,
                &session,
                &device_id,
                tools_call(
                    id,
                    "files.write",
                    json!({ "path": "one.txt", "content": "hi" }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "call {id}: {body}");
        }

        let (status, body) = page_call(
            &fixture,
            &session,
            &device_id,
            tools_call(
                3,
                "files.write",
                json!({ "path": "two.txt", "content": "hi" }),
            ),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the device's refusal is the answer: {body}"
        );
        assert_eq!(body["result"]["isError"], json!(true), "{body}");
        let text = body["result"]["content"][0]["text"]
            .as_str()
            .expect("the device's sentence");
        assert!(
            text.contains("txn_unknown"),
            "the sentence is the device's: {text}"
        );
    };

    tokio::join!(page, device_side);
}

/// A transaction's own row carries what only its answer knows: the begin's minted id, and the end's
/// receipt. Without them a begin is an orphan row and the calls under it have no purpose.
#[tokio::test]
async fn a_proxied_transaction_begin_carries_its_id_and_a_commit_its_receipt() {
    let fixture = Fixture::new("txn-row-fields");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0xb4)).await;
    let session = fixture.authenticate().await;

    let mut socket = open_events(&server, &session).await;
    let mut seen = String::new();
    read_until(&mut socket, &mut seen, "event: snapshot").await;

    let begin = tokio::spawn({
        let app = fixture.app();
        let session = session.clone();
        let device_id = device_id.clone();
        async move {
            send(
                app,
                post_json_bearer(
                    "/mcp",
                    &session,
                    json!({
                        "device_id": device_id,
                        "request": tools_call(1, "txn.begin", json!({ "purpose": "verify the suite" })),
                    }),
                ),
            )
            .await
        }
    });
    let frame = expect_call(&mut device, "txn.begin").await;
    assert_eq!(
        frame_arguments(&frame).get("txn"),
        None,
        "the begin is the record's own tool, never tagged: {frame}"
    );
    answer_tool(
        &mut device,
        &frame,
        json!({ "txn": "txn-7", "started_at_ms": 1, "goal_at_start": Value::Null }),
    )
    .await;
    let (status, body) = begin.await.expect("the begin finished");
    assert_eq!(status, StatusCode::OK, "{body}");

    // The begin's row carries the id its answer minted — not an unknown, purpose-less row.
    let from = seen.len();
    read_until_after(&mut socket, &mut seen, "txn.begin", from).await;
    assert!(
        seen.contains("\"txn\":\"txn-7\""),
        "the begin row carries its own id: {seen}"
    );
    assert!(
        seen.contains("\"purpose\":\"verify the suite\""),
        "the begin row carries its purpose: {seen}"
    );

    let commit = tokio::spawn({
        let app = fixture.app();
        let session = session.clone();
        let device_id = device_id.clone();
        async move {
            send(
                app,
                post_json_bearer(
                    "/mcp",
                    &session,
                    json!({
                        "device_id": device_id,
                        "request": tools_call(2, "txn.commit", json!({ "txn": "txn-7" })),
                    }),
                ),
            )
            .await
        }
    });
    let frame = expect_call(&mut device, "txn.commit").await;
    answer_tool(
        &mut device,
        &frame,
        json!({
            "txn": "txn-7",
            "state": "committed",
            "purpose": "verify the suite",
            "observed": { "calls": 1, "failures": 0, "refusals": 0, "duration_ms": 5 },
        }),
    )
    .await;
    let (status, body) = commit.await.expect("the commit finished");
    assert_eq!(status, StatusCode::OK, "{body}");

    let from = seen.len();
    read_until_after(&mut socket, &mut seen, "receipt", from).await;
    assert!(
        seen.contains("\"state\":\"committed\""),
        "the end row carries the device's receipt: {seen}"
    );

    let lines = audit_lines(&fixture);
    let begin_line = lines
        .iter()
        .find(|line| line["tool"] == json!("txn.begin"))
        .expect("the begin's audit line");
    assert_eq!(
        begin_line["txn"],
        json!("txn-7"),
        "the console's row joins the transaction its answer minted: {begin_line}"
    );
    let commit_line = lines
        .iter()
        .find(|line| line["tool"] == json!("txn.commit"))
        .expect("the commit's audit line");
    assert_eq!(
        commit_line["txn"],
        json!("txn-7"),
        "the end row names the record it ends: {commit_line}"
    );
}

/// **A RESTARTED CONSOLE RECOVERS THE SLOT IT LEFT OPEN.** The device keeps the working device-scope
/// record of `console·operator` and names it in the refusal; when the purpose is the console's own,
/// the console adopts it and the calls continue the record instead of being locked out.
#[tokio::test]
async fn a_console_restart_adopts_the_open_context_transaction() {
    let fixture = Fixture::new("txn-restart-adopts");
    let (device_id, device_token) = fixture.register(&signing_key(0xb5)).await;
    let session = fixture.authenticate().await;

    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the first console's channel");
    let purpose = format!("your console on {}…", &device_id[..12]);

    let first = page_call(
        &fixture,
        &session,
        &device_id,
        tools_call(
            1,
            "files.write",
            json!({ "path": "one.txt", "content": "hi" }),
        ),
    );
    let device_side = async {
        let (begin, seen) = expect_begin(&mut device).await;
        assert_eq!(seen, purpose, "the first console names its own context");
        answer_begin(&mut device, &begin, "txn-1").await;
        let call = expect_call(&mut device, "files.write").await;
        assert_eq!(frame_txn(&call), Some("txn-1"), "{call}");
        answer_tool(&mut device, &call, json!({ "path": "one.txt" })).await;
    };
    let ((status, body), ()) = tokio::join!(first, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    // The console process is gone; the device kept `txn-1` working for the same holder.
    drop(server);
    drop(device);
    let restarted = fixture.restart();
    let server = TestServer::start(&restarted).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the restarted console's channel");

    let call = send(
        restarted.router(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": tools_call(2, "files.write", json!({ "path": "two.txt", "content": "hi" })),
            }),
        ),
    );
    let device_side = async {
        let (begin, seen) = expect_begin(&mut device).await;
        assert_eq!(
            seen, purpose,
            "the restarted console asks for the same context"
        );
        answer_already_open(&mut device, &begin, "txn-1", &purpose).await;

        let call = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_txn(&call),
            Some("txn-1"),
            "the restarted console adopts the record the device named: {call}"
        );
        answer_tool(&mut device, &call, json!({ "path": "two.txt" })).await;

        let extra = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
        assert!(
            extra.is_err(),
            "an adopted record is not aborted or begun again: {extra:?}"
        );
    };
    let ((status, body), ()) = tokio::join!(call, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A record left open with another purpose is ended once and replaced once: the console never
/// aborts in a loop and never claims a context it does not recognise.
#[tokio::test]
async fn a_console_restart_aborts_a_foreign_open_context_and_begins_once() {
    let fixture = Fixture::new("txn-restart-aborts");
    let (device_id, device_token) = fixture.register(&signing_key(0xb6)).await;
    let session = fixture.authenticate().await;

    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the first console's channel");
    let purpose = format!("your console on {}…", &device_id[..12]);

    let first = page_call(
        &fixture,
        &session,
        &device_id,
        tools_call(
            1,
            "files.write",
            json!({ "path": "one.txt", "content": "hi" }),
        ),
    );
    let device_side = async {
        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-1").await;
        let call = expect_call(&mut device, "files.write").await;
        answer_tool(&mut device, &call, json!({ "path": "one.txt" })).await;
    };
    let ((status, body), ()) = tokio::join!(first, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    drop(server);
    drop(device);
    let restarted = fixture.restart();
    let server = TestServer::start(&restarted).await;
    let mut device = open_channel(&server, &device_id, &device_token)
        .await
        .expect("the restarted console's channel");

    let call = send(
        restarted.router(),
        post_json_bearer(
            "/mcp",
            &session,
            json!({
                "device_id": device_id,
                "request": tools_call(2, "files.write", json!({ "path": "two.txt", "content": "hi" })),
            }),
        ),
    );
    let device_side = async {
        let (begin, seen) = expect_begin(&mut device).await;
        assert_eq!(seen, purpose);
        answer_already_open(
            &mut device,
            &begin,
            "txn-9",
            "a record from another context",
        )
        .await;

        let abort = expect_call(&mut device, "txn.abort").await;
        assert_eq!(
            frame_arguments(&abort)["txn"],
            json!("txn-9"),
            "the foreign record is ended by id: {abort}"
        );
        answer_tool(
            &mut device,
            &abort,
            json!({ "txn": "txn-9", "state": "aborted" }),
        )
        .await;

        let (begin, _) = expect_begin(&mut device).await;
        answer_begin(&mut device, &begin, "txn-10").await;
        let call = expect_call(&mut device, "files.write").await;
        assert_eq!(
            frame_txn(&call),
            Some("txn-10"),
            "the calls ride the record just begun: {call}"
        );
        answer_tool(&mut device, &call, json!({ "path": "two.txt" })).await;

        let extra = tokio::time::timeout(Duration::from_secs(1), next_json_raw(&mut device)).await;
        assert!(
            extra.is_err(),
            "one abort and one more begin, then the device's answer: {extra:?}"
        );
    };
    let ((status, body), ()) = tokio::join!(call, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// **ONE MACHINE'S SLOWNESS IS NOT ANOTHER MACHINE'S STALL.** The transaction book is per device:
/// the slow device holds its own begin unanswered, and the other device's forward still completes.
/// The test asserts order, not timing — the quick page returns and only then is the slow begin
/// answered; a global book would never reach that point.
#[tokio::test]
async fn a_slow_device_does_not_block_another_devices_forwarding() {
    let fixture = Fixture::new("txn-per-device-lock");
    let server = TestServer::start(&fixture.console).await;
    let (slow_id, slow_token) = fixture.register(&signing_key(0xb7)).await;
    let (quick_id, quick_token) = fixture.register(&signing_key(0xb8)).await;
    let session = fixture.authenticate().await;
    let mut slow = open_channel(&server, &slow_id, &slow_token)
        .await
        .expect("the slow device's channel");
    let mut quick = open_channel(&server, &quick_id, &quick_token)
        .await
        .expect("the quick device's channel");

    let (quick_page_done, wait_for_quick_page) = tokio::sync::oneshot::channel::<()>();

    let slow_side = async move {
        // The begin is read but deliberately left unanswered: this device is the one that is slow.
        let (begin, _) = expect_begin(&mut slow).await;
        wait_for_quick_page
            .await
            .expect("the other machine's page returns first");
        answer_begin(&mut slow, &begin, "txn-slow").await;
        let call = expect_call(&mut slow, "files.write").await;
        assert_eq!(frame_txn(&call), Some("txn-slow"), "{call}");
        answer_tool(&mut slow, &call, json!({ "path": "slow.txt" })).await;
    };

    let quick_side = async move {
        let (begin, _) = expect_begin(&mut quick).await;
        answer_begin(&mut quick, &begin, "txn-quick").await;
        let call = expect_call(&mut quick, "files.write").await;
        assert_eq!(frame_txn(&call), Some("txn-quick"), "{call}");
        answer_tool(&mut quick, &call, json!({ "path": "quick.txt" })).await;
    };

    let slow_page = page_call(
        &fixture,
        &session,
        &slow_id,
        tools_call(
            1,
            "files.write",
            json!({ "path": "slow.txt", "content": "hi" }),
        ),
    );
    let quick_page = async {
        let answer = page_call(
            &fixture,
            &session,
            &quick_id,
            tools_call(
                2,
                "files.write",
                json!({ "path": "quick.txt", "content": "hi" }),
            ),
        )
        .await;
        // Only after the quick machine's whole forward returned may the slow begin be answered;
        // a book that serialised the two would deadlock before this send.
        let _ = quick_page_done.send(());
        answer
    };

    let (slow_answer, quick_answer, (), ()) =
        tokio::join!(slow_page, quick_page, slow_side, quick_side);
    assert_eq!(quick_answer.0, StatusCode::OK, "{}", quick_answer.1);
    assert_eq!(slow_answer.0, StatusCode::OK, "{}", slow_answer.1);
}

// ---- C6 L2: the device-measured recovery gap ----------------------------------------------------

mod recovery_gap {
    use super::*;

    const GAP_41M_MS: u64 = 41 * MINUTE_MS;
    const GAP_2M_MS: u64 = 2 * MINUTE_MS;
    const THIRTY_DAYS_MS: u64 = 30 * DAY_MS;

    /// Replace the live channel and send the first host frame on it. The machine name is unique so a
    /// test can wait until this exact frame reached the registry before reading `/fleet`.
    async fn replace_with_frame(
        server: &TestServer,
        device_id: &str,
        token: &str,
        machine: &str,
        gap: Option<Value>,
    ) -> DeviceSocket {
        let mut socket = open_channel(server, device_id, token)
            .await
            .expect("the channel is replaced");
        let mut frame = json!({ "host": { "machine": machine, "caps": [] } });
        if let Some(gap) = gap {
            frame["channel_gap_ms"] = gap;
        }
        socket
            .send(WsMessage::Text(frame.to_string()))
            .await
            .expect("the host frame is sent");
        socket
    }

    /// `announce_host` runs after the gap has been claimed, so this host frame reaching the fleet is
    /// the point at which the row is settled — no sleep, no race with the socket task.
    async fn row_after_frame(app: Router, session: &str, device_id: &str, machine: &str) -> Value {
        for _ in 0..100 {
            let listed = fleet_row(app.clone(), session, device_id).await;
            if listed["host"]["machine"] == json!(machine) {
                return listed;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the host frame {machine} never reached the fleet");
    }

    /// The device's own measured gap is the absence when the console never wrote a close to pair:
    /// a join→join replacement leaves `outages_from` empty, and the wire field fills it.
    #[tokio::test]
    async fn a_device_gap_derives_an_absence_with_source_device() {
        let fixture = Fixture::new("recovery-gap-device");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb1)).await;
        let session = fixture.authenticate().await;
        let before = fleet_row(fixture.app(), &session, &device_id).await;
        assert!(before.get("last_outage").is_none(), "{before}");

        let back_at = fixture.now_ms();
        let _replacement = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-41m",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-41m").await;
        assert_eq!(
            listed.get("last_outage"),
            Some(&json!({
                "away_ms": GAP_41M_MS,
                "back_at_ms": back_at,
                "source": "device",
            })),
            "the device's own measured gap is the absence: {listed}"
        );

        // Derived, not durable: the record holds the two joins, and no gap row or field on disk.
        let boundaries: Vec<Value> = audit_lines(&fixture)
            .into_iter()
            .filter(|line| line["kind"] == json!("device"))
            .collect();
        assert_eq!(
            boundaries.len(),
            2,
            "two joins, no close and no gap row: {boundaries:?}"
        );
        for line in &boundaries {
            assert!(
                line.get("channel_gap_ms").is_none(),
                "the audit row shape is unchanged: {line}"
            );
        }
    }

    /// A frame-to-frame pair is an observed fact and outranks the device's report, even when the two
    /// disagree about how long the machine was away.
    #[tokio::test]
    async fn a_console_pair_wins_over_the_device_gap() {
        let fixture = Fixture::new("recovery-gap-precedence");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, device) =
            present_device(&fixture, &server, &signing_key(0xb2)).await;
        let session = fixture.authenticate().await;

        drop(device);
        wait_until_offline(fixture.app(), &session, &device_id).await;
        fixture.advance_ms(5 * MINUTE_MS);
        let back_at = fixture.now_ms();
        let _replacement = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-both",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-both").await;
        assert_eq!(
            listed["last_outage"]["away_ms"],
            json!(5 * MINUTE_MS),
            "the console's pair, not the device's 41 m: {listed}"
        );
        assert_eq!(
            listed["last_outage"]["back_at_ms"],
            json!(back_at),
            "{listed}"
        );
        assert_eq!(
            listed["last_outage"]["source"],
            json!("console"),
            "{listed}"
        );
    }

    /// Zero, negative, fractional, string, null, and stale (>30 d) gaps fabricate nothing; a real
    /// console pair in the same window still supplies the absence.
    #[tokio::test]
    async fn invalid_or_zero_gap_falls_through_to_pair_or_journal() {
        let fixture = Fixture::new("recovery-gap-invalid");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb3)).await;
        let session = fixture.authenticate().await;

        let mut sockets = Vec::new();
        for (index, gap) in [
            json!(0),
            json!(-1),
            json!(THIRTY_DAYS_MS + 1),
            json!("41m"),
            json!(Value::Null),
            json!(1.5),
        ]
        .into_iter()
        .enumerate()
        {
            let machine = format!("gap-invalid-{index}");
            sockets
                .push(replace_with_frame(&server, &device_id, &token, &machine, Some(gap)).await);
            let listed = row_after_frame(fixture.app(), &session, &device_id, &machine).await;
            assert!(
                listed.get("last_outage").is_none(),
                "an invalid gap invents no absence: {listed}"
            );
        }

        let left_at = START_MS + 1_000;
        let joined_at = left_at + 10 * MINUTE_MS;
        seed_audit_file(
            &fixture,
            "audit.jsonl",
            &[
                json!({
                    "ts_ms": left_at, "kind": "device", "device_id": device_id,
                    "status": 200, "tool": "device.left", "caller": "console",
                }),
                json!({
                    "ts_ms": joined_at, "kind": "device", "device_id": device_id,
                    "status": 200, "tool": "device.joined", "caller": "console",
                }),
            ],
        );
        let listed = fleet_row(fixture.app(), &session, &device_id).await;
        assert_eq!(
            listed["last_outage"]["source"],
            json!("console"),
            "the pair remains the fallback: {listed}"
        );
        drop(sockets);
    }

    /// A gap is a claim on one join generation: a later frame on the same socket cannot revise it.
    #[tokio::test]
    async fn a_gap_is_accepted_once_per_join_generation() {
        let fixture = Fixture::new("recovery-gap-once");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb4)).await;
        let session = fixture.authenticate().await;

        let mut socket = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-first",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-first").await;
        assert_eq!(
            listed["last_outage"]["away_ms"],
            json!(GAP_41M_MS),
            "{listed}"
        );

        socket
            .send(WsMessage::Text(
                json!({
                    "host": { "machine": "gap-second", "caps": [] },
                    "channel_gap_ms": GAP_2M_MS,
                })
                .to_string(),
            ))
            .await
            .expect("the second frame is sent");
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-second").await;
        assert_eq!(
            listed["last_outage"]["away_ms"],
            json!(GAP_41M_MS),
            "the first claim of this generation stands: {listed}"
        );
    }

    /// A claim belongs to the join that carried it; a later generation with no gap does not replay
    /// the earlier one's duration as its own absence.
    #[tokio::test]
    async fn a_stale_gap_is_not_replayed_on_a_later_frame() {
        let fixture = Fixture::new("recovery-gap-stale");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb5)).await;
        let session = fixture.authenticate().await;

        let _first = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-stale-first",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-stale-first").await;
        assert_eq!(listed["last_outage"]["source"], json!("device"), "{listed}");

        let _later = replace_with_frame(&server, &device_id, &token, "gap-stale-later", None).await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-stale-later").await;
        assert!(
            listed.get("last_outage").is_none(),
            "the new join has no gap of its own: {listed}"
        );
    }

    /// The API witness carries the source on both `/fleet` and the per-device device view, with a
    /// null absence when neither source exists — the shape L3 renders and L4 gates.
    #[tokio::test]
    async fn fleet_witness_carries_last_outage_source_device() {
        let fixture = Fixture::new("recovery-gap-witness");
        let server = TestServer::start(&fixture.console).await;
        let (device_id, token, _device) =
            present_device(&fixture, &server, &signing_key(0xb6)).await;
        let session = fixture.authenticate().await;
        let before = fleet_row(fixture.app(), &session, &device_id).await;
        assert!(before.get("last_outage").is_none(), "{before}");

        let _replacement = replace_with_frame(
            &server,
            &device_id,
            &token,
            "gap-witness",
            Some(json!(GAP_41M_MS)),
        )
        .await;
        let listed = row_after_frame(fixture.app(), &session, &device_id, "gap-witness").await;
        let outage = listed["last_outage"].clone();
        assert_eq!(
            outage.as_object().map(|entry| entry.len()),
            Some(3),
            "exactly away_ms, back_at_ms and source: {listed}"
        );
        assert_eq!(outage["source"], json!("device"), "{listed}");

        let (status, renamed) = send(
            fixture.app(),
            post_json_bearer(
                &format!("/fleet/{device_id}/name"),
                &session,
                json!({ "name": "recovery witness" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "rename: {renamed}");
        assert_eq!(renamed["last_outage"], outage, "{renamed}");
    }
}

// ---- the documented auth matrix --------------------------------------------------------------
//
// `docs/CONSOLE-ROUTES.md` is the map of this surface: 73 method+path pairs, each with one auth
// class. These tests read that table at compile time and drive every row, so a re-gated route or a
// new row without a probe is a red test instead of a doc that quietly stopped being true.

/// The console's route document, included at compile time: the matrix is the doc's own table, not
/// a copy that could drift from it.
const CONSOLE_ROUTES_DOC: &str = include_str!("../../../docs/CONSOLE-ROUTES.md");

/// A plausible value for a path parameter: the probe must reach the gate, not a path rejection.
const MATRIX_DEVICE: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// The auth class one documented row names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Door {
    Public,
    CredentialInBody,
    OneTimeCode,
    Operator,
    OperatorAdmin,
    OperatorRole,
    OperatorOps,
    OperatorTakeover,
    OperatorPage,
    DeviceToken,
    FleetToken,
    DeviceTokenOrGrant,
    Heartbeat,
    C1Mint,
}

impl Door {
    /// Read one `Auth` cell. Longer phrases are tested first (`device token or grant` contains
    /// `device token`), and a cell no door claims fails the test: a class the doc adds must be
    /// taught to this matrix, never skipped.
    fn from_cell(cell: &str) -> Option<Self> {
        if cell.contains("public") {
            Some(Door::Public)
        } else if cell.contains("C1 mint") {
            Some(Door::C1Mint)
        } else if cell.contains("credential in body") {
            Some(Door::CredentialInBody)
        } else if cell.contains("one-time code in query") {
            Some(Door::OneTimeCode)
        } else if cell.contains("heartbeat") {
            Some(Door::Heartbeat)
        } else if cell.contains("fleet token") {
            Some(Door::FleetToken)
        } else if cell.contains("device token or grant") {
            Some(Door::DeviceTokenOrGrant)
        } else if cell.contains("device token") {
            Some(Door::DeviceToken)
        } else if cell.contains("page gate") {
            Some(Door::OperatorPage)
        } else if cell.contains("ops view grant") {
            Some(Door::OperatorOps)
        } else if cell.contains("takeover") {
            Some(Door::OperatorTakeover)
        } else if cell.contains("operator role") {
            Some(Door::OperatorRole)
        } else if cell.contains("admin") {
            Some(Door::OperatorAdmin)
        } else if cell.contains("OperatorSession") {
            Some(Door::Operator)
        } else {
            None
        }
    }
}

/// One row of the doc's route tables.
struct DocRow {
    method: &'static str,
    path: String,
    door: Door,
}

impl DocRow {
    fn label(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    /// The template with every parameter filled in.
    fn uri(&self) -> String {
        self.path
            .split('/')
            .map(|segment| match segment {
                ":device" | ":id" => MATRIX_DEVICE,
                ":session" => "session-1",
                ":connection" => "connection-1",
                other => other,
            })
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// Every route row in the doc, in the order it is printed.
fn documented_route_rows() -> Vec<DocRow> {
    let mut rows = Vec::new();
    for line in CONSOLE_ROUTES_DOC.lines() {
        let line = line.trim();
        if !line.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        if cells.len() < 3 {
            continue;
        }
        let method = match cells[0] {
            "GET" => "GET",
            "POST" => "POST",
            "DELETE" => "DELETE",
            _ => continue,
        };
        let path = cells[1].trim_matches('`');
        assert!(path.starts_with('/'), "a route row names a path: {line}");
        let door = Door::from_cell(cells[2]).unwrap_or_else(|| {
            panic!("the doc names an auth class this matrix does not know: {line}")
        });
        rows.push(DocRow {
            method,
            path: path.to_owned(),
            door,
        });
    }
    rows
}

/// Whether a probe reads the answer body. An SSE answer never ends, so its row stops at the status.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyRead {
    Read,
    Drop,
}

struct Answer {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("the answer is JSON")
    }
}

async fn probe(app: Router, request: Request<Body>, read: BodyRead) -> Answer {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let body = match read {
        BodyRead::Read => axum::body::to_bytes(response.into_body(), BODY_LIMIT)
            .await
            .expect("the body is readable")
            .to_vec(),
        BodyRead::Drop => Vec::new(),
    };
    Answer {
        status,
        headers,
        body,
    }
}

fn matrix_request(
    method: &str,
    uri: &str,
    bearer: Option<&str>,
    body: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let payload = match body {
        Some(value) => {
            builder = builder
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ACCEPT, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    builder.body(payload).expect("the request builds")
}

// ---- the C1 mint's flag -----------------------------------------------------------------------
//
// `SUMMRISE_C1_ASSERTIONS` is process-wide and read once at console load. The tests below hold
// this lock for their whole fixture lifetime, so no two of them load a console under two values.
// (`workspace.rs` has its own lock for the same variable; test binaries are separate processes.)

static C1_ENV_LOCK: Mutex<()> = Mutex::new(());

struct C1Env {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Drop for C1Env {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_C1_ASSERTIONS");
    }
}

/// Set (or clear) the mint flag before a fixture loads; the guard restores it on drop.
fn c1_assertions(on: bool) -> C1Env {
    let lock = C1_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if on {
        std::env::set_var("SUMMRISE_C1_ASSERTIONS", "1");
    } else {
        std::env::remove_var("SUMMRISE_C1_ASSERTIONS");
    }
    C1Env { _lock: lock }
}

// ---- the Rust shell's flag --------------------------------------------------------------------
//
// `SUMMRISE_CONSOLE_RUST_PAGE` is process-wide and read once at console load, exactly like the
// mint flag above, so shell tests hold this lock for their whole fixture lifetime.

static SHELL_ENV_LOCK: Mutex<()> = Mutex::new(());

struct ShellEnv {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Drop for ShellEnv {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_CONSOLE_RUST_PAGE");
    }
}

/// Set (or clear) the shell flag before a fixture loads; the guard restores it on drop.
fn shell_flag(on: bool) -> ShellEnv {
    let lock = SHELL_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if on {
        std::env::set_var("SUMMRISE_CONSOLE_RUST_PAGE", "1");
    } else {
        std::env::remove_var("SUMMRISE_CONSOLE_RUST_PAGE");
    }
    ShellEnv { _lock: lock }
}

#[tokio::test]
async fn every_documented_route_enforces_its_documented_auth_class() {
    // The P3-5 routes are flag-gated at load; the matrix must prove them, not their 404 fallback.
    std::env::set_var("SUMMRISE_P3_PRINCIPALS", "1");
    // The C1 mint is flag-gated too; the flag-off half is the test right below.
    let _c1 = c1_assertions(true);
    // The Rust shell mounts only under its flag; the flag-off half is
    // `rust_shell_is_absent_when_its_flag_is_off` below.
    let _shell = shell_flag(true);
    let fixture = Fixture::new("route-auth-matrix");
    let session = fixture.authenticate().await;
    let rows = documented_route_rows();

    // The doc opens by saying how many pairs it describes; the table is the assertion.
    assert_eq!(rows.len(), 73, "the doc names 73 method+path pairs");
    let mut seen = std::collections::BTreeSet::new();
    for row in &rows {
        assert!(
            seen.insert((row.method, row.path.clone())),
            "duplicate row: {}",
            row.label()
        );
    }

    let mut unverified = Vec::new();
    for row in &rows {
        if let Some(reason) = exercise_documented_row(&fixture, &session, row).await {
            unverified.push(format!("{}: {reason}", row.label()));
        }
    }
    assert!(
        unverified.is_empty(),
        "UNVERIFIED rows are not done:\n{}",
        unverified.join("\n")
    );
}

/// The flag-off half of the C1 row: the doc still documents it, but the router mounts nothing.
///
/// The path is not merely a handler answering 404: it falls to the console's page-shaped
/// fallback, and a registered path would answer 405 to the wrong method and name its methods in
/// `Allow`. Both are asserted, so "absent" means absent from the router.
#[tokio::test]
async fn the_c1_mint_row_is_absent_when_its_flag_is_off() {
    let _c1 = c1_assertions(false);
    let fixture = Fixture::new("route-auth-matrix-c1-off");
    let row = documented_route_rows()
        .into_iter()
        .find(|row| row.door == Door::C1Mint)
        .expect("the doc names the C1 mint");
    for method in ["POST", "PUT"] {
        let reply = probe(
            fixture.app(),
            matrix_request(method, &row.uri(), None, None),
            BodyRead::Read,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::SEE_OTHER,
            "{} {method} is not a route",
            row.label()
        );
        assert_eq!(
            reply
                .headers
                .get(header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/#principal/assertion"),
            "{} {method} falls to the page fallback",
            row.label()
        );
        assert!(
            reply.headers.get(header::ALLOW).is_none(),
            "{} {method}: a registered path would name its methods",
            row.label()
        );
    }
}

/// Drive one documented row. Every branch asserts the class the doc names; a row that cannot be
/// exercised in-process returns the reason instead of passing silently.
async fn exercise_documented_row(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
) -> Option<&'static str> {
    let uri = row.uri();
    match row.door {
        Door::Public => verify_public(fixture, row, &uri).await,
        Door::CredentialInBody => verify_credential_in_body(fixture, row).await,
        Door::OneTimeCode => verify_one_time_code(fixture, row, &uri).await,
        Door::Operator
        | Door::OperatorAdmin
        | Door::OperatorOps
        | Door::OperatorTakeover
        | Door::OperatorPage
        | Door::Heartbeat => verify_operator(fixture, session, row, &uri).await,
        Door::OperatorRole => verify_operator_role(fixture, session, row, &uri).await,
        Door::DeviceToken => verify_device_token(fixture, session, row, &uri).await,
        Door::FleetToken | Door::DeviceTokenOrGrant => {
            verify_mcp_door(fixture, session, row, &uri).await
        }
        Door::C1Mint => verify_c1_mint(fixture, session, row, &uri).await,
    }
}

/// A public row answers without any credential, and answers the shape the doc promises.
async fn verify_public(fixture: &Fixture, row: &DocRow, uri: &str) -> Option<&'static str> {
    let reply = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, None),
        BodyRead::Read,
    )
    .await;
    match row.path.as_str() {
        "/next" => {
            // The doc said 302; the shim is `Redirect::to`, which is 303 See Other (the doc is
            // fixed with this evidence).
            assert_eq!(
                reply.status,
                StatusCode::SEE_OTHER,
                "{} goes home",
                row.label()
            );
            assert_eq!(
                reply
                    .headers
                    .get(header::LOCATION)
                    .and_then(|value| value.to_str().ok()),
                Some("/"),
                "{}",
                row.label()
            );
        }
        "/" | "/app" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            let page = String::from_utf8(reply.body).expect("the page is UTF-8");
            assert!(
                page.contains("id=\"root\""),
                "{} is the React workspace",
                row.label()
            );
        }
        "/favicon.ico" | "/assets/icon.png" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            assert_eq!(
                reply
                    .headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok()),
                Some("image/png"),
                "{}",
                row.label()
            );
            assert!(
                reply.body.starts_with(b"\x89PNG"),
                "{} is a PNG",
                row.label()
            );
            if row.path == "/assets/icon.png" {
                // The icon handler sets a day-long public cache, but the console-wide `no_store`
                // layer is the last word (the doc said `public, max-age=86400`; behavior wins).
                assert_eq!(
                    reply
                        .headers
                        .get(header::CACHE_CONTROL)
                        .and_then(|value| value.to_str().ok()),
                    Some("no-store"),
                    "the console-wide layer owns the icon's cache too"
                );
            }
        }
        "/health" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            let health = reply.json();
            for field in [
                "status",
                "devices",
                "online",
                "uptime_s",
                "access_configured",
                "max_queued_frames",
                "version",
            ] {
                assert!(
                    health.get(field).is_some(),
                    "/health names {field}: {health}"
                );
            }
        }
        "/session" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            let probe_body = reply.json();
            assert_eq!(
                probe_body["authenticated"],
                json!(false),
                "{} says who nobody is",
                row.label()
            );
            assert_eq!(probe_body["access"]["configured"], json!(false));
            assert_eq!(probe_body["access"]["header"], json!(false));
        }
        "/ops/health" => {
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            assert!(
                reply.json().is_object(),
                "{} is a JSON diagnostic",
                row.label()
            );
        }
        "/shell" => {
            // The signed-out shell: the token form, and nothing a session would know — no
            // csrf field exists before a session does (the signed-in half is the shell tests).
            assert_eq!(reply.status, StatusCode::OK, "{}", row.label());
            assert!(
                reply
                    .headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .is_some_and(|value| value.contains("text/html")),
                "{} is HTML",
                row.label()
            );
            let page = String::from_utf8(reply.body).expect("the shell is UTF-8");
            assert!(
                page.contains("<title>Summrise console</title>"),
                "{} is the shell document",
                row.label()
            );
            assert!(
                page.contains("name=\"token\""),
                "{} carries the sign-in form",
                row.label()
            );
            assert!(
                !page.contains("name=\"csrf\""),
                "{} names no csrf field while signed out",
                row.label()
            );
        }
        other => panic!("a public row with no probe: {other}"),
    }
    None
}

/// A credential-in-body row needs no session, but a bad body is refused, never accepted.
async fn verify_credential_in_body(fixture: &Fixture, row: &DocRow) -> Option<&'static str> {
    match row.path.as_str() {
        "/auth" => {
            let empty = probe(
                fixture.app(),
                matrix_request("POST", "/auth", None, Some(json!({}))),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                empty.status,
                StatusCode::UNAUTHORIZED,
                "{} refuses an empty credential",
                row.label()
            );
            let wrong = probe(
                fixture.app(),
                matrix_request(
                    "POST",
                    "/auth",
                    None,
                    Some(json!({ "token": "00".repeat(32) })),
                ),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                wrong.status,
                StatusCode::UNAUTHORIZED,
                "{} refuses a bad operator token",
                row.label()
            );
            assert_eq!(
                wrong.json()["error"],
                json!("unauthorized"),
                "{}",
                row.label()
            );
        }
        "/devices" => {
            // The body IS the credential: no session exists yet. An empty body is refused by the
            // shape, a well-shaped one by the signature, and a correctly signed one by the
            // one-time code. None of them mints a device.
            let key = signing_key(0x77);
            let empty = probe(
                fixture.app(),
                matrix_request("POST", "/devices", None, Some(json!({}))),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                empty.status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{} refuses an empty body",
                row.label()
            );

            let mut bad_signature = registration_body(&key, &"0".repeat(64), fixture.now_ms());
            bad_signature["signature"] = json!("00".repeat(64));
            let refused = probe(
                fixture.app(),
                matrix_request("POST", "/devices", None, Some(bad_signature)),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                refused.status,
                StatusCode::FORBIDDEN,
                "{} refuses a bad signature",
                row.label()
            );
            assert_eq!(
                refused.json()["error"],
                json!("bad_signature"),
                "{}",
                row.label()
            );

            let unknown_code = registration_body(&key, &"0".repeat(64), fixture.now_ms());
            let refused = probe(
                fixture.app(),
                matrix_request("POST", "/devices", None, Some(unknown_code)),
                BodyRead::Read,
            )
            .await;
            assert_eq!(
                refused.status,
                StatusCode::FORBIDDEN,
                "{} refuses an unknown one-time code",
                row.label()
            );
            assert_eq!(
                refused.json()["error"],
                json!("unknown_code"),
                "{}",
                row.label()
            );
        }
        "/join" => {
            // The join code is the credential: no session exists yet, and a missing or unknown
            // code mints no principal.
            let empty = probe(
                fixture.app(),
                matrix_request("POST", "/join", None, Some(json!({}))),
                BodyRead::Read,
            )
            .await;
            assert!(
                empty.status.is_client_error(),
                "{} refuses a missing code",
                row.label()
            );
            let unknown = probe(
                fixture.app(),
                matrix_request(
                    "POST",
                    "/join",
                    None,
                    Some(json!({ "code": "00".repeat(32) })),
                ),
                BodyRead::Read,
            )
            .await;
            assert_eq!(unknown.status, StatusCode::BAD_REQUEST, "{}", row.label());
            assert_eq!(unknown.json()["error"], json!("join_code_denied"));
        }
        "/shell/auth" => {
            // The shell form's credential, in the form's own encoding: an empty or wrong token
            // is refused as a credential, never accepted, and mints no cookie. The origin half
            // of the predicate is `shell_login_origin_gate_refuses_cross_origin_and_named_fetch_sites`.
            for (label, form) in [
                ("an empty form", "".to_owned()),
                ("a wrong token", format!("token={}", "00".repeat(32))),
            ] {
                let reply = probe(
                    fixture.app(),
                    shell_login_request(&form, None, None),
                    BodyRead::Read,
                )
                .await;
                assert_eq!(
                    reply.status,
                    StatusCode::UNAUTHORIZED,
                    "{} refuses {label}",
                    row.label()
                );
                assert_eq!(
                    reply.json()["error"],
                    json!("unauthorized"),
                    "{} refuses {label} as a credential, not as an origin",
                    row.label()
                );
                assert!(
                    reply.headers.get(header::SET_COOKIE).is_none(),
                    "{} sets no cookie for {label}",
                    row.label()
                );
            }
        }
        other => panic!("a credential-in-body row with no probe: {other}"),
    }
    None
}

/// The one-time-code row: no code goes home, an unknown code is a 401.
async fn verify_one_time_code(fixture: &Fixture, row: &DocRow, uri: &str) -> Option<&'static str> {
    let no_code = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, None),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        no_code.status,
        StatusCode::SEE_OTHER,
        "{} with no code goes home",
        row.label()
    );
    assert_eq!(
        no_code
            .headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/"),
        "{}",
        row.label()
    );

    let unknown = probe(
        fixture.app(),
        matrix_request(
            row.method,
            &format!("{uri}?code={}", "0".repeat(64)),
            None,
            None,
        ),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        unknown.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an unknown code",
        row.label()
    );
    None
}

/// The body a signed-in probe sends: the real shape where the handler reads one, `{}` elsewhere.
fn operator_body(row: &DocRow) -> Option<Value> {
    match row.path.as_str() {
        "/workspace/policy" => Some(json!({ "policy": "open" })),
        "/workspace/grants" => Some(json!({ "device_id": MATRIX_DEVICE })),
        "/grants" => Some(json!({ "device_id": MATRIX_DEVICE, "tools": [], "expires_in_s": 60 })),
        "/mcp" => Some(json!({ "device_id": MATRIX_DEVICE, "request": {} })),
        _ if row.method == "POST" => Some(json!({})),
        _ => None,
    }
}

/// An `OperatorSession` row: anonymous is 401, and a real session is not refused as anonymous.
async fn verify_operator(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    // The SSE answers never end: their row is proven at the status line, not by reading.
    let read = if matches!(
        row.path.as_str(),
        "/events" | "/ops/events" | "/terminal/:device/:session/stream"
    ) {
        BodyRead::Drop
    } else {
        BodyRead::Read
    };

    let anonymous = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, operator_body(row)),
        read,
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an anonymous caller",
        row.label()
    );

    // `/logout` ends the session it is given: hand it a fresh one so the rows after it still run.
    let session = if row.path == "/logout" {
        fixture.authenticate().await
    } else {
        session.to_owned()
    };
    let signed_in = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(&session), operator_body(row)),
        read,
    )
    .await;
    assert_ne!(
        signed_in.status,
        StatusCode::UNAUTHORIZED,
        "{} accepts an operator session (got {})",
        row.label(),
        signed_in.status
    );
    if row.door == Door::OperatorAdmin {
        // This workspace's principal is its admin; the doc's second line must not refuse it.
        assert_ne!(
            signed_in.status,
            StatusCode::FORBIDDEN,
            "{} passes the admin line for this workspace's admin (got {})",
            row.label(),
            signed_in.status
        );
    }
    None
}

/// A row that needs the operator role: a member session is authenticated but read-only.
///
/// The member is a real one: a join code minted by the admin session, spent on `/join`.
async fn verify_operator_role(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    let read = if matches!(row.path.as_str(), "/terminal/:device/:session/stream") {
        BodyRead::Drop
    } else {
        BodyRead::Read
    };
    let anonymous = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, operator_body(row)),
        read,
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an anonymous caller",
        row.label()
    );

    let admin = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(session), operator_body(row)),
        read,
    )
    .await;
    assert_ne!(
        admin.status,
        StatusCode::UNAUTHORIZED,
        "{} accepts a session (got {})",
        row.label(),
        admin.status
    );

    // Read-only is not enough for a service call: the operator line answers 403.
    let member = fixture.member_session().await;
    let refused = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(&member), operator_body(row)),
        read,
    )
    .await;
    assert_eq!(
        refused.status,
        StatusCode::FORBIDDEN,
        "{} refuses a member session (got {})",
        row.label(),
        refused.status
    );
    None
}

/// A device-token row: the channel takes a machine's token, so an operator session is refused too.
///
/// The channel is a real WebSocket upgrade, which a tower `oneshot` cannot carry (axum's extractor
/// needs hyper's upgrade state): this is the one row driven over a loopback listener.
async fn verify_device_token(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    let server = TestServer::start(&fixture.console).await;
    for (credential, bearer) in [
        ("no credential", None),
        ("an operator session", Some(session)),
    ] {
        let mut request = format!("ws://{}{uri}", server.addr)
            .into_client_request()
            .expect("a websocket request");
        if let Some(token) = bearer {
            request.headers_mut().insert(
                tungstenite::http::header::AUTHORIZATION,
                format!("Bearer {token}").parse().expect("a header value"),
            );
        }
        let error = tokio_tungstenite::connect_async(request)
            .await
            .expect_err("a bad credential is refused before the upgrade");
        assert_eq!(
            http_status(&error),
            Some(401),
            "{} refuses {credential}: the channel takes a device token",
            row.label()
        );
    }
    None
}

/// An MCP door: no bearer and an operator session are both refused; these doors take a
/// device/fleet token (or a grant).
async fn verify_mcp_door(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    for (credential, bearer) in [("no bearer", None), ("an operator session", Some(session))] {
        let reply = probe(
            fixture.app(),
            matrix_request("POST", uri, bearer, Some(json!({}))),
            BodyRead::Read,
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::UNAUTHORIZED,
            "{} refuses {credential}: it takes a device/fleet token",
            row.label()
        );
    }
    None
}

/// The C1 mint row: the gate takes one authority, and only a verified caller reaches the handler.
///
/// The flag-on half lives here; the flag-off half is
/// [`the_c1_mint_row_is_absent_when_its_flag_is_off`]. The token half of the dual read is proved in
/// `workspace.rs` (`a_token_backed_request_projects_its_services_and_a_session_omits_them`).
async fn verify_c1_mint(
    fixture: &Fixture,
    session: &str,
    row: &DocRow,
    uri: &str,
) -> Option<&'static str> {
    let anonymous = probe(
        fixture.app(),
        matrix_request(row.method, uri, None, Some(json!({}))),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        anonymous.status,
        StatusCode::UNAUTHORIZED,
        "{} refuses an anonymous caller",
        row.label()
    );

    // A session passes the gate; the empty mint body is then refused by its shape, never as
    // anonymous.
    let signed_in = probe(
        fixture.app(),
        matrix_request(row.method, uri, Some(session), Some(json!({}))),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        signed_in.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "{} accepts a session and refuses an empty mint body: {}",
        row.label(),
        signed_in.json()
    );
    None
}

/// The router's method set per path is the doc's too: an undocumented method is a 405 whose
/// `Allow` header names exactly the documented ones. Together with the matrix above (every doc row
/// is registered) this pins the 73 pairs as a set, not just a count.
#[tokio::test]
async fn the_router_has_exactly_the_documented_methods_for_each_path() {
    let _c1 = c1_assertions(true);
    let _shell = shell_flag(true);
    let fixture = Fixture::new("route-method-matrix");
    let session = fixture.authenticate().await;
    let rows = documented_route_rows();

    let mut documented: std::collections::BTreeMap<
        String,
        std::collections::BTreeSet<&'static str>,
    > = std::collections::BTreeMap::new();
    for row in &rows {
        documented.entry(row.uri()).or_default().insert(row.method);
    }

    let mut unverified = Vec::new();
    for (uri, methods) in &documented {
        if uri.starts_with("/ops/") && uri.as_str() != "/ops/health" {
            // The ops capability gate answers every /ops/* method before the router can report a
            // 405, and its stream mode is process-global environment in this test binary: no
            // in-process probe can ask the router here.
            unverified.push(format!(
                "PUT {uri}: the ops gate answers before method matching"
            ));
            continue;
        }
        // `/events` is wrapped by the page operator gate for every method, so the wrong-method
        // probe needs a session to reach the router's 405.
        let request = if uri.as_str() == "/events" {
            matrix_request("PUT", uri, Some(&session), None)
        } else {
            matrix_request("PUT", uri, None, None)
        };
        let reply = probe(fixture.app(), request, BodyRead::Read).await;
        assert_eq!(
            reply.status,
            StatusCode::METHOD_NOT_ALLOWED,
            "PUT {uri} is not a route"
        );
        let allow = reply
            .headers
            .get(header::ALLOW)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_else(|| panic!("a 405 names what it allows: PUT {uri}"));
        // `get()` answers HEAD too; the doc names the methods a person or client calls.
        let allowed: std::collections::BTreeSet<&str> = allow
            .split(',')
            .map(str::trim)
            .filter(|method| *method != "HEAD")
            .collect();
        let expected: std::collections::BTreeSet<&str> = methods.iter().copied().collect();
        assert_eq!(
            allowed, expected,
            "the router's methods for {uri} ({allow}) are the doc's"
        );
    }

    let expected_unverified: Vec<String> = documented
        .keys()
        .filter(|uri| uri.starts_with("/ops/") && uri.as_str() != "/ops/health")
        .map(|uri| format!("PUT {uri}: the ops gate answers before method matching"))
        .collect();
    assert_eq!(
        unverified, expected_unverified,
        "only the gated ops paths stay unproven"
    );
}

/// The router is the list: every path the two routers register is in the doc. The runtime probes
/// above prove the other direction, so together the doc and the routers name the same pairs.
#[test]
fn every_registered_route_path_is_documented() {
    /// The value of the private `assertion::MINT_PATH`, read from its own source: the mint is
    /// mounted through that constant behind a flag, so a literal scan cannot see it otherwise.
    fn c1_mint_path() -> &'static str {
        const SOURCE: &str = include_str!("../src/assertion.rs");
        const MARKER: &str = "const MINT_PATH: &str = \"";
        let start = SOURCE.find(MARKER).expect("assertion.rs defines MINT_PATH") + MARKER.len();
        let end = start + SOURCE[start..].find('"').expect("a closed literal");
        &SOURCE[start..end]
    }

    /// One of the shell module's three path constants, read from `http/shell.rs` the same way:
    /// the shell routes are mounted through those constants behind their flag, in this file's
    /// sibling module, so a literal scan of `http.rs` alone cannot see them either.
    fn shell_path(name: &str) -> String {
        const SOURCE: &str = include_str!("../src/http/shell.rs");
        let marker = format!("const {name}: &str = \"");
        let start = SOURCE
            .find(&marker)
            .unwrap_or_else(|| panic!("shell.rs defines {name}"))
            + marker.len();
        let end = start + SOURCE[start..].find('"').expect("a closed literal");
        SOURCE[start..end].to_owned()
    }

    fn registered_paths(source: &str) -> std::collections::BTreeSet<String> {
        let mut paths = std::collections::BTreeSet::new();
        let mut rest = source;
        while let Some(index) = rest.find(".route(") {
            rest = rest[index + ".route(".len()..].trim_start();
            if rest.starts_with("assertion::MINT_PATH") {
                // Flag-gated: mounted only when `SUMMRISE_C1_ASSERTIONS=1`. The runtime halves are
                // `every_documented_route_enforces_its_documented_auth_class` (on) and
                // `the_c1_mint_row_is_absent_when_its_flag_is_off` (off).
                paths.insert(c1_mint_path().to_owned());
            } else if let Some(shell_rest) = rest.strip_prefix("shell::") {
                // Flag-gated: mounted only when `SUMMRISE_CONSOLE_RUST_PAGE=1`. The runtime
                // halves are `every_documented_route_enforces_its_documented_auth_class` (on)
                // and `rust_shell_is_absent_when_its_flag_is_off` (off).
                for name in ["SHELL_PATH", "SHELL_LOGIN_PATH", "SHELL_LOGOUT_PATH"] {
                    if shell_rest.starts_with(name) {
                        paths.insert(shell_path(name));
                    }
                }
            } else if let Some(literal) = rest.strip_prefix('"') {
                let end = literal.find('"').expect("a closed path literal");
                paths.insert(literal[..end].to_owned());
            }
        }
        paths
    }

    let control = registered_paths(include_str!("../src/http.rs"));
    let page = registered_paths(include_str!("../../console-page/src/lib.rs"));
    let registered: std::collections::BTreeSet<String> = control.union(&page).cloned().collect();
    let documented: std::collections::BTreeSet<String> = documented_route_rows()
        .into_iter()
        .map(|row| row.path)
        .collect();
    assert_eq!(
        registered, documented,
        "the routers and docs/CONSOLE-ROUTES.md name the same paths"
    );
    assert_eq!(registered.len(), 69, "73 method+path pairs over 69 paths");
}

/// **ROUTER WIRE, NOT A NEW DOOR.** The resolver is a library seam: it reads the caller's
/// workspace, never a workspace named in the request, and never names anything outside it.
#[tokio::test]
async fn a_router_resolve_answers_only_inside_the_callers_workspace() {
    use summrise_console::router::ResolveRefusal;
    use summrise_protocol::{
        Resolution, ResolveRequest, ResolveRequestV1, ServiceName, ServiceRef, UriScheme,
    };

    let mut fixture = Fixture::new("router-foreign");
    let (a, ta) = fixture.register(&signing_key(0xeb)).await;

    // A foreign row, as an external registry edit would write it: it carries a name and a token
    // hash, but the console's workspace no longer owns it.
    let path = fixture.config.data.join("devices.json");
    let mut rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the registry is readable"))
            .expect("the registry is JSON");
    let foreign = "f0".repeat(16);
    let foreign_id = "bb".repeat(32);
    rows.push(json!({
        "id": foreign_id,
        "public_key": foreign_id.clone(),
        "name": "foreign-only",
        "registered_at_ms": START_MS,
        "last_seen_ms": START_MS,
        "owner": foreign,
        "token_hash": "00".repeat(32)
    }));
    fs::write(
        &path,
        serde_json::to_vec(&rows).expect("the registry serializes"),
    )
    .expect("the registry is writable");
    fixture.console = fixture.restart();

    // Register `files` on A's live channel: foreign rows never populate this directory.
    let server = TestServer::start(&fixture.console).await;
    let mut da = open_channel(&server, &a, &ta)
        .await
        .expect("the device channel");
    let first = tokio::time::timeout(Duration::from_secs(2), da.next())
        .await
        .expect("the channel subscribes to the journal")
        .expect("the socket stays open")
        .expect("a websocket message");
    assert!(
        matches!(&first, WsMessage::Text(text) if text.as_str().contains("\"events\"")),
        "the first frame is the journal subscription: {first:?}"
    );
    register_services(&mut da, &["files"]).await;
    let session = fixture.authenticate().await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;

    let request = |service: &str| {
        ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse(service).expect("a service name"),
        )))
    };
    let allowed = [a.clone(), foreign_id.clone()];
    let reply = fixture
        .console
        .resolve_service(&request("files"), &allowed, 1)
        .expect("the local holder resolves");
    assert_eq!(reply.resolution, Resolution::Resolved);
    assert_eq!(reply.device.as_deref(), Some(a.as_str()));
    assert_eq!(reply.holders.len(), 1, "the foreign row is not a holder");
    assert!(reply.holders[0].online);

    let reply = fixture
        .console
        .resolve_service(&request("foreign-only"), &allowed, 1)
        .expect("a name only the foreign workspace holds is unknown here");
    assert_eq!(reply.resolution, Resolution::Unknown);
    let rendered = serde_json::to_string(&reply).expect("the reply serializes");
    assert!(
        !rendered.contains(&foreign_id),
        "no foreign machine is named"
    );
    assert!(
        !rendered.contains(&foreign),
        "no foreign workspace is named"
    );
    assert!(
        !rendered.contains("foreign-only"),
        "no foreign label is named"
    );
    assert_eq!(
        fixture
            .console
            .resolve_service(&request("files"), &allowed, 2)
            .expect_err("a future credential epoch is refused"),
        ResolveRefusal::StaleEpoch
    );
}

/// The legacy bare-name read survives for one release: no version, no epoch claim, today's path.
#[tokio::test]
async fn a_router_resolve_refuses_a_stale_epoch_and_dual_reads_a_bare_name() {
    use summrise_console::router::ResolveRefusal;
    use summrise_protocol::{ResolveRequest, ServiceName, ServiceRef, UriScheme};

    let mut fixture = Fixture::new("router-epoch");
    let (a, _ta) = fixture.register(&signing_key(0xec)).await;

    let path = fixture.config.data.join("workspace.json");
    let mut workspace: Value =
        serde_json::from_slice(&fs::read(&path).expect("the workspace is readable"))
            .expect("the workspace is JSON");
    workspace["grant_epoch"] = json!(2);
    fs::write(
        &path,
        serde_json::to_vec(&workspace).expect("the workspace serializes"),
    )
    .expect("the workspace is writable");
    fixture.console = fixture.restart();

    let request = ResolveRequest::V1(summrise_protocol::ResolveRequestV1::new(ServiceRef::new(
        UriScheme::Mcp,
        ServiceName::parse("files").expect("a service name"),
    )));
    assert_eq!(
        fixture
            .console
            .resolve_service(&request, std::slice::from_ref(&a), 1)
            .expect_err("a credential minted at the old epoch is stale"),
        ResolveRefusal::StaleEpoch
    );

    // A bare string is the pre-version spelling of the same device id; epoch 0 is no claim.
    let legacy: ResolveRequest =
        serde_json::from_value(json!(a.clone())).expect("a bare legacy request");
    let reply = fixture
        .console
        .resolve_service(&legacy, std::slice::from_ref(&a), 0)
        .expect("a bare id without an epoch is the legacy dual-read");
    assert_eq!(reply.device.as_deref(), Some(a.as_str()));
}

// --------------------------------------------------------------------------------------------
// P4-3: the aggregate door consumes the router behind SUMMRISE_P4_ROUTER.
// --------------------------------------------------------------------------------------------

/// `SUMMRISE_P4_ROUTER` is process-wide and read per request, so every test in this section holds
/// this lock for its whole fixture lifetime and clears the flag on drop. The routed door answers
/// what the inline arm answered (except the one deliberate `OutOfScope` row), so a test that meets
/// the flag set still sees today's behavior.
static ROUTER_ENV_LOCK: Mutex<()> = Mutex::new(());

struct RouterEnv {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl RouterEnv {
    /// Flip the flag between requests: the door reads it per call, never at load.
    fn set(&self, on: bool) {
        if on {
            std::env::set_var("SUMMRISE_P4_ROUTER", "1");
        } else {
            std::env::remove_var("SUMMRISE_P4_ROUTER");
        }
    }
}

impl Drop for RouterEnv {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_P4_ROUTER");
    }
}

fn router_env() -> RouterEnv {
    let lock = ROUTER_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::env::remove_var("SUMMRISE_P4_ROUTER");
    RouterEnv { _lock: lock }
}

/// One request's answer and the audit rows it wrote. `ts_ms` is the only field that differs
/// between two runs of the same request, so it is dropped before comparing.
async fn answered(fixture: &Fixture, request: Request<Body>) -> ((StatusCode, Value), Vec<Value>) {
    let before = audit_lines(fixture).len();
    let (status, body) = send(fixture.app(), request).await;
    let rows = audit_lines(fixture)[before..]
        .iter()
        .map(|row| {
            let mut row = row.clone();
            row.as_object_mut().expect("an audit row").remove("ts_ms");
            row
        })
        .collect();
    ((status, body), rows)
}

/// **THE FLAG OFF IS TODAY'S DOOR.** Every URI answer the inline arm can give is captured with the
/// flag off, then the same request is replayed with the flag on: the body and the audit row must
/// match exactly. The one deliberate difference (§3: `OutOfScope` keeps the unknown wire answer but
/// its row names the scope) belongs to the routing test below.
#[tokio::test]
async fn the_flag_off_door_is_byte_identical_to_today() {
    let env = router_env();
    let fixture = Fixture::new("router-door-flag-off");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf1)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xf2)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    // Sorted ids: the inline arm lists candidates in token order, the router in id order, so a
    // sorted token makes the two orders the same and the comparison is about the answer.
    let mut ids = vec![a.clone(), b.clone()];
    ids.sort();
    let (_, token) = aggregate_token_for(&fixture, &session, &ids, &["files.read"]).await;
    // The token's scope is the ambiguity; this one reaches only A, so the profile decides it.
    let (_, single) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;
    // Strict with no grant: the one resolved device is refused by the workspace profile.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let request = |label: &str, id: u64| match label {
        "ambiguous" => aggregate_call(&token, id, "mcp://files"),
        "unknown" => aggregate_call(&token, id, "mcp://terminal"),
        "panel" => aggregate_call(&token, id, &format!("panel://{a}")),
        "malformed" => aggregate_call(&token, id, "mcp://"),
        "id-is-not-a-service" => aggregate_call(&token, id, &format!("mcp://{a}")),
        "policy-denied" => aggregate_call(&single, id, "mcp://files"),
        other => panic!("unknown case {other}"),
    };
    let labels = [
        "ambiguous",
        "unknown",
        "panel",
        "malformed",
        "id-is-not-a-service",
        "policy-denied",
    ];

    env.set(false);
    let mut off = Vec::new();
    for (index, label) in labels.iter().enumerate() {
        off.push((
            *label,
            answered(&fixture, request(label, 40 + index as u64)).await,
        ));
    }

    env.set(true);
    for (label, expected) in off {
        let index = labels
            .iter()
            .position(|candidate| candidate == &label)
            .expect("a known label");
        let actual = answered(&fixture, request(label, 40 + index as u64)).await;
        assert_eq!(
            expected, actual,
            "{label}: the flag must not change this answer or its row"
        );
    }
}

/// **A URI ARGUMENT IS THE V1 REQUEST THE DOOR BUILDS.** With the flag on, a parsed `mcp://`
/// argument drives `route()` exactly once: the holder is forwarded to, a holder outside the token
/// keeps the unknown wire answer but names the scope in the operator's row, and caller-supplied
/// JSON is never read as the resolve target.
#[tokio::test]
async fn a_resolve_request_v1_drives_the_aggregate_door() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-routes");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf3)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xf4)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["terminal"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["terminal"])).await;
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    // One holder in scope: routed to it, and the argument is stripped before forwarding.
    let http = send(fixture.app(), aggregate_call(&token, 51, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert!(
            frame["mcp"]["params"]["arguments"].get("device").is_none(),
            "the device never sees the argument: {frame}"
        );
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    // B holds `terminal` but the token does not reach it. The inline arm would say unknown; the
    // router knows the holder exists in this workspace, so only the operator's row differs.
    let (status, body) = send(fixture.app(), aggregate_call(&token, 52, "mcp://terminal")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"]["code"], json!(-32602));
    assert!(
        body["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("unknown device")),
        "{body}"
    );
    assert!(
        !body.to_string().contains(&b),
        "an out-of-scope holder is never named on the wire: {body}"
    );
    let audit = audit_lines(&fixture);
    assert!(
        audit.iter().any(|line| line["kind"] == json!("denied")
            && line["device_id"] == json!("mcp://terminal")
            && line["detail"] == json!("device_not_permitted")),
        "the operator's row names the scope: {audit:?}"
    );

    // The request is built at the door: a caller-supplied `service` member is forwarded to the
    // device as an ordinary argument, never read as the resolve target.
    let http = send(
        fixture.app(),
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 53, "method": "tools/call",
                "params": {
                    "name": "files.read",
                    "arguments": {
                        "device": "mcp://files",
                        "service": {"v": 1, "scheme": "mcp", "name": "terminal"}
                    }
                }
            }),
        ),
    );
    let device_side = async {
        let frame = next_json(&mut da).await;
        assert_eq!(
            frame["mcp"]["params"]["arguments"]["service"]["name"],
            json!("terminal"),
            "the caller's member is data, not a route: {frame}"
        );
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// **A ROUTER REFUSAL IS ONE CONSOLE ROW AND NO DEVICE CALL.** The ambiguous service is decided
/// before any forward: the audit gains exactly one denial, and neither device receives a frame.
#[tokio::test]
async fn a_router_refusal_writes_one_console_row_and_no_device_row() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-refusal-rows");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf5)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0xf6)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (_, token) =
        aggregate_token_for(&fixture, &session, &[a.clone(), b.clone()], &["files.read"]).await;

    let before = audit_lines(&fixture).len();
    let (status, body) = send(fixture.app(), aggregate_call(&token, 61, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));

    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "exactly one console row: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("denied"));
    assert_eq!(rows[0]["detail"], json!("device_not_permitted"));
    assert_eq!(rows[0]["device_id"], json!("mcp://files"));

    for (label, socket) in [("a", &mut da), ("b", &mut db)] {
        assert!(
            tokio::time::timeout(Duration::from_millis(250), next_json(socket))
                .await
                .is_err(),
            "the refusal reaches no device ({label})"
        );
    }

    // The workspace profile refuses the one device the allow-list left: still one row, no call.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, single) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;
    let before = audit_lines(&fixture).len();
    let (status, body) = send(fixture.app(), aggregate_call(&single, 62, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "exactly one console row: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("workspace_policy_denied"));
    assert_eq!(rows[0]["device_id"], json!(a));
    for (label, socket) in [("a", &mut da), ("b", &mut db)] {
        assert!(
            tokio::time::timeout(Duration::from_millis(250), next_json(socket))
                .await
                .is_err(),
            "the policy refusal reaches no device ({label})"
        );
    }
}

/// **ONE POLICY PASS, ONE CALL RECORD.** The router already asked the profile; the door's routed
/// arm forwards without asking again. The door-level evidence is one audit row and one device
/// frame; route's own single `permits` call is pinned by `router.rs`'s unit test.
#[tokio::test]
async fn a_resolved_call_reaches_the_device_with_one_policy_pass_and_one_call_record() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-resolved");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf7)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;

    let before = audit_lines(&fixture).len();
    let http = send(fixture.app(), aggregate_call(&token, 71, "mcp://files"));
    let device_side = async {
        let frame = next_json(&mut da).await;
        answer(
            &mut da,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}]}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");

    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one call record: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("mcp"));
    assert_eq!(rows[0]["device_id"], json!(a));
    assert_eq!(rows[0]["token_id"], json!(token_id));

    // Only transaction bookkeeping may follow; a second `tools/call` would be a second call.
    let second_call = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let frame = next_json_raw(&mut da).await;
            if frame_tool(&frame) == Some("tools/call") {
                return frame;
            }
        }
    })
    .await;
    assert!(
        second_call.is_err(),
        "the call was forwarded once, not twice"
    );
}

/// **THE STANDARD DOOR STAYS ID-ONLY.** `/mcp/:id` serves the machine id in the path; a service
/// name held by that same machine is not an id, so the directory is never consulted for it.
#[tokio::test]
async fn a_standard_mcp_door_never_reads_the_directory() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("router-door-standard");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf8)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (status, created) = fixture
        .create_token(&session, &a, "standard", &["files.read"], false)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let token = created["token"].as_str().expect("the token").to_owned();

    // The id door serves the machine id in the path.
    let (status, body) = send(fixture.app(), post_token(&a, &token, ping_request())).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The service name that machine holds is still not an id. The token names its machine, so a
    // path that is not that id is a wrong door, refused from the record before anything resolves;
    // the directory is never consulted for it.
    let (status, body) = send(fixture.app(), post_token("files", &token, ping_request())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(body["error"], json!("unauthorized"));
    let message = body["message"].as_str().expect("a reason");
    assert!(
        message.contains(&format!("/mcp/{}…", &a[..12])),
        "the refusal names the token's own door: {message}"
    );
}

/// **THE ROUTER IS A `tools/call` COMPONENT.** `/fleet` (the picker's data) and the aggregate
/// `initialize` answer are the same with the flag off and on.
#[tokio::test]
async fn the_fleet_and_picker_answers_are_unchanged() {
    let env = router_env();
    let fixture = Fixture::new("router-door-fleet");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0xf9)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    let (_, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;
    let initialize = || {
        aggregate_request(
            &token,
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18", "capabilities": {},
                    "clientInfo": {"name": "test", "version": "0"}
                }
            }),
        )
    };
    let read = || async {
        let (status, fleet) = send(fixture.app(), get("/fleet", Some(&session))).await;
        assert_eq!(status, StatusCode::OK, "{fleet}");
        let (status, answer) = send(fixture.app(), initialize()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        (fleet, answer)
    };

    env.set(false);
    let off = read().await;
    env.set(true);
    let on = read().await;
    assert_eq!(off, on, "the flag changes neither the fleet nor the picker");
    assert!(
        on.1["result"]["serverInfo"]["name"].is_string(),
        "the aggregate still initializes: {}",
        on.1
    );
}

// --------------------------------------------------------------------------------------------
// P4-4: the router's acceptance matrix, end to end on one fixture console and stub devices.
// --------------------------------------------------------------------------------------------

/// The next `tools/call` the console forwards, skipping transaction bookkeeping frames.
async fn next_forwarded_call(socket: &mut DeviceSocket) -> Value {
    loop {
        let frame = next_json(socket).await;
        if frame.pointer("/mcp/method").and_then(Value::as_str) == Some("tools/call") {
            return frame;
        }
    }
}

/// One aggregate call the console forwards to `device`: the HTTP answer and the device's one call.
async fn forwarded_call(
    fixture: &Fixture,
    request: Request<Body>,
    device: &mut DeviceSocket,
) -> (StatusCode, Value) {
    let http = send(fixture.app(), request);
    let device_side = async {
        let frame = next_forwarded_call(device).await;
        answer(
            device,
            &frame,
            json!({"content": [{"type": "text", "text": "ok"}], "isError": false}),
        )
        .await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    (status, body)
}

/// Assert no call reaches `device` in the window; bookkeeping frames are drained, a call fails.
async fn assert_no_forwarded_call(device: &mut DeviceSocket, label: &str) {
    let call = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let frame = next_json_raw(device).await;
            if frame.pointer("/mcp/method").and_then(Value::as_str) == Some("tools/call") {
                return frame;
            }
        }
    })
    .await;
    assert!(
        call.is_err(),
        "{label} received a call the router should have stopped: {:?}",
        call.ok()
    );
}

/// **P4-4, THE PHASE END TO END.** One fixture console and two stub devices walk the whole P4
/// story in one test: a v1 URI is resolved through the directory and routed to exactly one
/// device (one call, one console row), the workspace profile can refuse it, ambiguity is a
/// bounded refusal, an offline holder is dropped, and turning the flag off restores the legacy
/// answer byte for byte.
#[tokio::test]
async fn p4_end_to_end_resolve_route_refuse_rollback() {
    let env = router_env();
    let fixture = Fixture::new("p4-acceptance-e2e");
    let server = TestServer::start(&fixture.console).await;
    let (a, _ta, mut da) = connected_device(&fixture, &server, &signing_key(0x91)).await;
    let (b, _tb, mut db) = connected_device(&fixture, &server, &signing_key(0x92)).await;
    let session = fixture.authenticate().await;
    register_services(&mut da, &["files"]).await;
    wait_for_services(&fixture, &session, &a, Some(&["files"])).await;
    register_services(&mut db, &["files"]).await;
    wait_for_services(&fixture, &session, &b, Some(&["files"])).await;
    let (_, token_a) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&a),
        &["files.read"],
    )
    .await;
    let mut both = vec![a.clone(), b.clone()];
    both.sort();
    let (_, token_ab) = aggregate_token_for(&fixture, &session, &both, &["files.read"]).await;

    // 1. The legacy baseline: flag off, the same URI argument.
    env.set(false);
    let (status, baseline) = forwarded_call(
        &fixture,
        aggregate_call(&token_a, 100, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{baseline}");

    // 2. resolve -> route -> device single pass: flag on, the same request and the same answer.
    env.set(true);
    let before = audit_lines(&fixture).len();
    let (status, routed) = forwarded_call(
        &fixture,
        aggregate_call(&token_a, 100, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{routed}");
    assert_eq!(
        routed, baseline,
        "the router answers what the inline arm answered"
    );
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one console call row: {rows:?}");
    assert_eq!(rows[0]["kind"], json!("mcp"));
    assert_eq!(rows[0]["device_id"], json!(a));

    // 3. The profile refuses the one device the allow-list left: one row, no device call.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = audit_lines(&fixture).len();
    let (status, denied) = send(fixture.app(), aggregate_call(&token_a, 101, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{denied}");
    assert_eq!(denied["error"]["code"], json!(-32001));
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one denial row: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("workspace_policy_denied"));
    assert_eq!(rows[0]["device_id"], json!(a));
    assert_no_forwarded_call(&mut da, "a").await;
    assert_no_forwarded_call(&mut db, "b").await;

    // 4. Ambiguity is bounded: two in-scope holders are both named, and no call is forwarded.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "open" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = audit_lines(&fixture).len();
    let (status, ambiguous) =
        send(fixture.app(), aggregate_call(&token_ab, 102, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{ambiguous}");
    assert_eq!(ambiguous["error"]["code"], json!(-32001));
    let message = ambiguous["error"]["message"].as_str().expect("a sentence");
    assert!(
        message.contains(&a) && message.contains(&b),
        "both bounded candidates are named: {message}"
    );
    let rows: Vec<Value> = audit_lines(&fixture)[before..].to_vec();
    assert_eq!(rows.len(), 1, "one denial row: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("device_not_permitted"));
    assert_eq!(rows[0]["device_id"], json!("mcp://files"));
    assert_no_forwarded_call(&mut da, "a").await;
    assert_no_forwarded_call(&mut db, "b").await;

    // 5. An offline holder is dropped by the directory: B leaves, the name resolves to A.
    drop(db);
    wait_for_services(&fixture, &session, &b, None).await;
    let (status, after_offline) = forwarded_call(
        &fixture,
        aggregate_call(&token_ab, 103, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after_offline}");

    // 6. The rollback drill: flag off again, the same request is the legacy answer.
    env.set(false);
    let (status, rolled_back) = forwarded_call(
        &fixture,
        aggregate_call(&token_ab, 103, "mcp://files"),
        &mut da,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{rolled_back}");
    assert_eq!(
        rolled_back, after_offline,
        "the flag off restores the legacy answer: nothing to roll back"
    );
    env.set(true);

    // 7. Offline and unknown collapse: no holder left, and a never-existing name answers alike.
    drop(da);
    wait_for_services(&fixture, &session, &a, None).await;
    let (offline_status, offline) =
        send(fixture.app(), aggregate_call(&token_ab, 104, "mcp://files")).await;
    let (unknown_status, unknown) =
        send(fixture.app(), aggregate_call(&token_ab, 104, "mcp://never")).await;
    assert_eq!(offline_status, StatusCode::NOT_FOUND, "{offline}");
    assert_eq!(offline_status, unknown_status, "{unknown}");
    for body in [&offline, &unknown] {
        assert_eq!(body["error"]["code"], json!(-32602));
        assert!(
            body["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("unknown device")),
            "{body}"
        );
        assert!(body["error"]["data"].get("next").is_none(), "{body}");
    }
    // The one difference is the value the caller sent; every device fact is identical (none).
    assert_eq!(offline["error"]["data"]["device"], json!("mcp://files"));
    assert_eq!(unknown["error"]["data"]["device"], json!("mcp://never"));
}

/// **THE AMBIGUITY CAP IS THE DOOR'S, END TO END.** Eleven online holders of one name produce
/// one bounded refusal: ten candidates named, the eleventh not named at all, and no device call.
#[tokio::test]
async fn an_ambiguous_route_names_at_most_ten_candidates() {
    let env = router_env();
    env.set(true);
    let fixture = Fixture::new("p4-acceptance-cap");
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let mut devices: Vec<(String, DeviceSocket)> = Vec::new();
    for seed in 0u8..11 {
        let (id, _token, mut socket) =
            connected_device(&fixture, &server, &signing_key(0xb0 + seed)).await;
        register_services(&mut socket, &["files"]).await;
        wait_for_services(&fixture, &session, &id, Some(&["files"])).await;
        devices.push((id, socket));
    }
    let ids: Vec<String> = devices.iter().map(|(id, _)| id.clone()).collect();
    let (_, token) = aggregate_token_for(&fixture, &session, &ids, &["files.read"]).await;

    let (status, body) = send(fixture.app(), aggregate_call(&token, 120, "mcp://files")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let message = body["error"]["message"].as_str().expect("a sentence");
    let named: Vec<&String> = ids
        .iter()
        .filter(|id| message.contains(id.as_str()))
        .collect();
    assert_eq!(named.len(), 10, "ten of eleven are named: {message}");
    let omitted: Vec<&String> = ids
        .iter()
        .filter(|id| !message.contains(id.as_str()))
        .collect();
    assert_eq!(
        omitted.len(),
        1,
        "the cap drops exactly the rest: {message}"
    );
    // The refusal is decided before any forward: no device sees a call.
    for (label, socket) in &mut devices {
        assert_no_forwarded_call(socket, label.as_str()).await;
    }
}

// ---- response compression: JSON on the wire, never a stream ------------------------------------

/// A response's status, headers and raw body bytes.
///
/// Compression is a wire fact, so this reads the body exactly as it arrived instead of parsing it
/// first: a test that decodes before it looks cannot see whether the wire was encoded at all.
async fn send_raw(app: Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .expect("the body is readable");
    (status, headers, bytes.to_vec())
}

fn get_accepting(uri: &str, session: Option<&str>, accept_encoding: &str) -> Request<Body> {
    let mut builder = Request::builder()
        .uri(uri)
        .header(header::ACCEPT_ENCODING, accept_encoding);
    if let Some(session) = session {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    builder.body(Body::empty()).expect("the request builds")
}

fn content_encoding(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::CONTENT_ENCODING)
        .and_then(|value| value.to_str().ok())
}

/// Whether `Vary` names `Accept-Encoding`, possibly among other fields.
fn vary_names_accept_encoding(headers: &HeaderMap) -> bool {
    headers.get_all(header::VARY).iter().any(|value| {
        value
            .to_str()
            .map(|value| {
                value
                    .split(',')
                    .any(|field| field.trim().eq_ignore_ascii_case("accept-encoding"))
            })
            .unwrap_or(false)
    })
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("the body is gzip");
    out
}

/// The console's JSON API is the payload this lane is about: a client that offers gzip gets gzip,
/// and what it decodes is byte-for-byte the identity answer.
#[tokio::test]
async fn compression_a_json_answer_is_gzipped_when_gzip_is_offered() {
    let fixture = Fixture::new("compression-gzip");
    let session = fixture.authenticate().await;
    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/tools", Some(&session), "gzip"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), Some("gzip"));
    assert!(vary_names_accept_encoding(&headers), "{headers:?}");
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "compressing does not make the answer cacheable"
    );
    let (_, _, identity) = send_raw(fixture.app(), get("/tools", Some(&session))).await;
    assert!(
        bytes.len() < identity.len(),
        "the encoding shrank nothing: {} -> {}",
        identity.len(),
        bytes.len()
    );
    assert_eq!(
        gunzip(&bytes),
        identity,
        "the gzip answer is the identity answer"
    );
    let value: Value = serde_json::from_slice(&identity).expect("the answer is JSON");
    assert!(!value
        .as_array()
        .expect("the catalogue is a list")
        .is_empty());
}

/// A client that offers several codings gets the one this build can produce: gzip, which it also
/// offered. (brotli is not enabled for this layer; the page's own crate compresses the page in br.)
#[tokio::test]
async fn compression_a_json_answer_is_gzip_when_the_client_accepts_both() {
    let fixture = Fixture::new("compression-both");
    let session = fixture.authenticate().await;
    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/tools", Some(&session), "gzip, br"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), Some("gzip"));
    assert!(vary_names_accept_encoding(&headers), "{headers:?}");

    let (_, _, identity) = send_raw(fixture.app(), get("/tools", Some(&session))).await;
    assert_eq!(
        gunzip(&bytes),
        identity,
        "the gzip answer is the identity answer"
    );
}

/// A q-value is a preference, and q=0 is a refusal: it must fall back rather than encode anyway.
#[tokio::test]
async fn compression_a_quality_value_picks_the_coding_and_zero_refuses_it() {
    let fixture = Fixture::new("compression-quality");
    let session = fixture.authenticate().await;
    let (_, headers, _) = send_raw(
        fixture.app(),
        get_accepting("/tools", Some(&session), "gzip;q=0.5, br;q=0.9"),
    )
    .await;
    assert_eq!(
        content_encoding(&headers),
        Some("gzip"),
        "br is not a coding this layer produces, so the offered gzip is used"
    );

    let (status, headers, bytes) = send_raw(
        fixture.app(),
        get_accepting("/tools", Some(&session), "gzip;q=0, br;q=0"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        content_encoding(&headers),
        None,
        "both refused means identity, not a coding the client said no to"
    );
    serde_json::from_slice::<Value>(&bytes).expect("the identity answer is plain JSON");
}

/// No `Accept-Encoding` is identity, by HTTP's rule: a server must not encode a body the client
/// never said it could decode.
#[tokio::test]
async fn compression_a_json_answer_is_identity_when_no_encoding_is_offered() {
    let fixture = Fixture::new("compression-identity");
    let (status, headers, bytes) = send_raw(fixture.app(), get("/session", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), None);
    serde_json::from_slice::<Value>(&bytes).expect("the answer is plain JSON");
}

/// A body too small to shrink is left alone even when the client accepts gzip: the coding's own
/// header would cost more than it saves.
#[tokio::test]
async fn compression_a_small_json_answer_is_left_identity() {
    let fixture = Fixture::new("compression-small");
    let (status, headers, bytes) =
        send_raw(fixture.app(), get_accepting("/session", None, "gzip")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        content_encoding(&headers),
        None,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice::<Value>(&bytes).expect("the answer is plain JSON");
}

/// The terminal stream is the one long-lived body: it must stay uncompressed and unbuffered. The
/// test proves both: no `Content-Encoding`, and the event arrives on the open connection (which
/// never ends on its own) while the device side is still parked.
#[tokio::test]
async fn compression_an_sse_stream_is_never_compressed() {
    let fixture = Fixture::new("compression-sse");
    let server = TestServer::start(&fixture.console).await;
    let (device_id, _token, mut device) =
        connected_device(&fixture, &server, &signing_key(0x51)).await;
    let session = fixture.authenticate().await;

    let path = format!("/terminal/{device_id}/session-1/stream?from=0");
    let headers = format!("{}Accept-Encoding: gzip, br\r\n", bearer(&session));
    let stream = raw_get(&server, &path, &headers, "uncompressed-output");
    let device_side = async {
        let frame = next_json(&mut device).await;
        answer(
            &mut device,
            &frame,
            tool_result(json!({ "data": "uncompressed-output", "cursor": 20, "alive": true })),
        )
        .await;
        // The stream reads again at once; leaving it parked is what a quiet session looks like.
        let _ = tokio::time::timeout(Duration::from_secs(2), next_json(&mut device)).await;
    };
    let (body, ()) = tokio::join!(stream, device_side);

    let head = body.to_ascii_lowercase();
    assert!(
        head.contains("content-type: text/event-stream"),
        "the stream is still a stream: {body}"
    );
    assert!(
        !head.contains("content-encoding"),
        "an SSE answer is never compressed: {body}"
    );
    assert!(body.contains("uncompressed-output"), "{body}");
}

/// The aggregate MCP door is a JSON endpoint (it refuses a stream-only client): its answer is
/// compressed like any other JSON, and decodes to the same MCP result.
#[tokio::test]
async fn compression_the_aggregate_mcp_door_compresses_its_json() {
    let fixture = Fixture::new("compression-mcp");
    let (device_id, _device_token) = fixture.register(&signing_key(0x52)).await;
    let session = fixture.authenticate().await;
    let (_id, token) = aggregate_token_for(&fixture, &session, &[device_id], &["files.read"]).await;

    let mut request = aggregate_request(
        &token,
        json!({"jsonrpc": "2.0", "id": 7, "method": "initialize"}),
    );
    request.headers_mut().insert(
        header::ACCEPT_ENCODING,
        "gzip".parse().expect("a header value"),
    );
    let (status, headers, bytes) = send_raw(fixture.app(), request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_encoding(&headers), Some("gzip"));
    assert!(vary_names_accept_encoding(&headers), "{headers:?}");

    let value: Value = serde_json::from_slice(&gunzip(&bytes)).expect("the decoded answer is JSON");
    assert_eq!(value["id"], json!(7));
    assert_eq!(
        value["result"]["serverInfo"]["name"],
        json!("summrise-console")
    );
}

/// A 304 has no body, so it has nothing to encode; it must keep its validator and `no-store`, and
/// never grow a `Content-Encoding` for a body it does not have.
#[tokio::test]
async fn compression_a_304_keeps_its_validator_and_no_store_without_an_encoding() {
    let fixture = Fixture::new("compression-304");
    let (status, headers, _) = send_raw(fixture.app(), get_accepting("/", None, "gzip")).await;
    assert_eq!(status, StatusCode::OK);
    let etag = headers
        .get(header::ETAG)
        .expect("the page carries a validator")
        .to_str()
        .expect("the validator is ASCII")
        .to_owned();

    let request = Request::builder()
        .uri("/")
        .header(header::ACCEPT_ENCODING, "gzip")
        .header(header::IF_NONE_MATCH, etag.clone())
        .body(Body::empty())
        .expect("the request builds");
    let (status, headers, bytes) = send_raw(fixture.app(), request).await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(bytes.is_empty(), "a 304 carries no body");
    assert_eq!(content_encoding(&headers), None);
    assert_eq!(
        headers
            .get(header::ETAG)
            .and_then(|value| value.to_str().ok()),
        Some(etag.as_str())
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("no-store")
    );
}

// ---- the Rust shell (S1) ----------------------------------------------------------------------
//
// The shell is flag-gated at load like the C1 mint, so every test below holds `shell_flag` for
// its fixture's lifetime. The form posts mirror what a browser sends: a urlencoded body, a Host
// the derived expected origin is built from, and a matching Origin on the cookie-ambient posts
// (the origin gate answers those cross-origin before the handler's own token check can).

/// A `POST /shell/auth` in the form's own encoding, with the headers the origin predicate reads.
fn shell_login_request(
    form_body: &str,
    origin: Option<&str>,
    sec_fetch_site: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/shell/auth")
        .header(header::HOST, "console.test")
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    if let Some(origin) = origin {
        builder = builder.header(header::ORIGIN, origin);
    }
    if let Some(site) = sec_fetch_site {
        builder = builder.header("sec-fetch-site", site);
    }
    builder
        .body(Body::from(form_body.to_owned()))
        .expect("the request builds")
}

/// A cookie-ambient `POST /shell/logout` from the console's own origin - the only shape in
/// which the handler's token check, not the origin gate, is the one that answers.
fn shell_logout_request(cookie: &str, form_body: &str) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/shell/logout")
        .header(header::HOST, "console.test")
        .header(header::ORIGIN, "http://console.test")
        .header(header::COOKIE, cookie)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(Body::from(form_body.to_owned()))
        .expect("the request builds")
}

/// The csrf hex the signed-in shell echoes for this cookie, read off the rendered form.
fn shell_csrf_from(html: &str) -> String {
    let field = html.find("name=\"csrf\"").expect("the hidden csrf field");
    let rest = &html[field..];
    let value = rest.find("value=\"").expect("the csrf value") + "value=\"".len();
    let end = rest[value..].find('"').expect("a closed value") + value;
    rest[value..end].to_owned()
}

async fn shell_csrf_hex(fixture: &Fixture, cookie: &str) -> String {
    let (status, _, html) = send_text(fixture.app(), get_with_cookie("/shell", cookie)).await;
    assert_eq!(status, StatusCode::OK, "the signed-in shell renders");
    shell_csrf_from(&html)
}

/// The token bytes a `summrise_session=<hex>` cookie pair carries.
fn unhex_32(text: &str) -> [u8; 32] {
    assert_eq!(text.len(), 64, "a session token is 64 hex chars");
    let mut bytes = [0u8; 32];
    for (index, pair) in text.as_bytes().chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).expect("hex is ASCII");
        bytes[index] = u8::from_str_radix(text, 16).expect("hex parses");
    }
    bytes
}

/// Whether `GET /session` with this cookie still answers `authenticated: true`.
async fn session_authenticated(fixture: &Fixture, cookie: &str) -> bool {
    let (status, _, body) = send_text(fixture.app(), get_with_cookie("/session", cookie)).await;
    assert_eq!(status, StatusCode::OK, "the session probe answers");
    let probe: Value = serde_json::from_str(&body).expect("the probe is JSON");
    probe["authenticated"].as_bool().expect("a boolean")
}

#[tokio::test]
async fn rust_shell_is_absent_when_its_flag_is_off() {
    let _shell = shell_flag(false);
    let fixture = Fixture::new("rust-shell-off");
    // No cookie: the unmounted path is the page fallback's 303, not a shell document and not a
    // registered route (a registered path would name its methods in `Allow`). The form of the
    // absence is the fallback's, the same one the C1 mint row takes when its flag is off.
    let reply = probe(
        fixture.app(),
        matrix_request("GET", "/shell", None, None),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::SEE_OTHER,
        "GET /shell is not a route while the flag is off"
    );
    assert_eq!(
        reply
            .headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/#shell"),
        "the unmounted path falls to the page fallback"
    );
    assert!(
        reply.headers.get(header::ALLOW).is_none(),
        "a registered path would name its methods"
    );
    let body = String::from_utf8(reply.body).expect("the fallback is UTF-8");
    assert!(!body.contains("name=\"token\""), "no shell is rendered");
    for uri in ["/", "/app"] {
        let (status, _, page) =
            send_text(fixture.app(), matrix_request("GET", uri, None, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri} still serves");
        assert!(
            page.contains("id=\"root\""),
            "{uri} is still the React page"
        );
    }
}

#[tokio::test]
async fn rust_shell_serves_the_document_and_refuses_framing_when_flag_on() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-on");
    let (status, headers, html) =
        send_text(fixture.app(), matrix_request("GET", "/shell", None, None)).await;
    assert_eq!(status, StatusCode::OK);
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .expect("a content type");
    assert!(content_type.contains("text/html"), "{content_type}");
    assert_eq!(
        headers
            .get(header::X_FRAME_OPTIONS)
            .and_then(|value| value.to_str().ok()),
        Some("DENY"),
        "the credential-entry surface must not be frameable"
    );
    assert!(html.contains("<title>Summrise console</title>"));
    assert!(
        html.contains("name=\"token\""),
        "the signed-out shell is the login form"
    );
    assert!(
        !html.contains("name=\"csrf\""),
        "no csrf field exists before a session does"
    );

    // Signed in, the same document carries this session's csrf hidden field; signed out it
    // does not (asserted above on the same path).
    let cookie = sign_in_cookie(&fixture).await;
    let (status, _, signed_in) = send_text(fixture.app(), get_with_cookie("/shell", &cookie)).await;
    assert_eq!(status, StatusCode::OK);
    let csrf = shell_csrf_from(&signed_in);
    assert_eq!(
        csrf.len(),
        64,
        "the hidden field is a session csrf hex: {csrf}"
    );
    assert!(
        csrf.chars().all(|c| c.is_ascii_hexdigit()),
        "the hidden field is hex: {csrf}"
    );
}

#[tokio::test]
async fn shell_login_form_sets_the_session_cookie_and_a_bad_token_sets_none() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-login");
    let good = shell_login_request(
        &format!("token={}", hex(&OPERATOR_TOKEN)),
        Some("http://console.test"),
        None,
    );
    let (status, headers, _) = send_text(fixture.app(), good).await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "the form lands back on the shell"
    );
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/shell")
    );
    let cookie = headers
        .get(header::SET_COOKIE)
        .expect("the session cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cookie.starts_with("summrise_session="), "{cookie}");
    assert!(cookie.contains("HttpOnly"), "{cookie}");
    assert!(cookie.contains("SameSite=Lax"), "{cookie}");

    // The Secure bit is the shared construction's, not the shell's own judgement: under the
    // same headers `/auth`'s cookie carries the same bit.
    let mut auth = post_json("/auth", json!({ "token": hex(&OPERATOR_TOKEN) }));
    auth.headers_mut()
        .insert(header::HOST, "console.test".parse().expect("a host"));
    auth.headers_mut().insert(
        header::ORIGIN,
        "http://console.test".parse().expect("an origin"),
    );
    let (status, auth_headers, _) = send_text(fixture.app(), auth).await;
    assert_eq!(status, StatusCode::OK);
    let auth_cookie = auth_headers
        .get(header::SET_COOKIE)
        .expect("the /auth cookie")
        .to_str()
        .expect("a cookie is ASCII");
    assert_eq!(
        cookie.contains("; Secure"),
        auth_cookie.contains("; Secure"),
        "shell and /auth agree on Secure: {cookie} vs {auth_cookie}"
    );

    let bad = shell_login_request(
        &format!("token={}", "00".repeat(32)),
        Some("http://console.test"),
        None,
    );
    let (status, headers, body) = send_text(fixture.app(), bad).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(
        headers.get(header::SET_COOKIE).is_none(),
        "a bad token sets no cookie"
    );
    let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
    assert_eq!(refused["error"], json!("unauthorized"));
}

#[tokio::test]
async fn shell_login_origin_gate_refuses_cross_origin_and_named_fetch_sites() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-login-origin");
    let good_token = format!("token={}", hex(&OPERATOR_TOKEN));
    let bad_token = format!("token={}", "00".repeat(32));

    // The sign-in mirror of the /auth predicate (CSRF-1 phase 2), judged before the credential:
    // a present Origin must match the expected set, and an absent one defers to Sec-Fetch-Site,
    // where only `same-origin` passes. Every refusal is the origin code, sets no cookie, and
    // mints nothing - even with the right token in the body.
    for (label, request) in [
        (
            "a foreign Origin",
            shell_login_request(&good_token, Some("https://evil.example"), None),
        ),
        (
            "no Origin and a cross-site fetch",
            shell_login_request(&good_token, None, Some("cross-site")),
        ),
        (
            "no Origin and a same-site fetch",
            shell_login_request(&good_token, None, Some("same-site")),
        ),
    ] {
        let (status, headers, body) = send_text(fixture.app(), request).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label}");
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label} sets no cookie"
        );
        let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        assert_eq!(refused["error"], json!("csrf_origin_refused"), "{label}");
    }

    // Past the origin gate, the credential decides: a matching Origin outranks a cross-site
    // fetch marker, and a same-origin marker reaches the credential check too - a bad token
    // is the credential's 401, never the origin code.
    for (label, request) in [
        (
            "no Origin and a same-origin fetch, bad token",
            shell_login_request(&bad_token, None, Some("same-origin")),
        ),
        (
            "a matching Origin over a cross-site fetch, bad token",
            shell_login_request(&bad_token, Some("http://console.test"), Some("cross-site")),
        ),
        (
            "neither marker, bad token",
            shell_login_request(&bad_token, None, None),
        ),
    ] {
        let (status, headers, body) = send_text(fixture.app(), request).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{label}");
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label} sets no cookie"
        );
        let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        assert_eq!(refused["error"], json!("unauthorized"), "{label}");
    }

    // Neither marker with the right token is the non-browser path: it signs in.
    let (status, headers, _) =
        send_text(fixture.app(), shell_login_request(&good_token, None, None)).await;
    assert_eq!(status, StatusCode::SEE_OTHER, "neither marker, good token");
    assert!(
        headers.get(header::SET_COOKIE).is_some(),
        "a session is minted"
    );
}

#[tokio::test]
async fn shell_logout_without_or_with_a_wrong_csrf_is_refused_and_the_session_survives() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-logout-refused");
    let cookie = sign_in_cookie(&fixture).await;
    for (label, form) in [
        ("no csrf field", "".to_owned()),
        ("a short csrf", "csrf=deadbeef".to_owned()),
        ("a wrong csrf", format!("csrf={}", "00".repeat(32))),
    ] {
        let (status, headers, body) =
            send_text(fixture.app(), shell_logout_request(&cookie, &form)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label}");
        let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
        // The token gate's code, not the origin gate's: the request carried a matching Origin,
        // so this refusal is the handler's own, and the two stay distinguishable on the wire.
        assert_eq!(refused["error"], json!("csrf_token_refused"), "{label}");
        assert!(
            headers.get(header::SET_COOKIE).is_none(),
            "{label} clears nothing"
        );
        assert!(
            session_authenticated(&fixture, &cookie).await,
            "{label} leaves the session alive"
        );
    }
}

#[tokio::test]
async fn shell_logout_with_the_session_csrf_ends_the_session() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-logout");
    let cookie = sign_in_cookie(&fixture).await;
    let token = unhex_32(cookie.split('=').nth(1).expect("the cookie token"));
    let token_hash = hex(&Sha256::digest(token));
    let stored =
        fs::read_to_string(fixture.config.data.join("sessions.json")).expect("the session store");
    assert!(
        stored.contains(&token_hash),
        "the session is stored: {stored}"
    );

    let csrf = shell_csrf_hex(&fixture, &cookie).await;
    let (status, headers, _) = send_text(
        fixture.app(),
        shell_logout_request(&cookie, &format!("csrf={csrf}")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "the form lands back on the shell"
    );
    assert_eq!(
        headers
            .get(header::LOCATION)
            .and_then(|value| value.to_str().ok()),
        Some("/shell")
    );
    let cleared = headers
        .get(header::SET_COOKIE)
        .expect("the clearing cookie")
        .to_str()
        .expect("a cookie is ASCII")
        .to_owned();
    assert!(cleared.starts_with("summrise_session=;"), "{cleared}");
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    assert!(cleared.contains("HttpOnly"), "{cleared}");
    assert!(cleared.contains("SameSite=Lax"), "{cleared}");

    assert!(
        !session_authenticated(&fixture, &cookie).await,
        "the ended session is not a session"
    );
    let stored =
        fs::read_to_string(fixture.config.data.join("sessions.json")).expect("the session store");
    assert!(
        !stored.contains(&token_hash),
        "the token hash is gone from the store"
    );
}

#[tokio::test]
async fn a_csrf_value_from_another_session_does_not_log_this_session_out() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-logout-foreign");
    let cookie_a = sign_in_cookie(&fixture).await;
    let cookie_b = sign_in_cookie(&fixture).await;
    assert_ne!(cookie_a, cookie_b, "two sign-ins are two sessions");
    let csrf_b = shell_csrf_hex(&fixture, &cookie_b).await;

    let (status, _, body) = send_text(
        fixture.app(),
        shell_logout_request(&cookie_a, &format!("csrf={csrf_b}")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let refused: Value = serde_json::from_str(&body).expect("the refusal is JSON");
    assert_eq!(refused["error"], json!("csrf_token_refused"));
    assert!(
        session_authenticated(&fixture, &cookie_a).await,
        "A survives B's token"
    );
    assert!(
        session_authenticated(&fixture, &cookie_b).await,
        "B is untouched too"
    );
}

#[tokio::test]
async fn the_react_page_and_events_are_unchanged_with_the_rust_shell_on() {
    let _shell = shell_flag(true);
    let fixture = Fixture::new("rust-shell-alongside-react");
    for uri in ["/", "/app"] {
        let (status, _, page) =
            send_text(fixture.app(), matrix_request("GET", uri, None, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert!(
            page.contains("id=\"root\""),
            "{uri} is still the React workspace"
        );
        assert!(page.contains("<title>"), "{uri} still carries its title");
    }
    let reply = probe(
        fixture.app(),
        matrix_request("GET", "/events", None, None),
        BodyRead::Read,
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::UNAUTHORIZED,
        "the shell flag opens no page gate"
    );
}
