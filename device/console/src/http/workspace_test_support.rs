//! The console workspace test fixture, shared by the integration test in
//! `tests/workspace.rs` and the unit tests beside the workspace routes in
//! `src/http/workspace.rs`.
//!
//! Both parents include this file as `mod support;` and `use support::*;`, so the fixture is
//! written once instead of copied per test file. It is compiled inside whichever crate includes
//! it, so it takes the console's names (`Config`, `Console`, ...) from its parent with
//! `use super::*`: the unit tests import them through `crate::`, the integration test through
//! `summrise_console::`.

use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use tower::ServiceExt;

use super::*;

pub(crate) const OPERATOR_TOKEN: [u8; 32] = [0x31; 32];
pub(crate) const GRANT_SEED: [u8; 32] = [0x32; 32];
pub(crate) const START_MS: u64 = 1_000_000;
pub(crate) const DEVICE_A_KEY: u8 = 0xa1;
pub(crate) const DEVICE_B_KEY: u8 = 0xb2;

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
