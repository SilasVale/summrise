//! The console workspace test support: the fixture and the device-channel harness used by the
//! tests beside the workspace routes in `src/http/workspace.rs`.
//!
//! It is a `#[cfg(test)]` module of `http`, so it takes the console's names (`Config`,
//! `Console`, ...) from its parent with `use super::*`. It began as a copy in the integration
//! test `tests/workspace.rs`; that file was drained into the unit tests cut by cut, and this
//! module is what the copies were consolidated into.

// Each including test target uses a subset of this fixture, so an item unused in one
// compilation (for example the lib test build) is not dead code.
#![allow(dead_code)]

use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tower::ServiceExt;

use super::*;

pub(crate) const OPERATOR_TOKEN: [u8; 32] = [0x31; 32];
pub(crate) const GRANT_SEED: [u8; 32] = [0x32; 32];
/// The epoch subkey the subkey fixture mints with.
pub(crate) const SUBKEY_SEED: [u8; 32] = [0x33; 32];
pub(crate) const START_MS: u64 = 1_000_000;
pub(crate) const DEVICE_A_KEY: u8 = 0xa1;
pub(crate) const DEVICE_B_KEY: u8 = 0xb2;

pub(crate) const ACCESS_AUDIENCE: &str = "test-audience-tag";
pub(crate) const ACCESS_ISSUER: &str = "https://test-team.cloudflareaccess.com";
pub(crate) const ACCESS_JWKS: &str = include_str!("../../tests/fixtures/access-test-jwks.json");
pub(crate) const ACCESS_KEY_PEM: &str = include_str!("../../tests/fixtures/access-test-key.pem");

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
            "summrise-console-ws-{}-{unique}-{label}",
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

