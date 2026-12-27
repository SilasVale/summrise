#![cfg(unix)]
//! The local entry's closed scope, proven on a real plain-device process.
//!
//! One `summrise-device` boot with a fresh `--install`/`--data`/`--port`, no role file, no hub,
//! no mesh broker and no console link. The loopback local entry is the whole surface: the same
//! embedded page in `scope: "local"`, self-only reads, and a closed route table that answers the
//! retired hub/fleet/control/forward rows with the **one byte-identical 404 `not_found`**. The
//! local `/mcp/all` group fleet gateway is the one live fleet-shaped door on this listener: it is
//! POST-only and, on an unjoined device, refuses with `503 not_joined` before any token read or
//! dial (asserted once in [`assert_local_mcp_all_gateway`]).
//!
//! Four real-boot tests:
//! 1. `the_local_entry_serves_the_embedded_page_in_local_scope_and_hides_the_hub_surfaces` —
//!    `/`, `/app` and the embedded static assets served without a login or cookie, `/session`
//!    local with this machine's `name` and the process's `version`, `/health` local/0 devices,
//!    `/entry/identity` 404; `/mcp/all` is the local group gateway, not a hub page surface:
//!    GET is 405 and an unjoined POST is the closed 503 `not_joined`;
//! 2. `the_local_entry_refuses_every_hub_control_fleet_and_forward_route` — table-driven 404s
//!    across the closed table, with no state change and no audit row; the local `/mcp/all`
//!    gateway is POST-only and refuses an unjoined device before a token read or dial;
//! 3. `the_local_entry_keeps_no_control_or_token_store_and_never_mints_an_assertion` — after
//!    all probes (including one real local `/mcp` `state.get`), the data directory matches the
//!    allowlist and carries no control/token/session/audit store, and no assertion is minted;
//! 4. `the_local_entry_cannot_reach_another_device` — local `/mcp` runs only own-device tools,
//!    `/mcp/<other>` is 404, `/mcp/all` is the unjoined `not_joined` refusal even when the call
//!    names another device, `/journal/read` returns this device's rows and ignores a `device=`
//!    selector, `/events` is mounted self-scope (the row scoping is pinned by the existing
//!    `http::tests::local_events_streams_the_devices_own_journal_without_a_sign_in` route test),
//!    and no `entry_route` row exists.
//!
//! The embedded local page's own panel bootstrap (`/api/panel/bootstrap`) is 404 (F2). These
//! tests pin the scope signal from `/session` + the closed table; they do **not** claim panel-token
//! controls or a local browser pty (local pty is covered by `mcp_client.rs` and the unix smoke).
//! The page's tokenless raw JSON-RPC door (`/api/local/mcp`) has its own real-boot suite in
//! `tests/local_mcp.rs`; this file pins the local scope signal, the directly served page and the
//! closed hub surface.

use std::collections::HashMap;
use std::fs::{self, File};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{json, Value};

/// How long the plain device may take to answer `/health` after it is spawned.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// The release version this local boot claims; the served page's meta must match it.
const RELEASE_VERSION: &str = "2.1.0-gate";
/// The install token the fixture mints (32 bytes as 64 hex, the shape the installer writes).
const TOKEN: [u8; 32] = [0x5a; 32];

static NEXT: AtomicU32 = AtomicU32::new(0);

