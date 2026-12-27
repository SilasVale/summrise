//! The JSON-RPC frame router, extracted from `mcp.rs` (seam group G14).
//!
//! Every door that carries one tool call lands here: `dispatch`/`handle`/
//! `handle_acknowledged` parse and route the frame, then hand the call to
//! `call::execute_call` for the one policy pass.
//! This is an inherent `impl DeviceServer` block, so the methods keep their
//! `crate::mcp::DeviceServer` paths; nothing here is re-exported under a new name.

use rmcp::model::{CallToolResult, ContentBlock, ErrorCode};
use serde_json::{json, Value};
use summrise_core::task::{FLEET_TOKEN_CLIENT_NAME, LOCAL_AI_CLIENT_NAME};
use summrise_core::{ClientAttribution, Holder, HolderKind};

use super::{
    jsonrpc_error, jsonrpc_result, parse_call_meta, Answer, Arrival, Call, CallContext,
    CallFailure, Caller, ClientHint, DeviceServer, TaskCapture,
};
use crate::mcp::call_failure::jsonrpc_error_data;
use crate::remote::CallControl;

impl DeviceServer {
    /// One tool call, after the door has parsed whatever carried it.
    ///
    /// The MCP door turns `tools/call` into this, the console channel turns its frame into this,
    /// and the mesh turns its admitted request into this. Everything after is the same: policy,
    /// the journal pair, the capability or plugin, and the answer.
    #[cfg(test)]
    pub(crate) async fn dispatch(&self, call: Call<'_>) -> Answer {
        self.dispatch_controlled(call, None).await
    }

    /// [`DeviceServer::dispatch`] with a target-side deadline/cancel control (O10). The local
    /// doors pass `None`; the mesh answer path passes the control it computed from the frame.
    #[allow(dead_code)]
    pub(crate) async fn dispatch_controlled(
        &self,
        call: Call<'_>,
        control: Option<CallControl>,
    ) -> Answer {
        let client = raw_client(call.caller);
        let context = CallContext {
            meta: Default::default(),
            client,
            client_id: None,
            session: None,
            task_capture: None,
            enforce_contract: false,
        };
        let (outcome, journal_seq) = self
            .execute_call_with_context(call.tool, call.arguments, call.caller, control, context)
            .await;
        Answer {
            outcome,
            journal_seq,
        }
    }

    pub(crate) async fn handle(&self, request: &Value, caller: Caller<'_>) -> Value {
        self.handle_acknowledged(request, caller).await.0
    }

    /// [`DeviceServer::handle`] with a target-side deadline/cancel control (O10).
    pub(crate) async fn handle_controlled(
        &self,
        request: &Value,
        caller: Caller<'_>,
        control: Option<CallControl>,
    ) -> Value {
        self.handle_acknowledged_controlled_with(request, caller, control, None)
            .await
            .0
    }

    /// [`handle_controlled`] with a [`TaskCapture`] the call path fills with the task it actually
    /// resolved (explicit, inherited, auto-created or `task.begin`'s minted task). Used by the
    /// group target hook so its authoritative row names `task_id` without a second task lookup.
    pub(crate) async fn handle_controlled_capturing(
        &self,
        request: &Value,
        caller: Caller<'_>,
        control: Option<CallControl>,
        capture: TaskCapture,
    ) -> Value {
        self.handle_acknowledged_controlled_with(request, caller, control, Some(capture))
            .await
            .0
    }

    pub(crate) async fn handle_acknowledged(
        &self,
        request: &Value,
        caller: Caller<'_>,
    ) -> (Value, Option<u64>) {
        self.handle_acknowledged_controlled(request, caller, None)
            .await
    }

    pub(crate) async fn handle_acknowledged_controlled(
        &self,
        request: &Value,
        caller: Caller<'_>,
        control: Option<CallControl>,
    ) -> (Value, Option<u64>) {
        self.handle_acknowledged_controlled_with(request, caller, control, None)
            .await
    }

