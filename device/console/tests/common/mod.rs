//! Helpers shared across the console integration-test topic modules: fixtures,
//! signing keys, the in-process test server and device-channel plumbing.

use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use axum::Router;
use ed25519_dalek::SigningKey;
use futures_util::SinkExt;
use futures_util::StreamExt;
use serde_json::json;
use serde_json::Value;
use std::fs;
use std::net::Ipv4Addr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use summrise_console::testing;
use summrise_console::Config;
use summrise_console::Console;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;

pub(crate) const OPERATOR_TOKEN: [u8; 32] = [0x11; 32];

pub(crate) const GRANT_SEED: [u8; 32] = [0x22; 32];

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
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
        };
        let clock = Arc::new(AtomicU64::new(START_MS));
        let reader = clock.clone();
        let console = Console::load_with_clock(&config, move || reader.load(Ordering::Relaxed))
            .expect("the fixture console loads");
        Self {
            _dir: dir,
            console,
            clock,
            config,
        }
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

    /// Register a device as `POST /devices` did before C3b removed the route: the registry row
    /// (with the channel token's hash) and the `register` audit row are seeded through the
    /// test-only `testing` seam. The exact token is returned so a channel test can present it.
    pub(crate) async fn register(&self, key: &SigningKey) -> (String, String) {
        let session = self.authenticate().await;
        let _ = session;
        let token = registration_token();
        let id = testing::seed_device(&self.console, &public_hex(key), None, &token, self.now_ms())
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
}

pub(crate) fn get(uri: &str, session: Option<&str>) -> Request<Body> {
    let mut request = Request::builder().method("GET").uri(uri);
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

pub(crate) async fn register_fixture_device(fixture: &Fixture, key: &SigningKey) -> String {
    fixture.register(key).await.0
}

/// Wait until the console's `/health` counts at least one connected device.
///
/// The `/fleet` row that used to be the presence barrier moved to the control role (C3), so the
/// kept console tests observe the same channel-presence decision through `/health`'s `online`
/// count instead. A single-device test sees `online` go from 0 to 1 when its channel is counted.
pub(crate) async fn wait_until_online(app: Router, _session: &str, _device_id: &str) -> Value {
    for _ in 0..100 {
        let (status, health) = send(app.clone(), get("/health", None)).await;
        if status == StatusCode::OK && health["online"].as_u64().unwrap_or(0) >= 1 {
            return health;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the channel never counted as online in /health");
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

/// Whether a probe reads the answer body. Every remaining route answers a bounded body.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyRead {
    Read,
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

pub(crate) fn get_with_cookie(uri: &str, cookie: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .expect("the request builds")
}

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
