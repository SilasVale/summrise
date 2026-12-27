use super::server::*;
use super::*;

#[allow(dead_code)]
pub(crate) struct Client {
    pub(crate) http: reqwest::Client,
    pub(crate) url: String,
    pub(crate) token: Option<String>,
    pub(crate) session: Option<String>,
    pub(crate) protocol_version: Option<String>,
    pub(crate) next_id: u64,
    /// The session-bound transactions this client has begun, by session id.
    pub(crate) session_txns: std::collections::HashMap<String, String>,
    /// The device-scope transaction this client has begun, when it needed one.
    pub(crate) device_txn: Option<String>,
    /// Extra request headers sent on every call (the `X-Summrise-Client-*` attribution tests).
    pub(crate) extra_headers: Vec<(String, String)>,
    /// Whether `call`/`call_raw` satisfy the hard AI-door task contract by beginning a task
    /// through the real door before the first non-ambient call (or on a `task_required` answer,
    /// e.g. after an operator ended the current task). Contract tests turn this off to observe the
    /// refusal itself.
    pub(crate) auto_task: bool,
    /// The task id the fixture knows to be this connection's current task (from its own
    /// `task.begin`/`task.end` calls), so it does not begin a second one while one is current.
    pub(crate) current_task: Option<String>,
}

/// The default identity headers the shared fixture sends: the R3 hard contract requires them on
/// every `/mcp` tools/call, and attribution tests replace or drop them explicitly.
pub(crate) const FIXTURE_CLIENT_ID: &str = "test-client";
pub(crate) const FIXTURE_CLIENT_NAME: &str = "device-test";
pub(crate) const FIXTURE_CLIENT_VERSION: &str = "0.1.0";
impl Client {
    pub(crate) fn with_token(device: &Device, token: Option<String>) -> Client {
        Client {
            http: reqwest::Client::new(),
            url: device.mcp_url.clone(),
            token,
            session: None,
            protocol_version: None,
            next_id: 1,
            session_txns: std::collections::HashMap::new(),
            device_txn: None,
            extra_headers: vec![
                (
                    "X-Summrise-Client-Id".to_owned(),
                    FIXTURE_CLIENT_ID.to_owned(),
                ),
                (
                    "X-Summrise-Client-Name".to_owned(),
                    FIXTURE_CLIENT_NAME.to_owned(),
                ),
                (
                    "X-Summrise-Client-Version".to_owned(),
                    FIXTURE_CLIENT_VERSION.to_owned(),
                ),
            ],
            auto_task: true,
            current_task: None,
        }
    }

    /// Send `name: value` on every request after this call (chainable), replacing any earlier
    /// value for the same header name (case-insensitive).
    pub(crate) fn with_header(mut self, name: &str, value: &str) -> Self {
        self.extra_headers
            .retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        self.extra_headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Stop sending the named header (chainable).
    pub(crate) fn without_header(mut self, name: &str) -> Self {
        self.extra_headers
            .retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        self
    }

    /// Send no `X-Summrise-Client-*` identity headers (chainable): the hard-contract refusal and
    /// the legacy clientInfo observation tests use this.
    pub(crate) fn without_identity(mut self) -> Self {
        for name in [
            "X-Summrise-Client-Id",
            "X-Summrise-Client-Name",
            "X-Summrise-Client-Version",
        ] {
            self.extra_headers
                .retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
        }
        self
    }

    /// Do not begin a fixture task automatically when a call answers `task_required` (chainable).
    /// R3 contract tests use this to observe `task_required`; ordinary stateful tests keep the
    /// default so they exercise the task contract through the real `/mcp` door.
    pub(crate) fn with_manual_task(mut self) -> Self {
        self.auto_task = false;
        self
    }

    pub(crate) fn authorized(device: &Device) -> Client {
        Client::with_token(device, Some(token_hex()))
    }

    pub(crate) async fn try_post(&self, body: Value) -> reqwest::Result<reqwest::Response> {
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
        for (name, value) in &self.extra_headers {
            request = request.header(name, value);
        }
        request.send().await
    }

    pub(crate) async fn post(&self, body: Value) -> reqwest::Response {
        self.try_post(body).await.expect("the MCP server answers")
    }

    pub(crate) async fn initialize(&mut self) -> Value {
        self.initialize_with_client_info(json!({ "name": "device-test", "version": "0.1.0" }))
            .await
    }

    /// `initialize` with an explicit `clientInfo` object. The tests use a blank name to model a
    /// connection whose handshake captured no attribution, so the request-level fallback and the
    /// local-AI fallback can be exercised without changing the handshake shape.
    pub(crate) async fn initialize_with_client_info(&mut self, client_info: Value) -> Value {
        let id = self.take_id();
        let response = self
            .post(json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": client_info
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

    pub(crate) async fn request(&mut self, method: &str, params: Value) -> reqwest::Response {
        let id = self.take_id();
        self.post(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await
    }

    pub(crate) fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}
pub(crate) fn grant_for(tools: &[&str]) -> summrise_core::grant::Grant {
    summrise_core::grant::Grant {
        device_id: "ab".repeat(32),
        tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
        expires_at_ms: (crate::http::now_ms() + 60_000) as u64,
        allow_destructive: false,
        nonce: String::new(),
        grant_epoch: 0,
    }
}
pub(crate) fn door_callers<'a>(
    grant: &'a summrise_core::grant::Grant,
    scopes: &'a [String],
) -> [(&'static str, Caller<'a>, &'static str, Option<&'static str>); 3] {
    [
        ("owner", Caller::Owner, "loopback", None),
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
            "token-mesh",
            Caller::Console {
                token_id: "tok-1",
                scopes,
                allow_destructive: false,
                arrival: Arrival::Mesh,
                trace: Some("token-mesh-1"),
            },
            "mesh",
            Some("token-mesh-1"),
        ),
    ]
}
pub(crate) async fn call_as(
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
pub(crate) async fn console_call_with_trace(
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
                arrival: Arrival::Mesh,
                trace: Some(trace),
            },
        )
        .await
}
