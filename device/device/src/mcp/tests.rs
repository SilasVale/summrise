use super::{Call, Caller};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
// The PTY tests are Unix (or Linux) only, and they are the only users of these on Windows.
#[cfg(unix)]
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{json, Value};
use tokio::net::TcpListener;
use tower::ServiceExt;

use base64::Engine as _;

use summrise_core::{TxnState, CAPABILITIES};

use super::BASE64;

// The Device fixture's browser field is compiled on every target; only the Chrome-launching
// round-trip test below is Linux-only.
use crate::capabilities::browser;
use crate::capabilities::terminal;
use crate::config::Config;
use crate::store::Store;
use crate::test_support::TempDir;

use super::MAX_FILE_BYTES;
use crate::capabilities::forward::ForwardState;

const TOKEN: [u8; 32] = [0x6b; 32];

fn token_hex() -> String {
    TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A running device on an ephemeral loopback port, with the real router (token gate included).
struct Device {
    mcp_url: String,
    config: Config,
    browser: Arc<browser::BrowserRegistry>,
    _dir: TempDir,
    _server: tokio::task::JoinHandle<()>,
}

async fn start(label: &str) -> Device {
    start_with_limits(label, terminal::Limits::default()).await
}

async fn start_with_shared(label: &str) -> Device {
    start_with_limits_and_shared(label, terminal::Limits::default(), true).await
}

async fn start_with_limits(label: &str, limits: terminal::Limits) -> Device {
    start_with_limits_and_shared(label, limits, false).await
}

async fn start_with_limits_and_shared(
    label: &str,
    limits: terminal::Limits,
    shared: bool,
) -> Device {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    let files_shared_root = shared.then(|| dir.join("shared"));
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    if let Some(shared) = &files_shared_root {
        fs::create_dir_all(shared).expect("the shared fixture directory is creatable");
    }
    let token_file = dir.join("token");
    fs::write(&token_file, token_hex()).expect("the token fixture is written");

    let config = Config {
        install,
        data,
        port: 0,
        token_file,
        files_root,
        files_shared_root,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: None,
        console_token_file: None,
        console_allow_plaintext: false,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };
    let store = Store::new(&config.install, &config.data, config.release());
    let (app, browser) = crate::http::router_with_limits(&config, store, limits);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    Device {
        mcp_url: format!("http://{address}/mcp"),
        config,
        browser,
        _dir: dir,
        _server: server,
    }
}

/// The smallest streamable-HTTP MCP client this test needs: one JSON-RPC message per POST,
/// the session id from `initialize`, SSE framing read as the server sends it.
///
/// **A CLIENT THAT FOLLOWS THE CONTRACT.** Every `Required` call needs a working transaction,
/// so [`Client::call`] mints the one a real client must mint: a session-bound transaction the
/// first time a call names a session, and a device-scope one the first time a call names none.
/// Both are begun through the tool surface, so both are audit rows, and the id is passed
/// explicitly (the direct `/mcp` door is `install`, which has no device-scope slot). A test that
/// exercises a refusal uses [`Client::call_raw`], which sends exactly the arguments it was
/// given — the device is the thing under test there.
struct Client {
    http: reqwest::Client,
    url: String,
    token: Option<String>,
    session: Option<String>,
    protocol_version: Option<String>,
    next_id: u64,
    /// The session-bound transactions this client has begun, by session id.
    session_txns: std::collections::HashMap<String, String>,
    /// The device-scope transaction this client has begun, when it needed one.
    device_txn: Option<String>,
}

impl Client {
    fn with_token(device: &Device, token: Option<String>) -> Client {
        Client {
            http: reqwest::Client::new(),
            url: device.mcp_url.clone(),
            token,
            session: None,
            protocol_version: None,
            next_id: 1,
            session_txns: std::collections::HashMap::new(),
            device_txn: None,
        }
    }

    fn authorized(device: &Device) -> Client {
        Client::with_token(device, Some(token_hex()))
    }

    async fn try_post(&self, body: Value) -> reqwest::Result<reqwest::Response> {
        let mut request = self
            .http
            .post(&self.url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .body(body.to_string());
        if let Some(token) = &self.token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        if let Some(version) = &self.protocol_version {
            request = request.header("mcp-protocol-version", version);
        }
        request.send().await
    }

    async fn post(&self, body: Value) -> reqwest::Response {
        self.try_post(body).await.expect("the MCP server answers")
    }

    async fn initialize(&mut self) -> Value {
        let id = self.take_id();
        let response = self
            .post(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": { "name": "device-test", "version": "0.1.0" }
                }
            }))
            .await;
        assert_eq!(response.status(), 200, "the handshake is answered");
        let session = response
            .headers()
            .get("mcp-session-id")
            .expect("initialize binds a session")
            .to_str()
            .expect("the session id is ASCII")
            .to_owned();
        let message = message_json(response).await;
        self.session = Some(session);
        self.protocol_version = message["result"]["protocolVersion"]
            .as_str()
            .map(str::to_owned);

        let initialized = self
            .post(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await;
        assert_eq!(
            initialized.status(),
            202,
            "the initialized notification is accepted"
        );

        message
    }

    async fn request(&mut self, method: &str, params: Value) -> reqwest::Response {
        let id = self.take_id();
        self.post(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await
    }

    /// One tool call as a client that follows the transaction contract.
    ///
    /// A `Required` tool gets a working transaction of the scope its arguments name: a
    /// session-bound one for a call that names a session, a device-scope one for a call that
    /// names none. The transaction is begun through the tool surface the first time it is
    /// needed, so the audit holds its `txn.begin` row, and its id is passed explicitly.
    async fn call(&mut self, name: &str, mut arguments: Value) -> Value {
        let policy = summrise_core::registry::txn_policy(name);
        if policy == Some(summrise_core::TxnPolicy::Required) {
            let session = summrise_core::registry::session_arg(name)
                .and_then(|argument| arguments.get(argument))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let txn = match session {
                Some(session) => match self.session_txns.get(&session).cloned() {
                    Some(txn) => txn,
                    None => {
                        let opened = self
                            .call_raw(
                                "txn.begin",
                                json!({ "session": session, "purpose": "test harness work" }),
                            )
                            .await;
                        let txn = txn_id_of(&opened);
                        self.session_txns.insert(session, txn.clone());
                        txn
                    }
                },
                None => match self.device_txn.clone() {
                    Some(txn) => txn,
                    None => {
                        let opened = self
                            .call_raw(
                                "txn.begin",
                                json!({ "purpose": "test harness machine work" }),
                            )
                            .await;
                        let txn = txn_id_of(&opened);
                        self.device_txn = Some(txn.clone());
                        txn
                    }
                },
            };
            arguments["txn"] = json!(txn);
        }
        self.call_raw(name, arguments).await
    }

    /// One tool call with exactly the arguments given: the raw client a refusal test uses.
    async fn call_raw(&mut self, name: &str, arguments: Value) -> Value {
        let response = self
            .request(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        assert_eq!(response.status(), 200, "a tool call is answered");
        message_json(response).await
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

async fn message_json(response: reqwest::Response) -> Value {
    let body = response.text().await.expect("the SSE body is readable");
    let data = body
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .rfind(|data| !data.is_empty())
        .unwrap_or_else(|| panic!("no JSON-RPC message in {body:?}"));
    serde_json::from_str(data).expect("the SSE data is JSON")
}

fn text_of(message: &Value) -> &str {
    message["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text result: {message}"))
}

/// The transaction id a successful `txn.begin` answered.
fn txn_id_of(message: &Value) -> String {
    assert_eq!(message["result"]["isError"], false, "{message}");
    let answer: Value = serde_json::from_str(text_of(message)).expect("begin answers JSON");
    answer["txn"]
        .as_str()
        .unwrap_or_else(|| panic!("txn.begin answers an id: {answer}"))
        .to_owned()
}

/// The JSON body a successful tool call answered.
fn json_of(message: &Value) -> Value {
    serde_json::from_str(text_of(message))
        .unwrap_or_else(|error| panic!("the tool's text is JSON ({error}): {:?}", text_of(message)))
}

/// The audit lines written under one config's data directory.
fn audit_lines_of(config: &crate::config::Config) -> Vec<Value> {
    match fs::read_to_string(config.data.join("events.jsonl")) {
        Ok(contents) => contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("the audit log is readable: {error}"),
    }
}

fn audit_lines(device: &Device) -> Vec<Value> {
    let path = device.config.data.join("events.jsonl");
    match fs::read_to_string(&path) {
        Ok(contents) => contents
            .lines()
            .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
            .collect(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => panic!("the audit log is readable: {error}"),
    }
}

// T6's real-wire witness is nested under capabilities::runs so the plan's
// `capabilities::runs` filter selects it alongside the existing run tests.
mod capabilities {
    mod runs {
        use super::super::*;
        use summrise_core::capabilities::runs::LIMITATION_SENTENCES;

        #[tokio::test]
        async fn the_runs_exec_description_on_the_wire_carries_the_limit_sentences() {
            let device = start("mcp-runs-limit-wire").await;
            let mut client = Client::authorized(&device);
            client.initialize().await;

            let response = client.request("tools/list", json!({})).await;
            assert_eq!(response.status(), 200);
            let message = message_json(response).await;
            let tools = message["result"]["tools"]
                .as_array()
                .unwrap_or_else(|| panic!("tools/list answers tools: {message}"));
            let exec = tools
                .iter()
                .find(|tool| tool["name"] == "runs.exec")
                .expect("runs.exec is served");
            let description = exec["description"]
                .as_str()
                .expect("runs.exec has a description");

            // The four sentences T2 assigns to the exec description.
            for sentence in [
                LIMITATION_SENTENCES[0],
                LIMITATION_SENTENCES[1],
                LIMITATION_SENTENCES[4],
                LIMITATION_SENTENCES[5],
            ] {
                assert!(
                    description.contains(sentence),
                    "runs.exec wire description is missing: {sentence}"
                );
            }

            assert_eq!(
                exec["annotations"]["destructiveHint"].as_bool(),
                Some(true),
                "runs.exec stays destructive on the wire: {exec}"
            );

            let properties = exec["inputSchema"]["properties"]
                .as_object()
                .expect("the exec schema has properties");
            let mut keys = properties.keys().cloned().collect::<Vec<_>>();
            keys.sort();

            // The declared keys, plus the pre-existing wire-level transaction override
            // that `with_working_txn_arg` injects for Required-policy tools. Nothing else
            // (in particular no limitation key) may appear in the advertised schema.
            let declared = summrise_core::registry::tool("runs.exec")
                .expect("runs.exec is declared")
                .schema
                .expect("runs.exec has a schema")();
            let mut expected = declared["properties"]
                .as_object()
                .expect("the declared schema has properties")
                .keys()
                .cloned()
                .collect::<Vec<_>>();
            if summrise_core::registry::txn_policy("runs.exec")
                == Some(summrise_core::registry::TxnPolicy::Required)
            {
                expected.push(summrise_core::registry::WORKING_TXN_ARG.to_owned());
            }
            expected.sort();
            assert_eq!(
                keys, expected,
                "the disclosure adds no schema property: {exec}"
            );

            let guide = summrise_core::registry::guide();
            assert!(
                guide.contains(LIMITATION_SENTENCES[0]),
                "the guide carries the accepted limitation"
            );
            assert!(
                guide.contains(LIMITATION_SENTENCES[4]),
                "the guide carries the dedupe limitation"
            );
        }
    }
}

/// A live grant covering exactly `tools`, for the doors that carry one.
fn grant_for(tools: &[&str]) -> summrise_core::grant::Grant {
    summrise_core::grant::Grant {
        device_id: "ab".repeat(32),
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
        allow_destructive: false,
        nonce: String::new(),
        grant_epoch: 0,
    }
}

/// The four doors a call can arrive through in this process, one caller each: the install-token
/// owner (loopback), a grant through the console, the same grant from a mesh peer, and a
/// console token. The last column is the trace the console minted, or `None` for the owner,
/// whose trace this device mints itself.
fn door_callers<'a>(
    grant: &'a summrise_core::grant::Grant,
    scopes: &'a [String],
) -> [(&'static str, Caller<'a>, &'static str, Option<&'static str>); 4] {
    [
        ("owner", Caller::Owner, "loopback", None),
        (
            "grant-console",
            Caller::Granted {
                grant,
                arrival: super::Arrival::Console,
                peer: None,
                trace: Some("console-grant-1"),
            },
            "console",
            Some("console-grant-1"),
        ),
        (
            "grant-mesh",
            Caller::Granted {
                grant,
                arrival: super::Arrival::Mesh,
                peer: Some("peer-1"),
                trace: Some("mesh-grant-1"),
            },
            "mesh",
            Some("mesh-grant-1"),
        ),
        (
            "console-token",
            Caller::Console {
                token_id: "tok-1",
                scopes,
                allow_destructive: false,
                arrival: super::Arrival::Console,
                trace: Some("console-token-1"),
            },
            "console",
            Some("console-token-1"),
        ),
    ]
}

/// The traces a freshly journaled fixture holds for the calls it served, newest last.
fn call_traces(bus: &summrise_bus::Bus) -> Vec<String> {
    journal_of(bus)
        .into_iter()
        .filter(|event| event.kind == "call.started")
        .filter_map(|event| event.trace)
        .filter_map(|trace| trace.get("call").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// A `journal.read` answer parsed out of a `tools/call` reply.
fn read_window_of(reply: &Value) -> Value {
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    serde_json::from_str(text_of(reply)).expect("journal.read answers one JSON document")
}

// This catches both lost prefixes and false completeness below the production caps.

// A signal is an executed failure with capture, not a timeout or pre-spawn refusal.

// A lawful admitted client call that cannot spawn must retain R27 execution truth.

/// One tools/call as a named door, for the tests that exercise attribution rather than HTTP.
async fn call_as(
    server: &super::DeviceServer,
    caller: super::Caller<'_>,
    name: &str,
    arguments: Value,
) -> Value {
    server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
            caller,
        )
        .await
}

// Linux: the stopped state is observed through `/proc/<pid>/stat`. The bound itself is portable;
// the observation is not.

#[cfg(target_os = "linux")]
async fn session_pid(client: &mut Client, id: &str) -> i32 {
    let written = client
        .call(
            "terminal.write",
            json!({ "id": id, "data": "echo PID=$$\n" }),
        )
        .await;
    assert_eq!(written["result"]["isError"], false, "{written}");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut cursor = 0u64;
    let mut output = String::new();
    while Instant::now() < deadline {
        let read = client
            .call("terminal.read", json!({ "id": id, "cursor": cursor }))
            .await;
        assert_eq!(read["result"]["isError"], false, "{read}");
        let body: Value = serde_json::from_str(text_of(&read)).expect("read is JSON");
        output.push_str(body["data"].as_str().expect("data is a string"));
        cursor = body["cursor"].as_u64().expect("cursor is a number");
        if let Some(pid) = first_number_after(&output, "PID=") {
            return pid as i32;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the shell never printed its pid; output so far: {output:?}");
}

/// The first ASCII number written immediately after `marker` anywhere in `text`.
#[cfg(target_os = "linux")]
fn first_number_after(text: &str, marker: &str) -> Option<u32> {
    let mut rest = text;
    while let Some(index) = rest.find(marker) {
        let after = &rest[index + marker.len()..];
        let digits: String = after
            .chars()
            .take_while(|character| character.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
        rest = after;
    }
    None
}

/// The way a byte count is written in these descriptions: exact powers of two as whole MiB.
fn human_bytes(bytes: usize) -> String {
    if bytes.is_multiple_of(1024 * 1024) {
        format!("{} MiB", bytes / (1024 * 1024))
    } else if bytes.is_multiple_of(1024) {
        format!("{} KiB", bytes / 1024)
    } else {
        format!("{bytes} bytes")
    }
}

/// The required and optional field names a tool's argument struct declares.
struct Required {
    required: &'static [&'static str],
    optional: &'static [&'static str],
}

impl Required {
    const fn new(required: &'static [&'static str], optional: &'static [&'static str]) -> Self {
        Self { required, optional }
    }
}

/// A handler with its own data directory, for the console path that does not speak HTTP.
fn console_server(label: &str) -> (super::DeviceServer, Config, TempDir) {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    let config = Config {
        install,
        data,
        port: 0,
        token_file: dir.join("token"),
        files_root,
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised: false,
        console_url: None,
        console_token_file: None,
        console_allow_plaintext: false,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };
    let server = super::DeviceServer::new(&config, terminal::Limits::default());
    (server, config, dir)
}

/// A device server for the restart tests: the supervision mark, and a hook that only counts.
fn restart_server(label: &str, supervised: bool) -> (super::DeviceServer, Arc<AtomicU64>, TempDir) {
    let dir = TempDir::new(label);
    let install = dir.join("install");
    let data = dir.join("data");
    let files_root = dir.join("workspace");
    for path in [&install, &data, &files_root] {
        fs::create_dir_all(path).expect("the fixture directory is creatable");
    }
    let config = Config {
        install,
        data,
        port: 0,
        token_file: dir.join("token"),
        files_root,
        files_shared_root: None,
        release_version: None,
        release_sha: None,
        release_channel: None,
        supervised,
        console_url: None,
        console_token_file: None,
        console_allow_plaintext: false,
        mesh_broker: None,
        mesh_relay: None,
        mesh_stun: None,
        mesh_broker_pin: None,
        mesh_broker_pin_next: None,
        mesh_broker_allow_insecure: false,
        entry: crate::entry::EntryConfig::default(),
    };
    let calls = Arc::new(AtomicU64::new(0));
    let recorder = Arc::clone(&calls);
    let server = super::DeviceServer::new(&config, terminal::Limits::default()).with_restart(
        Arc::new(move || {
            recorder.fetch_add(1, Ordering::SeqCst);
        }),
    );
    (server, calls, dir)
}

async fn host_restart(server: &super::DeviceServer, id: u64) -> Value {
    let txn = fixture_txn(server);
    server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": "host.restart", "arguments": { "txn": txn } }
            }),
            super::Caller::Owner,
        )
        .await
}

