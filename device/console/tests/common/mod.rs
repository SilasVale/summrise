//! Helpers shared across the console integration-test topic modules: fixtures, signing keys,
//! the in-process router and the kept-route probes.
//!
//! S5 P4 retired the device channel and its WebSocket fixture: no test in this crate opens a
//! channel any more, and the console's remaining surface is three in-process routes (`/health`,
//! `/installer`, `/installer/download`).

use axum::body::Body;
use axum::http::header;
use axum::http::Request;
use axum::http::StatusCode;
use axum::Router;
use ed25519_dalek::SigningKey;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use summrise_console::testing;
use summrise_console::Config;
use summrise_console::Console;
use tower::ServiceExt;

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

        let grant_key_file = dir.join("grant.key");
        write_key(&grant_key_file, &GRANT_SEED);

        let config = Config {
            grant_key_file,
            subkey: None,
            data,
            bind: std::net::Ipv4Addr::LOCALHOST.into(),
            port: 0,
            version: env!("CARGO_PKG_VERSION").to_owned(),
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

    /// Reload from the same files with the same injected clock: a restart must not move time.
    pub(crate) fn restart(&self) -> Console {
        let reader = self.clock.clone();
        Console::load_with_clock(&self.config, move || reader.load(Ordering::Relaxed))
            .expect("the console reloads from its own files")
    }

    /// Register a device as `POST /devices` did before C3b removed the route: the registry row
    /// (with the token hash) and the `register` audit row are seeded through the test-only
    /// `testing` seam.
    pub(crate) async fn register(&self, key: &SigningKey) -> (String, String) {
        let token = registration_token();
        let id = testing::seed_device(&self.console, &public_hex(key), None, &token, self.now_ms())
            .await
            .expect("the test device registers");
        (id, hex(&token))
    }

    /// Register a device already carrying a display name.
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

/// One `GET` with no credential: the request an anonymous caller or a browser sends.
///
/// Operator identity is not a header, cookie or bearer any more (C5c-5): a test that needs an
/// operator wraps this request with [`with_entry_principal`].
pub(crate) fn get(uri: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .expect("the request builds")
}

/// The in-process entry-principal test seam: the only operator identity the console believes.
///
/// It is the extension the entry dispatch inserts after verifying a signed assertion, not a
/// session replacement. No header, cookie or route can produce it; the console keeps no browser
/// session.
pub(crate) fn entry_principal() -> summrise_console::EntryPrincipal {
    summrise_console::testing::entry_principal(summrise_console::workspace::PrincipalId::OWNER)
}

/// Attach the entry-principal extension to a request the test builds as the entry would.
pub(crate) fn with_entry_principal(mut request: Request<Body>) -> Request<Body> {
    request.extensions_mut().insert(entry_principal());
    request
}

pub(crate) fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("the request builds")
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
pub(crate) const BODY_LIMIT: usize = 8 << 20;

/// [`send_with_headers`] for a response that is not JSON.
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

/// A response that is not JSON: an installer's exact bytes and headers.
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

/// One request built from the route matrix: no credential by default; wrap it with
/// [`with_entry_principal`] for an operator row.
pub(crate) fn matrix_request(method: &str, uri: &str, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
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

// ---- the audit and denial records --------------------------------------------------------------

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
