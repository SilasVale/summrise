#![cfg(unix)]
//! The local page's tokenless MCP door, proven on a real plain-device process.
//!
//! One `summrise-device` boot with a fresh `--install`/`--data`/`--port`, no role file, no hub, no
//! mesh broker and no console link. `POST /api/local/mcp` is the page's raw JSON-RPC 2.0 door: the
//! same frame router `/mcp` speaks to, under the loopback + same-origin gate instead of the
//! install token, with one request per call and no MCP session state.
//!
//! Three real-boot tests:
//! 1. `the_local_page_mcp_door_answers_raw_json_rpc_without_a_token` — same-origin `initialize`,
//!    `ping`, `tools/list` and `tools/call` (`state.get`) answer one `application/json` JSON-RPC
//!    document each, with no token, no cookie and no `mcp-session-id`; the one tool call writes
//!    its own loopback audit pair.
//! 2. `the_local_page_mcp_door_runs_device_scope_work_as_the_owner` — `txn.begin` → `files.write`
//!    → `txn.commit` through the same door writes the local workspace file and commits as
//!    `by.kind = panel` on a machine-scope (not hidden-session) transaction: the local page's
//!    raw MCP door is the panel holder (D4/D11), not the install AI door.
//! 3. `the_local_page_mcp_door_refuses_cross_origin_foreign_host_and_non_post` — a foreign
//!    `Origin`, cross-site fetch metadata, a bare POST with no same-origin proof and a foreign
//!    `Host` are refused (`403 origin_not_allowed` / `421 host_not_allowed`), GET is `405`,
//!    `/mcp` without the install token stays `401 unauthorized`, and closed hub/fleet routes stay
//!    the one `404 not_found`. `/mcp/all` is the live local group fleet gateway, not a closed
//!    404: GET is 405 and an unjoined POST — with no bearer, a fleet-shaped bearer or a foreign
//!    Origin — is the closed 503 `not_joined` before token validation or any dial (the
//!    programmatic door does not consult Origin; the browser-gated `/api/group/mcp` still
//!    refuses a foreign Origin with 403). None of the refusals writes `events.jsonl` or any
//!    control/audit/store file.
//!
//! The same-origin gate is the whole proof for a door with no token: a cross-site page, a public
//! hostname forwarded to the local port, or a non-browser POST without same-origin metadata must
//! never reach a capability. `/mcp` remains the install-token door; `/api/local/mcp` does not
//! replace it.

use std::fs::{self, File};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use reqwest::header::HeaderMap;
use serde_json::{json, Value};

/// How long the plain device may take to answer `/health` after it is spawned.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// The release version this local boot claims; `state.get` echoes it in `health.version`.
const RELEASE_VERSION: &str = "2.1.0-gate";
/// The install token the fixture writes (32 bytes as 64 hex, the shape the installer writes).
const TOKEN: [u8; 32] = [0x5a; 32];
/// A floor for the owner tool catalogue: the local boot serves the full machine registry, so a
/// regression to an empty or truncated `tools/list` fails without pinning a count that grows with
/// every new capability.
const MIN_TOOLS: usize = 40;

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
            "summrise-local-mcp-{}-{nanos}-{}-{label}",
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

/// The real plain `summrise-device` process the local MCP door tests drive.
struct LocalDevice {
    dir: TempDir,
    child: Child,
    port: u16,
}