async fn console_call_with_trace(
    server: &super::DeviceServer,
    name: &str,
    arguments: Value,
    trace: &str,
) -> Value {
    server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
            super::Caller::Console {
                token_id: "tok-1",
                scopes: &["host.facts".to_owned()],
                allow_destructive: false,
                arrival: super::Arrival::Console,
                trace: Some(trace),
            },
        )
        .await
}

/// A device whose journal is open, so the call events can be read back.
fn journaled_server(label: &str) -> (super::DeviceServer, Config, Arc<summrise_bus::Bus>, TempDir) {
    let (server, config, dir) = console_server(label);
    let bus =
        Arc::new(summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"));
    (server.with_bus(Some(Arc::clone(&bus))), config, bus, dir)
}

async fn day_of(server: &super::DeviceServer, start: u64, end: u64) -> Value {
    let reply = tools_call(
        server,
        "journal.day",
        json!({ "day_start_ms": start, "day_end_ms": end }),
    )
    .await;
    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    serde_json::from_str(text_of(&reply)).expect("journal.day answers one JSON document")
}

/// Every event the journal holds so far, in order.
fn journal_of(bus: &summrise_bus::Bus) -> Vec<summrise_bus::Envelope> {
    let mut subscription = bus.subscribe(1).expect("the journal replays");
    let mut events = Vec::new();
    while let Some(event) = subscription.try_next() {
        events.push(event);
    }
    events
}

/// A device-scope transaction begun directly on the registry, for the tests that drive the
/// handler without a client. No audit pair is written: the test measures its own call.
fn fixture_txn(server: &super::DeviceServer) -> String {
    server
        .txns()
        .begin(
            summrise_core::Holder::install(),
            "test fixture work",
            None,
            None,
            crate::http::now_ms(),
        )
        .expect("the fixture begins a transaction")
        .id()
        .as_str()
        .to_owned()
}

/// A session-bound transaction begun directly on the registry, for the tests that drive the
/// handler as a **client credential**. Round 27 makes a client's work session-bound, so a
/// fixture that plays one begins inside a session it also creates; the pair is registered with
/// the install door, which is the door every fixture here already plays.
async fn fixture_session_txn(server: &super::DeviceServer) -> String {
    let session = server
        .terminal_registry()
        .create(
            summrise_core::Holder::install(),
            None,
            terminal::CreateTarget::Pty { shell: None },
            24,
            80,
        )
        .await
        .expect("a fixture session");
    server
        .txns()
        .begin(
            summrise_core::Holder::install(),
            "test fixture session work",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            crate::http::now_ms(),
        )
        .expect("the fixture begins a session-bound transaction")
        .id()
        .as_str()
        .to_owned()
}

async fn tools_call(server: &super::DeviceServer, name: &str, mut arguments: Value) -> Value {
    // The in-process fixture is a client too: a `Required` tool gets a working transaction of
    // the scope its arguments name, begun and ended directly on the registry (no extra audit
    // rows), so the test measures the call it asked for rather than the fixture's own pair.
    let mut txn = None;
    if summrise_core::registry::txn_policy(name) == Some(summrise_core::TxnPolicy::Required) {
        let session = summrise_core::registry::session_arg(name)
            .and_then(|argument| arguments.get(argument))
            .and_then(Value::as_str)
            .map(summrise_core::SessionRef::new);
        let opened = server
            .txns()
            .begin(
                summrise_core::Holder::install(),
                "test fixture work",
                session,
                None,
                crate::http::now_ms(),
            )
            .expect("the fixture begins a transaction");
        arguments["txn"] = json!(opened.id().as_str());
        txn = Some(opened.id().clone());
    }
    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            }),
            super::Caller::Owner,
        )
        .await;
    if let Some(txn) = txn {
        let _ = server.txns().end(
            &txn,
            &summrise_core::Holder::install(),
            summrise_core::TxnState::Committed,
            None,
            None,
            crate::http::now_ms(),
        );
    }
    reply
}