/// One independent local workspace with its own data directory and its own persisted id.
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
        let clock = Arc::new(AtomicU64::new(START_MS));
        let console = Self::load(&config, &clock);
        Self {
            _dir: dir,
            config,
            console,
            clock,
        }
    }

    pub(crate) fn load(config: &Config, clock: &Arc<AtomicU64>) -> Console {
        let reader = clock.clone();
        Console::load_with_clock(config, move || reader.load(Ordering::Relaxed))
            .expect("the fixture console loads")
    }

    pub(crate) fn reload(&mut self) {
        self.console = Self::load(&self.config, &self.clock);
    }

    /// Give this console an epoch subkey: the root signs the certificate for the workspace
    /// epoch in force and stores it beside the subkey's private seed.
    pub(crate) fn with_subkey(&mut self) {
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
        self.config.subkey = Some(crate::SubkeyConfig {
            key_file,
            certificate_file,
            min_epoch: 0,
        });
        self.reload();
    }

    /// The hex of this console's persisted workspace id — the only identity the test needs, and
    /// the same form the registries write into their owner fields.
    pub(crate) fn workspace_hex(&self) -> String {
        let raw = fs::read_to_string(self._dir.join("data").join("workspace.json"))
            .expect("the workspace id is persisted");
        let stored: Value = serde_json::from_str(&raw).expect("valid workspace JSON");
        stored["id"].as_str().expect("a hex id").to_owned()
    }

    pub(crate) fn app(&self) -> axum::Router {
        self.console.router()
    }

    pub(crate) fn now_ms(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    pub(crate) async fn authenticate(&self) -> String {
        authenticate_on(&self.console).await
    }

    pub(crate) async fn enroll(&self, session: &str) -> String {
        let (status, body) =
            send(self.app(), post_json_bearer("/enroll", session, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "enroll: {body}");
        body["code"].as_str().expect("a code").to_owned()
    }

    /// Register a device end to end in this workspace, returning `(id, channel_token)`.
    pub(crate) async fn register(&self, key: &SigningKey) -> (String, String) {
        let session = self.authenticate().await;
        let code = self.enroll(&session).await;
        let (status, body) = self.register_with_code(key, &code, self.now_ms()).await;
        assert_eq!(status, StatusCode::OK, "register: {body}");
        (
            body["id"].as_str().expect("an id").to_owned(),
            body["token"].as_str().expect("a token").to_owned(),
        )
    }

    pub(crate) async fn register_with_code(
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

    /// A permanent token for one device, the credential an AI client presents on `/mcp/:id`.
    pub(crate) async fn create_device_token(&self, session: &str, device_id: &str) -> String {
        self.create_device_token_with_id(session, device_id).await.1
    }

    /// The same token with the record id, for a test that revokes or edits that row.
    pub(crate) async fn create_device_token_with_id(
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

    pub(crate) fn with_access(label: &str, access: bool) -> Self {
        let mut fixture = Self::new(label);
        if access {
            let jwks = fixture._dir.join("access-jwks.json");
            fs::write(&jwks, ACCESS_JWKS).expect("the pinned JWKS is written");
            fixture.config.access = Some(AccessConfig {
                jwks,
                audience: ACCESS_AUDIENCE.to_owned(),
                issuer: ACCESS_ISSUER.to_owned(),
            });
            fixture.reload();
        }
        fixture
    }

    /// Copy the issuer's pending codes into this workspace's data directory before reload, so a
    /// code minted by A is genuinely present (but foreign-owned) in B's store.
    pub(crate) fn copy_codes_from(&mut self, issuer: &Fixture) {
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
    pub(crate) fn copy_devices_from(&mut self, issuer: &Fixture) {
        let bytes = fs::read(issuer.registry_path()).expect("the issuer persisted its devices");
        write_private(
            &self.registry_path(),
            String::from_utf8(bytes).expect("device JSON"),
        );
        self.reload();
    }

    pub(crate) fn registry_path(&self) -> PathBuf {
        self._dir.join("data").join("devices.json")
    }

    /// Insert a device row with an explicit owner and reload, preserving rows already on disk. The
    /// registry adopts ownerless rows into the local workspace but honours an explicit foreign
    /// owner — that is the seam a guessed id from another workspace crosses.
    pub(crate) fn seed_device(&mut self, owner_hex: &str, key: &SigningKey, name: &str) -> String {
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

    /// Rewrite every session row's role and reload: the session token stays valid, only the
    /// authority it carries changes. It writes the same private file the console writes.
    pub(crate) fn set_session_role(&mut self, role: &str) {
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

    pub(crate) async fn create_aggregate_token(&self, session: &str, ids: &[String]) -> String {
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

    /// A permanent token for one node with an explicit tool list: the credential a node calls a
    /// peer service with. [`Self::create_device_token`] is the same record with one fixed tool.
    pub(crate) async fn create_node_token(
        &self,
        session: &str,
        device_id: &str,
        tools: &[&str],
    ) -> String {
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

pub(crate) fn write_private(path: &Path, body: String) {
    fs::write(path, body).expect("the fixture is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .expect("the fixture is private");
    }
}

pub(crate) fn signing_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

pub(crate) fn public_hex(key: &SigningKey) -> String {
    hex(key.verifying_key().as_bytes())
}

pub(crate) fn get_bearer(uri: &str, token: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("GET")
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .expect("a request")
}

pub(crate) fn post_json_bearer(uri: &str, session: &str, body: Value) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("POST")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::from(body.to_string()))
        .expect("a request")
}

pub(crate) fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("POST")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("a request")
}

/// A `DELETE` carrying the operator session, for the routes that retire a row.
pub(crate) fn delete_bearer(uri: &str, session: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("DELETE")
        .header(header::AUTHORIZATION, format!("Bearer {session}"))
        .body(Body::empty())
        .expect("a request")
}

/// The next live event whose top-level key is `name`, skipping the activity lines in between.
///
/// The live stream carries both the activity rows and the list invalidations, so a test that
/// wants the invalidation reads past the rows rather than assuming it is first.
pub(crate) fn next_named(live: &mut tokio::sync::broadcast::Receiver<Value>, name: &str) -> Value {
    loop {
        match live.try_recv() {
            Ok(value) if value.get(name).is_some() => return value,
            Ok(_) => continue,
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                panic!("no {name} event arrived")
            }
            Err(error) => panic!("the live stream ended: {error}"),
        }
    }
}

pub(crate) async fn authenticate_on(console: &Console) -> String {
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

pub(crate) async fn send(app: axum::Router, request: Request<Body>) -> (StatusCode, Value) {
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
pub(crate) async fn send_with_headers(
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

/// A real loopback listener: axum's WebSocket upgrade hands the socket to a spawned task, which a
/// tower `oneshot` cannot drive. This is the same shape the console suite uses for device channels.
pub(crate) type DeviceSocket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub(crate) struct TestServer {
    pub(crate) addr: SocketAddr,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    handle: tokio::task::JoinHandle<()>,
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
) -> DeviceSocket {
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
pub(crate) async fn try_open_channel(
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
pub(crate) fn http_refusal(error: &tokio_tungstenite::tungstenite::Error) -> (u16, String) {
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
pub(crate) async fn next_frame(socket: &mut DeviceSocket) -> Value {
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

pub(crate) async fn answer_frame(socket: &mut DeviceSocket, frame: &Value, result: Value) {
    let mut result = result;
    result["id"] = frame["id"].clone();
    socket
        .send(WsMessage::Text(result.to_string()))
        .await
        .expect("the device answers");
}

/// Read an SSE route until `until` appears: a stream never ends on its own.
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

impl Fixture {
    /// Present one node id while proving possession of a different Ed25519 key: the id *is* the
    /// public key, so this must be refused before the one-time code is touched.
    pub(crate) async fn register_with_mismatched_key(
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
}

/// B's owner hex is a fixed, well-formed id: it need not be minted by a running B console to be a
/// foreign owner in A's registry.
pub(crate) fn workspace_b_hex() -> String {
    "bb".repeat(16)
}

pub(crate) fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .method("GET")
        .body(Body::empty())
        .expect("a request")
}

/// The workspace file as it stands on disk: an admin write is only real once it is here.
pub(crate) fn stored_workspace(fixture: &Fixture) -> Value {
    let raw = fs::read_to_string(fixture._dir.join("data").join("workspace.json"))
        .expect("the workspace is persisted");
    serde_json::from_str(&raw).expect("valid workspace JSON")
}

/// The owner hex a device row carries on disk, or `None` when no row names it.
pub(crate) fn stored_owner(fixture: &Fixture, device_id: &str) -> Option<String> {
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
pub(crate) async fn audit_lines(fixture: &Fixture) -> Vec<Value> {
    let session = fixture.authenticate().await;
    let (status, body) = send(fixture.app(), get_bearer("/audit?limit=200", &session)).await;
    assert_eq!(status, StatusCode::OK, "the audit reads: {body}");
    body.as_array().cloned().unwrap_or_default()
}

/// Register `names` on a device's channel, as a real device does.
pub(crate) async fn register_services(socket: &mut DeviceSocket, names: &[&str]) {
    socket
        .send(WsMessage::Text(
            json!({ "services": { "v": 1, "names": names } }).to_string(),
        ))
        .await
        .expect("the registration is sent");
}

/// Wait until `/fleet` serves exactly `expected` as the device's services.
pub(crate) async fn wait_for_services(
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