impl LocalDevice {
    fn start(label: &str) -> LocalDevice {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        for path in [&install, &data] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        let token_path = data.join("token");
        fs::write(&token_path, format!("{}\n", token_hex())).expect("the install token is written");
        fs::set_permissions(&token_path, fs::Permissions::from_mode(0o600))
            .expect("chmod 0600 the install token");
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

    /// This local origin, exactly as the page's own browser fetch presents it.
    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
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

fn http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        // The local entry may close an idle keep-alive socket; a pool of zero makes every probe a
        // fresh connection, so a reused dead socket cannot turn a passing route into a CI flake.
        .pool_max_idle_per_host(0)
        .build()
        .expect("the HTTP client builds")
}

// ---------------------------------------------------------------------------------------------
// HTTP / file / audit helpers
// ---------------------------------------------------------------------------------------------

/// `GET url`, returning the status, headers and raw body.
async fn get_raw(http: &reqwest::Client, url: &str) -> (u16, HeaderMap, Vec<u8>) {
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

/// A JSON `POST url` carrying explicit headers, returning status, headers and raw body.
async fn post_raw(
    http: &reqwest::Client,
    url: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, HeaderMap, Vec<u8>) {
    let mut request = http
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_owned());
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request
        .send()
        .await
        .unwrap_or_else(|error| panic!("POST {url} failed: {error}"));
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let body = response
        .bytes()
        .await
        .unwrap_or_else(|error| panic!("reading the POST {url} body failed: {error}"))
        .to_vec();
    (status, headers, body)
}

/// The exact browser fetch the local page sends to its MCP door: same local origin, one JSON-RPC
/// request, one raw JSON-RPC answer (never SSE).
async fn local_mcp_post(
    http: &reqwest::Client,
    device: &LocalDevice,
    body: &Value,
) -> (u16, HeaderMap, Value) {
    let origin = device.origin();
    let (status, headers, bytes) = post_raw(
        http,
        &device.url("/api/local/mcp"),
        &[
            ("origin", origin.as_str()),
            ("sec-fetch-site", "same-origin"),
        ],
        &body.to_string(),
    )
    .await;
    let answer = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        panic!(
            "POST /api/local/mcp must answer one JSON-RPC document ({error}): {}",
            String::from_utf8_lossy(&bytes)
        )
    });
    (status, headers, answer)
}

/// Parse a body as JSON, or `Null` when it is not JSON.
fn json_of(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

/// The `Content-Type` header as text, or the empty string when absent/non-ASCII.
fn content_type(headers: &HeaderMap) -> &str {
    headers
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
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
/// call rows; a refused call must still write no `begin`/`end` row.
fn audit_rows(data: &Path) -> Vec<Value> {
    event_rows(data)
        .into_iter()
        .filter(|row| row["event"] != "browser_pack.delivery")
        .collect()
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

/// The file allowlist one plain local boot may have in `<data>` (the same set
/// `tests/local_entry_scope.rs` pins). A refused call may add none of these beyond the boot's own
/// state, and `events.jsonl` itself is asserted absent: no audit row.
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

/// The result document text inside a `tools/call` answer (`result.content[0].text`).
fn tool_text<'a>(answer: &'a Value, label: &str) -> &'a str {
    let text = answer["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} answers a text result: {answer}"));
    assert_eq!(
        answer["result"]["isError"], false,
        "{label} is a successful tool result: {answer}"
    );
    text
}

