//! The server-side two-workspace denial matrix.
//!
//! These are HTTP-level tests: an in-process router, real session cookies and bearer tokens, and
//! the module-level `*_for` stores loaded from the current on-disk format. Workspace B is a second
//! local workspace whose owner hex is written into the same data directory, so every request below
//! is a request to ONE console asking for a resource it does not own — the guessed id, replayed
//! code or foreign token an attacker would actually send. The A-path twin runs in the same test so
//! a blanket refusal cannot masquerade as an ownership check.

use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use summrise_console::{AccessConfig, Config, Console, OpsPolicy, ACCESS_HEADER};
use summrise_protocol::enrollment::EnrollmentEnvelope;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;

const OPERATOR_TOKEN: [u8; 32] = [0x31; 32];
const GRANT_SEED: [u8; 32] = [0x32; 32];
/// The epoch subkey the subkey fixture mints with.
const SUBKEY_SEED: [u8; 32] = [0x33; 32];
const START_MS: u64 = 1_000_000;
const DEVICE_A_KEY: u8 = 0xa1;
const DEVICE_B_KEY: u8 = 0xb2;

const ACCESS_AUDIENCE: &str = "test-audience-tag";
const ACCESS_ISSUER: &str = "https://test-team.cloudflareaccess.com";
const ACCESS_KEY_PEM: &str = include_str!("fixtures/access-test-key.pem");
const ACCESS_JWKS: &str = include_str!("fixtures/access-test-jwks.json");

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "summrise-console-ws-{}-{unique}-{label}",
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

/// A real loopback listener: axum's WebSocket upgrade hands the socket to a spawned task, which a
/// tower `oneshot` cannot drive. This is the same shape the console suite uses for device channels.
type DeviceSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct TestServer {
    addr: SocketAddr,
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

async fn open_channel(server: &TestServer, device_id: &str, token: &str) -> DeviceSocket {
    let mut request = format!("ws://{}/devices/{device_id}/channel", server.addr)
        .into_client_request()
        .expect("a websocket request");
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("a header value"),
    );
    tokio_tungstenite::connect_async(request)
        .await
        .expect("a real device channel")
        .0
}

/// The same dial, keeping the refusal instead of panicking on it: a denied credential is an HTTP
/// answer to the upgrade, not a socket.
async fn try_open_channel(
    server: &TestServer,
    device_id: &str,
    token: &str,
) -> Result<DeviceSocket, Box<tokio_tungstenite::tungstenite::Error>> {
    let mut request = format!("ws://{}/devices/{device_id}/channel", server.addr)
        .into_client_request()
        .expect("a websocket request");
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().expect("a header value"),
    );
    tokio_tungstenite::connect_async(request)
        .await
        .map(|(socket, _)| socket)
        .map_err(Box::new)
}

/// The HTTP status and exact body text of a refused WebSocket upgrade.
fn http_refusal(error: &tokio_tungstenite::tungstenite::Error) -> (u16, String) {
    match error {
        tokio_tungstenite::tungstenite::Error::Http(response) => (
            response.status().as_u16(),
            response
                .body()
                .as_ref()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                .unwrap_or_default(),
        ),
        other => panic!("expected an HTTP refusal, got {other}"),
    }
}

/// The next call-shaped frame, skipping the console's own journal subscription frame.
async fn next_frame(socket: &mut DeviceSocket) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(8), socket.next())
            .await
            .expect("a device frame arrives")
            .expect("the socket stays open")
            .expect("a websocket message");
        let WsMessage::Text(text) = message else {
            continue;
        };
        let frame: Value = serde_json::from_str(text.as_str()).expect("a JSON frame");
        if frame.get("events").is_some() || frame.get("unsubscribe").is_some() {
            continue;
        }
        return frame;
    }
}

async fn answer_frame(socket: &mut DeviceSocket, frame: &Value, result: Value) {
    let mut result = result;
    result["id"] = frame["id"].clone();
    socket
        .send(WsMessage::Text(result.to_string()))
        .await
        .expect("the device answers");
}

/// Read an SSE route until `until` appears: a stream never ends on its own.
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

/// One independent local workspace with its own data directory and its own persisted id.
struct Fixture {
    _dir: TempDir,
    config: Config,
    console: Console,
    clock: Arc<AtomicU64>,
}

impl Fixture {
    fn new(label: &str) -> Self {
        Self::with_access(label, false)
    }

    fn with_access(label: &str, access: bool) -> Self {
        let dir = TempDir::new(label);
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let token_file = dir.join("operator.token");
        write_private(&token_file, hex(&OPERATOR_TOKEN));
        let grant_key_file = dir.join("grant.key");
        write_private(&grant_key_file, hex(&GRANT_SEED));
        let config = Config {
            operator_token_file: token_file,
            grant_key_file,
            subkey: None,
            data,
            bind: Ipv4Addr::LOCALHOST.into(),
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
        let mut config = config;
        if access {
            let jwks = dir.join("access-jwks.json");
            fs::write(&jwks, ACCESS_JWKS).expect("the pinned JWKS is written");
            config.access = Some(AccessConfig {
                jwks,
                audience: ACCESS_AUDIENCE.to_owned(),
                issuer: ACCESS_ISSUER.to_owned(),
            });
        }
        let clock = Arc::new(AtomicU64::new(START_MS));
        let console = Self::load(&config, &clock);
        Self {
            _dir: dir,
            config,
            console,
            clock,
        }
    }

    fn load(config: &Config, clock: &Arc<AtomicU64>) -> Console {
        let reader = clock.clone();
        Console::load_with_clock(config, move || reader.load(Ordering::Relaxed))
            .expect("the fixture console loads")
    }

    fn reload(&mut self) {
        self.console = Self::load(&self.config, &self.clock);
    }

    /// Give this console an epoch subkey: the root signs the certificate for the workspace
    /// epoch in force and stores it beside the subkey's private seed.
    fn with_subkey(&mut self) {
        let stored: Value = serde_json::from_str(
            &fs::read_to_string(self._dir.join("data").join("workspace.json"))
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
        let key_file = self._dir.join("subkey.key");
        write_private(&key_file, hex(&SUBKEY_SEED));
        let certificate_file = self._dir.join("subkey.json");
        fs::write(
            &certificate_file,
            serde_json::to_vec(&certificate).expect("a certificate"),
        )
        .expect("the certificate is written");
        self.config.subkey = Some(summrise_console::SubkeyConfig {
            key_file,
            certificate_file,
            min_epoch: 0,
        });
        self.reload();
    }

    /// The hex of this console's persisted workspace id — the only identity the test needs, and
    /// the same form the registries write into their owner fields.
    fn workspace_hex(&self) -> String {
        let raw = fs::read_to_string(self._dir.join("data").join("workspace.json"))
            .expect("the workspace id is persisted");
        let stored: Value = serde_json::from_str(&raw).expect("valid workspace JSON");
        stored["id"].as_str().expect("a hex id").to_owned()
    }

    /// Copy the issuer's pending codes into this workspace's data directory before reload, so a
    /// code minted by A is genuinely present (but foreign-owned) in B's store.
    fn copy_codes_from(&mut self, issuer: &Fixture) {
        let bytes = fs::read(issuer._dir.join("data").join("codes.json"))
            .expect("the issuer persisted its codes");
        write_private(
            &self._dir.join("data").join("codes.json"),
            String::from_utf8(bytes).expect("code JSON"),
        );
        self.reload();
    }

    /// Copy the issuer's device registry into this workspace's data directory before reload, so a
    /// channel token minted at A is genuinely present (but foreign-owned) in B's store.
    fn copy_devices_from(&mut self, issuer: &Fixture) {
        let bytes = fs::read(issuer.registry_path()).expect("the issuer persisted its devices");
        write_private(
            &self.registry_path(),
            String::from_utf8(bytes).expect("device JSON"),
        );
        self.reload();
    }

    /// Rewrite every session row's role and reload: the session token stays valid, only the
    /// authority it carries changes. It writes the same private file the console writes.
    fn set_session_role(&mut self, role: &str) {
        let path = self._dir.join("data").join("sessions.json");
        let mut rows: Vec<Value> =
            serde_json::from_slice(&fs::read(&path).expect("the session file")).expect("JSON");
        for row in &mut rows {
            row["role"] = json!(role);
        }
        write_private(
            &path,
            serde_json::to_string(&rows).expect("the rows serialize"),
        );
        self.reload();
    }

    fn registry_path(&self) -> PathBuf {
        self._dir.join("data").join("devices.json")
    }

    /// Insert a device row with an explicit owner and reload, preserving rows already on disk. The
    /// registry adopts ownerless rows into the local workspace but honours an explicit foreign
    /// owner — that is the seam a guessed id from another workspace crosses.
    fn seed_device(&mut self, owner_hex: &str, key: &SigningKey, name: &str) -> String {
        let device_id = public_hex(key);
        let row = json!({
            "id": device_id,
            "public_key": device_id,
            "name": name,
            "registered_at_ms": START_MS,
            "last_seen_ms": START_MS,
            "owner": owner_hex,
        });
        let mut rows: Vec<Value> = fs::read(self.registry_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        rows.retain(|existing| existing["id"] != json!(device_id));
        rows.push(row);
        write_private(
            &self.registry_path(),
            serde_json::to_string(&rows).expect("the rows serialize"),
        );
        self.reload();
        device_id
    }

    fn app(&self) -> axum::Router {
        self.console.router()
    }

    fn now_ms(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    async fn authenticate(&self) -> String {
        authenticate_on(&self.console).await
    }

    async fn enroll(&self, session: &str) -> String {
        let (status, body) =
            send(self.app(), post_json_bearer("/enroll", session, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "enroll: {body}");
        body["code"].as_str().expect("a code").to_owned()
    }

    /// Register a device end to end in this workspace, returning `(id, channel_token)`.
    async fn register(&self, key: &SigningKey) -> (String, String) {
        let session = self.authenticate().await;
        let code = self.enroll(&session).await;
        let (status, body) = self.register_with_code(key, &code, self.now_ms()).await;
        assert_eq!(status, StatusCode::OK, "register: {body}");
        (
            body["id"].as_str().expect("an id").to_owned(),
            body["token"].as_str().expect("a token").to_owned(),
        )
    }

    async fn register_with_code(
        &self,
        key: &SigningKey,
        code: &str,
        ts_ms: u64,
    ) -> (StatusCode, Value) {
        let message = format!("register\n{}\n{code}\n{ts_ms}", public_hex(key));
        let signature = hex(&key.sign(message.as_bytes()).to_bytes());
        let body = json!({
            "id": public_hex(key),
            "public_key": public_hex(key),
            "code": code,
            "ts_ms": ts_ms,
            "signature": signature,
        });
        send(self.app(), post_json("/devices", body)).await
    }

    /// Present one node id while proving possession of a different Ed25519 key: the id *is* the
    /// public key, so this must be refused before the one-time code is touched.
    async fn register_with_mismatched_key(
        &self,
        id_key: &SigningKey,
        proving_key: &SigningKey,
        code: &str,
        ts_ms: u64,
    ) -> (StatusCode, Value) {
        let message = format!("register\n{}\n{code}\n{ts_ms}", public_hex(id_key));
        let signature = hex(&proving_key.sign(message.as_bytes()).to_bytes());
        let body = json!({
            "id": public_hex(id_key),
            "public_key": public_hex(proving_key),
            "code": code,
            "ts_ms": ts_ms,
            "signature": signature,
        });
        send(self.app(), post_json("/devices", body)).await
    }

    async fn create_aggregate_token(&self, session: &str, ids: &[String]) -> String {
        let body = json!({
            "name": "matrix",
            "device_ids": ids,
            "tools": ["files.read"],
            "allow_destructive": false,
        });
        let (status, created) = send(self.app(), post_json_bearer("/tokens", session, body)).await;
        assert_eq!(status, StatusCode::CREATED, "create token: {created}");
        created["token"].as_str().expect("the plaintext").to_owned()
    }

    /// A permanent token for one device, the credential an AI client presents on `/mcp/:id`.
    async fn create_device_token(&self, session: &str, device_id: &str) -> String {
        self.create_device_token_with_id(session, device_id).await.1
    }

    /// The same token with the record id, for a test that revokes or edits that row.
    async fn create_device_token_with_id(
        &self,
        session: &str,
        device_id: &str,
    ) -> (String, String) {
        let body = json!({
            "name": "standard",
            "device_id": device_id,
            "tools": ["files.read"],
            "allow_destructive": false,
        });
        let (status, created) = send(self.app(), post_json_bearer("/tokens", session, body)).await;
        assert_eq!(status, StatusCode::CREATED, "create token: {created}");
        (
            created["id"].as_str().expect("the record id").to_owned(),
            created["token"].as_str().expect("the plaintext").to_owned(),
        )
    }

    /// A permanent token for one node with an explicit tool list: the credential a node calls a
    /// peer service with. [`Self::create_device_token`] is the same record with one fixed tool.
    async fn create_node_token(&self, session: &str, device_id: &str, tools: &[&str]) -> String {
        let body = json!({
            "name": "node",
            "device_id": device_id,
            "tools": tools,
            "allow_destructive": false,
        });
        let (status, created) = send(self.app(), post_json_bearer("/tokens", session, body)).await;
        assert_eq!(status, StatusCode::CREATED, "create token: {created}");
        created["token"].as_str().expect("the plaintext").to_owned()
    }
}

fn write_private(path: &Path, body: String) {
    fs::write(path, body).expect("the fixture is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .expect("the fixture is private");
    }
}

fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn public_hex(key: &SigningKey) -> String {
    hex(key.verifying_key().as_bytes())
}

fn get_bearer(uri: &str, token: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("GET")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .expect("a request")
}

fn post_json_bearer(uri: &str, session: &str, body: Value) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("POST")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::from(body.to_string()))
        .expect("a request")
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("POST")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("a request")
}

fn delete_bearer(uri: &str, session: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("DELETE")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("a request")
}

async fn authenticate_on(console: &Console) -> String {
    let body = json!({ "token": hex(&OPERATOR_TOKEN) });
    let request = Request::builder()
        .uri("/auth")
        .method("POST")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("a request");
    let response = console
        .router()
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK, "the operator signs in");
    let (_, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 64 * 1024).await.expect("a body");
    let answer: Value = serde_json::from_slice(&bytes).expect("JSON");
    answer["token"]
        .as_str()
        .expect("a session token")
        .to_owned()
}

async fn send(app: axum::Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let (_, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 2 * 1024 * 1024)
        .await
        .expect("a bounded body");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// [`send`] with the response headers, for the mint's certificate delivery.
async fn send_with_headers(
    app: axum::Router,
    request: Request<Body>,
) -> (StatusCode, HeaderMap, Value) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, 2 * 1024 * 1024)
        .await
        .expect("a bounded body");
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parts.headers, value)
}

/// B's owner hex is a fixed, well-formed id: it need not be minted by a running B console to be a
/// foreign owner in A's registry.
fn workspace_b_hex() -> String {
    "bb".repeat(16)
}

// --------------------------------------------------------------------------------------------
// The six denial-matrix cases.
// --------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_valid_session_cannot_read_b_devices_captures_or_journal() {
    let mut fixture = Fixture::new("session-a");
    let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let session = fixture.authenticate().await;

    // A name from B is refused at each device-shaped read exactly as an unknown id is: the
    // registry is keyed by (owner, id), so a foreign row is absent here, never a hint. No bytes.
    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/fleet/{b_id}/tools"), &session),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a foreign tool catalogue: {body}"
    );
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(body["tools"].is_null(), "no B tools cross");

    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/journal/read?device={b_id}"), &session),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "a foreign journal cursor: {body}"
    );
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(body["rows"].is_null(), "no B journal rows cross");

    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/activity/shot/{b_id}/deadbeef"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a foreign capture: {body}");
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(
        body.as_str().is_none() && body.get("data").is_none(),
        "no PNG bytes cross: {body}"
    );

    // A guessed id cannot even be renamed: the mutation guard denies it before touching the row.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/fleet/{b_id}/name"),
            &session,
            json!({ "name": "hijacked" }),
        ),
    )
    .await;
    // A mutation guard is not a forwarding door: it answers a foreign row with the bare tenancy
    // code (the registry's own `owned_elsewhere`), never with content.
    assert_eq!(status, StatusCode::FORBIDDEN, "a foreign rename: {body}");
    assert_eq!(body["error"], json!("workspace_device_denied"));

    // The A-path twins succeed in the same test: one console, one principal, only A's rows.
    let (status, fleet) = send(fixture.app(), get_bearer("/fleet", &session)).await;
    assert_eq!(status, StatusCode::OK, "A's fleet reads: {fleet}");
    let rows = fleet.as_array().expect("an array");
    assert!(
        rows.iter().any(|row| row["id"] == json!(a_id)),
        "A is listed"
    );
    assert!(
        rows.iter().all(|row| row["id"] != json!(b_id)),
        "B is never listed"
    );
    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/journal/read?device={a_id}"), &session),
    )
    .await;
    assert_ne!(
        status,
        StatusCode::FORBIDDEN,
        "A's own journal door is not denied: {status} {body}"
    );
    assert_ne!(body["error"], json!("workspace_audit_denied"));
    assert!(
        body["rows"].is_array() || body["error"] == json!("device reconnecting"),
        "A's journal door returns a window or the ordinary offline answer: {status} {body}"
    );
}

