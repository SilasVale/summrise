//! The MCP catalogue: registry tools, advertised schemas, and the argument parser.
//!
//! Extracted from `mcp.rs` (seam groups G20-G24): the `ServerHandler` impl, alias and registry
//! tool construction, the advertised catalogue, the input-schema transforms, and `ToolError` with
//! `parse`. The parent re-exports `ToolError` and `parse` (`crate::mcp::…` is unchanged) and keeps
//! the bindings `mcp::dispatch` and the tests import from `super`.

use std::sync::Arc;

use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    InitializeRequestParams, ListToolsResult, PaginatedRequestParams, ProtocolVersion,
    ServerCapabilities, ServerConfig, Tool, ToolAnnotations, ToolsCapability,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData as McpError, ServerHandler};
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};
use summrise_core::{registry, ClientAttribution, ToolDef, TxnPolicy, WORKING_TXN_ARG};

use super::{named_field, CallFailure, Caller, ClientHint, DeviceServer};

impl ServerHandler for DeviceServer {
    fn get_info(&self) -> ServerConfig {
        let mut tools_capability = ToolsCapability::default();
        // The registry is a compile-time table: the list cannot change while the process serves.
        tools_capability.list_changed = Some(false);

        let mut info = ServerConfig::default();
        // The negotiated initialize answer must name a revision that still has the
        // handshake; rmcp 3's default is the sessionless LATEST, so pin explicitly.
        info.protocol_version = ProtocolVersion::LATEST_WITH_INITIALIZE;
        info.instructions = Some(format!(
            "Summrise device: files inside the device's files root, its append-only memory, \
             terminal sessions (local PTY or SSH), a headless browser, reachability monitors, one-shot
             command runs with a short history, and plugins that add tools under their own namespace. \
             {}",
            super::SOP
        ));
        info.capabilities = ServerCapabilities::builder()
            .enable_tools_with(tools_capability)
            .build();
        let mut server_info = Implementation::default();
        server_info.name = "summrise-device".into();
        server_info.title = Some("Summrise Device".into());
        server_info.version = env!("CARGO_PKG_VERSION").into();
        info.server_info = server_info;
        info
    }

