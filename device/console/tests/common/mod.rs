//! Helpers shared across the console integration-test topic modules: fixtures,
//! signing keys, the in-process test server and device-channel plumbing.

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use axum::Router;
use ed25519_dalek::Signer;
use ed25519_dalek::SigningKey;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use std::fs;
use std::net::Ipv4Addr;
use std::net::SocketAddr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use summrise_console::AccessConfig;
use summrise_console::Config;
use summrise_console::Console;
use summrise_console::OpsPolicy;
use summrise_console::SubkeyConfig;
use summrise_console::testing;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;

pub(crate) const OPERATOR_TOKEN: [u8; 32] = [0x11; 32];

pub(crate) const GRANT_SEED: [u8; 32] = [0x22; 32];

/// The epoch subkey the [`Fixture::with_subkey`] deployment mints with.
pub(crate) const SUBKEY_SEED: [u8; 32] = [0x23; 32];

/// The throwaway Access team the unit tests under `src/access.rs` already use: this file signs its
/// own assertions with the same fixture key, so a page test meets the verifier the deployment runs.
pub(crate) const ACCESS_AUDIENCE: &str = "test-audience-tag";

pub(crate) const ACCESS_ISSUER: &str = "https://test-team.cloudflareaccess.com";

pub(crate) const ACCESS_JWKS: &str = include_str!("../fixtures/access-test-jwks.json");

pub(crate) const START_MS: u64 = 1_000_000;

pub(crate) const DAY_MS: u64 = 24 * 60 * 60 * 1000;

pub(crate) const MINUTE_MS: u64 = 60 * 1000;

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A uniquely named directory under the system temp directory, removed when dropped.
pub(crate) struct TempDir {
    pub(crate) path: PathBuf,
}

impl TempDir {
    pub(crate) fn new(label: &str) -> Self {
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

    pub(crate) fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) struct Fixture {
    pub(crate) _dir: TempDir,
    pub(crate) config: Config,
    pub(crate) console: Console,
    pub(crate) clock: Arc<AtomicU64>,
}

impl Fixture {
    pub(crate) fn new(label: &str) -> Self {
        Self::with_options(label, Duration::from_secs(30), None)
    }

    /// A console whose `/mcp` wait is short enough for a test to observe the timeout.
    pub(crate) fn with_timeout(label: &str, mcp_timeout: Duration) -> Self {
        Self::with_options(label, mcp_timeout, None)
    }

    /// A console whose audit rotates after a few lines instead of 8 MiB.
    pub(crate) fn with_audit_cap(label: &str, audit_max_bytes: u64) -> Self {
        Self::with_options(label, Duration::from_secs(30), Some(audit_max_bytes))
    }