fn token_hex() -> String {
    TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A uniquely named directory under the system temp directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-local-entry-{}-{nanos}-{}-{label}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the fixture directory is creatable");
        TempDir(path)
    }

    fn join(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The real plain `summrise-device` process the local-scope tests drive.
struct LocalDevice {
    dir: TempDir,
    child: Child,
    port: u16,
}

impl LocalDevice {
    fn start(label: &str) -> LocalDevice {
        LocalDevice::start_with(label, |_| {})
    }

    /// [`LocalDevice::start`] with the data directory seeded before spawn, so a test can boot
    /// from legacy data a 2.0.50/2.1.0 machine would carry.
    fn start_with(label: &str, seed: impl FnOnce(&Path)) -> LocalDevice {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        for path in [&install, &data] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        seed(&data);
        let token_path = data.join("token");
        fs::write(&token_path, format!("{}\n", token_hex())).expect("the install token is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600))
                .expect("chmod 0600 the install token");
        }
        let logs = dir.join("logs");
        fs::create_dir_all(&logs).expect("the log directory is creatable");
        let stdout = File::create(logs.join("device.out")).expect("the stdout log is created");
        let stderr = File::create(logs.join("device.err")).expect("the stderr log is created");

        let port = free_port();
        let mut command = Command::new(env!("CARGO_BIN_EXE_summrise-device"));
        // A stray SUMMRISE_* variable in the test runner's environment must not steer the local
        // boot (the same hygiene `tests/common/mod.rs` applies to its two processes).
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("SUMMRISE_") {
                command.env_remove(key);
            }
        }
        command
            .arg("--install")
            .arg(&install)
            .arg("--data")
            .arg(&data)
            .arg("--port")
            .arg(port.to_string())
            .arg("--release-version")
            .arg(RELEASE_VERSION)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr));
        let child = command
            .spawn()
            .unwrap_or_else(|error| panic!("cannot start the device binary: {error}"));
        LocalDevice { dir, child, port }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn stderr_text(&self) -> String {
        fs::read_to_string(self.dir.join("logs").join("device.err")).unwrap_or_default()
    }

    /// Poll `/health` until the plain device serves; fail with its stderr on timeout.
    async fn wait_healthy(&self, http: &reqwest::Client) {
        let deadline = Instant::now() + START_TIMEOUT;
        let mut last = String::new();
        while Instant::now() < deadline {
            match http.get(self.url("/health")).send().await {
                Ok(response) if response.status().is_success() => match response.text().await {
                    Ok(body) => match serde_json::from_str::<Value>(&body) {
                        Ok(health) if health["status"] == "ok" => return,
                        Ok(_) => last = format!("health is not ok yet: {body}"),
                        Err(error) => last = format!("health is not JSON ({error}): {body}"),
                    },
                    Err(error) => last = format!("the health body is unreadable: {error}"),
                },
                Ok(response) => last = format!("/health answered {}", response.status()),
                Err(error) => last = format!("/health is not up yet: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
        panic!(
            "the plain device did not answer /health within {}s ({last})\n--- device stderr ---\n{}",
            START_TIMEOUT.as_secs(),
            self.stderr_text()
        );
    }

    /// Connect rmcp's streamable-HTTP client with the install token as its bearer (the local
    /// owner door's own credential; no assertion or browser cookie exists locally) and the
    /// v2.2.16 AI hard-contract identity headers every `/mcp` tools/call must carry.
    async fn connect(&self) -> RunningService<RoleClient, ()> {
        let mut custom_headers = HashMap::new();
        for (name, value) in [
            ("x-summrise-client-id", "local-entry-scope"),
            ("x-summrise-client-name", "Local entry scope"),
            ("x-summrise-client-version", "0.1.0"),
        ] {
            custom_headers.insert(
                reqwest::header::HeaderName::from_static(name),
                reqwest::header::HeaderValue::from_static(value),
            );
        }
        let mut config = StreamableHttpClientTransportConfig::with_uri(self.url("/mcp"))
            .auth_header(token_hex());
        config.custom_headers = custom_headers;
        ().serve(StreamableHttpClientTransport::from_config(config))
            .await
            .unwrap_or_else(|error| {
                panic!("rmcp's client cannot complete the local MCP handshake: {error}")
            })
    }
}

impl Drop for LocalDevice {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
    listener.local_addr().expect("the port is known").port()
}

// ---------------------------------------------------------------------------------------------
// HTTP / file / process-observation helpers
// ---------------------------------------------------------------------------------------------

/// `GET url`, returning the status, headers and raw body.
async fn get_raw(http: &reqwest::Client, url: &str) -> (u16, reqwest::header::HeaderMap, Vec<u8>) {
    let response = http
        .get(url)
        .send()
        .await
        .unwrap_or_else(|error| panic!("GET {url} failed: {error}"));
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response
        .bytes()
        .await
        .unwrap_or_else(|error| panic!("reading the GET {url} body failed: {error}"))
        .to_vec();
    (status, headers, body)
}

/// Parse a body as JSON, or `Null` when it is not JSON.
fn json_of(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

/// The `identity.key` seed's Ed25519 public hex (the device id `/session` reports).
fn local_device_id(data: &Path) -> String {
    let text = fs::read_to_string(data.join("identity.key")).expect("identity.key exists");
    let text = text.trim();
    assert_eq!(text.len(), 64, "identity.key is one 32-byte seed in hex");
    let mut seed = [0u8; 32];
    for (index, chunk) in text.as_bytes().chunks(2).enumerate() {
        let pair = std::str::from_utf8(chunk).expect("hex is ASCII");
        seed[index] = u8::from_str_radix(pair, 16).expect("identity.key is hex");
    }
    SigningKey::from_bytes(&seed)
        .verifying_key()
        .to_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Write a fixture file private to its owner, the mode the device requires for deployment facts
/// and the identity on Unix.
fn write_owner_only(path: &Path, text: &str) {
    fs::write(path, text).unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .unwrap_or_else(|error| panic!("chmod 0600 {}: {error}", path.display()));
    }
}

/// This machine's hostname as the local `/session` reports it: `/etc/hostname` first, then
/// `gethostname(2)`, the same best-effort source the runtime reads. `None` when the test host
/// cannot report one, so a host where the session omits `name` fails the assertion explicitly.
fn expected_machine_name() -> Option<String> {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| {
            nix::unistd::gethostname()
                .ok()
                .and_then(|name| name.into_string().ok())
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
        })
}

/// Every closed local 404 candidate: hub/fleet/control/forward rows, the entry sign-in and
/// identity rows, the J rows the local entry does not mount, and the panel bootstrap (F2).
///
/// `/mcp/all` is deliberately not in this table: it is the local group fleet gateway (POST-only;
/// unjoined it answers the closed 503 `not_joined`) and each test asserts that living door on
/// its own.
fn closed_routes(other: &str) -> Vec<(&'static str, String)> {
    vec![
        ("GET", "/fleet".to_owned()),
        ("GET", format!("/fleet/{other}")),
        ("GET", format!("/fleet/{other}/mesh")),
        ("GET", "/tokens".to_owned()),
        ("POST", "/tokens".to_owned()),
        ("GET", "/grants".to_owned()),
        ("POST", "/grants".to_owned()),
        ("GET", "/members".to_owned()),
        ("GET", "/workspace".to_owned()),
        ("GET", "/workspace/policy".to_owned()),
        ("POST", "/workspace/policy".to_owned()),
        ("GET", "/enroll".to_owned()),
        ("GET", "/enroll/status".to_owned()),
        ("POST", "/enroll".to_owned()),
        ("GET", "/devices".to_owned()),
        ("POST", "/devices".to_owned()),
        ("GET", "/principal/assertion".to_owned()),
        ("POST", "/principal/assertion".to_owned()),
        ("GET", "/auth".to_owned()),
        ("POST", "/auth".to_owned()),
        ("GET", "/next".to_owned()),
        ("POST", "/next".to_owned()),
        ("GET", "/next?code=deadbeef".to_owned()),
        ("GET", "/audit".to_owned()),
        ("GET", "/audit/export".to_owned()),
        ("GET", "/audit/source".to_owned()),
        ("GET", "/audit/day".to_owned()),
        ("GET", format!("/audit/join?device={other}&traces=a")),
        ("GET", "/audit/join".to_owned()),
        ("GET", format!("/journal/day?device={other}&from=0&to=1")),
        ("GET", "/journal/day".to_owned()),
        ("POST", "/journal/day".to_owned()),
        ("GET", format!("/mcp/{other}")),
        ("POST", format!("/mcp/{other}")),
        ("GET", "/installer".to_owned()),
        ("GET", "/installer/download".to_owned()),
        ("GET", format!("/terminal/{other}/sess-1/stream")),
        ("GET", "/mesh".to_owned()),
        ("GET", "/tools".to_owned()),
        (
            "GET",
            "/entry/identity?nonce=0123456789abcdef0123456789abcdef".to_owned(),
        ),
        ("GET", "/api/panel/bootstrap".to_owned()),
        ("POST", "/api/panel/bootstrap/redeem".to_owned()),
    ]
}

/// Probe every closed route, asserting 404 with the one `not_found` body, byte-identical across
/// the whole table. Returns the first body for further identity checks.
async fn assert_closed_routes(http: &reqwest::Client, base: &str, other: &str) -> Vec<u8> {
    let mut first: Option<Vec<u8>> = None;
    let mut checked = 0usize;
    for (method, path) in closed_routes(other) {
        let url = format!("{base}{path}");
        let response = if method == "GET" {
            http.get(&url).send().await
        } else {
            http.post(&url)
                .header("content-type", "application/json")
                .body("{}")
                .send()
                .await
        }
        .unwrap_or_else(|error| panic!("{method} {path}: {error}"));
        let status = response.status().as_u16();
        let body = response
            .bytes()
            .await
            .unwrap_or_else(|error| panic!("reading {method} {path}: {error}"))
            .to_vec();
        assert_eq!(
            status,
            404,
            "{method} {path} must be the closed local 404, body: {}",
            String::from_utf8_lossy(&body)
        );
        let parsed = json_of(&body);
        assert_eq!(
            parsed["error"], "not_found",
            "{method} {path} must answer the one local not_found body: {parsed}"
        );
        match &first {
            None => first = Some(body),
            Some(first_body) => assert_eq!(
                &body, first_body,
                "{method} {path} must answer the same closed-404 bytes as the rest of the table"
            ),
        }
        checked += 1;
    }
    assert!(
        checked >= 40,
        "the closed-route table covered the hub/fleet/control/forward families: {checked}"
    );
    first.expect("the table is non-empty")
}

/// The local listener's `/mcp/all` is the live programmatic group gateway (slice-2), not a
/// retired hub-entry route: POST-only, and on an unjoined/local-only device every call is the
/// closed `503 not_joined` before token validation or a dial. The door sits outside the browser
/// same-origin gate, so a foreign `Origin` still reaches that same closed answer; the outer
/// loopback/Host gate still refuses a foreign `Host` with `421 host_not_allowed`.
async fn assert_local_mcp_all_gateway(http: &reqwest::Client, base: &str, other: &str) {
    let fleet_bearer = format!("Bearer srm_{}", "ab".repeat(32));
    let call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "state.get", "arguments": {"device": other}}
    })
    .to_string();

    // GET is method-not-allowed with `allow: POST`, never the closed 404 `not_found`.
    let (status, headers, body) = get_raw(http, &format!("{base}/mcp/all")).await;
    assert_eq!(status, 405, "GET /mcp/all on the local gateway");
    assert!(
        headers
            .get("allow")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("POST")),
        "GET /mcp/all names POST in Allow: {headers:?}"
    );
    assert_ne!(
        json_of(&body)["error"],
        "not_found",
        "GET /mcp/all is a live door, not the closed local 404"
    );

    // No bearer, a well-formed fleet-shaped bearer, and a foreign Origin all reach the gateway
    // handler: unjoined, it answers the closed 503 `not_joined` before reading a token or dialing
    // (no token oracle, no fleet data). The programmatic door does not consult Origin.
    let cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        ("no bearer", Vec::new()),
        (
            "fleet-shaped bearer",
            vec![("authorization", fleet_bearer.as_str())],
        ),
        (
            "foreign Origin",
            vec![
                ("origin", "https://evil.example"),
                ("sec-fetch-site", "cross-site"),
            ],
        ),
    ];
    for (label, extra) in &cases {
        let mut request = http
            .post(format!("{base}/mcp/all"))
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .body(call.clone());
        for (name, value) in extra {
            request = request.header(*name, *value);
        }
        let response = request
            .send()
            .await
            .unwrap_or_else(|error| panic!("POST /mcp/all ({label}) failed: {error}"));
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let body = response
            .bytes()
            .await
            .unwrap_or_else(|error| panic!("reading POST /mcp/all ({label}) body: {error}"));
        assert_eq!(
            status,
            503,
            "POST /mcp/all ({label}): {}",
            String::from_utf8_lossy(&body)
        );
        let refusal = json_of(&body);
        assert_eq!(
            refusal["error"], "not_joined",
            "POST /mcp/all ({label}): {refusal}"
        );
        assert!(
            refusal["message"]
                .as_str()
                .is_some_and(|message| message.contains("not in a group")),
            "the closed refusal names the missing group: {refusal}"
        );
        assert!(
            !refusal.to_string().contains(other),
            "the refusal never echoes the requested device: {refusal}"
        );
        assert!(
            headers.get("www-authenticate").is_none(),
            "an unjoined refusal is not a bearer challenge: {headers:?}"
        );
    }

    // The outer loopback/Host gate still refuses a public Host on the same programmatic door.
    let response = http
        .post(format!("{base}/mcp/all"))
        .header("content-type", "application/json")
        .header("host", "console.example")
        .body(call)
        .send()
        .await
        .expect("POST /mcp/all with a foreign Host answers");
    let status = response.status().as_u16();
    let body = response.bytes().await.expect("the foreign-Host body");
    assert_eq!(status, 421, "POST /mcp/all with a foreign Host");
    assert_eq!(json_of(&body), json!({"error": "host_not_allowed"}));
}