    /// Capture the connection's `clientInfo` at `initialize` (attribution only; never an
    /// identity or an access fact) and answer the ordinary negotiation.
    async fn initialize(
        &self,
        request: InitializeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<ServerConfig, McpError> {
        // A verified `X-Summrise-Client-*` header is display attribution only and wins over the
        // handshake's self-description when present; an absent/malformed header falls back to
        // today's `initialize.clientInfo`.
        let header_client = context
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|parts| ClientHint::from_headers(&parts.headers).attribution());
        let client = header_client.or_else(|| {
            ClientAttribution::sanitized(
                request.client_info.name.as_str(),
                Some(request.client_info.version.as_str()),
            )
        });
        self.set_session_client(client);
        // Access observations: this stateful `/mcp` session's captured clientInfo and presence
        // (display attribution only; the session's weak handle is how `connected` is derived).
        self.note_install_session(self.session_client(), crate::http::now_ms());
        // R6: initialize on `/mcp` is the AI reconnecting as the install holder: its detached
        // running tasks are attached again (the AI can resume them explicitly).
        super::operator::attach_holder_tasks(self, &summrise_core::Holder::install(), None);
        context.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        self.note_install_activity(self.session_client(), crate::http::now_ms());
        // `/mcp` authenticates the install token: its tools/list is filtered by the install
        // credential's profile (core default / full opt-in), never advertising `txn.*` or
        // `browser.cast`. The page bridge and every legacy door keep the whole registry.
        Ok(ListToolsResult::with_all_items(
            self.advertised_tools_for(Caller::Owner),
        ))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.as_ref().to_owned();
        let arguments = request.arguments.unwrap_or_default();
        self.note_install_activity(self.session_client(), crate::http::now_ms());
        // H2: the stateful `/mcp` door is the install-token AI door. Internal/operator-only
        // tools (`txn.*`, `browser.cast`, `plugins.add/remove/restart`) are never advertised here
        // and are refused before any call, task, transaction or audit side effect. Raw/page/legacy
        // doors keep the whole registry (the page still installs/stops plugins).
        let canonical = self.resolve_tool_name(&name);
        if crate::operator::access::AI_INTERNAL_TOOLS.contains(&canonical) {
            return Err(McpError::invalid_params(
                format!(
                    "{canonical}: this internal tool is not available to AI clients; use the advertised tools and the Task API, or the operator page for internal machinery"
                ),
                None,
            ));
        }
        // `_meta.summrise`: explicit task/plan_step binding (plus server-stamped client on raw
        // doors). A malformed shape is a protocol-level `-32602`; the task lookup and the plan
        // step range are decided by the call gate as tool-level refusals.
        let meta = match super::call_meta::parse_call_meta((context.meta.0).0.get("summrise")) {
            Ok(meta) => meta,
            Err(message) => return Err(McpError::invalid_params(message, None)),
        };
        // A7 hard contract: local `/mcp` is an AI door, so every `tools/call` requires the
        // verified `X-Summrise-Client-Id` and `X-Summrise-Client-Name` headers. Attribution on
        // this door is header-only; when a header is missing the call path refuses
        // `client_identity_required` before any side effect (no session/clientInfo/local-AI
        // fallback may stand in for the required identity). A caller-supplied
        // `_meta.summrise.client` is ignored (F5): attribution is never an access fact.
        let parts = context.extensions.get::<axum::http::request::Parts>();
        let hint = parts
            .map(|parts| ClientHint::from_headers(&parts.headers))
            .unwrap_or_default();
        let client = hint.attribution();
        // D10 stateful disconnect: every tool call of a stateful `/mcp` session carries a
        // cancellation control linked to the request token (an explicit cancel or the session
        // closing cancels the in-flight tool), and the session registry remembers the call's
        // control plus the connection handle, so a closed session or an abandoned request stream
        // cancels the call, cancels its pending approval and marks the task `ai_detached`.
        let mcp_session = parts
            .and_then(|parts| parts.headers.get("mcp-session-id"))
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        // R1/R3: the call's control is the one the request-wise stream registered when it was
        // created, keyed by this exact `(session, request id)`. A stream drop before this point
        // leaves a tombstone: `abandoned` is true and the call does not run. A sibling call's
        // stream or a `tools/list` stream drop never touches this control.
        let request_id = super::session_watch::request_key(&context.id);
        let (control, abandoned) = match &mcp_session {
            Some(sid) => {
                self.operator()
                    .calls
                    .request_begin(sid, &request_id, &self.session_handle())
            }
            None => (crate::remote::CallControl::new(u64::MAX), false),
        };
        if abandoned {
            return Ok(CallToolResult::error(vec![ContentBlock::text(
                "caller_disconnected: the request stream closed before the call began; the call did not run",
            )])
            .into());
        }
        // An explicit `notifications/cancelled` cancels the request token; it is the caller
        // cancelling this call (`caller_cancelled`), distinct from the request stream dropping
        // (`caller_disconnected`, handled by the watch stream).
        let bridge = {
            let control = control.clone();
            let request_ct = context.ct.clone();
            tokio::spawn(async move {
                request_ct.cancelled().await;
                control.cancel(crate::remote::CancelReason::CallerCancelled);
            })
        };
        if let Some(sid) = &mcp_session {
            self.operator()
                .calls
                .session_begin(sid, &self.session_handle(), &control);
        }
        let call_context = super::CallContext {
            meta,
            client,
            client_id: hint.id.clone(),
            session: Some(self.session_handle()),
            task_capture: None,
            enforce_contract: true,
        };
        let outcome = self
            .execute_call_with_context(
                &name,
                arguments,
                Caller::Owner,
                Some(control.clone()),
                call_context,
            )
            .await;
        bridge.abort();
        if let Some(sid) = &mcp_session {
            self.operator()
                .calls
                .request_end(sid, &request_id, &control);
        }
        match outcome {
            (Ok(result), _) => Ok(result.into()),
            (Err(CallFailure::Refused(message)), _) => {
                Ok(CallToolResult::error(vec![ContentBlock::text(message)]).into())
            }
            (Err(CallFailure::RefusedNamed(message, data)), _) => {
                let mut result = CallToolResult::error(vec![ContentBlock::text(message)]);
                result.structured_content = Some(data);
                Ok(result.into())
            }
            (Err(failure), _) => Err(failure.into_mcp_error()),
        }
    }
}

/// The registry tool a stable alias names, when it names exactly one.
///
/// `runs.exec` is advertised to harnesses as `runs_exec` as well, because a dot makes the
/// normalized model-facing name carry a hash. An exact registry name is never an alias
/// (`system.net_test` stays itself), and a flattened name two tools would share resolves to
/// neither: the caller's unknown-tool refusal is safer than a guess.
pub(super) fn alias_target(name: &str) -> Option<&'static str> {
    if registry::tool(name).is_some() {
        return None;
    }
    let mut found = None;
    for capability in registry::CAPABILITIES {
        for tool in capability.tools {
            if tool.name == name || tool.name.replace('.', "_") != name {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(tool.name);
        }
    }
    found
}