    /// The one raw JSON-RPC handler with the optional task capture the target hook passes.
    pub(crate) async fn handle_acknowledged_controlled_with(
        &self,
        request: &Value,
        caller: Caller<'_>,
        control: Option<CallControl>,
        task_capture: Option<TaskCapture>,
    ) -> (Value, Option<u64>) {
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str);
        let Some(method) = method else {
            return (
                jsonrpc_error(id, ErrorCode::INVALID_REQUEST.0, "invalid request"),
                None,
            );
        };
        // Boot-scoped Access observations: a fleet-token caller reaching this device counts as
        // recent `/mcp/all` holder activity (stateless; the only presence signal there is).
        self.note_fleet_caller(caller, crate::http::now_ms());

        match method {
            "initialize" => (
                jsonrpc_result(
                    id,
                    json!({
                        "protocolVersion": "2025-06-18",
                        "capabilities": { "tools": { "listChanged": false } },
                        "serverInfo": {
                            "name": "summrise-device",
                            "version": env!("CARGO_PKG_VERSION"),
                        },
                    }),
                ),
                None,
            ),
            "ping" => (jsonrpc_result(id, json!({})), None),
            "tools/list" => (
                jsonrpc_result(id, json!({ "tools": self.advertised_tools_for(caller) })),
                None,
            ),
            "tools/call" => {
                let params = request.get("params");
                let name = params
                    .and_then(|params| params.get("name"))
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty());
                let Some(name) = name else {
                    return (
                        jsonrpc_error(
                            id,
                            ErrorCode::INVALID_PARAMS.0,
                            "invalid params: tools/call requires params.name",
                        ),
                        None,
                    );
                };
                let arguments = params
                    .and_then(|params| params.get("arguments"))
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                // `params._meta` on every raw JSON-RPC door: a non-object `_meta` is `-32602`;
                // `_meta.summrise` parses through the one shared parser (unknown keys, wrong
                // types → `-32602` naming the field, never echoing a value).
                let summrise_meta = match params.and_then(|params| params.get("_meta")) {
                    None | Some(Value::Null) => None,
                    Some(Value::Object(meta)) => meta.get("summrise"),
                    Some(_) => {
                        return (
                            jsonrpc_error(
                                id,
                                ErrorCode::INVALID_PARAMS.0,
                                "invalid params: params._meta must be an object",
                            ),
                            None,
                        );
                    }
                };
                let meta = match parse_call_meta(summrise_meta) {
                    Ok(meta) => meta,
                    Err(message) => {
                        return (
                            jsonrpc_error(
                                id,
                                ErrorCode::INVALID_PARAMS.0,
                                &format!("invalid params: {message}"),
                            ),
                            None,
                        );
                    }
                };
                // F5: a caller-supplied `_meta.summrise.client` is never trusted on a raw door;
                // attribution comes only from the verified door (see [`raw_client`]). The parsed
                // claim stays ignored so a raw client cannot label itself `本机 AI` or another
                // client's name.
                //
                // The gateway-stamped client hint is different: it is captured from the
                // `X-Summrise-Client-*` HTTP headers on the AI door and stamped into the
                // forwarded request after a gateway strips any client-supplied copy. It is read
                // only for a mesh admission (a gateway forward / direct target call), never from
                // the client payload, and it is display attribution plus fleet-token task-holder
                // scoping — never authorization.
                let hint = if caller.arrival() == Arrival::Mesh {
                    ClientHint::from_request(request)
                } else {
                    None
                };
                // The hard contract (A7) is enforced only for a mesh-arriving call whose gateway
                // stamped the `tools/call` with `"contract": true` (local `/mcp` enforces in the
                // registry itself). Raw `Owner`/`Grant`/legacy mesh calls without the marker stay
                // exempt. On an enforced door attribution is the verified header hint only: no
                // session/clientInfo/fallback may stand in for the required identity headers.
                let enforce_contract = hint.as_ref().is_some_and(ClientHint::is_contract);
                let client = if enforce_contract {
                    hint.as_ref().and_then(ClientHint::attribution)
                } else {
                    hint.as_ref()
                        .and_then(ClientHint::attribution)
                        .or_else(|| raw_client(caller))
                };
                let client_id = hint.and_then(|hint| hint.id);
                let context = CallContext {
                    meta,
                    client,
                    client_id,
                    session: None,
                    task_capture,
                    enforce_contract,
                };
                let (outcome, journal_seq) = self
                    .execute_call_with_context(name, arguments, caller, control, context)
                    .await;
                let response = match outcome {
                    Ok(result) => match serde_json::to_value(&result) {
                        Ok(result) => jsonrpc_result(id, result),
                        Err(error) => jsonrpc_error(
                            id,
                            ErrorCode::INTERNAL_ERROR.0,
                            &format!("the tool result could not be serialized: {error}"),
                        ),
                    },
                    // A `-32602` argument error that names a stable code carries it in
                    // JSON-RPC `error.data` beside the sentence.
                    Err(CallFailure::ArgumentsNamed(message, data)) => {
                        jsonrpc_error_data(id, ErrorCode::INVALID_PARAMS.0, &message, data)
                    }
                    // A capability refusal is MCP's tool-level error, not a protocol failure.
                    // A refusal that names facts carries them in `structuredContent`, beside the
                    // sentence a person reads.
                    Err(CallFailure::Refused(message)) => {
                        let result = CallToolResult::error(vec![ContentBlock::text(message)]);
                        match serde_json::to_value(&result) {
                            Ok(result) => jsonrpc_result(id, result),
                            Err(error) => jsonrpc_error(
                                id,
                                ErrorCode::INTERNAL_ERROR.0,
                                &format!("the tool refusal could not be serialized: {error}"),
                            ),
                        }
                    }
                    Err(CallFailure::RefusedNamed(message, data)) => {
                        let mut result = CallToolResult::error(vec![ContentBlock::text(message)]);
                        result.structured_content = Some(data);
                        match serde_json::to_value(&result) {
                            Ok(result) => jsonrpc_result(id, result),
                            Err(error) => jsonrpc_error(
                                id,
                                ErrorCode::INTERNAL_ERROR.0,
                                &format!("the tool refusal could not be serialized: {error}"),
                            ),
                        }
                    }
                    Err(failure) => jsonrpc_error(id, failure.code(), failure.message()),
                };
                (response, journal_seq)
            }
            _ => (
                jsonrpc_error(
                    id,
                    ErrorCode::METHOD_NOT_FOUND.0,
                    &format!("method not found: {method}"),
                ),
                None,
            ),
        }
    }
}