/// The local data directory's files, relative to it and sorted.
fn relative_files(root: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let entries = fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()));
        for entry in entries {
            let entry = entry.expect("a directory entry");
            let path = entry.path();
            if entry.metadata().expect("entry metadata").is_dir() {
                walk(root, &path, out);
            } else {
                out.push(
                    path.strip_prefix(root)
                        .expect("a path under the data dir")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    files
}

/// The file allowlist one plain local boot may have in `<data>` after these probes.
const ALLOWED_LOCAL_FILES: &[&str] = &[
    "device.lock",
    "device.pid",
    "device.port",
    "events.jsonl",
    "identity.key",
    "record.db",
    "record.db-shm",
    "record.db-wal",
    "restarts.jsonl",
    "state.json",
    "token",
];

/// Assert every file under `<data>` is expected and no control/token/session/audit store exists.
fn assert_local_data_is_closed(data: &Path, events_expected: bool) {
    let files = relative_files(data);
    assert!(
        !files.is_empty(),
        "the plain boot wrote its own state files: {files:?}"
    );
    for file in &files {
        assert!(
            ALLOWED_LOCAL_FILES.contains(&file.as_str()),
            "unexpected file under the local data dir: {file} (all: {files:?})"
        );
    }
    // Every boot writes one `browser_pack.delivery` row (the managed pack is verified at start),
    // so events.jsonl exists either way; the audit rows distinguish a call from a plain boot.
    if events_expected {
        assert!(
            event_rows(data)
                .iter()
                .any(|row| row["event"] == "begin" || row["event"] == "end"),
            "the local MCP call wrote its own target audit to events.jsonl: {files:?}"
        );
    } else {
        assert!(
            audit_rows(data).is_empty(),
            "a plain local boot with no MCP call writes no audit row: {:?}",
            event_rows(data)
        );
    }
    for required in [
        "identity.key",
        "record.db",
        "restarts.jsonl",
        "state.json",
        "token",
    ] {
        assert!(
            files.iter().any(|file| file == required),
            "the plain boot's own file {required} exists: {files:?}"
        );
    }
    for forbidden in [
        "control",
        "tokens.json",
        "codes.json",
        "devices.json",
        "refresh.json",
        "operator.token",
        "entry-sessions.json",
        "sessions.json",
        "audit.db",
        "console.json",
        "console-token.json",
        "workspace-pin.json",
        "secrets",
    ] {
        assert!(
            !data.join(forbidden).exists(),
            "the local data dir carries no {forbidden}"
        );
    }
}

/// Read `<data>/events.jsonl` (missing file reads as no rows).
fn event_rows(data: &Path) -> Vec<Value> {
    let path = data.join("events.jsonl");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!("cannot read {}: {error}", path.display()),
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).expect("an events.jsonl line is JSON"))
        .collect()
}