/// The fleet-wide presence read names no workspace and no device: the caller's verified workspace
/// is the only scope, so putting another workspace's id (or device id) in the query changes
/// nothing and never leaks a row.
#[tokio::test]
async fn the_presence_request_names_no_workspace_and_no_device() {
    let mut fixture = Fixture::new("presence-query");
    let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let session = fixture.authenticate().await;

    let (status, plain) = send(fixture.app(), get_bearer("/fleet", &session)).await;
    assert_eq!(status, StatusCode::OK, "{plain}");
    let (status, named) = send(
        fixture.app(),
        get_bearer(
            &format!("/fleet?workspace={}&device={b_id}", workspace_b_hex()),
            &session,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{named}");
    assert_eq!(
        named, plain,
        "a client-named workspace or device changes nothing"
    );

    let rows = plain.as_array().expect("an array");
    assert!(
        rows.iter().any(|row| row["id"] == json!(a_id)),
        "A is listed"
    );
    assert!(
        rows.iter().all(|row| row["id"] != json!(b_id)),
        "B is never listed"
    );
    assert!(
        !plain.to_string().contains(&b_id),
        "B's id appears nowhere in the answer"
    );
}

#[tokio::test]
async fn an_a_code_cannot_enroll_a_b_device_and_replay_fails() {
    let mut issuer = Fixture::new("code-a");
    let mut other = Fixture::new("code-b");
    let session = issuer.authenticate().await;
    let code = issuer.enroll(&session).await;
    other.copy_codes_from(&issuer);
    let b_key = signing_key(DEVICE_B_KEY);

    // The same code presented to B's enrollment door is refused and stays pending at its issuer.
    let (status, body) = other
        .register_with_code(&b_key, &code, other.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a foreign code: {body}");
    assert_eq!(body["error"], json!("workspace_code_denied"));
    assert!(body["token"].is_null(), "no device token crossed");

    // One node id can never enroll a different Ed25519 key: the id is the public key, and the
    // refusal comes before the one-time code is touched.
    let (status, body) = issuer
        .register_with_mismatched_key(&signing_key(DEVICE_A_KEY), &b_key, &code, issuer.now_ms())
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a different key: {body}");
    assert_eq!(body["error"], json!("id_mismatch"));
    assert!(body["token"].is_null(), "no device token crossed");

    // The owner can still spend it; a replay is refused by wire code alone.
    let (status, body) = issuer
        .register_with_code(&signing_key(DEVICE_A_KEY), &code, issuer.now_ms())
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the issuer's own code works: {body}"
    );
    let a_id = body["id"].as_str().expect("an id").to_owned();
    let a_token = body["token"].as_str().expect("a token").to_owned();

    // A name only A's workspace knows: it must never appear in a refusal B writes.
    let (status, body) = send(
        issuer.app(),
        post_json_bearer(
            &format!("/fleet/{a_id}/name"),
            &session,
            json!({ "name": "a-only-name" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "A names its own device: {body}");

    // B's registry now physically holds A's row (id, key, token hash, name) under A's owner hex.
    other.copy_devices_from(&issuer);
    let b_server = TestServer::start(&other.console).await;

    // A's enrollment token presented at B's channel is refused: the row is there, the owner is not.
    let error = try_open_channel(&b_server, &a_id, &a_token)
        .await
        .expect_err("A's token is refused at B");
    let (status, text) = http_refusal(&error);
    assert_eq!(status, 401, "a foreign credential: {text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).expect("a JSON refusal"),
        json!({ "error": "unauthorized" }),
        "the refusal is the bare wire code: {text}"
    );
    let issuer_hex = issuer.workspace_hex();
    let other_hex = other.workspace_hex();
    for secret in [
        a_id.as_str(),
        a_token.as_str(),
        "a-only-name",
        issuer_hex.as_str(),
        other_hex.as_str(),
    ] {
        assert!(
            !text.contains(secret),
            "the refusal names nothing it did not own ({secret}): {text}"
        );
    }
    assert!(text.len() <= 64, "the refusal text is bounded: {text}");

    // The refusal is a denial line: the door's code, never a workspace.
    let b_session = other.authenticate().await;
    let (status, denials) = send(other.app(), get_bearer("/denials?limit=50", &b_session)).await;
    assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
    let denial = denials
        .as_array()
        .expect("an array")
        .iter()
        .find(|row| row["detail"] == json!("bad_device_token") && row["device_id"] == json!(a_id))
        .expect("the refused channel is one denial line");
    assert_eq!(denial["kind"], json!("denied"));
    assert_eq!(denial["status"], json!(401));

    // The A-path twin: the same bytes at A's channel are admitted.
    let a_server = TestServer::start(&issuer.console).await;
    let _admitted = open_channel(&a_server, &a_id, &a_token).await;

    let (status, body) = issuer
        .register_with_code(&b_key, &code, issuer.now_ms())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a replay is refused: {body}");
    assert_eq!(body["error"], json!("unknown_code"));
    assert!(body["token"].is_null(), "a replay mints nothing");

    // A restart keeps the row's owner A: B's copy of the row is never rewritten into B.
    issuer.reload();
    other.reload();
    let issuer_hex = issuer.workspace_hex();
    assert_eq!(
        stored_owner(&issuer, &a_id),
        Some(issuer_hex.clone()),
        "A's own registry keeps A as owner"
    );
    assert_eq!(
        stored_owner(&other, &a_id),
        Some(issuer_hex),
        "B's registry still records A as the owner of the copied row"
    );
}

/// The channel's one credential check is (workspace, id): a device token minted in B is refused
/// at A's channel route exactly like an unknown one, and neither the answer nor the denial row
/// names a workspace.
#[tokio::test]
async fn a_device_token_from_another_workspace_is_refused_at_the_channel() {
    let a = Fixture::new("channel-a");
    let b = Fixture::new("channel-b");
    let (_a_id, a_token) = a.register(&signing_key(DEVICE_A_KEY)).await;
    let (b_id, b_token) = b.register(&signing_key(DEVICE_B_KEY)).await;

    let a_server = TestServer::start(&a.console).await;
    let error = try_open_channel(&a_server, &b_id, &b_token)
        .await
        .expect_err("B's device token is refused at A's channel");
    let (status, text) = http_refusal(&error);
    assert_eq!(status, 401, "a foreign credential: {text}");
    assert_eq!(
        serde_json::from_str::<Value>(&text).expect("a JSON refusal"),
        json!({ "error": "unauthorized" }),
        "the refusal is the bare wire code: {text}"
    );
    let a_hex = a.workspace_hex();
    let b_hex = b.workspace_hex();
    for secret in [
        a_hex.as_str(),
        b_hex.as_str(),
        a_token.as_str(),
        b_token.as_str(),
    ] {
        assert!(
            !text.contains(secret),
            "the refusal names nothing it did not own ({secret}): {text}"
        );
    }
    assert!(text.len() <= 64, "the refusal text is bounded: {text}");

    // The denial row keeps the door's code and the presented id, never a workspace.
    let session = a.authenticate().await;
    let (status, denials) = send(a.app(), get_bearer("/denials?limit=50", &session)).await;
    assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
    let denial = denials
        .as_array()
        .expect("an array")
        .iter()
        .find(|row| row["detail"] == json!("bad_device_token") && row["device_id"] == json!(b_id))
        .expect("the refused channel is one denial line");
    assert_eq!(denial["kind"], json!("denied"));
    assert_eq!(denial["status"], json!(401));
    let row = denial.to_string();
    for workspace in [a_hex.as_str(), b_hex.as_str()] {
        assert!(
            !row.contains(workspace),
            "the denial row names no workspace ({workspace}): {row}"
        );
    }

    // The A-path twin at B: the same token opens the channel of the workspace that minted it.
    let b_server = TestServer::start(&b.console).await;
    let _admitted = open_channel(&b_server, &b_id, &b_token).await;
}

#[tokio::test]
async fn an_a_token_cannot_call_b_mcp() {
    let a = Fixture::new("token-a");
    let b = Fixture::new("token-b");
    let (a_id, _) = a.register(&signing_key(DEVICE_A_KEY)).await;
    let session = a.authenticate().await;
    let token = a
        .create_aggregate_token(&session, std::slice::from_ref(&a_id))
        .await;

    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    // A's bearer on A's aggregate door still works.
    let (status, body) = send(a.app(), post_json_bearer("/mcp/all", &token, ping.clone())).await;
    assert_eq!(status, StatusCode::OK, "A's token works at A: {body}");
    assert_eq!(body["result"], json!({}), "A's twin is a real answer");

    // The same bytes on B's door fail authentication: B never finds A's hash in its workspace.
    let (status, body) = send(b.app(), post_json_bearer("/mcp/all", &token, ping)).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "A's token is refused by B: {body}"
    );
    assert_eq!(body["error"], json!("unauthorized"));
    let serialized = body.to_string();
    assert!(!serialized.contains(&token), "the token never crosses");
    assert!(!serialized.contains(&a_id), "A's device never crosses");
}

/// The workspace profile is enforced on the standard door too, not only on `/mcp/all`: `open`
/// admits a device token at its own device, `strict` refuses it until the workspace records a
/// grant for that device.
#[tokio::test]
async fn the_workspace_profile_is_enforced_on_the_standard_mcp_door() {
    let fixture = Fixture::new("mcp-id-policy");
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let session = fixture.authenticate().await;
    let token = fixture.create_device_token(&session, &device_id).await;
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let door = format!("/mcp/{device_id}");

    // Open is the single-owner default: the device token reaches its own device.
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(status, StatusCode::OK, "open admits: {body}");
    assert_eq!(body["result"], json!({}), "open's answer is the device's");

    // Strict is the multi-principal profile: with no workspace grant the same call is refused.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin sets strict: {body}");
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "strict refuses: {body}");
    assert_eq!(body["error"], json!("workspace_policy_denied"));
    assert!(
        body["result"].is_null(),
        "nothing reached the device: {body}"
    );
    assert!(
        audit_lines(&fixture)
            .await
            .iter()
            .any(|row| row["kind"] == json!("denied")
                && row["detail"] == json!("workspace_policy_denied")),
        "the refusal is audited"
    );

    // The explicit grant is what strict admits: the same call succeeds once it is recorded.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/grants",
            &session,
            json!({ "device_id": device_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin grants: {body}");
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "strict admits a granted device: {body}"
    );
    assert_eq!(body["result"], json!({}));
}

/// The one composition rule at the door: the credential (and its own tool allow-list) decides
/// first, the workspace profile is applied after it, and no profile or grant ever widens the
/// allow-list. Each refusal stays the bare wire code plus the caller's own input.
#[tokio::test]
async fn the_workspace_policy_is_checked_after_the_credential_and_never_widens_it() {
    let fixture = Fixture::new("policy-order");
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let session = fixture.authenticate().await;
    // This token permits exactly one tool: files.read.
    let token = fixture.create_device_token(&session, &device_id).await;
    let door = format!("/mcp/{device_id}");
    let call = |tool: &str| {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": {} },
        })
    };

    // `open` has no workspace grant to give: the allow-list alone refuses a tool outside it.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&door, &token, call("terminal.read")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "open narrows: {body}");
    assert_eq!(body["error"]["code"], json!(-32001));
    assert_eq!(body["error"]["data"]["tool"], json!("terminal.read"));
    assert!(
        !body.to_string().contains(&device_id),
        "the allow-list refusal names the tool, not the machine: {body}"
    );

    // `strict` without a grant refuses the device even for the tool the token permits: the
    // profile is applied after the credential admitted it, and it is the stricter rule.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin sets strict: {body}");
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&door, &token, call("files.read")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "strict refuses: {body}");
    assert_eq!(body["error"], json!("workspace_policy_denied"));

    // The grant admits the device, and the token's allow-list still narrows it: a grant is a
    // second rule, never a replacement for the credential's own list.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/grants",
            &session,
            json!({ "device_id": device_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin grants: {body}");
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&door, &token, call("terminal.read")),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the grant does not widen the token: {body}"
    );
    assert_eq!(
        body["error"]["code"],
        json!(-32001),
        "the allow-list is still the rule that refused: {body}"
    );
}

/// One peer-door call: a node token or a session, and the service it asks for.
async fn peer_resolve(fixture: &Fixture, bearer: &str, service: &str) -> (StatusCode, Value) {
    send(
        fixture.app(),
        post_json_bearer("/peer/resolve", bearer, json!({ "service": service })),
    )
    .await
}

/// Retry the peer door until the serving node's registration reaches the directory: the first
/// answer that is not the policy refusal is the settled one.
async fn wait_for_peer(fixture: &Fixture, bearer: &str, service: &str) -> (StatusCode, Value) {
    for _ in 0..100 {
        let answer = peer_resolve(fixture, bearer, service).await;
        if answer.0 != StatusCode::FORBIDDEN {
            return answer;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the service registration never reached the directory");
}

/// **A NODE CALLS A NODE, AND A SHARE IS THE ONLY WAY ACROSS.**
///
/// The peer door is one tenancy decision: a service another node registered in the same
/// workspace is callable by default under `open`, `strict` narrows that to the admin's service
/// ACL, and the caller's own tool list narrows either. A share is the explicit cross-workspace
/// object, audited and revocable; its admission rule is proven in `workspace`'s unit tests because
/// a foreign principal cannot be a session of this console (the session store refuses a row owned
/// by another workspace), so this HTTP test covers the same-workspace decision and the share's
/// lifecycle.
#[tokio::test]
async fn same_workspace_devices_are_callable_by_default_and_shares_are_explicit() {
    let fixture = Fixture::new("d2d");
    let (caller_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (service_id, service_token) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let session = fixture.authenticate().await;
    // The caller is a node: a permanent token naming exactly this machine, and both services.
    let caller = fixture
        .create_node_token(&session, &caller_id, &["files.read", "terminal.read"])
        .await;

    // The serving node comes online and registers what it offers.
    let server = TestServer::start(&fixture.console).await;
    let mut node = open_channel(&server, &service_id, &service_token).await;
    node.send(WsMessage::Text(
        json!({ "services": { "v": 1, "names": ["files.read", "terminal.read"] } }).to_string(),
    ))
    .await
    .expect("the node registers its services");

    // Open is the single-owner default: the peer's services are callable with no grant at all.
    let (status, body) = wait_for_peer(&fixture, &caller, "files.read").await;
    assert_eq!(status, StatusCode::OK, "open admits the peer: {body}");
    assert_eq!(body["resolution"], json!("resolved"));
    assert_eq!(
        body["device"],
        json!(service_id),
        "the serving node answers"
    );
    assert!(body.get("name").is_none(), "no node label is disclosed");
    let (status, body) = peer_resolve(&fixture, &caller, "terminal.read").await;
    assert_eq!(status, StatusCode::OK, "open admits both services: {body}");

    // Strict narrows the default: the same call is refused until the ACL records the service.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin sets strict: {body}");
    let (status, body) = peer_resolve(&fixture, &caller, "files.read").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "strict refuses: {body}");
    assert_eq!(body["error"], json!("workspace_policy_denied"));
    let text = body.to_string();
    for secret in [service_id.as_str(), caller_id.as_str()] {
        assert!(
            !text.contains(secret),
            "the refusal names no node ({secret}): {text}"
        );
    }

    // The admin's service ACL admits exactly the service it names.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/services",
            &session,
            json!({ "device_id": service_id, "service": "files.read" }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the admin grants the service: {body}"
    );
    let (status, body) = peer_resolve(&fixture, &caller, "files.read").await;
    assert_eq!(status, StatusCode::OK, "the ACL admits: {body}");
    assert_eq!(body["device"], json!(service_id));
    let (status, body) = peer_resolve(&fixture, &caller, "terminal.read").await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the ACL admits one service only: {body}"
    );

    // A share is the explicit cross-workspace object: one service, one peer, audited, revocable.
    let peer = workspace_b_hex();
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/shares",
            &session,
            json!({ "peer": peer, "device_id": service_id, "service": "files.read" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin shares: {body}");
    let share_id = body["shares"][0]["id"]
        .as_str()
        .expect("the share id")
        .to_owned();
    assert_eq!(body["shares"][0]["service"], json!("files.read"));
    assert!(
        body["shares"][0].get("peer").is_none(),
        "the peer workspace is not on the wire: {body}"
    );
    let rows = audit_lines(&fixture).await;
    assert!(
        rows.iter()
            .any(|row| row["kind"] == json!("workspace.share")),
        "the share is audited: {rows:?}"
    );

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/shares/revoke",
            &session,
            json!({ "id": share_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin revokes: {body}");
    assert!(
        body["shares"].as_array().expect("a list").is_empty(),
        "the share is gone: {body}"
    );
    let rows = audit_lines(&fixture).await;
    assert!(
        rows.iter()
            .any(|row| row["kind"] == json!("workspace.share_revoke")),
        "the revocation is audited: {rows:?}"
    );
}

#[tokio::test]
async fn aggregate_proxy_never_names_a_b_device() {
    let mut fixture = Fixture::new("aggregate-a");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let local_hex = fixture.workspace_hex();
    // First present B's id as owned so the token can name it, then move the row to B and reload.
    let b_id = fixture.seed_device(&local_hex, &signing_key(DEVICE_B_KEY), "B desk");
    let session = fixture.authenticate().await;
    let token = fixture
        .create_aggregate_token(&session, &[a_id.clone(), b_id.clone()])
        .await;
    fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    assert_eq!(b_id, public_hex(&signing_key(DEVICE_B_KEY)));

    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/mcp/all",
            &token,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "A's aggregate initialize works: {body}"
    );
    let text = body.to_string();
    assert!(text.contains(&a_id), "A's device is named: {text}");
    assert!(!text.contains(&b_id), "B's device is never named: {text}");
    assert!(!text.contains("B desk"), "B's name is never named: {text}");
}

// --------------------------------------------------------------------------------------------
// R48 device-resolution authz: resolution never runs before a credential, and it never tells a
// guessed id that exists elsewhere from one that exists nowhere.
// --------------------------------------------------------------------------------------------

/// Every device-naming door, built for a device id the caller guessed.
///
/// One entry per door so a matrix can compare the same door across ids: the checks inside are the
/// production ones (extractors included), not a second copy of the authorization rules.
fn unauthenticated_doors(id: &str) -> Vec<(&'static str, Request<Body>)> {
    let json_post = |uri: String, body: Value| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(Body::from(body.to_string()))
            .expect("a request")
    };
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });
    vec![
        (
            "standard mcp",
            json_post(format!("/mcp/{id}"), ping.clone()),
        ),
        (
            "aggregate mcp",
            json_post("/mcp/all".to_owned(), ping.clone()),
        ),
        (
            "custom mcp",
            json_post(
                "/mcp".to_owned(),
                json!({ "device_id": id, "request": ping }),
            ),
        ),
        (
            "fleet tools",
            Request::builder()
                .uri(format!("/fleet/{id}/tools"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "fleet connections",
            Request::builder()
                .uri(format!("/fleet/{id}/connections"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "fleet rename",
            json_post(format!("/fleet/{id}/name"), json!({ "name": "x" })),
        ),
        (
            "journal read",
            Request::builder()
                .uri(format!("/journal/read?device={id}"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "workspace grant",
            json_post("/workspace/grants".to_owned(), json!({ "device_id": id })),
        ),
        (
            "grant create",
            json_post("/grants".to_owned(), json!({ "device_id": id })),
        ),
        (
            "capture",
            Request::builder()
                .uri(format!("/activity/shot/{id}/deadbeef"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "terminal stream",
            Request::builder()
                .uri(format!("/terminal/{id}/session/stream"))
                .body(Body::empty())
                .expect("a request"),
        ),
        (
            "device channel",
            Request::builder()
                .uri(format!("/devices/{id}/channel"))
                .header(header::CONNECTION, "Upgrade")
                .header(header::UPGRADE, "websocket")
                .header(header::SEC_WEBSOCKET_VERSION, "13")
                .header(header::SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
                .body(Body::empty())
                .expect("a request"),
        ),
    ]
}

/// The answer with every guessed id (and its short door form) replaced, so two answers can be
/// compared for everything except the caller's own input.
fn mask_ids(text: &str, ids: &[&str]) -> String {
    let mut masked = text.to_owned();
    for id in ids {
        let short = format!("{}…", &id[..12]);
        masked = masked.replace(&short, "<id>").replace(id, "<id>");
    }
    masked
}

/// **AN UNAUTHENTICATED CALLER CANNOT TELL DEVICES APART.** Every door that names a device
/// authenticates before it resolves. With no credential, a registered id, a foreign workspace's
/// id and an id that exists nowhere get the same answer and the same bounded body (the only
/// variable text is the id the caller itself sent), and no audit line: a forward needs a
/// credential, so its absence is what the refusal proves. The websocket door answers its
/// extractor's 426 before the handler on a router with no upgradeable connection; that answer is
/// the same for every id too, which is the property under test.
#[tokio::test]
async fn an_unauthenticated_caller_cannot_tell_devices_apart() {
    let mut fixture = Fixture::new("unauth-device-matrix");
    // Seed first: `seed_device` reloads the console.
    let foreign = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (local, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let missing = "cd".repeat(32);
    let ids = [local.as_str(), foreign.as_str(), missing.as_str()];
    let workspace = fixture.workspace_hex();
    let audit_before = audit_lines(&fixture).await;

    let mut not_unauthorized = Vec::new();
    let door_count = unauthenticated_doors(ids[0]).len();
    for index in 0..door_count {
        let mut answers = Vec::new();
        for id in ids {
            let (door, request) = unauthenticated_doors(id).swap_remove(index);
            let (status, body) = send(fixture.app(), request).await;
            answers.push((door, status, body));
        }
        let door = answers[0].0;
        let first_status = answers[0].1;
        for (_, status, body) in &answers {
            assert_eq!(
                *status, first_status,
                "{door}: the status depends on which id was guessed: {body}"
            );
            let text = body.to_string();
            assert!(text.len() <= 1024, "{door}: the refusal is bounded: {text}");
            assert_eq!(
                mask_ids(&text, &ids),
                mask_ids(&answers[0].2.to_string(), &ids),
                "{door}: the answer depends on which id was guessed: {text}"
            );
            assert!(!text.contains("B desk"), "{door}: no device name: {text}");
            assert!(
                !text.contains(&workspace),
                "{door}: no workspace id: {text}"
            );
        }
        if first_status != StatusCode::UNAUTHORIZED {
            not_unauthorized.push((door, first_status));
        }
    }
    // The upgrade extractor is the only door that answers before its handler; it must not be a
    // second door hiding a registry answer.
    assert_eq!(
        not_unauthorized,
        vec![("device channel", StatusCode::UPGRADE_REQUIRED)],
        "only the websocket extractor answers before the handler"
    );
    // Reading the audit needs a session, and issuing one writes its own `auth` line. Drop those
    // from both reads: what is compared is everything the matrix itself could have written.
    fn without_auth(mut lines: Vec<Value>) -> Vec<Value> {
        lines.retain(|line| line["kind"] != json!("auth"));
        lines
    }
    assert_eq!(
        without_auth(audit_lines(&fixture).await),
        without_auth(audit_before),
        "an unauthenticated call forwards nothing, so it audits nothing"
    );
}

/// **A TOKEN THAT DOES NOT NAME A MACHINE LEARNS NOTHING FROM THE REGISTRY.** A live device token
/// for A (and a fleet token) at B's standard MCP door gets one answer whether B is registered
/// here, owned by another workspace, or nowhere: the same 401 naming only the token's own door.
/// The registry is asked only about a device the credential names, so a refused probe is not a use.
#[tokio::test]
async fn a_token_that_does_not_name_a_machine_learns_nothing_from_the_registry() {
    let mut fixture = Fixture::new("token-probe");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (b_local, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let b_foreign = fixture.seed_device(&workspace_b_hex(), &signing_key(0x9f), "B desk");
    let missing = "cd".repeat(32);
    let session = fixture.authenticate().await;
    let device_token = fixture.create_device_token(&session, &a_id).await;
    let fleet_token = fixture
        .create_aggregate_token(&session, std::slice::from_ref(&a_id))
        .await;
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

    for (token, token_door) in [
        (&device_token, format!("/mcp/{}…", &a_id[..12])),
        (&fleet_token, "/mcp/all".to_owned()),
    ] {
        let ids = [b_local.as_str(), b_foreign.as_str(), missing.as_str()];
        let mut answers = Vec::new();
        for id in ids {
            answers.push(
                send(
                    fixture.app(),
                    post_json_bearer(&format!("/mcp/{id}"), token, ping.clone()),
                )
                .await,
            );
        }
        // The requested id is the caller's own input; every answer is compared with it masked.
        let masked: Vec<(StatusCode, String)> = answers
            .iter()
            .map(|(status, body)| (*status, mask_ids(&body.to_string(), &ids)))
            .collect();
        assert_eq!(
            masked[0], masked[1],
            "a registered machine and a foreign one answer the same"
        );
        assert_eq!(
            masked[1], masked[2],
            "a foreign machine and no machine answer the same"
        );
        assert_eq!(masked[0].0, StatusCode::UNAUTHORIZED);
        let text = &masked[0].1;
        assert!(
            text.contains(&token_door),
            "the refusal names the token's own door {token_door}: {text}"
        );
        assert!(!text.contains("B desk"), "{text}");
    }

    let (_, list) = send(fixture.app(), get_bearer("/tokens", &session)).await;
    assert!(
        list.as_array()
            .expect("a token list")
            .iter()
            .all(|row| row.get("last_used_ms").is_none()),
        "a refused probe marks no token used: {list}"
    );
}

#[tokio::test]
async fn access_email_never_selects_a_workspace() {
    let mut fixture = Fixture::with_access("access-a", true);
    let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

    // A verified Access assertion whose email claims B's identity names a person, never a workspace.
    let jwt = access_assertion("operator@workspace-b.example");
    let request = Request::builder()
        .uri("/fleet")
        .method("GET")
        .header(ACCESS_HEADER, jwt)
        .body(Body::empty())
        .expect("a request");
    let (status, fleet) = send(fixture.app(), request).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the verified email signs in: {fleet}"
    );
    let text = fleet.to_string();
    assert!(
        text.contains(&a_id),
        "the local workspace's device is listed"
    );
    assert!(
        !text.contains(&b_id),
        "the email never selects B's workspace"
    );
    assert!(!text.contains("B desk"), "no B content follows the email");
}

fn access_assertion(email: &str) -> String {
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key".to_owned());
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_secs()
        + 3600;
    let claims = json!({
        "aud": ACCESS_AUDIENCE,
        "iss": ACCESS_ISSUER,
        "exp": exp,
        "email": email,
    });
    encode(
        &header,
        &claims,
        &EncodingKey::from_rsa_pem(ACCESS_KEY_PEM.as_bytes()).expect("the signing key"),
    )
    .expect("the assertion is signed")
}

/// The sixth case is the untouched `tests/console.rs` suite, run verbatim by the GREEN command in
/// the report. This smoke test keeps a local executable witness in this target too.
#[tokio::test]
async fn every_existing_console_http_test_still_passes() {
    let fixture = Fixture::new("smoke");
    let (a_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let session = fixture.authenticate().await;
    let (status, health) = send(fixture.app(), get_bearer("/health", &session)).await;
    assert_eq!(status, StatusCode::OK, "health is unchanged: {health}");
    let (status, fleet) = send(fixture.app(), get_bearer("/fleet", &session)).await;
    assert_eq!(status, StatusCode::OK, "the fleet is unchanged: {fleet}");
    assert!(
        fleet.to_string().contains(&a_id),
        "the A path still succeeds"
    );
}

/// C4-6: `/health` is unauthenticated, so it may state aggregate numbers and nothing that names
/// anything. The workspace, a device (id and operator-given name), the service its live channel
/// serves and the operator's session are all in the state the answer is built from; none of them
/// may appear in it, and every member it does carry is one of the aggregate fields below.
#[tokio::test]
async fn health_carries_no_workspace_device_service_or_principal_name() {
    let mut fixture = Fixture::new("health-redaction");
    let workspace = fixture.workspace_hex();
    let named = "DESKTOP-OPERATOR-NAMED";
    let named_id = fixture.seed_device(&workspace, &signing_key(DEVICE_A_KEY), named);
    let (connected_id, token) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let mut socket = open_channel(&server, &connected_id, &token).await;
    register_services(&mut socket, &["healthprobe"]).await;
    wait_for_services(&fixture, &session, &connected_id, Some(&["healthprobe"])).await;

    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let text = body.to_string();
    for secret in [
        workspace.as_str(),
        named_id.as_str(),
        connected_id.as_str(),
        named,
        "healthprobe",
        session.as_str(),
    ] {
        assert!(
            !text.contains(secret),
            "the unauthenticated answer names {secret}: {text}"
        );
    }
    let mut members: Vec<&str> = body
        .as_object()
        .expect("a JSON object")
        .keys()
        .map(String::as_str)
        .collect();
    members.sort_unstable();
    assert_eq!(
        members,
        [
            "access_configured",
            "control_pending",
            "control_stuck",
            "devices",
            "features",
            "max_epoch_credential_age_ms",
            "max_queued_frames",
            "online",
            "presence_window_ms",
            "status",
            "uptime_s",
            "version",
        ],
        "every member is an aggregate field: {body}"
    );
}

/// C4-6: the two bounds an operator reads from `/health` are the code's own numbers, and the
/// counts are aggregates: `online` is a subset of `devices`, never a list, and an idle console
/// owes no epoch fact and has none stuck.
#[tokio::test]
async fn health_counts_are_aggregate_and_presence_window_is_bounded() {
    let fixture = Fixture::new("health-bounds");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["presence_window_ms"],
        json!(150_000),
        "a frame inside 150 s is presence: {body}"
    );
    assert_eq!(
        body["max_epoch_credential_age_ms"],
        json!(600_000),
        "an epoch-bearing credential may not outlive 10 min: {body}"
    );
    assert_eq!(
        body["control_pending"],
        json!(0),
        "an idle console owes no epoch fact: {body}"
    );
    assert_eq!(
        body["control_stuck"],
        json!(0),
        "nothing has waited past the 60 s gate: {body}"
    );
    assert_eq!(body["features"]["presence_view"], json!(1), "{body}");
    assert_eq!(body["features"]["control_ack"], json!(1), "{body}");
    let devices = body["devices"].as_u64().expect("a count");
    let online = body["online"].as_u64().expect("a count");
    assert!(
        online <= devices,
        "online is a subset of the known devices: {body}"
    );
}

/// C4-6: the new `/health` members are additive. A page written against the old answer still reads
/// every field it knew, under the same name and type; serde ignores the members it does not name.
#[tokio::test]
async fn the_health_members_are_additive_so_an_old_page_ignores_them() {
    #[derive(serde::Deserialize)]
    struct OldFeatures {
        service_uri: u32,
    }
    #[derive(serde::Deserialize)]
    #[allow(dead_code)] // The old page's whole struct: parsing it is the proof, not using each field.
    struct OldHealth {
        status: String,
        devices: usize,
        online: usize,
        uptime_s: u64,
        access_configured: bool,
        max_queued_frames: usize,
        version: String,
        features: OldFeatures,
    }

    let fixture = Fixture::new("health-additive");
    let (status, body) = send(fixture.app(), get("/health")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let old: OldHealth =
        serde_json::from_value(body.clone()).expect("an old page reads the answer it knew");
    assert_eq!(old.status, "ok");
    assert_eq!(old.features.service_uri, 1);
    assert!(
        body.get("presence_window_ms").is_some()
            && body.get("max_epoch_credential_age_ms").is_some(),
        "the new members are present, not replacements: {body}"
    );
}

/// The T6 hand-off proven over a real device channel: a fake device connects on the loopback
/// WebSocket, the console records its owner at connect, and only then are the stream and journal
/// cursors served. The foreign-id twins are refused before a frame or a row is produced.
#[tokio::test]
async fn a_fake_device_admits_before_stream_and_journal_guards() {
    let mut fixture = Fixture::new("fake-ws-admission");
    // Seed first: `seed_device` reloads the console, and the test server must capture that instance.
    let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let (a_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let mut device = open_channel(&server, &a_id, &token).await;
    tokio::task::yield_now().await;

    // The console's connect path subscribes to the device's journal before any operator cursor.
    let welcome = tokio::time::timeout(Duration::from_secs(3), device.next())
        .await
        .expect("a device channel is opened")
        .expect("the socket stays open")
        .expect("a frame");
    assert!(
        format!("{welcome:?}").contains("events"),
        "the connect path admits the device before serving a cursor: {welcome:?}"
    );
    device
        .send(WsMessage::Text(
            json!({ "host": { "machine": "workshop", "caps": [] } }).to_string(),
        ))
        .await
        .expect("the first host frame is sent");
    tokio::time::sleep(Duration::from_millis(100)).await;

    // A real fake device answers the console's transaction probe, the stream's parked read and a
    // journal cursor. Nothing reaches a shell: every byte below is a scripted MCP answer.
    let device_task = tokio::spawn(async move {
        loop {
            let Ok(frame) =
                tokio::time::timeout(Duration::from_secs(12), next_frame(&mut device)).await
            else {
                break;
            };
            let tool = frame["mcp"]["params"]["name"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let body = match tool.as_str() {
                "txn.begin" => json!({
                    "content": [{"type": "text", "text": r#"{"txn":"t8-admit"}"#}],
                    "isError": false,
                    "structuredContent": {"txn": "t8-admit"},
                }),
                "terminal.read" => json!({
                    "content": [{"type": "text", "text":
                        r#"{"data":"admitted-a","cursor":19,"alive":true}"#}],
                    "isError": false,
                }),
                "journal.get" => json!({
                    "content": [{"type": "text", "text":
                        r#"{"journal":true,"oldest_seq":1,"last_seq":1,"rows":[
                            {"seq":1,"ts":"2026-01-01T00:00:00Z","type":"call",
                             "tool":"files.read","ok":true}],"more":false}"#}],
                    "isError": false,
                }),
                _ => continue,
            };
            answer_frame(
                &mut device,
                &frame,
                json!({ "jsonrpc": "2.0", "result": body }),
            )
            .await;
        }
    });

    let session = fixture.authenticate().await;
    let sse = raw_get(
        &server,
        &format!("/terminal/{a_id}/session-1/stream?from=7"),
        &format!("Authorization: Bearer {session}\r\n"),
        "admitted-a",
    )
    .await;
    assert!(sse.starts_with("HTTP/1.1 200"), "A's stream twin: {sse}");
    assert!(
        sse.contains("event: output"),
        "A's stream pushes output: {sse}"
    );
    assert!(
        sse.contains("admitted-a"),
        "A's admitted frame arrives: {sse}"
    );

    device_task.abort();

    // B's guessed ids reach the same two guards and get the unknown id's answer: no frame, no row.
    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/terminal/{b_id}/session-1/stream"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a foreign stream: {body}");
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(body.get("data").is_none() && body.as_str().is_none());

    let (status, body) = send(
        fixture.app(),
        get_bearer(&format!("/journal/read?device={b_id}"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a foreign cursor: {body}");
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(body["rows"].is_null(), "no B journal rows cross");
}

// --------------------------------------------------------------------------------------------
// The workspace policy routes: one read for a member, two admin writes.
// --------------------------------------------------------------------------------------------

fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("GET")
        .body(Body::empty())
        .expect("a request")
}

/// The workspace file as it stands on disk: an admin write is only real once it is here.
fn stored_workspace(fixture: &Fixture) -> Value {
    let raw = fs::read_to_string(fixture._dir.join("data").join("workspace.json"))
        .expect("the workspace is persisted");
    serde_json::from_str(&raw).expect("valid workspace JSON")
}

/// The owner hex a device row carries on disk, or `None` when no row names it.
fn stored_owner(fixture: &Fixture, device_id: &str) -> Option<String> {
    let rows: Vec<Value> = serde_json::from_slice(
        &fs::read(fixture.registry_path()).expect("the registry is persisted"),
    )
    .expect("valid registry JSON");
    rows.iter()
        .find(|row| row["id"] == json!(device_id))
        .and_then(|row| row["owner"].as_str().map(str::to_owned))
}

/// The authenticated audit lines, newest first, read through the route the page uses: the record
/// is a database, not a text file, so the file on disk is not the audit's shape.
async fn audit_lines(fixture: &Fixture) -> Vec<Value> {
    let session = fixture.authenticate().await;
    let (status, body) = send(fixture.app(), get_bearer("/audit?limit=200", &session)).await;
    assert_eq!(status, StatusCode::OK, "the audit reads: {body}");
    body.as_array().cloned().unwrap_or_default()
}

#[tokio::test]
async fn the_workspace_read_answers_the_profile_principals_and_grants() {
    let fixture = Fixture::new("policy-read");
    let session = fixture.authenticate().await;
    let (status, body) = send(fixture.app(), get_bearer("/workspace", &session)).await;
    assert_eq!(status, StatusCode::OK, "the member reads: {body}");
    // One principal is the single-owner default, so the profile in force is open with no grants.
    assert_eq!(body["policy"], json!("open"));
    assert_eq!(body["principals"], json!(1));
    assert_eq!(body["granted"], json!([]));
    assert_eq!(body["id"], json!(fixture.workspace_hex()));
}

#[tokio::test]
async fn only_a_session_reaches_the_workspace_routes_never_a_device_token() {
    let fixture = Fixture::new("policy-no-token");
    let (_, channel_token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

    // A device token is not a workspace credential: it never widens what it may reach.
    let (status, body) = send(fixture.app(), get_bearer("/workspace", &channel_token)).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "a device token reads nothing"
    );
    assert_eq!(body["error"], json!("unauthorized"));

    let (status, body) = send(fixture.app(), get("/workspace")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "no session, no read");
    assert_eq!(body["error"], json!("unauthorized"));
}

#[tokio::test]
async fn an_admin_sets_the_policy_and_the_change_is_persisted_and_audited() {
    let mut fixture = Fixture::new("policy-set");
    let session = fixture.authenticate().await;
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the admin sets: {body}");
    assert_eq!(body["policy"], json!("strict"));
    assert_eq!(stored_workspace(&fixture)["policy"], json!("strict"));

    // The new profile survives a reload and is what the read answers afterwards.
    fixture.reload();
    let session = fixture.authenticate().await;
    let (_, body) = send(fixture.app(), get_bearer("/workspace", &session)).await;
    assert_eq!(body["policy"], json!("strict"));

    let row = audit_lines(&fixture)
        .await
        .into_iter()
        .rev()
        .find(|row| row["kind"] == json!("workspace.policy"))
        .expect("the change is audited");
    assert_eq!(row["actor"], json!("session"));
    assert_eq!(
        row["detail"],
        json!("workspace_policy open -> strict; grants=0")
    );
}

#[tokio::test]
async fn an_operator_session_calls_a_service_but_cannot_administer() {
    let mut fixture = Fixture::new("operator-role");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

    // The same session, demoted: the token on disk is unchanged, only its role is.
    fixture.set_session_role("operator");

    for (path, body) in [
        ("/workspace/policy", json!({ "policy": "strict" })),
        (
            "/tokens",
            json!({
                "name": "an-operator-token",
                "device_id": device_id,
                "tools": ["files.read"],
                "allow_destructive": false,
            }),
        ),
    ] {
        let (status, refusal) = send(fixture.app(), post_json_bearer(path, &session, body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {refusal}");
        assert_eq!(
            refusal["error"],
            json!("workspace_policy_denied"),
            "{path}: an operator does not administer"
        );
    }

    // A service call is the operator's job: asking the console to sign a grant is allowed.
    let (status, granted) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "an operator may call: {granted}");
    assert_eq!(granted["grant"]["device_id"], json!(device_id));

    // A member is below the service rung: the same call is refused and audited.
    fixture.set_session_role("member");
    let (status, refusal) = send(
        fixture.app(),
        post_json_bearer(
            "/grants",
            &session,
            json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a member may not call: {refusal}"
    );
    assert_eq!(refusal["error"], json!("operator_required"));
}

#[tokio::test]
async fn an_invalid_policy_is_refused_audited_and_changes_nothing() {
    let fixture = Fixture::new("policy-invalid");
    let session = fixture.authenticate().await;
    for bad in ["STRICT", "closed", ""] {
        let (status, body) = send(
            fixture.app(),
            post_json_bearer("/workspace/policy", &session, json!({ "policy": bad })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}: {body}");
        assert_eq!(body["error"], json!("invalid_policy"), "{bad:?}");
    }
    assert!(
        stored_workspace(&fixture).get("policy").is_none(),
        "nothing set"
    );
    let refusals = audit_lines(&fixture)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("denied") && row["detail"] == json!("invalid_policy"))
        .count();
    assert_eq!(refusals, 3, "every refusal is audited");
}

#[tokio::test]
async fn a_grant_is_recorded_persisted_and_audited_once() {
    let fixture = Fixture::new("policy-grant");
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let session = fixture.authenticate().await;
    for _ in 0..2 {
        let (status, body) = send(
            fixture.app(),
            post_json_bearer(
                "/workspace/grants",
                &session,
                json!({ "device_id": device_id }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "the admin grants: {body}");
        assert_eq!(body["granted"], json!([device_id]));
    }
    assert_eq!(stored_workspace(&fixture)["granted"], json!([device_id]));

    // One row, not one per repeat: the second grant was already recorded.
    let rows: Vec<Value> = audit_lines(&fixture)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("workspace.grant"))
        .collect();
    assert_eq!(rows.len(), 1, "the repeat wrote no second row");
    assert_eq!(rows[0]["device_id"], json!(device_id));
}

#[tokio::test]
async fn a_grant_beyond_the_cap_is_refused_and_audited() {
    let mut fixture = Fixture::new("policy-cap");
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    // Fill the list directly: the cap is a property of the list, and 64 real registrations would
    // only test the registry. 64 is MAX_WORKSPACE_GRANTS in http.rs.
    let path = fixture._dir.join("data").join("workspace.json");
    let mut stored: Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("the workspace file"))
            .expect("JSON");
    stored["granted"] = json!((0..64)
        .map(|index| format!("{index:064x}"))
        .collect::<Vec<_>>());
    write_private(&path, serde_json::to_string(&stored).expect("JSON"));
    fixture.reload();

    let session = fixture.authenticate().await;
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/grants",
            &session,
            json!({ "device_id": device_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "the cap refuses: {body}");
    assert_eq!(body["error"], json!("grant_limit_reached"));
    assert_eq!(
        stored_workspace(&fixture)["granted"]
            .as_array()
            .unwrap()
            .len(),
        64
    );
    assert!(
        audit_lines(&fixture)
            .await
            .iter()
            .any(|row| row["kind"] == json!("denied")
                && row["detail"] == json!("grant_limit_reached"))
    );
}

#[tokio::test]
async fn a_grant_of_a_foreign_or_malformed_device_is_refused_without_content() {
    let mut fixture = Fixture::new("policy-grant-foreign");
    let b_id = fixture.seed_device(&workspace_b_hex(), &signing_key(DEVICE_B_KEY), "B desk");
    let session = fixture.authenticate().await;

    // A foreign id is absent from this workspace's registry view, so the read names it no more
    // than it names an id that exists nowhere: the same 404, no workspace and no device.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer("/workspace/grants", &session, json!({ "device_id": b_id })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a foreign device: {body}");
    assert_eq!(body["error"], json!("unknown_device"));
    assert!(body.get("device").is_none());

    // Anything that is not a canonical 32-byte hex id is refused before a lookup.
    for bad in ["not-hex", "", &"zz".repeat(32)] {
        let (status, body) = send(
            fixture.app(),
            post_json_bearer("/workspace/grants", &session, json!({ "device_id": bad })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad:?}: {body}");
        assert_eq!(body["error"], json!("invalid_device_id"), "{bad:?}");
    }
    assert!(stored_workspace(&fixture).get("granted").is_none());
}

/// A device removal is a revocation event: the workspace's grant epoch moves, so every grant and
/// token minted before it is stale even inside its own expiry. A token row from before the epoch
/// field is still a credential (the rolling-upgrade read), and the bump survives a reload.
#[tokio::test]
async fn removing_a_device_bumps_epoch_and_refuses_stale_grants() {
    let mut fixture = Fixture::new("epoch-bump");
    let (device_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let session = fixture.authenticate().await;
    // A device that advertised the pin keeps the epoch-bearing grant shape this test asserts.
    // The status frame and the capability are recorded together, so waiting for online is the
    // barrier before any grant is minted.
    let server = TestServer::start(&fixture.console).await;
    let mut pinned = open_channel(&server, &device_id, &token).await;
    pinned
        .send(WsMessage::Text(
            json!({
                "host": { "machine": "workshop", "caps": [] },
                "features": { "control_state": 1 }
            })
            .to_string(),
        ))
        .await
        .expect("the status frame is sent");
    let mut online = false;
    for _ in 0..100 {
        let (_, health) = send(fixture.app(), get_bearer("/health", &session)).await;
        if health["online"] == json!(1) {
            online = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(online, "the pinned device's status frame was recorded");
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    let door = format!("/mcp/{device_id}");
    let grant_body = || {
        json!({
            "device_id": device_id,
            "tools": ["files.read"],
            "expires_in_s": 60,
        })
    };

    // One grant and one token, both minted at the opening epoch.
    let (status, grant) = send(
        fixture.app(),
        post_json_bearer("/grants", &session, grant_body()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the console signs: {grant}");
    let stale_grant = hex(&serde_json::to_vec(&grant).expect("grant JSON"));
    let (token_id, token) = fixture
        .create_device_token_with_id(&session, &device_id)
        .await;
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the token is live at epoch 1: {body}"
    );

    // Removing the other device is a revocation: the epoch moves and is persisted.
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{other_id}"), &session),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the device is removed: {body}"
    );
    assert_eq!(
        stored_workspace(&fixture)["grant_epoch"],
        json!(2),
        "the bump is on disk"
    );

    // The grant signed at epoch 1 is refused by a closed-set code that names nothing.
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&door, &stale_grant, ping.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a stale grant: {body}");
    assert_eq!(body["error"], json!("stale_epoch"));
    let text = body.to_string();
    assert!(
        !text.contains(&fixture.workspace_hex()),
        "no workspace id: {text}"
    );
    assert!(!text.contains(&device_id), "no device id: {text}");

    // The token minted at epoch 1 is refused too, and its answer carries no secret.
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
    assert_eq!(body["error"], json!("unauthorized"));
    assert!(
        !body.to_string().contains(&token),
        "the token never crosses"
    );

    // A grant minted now carries epoch 2 and is admitted.
    let (status, fresh) = send(
        fixture.app(),
        post_json_bearer("/grants", &session, grant_body()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "a fresh grant: {fresh}");
    assert_eq!(
        fresh["grant"]["grant_epoch"],
        json!(2),
        "the new grant carries the new epoch"
    );
    let fresh_grant = hex(&serde_json::to_vec(&fresh).expect("grant JSON"));
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&door, &fresh_grant, ping.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the fresh grant admits: {body}");
    assert_eq!(body["result"], json!({}));

    // Dual-read: the same token row with the epoch field stripped is a legacy row and is admitted.
    let path = fixture._dir.join("data").join("tokens.json");
    let mut rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the token file")).expect("JSON");
    for row in &mut rows {
        if row["id"] == json!(token_id) {
            row.as_object_mut()
                .expect("an object")
                .remove("grant_epoch");
        }
    }
    write_private(&path, serde_json::to_string(&rows).expect("JSON"));
    fixture.reload();
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &token, ping.clone())).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a legacy token row is still a credential: {body}"
    );

    // The bump survives a reload: the old grant is still stale.
    fixture.reload();
    let (status, body) = send(fixture.app(), post_json_bearer(&door, &stale_grant, ping)).await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "still stale after reload: {body}"
    );
    assert_eq!(body["error"], json!("stale_epoch"));

    // Exactly one audited epoch-change row.
    let rows: Vec<Value> = audit_lines(&fixture)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("workspace.epoch"))
        .collect();
    assert_eq!(rows.len(), 1, "one row for the one bump");
    assert_eq!(rows[0]["detail"], json!("grant_epoch 1 -> 2"));
    assert_eq!(rows[0]["actor"], json!("session"));
}

// --------------------------------------------------------------------------------------------
// P3-5: principals, join, roles and revocation (all seven brief tests, RED first).
// --------------------------------------------------------------------------------------------

static P3_PRINCIPALS_ONCE: std::sync::Once = std::sync::Once::new();

/// The flag is read at console load, so set it before a fixture loads one.
fn enable_principals() {
    P3_PRINCIPALS_ONCE.call_once(|| std::env::set_var("SUMMRISE_P3_PRINCIPALS", "1"));
}

fn p3_data(fixture: &Fixture) -> std::path::PathBuf {
    fixture._dir.join("data")
}

async fn issue_join_code(fixture: &Fixture, session: &str, role: &str) -> (StatusCode, Value) {
    send(
        fixture.app(),
        post_json_bearer("/members/join-codes", session, json!({ "role": role })),
    )
    .await
}

async fn join_with(fixture: &Fixture, code: &str) -> (StatusCode, Value) {
    send(fixture.app(), post_json("/join", json!({ "code": code }))).await
}

fn joined_id(members: &Value, role: &str) -> String {
    members["members"]
        .as_array()
        .expect("a member list")
        .iter()
        .find(|member| member["role"] == json!(role))
        .unwrap_or_else(|| panic!("a member with role {role}"))["principal"]
        .as_str()
        .expect("a principal id")
        .to_owned()
}

fn grant_body(device_id: &str) -> Value {
    json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 })
}

#[tokio::test]
async fn a_joined_principal_gets_its_role_and_a_second_principal_makes_strict_the_default() {
    enable_principals();
    let fixture = Fixture::new("p3-join-role");
    let owner = fixture.authenticate().await;
    let (status, issued) = issue_join_code(&fixture, &owner, "operator").await;
    assert_eq!(status, StatusCode::OK, "a join code: {issued}");
    let code = issued["code"].as_str().expect("a join code").to_owned();
    let (status, joined) = join_with(&fixture, &code).await;
    assert_eq!(status, StatusCode::OK, "the join: {joined}");
    let session = joined["token"].as_str().expect("a session").to_owned();

    let (status, workspace) = send(fixture.app(), get_bearer("/workspace", &session)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the joined principal reads: {workspace}"
    );
    assert_eq!(
        workspace["policy"],
        json!("strict"),
        "two principals default to strict"
    );
    assert_eq!(workspace["principals"], json!(2));

    let (status, members) = send(fixture.app(), get_bearer("/members", &session)).await;
    assert_eq!(status, StatusCode::OK, "members: {members}");
    let list = members["members"].as_array().expect("a member list");
    assert_eq!(list.len(), 2, "the owner and the joined principal");
    let operator = list
        .iter()
        .find(|member| member["role"] == json!("operator"))
        .expect("the joined operator");
    let id = operator["principal"]
        .as_str()
        .expect("a principal id")
        .to_owned();
    assert_eq!(id.len(), 32, "a principal id is 16 bytes of hex");
    assert_ne!(id, "00".repeat(16), "a joined principal is not the owner");

    let (status, refusal) = join_with(&fixture, &code).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a code is one-time: {refusal}"
    );
    assert_eq!(refusal["error"], json!("join_code_denied"));
}

#[tokio::test]
async fn the_owner_session_without_a_principal_id_reads_as_owner() {
    enable_principals();
    let mut fixture = Fixture::new("p3-legacy-session");
    let session = fixture.authenticate().await;
    let path = p3_data(&fixture).join("sessions.json");
    let mut rows: Vec<Value> =
        serde_json::from_slice(&fs::read(&path).expect("the sessions")).expect("session JSON");
    for row in &mut rows {
        row.as_object_mut()
            .expect("a session row")
            .remove("principal");
    }
    write_private(
        &path,
        serde_json::to_string(&rows).expect("the rows serialize"),
    );
    fixture.reload();

    let (status, members) = send(fixture.app(), get_bearer("/members", &session)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a legacy session still reads: {members}"
    );
    let list = members["members"].as_array().expect("a member list");
    assert_eq!(list.len(), 1, "one owner");
    assert_eq!(list[0]["principal"], json!("00".repeat(16)));
    assert_eq!(list[0]["role"], json!("admin"));
}

#[tokio::test]
async fn a_join_code_from_another_workspace_is_refused_with_a_bare_code_and_stays_unspent() {
    enable_principals();
    let issuer = Fixture::new("p3-join-issuer");
    let owner = issuer.authenticate().await;
    let (status, issued) = issue_join_code(&issuer, &owner, "member").await;
    assert_eq!(status, StatusCode::OK, "issued: {issued}");
    let code = issued["code"].as_str().expect("a join code").to_owned();

    let mut other = Fixture::new("p3-join-other");
    let bytes = fs::read(p3_data(&issuer).join("join-codes.json")).expect("the issuer's codes");
    write_private(
        &p3_data(&other).join("join-codes.json"),
        String::from_utf8(bytes).expect("code JSON"),
    );
    other.reload();

    let (status, refusal) = join_with(&other, &code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a foreign code: {refusal}");
    assert_eq!(refusal["error"], json!("join_code_denied"));
    assert!(
        !refusal.to_string().contains(&issuer.workspace_hex())
            && !refusal.to_string().contains(&other.workspace_hex()),
        "the answer names no workspace"
    );

    // The refusal never spent it: its real workspace can still join with the same code.
    let (status, joined) = join_with(&issuer, &code).await;
    assert_eq!(status, StatusCode::OK, "still unspent: {joined}");
}

#[tokio::test]
async fn a_member_cannot_call_a_service_or_change_policy_but_an_operator_calls_and_an_admin_administers(
) {
    enable_principals();
    let fixture = Fixture::new("p3-role-bounds");
    let admin = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;

    let (_, issued) = issue_join_code(&fixture, &admin, "member").await;
    let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
    let member = joined["token"].as_str().unwrap().to_owned();
    let (_, issued) = issue_join_code(&fixture, &admin, "operator").await;
    let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
    let operator = joined["token"].as_str().unwrap().to_owned();

    // A member reads the console but reaches neither rung.
    let (status, _) = send(fixture.app(), get_bearer("/workspace", &member)).await;
    assert_eq!(status, StatusCode::OK, "a member sees the workspace");
    for (path, body, expected) in [
        ("/grants", grant_body(&device_id), "operator_required"),
        (
            "/workspace/policy",
            json!({ "policy": "strict" }),
            "workspace_policy_denied",
        ),
    ] {
        let (status, refusal) = send(fixture.app(), post_json_bearer(path, &member, body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {refusal}");
        assert_eq!(refusal["error"], json!(expected), "{path}");
    }

    // An operator calls a service but does not administer.
    let (status, granted) = send(
        fixture.app(),
        post_json_bearer("/grants", &operator, grant_body(&device_id)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "an operator calls: {granted}");
    let (status, refusal) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/policy",
            &operator,
            json!({ "policy": "strict" }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "an operator does not administer: {refusal}"
    );
    assert_eq!(refusal["error"], json!("workspace_policy_denied"));

    // An admin administers.
    let (status, changed) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &admin, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "an admin administers: {changed}");
}

#[tokio::test]
async fn removing_a_member_bumps_the_epoch_and_drops_their_sessions() {
    enable_principals();
    let fixture = Fixture::new("p3-remove");
    let admin = fixture.authenticate().await;
    let (_, issued) = issue_join_code(&fixture, &admin, "operator").await;
    let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
    let joined_session = joined["token"].as_str().unwrap().to_owned();
    let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
    let id = joined_id(&members, "operator");

    let before = stored_workspace(&fixture)["grant_epoch"].as_u64().unwrap();
    let (status, body) = send(
        fixture.app(),
        post_json_bearer(&format!("/members/{id}/remove"), &admin, json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the removal: {body}");
    assert_eq!(
        stored_workspace(&fixture)["grant_epoch"],
        json!(before + 1),
        "the existing epoch is the revocation mechanism"
    );
    let (status, refusal) = send(fixture.app(), get_bearer("/workspace", &joined_session)).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "their session is gone: {refusal}"
    );
    let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
    assert_eq!(
        members["members"].as_array().unwrap().len(),
        1,
        "only the owner remains"
    );

    let rows = audit_lines(&fixture).await;
    let epoch_rows: Vec<&Value> = rows
        .iter()
        .filter(|row| row["kind"] == json!("workspace.epoch"))
        .collect();
    assert_eq!(
        epoch_rows.len(),
        1,
        "the epoch row is the only row for the change"
    );
    assert!(
        !epoch_rows[0].to_string().contains(&id),
        "no principal id in the row"
    );
}

#[tokio::test]
async fn a_role_change_is_audited_once_and_carries_no_principal_id() {
    enable_principals();
    let fixture = Fixture::new("p3-role-change");
    let admin = fixture.authenticate().await;
    let _ = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (_, issued) = issue_join_code(&fixture, &admin, "member").await;
    let (_, joined) = join_with(&fixture, issued["code"].as_str().unwrap()).await;
    let session = joined["token"].as_str().unwrap().to_owned();
    let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
    let id = joined_id(&members, "member");

    let before = stored_workspace(&fixture)["grant_epoch"].as_u64().unwrap();
    let (status, changed) = send(
        fixture.app(),
        post_json_bearer(
            &format!("/members/{id}/role"),
            &admin,
            json!({ "role": "operator" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "the role change: {changed}");
    assert_eq!(stored_workspace(&fixture)["grant_epoch"], json!(before + 1));
    let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
    assert_eq!(joined_id(&members, "operator"), id, "the role is persisted");

    // One revocation mechanism for every member change: the epoch moves and that member's old
    // sessions are gone; an admin re-issues a join code to let them back in at the new role.
    let (status, refusal) = send(fixture.app(), get_bearer("/workspace", &session)).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "their old session is gone: {refusal}"
    );

    let rows = audit_lines(&fixture).await;
    let epoch_rows: Vec<&Value> = rows
        .iter()
        .filter(|row| row["kind"] == json!("workspace.epoch"))
        .collect();
    assert_eq!(epoch_rows.len(), 1, "one audited row for the change");
    assert!(
        !epoch_rows[0].to_string().contains(&id),
        "no principal id in the row"
    );
    assert!(
        !epoch_rows[0].to_string().contains(&fixture.workspace_hex()),
        "no workspace id in the row"
    );
}

#[tokio::test]
async fn a_legacy_workspace_file_reads_as_one_admin_member_and_is_not_rewritten_on_load() {
    enable_principals();
    let mut fixture = Fixture::new("p3-legacy-workspace");
    let session = fixture.authenticate().await;
    let path = p3_data(&fixture).join("workspace.json");
    let legacy = format!(
        "{{\"id\":\"{}\",\"name\":\"Local\",\"principals\":1,\"granted\":[],\"grant_epoch\":1}}",
        fixture.workspace_hex()
    );
    fs::write(&path, &legacy).expect("a legacy workspace file");
    let before = fs::read(&path).expect("the file before load");
    fixture.reload();

    let (status, members) = send(fixture.app(), get_bearer("/members", &session)).await;
    assert_eq!(status, StatusCode::OK, "legacy members: {members}");
    let list = members["members"].as_array().expect("a member list");
    assert_eq!(list.len(), 1, "one owner admin");
    assert_eq!(list[0]["principal"], json!("00".repeat(16)));
    assert_eq!(list[0]["role"], json!("admin"));
    assert_eq!(
        fs::read(&path).expect("the file after load"),
        before,
        "load never rewrites it"
    );
}
// ---- P3-2: the console mints the signed (workspace, node, peer key) credential ----

/// `SUMMRISE_P3_CLAIMS` is process-wide. The tests that flip it hold this lock for the whole
/// request window and clear it on drop, so neither a passing nor a failed assertion can leak it.
static CLAIMS_ENV_LOCK: Mutex<()> = Mutex::new(());

struct ClaimsEnv {
    _guard: ClaimsEnvGuard,
    _lock: std::sync::MutexGuard<'static, ()>,
}

struct ClaimsEnvGuard;

impl Drop for ClaimsEnvGuard {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_P3_CLAIMS");
    }
}

fn claims_env(value: Option<&str>) -> ClaimsEnv {
    let lock = CLAIMS_ENV_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match value {
        Some(value) => std::env::set_var("SUMMRISE_P3_CLAIMS", value),
        None => std::env::remove_var("SUMMRISE_P3_CLAIMS"),
    }
    ClaimsEnv {
        _guard: ClaimsEnvGuard,
        _lock: lock,
    }
}

/// Register with one code and return the whole response body, not just `(id, token)`.
async fn register_body(fixture: &Fixture, key: &SigningKey) -> Value {
    let session = fixture.authenticate().await;
    let code = fixture.enroll(&session).await;
    let (status, body) = fixture
        .register_with_code(key, &code, fixture.now_ms())
        .await;
    assert_eq!(status, StatusCode::OK, "register: {body}");
    body
}

#[tokio::test]
async fn a_registration_answers_with_a_credential_the_device_key_verifies() {
    let _env = claims_env(Some("1"));
    let fixture = Fixture::new("p3-2-mint");
    let key = signing_key(DEVICE_A_KEY);

    let body = register_body(&fixture, &key).await;
    let envelope: EnrollmentEnvelope = serde_json::from_value(
        body.get("enrollment")
            .expect("the flag adds one credential member")
            .clone(),
    )
    .expect("the credential is the v1 envelope");

    let id = public_hex(&key);
    assert_eq!(envelope.enrollment.v, 1);
    assert_eq!(envelope.enrollment.workspace, fixture.workspace_hex());
    assert_eq!(envelope.enrollment.node, id);
    assert_eq!(envelope.enrollment.peer_key, id);
    assert_eq!(envelope.enrollment.grant_epoch, 1);
    assert_eq!(envelope.enrollment.issued_at_ms, START_MS);

    // The key the device pins at build time is this console's grant key: verify with that key,
    // with no trusted field from the response other than the three facts under test.
    let grant_key = SigningKey::from_bytes(&GRANT_SEED);
    summrise_console::verify_enrollment(
        &grant_key.verifying_key(),
        &envelope,
        &fixture.workspace_hex(),
        &id,
    )
    .expect("the device key verifies the signed triple");
}

#[tokio::test]
async fn the_flag_off_registration_response_is_byte_identical() {
    let _env = claims_env(None);
    let fixture = Fixture::new("p3-2-legacy-bytes");
    let key = signing_key(DEVICE_B_KEY);

    let body = register_body(&fixture, &key).await;
    assert!(
        body.get("enrollment").is_none(),
        "flag off adds no member: {body}"
    );
    let expected = serde_json::json!({
        "id": public_hex(&key),
        "public_key": public_hex(&key),
        "registered_at_ms": START_MS,
        "last_seen_ms": START_MS,
        "token": body["token"].as_str().expect("a token"),
    });
    assert_eq!(
        serde_json::to_string(&body).expect("the body serializes"),
        serde_json::to_string(&expected).expect("the legacy shape serializes"),
        "the flag-off response is today's bytes, in today's field order"
    );
}

#[tokio::test]
async fn the_credential_never_reaches_the_audit() {
    let _env = claims_env(Some("1"));
    let fixture = Fixture::new("p3-2-audit");
    let key = signing_key(DEVICE_A_KEY);

    let body = register_body(&fixture, &key).await;
    let signature = body["enrollment"]["signature"]
        .as_str()
        .expect("a signature")
        .to_owned();
    let rows = audit_lines(&fixture).await;
    let audit = serde_json::to_string(&rows).expect("the audit serializes");
    assert!(
        rows.iter().all(|row| row.get("enrollment").is_none()),
        "no row carries the credential member: {audit}"
    );
    assert!(!audit.contains(&signature), "no signature: {audit}");
    assert!(
        !audit.contains(&fixture.workspace_hex()),
        "no workspace id in a caller-facing row: {audit}"
    );
}

/// G8 mixed fleet: a 2.0.47 device reads the flag-on registration answer with its own
/// `{id, token}` reader (`parse_enrollment`, 2.0.47 `device/device/src/console.rs:276-300`).
/// The credential member is unknown to it, and serde ignores an unknown member, so enrollment
/// proceeds with exactly the id and token it used before.
#[tokio::test]
async fn an_old_device_reads_the_credential_registration_response() {
    let _env = claims_env(Some("1"));
    let fixture = Fixture::new("p3-2-old-reader");
    let key = signing_key(DEVICE_A_KEY);
    let body = register_body(&fixture, &key).await;
    assert!(
        body.get("enrollment").is_some(),
        "the flag adds the credential member: {body}"
    );

    #[derive(serde::Deserialize)]
    struct Enrollment2047 {
        id: String,
        token: String,
    }
    let old: Enrollment2047 = serde_json::from_value(body.clone())
        .expect("the 2.0.47 {id, token} reader accepts the answer");
    assert_eq!(old.id, public_hex(&key));
    assert_eq!(
        Some(old.token.as_str()),
        body["token"].as_str(),
        "the old device keeps the token it was given"
    );
}

// --------------------------------------------------------------------------------------------
// C1-2: the console mints the portable principal assertion (the brief's eight tests, RED first).
// --------------------------------------------------------------------------------------------

/// `SUMMRISE_C1_ASSERTIONS` is process-wide and read once at console load. Every test below holds
/// this lock for its whole fixture lifetime, so two tests never load consoles under two values.
static C1_ENV_LOCK: Mutex<()> = Mutex::new(());

struct C1Env {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl Drop for C1Env {
    fn drop(&mut self) {
        std::env::remove_var("SUMMRISE_C1_ASSERTIONS");
    }
}

/// Set (or clear) the mint flag before a fixture loads, and restore it on drop.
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

/// The client half of a holder proof: its public key is the only part the assertion carries.
fn holder_key() -> SigningKey {
    signing_key(0x77)
}

fn mint_request(holder: &str, audience: &str, ttl_ms: Option<u64>) -> Value {
    let mut body = json!({ "holder": holder, "audience": audience });
    if let Some(ttl) = ttl_ms {
        body["ttl_ms"] = json!(ttl);
    }
    body
}

async fn mint(fixture: &Fixture, credential: &str, body: Value) -> (StatusCode, Value) {
    send(
        fixture.app(),
        post_json_bearer("/principal/assertion", credential, body),
    )
    .await
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&text[index..index + 2], 16)
                .expect("the fixture writes lowercase hex")
        })
        .collect()
}

/// The envelope, read back through the wire's own validator and checked against the root key.
///
/// Every grammar rule is re-applied by `AssertionEnvelope::from_value`; verifying here with the
/// console's grant key proves the mint used the one trust root a device already pins.
fn verified_assertion(body: &Value) -> summrise_protocol::AssertionEnvelope {
    let envelope =
        summrise_protocol::AssertionEnvelope::from_value(body).expect("a v1 assertion envelope");
    let grant_key = SigningKey::from_bytes(&GRANT_SEED);
    let signature = ed25519_dalek::Signature::from_slice(&unhex(&envelope.signature))
        .expect("a 64-byte signature");
    grant_key
        .verifying_key()
        .verify_strict(
            envelope.assertion.canonical_message().as_bytes(),
            &signature,
        )
        .expect("the workspace root signed these claims");
    envelope
}

#[tokio::test]
async fn a_session_principal_gets_a_signed_assertion_for_its_workspace() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-session-mint");
    let session = fixture.authenticate().await;
    let holder = public_hex(&holder_key());

    let (status, body) = mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
    assert_eq!(status, StatusCode::OK, "mint: {body}");
    let claims = verified_assertion(&body).assertion;

    use summrise_protocol::principal::{Policy, Role};
    assert_eq!(claims.v, 1);
    assert_eq!(claims.workspace, fixture.workspace_hex());
    assert_eq!(
        claims.principal,
        "00".repeat(16),
        "the operator session is the owner principal"
    );
    assert_eq!(claims.role, Role::Admin);
    assert_eq!(
        claims.policy,
        Policy::Open,
        "one principal defaults to open"
    );
    assert_eq!(claims.grant_epoch, 1);
    assert_eq!(claims.audience, summrise_protocol::Audience::Workspace);
    assert_eq!(claims.holder, holder);
    assert_eq!(claims.issued_at_ms, fixture.now_ms());
    assert_eq!(
        claims.expires_at_ms,
        fixture.now_ms() + 5 * 60 * 1000,
        "the default lives five minutes, the epoch credential max's own scale"
    );
    assert_eq!(claims.nonce.len(), 32, "a fresh correlation nonce");
    assert!(
        claims.services.is_none(),
        "a session has no token tool list to project"
    );
    assert!(!claims.allow_destructive, "consent is never a default");
}

#[tokio::test]
async fn a_member_assertion_names_member_and_an_operator_names_operator() {
    enable_principals();
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-roles");
    let admin = fixture.authenticate().await;

    let (_, operator_code) = issue_join_code(&fixture, &admin, "operator").await;
    let (_, operator) = join_with(&fixture, operator_code["code"].as_str().unwrap()).await;
    let operator_session = operator["token"].as_str().unwrap().to_owned();
    let (_, member_code) = issue_join_code(&fixture, &admin, "member").await;
    let (_, member) = join_with(&fixture, member_code["code"].as_str().unwrap()).await;
    let member_session = member["token"].as_str().unwrap().to_owned();

    // Two principals make strict the default; the owner re-opens it so a workspace audience is
    // mintable and this test reads the role claim rather than the policy refusal.
    let (status, _) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &admin, json!({ "policy": "open" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    use summrise_protocol::principal::Role;
    let holder = public_hex(&holder_key());
    let (status, body) = mint(
        &fixture,
        &operator_session,
        mint_request(&holder, "workspace", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "operator mint: {body}");
    assert_eq!(verified_assertion(&body).assertion.role, Role::Operator);

    let (status, body) = mint(
        &fixture,
        &member_session,
        mint_request(&holder, "workspace", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "member mint: {body}");
    let claims = verified_assertion(&body).assertion;
    assert_eq!(claims.role, Role::Member);
    // The principal claim is the joined member's own id, never the owner's.
    let (_, members) = send(fixture.app(), get_bearer("/members", &admin)).await;
    assert_eq!(claims.principal, joined_id(&members, "member"));
}

#[tokio::test]
async fn the_assertion_carries_the_current_grant_epoch_and_policy() {
    let _env = c1_assertions(true);
    let mut fixture = Fixture::new("c1-epoch-policy");
    let session = fixture.authenticate().await;
    let (status, _) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // A later revocation moved the epoch: the persisted workspace is the state the mint reads.
    let path = fixture._dir.join("data").join("workspace.json");
    let mut stored: Value =
        serde_json::from_slice(&fs::read(&path).expect("the workspace")).expect("workspace JSON");
    stored["grant_epoch"] = json!(7);
    write_private(
        &path,
        serde_json::to_string(&stored).expect("the workspace serializes"),
    );
    fixture.reload();

    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/grants",
            &session,
            json!({ "device_id": device_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let holder = public_hex(&holder_key());
    let (status, body) = mint(
        &fixture,
        &session,
        mint_request(&holder, &format!("device:{device_id}"), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "strict device mint: {body}");
    let claims = verified_assertion(&body).assertion;
    assert_eq!(claims.grant_epoch, 7, "the epoch in force at mint");
    assert_eq!(
        claims.policy,
        summrise_protocol::principal::Policy::Strict,
        "the profile in force at mint"
    );
    assert_eq!(
        claims.audience,
        summrise_protocol::Audience::Device(device_id)
    );
}

/// The mint's certificate delivery: no subkey means no header (the old response exactly); a
/// subkey means the header carries the root-signed certificate and nothing private.
#[tokio::test]
async fn the_mint_reports_the_subkey_certificate_in_a_header_only_when_one_signed() {
    let _env = c1_assertions(true);
    let holder = public_hex(&holder_key());

    // The root path: no header, and the body is the envelope the route always returned.
    let fixture = Fixture::new("c1-mint-no-subkey");
    let session = fixture.authenticate().await;
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json_bearer(
            "/principal/assertion",
            &session,
            mint_request(&holder, "workspace", None),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(
        headers.get("x-summrise-subkey").is_none(),
        "no subkey, no header"
    );
    verified_assertion(&body);

    // The subkey path: the same body shape, plus the certificate.
    let mut fixture = Fixture::new("c1-mint-subkey");
    fixture.with_subkey();
    let session = fixture.authenticate().await;
    let (status, headers, body) = send_with_headers(
        fixture.app(),
        post_json_bearer(
            "/principal/assertion",
            &session,
            mint_request(&holder, "workspace", None),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let envelope =
        summrise_protocol::AssertionEnvelope::from_value(&body).expect("a v1 assertion envelope");
    let raw = headers
        .get("x-summrise-subkey")
        .expect("the certificate header")
        .to_str()
        .expect("the certificate JSON is ASCII");
    let certificate = summrise_protocol::SubkeyCertificate::from_value(
        &serde_json::from_str(raw).expect("the header is the certificate JSON"),
    )
    .expect("a certificate");
    let subkey = certificate
        .verify_chain(
            &SigningKey::from_bytes(&GRANT_SEED).verifying_key(),
            0,
            envelope.assertion.grant_epoch,
            START_MS,
        )
        .expect("the chain verifies against the pinned root");
    assert_eq!(subkey, SigningKey::from_bytes(&SUBKEY_SEED).verifying_key());
    // The assertion is signed by the chained subkey, not by the root.
    let signature = ed25519_dalek::Signature::from_slice(&unhex(&envelope.signature))
        .expect("a 64-byte signature");
    subkey
        .verify_strict(
            envelope.assertion.canonical_message().as_bytes(),
            &signature,
        )
        .expect("the subkey signed");
    assert!(
        SigningKey::from_bytes(&GRANT_SEED)
            .verifying_key()
            .verify_strict(
                envelope.assertion.canonical_message().as_bytes(),
                &signature
            )
            .is_err(),
        "the root did not sign this one"
    );
    // No private fact rides the header: the subkey's seed never appears.
    assert!(
        !raw.contains(&hex(&SUBKEY_SEED)),
        "the seed never leaves its file"
    );
}

#[tokio::test]
async fn a_holder_key_is_required_and_a_malformed_one_is_refused() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-holder");
    let session = fixture.authenticate().await;

    // Required: a mint with no holder could never be proven by anyone.
    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/principal/assertion",
            &session,
            json!({ "audience": "workspace" }),
        ),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "the body cannot describe a mint without the key it is for"
    );

    // Uppercase, short and a 32-byte value that is not an Ed25519 point (y = 2 has no x) are
    // each not a holder key; each refusal is the same closed, fieldless code and names nothing
    // the caller sent.
    for holder in [
        public_hex(&holder_key()).to_uppercase(),
        "ab".repeat(16),
        format!("02{}", "00".repeat(31)),
    ] {
        let (status, body) =
            mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "holder {holder}: {body}");
        assert_eq!(body["error"], json!("invalid_holder"));
        assert_eq!(body.as_object().map(|object| object.len()), Some(1));
    }
}

#[tokio::test]
async fn the_flag_off_route_is_not_registered() {
    let _env = c1_assertions(false);
    let fixture = Fixture::new("c1-flag-off");
    let session = fixture.authenticate().await;
    let holder = public_hex(&holder_key());

    let (status, body) = mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
    // The path is not a route at all: it falls to the console's page-shaped fallback, which is the
    // same answer any unknown page path gets. What matters is that it is not a mint.
    assert_eq!(
        status,
        StatusCode::SEE_OTHER,
        "the flag off mounts nothing: {body}"
    );
    assert_ne!(body["assertion"], json!({}), "no assertion is minted");
    // Not merely a handler answering 404: a registered POST would answer 405 to this probe and
    // name POST in Allow, so this proves the path is absent from the router.
    let request = Request::builder()
        .uri("/principal/assertion")
        .method("PUT")
        .body(Body::empty())
        .expect("a request");
    let response = fixture
        .app()
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert!(response.headers().get(header::ALLOW).is_none());
}

#[tokio::test]
async fn a_strict_workspace_mints_only_a_granted_device_audience() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-strict");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let holder = public_hex(&holder_key());

    // Open: the workspace audience is mintable.
    let (status, body) = mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let (status, _) = send(
        fixture.app(),
        post_json_bearer("/workspace/policy", &session, json!({ "policy": "strict" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Strict: a workspace-wide assertion is refused at mint, before a device ever sees it.
    let (status, body) = mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("assertion_policy_denied"));

    // A device audience is minted only for a device this workspace granted.
    let device_audience = format!("device:{device_id}");
    let (status, body) = mint(
        &fixture,
        &session,
        mint_request(&holder, &device_audience, None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], json!("assertion_policy_denied"));

    let (status, _) = send(
        fixture.app(),
        post_json_bearer(
            "/workspace/grants",
            &session,
            json!({ "device_id": device_id }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = mint(
        &fixture,
        &session,
        mint_request(&holder, &device_audience, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        verified_assertion(&body).assertion.audience,
        summrise_protocol::Audience::Device(device_id)
    );
}

#[tokio::test]
async fn a_token_backed_request_projects_its_services_and_a_session_omits_them() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-token-services");
    let session = fixture.authenticate().await;
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let token = fixture.create_device_token(&session, &device_id).await;
    let holder = public_hex(&holder_key());

    // The bearer is a permanent token: its tool list is the assertion's service ceiling.
    let (status, body) = mint(
        &fixture,
        &token,
        mint_request(&holder, &format!("device:{device_id}"), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "token mint: {body}");
    let claims = verified_assertion(&body).assertion;
    assert_eq!(
        claims.services,
        Some(vec![
            summrise_protocol::ServiceName::parse("files").expect("a service name")
        ]),
        "the capability of the token's one tool, not a new stored ACL"
    );
    assert_eq!(
        claims.role,
        summrise_protocol::principal::Role::Admin,
        "the record's role claim travels"
    );

    // The same request as the operator's session carries no services claim: nothing narrowed it.
    let (status, body) = mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
    assert_eq!(status, StatusCode::OK, "session mint: {body}");
    assert!(verified_assertion(&body).assertion.services.is_none());
}

#[tokio::test]
async fn the_page_door_dual_reads_assertion_then_cookie() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-page-dual-read");
    let session = fixture.authenticate().await;
    let holder = public_hex(&holder_key());

    let cookie_request = |body: Value, credential: Option<&str>| {
        let mut builder = Request::builder()
            .uri("/principal/assertion")
            .method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            // CSRF-1: a cookie-ambient write names its (derived) origin.
            .header(header::HOST, "console.test")
            .header(header::ORIGIN, "http://console.test")
            .header(header::COOKIE, format!("summrise_session={session}"));
        if let Some(value) = credential {
            builder = builder.header("x-summrise-principal-credential", value);
        }
        builder
            .body(Body::from(body.to_string()))
            .expect("a request")
    };

    // No credential member: today's cookie session is the whole path, byte-for-byte.
    let (status, assertion) = send(
        fixture.app(),
        cookie_request(mint_request(&holder, "workspace", None), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "cookie fallback: {assertion}");

    // A page's credential is parsed first and bound to the holder the mint names; the console has
    // no pin, so it never treats the claim itself as authority.
    let proof = summrise_protocol::HolderProof {
        v: 1,
        assertion_hash: "00".repeat(32),
        nonce: "11".repeat(16),
        issued_at_ms: fixture.now_ms(),
        target: "page:00112233445566778899aabbccddeeff".to_owned(),
        request_hash: "22".repeat(32),
    };
    let signature = holder_key().sign(proof.canonical_message().as_bytes());
    let credential = json!({
        "assertion": assertion,
        "proof": {
            "proof": proof,
            "signature": hex(&signature.to_bytes()),
        },
    });
    let text = credential.to_string();
    let (status, body) = send(
        fixture.app(),
        cookie_request(mint_request(&holder, "workspace", None), Some(&text)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "holder matches: {body}");
    assert!(verified_assertion(&body).assertion.holder == holder);

    let other = public_hex(&signing_key(0x88));
    let (status, body) = send(
        fixture.app(),
        cookie_request(mint_request(&other, "workspace", None), Some(&text)),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "bound holder: {body}");
    assert_eq!(body["error"], json!("holder_mismatch"));

    // A bearer record and a credential are two authorities on one request, not a first-wins read.
    let mut both = cookie_request(mint_request(&holder, "workspace", None), Some(&text));
    both.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {session}").parse().expect("a header value"),
    );
    let (status, body) = send(fixture.app(), both).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "one authority: {body}");
    assert_eq!(body["error"], json!("multiple_authorities"));
}

/// C1-6: the holder key a client generates is the key the mint binds, and the proof that client
/// signs verifies against the assertion's public half - the private key never reaches the console.
#[tokio::test]
async fn a_client_holder_key_round_trips_through_the_mint_route() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-holder-round-trip");
    let session = fixture.authenticate().await;
    let holder = holder_key();
    let holder_hex = public_hex(&holder);

    let (status, body) = mint(
        &fixture,
        &session,
        mint_request(&holder_hex, "workspace", None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "mint: {body}");
    let envelope = verified_assertion(&body);
    assert_eq!(
        envelope.assertion.holder, holder_hex,
        "the mint names the client's key"
    );

    // The client half: one proof for one page request, signed in memory by the holder key over
    // the hash a peer computes from the envelope it was handed (canonical message, newline,
    // signature hex).
    let mut hasher = Sha256::new();
    hasher.update(envelope.assertion.canonical_message().as_bytes());
    hasher.update(b"\n");
    hasher.update(envelope.signature.as_bytes());
    let assertion_hash = hex(&hasher.finalize());
    let proof = summrise_protocol::HolderProof {
        v: summrise_protocol::PROOF_VERSION,
        assertion_hash,
        nonce: "bb".repeat(16),
        issued_at_ms: fixture.now_ms(),
        target: format!("page:{}", "cc".repeat(16)),
        request_hash: "dd".repeat(32),
    };
    let signature = holder.sign(proof.canonical_message().as_bytes());
    let holder_bytes: [u8; 32] = unhex(&envelope.assertion.holder)
        .try_into()
        .expect("an Ed25519 public key is 32 bytes");
    let verifier = ed25519_dalek::VerifyingKey::from_bytes(&holder_bytes)
        .expect("the minted holder is a curve point");
    verifier
        .verify_strict(proof.canonical_message().as_bytes(), &signature)
        .expect("the assertion's holder verifies the client's proof");
}

#[tokio::test]
async fn an_assertion_is_never_written_to_audit_or_disk() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-no-persist");
    let session = fixture.authenticate().await;
    let holder = public_hex(&holder_key());
    let (status, body) = mint(&fixture, &session, mint_request(&holder, "workspace", None)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let envelope = verified_assertion(&body);
    let signature = envelope.signature.clone();

    // One auth row names the mint by its via and its actor, and carries no principal id, no
    // holder key and no signature.
    let rows = audit_lines(&fixture).await;
    let mint_rows: Vec<&Value> = rows
        .iter()
        .filter(|row| row["kind"] == json!("auth") && row["detail"] == json!("assertion"))
        .collect();
    assert_eq!(mint_rows.len(), 1, "one row for one mint: {rows:?}");
    assert_eq!(
        mint_rows[0]["actor"],
        json!("admin"),
        "the actor is the role label"
    );
    let audit_text = serde_json::to_string(&rows).expect("the audit serializes");
    assert!(
        !audit_text.contains(&signature),
        "no signature in the audit"
    );
    assert!(!audit_text.contains(&holder), "no holder key in the audit");
    assert!(
        !audit_text.contains(&fixture.workspace_hex()),
        "no workspace id in a caller-facing row"
    );

    // Nothing under the data directory holds the credential either: it exists only in the
    // response, so a copy of the disk is not a copy of the assertion.
    fn holds(dir: &Path, needle: &str) -> bool {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => return false,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if holds(&path, needle) {
                    return true;
                }
            } else if fs::read(&path)
                .map(|bytes| String::from_utf8_lossy(&bytes).contains(needle))
                .unwrap_or(false)
            {
                return true;
            }
        }
        false
    }
    let data = fixture._dir.join("data");
    assert!(!holds(&data, &signature), "the signature is not on disk");
    assert!(!holds(&data, &holder), "the holder key is not on disk");
}

#[tokio::test]
async fn a_ttl_over_the_one_hour_cap_is_refused_and_the_epoch_max_is_minted() {
    let _env = c1_assertions(true);
    let fixture = Fixture::new("c1-ttl");
    let session = fixture.authenticate().await;
    let holder = public_hex(&holder_key());
    let max = summrise_protocol::MAX_ASSERTION_TTL_MS;

    for ttl in [0, max + 1] {
        let (status, body) = mint(
            &fixture,
            &session,
            mint_request(&holder, "workspace", Some(ttl)),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "ttl {ttl}: {body}");
        assert_eq!(body["error"], json!("invalid_ttl"));
    }

    let (status, body) = mint(
        &fixture,
        &session,
        mint_request(&holder, "workspace", Some(max)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let claims = verified_assertion(&body).assertion;
    assert_eq!(
        claims.expires_at_ms - claims.issued_at_ms,
        summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS,
        "the one-hour request is clamped to the epoch credential max"
    );
}

// --------------------------------------------------------------------------------------------
// P4-4: router acceptance across two workspaces and across a revocation.
// --------------------------------------------------------------------------------------------

static ROUTER_ENV_LOCK: Mutex<()> = Mutex::new(());

/// `SUMMRISE_P4_ROUTER` is process-wide: hold the lock for the test and clear it on drop.
struct RouterFlag {
    _lock: std::sync::MutexGuard<'static, ()>,
}

impl RouterFlag {
    fn on() -> Self {
        let lock = ROUTER_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        std::env::set_var("SUMMRISE_P4_ROUTER", "1");
        Self { _lock: lock }
    }
}

impl Drop for RouterFlag {
    fn drop(&mut self) {
        // Unset is the default-on state now; clearing restores it.
        std::env::remove_var("SUMMRISE_P4_ROUTER");
    }
}

/// Register `names` on a device's channel, as a real device does.
async fn register_services(socket: &mut DeviceSocket, names: &[&str]) {
    socket
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": names } }).to_string(),
        ))
        .await
        .expect("the registration is sent");
}

/// Wait until `/fleet` serves exactly `expected` as the device's services.
async fn wait_for_services(
    fixture: &Fixture,
    session: &str,
    device_id: &str,
    expected: Option<&[&str]>,
) {
    let expected: Option<Vec<String>> =
        expected.map(|names| names.iter().map(|name| (*name).to_owned()).collect());
    for _ in 0..100 {
        let (status, fleet) = send(fixture.app(), get_bearer("/fleet", session)).await;
        assert_eq!(status, StatusCode::OK, "the fleet reads: {fleet}");
        let served: Option<Vec<String>> = fleet
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == json!(device_id)))
            .and_then(|row| {
                row.get("services").and_then(Value::as_array).map(|names| {
                    names
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
            });
        if served == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("services never became {expected:?} for {device_id}");
}

/// One aggregate `tools/call` whose `device` argument is `device`.
fn aggregate_call(token: &str, id: u64, device: &str) -> Request<Body> {
    post_json_bearer(
        "/mcp/all",
        token,
        json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": "files.read", "arguments": {"path": "routed", "device": device}}
        }),
    )
}

/// Answer the console's transaction probe, then the one forwarded `files.read`.
async fn answer_next_call(socket: &mut DeviceSocket) {
    loop {
        let frame = next_frame(socket).await;
        match frame.pointer("/mcp/params/name").and_then(Value::as_str) {
            Some("txn.begin") => {
                answer_frame(
                    socket,
                    &frame,
                    json!({"jsonrpc": "2.0", "result": {
                        "content": [{"type": "text", "text": r#"{"txn":"p4-acceptance"}"#}],
                        "isError": false,
                    }}),
                )
                .await;
            }
            Some("files.read") => {
                answer_frame(
                    socket,
                    &frame,
                    json!({"jsonrpc": "2.0", "result": {
                        "content": [{"type": "text", "text": "ok"}],
                        "isError": false,
                    }}),
                )
                .await;
                return;
            }
            _ => continue,
        }
    }
}

/// **THE SAME NAME IN TWO WORKSPACES NEVER CROSSES.** Workspace A and workspace B each hold a
/// device offering `files`; A's call reaches A's holder only, and neither A's answer nor A's
/// audit ever names B's device, B's label or B's workspace id - with A's holder online or gone.
#[tokio::test]
async fn a_foreign_workspace_name_never_appears_in_a_body_or_audit() {
    let _flag = RouterFlag::on();
    let a = Fixture::new("router-foreign-a");
    let b = Fixture::new("router-foreign-b");
    let a_server = TestServer::start(&a.console).await;
    let b_server = TestServer::start(&b.console).await;
    let (a_id, a_token) = a.register(&signing_key(DEVICE_A_KEY)).await;
    let (b_id, b_token) = b.register(&signing_key(DEVICE_B_KEY)).await;
    let mut a_socket = open_channel(&a_server, &a_id, &a_token).await;
    let mut b_socket = open_channel(&b_server, &b_id, &b_token).await;
    let a_session = a.authenticate().await;
    let b_session = b.authenticate().await;
    // The same service name is registered in both workspaces.
    register_services(&mut a_socket, &["files"]).await;
    register_services(&mut b_socket, &["files"]).await;
    wait_for_services(&a, &a_session, &a_id, Some(&["files"])).await;
    wait_for_services(&b, &b_session, &b_id, Some(&["files"])).await;
    // B's holder carries a label only B's workspace knows.
    let (status, body) = send(
        b.app(),
        post_json_bearer(
            &format!("/fleet/{b_id}/name"),
            &b_session,
            json!({ "name": "b-foreign-desk" }),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "B names its device: {body}");

    let a_hex = a.workspace_hex();
    let b_hex = b.workspace_hex();
    assert_ne!(a_hex, b_hex, "two independent workspaces");
    let token = a
        .create_aggregate_token(&a_session, std::slice::from_ref(&a_id))
        .await;

    // A resolves its own holder: the call is forwarded once.
    let http = send(a.app(), aggregate_call(&token, 1, "mcp://files"));
    let device_side = async {
        answer_next_call(&mut a_socket).await;
    };
    let ((status, body), ()) = tokio::join!(http, device_side);
    assert_eq!(status, StatusCode::OK, "{body}");
    // B's holder stays silent: the same name in the other workspace is not a candidate here.
    assert!(
        tokio::time::timeout(Duration::from_millis(250), next_frame(&mut b_socket))
            .await
            .is_err(),
        "B's holder received A's call"
    );
    let rows: Vec<Value> = audit_lines(&a)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("mcp"))
        .collect();
    assert_eq!(rows.len(), 1, "one call row at A: {rows:?}");
    assert_eq!(rows[0]["device_id"], json!(a_id));
    let everything = format!("{body} {rows:?}");
    for foreign in [b_id.as_str(), b_hex.as_str(), "b-foreign-desk"] {
        assert!(
            !everything.contains(foreign),
            "foreign {foreign} crossed into A: {everything}"
        );
    }

    // With A's holder gone, the name is unknown at A - the answer and the row still name no B fact.
    drop(a_socket);
    wait_for_services(&a, &a_session, &a_id, None).await;
    let (status, body) = send(a.app(), aggregate_call(&token, 2, "mcp://files")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let rows: Vec<Value> = audit_lines(&a)
        .await
        .into_iter()
        .filter(|row| row["kind"] == json!("denied"))
        .collect();
    assert_eq!(rows.len(), 1, "one denial row at A: {rows:?}");
    assert_eq!(rows[0]["detail"], json!("unknown_device"));
    let everything = format!("{body} {rows:?}");
    for foreign in [b_id.as_str(), b_hex.as_str(), "b-foreign-desk"] {
        assert!(
            !everything.contains(foreign),
            "foreign {foreign} crossed into A: {everything}"
        );
    }
}

/// **A STALE EPOCH KEEPS ONE ROW AND NO DEVICE CALL.** Revoking a device bumps the workspace
/// epoch; an aggregate token minted before it is refused at the door before any forward, with
/// exactly one console row - the same answer the pre-router arm gave.
#[tokio::test]
async fn a_stale_epoch_refusal_keeps_one_pass_and_one_row() {
    let _flag = RouterFlag::on();
    let fixture = Fixture::new("p4-stale-epoch");
    let (device_id, device_token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let mut socket = open_channel(&server, &device_id, &device_token).await;
    // The connect path subscribes to the journal first.
    let welcome = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("a device channel is opened")
        .expect("the socket stays open")
        .expect("a frame");
    assert!(
        format!("{welcome:?}").contains("events"),
        "the connect path subscribes first: {welcome:?}"
    );
    let session = fixture.authenticate().await;
    let aggregate = fixture
        .create_aggregate_token(&session, std::slice::from_ref(&device_id))
        .await;

    // Removing the other device is the revocation: the epoch this token was minted at is stale.
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{other_id}"), &session),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "the device is removed: {body}"
    );

    let (status, body) = send(fixture.app(), aggregate_call(&aggregate, 1, "mcp://files")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
    assert_eq!(body["error"], json!("unauthorized"));
    // A credential refusal is a denial line, not an audit line: read the door's own record.
    let (status, denials) = send(fixture.app(), get_bearer("/denials?limit=50", &session)).await;
    assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
    let stale: Vec<Value> = denials
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row["detail"] == json!("stale_epoch"))
        .collect();
    assert_eq!(
        stale.len(),
        1,
        "exactly one row for the one refusal: {stale:?}; all denials: {denials}; body: {body}"
    );
    // No device call: the credential was refused before the router or a forward. Bookkeeping
    // frames (journal events) are not calls, so drain them for the whole window.
    let call = tokio::time::timeout(Duration::from_millis(250), async {
        loop {
            let frame = next_frame(&mut socket).await;
            if frame.pointer("/mcp/method").and_then(Value::as_str) == Some("tools/call") {
                return frame;
            }
        }
    })
    .await;
    assert!(
        call.is_err(),
        "the stale refusal reached the device: {:?}",
        call.ok()
    );
}

/// G6: the migration record maps every legacy fact to its tenancy claim, and a rollback is a real
/// backout - byte-identical legacy files, no post-snapshot residue, and a re-read that invents no
/// ACL rows. The service-ACL half of the mapping is G5's shape and is not on this branch yet; the
/// token row keeps the honest legacy allow-list claim.
#[tokio::test]
async fn a_legacy_fixture_maps_every_fact_and_rolls_back_to_a_clean_legacy_load() {
    let dir = TempDir::new("g6-migration");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let operator = dir.join("operator.token");
    write_private(&operator, hex(&OPERATOR_TOKEN));
    let grant_key = dir.join("grant.key");
    write_private(&grant_key, hex(&GRANT_SEED));

    let key = signing_key(DEVICE_A_KEY);
    let device_id = public_hex(&key);
    let workspace_id = "5a".repeat(16);
    let legacy: Vec<(&str, Value)> = vec![
        (
            "workspace.json",
            json!({ "id": workspace_id, "name": "legacy" }),
        ),
        (
            "devices.json",
            json!([{
                "id": device_id,
                "public_key": device_id,
                "registered_at_ms": 1,
                "last_seen_ms": 1,
            }]),
        ),
        (
            "sessions.json",
            json!([{
                "token_hash": "11".repeat(32),
                "csrf": "22".repeat(32),
                "expires_at_ms": u64::MAX,
            }]),
        ),
        (
            "tokens.json",
            json!([{
                "id": "aa".repeat(32),
                "name": "legacy-machine",
                "device_id": device_id,
                "tools": ["files.read"],
                "allow_destructive": false,
                "created_at_ms": 1_000,
                "hash": "33".repeat(32),
            }]),
        ),
    ];
    let before: Vec<(&str, Vec<u8>)> = legacy
        .iter()
        .map(|(name, value)| {
            let bytes = serde_json::to_vec(value).expect("the fixture serializes");
            write_private(
                &data.join(name),
                String::from_utf8(bytes.clone()).expect("JSON is UTF-8"),
            );
            (*name, bytes)
        })
        .collect();

    // The migration pass records one row per legacy fact: the workspace object and its kept id
    // space, and one row for each row of the three registries. No value is copied into a row.
    let manifest = summrise_console::snapshot(&data).expect("the first migration pass snapshots");
    let rows = |source: &str| {
        manifest
            .mappings
            .iter()
            .filter(|row| row.source == source)
            .count()
    };
    assert_eq!(
        rows("workspace.json"),
        2,
        "the workspace object and its kept id space: {:?}",
        manifest.mappings
    );
    assert_eq!(rows("devices.json"), 1);
    assert_eq!(rows("sessions.json"), 1);
    assert_eq!(rows("tokens.json"), 1);
    assert_eq!(
        manifest.mappings.len(),
        5,
        "one row per legacy fact and no invented row: {:?}",
        manifest.mappings
    );
    for row in &manifest.mappings {
        assert!(
            !format!("{row:?}").contains(&workspace_id),
            "the recovery aid never carries a workspace id: {row:?}"
        );
    }

    let config = Config {
        operator_token_file: operator,
        grant_key_file: grant_key,
        subkey: None,
        data: data.clone(),
        bind: Ipv4Addr::LOCALHOST.into(),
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
    let console = Console::load(&config).expect("the legacy fixture starts the console");
    // Loading adopts the ownerless rows and rewrites those files in place; what they were is still
    // recorded, one row per fact, so the backout below is the migration a later read can trust.
    let recorded: Value = serde_json::from_slice(
        &fs::read(data.join("p3-migration.json")).expect("the manifest survives the load"),
    )
    .expect("the manifest is JSON");
    assert_eq!(
        recorded["mappings"]
            .as_array()
            .expect("the mappings are an array")
            .len(),
        5,
        "the load adds no mapping row: {recorded}"
    );
    drop(console);

    // A store created after the snapshot: a clean legacy load must not leave it behind.
    fs::write(data.join("join-codes.json"), b"[]").expect("a post-snapshot store is written");

    summrise_console::rollback(&data).expect("the rollback restores the legacy load");
    for (name, bytes) in &before {
        assert_eq!(
            &fs::read(data.join(name)).expect("the restored file is readable"),
            bytes,
            "{name} was not restored byte-identically"
        );
    }
    assert!(
        !data.join("join-codes.json").exists(),
        "a post-snapshot file is not left in the legacy load"
    );
    assert!(
        data.join("pre-p3/post-snapshot/join-codes.json").exists(),
        "it is kept as evidence, not deleted"
    );
    assert!(
        !data.join("p3-migration.json").exists(),
        "the manifest is removed only after the restore"
    );

    // Re-reading the restored files works, and the second read mints no ACL row: the token keeps
    // its legacy allow list and the workspace gains no service grant or share.
    let reread = Console::load(&config).expect("the restored legacy files load again");
    drop(reread);
    for name in [
        "workspace.json",
        "tokens.json",
        "sessions.json",
        "devices.json",
    ] {
        let text = fs::read_to_string(data.join(name)).expect("the re-read file is readable");
        assert!(
            !text.contains("service_grants") && !text.contains("\"shares\""),
            "{name} gained an ACL row on re-read: {text}"
        );
    }
    let second = summrise_console::snapshot(&data).expect("a second migration pass snapshots");
    assert_eq!(
        second.mappings.len(),
        5,
        "the re-read adds no mapping row: {:?}",
        second.mappings
    );
}

// --------------------------------------------------------------------------------------------
// C4-6 observability: the epoch and control counters are the delivery ledger's, not constants.
// --------------------------------------------------------------------------------------------

/// Send a device status advert: the host report plus the control-state capability and the epoch
/// pin this device has applied. The console reads all three from one unsolicited frame.
async fn send_status(socket: &mut DeviceSocket, epoch: u64) {
    socket
        .send(WsMessage::Text(
            json!({
                "host": { "machine": "workshop", "caps": [] },
                "features": { "control_state": 1 },
                "epoch": epoch,
            })
            .to_string(),
        ))
        .await
        .expect("the status frame is sent");
}

/// Wait until `/fleet` serves `epoch` for the device, then return its row.
async fn wait_for_device_epoch(
    fixture: &Fixture,
    session: &str,
    device_id: &str,
    epoch: u64,
) -> Value {
    for _ in 0..100 {
        let (status, fleet) = send(fixture.app(), get_bearer("/fleet", session)).await;
        assert_eq!(status, StatusCode::OK, "the fleet reads: {fleet}");
        if let Some(row) = fleet
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == json!(device_id)))
        {
            if row["epoch"] == json!(epoch) {
                return row.clone();
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the device's epoch never became {epoch}");
}

/// Wait until `/health` serves exactly these control counts.
async fn wait_for_control_counts(fixture: &Fixture, pending: u64, stuck: u64) {
    for _ in 0..200 {
        let (status, health) = send(fixture.app(), get("/health")).await;
        assert_eq!(status, StatusCode::OK, "health reads: {health}");
        if health["control_pending"] == json!(pending) && health["control_stuck"] == json!(stuck) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the control counts never became pending={pending} stuck={stuck}");
}

/// Register two devices in this workspace, open A's channel advertising control state at epoch 1,
/// then bump the workspace epoch to 2 by removing B. Returns A's socket, its id and the session.
async fn a_capable_device_behind_the_bumped_epoch(
    fixture: &Fixture,
) -> (DeviceSocket, String, String) {
    let (a_id, token) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (b_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let server = TestServer::start(&fixture.console).await;
    let session = fixture.authenticate().await;
    let mut socket = open_channel(&server, &a_id, &token).await;
    send_status(&mut socket, 1).await;
    wait_for_device_epoch(fixture, &session, &a_id, 1).await;
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{b_id}"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the bump: {body}");
    wait_for_control_counts(fixture, 1, 0).await;
    (socket, a_id, session)
}

/// C4-6: the fleet row carries the epoch the device reported applying and says whether the
/// console still owes it one - never inventing an epoch or a confirmation moment it never saw.
#[tokio::test]
async fn a_device_view_shows_the_applied_epoch_and_pending_flag() {
    let fixture = Fixture::new("fleet-epoch");
    let (mut socket, a_id, session) = a_capable_device_behind_the_bumped_epoch(&fixture).await;

    let row = wait_for_device_epoch(&fixture, &session, &a_id, 1).await;
    assert_eq!(
        row["control_pending"],
        json!(true),
        "the bump is not applied yet: {row}"
    );
    assert!(
        row.get("epoch_confirmed_at_ms").is_none(),
        "an unconfirmed epoch has no moment, and zero would be invented: {row}"
    );

    send_status(&mut socket, 2).await;
    let row = wait_for_device_epoch(&fixture, &session, &a_id, 2).await;
    assert_eq!(
        row["control_pending"],
        json!(false),
        "the ack delivered it: {row}"
    );
}

/// C4-6: the control counters are the ledger's, not constants: an owed fact counts pending, the
/// same fact counts stuck once it waits past the 60 s gate, and the device's ack clears both.
#[tokio::test]
async fn a_stuck_control_fact_is_counted_and_a_delivered_one_is_not() {
    let fixture = Fixture::new("control-counters");
    let (mut socket, _a_id, _session) = a_capable_device_behind_the_bumped_epoch(&fixture).await;

    // The gate is measured from when the fact became owed, on the console's clock.
    fixture.clock.fetch_add(61_000, Ordering::Relaxed);
    wait_for_control_counts(&fixture, 1, 1).await;

    send_status(&mut socket, 2).await;
    wait_for_control_counts(&fixture, 0, 0).await;
}

/// C4-6: a refusal row is a closed code and nothing else. The denial log sits on the operator's
/// side of the door, but an unauthenticated caller's attempt wrote it, so it may carry no device,
/// workspace, principal or epoch number - only the code the wire answer already gave.
#[tokio::test]
async fn a_refusal_audit_row_carries_the_code_and_no_id_or_epoch_number() {
    let fixture = Fixture::new("refusal-redaction");
    let (device_id, _) = fixture.register(&signing_key(DEVICE_A_KEY)).await;
    let (other_id, _) = fixture.register(&signing_key(DEVICE_B_KEY)).await;
    let session = fixture.authenticate().await;
    let aggregate = fixture
        .create_aggregate_token(&session, std::slice::from_ref(&device_id))
        .await;
    // Removing B is a revocation: the workspace epoch moves and the token minted before it is stale.
    let (status, body) = send(
        fixture.app(),
        delete_bearer(&format!("/fleet/{other_id}"), &session),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "the bump: {body}");
    let epoch = stored_workspace(&fixture)["grant_epoch"]
        .as_u64()
        .expect("the workspace carries an epoch number");
    assert!(epoch > 1, "the bump is a new epoch: {epoch}");
    let workspace = fixture.workspace_hex();

    let (status, body) = send(fixture.app(), aggregate_call(&aggregate, 1, "mcp://files")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a stale token: {body}");
    assert_eq!(
        body["error"],
        json!("unauthorized"),
        "the wire names no reason: {body}"
    );

    let (status, denials) = send(fixture.app(), get_bearer("/denials?limit=50", &session)).await;
    assert_eq!(status, StatusCode::OK, "the denial log reads: {denials}");
    let rows: Vec<Value> = denials
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row["detail"] == json!("stale_epoch"))
        .collect();
    assert_eq!(
        rows.len(),
        1,
        "exactly one row for the one refusal: {denials}"
    );
    let row = &rows[0];
    assert_eq!(row["kind"], json!("denied"), "{row}");
    assert_eq!(
        row["detail"],
        json!("stale_epoch"),
        "the code is the whole detail: {row}"
    );
    // No id: the refusal named no device, token or principal, so the row cannot either.
    for absent in [
        "device_id",
        "token_id",
        "actor",
        "caller",
        "txn",
        "trace",
        "tool",
        "machine_seq",
    ] {
        assert!(row.get(absent).is_none(), "the row carries {absent}: {row}");
    }
    // No epoch number, under any name or as any field's value.
    for (key, value) in row.as_object().expect("a JSON object") {
        assert!(
            !key.contains("epoch"),
            "the row names an epoch field {key}: {row}"
        );
        assert_ne!(
            value,
            &json!(epoch),
            "field {key} carries the epoch number: {row}"
        );
    }
    let text = row.to_string();
    for secret in [
        device_id.as_str(),
        other_id.as_str(),
        workspace.as_str(),
        session.as_str(),
    ] {
        assert!(!text.contains(secret), "the row names {secret}: {row}");
    }
}

/// G6b: G5's service ACL is on main, so a legacy token's flat tool allow-list maps to it - one
/// manifest row per tool, and only where the mapping is exact and reversible. A partial tool list
/// (the ACL would admit tools the token never allowed) and a fleet token (one ACL row names one
/// device) keep the honest legacy claim instead: the record never widens a token's reach.
#[tokio::test]
async fn a_legacy_token_tool_list_maps_to_its_service_acl_and_reverses() {
    let dir = TempDir::new("g6b-acl");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let operator = dir.join("operator.token");
    write_private(&operator, hex(&OPERATOR_TOKEN));
    let grant_key = dir.join("grant.key");
    write_private(&grant_key, hex(&GRANT_SEED));

    let files = summrise_core::registry::CAPABILITIES
        .iter()
        .find(|capability| capability.name == "files")
        .expect("the files capability is declared");
    let files_tools: Vec<&str> = files.tools.iter().map(|tool| tool.name).collect();
    assert!(
        files_tools.len() > 1,
        "the widening case needs a capability with more than one tool"
    );

    let key = signing_key(DEVICE_A_KEY);
    let device_id = public_hex(&key);
    let fleet_key = signing_key(DEVICE_B_KEY);
    let fleet_device_id = public_hex(&fleet_key);
    let workspace_id = "5a".repeat(16);

    // Three legacy tokens: one that already lists the whole `files` capability, one that lists a
    // single tool of it, and one fleet token that lists the whole capability on two machines.
    let full_token = json!({
        "id": "aa".repeat(32),
        "name": "legacy-full",
        "device_id": device_id.clone(),
        "tools": files_tools.clone(),
        "allow_destructive": false,
        "created_at_ms": 1_000,
        "hash": "33".repeat(32),
    });
    let partial_token = json!({
        "id": "bb".repeat(32),
        "name": "legacy-partial",
        "device_id": device_id.clone(),
        "tools": [files_tools[0]],
        "allow_destructive": false,
        "created_at_ms": 1_001,
        "hash": "44".repeat(32),
    });
    let fleet_token = json!({
        "id": "cc".repeat(32),
        "name": "legacy-fleet",
        "device_id": "",
        "device_ids": [device_id.clone(), fleet_device_id.clone()],
        "tools": files_tools.clone(),
        "allow_destructive": false,
        "created_at_ms": 1_002,
        "hash": "55".repeat(32),
    });
    let legacy: Vec<(&str, Value)> = vec![
        (
            "workspace.json",
            json!({ "id": workspace_id, "name": "legacy" }),
        ),
        (
            "devices.json",
            json!([
                {
                    "id": device_id,
                    "public_key": device_id,
                    "registered_at_ms": 1,
                    "last_seen_ms": 1,
                },
                {
                    "id": fleet_device_id,
                    "public_key": fleet_device_id,
                    "registered_at_ms": 2,
                    "last_seen_ms": 2,
                },
            ]),
        ),
        (
            "sessions.json",
            json!([{
                "token_hash": "11".repeat(32),
                "csrf": "22".repeat(32),
                "expires_at_ms": u64::MAX,
            }]),
        ),
        (
            "tokens.json",
            json!([full_token, partial_token, fleet_token]),
        ),
    ];
    let before: Vec<(&str, Vec<u8>)> = legacy
        .iter()
        .map(|(name, value)| {
            let bytes = serde_json::to_vec(value).expect("the fixture serializes");
            write_private(
                &data.join(name),
                String::from_utf8(bytes.clone()).expect("JSON is UTF-8"),
            );
            (*name, bytes)
        })
        .collect();

    let manifest = summrise_console::snapshot(&data).expect("the first migration pass snapshots");
    let acl_rows: Vec<_> = manifest
        .mappings
        .iter()
        .filter(|row| row.claim.starts_with("service_acl:"))
        .collect();
    assert_eq!(
        acl_rows.len(),
        files_tools.len(),
        "one ACL row per tool of the fully listed capability: {:?}",
        manifest.mappings
    );
    for (tool_index, row) in acl_rows.iter().enumerate() {
        assert_eq!(row.source, "tokens.json");
        assert_eq!(row.fact, format!("tokens.json[0].tools[{tool_index}]"));
        assert_eq!(row.claim, "service_acl:files");
    }

    // Reversible: reading the claim's facts back yields exactly the capability's tool set, so an
    // ACL row cannot be un-mapped into a broader allow-list than the token had.
    let mut reversed = std::collections::BTreeSet::new();
    for row in &acl_rows {
        let start = row
            .fact
            .find(".tools[")
            .expect("an ACL row names a tool entry")
            + ".tools[".len();
        let end = start
            + row.fact[start..]
                .find(']')
                .expect("the tool index is closed");
        let tool_index: usize = row.fact[start..end]
            .parse()
            .expect("the tool index is a number");
        reversed.insert(files_tools[tool_index]);
    }
    let whole: std::collections::BTreeSet<&str> = files_tools.iter().copied().collect();
    assert_eq!(
        reversed, whole,
        "reversing the ACL row yields exactly the token's tools, never more"
    );

    // Refused safely: no ACL row for the partial list or the fleet token, and both keep the
    // honest legacy claim rather than an invented ACL.
    for index in [1usize, 2] {
        let prefix = format!("tokens.json[{index}].tools[");
        assert!(
            !manifest
                .mappings
                .iter()
                .any(|row| row.fact.starts_with(&prefix)),
            "token {index} must not be mapped to an ACL: {:?}",
            manifest.mappings
        );
        assert!(
            manifest
                .mappings
                .iter()
                .any(|row| row.fact == format!("tokens.json[{index}]")
                    && row.claim == "legacy_tool_allow_list"),
            "token {index} keeps the legacy claim"
        );
    }
    for row in &manifest.mappings {
        assert!(
            !format!("{row:?}").contains(&workspace_id),
            "the recovery aid never carries a workspace id: {row:?}"
        );
    }

    let config = Config {
        operator_token_file: operator,
        grant_key_file: grant_key,
        subkey: None,
        data: data.clone(),
        bind: Ipv4Addr::LOCALHOST.into(),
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
    let console = Console::load(&config).expect("the legacy fixture starts the console");
    let recorded: Value = serde_json::from_slice(
        &fs::read(data.join("p3-migration.json")).expect("the manifest survives the load"),
    )
    .expect("the manifest is JSON");
    assert_eq!(
        recorded["mappings"]
            .as_array()
            .expect("the mappings are an array")
            .len(),
        manifest.mappings.len(),
        "the load adds no mapping row: {recorded}"
    );
    drop(console);

    summrise_console::rollback(&data).expect("the rollback restores the legacy load");
    for (name, bytes) in &before {
        assert_eq!(
            &fs::read(data.join(name)).expect("the restored file is readable"),
            bytes,
            "{name} was not restored byte-identically"
        );
    }
    assert!(
        !data.join("p3-migration.json").exists(),
        "the manifest is removed only after the restore"
    );
    for name in ["workspace.json", "tokens.json"] {
        let text = fs::read_to_string(data.join(name)).expect("the restored file is readable");
        assert!(
            !text.contains("service_grants") && !text.contains("\"shares\""),
            "{name} kept an ACL row after the rollback: {text}"
        );
    }

    // The restored allow-list reads back exactly as before: the mapping is a fixed point, so the
    // rollback mapping and the forward mapping agree.
    let reread = Console::load(&config).expect("the restored legacy files load again");
    drop(reread);
    let second = summrise_console::snapshot(&data).expect("a second migration pass snapshots");
    assert_eq!(
        second.mappings, manifest.mappings,
        "the re-read records the same rows: the ACL mapping is reversible"
    );
}