/// The client attribution a raw (stateless) JSON-RPC door carries, derived ONLY from the
/// verified door that admitted the call — never from the request payload:
///
/// * the local install token (`Caller::Owner`) is this machine's AI client → `本机 AI`;
/// * a hostless fleet token (`HolderKind::Token` with an authenticated caller device) →
///   `fleet token` (the verified credential fallback; no `clientInfo` exists on `/mcp/all`);
/// * every legacy door (`Granted`, `Principal`, `Console` tokens/operator, direct page grants)
///   carries no AI client attribution at all — never mislabeled `本机 AI`.
///
/// A caller-supplied `_meta.summrise.client` is ignored; the gateway is the only party that
/// could stamp attribution, and `/mcp/all` stateless calls carry the verified credential's
/// fallback name instead of trusting anything the AI sent.
fn raw_client(caller: Caller<'_>) -> Option<ClientAttribution> {
    let fleet_token =
        |holder: &Holder| holder.kind == HolderKind::Token && holder.caller_device_id().is_some();
    match caller {
        Caller::Owner => Some(ClientAttribution::fallback(LOCAL_AI_CLIENT_NAME)),
        Caller::Panel => None,
        Caller::Granted { .. } | Caller::Principal { .. } => None,
        Caller::Console { .. } => {
            let holder = caller.holder();
            if fleet_token(&holder) {
                Some(ClientAttribution::fallback(FLEET_TOKEN_CLIENT_NAME))
            } else {
                None
            }
        }
        Caller::Direct { holder, .. } => {
            if fleet_token(holder) {
                Some(ClientAttribution::fallback(FLEET_TOKEN_CLIENT_NAME))
            } else {
                None
            }
        }
    }
}