/// The rows other than the boot's managed-browser-pack verification event.
///
/// Every service start records one `browser_pack.delivery` row (`serve/startup.rs`), so a plain
/// boot writes `events.jsonl` even before any MCP call. The audit assertions below count only the
/// call rows; closed routes and refusals must still write no `begin`/`end` or ingress row.
fn audit_rows(data: &Path) -> Vec<Value> {
    event_rows(data)
        .into_iter()
        .filter(|row| row["event"] != "browser_pack.delivery")
        .collect()
}

/// Assert the local entry wrote no `entry_route` ingress row at all.
fn assert_no_entry_route_rows(data: &Path, label: &str) {
    let rows = event_rows(data);
    assert!(
        rows.iter().all(|row| row["kind"] != "entry_route"),
        "{label}: a local entry writes no entry_route row: {rows:?}"
    );
}

/// One local `state.get` through the install-token MCP door; returns the parsed result document.
async fn local_state_get(device: &LocalDevice) -> Value {
    let client = device.connect().await;
    let result = client
        .call_tool(CallToolRequestParams::new("state.get").with_arguments(serde_json::Map::new()))
        .await
        .unwrap_or_else(|error| panic!("local tools/call state.get failed: {error}"));
    assert_eq!(result.is_error, Some(false), "{result:?}");
    let text = result
        .content
        .iter()
        .find_map(|block| block.as_text())
        .map(|text| text.text.clone())
        .expect("state.get carries a text result");
    client
        .cancel()
        .await
        .expect("the local MCP client closes cleanly");
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("state.get text is JSON ({error}): {text}"))
}

