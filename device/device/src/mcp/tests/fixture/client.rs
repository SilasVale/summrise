use super::server::*;
use super::*;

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
}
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
        }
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
        request.send().await
    }

    pub(crate) async fn post(&self, body: Value) -> reqwest::Response {
        self.try_post(body).await.expect("the MCP server answers")
    }

    pub(crate) async fn initialize(&mut self) -> Value {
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

    /// One tool call as a client that follows the transaction contract.
    ///
    /// A `Required` tool gets a working transaction of the scope its arguments name: a
    /// session-bound one for a call that names a session, a device-scope one for a call that
    /// names none. The transaction is begun through the tool surface the first time it is
    /// needed, so the audit holds its `txn.begin` row, and its id is passed explicitly.
    pub(crate) async fn call(&mut self, name: &str, mut arguments: Value) -> Value {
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
    pub(crate) async fn call_raw(&mut self, name: &str, arguments: Value) -> Value {
        let response = self
            .request(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        assert_eq!(response.status(), 200, "a tool call is answered");
        message_json(response).await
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
pub(crate) struct Required {
    pub(crate) required: &'static [&'static str],
    pub(crate) optional: &'static [&'static str],
}
impl Required {
    pub(crate) const fn new(
        required: &'static [&'static str],
        optional: &'static [&'static str],
    ) -> Self {
        Self { required, optional }
    }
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
                arrival: Arrival::Console,
                trace: Some(trace),
            },
        )
        .await
}
pub(crate) fn fixture_txn(server: &DeviceServer) -> String {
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
pub(crate) async fn fixture_session_txn(server: &DeviceServer) -> String {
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
