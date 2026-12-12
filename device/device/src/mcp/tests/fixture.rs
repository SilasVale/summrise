use super::super::*;
use super::helpers::*;

// The shared imports of the split suite: each re-export is the one place a group file gets a
// name from, so a group never reaches into a sibling's private scope.
pub(super) use axum::body::Body;
pub(super) use axum::http::{header, Request, StatusCode};
pub(super) use base64::Engine as _;
pub(super) use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
pub(super) use serde_json::{json, Value};
pub(super) use std::fs;
pub(super) use std::path::PathBuf;
pub(super) use std::sync::atomic::{AtomicU64, Ordering};
pub(super) use std::sync::Arc;
pub(super) use summrise_core::{TxnState, CAPABILITIES};
pub(super) use tokio::net::TcpListener;
pub(super) use tower::ServiceExt;

// The PTY tests are Unix (or Linux) only, and they are the only users of these on Windows.
#[cfg(unix)]
pub(super) use std::time::{Duration, Instant};

pub(super) use crate::capabilities::browser;
pub(super) use crate::capabilities::forward::ForwardState;
pub(super) use crate::capabilities::terminal;
pub(super) use crate::config::Config;
pub(super) use crate::store::Store;
pub(super) use crate::test_support::TempDir;

pub(super) const TOKEN: [u8; 32] = [0x6b; 32];

pub(super) fn token_hex() -> String {
    TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(super) struct Device {
    pub(super) mcp_url: String,
    pub(super) config: Config,
    pub(super) browser: Arc<browser::BrowserRegistry>,
    pub(super) _dir: TempDir,
    pub(super) _server: tokio::task::JoinHandle<()>,
}

pub(super) async fn start(label: &str) -> Device {
    start_with_limits(label, terminal::Limits::default()).await
}

pub(super) async fn start_with_shared(label: &str) -> Device {
    start_with_limits_and_shared(label, terminal::Limits::default(), true).await
}

pub(super) async fn start_with_limits(label: &str, limits: terminal::Limits) -> Device {
    start_with_limits_and_shared(label, limits, false).await
}

pub(super) async fn start_with_limits_and_shared(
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

pub(super) struct Client {
    pub(super) http: reqwest::Client,
    pub(super) url: String,
    pub(super) token: Option<String>,
    pub(super) session: Option<String>,
    pub(super) protocol_version: Option<String>,
    pub(super) next_id: u64,
    /// The session-bound transactions this client has begun, by session id.
    pub(super) session_txns: std::collections::HashMap<String, String>,
    /// The device-scope transaction this client has begun, when it needed one.
    pub(super) device_txn: Option<String>,
}

impl Client {
    pub(super) fn with_token(device: &Device, token: Option<String>) -> Client {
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

    pub(super) fn authorized(device: &Device) -> Client {
        Client::with_token(device, Some(token_hex()))
    }

    pub(super) async fn try_post(&self, body: Value) -> reqwest::Result<reqwest::Response> {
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

    pub(super) async fn post(&self, body: Value) -> reqwest::Response {
        self.try_post(body).await.expect("the MCP server answers")
    }

    pub(super) async fn initialize(&mut self) -> Value {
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

    pub(super) async fn request(&mut self, method: &str, params: Value) -> reqwest::Response {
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
    pub(super) async fn call(&mut self, name: &str, mut arguments: Value) -> Value {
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
    pub(super) async fn call_raw(&mut self, name: &str, arguments: Value) -> Value {
        let response = self
            .request(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        assert_eq!(response.status(), 200, "a tool call is answered");
        message_json(response).await
    }

    pub(super) fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

pub(super) fn grant_for(tools: &[&str]) -> summrise_core::grant::Grant {
    summrise_core::grant::Grant {
        device_id: "ab".repeat(32),
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
        allow_destructive: false,
        nonce: String::new(),
        grant_epoch: 0,
    }
}

pub(super) fn door_callers<'a>(
    grant: &'a summrise_core::grant::Grant,
    scopes: &'a [String],
) -> [(&'static str, Caller<'a>, &'static str, Option<&'static str>); 4] {
    [
        ("owner", Caller::Owner, "loopback", None),
        (
            "grant-console",
            Caller::Granted {
                grant,
                arrival: Arrival::Console,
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
                arrival: Arrival::Mesh,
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
                arrival: Arrival::Console,
                trace: Some("console-token-1"),
            },
            "console",
            Some("console-token-1"),
        ),
    ]
}

pub(super) async fn call_as(
    server: &DeviceServer,
    caller: Caller<'_>,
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

pub(super) struct Required {
    pub(super) required: &'static [&'static str],
    pub(super) optional: &'static [&'static str],
}

impl Required {
    pub(super) const fn new(
        required: &'static [&'static str],
        optional: &'static [&'static str],
    ) -> Self {
        Self { required, optional }
    }
}

pub(super) fn console_server(label: &str) -> (DeviceServer, Config, TempDir) {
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
    let server = DeviceServer::new(&config, terminal::Limits::default());
    (server, config, dir)
}

pub(super) fn restart_server(
    label: &str,
    supervised: bool,
) -> (DeviceServer, Arc<AtomicU64>, TempDir) {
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
    let server =
        DeviceServer::new(&config, terminal::Limits::default()).with_restart(Arc::new(move || {
            recorder.fetch_add(1, Ordering::SeqCst);
        }));
    (server, calls, dir)
}

pub(super) async fn host_restart(server: &DeviceServer, id: u64) -> Value {
    let txn = fixture_txn(server);
    server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": "host.restart", "arguments": { "txn": txn } }
            }),
            Caller::Owner,
        )
        .await
}

pub(super) async fn console_call_with_trace(
    server: &DeviceServer,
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
            Caller::Console {
                token_id: "tok-1",
                scopes: &["host.facts".to_owned()],
                allow_destructive: false,
                arrival: Arrival::Console,
                trace: Some(trace),
            },
        )
        .await
}

pub(super) fn journaled_server(
    label: &str,
) -> (DeviceServer, Config, Arc<summrise_bus::Bus>, TempDir) {
    let (server, config, dir) = console_server(label);
    let bus =
        Arc::new(summrise_bus::Bus::open(config.data.join("journal")).expect("the journal opens"));
    (server.with_bus(Some(Arc::clone(&bus))), config, bus, dir)
}

pub(super) fn fixture_txn(server: &DeviceServer) -> String {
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

pub(super) async fn fixture_session_txn(server: &DeviceServer) -> String {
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

pub(super) async fn server_with_plugin(
    label: &str,
) -> (
    DeviceServer,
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