/// Assert the local `/` and `/app` pages are the embedded page, stamped with the release version,
/// and that the page and its embedded static assets are served directly without a login, cookie
/// or redirect.
async fn assert_embedded_page(http: &reqwest::Client, base: &str, version: &str) {
    let (status, headers, root_body) = get_raw(http, &format!("{base}/")).await;
    assert_eq!(status, 200, "GET / on the local entry");
    assert_page_policy(&headers, "GET /");
    assert!(
        headers.get("set-cookie").is_none(),
        "the local page sets no cookie: {headers:?}"
    );
    assert!(
        headers.get("www-authenticate").is_none(),
        "the local page asks for no login: {headers:?}"
    );
    assert!(
        headers.get("location").is_none(),
        "the local page answers directly, not with a sign-in redirect: {headers:?}"
    );
    let content_type = headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(
        content_type.starts_with("text/html"),
        "GET / serves the embedded page HTML: {content_type}"
    );
    let (app_status, app_headers, app_body) = get_raw(http, &format!("{base}/app")).await;
    assert_eq!(app_status, 200, "GET /app on the local entry");
    assert_page_policy(&app_headers, "GET /app");
    assert!(
        app_headers.get("set-cookie").is_none(),
        "GET /app sets no cookie: {app_headers:?}"
    );
    assert_eq!(
        root_body, app_body,
        "/ and /app serve the same embedded page bytes"
    );
    let html = String::from_utf8(root_body).expect("the embedded page is UTF-8");
    assert!(html.contains(r#"id="root""#), "the page has the root mount");
    let stamped = format!(r#"<meta name="console-version" content="{version}""#);
    assert!(
        html.contains(&stamped),
        "the served page carries the stamped version meta {stamped}"
    );

    // The embedded bundle's brand assets come from the same origin, unauthenticated: the page's
    // static role is served beside the page with no login gate in front of either.
    for asset in [
        "/favicon.ico",
        "/assets/icon.png",
        "/assets/icon-16.png",
        "/assets/icon-32.png",
    ] {
        let (status, headers, body) = get_raw(http, &format!("{base}{asset}")).await;
        assert_eq!(status, 200, "GET {asset} on the local entry");
        assert!(
            headers.get("set-cookie").is_none(),
            "GET {asset} sets no cookie: {headers:?}"
        );
        let content_type = headers
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        assert!(
            content_type.starts_with("image/png"),
            "GET {asset} serves the embedded PNG: {content_type}"
        );
        assert!(
            body.starts_with(b"\x89PNG\r\n\x1a\n"),
            "GET {asset} is the embedded PNG bytes ({} bytes)",
            body.len()
        );
    }

    // The page's JSON probes are not the HTML page: they do not gain its anti-framing policy.
    for path in ["/health", "/api/status"] {
        let (status, headers, _body) = get_raw(http, &format!("{base}{path}")).await;
        assert_eq!(status, 200, "GET {path} on the local entry");
        assert!(
            headers.get("x-frame-options").is_none(),
            "GET {path} does not gain the HTML page's X-Frame-Options: {headers:?}"
        );
        assert!(
            headers.get("content-security-policy").is_none(),
            "GET {path} does not gain the HTML page's CSP: {headers:?}"
        );
    }
}

/// O8: the local page HTML refuses framing and is never stored.
///
/// The local entry mounts no `entry::door` header layer, so these headers must come from the page
/// response itself; the CSP is `frame-ancestors 'none'` only (the embedded inline page, wasm and
/// EventSource have no script policy to satisfy).
fn assert_page_policy(headers: &reqwest::header::HeaderMap, label: &str) {
    assert_eq!(
        headers
            .get("x-frame-options")
            .and_then(|value| value.to_str().ok()),
        Some("DENY"),
        "{label}: the local page refuses framing: {headers:?}"
    );
    assert_eq!(
        headers
            .get("content-security-policy")
            .and_then(|value| value.to_str().ok()),
        Some("frame-ancestors 'none'"),
        "{label}: the local page's CSP is frame-ancestors only: {headers:?}"
    );
    assert_eq!(
        headers
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "{label}: the local page is never stored: {headers:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// 1. Embedded page + local scope probes
// ---------------------------------------------------------------------------------------------

/// A 2.2.0 node boots healthy from the legacy data a 2.0.50/2.1.0 machine carries (a deployment
/// link naming the retired public console plus an unreachable mesh, and a legacy `{id, token}`
/// credential), and the retired origin never reaches the local page's session or panel reads.
#[tokio::test]
async fn legacy_console_data_boots_healthy_without_the_retired_origin() {
    let device = LocalDevice::start_with("legacy-data", |data| {
        write_owner_only(&data.join("identity.key"), &"33".repeat(32));
        let device_id = local_device_id(data);
        write_owner_only(
            &data.join("console.json"),
            &json!({
                "url": "https://console.saisi.online",
                "allow_plaintext": true,
                "token_file": "console-token.json",
                "mesh_broker": "http://127.0.0.1:1",
                "mesh_relay": "127.0.0.1:1",
            })
            .to_string(),
        );
        write_owner_only(
            &data.join("console-token.json"),
            &json!({"id": device_id, "token": "11".repeat(32)}).to_string(),
        );
    });
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(0)
        .build()
        .expect("the HTTP client builds");
    device.wait_healthy(&http).await;
    let base = device.url("");

    let (status, _headers, body) = get_raw(&http, &format!("{base}/session")).await;
    assert_eq!(status, 200, "/session on legacy data");
    let session = json_of(&body);
    assert_eq!(session["scope"], "local", "{session}");
    assert_eq!(
        session["device_id"],
        local_device_id(&device.data()),
        "{session}"
    );
    assert!(
        session.get("hub_origin").is_none(),
        "the retired hub origin must not reach the local session: {session}"
    );
    assert!(
        !String::from_utf8_lossy(&body).contains("console.saisi.online"),
        "the retired console origin must not appear in /session"
    );

    // The local page's snapshot and the embedded page carry no console origin either.
    for path in ["/api/panel", "/"] {
        let (status, _headers, body) = get_raw(&http, &format!("{base}{path}")).await;
        assert_eq!(status, 200, "{path} on legacy data");
        assert!(
            !String::from_utf8_lossy(&body).contains("console.saisi.online"),
            "the retired console origin must not appear in {path}"
        );
    }
}

#[tokio::test]
async fn the_local_entry_serves_the_embedded_page_in_local_scope_and_hides_the_hub_surfaces() {
    let device = LocalDevice::start("page-scope");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        // The local entry may close an idle keep-alive socket; a pool of zero makes every probe a
        // fresh connection, so a reused dead socket cannot turn a passing route into a CI flake.
        .pool_max_idle_per_host(0)
        .build()
        .expect("the HTTP client builds");
    device.wait_healthy(&http).await;
    let data = device.data();
    let base = device.url("");

    // The same embedded page at / and /app, stamped with the release version.
    assert_embedded_page(&http, &base, RELEASE_VERSION).await;

    // /health: local scope, the plain node role, zero devices, the release version.
    let (status, _headers, body) = get_raw(&http, &format!("{base}/health")).await;
    assert_eq!(status, 200, "/health on the local entry");
    let health = json_of(&body);
    assert_eq!(health["status"], "ok", "{health}");
    assert_eq!(health["version"], RELEASE_VERSION, "{health}");
    assert_eq!(
        health["role"], "node",
        "a plain boot is the node role: {health}"
    );
    assert_eq!(health["scope"], "local", "{health}");
    assert_eq!(
        health["devices"], 0,
        "the local entry serves no fleet: {health}"
    );
    assert!(health["uptime_s"].as_u64().is_some(), "{health}");

    // /session: the page's local scope signal — no cookie, no sign-in, own device identity.
    let (status, headers, body) = get_raw(&http, &format!("{base}/session")).await;
    assert_eq!(status, 200, "/session on the local entry");
    assert!(
        headers.get("set-cookie").is_none(),
        "the local /session sets no cookie: {headers:?}"
    );
    let session = json_of(&body);
    assert_eq!(session["authenticated"], true, "{session}");
    assert_eq!(session["via"], "local", "{session}");
    assert_eq!(session["scope"], "local", "{session}");
    assert_eq!(session["email"], Value::Null, "{session}");
    let device_id = local_device_id(&data);
    assert_eq!(
        session["device_id"], device_id,
        "the local session names this device's own identity: {session}"
    );
    assert_eq!(
        headers
            .get("cache-control")
            .and_then(|value| value.to_str().ok()),
        Some("no-store"),
        "the local /session is never cacheable: {headers:?}"
    );
    let expected_name =
        expected_machine_name().expect("the test host reports a machine name for /session");
    assert!(
        !expected_name.trim().is_empty(),
        "the machine name is not blank: {expected_name:?}"
    );
    assert_eq!(
        session["name"].as_str(),
        Some(expected_name.as_str()),
        "the local session names this machine: {session}"
    );
    assert_eq!(
        session["version"], RELEASE_VERSION,
        "the local session carries the release version the process was started with: {session}"
    );
    assert!(
        session.get("hub_origin").is_none(),
        "a plain boot records no hub origin: {session}"
    );

    // /entry/identity is not a local route: the page gets the closed 404 and mounts locally.
    let (status, _headers, body) = get_raw(
        &http,
        &format!("{base}/entry/identity?nonce=0123456789abcdef0123456789abcdef"),
    )
    .await;
    assert_eq!(status, 404, "the local entry never attests a hub identity");
    assert_eq!(
        json_of(&body)["error"],
        "not_found",
        "{}",
        String::from_utf8_lossy(&body)
    );

    // The hub's fleet and control surfaces are not mounted: spot-check the page's own calls.
    for path in [
        "/fleet",
        "/tokens",
        "/audit",
        "/workspace",
        "/principal/assertion",
    ] {
        let (status, _headers, body) = get_raw(&http, &format!("{base}{path}")).await;
        assert_eq!(status, 404, "GET {path} on the local entry");
        assert_eq!(json_of(&body)["error"], "not_found", "GET {path}");
    }

    // `/mcp/all` is not a hub page surface but the local group gateway: POST-only and unjoined
    // it is the closed `503 not_joined` (never a fleet read or a sign-in shape).
    assert_local_mcp_all_gateway(&http, &base, &"ab".repeat(32)).await;

    // No console session store, no hub session store, no control directory exists locally.
    assert!(!data.join("entry-sessions.json").exists());
    assert!(!data.join("sessions.json").exists());
    assert!(!data.join("control").exists());
    assert!(!data.join("console.json").exists());
    assert!(!data.join("console-token.json").exists());
}

// ---------------------------------------------------------------------------------------------
// 2. Closed hub/fleet/control/forward route table
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_local_entry_refuses_every_hub_control_fleet_and_forward_route() {
    let device = LocalDevice::start("closed-table");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(0)
        .build()
        .expect("the HTTP client builds");
    device.wait_healthy(&http).await;
    let data = device.data();
    let base = device.url("");
    let other = "ab".repeat(32);

    // Every hub/fleet/control/forward route answers the one byte-identical 404 `not_found`.
    let first = assert_closed_routes(&http, &base, &other).await;
    assert_eq!(
        String::from_utf8_lossy(&first),
        "{\"error\":\"not_found\"}",
        "the local 404 is the closed not_found body"
    );

    // `/mcp/all` is the local group fleet gateway, not a hub entry row: POST-only (GET 405) and
    // unjoined its closed answer is 503 `not_joined` — no token validation, no dial, no fleet.
    assert_local_mcp_all_gateway(&http, &base, &other).await;

    // The closed table and gateway probes changed nothing: no events/audit row (events.jsonl holds
    // only the boot's browser-pack verification row), no control/token/session store.
    assert!(
        audit_rows(&data).is_empty(),
        "the closed-route probes write no audit row: {:?}",
        event_rows(&data)
    );
    assert_no_entry_route_rows(&data, "closed table");
    assert_local_data_is_closed(&data, false);

    // POST /mcp without the install token is the local door's 401, not a forwarder.
    let response = http
        .post(format!("{base}/mcp"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(json!({"jsonrpc":"2.0","id":1,"method":"initialize"}).to_string())
        .send()
        .await
        .expect("the local /mcp answers");
    let status = response.status().as_u16();
    let body = response.bytes().await.expect("the 401 body").to_vec();
    assert_eq!(
        status, 401,
        "POST /mcp without the install token is refused"
    );
    assert_eq!(
        json_of(&body),
        json!({"error": "unauthorized"}),
        "the local token gate's closed 401"
    );
    assert!(
        audit_rows(&data).is_empty(),
        "the refused /mcp probe writes no audit row: {:?}",
        event_rows(&data)
    );
}

// ---------------------------------------------------------------------------------------------
// 3. No control/token store and no assertion mint (even after all probes)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_local_entry_keeps_no_control_or_token_store_and_never_mints_an_assertion() {
    let device = LocalDevice::start("no-store");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(0)
        .build()
        .expect("the HTTP client builds");
    device.wait_healthy(&http).await;
    let data = device.data();
    let base = device.url("");
    let other = "cd".repeat(32);

    // All probes: the closed hub/fleet/control table, the page/session/health probes, and one
    // real local owner-door MCP call (`state.get`), which is the only local call that may write
    // its own target audit (`begin`/`end`) to events.jsonl.
    let first = assert_closed_routes(&http, &base, &other).await;
    assert_eq!(String::from_utf8_lossy(&first), "{\"error\":\"not_found\"}");
    assert_eq!(get_raw(&http, &format!("{base}/health")).await.0, 200);
    assert_eq!(get_raw(&http, &format!("{base}/session")).await.0, 200);
    assert_eq!(get_raw(&http, &format!("{base}/")).await.0, 200);

    // The assertion mint is not mounted locally; a local device never mints an assertion.
    for method in ["GET", "POST"] {
        let url = format!("{base}/principal/assertion");
        let response = if method == "GET" {
            http.get(&url).send().await
        } else {
            http.post(&url)
                .header("content-type", "application/json")
                .body(json!({"holder": "00".repeat(32), "audience": "workspace"}).to_string())
                .send()
                .await
        }
        .expect("the assertion-mint probe answers");
        assert_eq!(
            response.status().as_u16(),
            404,
            "{method} /principal/assertion on the local entry"
        );
        let body = response.bytes().await.expect("the 404 body");
        assert_eq!(json_of(&body)["error"], "not_found");
    }

    // One real local MCP call through the install token: own-device `state.get` only.
    let state = local_state_get(&device).await;
    assert_eq!(
        state["health"]["status"], "ok",
        "the local MCP door runs the local capability: {state}"
    );
    assert_no_entry_route_rows(&data, "after the local MCP call");

    // After all probes: the data dir is exactly the local allowlist and no control/token/session/
    // audit store (and no persisted workspace pin) exists.
    assert_local_data_is_closed(&data, true);
    assert!(
        !data.join("workspace-pin.json").exists(),
        "a plain local boot records no workspace pin naming any device"
    );

    // The local target audit, if any, is only the local call's own begin/end pair: no ingress.
    let rows = event_rows(&data);
    assert!(
        rows.iter().all(|row| row["kind"] != "entry_route"),
        "the local device writes no entry_route row: {rows:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// 4. No cross-device reach: local MCP, own journal, self events
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_local_entry_cannot_reach_another_device() {
    let device = LocalDevice::start("no-cross-device");
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .pool_max_idle_per_host(0)
        .build()
        .expect("the HTTP client builds");
    device.wait_healthy(&http).await;
    let data = device.data();
    let base = device.url("");
    let other = "ef".repeat(32);

    // A local `/mcp` with the install token runs only this device's own tools (`state.get`).
    let state = local_state_get(&device).await;
    assert_eq!(state["health"]["status"], "ok", "{state}");

    // `/mcp/<other>` is not a route locally (neither GET nor POST): no forwarder, no dial.
    for method in ["GET", "POST"] {
        let url = format!("{base}/mcp/{other}");
        let response = if method == "GET" {
            http.get(&url).send().await
        } else {
            http.post(&url)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {}", token_hex()))
                .body(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"state.get","arguments":{"device": other.as_str()}}}).to_string())
                .send()
                .await
        }
        .expect("the cross-device probe answers");
        assert_eq!(
            response.status().as_u16(),
            404,
            "{method} /mcp/<other> must be the closed local 404"
        );
        let body = response.bytes().await.expect("the 404 body");
        assert_eq!(json_of(&body)["error"], "not_found");
    }

    // `/journal/read` returns this device's own rows; a `device=` selector is ignored (the local
    // handler reads no device parameter), and the response is byte-identical with or without it.
    let (own_status, _headers, own_body) =
        get_raw(&http, &format!("{base}/journal/read?limit=10")).await;
    assert_eq!(own_status, 200, "GET /journal/read on the local entry");
    let (other_status, _headers, other_body) = get_raw(
        &http,
        &format!("{base}/journal/read?limit=10&device={other}"),
    )
    .await;
    assert_eq!(other_status, 200, "the device selector is ignored locally");
    assert_eq!(
        own_body, other_body,
        "a ?device=<other> selector cannot change or widen the local journal read"
    );
    let own = json_of(&own_body);
    assert_eq!(own["journal"], true, "{own}");
    assert!(
        own.get("unknown").is_none(),
        "the local journal read is the capability's own own-device window (no unknown view): {own}"
    );
    let rows = own["rows"].as_array().expect("the local journal rows");
    assert!(
        rows.iter().any(|row| row["type"] == "device.started"),
        "the local journal read returns this device's own rows: {own}"
    );
    assert!(
        !String::from_utf8_lossy(&own_body).contains(other.as_str()),
        "the local journal read never mentions another device: {own}"
    );
    assert!(
        own.get("device").is_none(),
        "the local journal document is the capability's own own-device window: {own}"
    );

    // The local J route table mounts only `/journal/read` for reads: `/journal/day` and
    // `/audit/join` are closed 404s, even with `device=<other>`.
    for path in [
        format!("/journal/day?device={other}&from=0&to=1"),
        format!("/audit/join?device={other}&traces=a"),
    ] {
        let (status, _headers, body) = get_raw(&http, &format!("{base}{path}")).await;
        assert_eq!(status, 404, "GET {path} on the local entry");
        assert_eq!(json_of(&body)["error"], "not_found", "GET {path}");
    }

    // `/mcp/all` is the local group gateway: unjoined it refuses POST with 503 `not_joined`
    // before token validation or a dial, even when the call names another device; GET is 405.
    assert_local_mcp_all_gateway(&http, &base, &other).await;

    // The local-only group API is closed as well: status reports no group, while the fleet read
    // and the page's group MCP proxy answer 409 `not_joined` (the proxy still requires
    // same-origin; a foreign Origin is the 403 gate refusal). No fleet data for another device
    // is returned.
    let (status, _headers, body) = get_raw(&http, &format!("{base}/api/group/status")).await;
    assert_eq!(status, 200, "GET /api/group/status on a local-only device");
    let group_status = json_of(&body);
    assert_eq!(
        group_status["joined"], false,
        "status names no group: {group_status}"
    );
    assert!(
        group_status.get("group").is_none()
            && group_status.get("host").is_none()
            && group_status.get("host_peer_id").is_none()
            && group_status.get("members").is_none(),
        "an unjoined local status carries no group, host or member data: {group_status}"
    );
    assert_eq!(
        group_status["this_device_id"],
        json!(local_device_id(&data)),
        "the local-only status names only this device: {group_status}"
    );
    assert!(
        !String::from_utf8_lossy(&body).contains(other.as_str()),
        "the local-only status returns no other-device data: {group_status}"
    );

    let (status, _headers, body) = get_raw(&http, &format!("{base}/api/group/fleet")).await;
    assert_eq!(status, 409, "GET /api/group/fleet without membership");
    let fleet = json_of(&body);
    assert_eq!(fleet["error"]["code"], "not_joined", "{fleet}");
    assert!(
        !String::from_utf8_lossy(&body).contains(other.as_str()),
        "the closed fleet read returns no other-device data: {fleet}"
    );

    let page_call = json!({
        "device_id": other,
        "request": {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "state.get", "arguments": {}}
        }
    })
    .to_string();
    let response = http
        .post(format!("{base}/api/group/mcp"))
        .header("content-type", "application/json")
        .header("origin", base.as_str())
        .header("sec-fetch-site", "same-origin")
        .body(page_call.clone())
        .send()
        .await
        .expect("POST /api/group/mcp answers");
    let status = response.status().as_u16();
    let body = response
        .bytes()
        .await
        .expect("the group page-proxy refusal");
    assert_eq!(
        status,
        409,
        "POST /api/group/mcp without membership: {}",
        String::from_utf8_lossy(&body)
    );
    let refusal = json_of(&body);
    assert_eq!(refusal["error"]["code"], "not_joined", "{refusal}");
    assert!(
        !String::from_utf8_lossy(&body).contains(other.as_str()),
        "the group page-proxy refusal returns no other-device data: {refusal}"
    );

    // The browser-gated page proxy still refuses a foreign Origin (unlike the programmatic
    // `/mcp/all` door): the gate's 403 comes before any membership answer.
    let response = http
        .post(format!("{base}/api/group/mcp"))
        .header("content-type", "application/json")
        .header("origin", "https://evil.example")
        .header("sec-fetch-site", "cross-site")
        .body(page_call)
        .send()
        .await
        .expect("POST /api/group/mcp with a foreign Origin answers");
    let status = response.status().as_u16();
    let body = response.bytes().await.expect("the origin refusal body");
    assert_eq!(status, 403, "POST /api/group/mcp with a foreign Origin");
    assert_eq!(json_of(&body), json!({"error": "origin_not_allowed"}));

    // `/events` is mounted self-scope on the local entry (200 SSE, no credential). Its row
    // scoping is pinned by the existing local-route test
    // `http::tests::local_events_streams_the_devices_own_journal_without_a_sign_in`.
    let events = http
        .get(format!("{base}/events"))
        .header("accept", "text/event-stream")
        .send()
        .await
        .expect("the local /events answers");
    assert_eq!(
        events.status().as_u16(),
        200,
        "GET /events on the local entry"
    );
    let content_type = events
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(
        content_type.starts_with("text/event-stream"),
        "the local /events is the SSE feed: {content_type}"
    );
    drop(events);

    // No `entry_route` row anywhere: the local device never dials a hub or another device.
    let rows = event_rows(&data);
    assert!(
        rows.iter().all(|row| row["kind"] != "entry_route"),
        "no local event is an entry_route row: {rows:?}"
    );
    assert!(
        !fs::read_to_string(data.join("events.jsonl"))
            .unwrap_or_default()
            .contains(other.as_str()),
        "no local audit row mentions another device"
    );
}