/// Every tool the registry declares, in registry order: the whole MCP surface.
pub(super) fn registry_tools() -> Vec<Tool> {
    registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|definition| {
            let mut tool = Tool::default();
            tool.name = definition.name.into();
            tool.description = Some(definition.description.into());
            tool.input_schema = Arc::new(
                input_schema(definition)
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
            );
            // **THE DESTRUCTIVE FLAG IS PART OF WHAT A CLIENT IS TOLD, NOT JUST WHAT IT IS
            // AUTHORIZED BY.** `authorize` reads `registry::is_destructive(name)` and refuses a
            // token that did not consent; a client reading `tools/list` sees the same tool with no
            // hint at all, so its first knowledge of the flag is a refusal. The MCP annotations
            // carry it: `destructiveHint` true for the tools that change the machine, and
            // `readOnlyHint` for the ones that cannot. A plugin's tools already do this
            // (`advertised_tools`), which is what made the gap visible.
            let mut annotations = ToolAnnotations::default();
            annotations.destructive_hint = Some(definition.destructive);
            annotations.read_only_hint = Some(!definition.destructive);
            tool.annotations = Some(annotations);
            tool
        })
        .collect()
}

impl DeviceServer {
    /// The catalogue: the registry's tools in registry order, then every running plugin's tools,
    /// sorted by namespace and then tool name (the host guarantees the order).
    ///
    /// A plugin that is not `Running` contributes nothing, so a crashed plugin's tools leave
    /// `tools/list` at once, as the spec's lifecycle says. Built-in tools keep the registry's schema;
    /// a plugin tool carries the schema and annotation hints the plugin advertised.
    pub(super) fn advertised_tools(&self) -> Vec<Tool> {
        let mut tools = registry_tools();
        for view in self.plugins.tools() {
            let mut tool = Tool::default();
            tool.name = view.name.into();
            tool.title = view.title;
            tool.description = view.description.map(Into::into);
            // A plugin tool is `Required` too (no registry policy row means the gate's default),
            // so its advertised schema names the override the gate accepts and strips.
            let mut plugin_schema = view.input_schema.as_object().cloned().unwrap_or_default();
            if let Some(properties) = plugin_schema
                .entry("properties")
                .or_insert_with(|| json!({}))
                .as_object_mut()
            {
                properties.insert(
                    WORKING_TXN_ARG.to_owned(),
                    json!({
                        "type": "string",
                        "description": TXN_ARG_DESCRIPTION
                    }),
                );
            }
            tool.input_schema = Arc::new(plugin_schema);
            let mut annotations = ToolAnnotations::default();
            annotations.read_only_hint = view.read_only;
            annotations.destructive_hint = view.destructive_hint;
            annotations.idempotent_hint = view.idempotent;
            annotations.open_world_hint = view.open_world;
            tool.annotations = Some(annotations);
            tools.push(tool);
        }
        tools
    }

    /// The destructive fact for one of a running plugin's tools, or `None` when no running plugin
    /// advertises it. `None` is a denial, exactly as it is for a name outside the registry.
    ///
    /// The plugin's annotations are hints, never an authorization: `destructiveHint` decides, and a
    /// tool that omits it is destructive by MCP's default. `readOnlyHint` is deliberately not
    /// consulted — a self-report must never lower the flag that asks for destructive consent.
    pub(super) fn plugin_tool_destructive(&self, name: &str) -> Option<bool> {
        self.plugins
            .tools()
            .into_iter()
            .find(|tool| tool.name == name)
            .map(|tool| tool.destructive_hint.unwrap_or(true))
    }
}

/// The input schema for one registry tool, as the wire advertises it.
///
/// Keyed by the registry's name and never by a list of its own: a tool the registry does not declare
/// is never asked for a schema, and a declared tool with no entry gets the empty object schema
/// rather than disappearing from the list.
pub(super) fn input_schema(definition: &ToolDef) -> Value {
    with_working_txn_arg(
        definition.name,
        (definition
            .schema
            .expect("every declared tool has a schema beside it"))(),
    )
}