    pub(crate) fn with_options(
        label: &str,
        mcp_timeout: Duration,
        audit_max_bytes: Option<u64>,
    ) -> Self {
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
            subkey: None,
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
    pub(crate) fn with_mesh_broker(label: &str, broker: &str) -> Self {
        let mut fixture = Self::new(label);
        let mut config = fixture.config.clone();
        config.mesh_broker = Some(broker.to_owned());
        let reader = fixture.clock.clone();
        fixture.console = Console::load_with_clock(&config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads with the broker");
        fixture.config = config;
        fixture
    }

    /// A console whose deployment has an epoch subkey: the root signs the certificate for the
    /// workspace epoch in force, and the console loads the subkey's key and certificate files.
    ///
    /// Epoch-bearing grants it mints are signed by the subkey and carry its certificate; the root
    /// stays the chain anchor and still signs the legacy epoch-0 grants.
    pub(crate) fn with_subkey(label: &str) -> Self {
        let mut fixture = Self::new(label);
        let stored: Value = serde_json::from_str(
            &fs::read_to_string(fixture._dir.join("data").join("workspace.json"))
                .expect("the workspace is persisted"),
        )
        .expect("valid workspace JSON");
        let epoch = stored["grant_epoch"].as_u64().expect("an epoch");
        let certificate = summrise_protocol::sign_subkey(
            &SigningKey::from_bytes(&GRANT_SEED),
            epoch,
            &SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
            START_MS,
        );
        let key_file = fixture._dir.join("subkey.key");
        write_key(&key_file, &SUBKEY_SEED);
        let certificate_file = fixture._dir.join("subkey.json");
        fs::write(
            &certificate_file,
            serde_json::to_vec(&certificate).expect("a certificate"),
        )
        .expect("the certificate is written");
        let mut config = fixture.config.clone();
        config.subkey = Some(SubkeyConfig {
            key_file,
            certificate_file,
            min_epoch: 0,
        });
        let clock = fixture.clock.clone();
        fixture.console = Console::load_with_clock(&config, move || clock.load(Ordering::Relaxed))
            .expect("the console reloads with the subkey");
        fixture.config = config;
        fixture
    }

    /// A console with Cloudflare Access configured the way the deployment has it: three facts and a
    /// pinned JWKS on disk. The key that signs the tests' assertions is the one the JWKS names.
    pub(crate) fn with_access(label: &str) -> Self {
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
    pub(crate) fn with_trusted_proxy(label: &str, proxy: Ipv4Addr) -> Self {
        let mut fixture = Self::new(label);
        let mut config = fixture.config.clone();
        config.trusted_proxy = Some(proxy.into());
        let reader = fixture.clock.clone();
        fixture.console = Console::load_with_clock(&config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads with the trusted proxy");
        fixture.config = config;
        fixture
    }

    pub(crate) fn app(&self) -> Router {
        self.console.router()
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    pub(crate) fn advance_ms(&self, milliseconds: u64) {
        self.clock.fetch_add(milliseconds, Ordering::Relaxed);
    }

    /// Reload from the same files with the same injected clock: a restart must not move time.
    pub(crate) fn restart(&self) -> Console {
        let reader = self.clock.clone();
        Console::load_with_clock(&self.config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads from its own files")
    }

    pub(crate) async fn authenticate(&self) -> String {
        authenticate_on(&self.console).await
    }

    /// A real member session: seed a join code in the console's own store, then spend it on the
    /// kept `/join` route. `/members/join-codes` moved to the control role (C3), so the code is
    /// seeded through the test-only `testing` seam instead of the removed HTTP route.
    pub(crate) async fn member_session(&self) -> String {
        let (code, _expires) =
            testing::seed_join_code(&self.console, summrise_console::workspace::Role::Member, self.now_ms())
                .await
                .expect("a join code is seeded");
        let (status, body) = send(self.app(), post_json("/join", json!({ "code": code }))).await;
        assert_eq!(status, StatusCode::OK, "join: {body}");
        body["token"]
            .as_str()
            .expect("a member session token")
            .to_owned()
    }

    /// Seed one outstanding enrollment code, as `POST /enroll` did before C3b removed the route.
    pub(crate) async fn enroll(&self, _session: &str) -> (String, u64) {
        testing::seed_enrollment_code(&self.console, self.now_ms())
            .await
            .expect("an enrollment code is seeded")
    }

    /// Register a device as `POST /devices` did before C3b removed the route: the registry row
    /// (with the channel token's hash) and the `register` audit row are seeded through the
    /// test-only `testing` seam. The exact token is returned so a channel test can present it.
    pub(crate) async fn register(&self, key: &SigningKey) -> (String, String) {
        let session = self.authenticate().await;
        let _ = session;
        let token = registration_token();
        let id = testing::seed_device(
            &self.console,
            &public_hex(key),
            None,
            &token,
            self.now_ms(),
        )
        .await
        .expect("the test device registers");
        (id, hex(&token))
    }

    /// Register a device already carrying a display name.
    ///
    /// Device naming moved to the control role with the removal of `POST /fleet/:id/name` (C3b);
    /// the console's aggregate door still resolves names, so tests seed the name directly.
    pub(crate) async fn register_named(&self, key: &SigningKey, name: &str) -> (String, String) {
        let token = registration_token();
        let id = testing::seed_device(
            &self.console,
            &public_hex(key),
            Some(name),
            &token,
            self.now_ms(),
        )
        .await
        .expect("the test device registers");
        (id, hex(&token))
    }

    pub(crate) async fn create_grant(
        &self,
        session: &str,
        device_id: &str,
        expires_in_s: u64,
    ) -> Value {
        self.create_grant_with_tools(session, device_id, &["files.read"], expires_in_s)
            .await
    }

    pub(crate) async fn create_grant_with_tools(
        &self,
        session: &str,
        device_id: &str,
        tools: &[&str],
        expires_in_s: u64,
    ) -> Value {
        self.create_grant_with_flag(session, device_id, tools, expires_in_s, false)
            .await
    }

    pub(crate) async fn create_grant_with_flag(
        &self,
        session: &str,
        device_id: &str,
        tools: &[&str],
        expires_in_s: u64,
        allow_destructive: bool,
    ) -> Value {
        let _ = session;
        testing::seed_grant(
            &self.console,
            device_id,
            tools,
            expires_in_s,
            allow_destructive,
            self.now_ms(),
        )
        .await
        .expect("the grant is signed")
    }

    /// `POST /tokens`: the operator's permanent-token mint, with every field named.
    pub(crate) async fn create_token(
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
    pub(crate) async fn create_token_with_expiry(
        &self,
        session: &str,
        device_id: &str,
        name: &str,
        tools: &[&str],
        allow_destructive: bool,
        expires_in_s: Option<u64>,
    ) -> (StatusCode, Value) {
        let _ = session;
        let role = summrise_console::workspace::Role::Admin;
        match testing::seed_token(
            &self.console,
            name,
            Some(device_id),
            None,
            tools,
            &[],
            allow_destructive,
            expires_in_s,
            role,
            self.now_ms(),
        )
        .await
        {
            Ok(body) => (StatusCode::CREATED, body),
            Err(error) => (
                StatusCode::BAD_REQUEST,
                json!({ "error": "seed_refused", "detail": error }),
            ),
        }
    }

    /// An aggregate token, as `POST /tokens` minted it before C3b removed the route: an explicit
    /// device list, no single device, seeded through the test-only `testing` seam.
    pub(crate) async fn create_aggregate_token(
        &self,
        session: &str,
        name: &str,
        device_ids: &[String],
        tools: &[&str],
    ) -> (StatusCode, Value) {
        let _ = session;
        let role = summrise_console::workspace::Role::Admin;
        match testing::seed_token(
            &self.console,
            name,
            None,
            Some(device_ids),
            tools,
            &[],
            false,
            None,
            role,
            self.now_ms(),
        )
        .await
        {
            Ok(body) => (StatusCode::CREATED, body),
            Err(error) => (
                StatusCode::BAD_REQUEST,
                json!({ "error": "seed_refused", "detail": error }),
            ),
        }
    }

    /// `POST /tokens/:id/rotate`: replace one token's secret, keeping its scope.
    pub(crate) async fn rotate_token(&self, session: &str, id: &str) -> (StatusCode, Value) {
        send(
            self.app(),
            post_json_bearer(&format!("/tokens/{id}/rotate"), session, json!({})),
        )
        .await
    }
}

/// The connection's peer address, exactly as axum's connect-info service inserts it before routing.
pub(crate) fn from_peer(request: Request<Body>, peer: Ipv4Addr) -> Request<Body> {
    let mut request = request;
    request
        .extensions_mut()
        .insert(ConnectInfo(SocketAddr::from((peer, 40_000))));
    request
}

pub(crate) fn get(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("GET").uri(uri);
    if let Some(session) = session {
        request = request.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    request.body(Body::empty()).expect("the request builds")
}

pub(crate) fn delete(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("DELETE").uri(uri);
    if let Some(session) = session {
        request = request.header(header::AUTHORIZATION, format!("Bearer {session}"));
    }
    request.body(Body::empty()).expect("the request builds")
}

pub(crate) fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("the request builds")
}

pub(crate) fn post_json_bearer(uri: &str, session: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::from(body.to_string()))
        .expect("the request builds")
}

pub(crate) async fn authenticate_on(console: &Console) -> String {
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

pub(crate) async fn send(app: Router, request: Request<Body>) -> (StatusCode, Value) {
    let (status, _headers, value) = send_with_headers(app, request).await;
    (status, value)
}

/// [`send`] with the response headers, for the one refusal that carries `Retry-After`.
pub(crate) async fn send_with_headers(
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
pub(crate) const BODY_LIMIT: usize = 8 << 20;

/// [`send_with_headers`] for a response that is not JSON: the operator page is HTML.
pub(crate) async fn send_text(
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

pub(crate) fn write_key(path: &Path, bytes: &[u8; 32]) {
    fs::write(path, format!("{}\n", hex(bytes))).expect("the key file is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .expect("the test key is private");
    }
}

pub(crate) fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

pub(crate) fn public_hex(key: &SigningKey) -> String {
    hex(&key.verifying_key().to_bytes())
}

/// One deterministic channel token for a seeded test device: unique per call so two devices never
/// share a token, never zero so a "wrong token" test differs from an absent one.
pub(crate) fn registration_token() -> [u8; 32] {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut token = [0x5a_u8; 32];
    token[..8].copy_from_slice(&sequence.to_le_bytes());
    token
}

/// The exact body a device sends to register: a code, its clock, and a signature over
/// `register\n{id}\n{code}\n{ts_ms}`.
pub(crate) fn registration_body(key: &SigningKey, code: &str, ts_ms: u64) -> Value {
    let id = public_hex(key);
    registration_body_signed_by(key, &id, code, ts_ms)
}

pub(crate) fn registration_body_signed_by(
    signer: &SigningKey,
    id: &str,
    code: &str,
    ts_ms: u64,
) -> Value {
    let message = format!("register\n{id}\n{code}\n{ts_ms}");
    json!({
        "id": id,
        "public_key": public_hex(signer),
        "code": code,
        "ts_ms": ts_ms,
        "signature": hex(&signer.sign(message.as_bytes()).to_bytes()),
    })
}

pub(crate) fn decode_signature(hex_signature: &str) -> ed25519_dalek::Signature {
    let bytes: Vec<u8> = (0..hex_signature.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&hex_signature[index..index + 2], 16).expect("hex"))
        .collect();
    let array: [u8; 64] = bytes.try_into().expect("a 64-byte signature");
    ed25519_dalek::Signature::from_bytes(&array)
}

pub(crate) async fn register_fixture_device(fixture: &Fixture, key: &SigningKey) -> String {
    fixture.register(key).await.0
}

/// Wait until the console's `/health` counts at least one connected device.
///
/// The `/fleet` row that used to be the presence barrier moved to the control role (C3), so the
/// kept console tests observe the same channel-presence decision through `/health`'s `online`
/// count instead. A single-device test sees `online` go from 0 to 1 when its channel is counted.
pub(crate) async fn wait_until_online(
    app: Router,
    _session: &str,
    _device_id: &str,
) -> Value {
    for _ in 0..100 {
        let (status, health) = send(app.clone(), get("/health", None)).await;
        if status == StatusCode::OK && health["online"].as_u64().unwrap_or(0) >= 1 {
            return health;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the channel never counted as online in /health");
}

/// Wait until the console has processed the dropped socket and `/health` counts no online device.
pub(crate) async fn wait_until_offline(
    app: Router,
    _session: &str,
    _device_id: &str,
) -> Value {
    for _ in 0..100 {
        let (status, health) = send(app.clone(), get("/health", None)).await;
        if status == StatusCode::OK && health["online"] == json!(0) {
            return health;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the dropped channel still counts as online in /health");
}

// ---- the device channel and the operator's /mcp proxy -------------------------------------------

pub(crate) type DeviceSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The real listener the WebSocket tests need: axum's upgrade hands the socket to a task, which a
/// tower `oneshot` cannot do.
pub(crate) struct TestServer {
    pub(crate) addr: std::net::SocketAddr,
    pub(crate) shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub(crate) handle: tokio::task::JoinHandle<()>,
}

impl TestServer {
    pub(crate) async fn start(console: &Console) -> Self {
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

pub(crate) async fn open_channel(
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

pub(crate) fn http_status(error: &tungstenite::Error) -> Option<u16> {
    match error {
        tungstenite::Error::Http(response) => Some(response.status().as_u16()),
        _ => None,
    }
}

pub(crate) async fn next_message(socket: &mut DeviceSocket) -> WsMessage {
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
pub(crate) async fn next_json_raw(socket: &mut DeviceSocket) -> Value {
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
pub(crate) async fn next_json(socket: &mut DeviceSocket) -> Value {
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
pub(crate) fn frame_tool(frame: &Value) -> Option<&str> {
    if frame.get("mcp")?.get("method")?.as_str()? != "tools/call" {
        return None;
    }
    frame.get("mcp")?.get("params")?.get("name")?.as_str()
}

/// The arguments object of a `tools/call` frame.
pub(crate) fn frame_arguments(frame: &Value) -> &Value {
    frame
        .get("mcp")
        .and_then(|mcp| mcp.get("params"))
        .and_then(|params| params.get("arguments"))
        .unwrap_or(&Value::Null)
}

/// The transaction a call frame carries, when it carries one.
pub(crate) fn frame_txn(frame: &Value) -> Option<&str> {
    frame_arguments(frame).get("txn")?.as_str()
}

/// The next frame must be the console beginning a transaction; returns it and its purpose.
pub(crate) async fn expect_begin(socket: &mut DeviceSocket) -> (Value, String) {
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
pub(crate) async fn answer_begin(socket: &mut DeviceSocket, frame: &Value, txn: &str) {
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

/// Answer a `txn.begin` with the device's already-open refusal, naming the record it kept.
///
/// A restart leaves the console's holder on the device; the refusal carries the open id and the
/// purpose it declared in `structuredContent`, which is what lets a restarted console recover.
pub(crate) async fn answer_already_open(
    socket: &mut DeviceSocket,
    frame: &Value,
    txn: &str,
    purpose: &str,
) {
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
pub(crate) async fn expect_call(socket: &mut DeviceSocket, tool: &str) -> Value {
    let frame = next_json_raw(socket).await;
    assert_eq!(
        frame_tool(&frame),
        Some(tool),
        "the device expected {tool}: {frame}"
    );
    frame
}

/// Answer a `tools/call` with a successful text result.
pub(crate) async fn answer_tool(socket: &mut DeviceSocket, frame: &Value, body: Value) {
    answer(
        socket,
        frame,
        tools_call_answer(frame["id"].clone(), &body.to_string(), false),
    )
    .await;
}

/// Answer a `tools/call` with MCP's tool-level failure (`isError: true`), as a device refuses.
pub(crate) async fn answer_refused(socket: &mut DeviceSocket, frame: &Value, sentence: &str) {
    answer(
        socket,
        frame,
        tools_call_answer(frame["id"].clone(), sentence, true),
    )
    .await;
}

pub(crate) async fn answer(socket: &mut DeviceSocket, frame: &Value, result: Value) {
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
pub(crate) fn tools_call_answer(id: Value, text: &str, is_error: bool) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        },
    })
}

// ---- the audit index --------------------------------------------------------------------------

/// Every audit line across the one rotation and the current file, oldest first.
pub(crate) fn audit_lines(fixture: &Fixture) -> Vec<Value> {
    jsonl_lines(fixture, "audit")
}

/// Every denial line across the one rotation and the current file, oldest first.
pub(crate) fn denial_lines(fixture: &Fixture) -> Vec<Value> {
    jsonl_lines(fixture, "denials")
}

/// Every line of one of the console's records (`audit.db`, `denials.db`), oldest first.
pub(crate) fn jsonl_lines(fixture: &Fixture, stem: &str) -> Vec<Value> {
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

// ---- the denial index -------------------------------------------------------------------------

/// Write `lines` into the console's record without going through the writer. The name is the old
/// JSONL name (`audit.jsonl` or `audit.1.jsonl`); both name the one record now.
pub(crate) fn seed_audit_file(fixture: &Fixture, name: &str, lines: &[Value]) {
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

/// One token record as persisted in `<data>/tokens.json`, found by id.
///
/// The token CRUD/list routes moved to the control role (C3), so a kept console test that needs a
/// token fact reads the registry file the console still writes to.
pub(crate) fn stored_token(fixture: &Fixture, id: &str) -> Value {
    let text = fs::read_to_string(fixture.config.data.join("tokens.json"))
        .expect("the tokens file is readable");
    let records: Vec<Value> = serde_json::from_str(&text).expect("the tokens file is JSON");
    records
        .into_iter()
        .find(|record| record["id"] == json!(id))
        .unwrap_or_else(|| panic!("the token {id} is in the registry"))
}

/// Remove a seeded token's record from `<data>/tokens.json`.
///
/// This is the state a successful `DELETE /tokens/:id` leaves (the registry keeps no revoked flag,
/// the record is gone). The caller reloads the console: `fixture.console = fixture.restart()`.
pub(crate) fn drop_token_record(fixture: &Fixture, id: &str) {
    let path = fixture.config.data.join("tokens.json");
    let text = fs::read_to_string(&path).expect("the tokens file is readable");
    let mut records: Vec<Value> = serde_json::from_str(&text).expect("the tokens file is JSON");
    records.retain(|record| record["id"] != json!(id));
    fs::write(
        &path,
        serde_json::to_string(&records).expect("the tokens file serializes"),
    )
    .expect("the token record is removed");
}

/// The audit lines as text, for "no body was logged" checks.
pub(crate) fn audit_text(fixture: &Fixture) -> String {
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
pub(crate) async fn connected_device(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
) -> (String, String, DeviceSocket) {
    connected_with(fixture, server, key, None).await
}

/// [`connected_device`] for a device that must carry a display name; see [`Fixture::register_named`].
pub(crate) async fn connected_device_named(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
    name: &str,
) -> (String, String, DeviceSocket) {
    connected_with(fixture, server, key, Some(name)).await
}

async fn connected_with(
    fixture: &Fixture,
    server: &TestServer,
    key: &SigningKey,
    name: Option<&str>,
) -> (String, String, DeviceSocket) {
    let (device_id, token) = match name {
        Some(name) => fixture.register_named(key, name).await,
        None => fixture.register(key).await,
    };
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
pub(crate) async fn present_device(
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
pub(crate) async fn pinned_device(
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

/// Register `names` on a device's channel, as a real device does.
pub(crate) async fn register_services(device: &mut DeviceSocket, names: &[&str]) {
    device
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": names } }).to_string(),
        ))
        .await
        .expect("the registration is sent");
}

// ---- the standard MCP endpoint -------------------------------------------------------------------

/// Lowercase hex, as the grant header carries it.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub(crate) fn standard_request(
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
pub(crate) fn post_standard(device_id: &str, grant: &Value, body: Value) -> Request<Body> {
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
pub(crate) fn post_token(device_id: &str, token: &str, body: Value) -> Request<Body> {
    standard_request(
        device_id,
        Some(&format!("Bearer {token}")),
        Some("application/json"),
        Some("application/json, text/event-stream"),
        Body::from(body.to_string()),
    )
}

pub(crate) fn aggregate_request(token: &str, body: Value) -> Request<Body> {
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
pub(crate) fn aggregate_call(token: &str, id: u64, device: &str) -> Request<Body> {
    aggregate_request(
        token,
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "files.read", "arguments": {"path": "routed", "device": device}}
        }),
    )
}

pub(crate) async fn aggregate_token_for(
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

pub(crate) fn ping_request() -> Value {
    json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" })
}

pub(crate) async fn answer_error(socket: &mut DeviceSocket, frame: &Value, error: Value) {
    let reply = json!({ "id": frame["id"].clone(), "error": error });
    socket
        .send(WsMessage::Text(reply.to_string()))
        .await
        .expect("the device answers");
}

pub(crate) fn get_with_cookie(uri: &str, cookie: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("the request builds")
}

/// The session cookie a JSON sign-in sets; the cookie is the credential every operator route takes.
pub(crate) async fn sign_in_cookie(fixture: &Fixture) -> String {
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

// ---- the machine's own record, and the window the page draws of it ------------------------------

/// One `journal.read` answer as the device sends it: both ends of the retained journal, the window's
/// rows, and whether an older retained row exists.
pub(crate) fn journal_read_answer(
    oldest_seq: u64,
    last_seq: u64,
    rows: Value,
    more: bool,
) -> Value {
    json!({
        "journal": true,
        "oldest_seq": oldest_seq,
        "last_seq": last_seq,
        "rows": rows,
        "more": more,
    })
}

// ---- the terminal stream: the page's one open connection per session --------------------------

/// A raw HTTP/1.1 GET whose body is read as it arrives.
///
/// The SSE route never ends on its own while a session is live, so a tower `oneshot` (which waits
/// for the whole body) cannot see it; this is the smallest client that can, and it reads the same
/// socket the browser does.
pub(crate) async fn raw_get(server: &TestServer, path: &str, headers: &str, until: &str) -> String {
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

pub(crate) fn bearer(session: &str) -> String {
    format!("Authorization: Bearer {session}\r\n")
}

/// One tool's text answer, as a device sends it: the MCP content envelope around JSON.
pub(crate) fn tool_result(value: Value) -> Value {
    json!({ "content": [{ "type": "text", "text": value.to_string() }], "isError": false })
}

// ---- the live activity stream: a person reads what the AI did --------------------------------

/// Read an open SSE connection until `needle` appears (or five seconds pass).
pub(crate) async fn read_until(
    socket: &mut tokio::net::TcpStream,
    seen: &mut String,
    needle: &str,
) {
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

/// Like [`read_until`], but only after `from`: one capture's event, not the previous capture's.
///
/// The stream is one connection for the page's life, so a needle that was already consumed once
/// would otherwise satisfy every later wait.
pub(crate) async fn read_until_after(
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

/// A response that is not JSON: an image's exact bytes and headers.
pub(crate) async fn send_bytes(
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

pub(crate) async fn open_events(server: &TestServer, session: &str) -> tokio::net::TcpStream {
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

/// Whether a probe reads the answer body. An SSE answer never ends, so its row stops at the status.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyRead {
    Read,
    Drop,
}

pub(crate) struct Answer {
    pub(crate) status: StatusCode,
    pub(crate) headers: axum::http::HeaderMap,
    pub(crate) body: Vec<u8>,
}

impl Answer {
    pub(crate) fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("the answer is JSON")
    }
}

pub(crate) async fn probe(app: Router, request: Request<Body>, read: BodyRead) -> Answer {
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

pub(crate) fn matrix_request(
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

pub(crate) static C1_ENV_LOCK: Mutex<()> = Mutex::new(());

pub(crate) struct C1Env {
    pub(crate) _lock: std::sync::MutexGuard<'static, ()>,
}

impl Drop for C1Env {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_C1_ASSERTIONS");
    }
}

/// Set (or clear) the mint flag before a fixture loads; the guard restores it on drop.
pub(crate) fn c1_assertions(on: bool) -> C1Env {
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

// --------------------------------------------------------------------------------------------
// P4-3: the aggregate door consumes the router behind SUMMRISE_P4_ROUTER.
// --------------------------------------------------------------------------------------------

/// `SUMMRISE_P4_ROUTER` is process-wide and read per request, so every test in this section holds
/// this lock for its whole fixture lifetime and clears the flag on drop. The routed door answers
/// what the inline arm answered (except the one deliberate `OutOfScope` row), so a test that meets
/// the flag set still sees today's behavior.
pub(crate) static ROUTER_ENV_LOCK: Mutex<()> = Mutex::new(());

pub(crate) struct RouterEnv {
    pub(crate) _lock: std::sync::MutexGuard<'static, ()>,
}

impl RouterEnv {
    /// Flip the flag between requests: the door reads it per call, never at load.
    pub(crate) fn set(&self, on: bool) {
        if on {
            std::env::set_var("SUMMRISE_P4_ROUTER", "1");
        } else {
            std::env::set_var("SUMMRISE_P4_ROUTER", "0");
        }
    }
}

impl Drop for RouterEnv {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_P4_ROUTER");
    }
}

pub(crate) fn router_env() -> RouterEnv {
    let lock = ROUTER_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::env::set_var("SUMMRISE_P4_ROUTER", "0");
    RouterEnv { _lock: lock }
}