// ---------------------------------------------------------------------------------------------
// 1. Raw JSON-RPC over the tokenless same-origin door
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_local_page_mcp_door_answers_raw_json_rpc_without_a_token() {
    let device = LocalDevice::start("raw");
    let http = http_client();
    device.wait_healthy(&http).await;
    let data = device.data();

    // `initialize`: the raw request `/mcp` carries, answered as one JSON document. No install
    // token, no assertion and no cookie ride the request; the door binds no MCP session.
    let (status, headers, answer) = local_mcp_post(
        &http,
        &device,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "local-page-test", "version": "0.1.0" }
            }
        }),
    )
    .await;
    assert_eq!(status, 200, "initialize: {answer}");
    assert!(
        content_type(&headers).starts_with("application/json"),
        "the local MCP door answers raw JSON, not SSE: {:?}",
        content_type(&headers)
    );
    assert!(
        headers.get("mcp-session-id").is_none(),
        "the page door is stateless and binds no MCP session: {headers:?}"
    );
    assert!(
        headers.get("set-cookie").is_none(),
        "the page door sets no cookie: {headers:?}"
    );
    assert_eq!(answer["jsonrpc"], "2.0", "{answer}");
    assert_eq!(answer["id"], 1, "{answer}");
    assert!(answer.get("error").is_none(), "{answer}");
    assert_eq!(
        answer["result"]["protocolVersion"], "2025-06-18",
        "{answer}"
    );
    assert_eq!(
        answer["result"]["serverInfo"]["name"], "summrise-device",
        "{answer}"
    );
    assert!(
        answer["result"]["capabilities"]["tools"].is_object(),
        "initialize advertises the tool capability: {answer}"
    );

    // `ping` and `tools/list` need no handshake and no session either.
    let (status, headers, answer) = local_mcp_post(
        &http,
        &device,
        &json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
    )
    .await;
    assert_eq!(status, 200, "ping: {answer}");
    assert!(
        content_type(&headers).starts_with("application/json"),
        "ping answers JSON: {:?}",
        content_type(&headers)
    );
    assert_eq!(answer["id"], 2, "{answer}");
    assert_eq!(answer["result"], json!({}), "{answer}");
    assert!(answer.get("error").is_none(), "{answer}");

    let (status, _headers, answer) = local_mcp_post(
        &http,
        &device,
        &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
    )
    .await;
    assert_eq!(status, 200, "tools/list: {answer}");
    assert_eq!(answer["id"], 3, "{answer}");
    let tools = answer["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list returns the owner catalogue: {answer}"));
    assert!(
        tools.len() >= MIN_TOOLS,
        "tools/list returns the machine tool catalogue (at least {MIN_TOOLS} tools, got {}): {answer}",
        tools.len()
    );
    for expected in ["state.get", "txn.begin", "files.write", "terminal.create"] {
        assert!(
            tools.iter().any(|tool| tool["name"] == expected),
            "tools/list names {expected}: {answer}"
        );
    }

    // `tools/call` runs the owner's capability and returns the MCP result document. `state.get`
    // is an exempt read, so this is also the one call that must write its own audit.
    let (status, _headers, answer) = local_mcp_post(
        &http,
        &device,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": {} }
        }),
    )
    .await;
    assert_eq!(status, 200, "tools/call state.get: {answer}");
    assert_eq!(answer["id"], 4, "{answer}");
    let state: Value = serde_json::from_str(tool_text(&answer, "state.get"))
        .expect("state.get answers a JSON document");
    assert_eq!(state["health"]["status"], "ok", "{state}");
    assert_eq!(state["health"]["version"], RELEASE_VERSION, "{state}");

    // initialize/ping/tools/list write no audit; the one owner call wrote one loopback begin/end
    // pair, and nothing wrote an entry ingress row.
    let rows = audit_rows(&data);
    assert_eq!(
        rows.len(),
        2,
        "tools/call state.get writes one begin/end audit pair: {rows:?}"
    );
    assert_eq!(rows[0]["event"], "begin", "{rows:?}");
    assert_eq!(rows[0]["tool"], "state.get", "{rows:?}");
    assert_eq!(rows[0]["decision"], "allow", "{rows:?}");
    assert_eq!(rows[0]["transport"], "loopback", "{rows:?}");
    assert_eq!(rows[1]["event"], "end", "{rows:?}");
    assert_eq!(rows[1]["ok"], true, "{rows:?}");
    assert_eq!(rows[1]["transport"], "loopback", "{rows:?}");
    assert!(
        rows.iter().all(|row| row["kind"] != "entry_route"),
        "the local page's calls never write an entry_route row: {rows:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// 2. Device-scope work through the same door (owner authority, no hidden session)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_local_page_mcp_door_runs_device_scope_work_as_the_owner() {
    let device = LocalDevice::start("owner-txn");
    let http = http_client();
    device.wait_healthy(&http).await;
    let data = device.data();

    // The page's non-terminal tools open one machine-scope transaction (purpose only, no session)
    // through the same tokenless raw door.
    let (status, _headers, answer) = local_mcp_post(
        &http,
        &device,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "txn.begin", "arguments": { "purpose": "local page work" } }
        }),
    )
    .await;
    assert_eq!(status, 200, "txn.begin: {answer}");
    let begun: Value = serde_json::from_str(tool_text(&answer, "txn.begin"))
        .expect("txn.begin answers a JSON record");
    let txn = begun["txn"]
        .as_str()
        .unwrap_or_else(|| panic!("txn.begin answers an id: {begun}"))
        .to_owned();

    // A Required, session-less tool rides that transaction and writes the local workspace root
    // (`<data>/workspace` by default), the exact flow the page's File/terminal tabs use.
    let (status, _headers, answer) = local_mcp_post(
        &http,
        &device,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "files.write",
                "arguments": {
                    "path": "local-page-work.txt",
                    "content": "local page work",
                    "txn": txn.as_str()
                }
            }
        }),
    )
    .await;
    assert_eq!(status, 200, "files.write: {answer}");
    let written: Value = serde_json::from_str(tool_text(&answer, "files.write"))
        .expect("files.write answers a JSON record");
    assert_eq!(written["path"], "local-page-work.txt", "{written}");
    assert_eq!(written["bytes"], 15, "{written}");
    assert_eq!(
        fs::read_to_string(data.join("workspace").join("local-page-work.txt"))
            .expect("the local door wrote the workspace file"),
        "local page work"
    );

    let (status, _headers, answer) = local_mcp_post(
        &http,
        &device,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": { "name": "txn.commit", "arguments": { "txn": txn.as_str() } }
        }),
    )
    .await;
    assert_eq!(status, 200, "txn.commit: {answer}");
    let receipt: Value = serde_json::from_str(tool_text(&answer, "txn.commit"))
        .expect("txn.commit answers a JSON receipt");
    assert_eq!(receipt["state"], "committed", "{receipt}");
    assert_eq!(
        receipt["by"]["kind"], "panel",
        "the local page door is the local operator (panel holder), not the install AI door: {receipt}"
    );
    assert_eq!(receipt["purpose"], "local page work", "{receipt}");
    assert_eq!(receipt["observed"]["calls"], 1, "{receipt}");
    assert_eq!(
        receipt["session"],
        Value::Null,
        "the work ran on the machine scope, not a hidden session: {receipt}"
    );

    // Each call wrote one loopback begin/end pair; no ingress row and no other audit row.
    let rows = audit_rows(&data);
    assert_eq!(
        rows.len(),
        6,
        "txn.begin/files.write/txn.commit write one begin/end pair each: {rows:?}"
    );
    let begins: Vec<&str> = rows
        .iter()
        .filter(|row| row["event"] == "begin")
        .filter_map(|row| row["tool"].as_str())
        .collect();
    assert_eq!(
        begins,
        vec!["txn.begin", "files.write", "txn.commit"],
        "{rows:?}"
    );
    assert!(
        rows.iter().all(|row| row["transport"] == "loopback"),
        "every local page call is audited as loopback: {rows:?}"
    );
    assert!(
        rows.iter().all(|row| row["kind"] != "entry_route"),
        "the local page's calls never write an entry_route row: {rows:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// 3. Refusals: cross-origin, foreign Host, non-POST, token door, closed routes, no audit
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn the_local_page_mcp_door_refuses_cross_origin_foreign_host_and_non_post() {
    let device = LocalDevice::start("refusals");
    let http = http_client();
    device.wait_healthy(&http).await;
    let data = device.data();
    let origin = device.origin();
    let mcp_url = device.url("/api/local/mcp");
    // A valid ping body: each refusal is the gate's answer, not a parse error.
    let ping = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string();
    let initialize = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }).to_string();

    // Cross-origin browser fetch (foreign Origin): refused by the same-origin gate before the
    // body is parsed or any capability runs.
    let (status, _headers, bytes) = post_raw(
        &http,
        &mcp_url,
        &[
            ("origin", "http://evil.example"),
            ("sec-fetch-site", "cross-site"),
        ],
        &ping,
    )
    .await;
    assert_eq!(
        status,
        403,
        "a foreign Origin is refused: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(
        json_of(&bytes),
        json!({ "error": "origin_not_allowed" }),
        "the origin refusal is the local gate's closed code"
    );

    // A cross-site fetch that omits Origin: refused by its fetch metadata.
    let (status, _headers, bytes) =
        post_raw(&http, &mcp_url, &[("sec-fetch-site", "cross-site")], &ping).await;
    assert_eq!(
        status,
        403,
        "cross-site fetch metadata is refused: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(json_of(&bytes), json!({ "error": "origin_not_allowed" }));

    // A bare POST with neither Origin nor same-origin fetch metadata: a cookie-less cross-site
    // form or non-browser client has no same-origin proof either, so it is refused too.
    let (status, _headers, bytes) = post_raw(&http, &mcp_url, &[], &ping).await;
    assert_eq!(
        status,
        403,
        "a bare POST without same-origin metadata is refused: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(json_of(&bytes), json!({ "error": "origin_not_allowed" }));

    // A public Host forwarded to the local port (DNS rebinding or a reverse proxy): 421, even
    // with the local Origin and same-origin metadata on the request.
    let (status, _headers, bytes) = post_raw(
        &http,
        &mcp_url,
        &[
            ("origin", origin.as_str()),
            ("sec-fetch-site", "same-origin"),
            ("host", "console.example"),
        ],
        &ping,
    )
    .await;
    assert_eq!(
        status,
        421,
        "a foreign Host is refused: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(
        json_of(&bytes),
        json!({ "error": "host_not_allowed" }),
        "the Host refusal is the local gate's closed code"
    );

    // POST only: GET is method-not-allowed, never a tool call or a session.
    let response = http
        .get(&mcp_url)
        .send()
        .await
        .expect("GET /api/local/mcp answers");
    assert_eq!(
        response.status().as_u16(),
        405,
        "GET /api/local/mcp is method-not-allowed"
    );

    // `/mcp` is still the install-token door: same-origin metadata does not open it, and a wrong
    // bearer token is refused the same way as no token at all.
    let mcp_url = device.url("/mcp");
    let (status, _headers, bytes) = post_raw(
        &http,
        &mcp_url,
        &[
            ("origin", origin.as_str()),
            ("sec-fetch-site", "same-origin"),
            ("accept", "application/json, text/event-stream"),
        ],
        &initialize,
    )
    .await;
    assert_eq!(
        status,
        401,
        "POST /mcp without the install token: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(
        json_of(&bytes),
        json!({ "error": "unauthorized" }),
        "the install-token door's closed 401"
    );
    let wrong_bearer = format!("Bearer {}", "00".repeat(32));
    let (status, _headers, bytes) = post_raw(
        &http,
        &mcp_url,
        &[
            ("authorization", wrong_bearer.as_str()),
            ("accept", "application/json, text/event-stream"),
        ],
        &initialize,
    )
    .await;
    assert_eq!(
        status,
        401,
        "POST /mcp with a wrong bearer: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(json_of(&bytes), json!({ "error": "unauthorized" }));

    // The hub/fleet/control/forward families stay closed: no `/fleet` behaviour is required of
    // the local entry, and every closed route is the one local 404 `not_found`.
    let other = "ab".repeat(32);
    let fleet_other = format!("/fleet/{other}");
    let mcp_other = format!("/mcp/{other}");
    let mut closed = vec![
        "/fleet".to_owned(),
        fleet_other,
        "/tokens".to_owned(),
        mcp_other,
        "/audit".to_owned(),
        "/principal/assertion".to_owned(),
        "/api/panel/bootstrap".to_owned(),
        "/entry/identity?nonce=0123456789abcdef0123456789abcdef".to_owned(),
    ];
    closed.push(format!("/audit/join?device={other}&traces=a"));
    for path in &closed {
        let (status, _headers, bytes) = get_raw(&http, &device.url(path)).await;
        assert_eq!(
            status,
            404,
            "GET {path} on the local entry: {}",
            String::from_utf8_lossy(&bytes)
        );
        assert_eq!(
            json_of(&bytes),
            json!({ "error": "not_found" }),
            "GET {path} is the closed local 404"
        );
    }
    // `/mcp/all` is the live local group fleet gateway, outside the browser same-origin gate:
    // GET is 405 (POST-only, `allow: POST`), and on this unjoined device every POST is the
    // closed 503 `not_joined` before token validation or a dial. No bearer, a well-formed
    // fleet-shaped bearer and a foreign Origin all get the same answer (no token oracle; Origin
    // is not consulted), while the outer loopback/Host gate still refuses a public Host (421).
    let gateway_url = device.url("/mcp/all");
    let (status, headers, bytes) = get_raw(&http, &gateway_url).await;
    assert_eq!(
        status,
        405,
        "GET /mcp/all on the local gateway: {}",
        String::from_utf8_lossy(&bytes)
    );
    assert!(
        headers
            .get("allow")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("POST")),
        "GET /mcp/all names POST in Allow: {headers:?}"
    );
    assert_ne!(
        json_of(&bytes)["error"],
        "not_found",
        "GET /mcp/all is a live gateway door, not the closed local 404"
    );

    let fleet_bearer = format!("Bearer srm_{}", "ab".repeat(32));
    let gateway_cases: Vec<(&str, Vec<(&str, &str)>)> = vec![
        (
            "same-origin, no bearer",
            vec![
                ("origin", origin.as_str()),
                ("sec-fetch-site", "same-origin"),
            ],
        ),
        (
            "same-origin, fleet-shaped bearer",
            vec![
                ("origin", origin.as_str()),
                ("sec-fetch-site", "same-origin"),
                ("authorization", fleet_bearer.as_str()),
            ],
        ),
        (
            "foreign Origin",
            vec![
                ("origin", "http://evil.example"),
                ("sec-fetch-site", "cross-site"),
            ],
        ),
    ];
    for (label, extra) in &gateway_cases {
        let (status, headers, bytes) = post_raw(&http, &gateway_url, extra, &initialize).await;
        assert_eq!(
            status,
            503,
            "POST /mcp/all ({label}) on the unjoined device: {}",
            String::from_utf8_lossy(&bytes)
        );
        let refusal = json_of(&bytes);
        assert_eq!(
            refusal["error"], "not_joined",
            "POST /mcp/all ({label}): {refusal}"
        );
        assert!(
            refusal["message"]
                .as_str()
                .is_some_and(|message| message.contains("not in a group")),
            "POST /mcp/all ({label}) names the missing group: {refusal}"
        );
        assert!(
            headers.get("www-authenticate").is_none(),
            "an unjoined refusal is not a bearer challenge: {headers:?}"
        );
    }

    let (status, _headers, bytes) = post_raw(
        &http,
        &gateway_url,
        &[("host", "console.example")],
        &initialize,
    )
    .await;
    assert_eq!(status, 421, "POST /mcp/all with a foreign Host");
    assert_eq!(json_of(&bytes), json!({ "error": "host_not_allowed" }));

    // The browser-gated group page proxy still refuses a foreign Origin before any membership
    // answer, unlike the programmatic `/mcp/all` door above.
    let group_mcp = device.url("/api/group/mcp");
    let (status, _headers, bytes) = post_raw(
        &http,
        &group_mcp,
        &[
            ("origin", "http://evil.example"),
            ("sec-fetch-site", "cross-site"),
        ],
        &ping,
    )
    .await;
    assert_eq!(status, 403, "POST /api/group/mcp with a foreign Origin");
    assert_eq!(json_of(&bytes), json!({ "error": "origin_not_allowed" }));

    // No refusal reached a capability or wrote an audit row: events.jsonl holds at most the
    // boot's own browser-pack verification row, no file outside the one local boot's own allowlist
    // exists, and no control/token/session/audit store was created.
    let files = relative_files(&data);
    assert!(
        audit_rows(&data).is_empty(),
        "a refused call never writes an audit row: {:?}",
        event_rows(&data)
    );
    for file in &files {
        assert!(
            ALLOWED_LOCAL_FILES.contains(&file.as_str()),
            "a refused call wrote an unexpected file under the data dir: {file} (all: {files:?})"
        );
    }
    for forbidden in [
        "audit.db",
        "control",
        "entry-sessions.json",
        "sessions.json",
        "console.json",
        "console-token.json",
        "workspace-pin.json",
        "secrets",
    ] {
        assert!(
            !data.join(forbidden).exists(),
            "a refused call wrote no {forbidden}"
        );
    }
    // Boot creates its empty files root (`serve/startup.rs`); a refusal must not write a file
    // into it, so the workspace directory is expected and an empty one proves nothing ran.
    let workspace_files: Vec<&String> = files
        .iter()
        .filter(|file| file.starts_with("workspace/"))
        .collect();
    assert!(
        workspace_files.is_empty(),
        "no refusal reached files.write: {workspace_files:?} (all: {files:?})"
    );
    assert!(
        audit_rows(&data).is_empty(),
        "the refused call wrote no audit row: {:?}",
        event_rows(&data)
    );
}