/// The transaction override every `Required` tool's advertised schema names.
///
/// The gate reads `txn` from the arguments and strips it before the capability's parser, but the
/// schema said `additionalProperties: false` and never listed it: a client validating its own
/// arguments against the advertised schema would not learn that it may override inheritance. The
/// property is the surface's, not any capability's declaration, so it is added here — and it is
/// deliberately not `required`: an inherited transaction needs no argument.
///
/// **A CLIENT MUST PASS IT ON A CALL THAT NAMES NO SESSION (round 27).** The property is the one
/// sentence a client reads about this argument, so it says the rule: work is session-bound, a
/// session's transaction is inherited by the calls that name that session, and a call that names
/// none takes its id here.
///
/// The sentence is written once because it is served once per tool: it is the largest repeated
/// string in `tools/list`, so a copy per call site is both a context cost and a chance to drift.
const TXN_ARG_DESCRIPTION: &str = "The transaction this call rides, overriding the session's or caller's: working, of the right scope. A client credential's work is session-bound: begin it with txn.begin {session, purpose} in a terminal.create session and pass it on calls that name no session; a different named session is a mismatch. Console operator, panel and install door may ride a device-scope one.";

pub(super) fn with_working_txn_arg(name: &str, mut schema: Value) -> Value {
    if registry::txn_policy(name) != Some(TxnPolicy::Required) {
        return schema;
    }
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        properties.insert(
            WORKING_TXN_ARG.to_owned(),
            json!({
                "type": "string",
                "description": TXN_ARG_DESCRIPTION
            }),
        );
    }
    schema
}

#[derive(Debug)]
pub(crate) enum ToolError {
    Arguments(String),
    /// A `-32602` argument error that also carries stable structured facts in `error.data`
    /// (e.g. `{"code": "task_title_invalid"}` for a bad `task.begin.title`).
    ArgumentsNamed {
        message: String,
        data: Value,
    },
    Refused(String),
    /// A child process ran and returned a nonzero, timed-out or unavailable exit status. It keeps
    /// the client's tool-error envelope while the existing audit error kind records execution.
    ExecutedFailure {
        message: String,
        data: Value,
    },
    /// A typed refusal: the kind is a closed name the audit row and the live event both carry, so a
    /// reader groups a decline without parsing the sentence. The transaction gate uses it for
    /// `txn_required`/`txn_unknown`/…; a capability uses it for a rule of its own
    /// (`not_goal_writer`, `txn_already_open`, `txn_unknown` on a commit).
    Declined {
        kind: &'static str,
        message: String,
        /// Structured facts the refusal names, when the client needs them to act: a taken
        /// transaction slot names the open record (`{"txn", "purpose"}`), so a console that
        /// restarted can adopt or end it instead of being locked out by an id it cannot learn.
        data: Option<Value>,
    },
    Internal(String),
}

/// Parse a call's arguments, naming the argument schema rather than echoing a value.
///
/// **A REFUSAL THAT CANNOT NAME THE FIELD TEACHES THE CALLER NOTHING (the ninety-first list).** Measured
/// 2026-11-11 on the live console's own audit: **8 of 102 failures in 1,000 lines were the same mistake** —
/// `runs.exec`'s schema declares `timeout_ms`, the caller sent `timeoutMs`, and the answer was *"the arguments
/// do not match the tool's input schema"*. The refusal is correct and unhelpful: a client that invented a key
/// from the camelCase tools around it has no way to learn WHICH of six keys was wrong, so it retries the same
/// call. A sentence that names the schema is a sentence that says "one of these is wrong".
///
/// The field name is safe to name; the VALUE is not. `serde_json` writes three shapes that carry the key and
/// never a value — `unknown field \`X\`, expected one of …`, `missing field \`X\``, and
/// `invalid type: string, expected …` (which names the type, not the bytes) — and this rule KEEPS those three
/// and DROPS everything else, because a `DataError` on a nested type can quote a value (`invalid value: string
/// "SENTINELVALUE"`). The categories that are not about a field keep their sentence.
pub(crate) fn parse<T: DeserializeOwned>(
    arguments: Map<String, Value>,
    tool: &str,
) -> Result<T, ToolError> {
    serde_json::from_value(Value::Object(arguments)).map_err(|error| {
        let reason = match error.classify() {
            serde_json::error::Category::Data => {
                // `serde_json`'s message is the only place the key exists. Naming it is safe by
                // construction: every message this layer passes takes its key from the SCHEMA and its
                // (absent) value text from nowhere.
                let named = named_field(&error);
                match named {
                    Some(field) => format!("the argument `{field}` is not what this tool takes"),
                    // A `DataError` this rule cannot pin to a key may quote a value, so it falls back
                    // to the category sentence — the same words as before, and never a value.
                    None => "the arguments do not match the tool's input schema".to_owned(),
                }
            }
            serde_json::error::Category::Syntax => "the arguments are not valid JSON".to_owned(),
            serde_json::error::Category::Eof => "the arguments are incomplete JSON".to_owned(),
            serde_json::error::Category::Io => "the arguments could not be read".to_owned(),
        };
        ToolError::Arguments(format!("{tool}: {reason}"))
    })
}