async fn server_with_plugin(
    label: &str,
) -> (
    super::DeviceServer,
    Config,
    TempDir,
    Arc<crate::plugins::test_support::ScriptedLauncher>,
    PathBuf,
) {
    let (server, config, dir) = console_server(label);
    let launcher = crate::plugins::test_support::ScriptedLauncher::hello();
    let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
    let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");
    (
        server.with_plugins(Arc::new(host)),
        config,
        dir,
        launcher,
        source,
    )
}

// ---- the gate: a machine call needs a working transaction --------------------------------

/// The audit row one call wrote, filtered by tool and half: a test must not mistake the
/// harness's own `txn.begin` pair for the call it is about.
fn audit_half<'a>(lines: &'a [Value], tool: &str, event: &str) -> &'a Value {
    if event == "end" {
        // An end line names no tool: it pairs with its begin by the audit's id.
        let begin = audit_half(lines, tool, "begin");
        return lines
            .iter()
            .find(|line| line["event"] == "end" && line["id"] == begin["id"])
            .unwrap_or_else(|| panic!("{tool}'s end line is in {lines:?}"));
    }
    lines
        .iter()
        .find(|line| line["tool"] == tool && line["event"] == event)
        .unwrap_or_else(|| panic!("{tool}'s {event} line is in {lines:?}"))
}

mod audit;
mod body;
mod browser_tests;
mod dispatch;
mod forward;
mod journal;
mod misc;
mod plugins;
mod registry;
mod runs_tests;
mod sessions;
mod state;
mod txn;
