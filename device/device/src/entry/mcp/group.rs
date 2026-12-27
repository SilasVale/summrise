//! The group host's MCP hook: one member's page call or local `/mcp/all` forward, routed by the
//! group host to the target machine.
//!
//! Two authorities share this seam and never convert into each other:
//!
//! - **Page remote call** (`page == true`, `GroupOp::Mcp` from a member's `/api/group/mcp`): the
//!   authenticated mesh peer is the authority. The host is the only resolver: it resolves the
//!   target inside the group (wire id or unique name; unknown/non-member/revoked collapse to one
//!   `unknown_device`), mints a 60 s **exact-tool** child grant with destructive consent, and
//!   forwards the JSON-RPC request through the same [`forward_grant_with`] path the token doors
//!   use. No bearer or token exists on this path; the host audit row is `caller: console`,
//!   `token_id` absent, `actor: group:<caller wire>`, with the target's own begin/end pair joined
//!   by the shared trace.
//! - **AI-client `/mcp/all` forward** (`page == false`, the member gateway's `GroupOp::Mcp`):
//!   the fleet token is the authority and is validated by the host's existing aggregate handler,
//!   which is invoked in-process with a reconstructed HTTP request. The gateway's mesh identity
//!   is never an authorization input; token families, scope, target selection, anti-oracle and
//!   audit are the aggregate's own, and the host audit row carries `actor: gateway:<gateway wire>`.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};
use summrise_protocol::Role;

use crate::group::hook::{GroupMcpCall, GroupMcpFuture, GroupMcpHook};
use crate::group::proto::GroupError;
use crate::group::store::GroupStore;

use super::aggregate;
use super::audit::Caller;
use super::control::{Resolution, TokenFacts};
use super::forward::{
    check_issued_route, forward_grant_with, record_denied, record_directory, GrantCall,
};
use super::state::McpState;

/// The largest answer/body the hook will read back from an in-process handler (the MCP doors'
/// own 8 MiB bound).
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// The production group-MCP hook: the hub's MCP state (control, audit, dialer, self executor,
/// directory) plus a shared handle to the group store for membership resolution.
pub(crate) struct GroupMcpHookImpl {
    state: McpState,
    store: Arc<GroupStore>,
}

impl GroupMcpHookImpl {
    pub(crate) fn new(state: McpState, store: Arc<GroupStore>) -> Self {
        GroupMcpHookImpl { state, store }
    }

    /// One page remote call: member authority, exact-tool 60 s grant, anti-oracle target
    /// resolution, one shared forward path.
    async fn page_call(&self, call: GroupMcpCall) -> Result<Value, GroupError> {
        let Some(control) = self.state.control.as_deref() else {
            return Err(self
                .refuse(None, 503, "control_unavailable", None, &call)
                .await);
        };
        let request = call.request.clone();
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        if params.pointer("/arguments/device").is_some() {
            void_denied(&self.state, &call, None, "device_in_wrapper", None);
            return Err(GroupError::new(
                "device_in_wrapper",
                "name the target only in device_id; params.arguments.device is refused",
            ));
        }
        let now = self.state.now_ms();
        let (tool, grant_tools, allow_destructive) = match method.as_str() {
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                if name.is_empty() {
                    return Ok(jsonrpc_error(&id, -32602, "params.name is required"));
                }
                if summrise_core::registry::tool(name).is_none() {
                    record_denied(
                        self.state.sink.as_ref(),
                        None,
                        400,
                        "unknown_tool",
                        Some(name),
                        None,
                        Some(Caller::Console),
                        Some(&format!("group:{}", call.caller_peer_id)),
                    );
                    return Ok(jsonrpc_error(
                        &id,
                        -32601,
                        "this tool is not available through group page calls",
                    ));
                }
                (Some(name.to_owned()), vec![name.to_owned()], true)
            }
            "tools/list" => (None, vec!["state.get".to_owned()], false),
            _ => {
                return Ok(jsonrpc_error(
                    &id,
                    -32601,
                    "group page calls support tools/call and tools/list",
                ));
            }
        };
        let Some(device) = call.device.clone() else {
            void_denied(&self.state, &call, None, "invalid_request", tool.as_deref());
            return Err(GroupError::new(
                "invalid_request",
                "a page MCP call requires `device`",
            ));
        };
        // The member set is the authority scope: a target outside it is the same closed
        // `unknown_device` as an unknown id (anti-oracle), never "out of scope".
        let member_ids: Vec<String> = self.store.members().into_iter().map(|(id, _)| id).collect();
        let facts = TokenFacts {
            id: "group-page".to_owned(),
            fleet: true,
            device_ids: Some(member_ids),
            device_id: String::new(),
            tools: grant_tools,
            allow_destructive,
            workspace_hex: self.state.workspace_hex.to_string(),
            grant_epoch: 0,
            expires_at_ms: None,
            role: Role::Operator,
        };
        let target = match control.resolve(&facts, &device, now) {
            Resolution::Resolved(target) => target,
            Resolution::Unknown | Resolution::OutOfScope | Resolution::Revoked => {
                return Err(self
                    .refuse(None, 404, "unknown_device", tool.as_deref(), &call)
                    .await);
            }
            Resolution::Ambiguous(_) | Resolution::AmbiguousService(_) => {
                return Err(self
                    .refuse(None, 403, "ambiguous_device", tool.as_deref(), &call)
                    .await);
            }
            Resolution::PolicyDenied { .. } => {
                return Err(self
                    .refuse(None, 403, "workspace_policy_denied", tool.as_deref(), &call)
                    .await);
            }
        };
        let prepared = match control.prepare(&facts, &target, now).await {
            Ok(prepared) => prepared,
            Err(_) => {
                return Err(self
                    .refuse(
                        Some(&target.wire_id),
                        503,
                        "unavailable",
                        tool.as_deref(),
                        &call,
                    )
                    .await);
            }
        };
        if let Some(route) = prepared.route.as_ref() {
            if check_issued_route(&self.state, &prepared.target, route, now).is_err() {
                return Err(self
                    .refuse(
                        Some(&target.wire_id),
                        502,
                        "bad_gateway",
                        tool.as_deref(),
                        &call,
                    )
                    .await);
            }
            record_directory(&self.state, route);
        }
        let actor = format!("group:{}", call.caller_peer_id);
        let forward = GrantCall {
            target: &prepared.target,
            route_id: crate::entry::routes::RouteId::GROUP_MCP_CALL,
            grant: &prepared.grant,
            grant_subkey: prepared.grant_subkey.as_ref(),
            route: prepared.route.as_ref(),
            mcp: request,
            caller: Caller::Console,
            token_id: None,
            tool: tool.as_deref(),
            actor: Some(actor.as_str()),
        };
        let response = forward_grant_with(&self.state, forward, Ok).await;
        response_to_result(response).await
    }

    /// One AI-client `/mcp/all` forward: run the host's aggregate handler in-process over a
    /// reconstructed request so token validation, scope, target selection, child grant and audit
    /// stay exactly the aggregate door's own.
    async fn gateway_call(&self, call: GroupMcpCall) -> Result<Value, GroupError> {
        let Some(token) = call.fleet_token.as_deref() else {
            return Err(self.refuse(None, 400, "invalid_request", None, &call).await);
        };
        // The local `/mcp/all` gateway could not pass HTTP headers through the group op, so it
        // stamped the accepted client hint into the forwarded request. Lift it into the
        // reconstructed request's `X-Summrise-Client-*` headers and strip it from the body, so the
        // aggregate handler parses it exactly like a direct HTTP door and a raw client cannot
        // smuggle the member into the target request.
        let hint = crate::mcp::ClientHint::from_request(&call.request);
        let mut request_body = call.request.clone();
        crate::mcp::ClientHint::strip(&mut request_body);
        let body = match serde_json::to_vec(&request_body) {
            Ok(body) => body,
            Err(_) => {
                return Err(self.refuse(None, 400, "invalid_request", None, &call).await);
            }
        };
        let mut builder = Request::builder()
            .method("POST")
            .uri("/mcp/all")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {token}"));
        if let Some(hint) = &hint {
            for (name, value) in [
                ("x-summrise-client-id", hint.id.as_deref()),
                ("x-summrise-client-name", hint.name.as_deref()),
                ("x-summrise-client-version", hint.version.as_deref()),
            ] {
                if let Some(value) = value {
                    if let Ok(header_value) = axum::http::HeaderValue::from_str(value) {
                        builder = builder.header(name, header_value);
                    }
                }
            }
        }
        let request = match builder.body(Body::from(body)) {
            Ok(request) => request,
            Err(_) => {
                return Err(self.refuse(None, 400, "invalid_request", None, &call).await);
            }
        };
        // The gateway's own wire id names the actor on the host row; the token remains the
        // authority and the aggregate validates it. The bearer is never logged or audited.
        let actor = format!("gateway:{}", call.caller_peer_id);
        let response = aggregate::handle_as(&self.state, request, Some(actor.as_str())).await;
        let status = response.status();
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("application/json")
            .to_owned();
        let bytes = axum::body::to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .map_err(|_| {
                GroupError::new("bad_gateway", "the aggregate answer could not be read")
            })?;
        let body: Value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()));
        Ok(json!({
            "status": status.as_u16(),
            "body": body,
            "content_type": content_type,
        }))
    }

    /// One closed pre-forward refusal: write the host `denied` row with the page-call shape and
    /// answer the group error the member route maps to the page's HTTP status.
    async fn refuse(
        &self,
        device_id: Option<&str>,
        status: u16,
        code: &'static str,
        tool: Option<&str>,
        call: &GroupMcpCall,
    ) -> GroupError {
        let actor = format!("group:{}", call.caller_peer_id);
        record_denied(
            self.state.sink.as_ref(),
            device_id,
            status,
            code,
            tool,
            None,
            Some(Caller::Console),
            Some(actor.as_str()),
        );
        GroupError::new(code, refusal_message(code))
    }
}

/// Record one denied row for a refusal the caller reads as a JSON-RPC error (no group error).
fn void_denied(
    state: &McpState,
    call: &GroupMcpCall,
    device_id: Option<&str>,
    code: &str,
    tool: Option<&str>,
) {
    let actor = format!("group:{}", call.caller_peer_id);
    record_denied(
        state.sink.as_ref(),
        device_id,
        400,
        code,
        tool,
        None,
        Some(Caller::Console),
        Some(actor.as_str()),
    );
}

impl GroupMcpHook for GroupMcpHookImpl {
    fn call<'a>(&'a self, call: GroupMcpCall) -> GroupMcpFuture<'a> {
        Box::pin(async move {
            if call.page {
                self.page_call(call).await
            } else {
                self.gateway_call(call).await
            }
        })
    }
}

/// One closed JSON-RPC error answer for a request the hook refuses locally (not a group error:
/// the page reads it as the target's JSON-RPC response).
fn jsonrpc_error(id: &Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

/// Turn one forward `Response` into the hook's result: a 2xx JSON body is the target's answer
/// verbatim (including a JSON-RPC error inside it); a non-2xx closed refusal becomes a group
/// error carrying the closed code so the member route maps the status and the page's classifier
/// sees the same sentence.
async fn response_to_result(response: Response) -> Result<Value, GroupError> {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), MAX_ANSWER_BYTES)
        .await
        .map_err(|_| GroupError::new("bad_gateway", "the target answer could not be read"))?;
    let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(
        |_| json!({ "error": "bad_gateway", "message": "the target answer was not JSON" }),
    );
    if status.is_success() {
        return Ok(body);
    }
    let (code, message) = closed_error(&body, status);
    Err(GroupError::new(code, message))
}

/// The closed `(code, message)` of one non-2xx forward answer (the wire error's `error` may be
/// the bare code string or the nested `{code, message}` page shape).
fn closed_error(body: &Value, status: StatusCode) -> (String, String) {
    let code = body
        .get("error")
        .and_then(|error| {
            error
                .as_str()
                .map(str::to_owned)
                .or_else(|| error.get("code").and_then(Value::as_str).map(str::to_owned))
        })
        .unwrap_or_else(|| default_code(status).to_owned());
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| body.pointer("/error/message").and_then(Value::as_str))
        .map(str::to_owned)
        .unwrap_or_else(|| refusal_message(&code).to_owned());
    (code, message)
}

fn default_code(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "invalid_request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "unknown_device",
        413 => "payload_too_large",
        502 => "unreachable",
        503 => "unavailable",
        _ => "bad_gateway",
    }
}

/// The operator-facing sentence for each closed code the hook can answer (the member route
/// relays it; the page's classifier reads the code).
fn refusal_message(code: &str) -> &'static str {
    match code {
        "unknown_device" | "no_such_device" | "no_such_machine" => "no such machine in this group",
        "ambiguous_device" => "that name matches more than one group machine; use the machine id",
        "workspace_policy_denied" => "the workspace policy does not permit that machine",
        "unavailable" | "offline" | "no_route" | "not_connected" => {
            "that machine is not reachable through the group host right now"
        }
        "unreachable" | "dial_failed" => "the group host could not reach that machine",
        "bad_gateway" | "malformed_answer" => "that machine answered with an unreadable response",
        "payload_too_large" | "frame_too_large" => {
            "the request is larger than the 1 MiB group MCP frame limit; use local /mcp or the host for larger calls"
        }
        "invalid_request" => "the group MCP request was malformed",
        "device_in_wrapper" => "name the target only in device_id; params.arguments.device is refused",
        "control_unavailable" => "the group host's control state is not open",
        _ => "the group host refused the call",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::mcp::control::Resolution;
    use crate::entry::mcp::tests::{fleet_facts, token_string, Env};
    use crate::group::hook::GroupMcpCall;
    use crate::group::store::{GroupRole, GroupSeed, GroupStore};

    fn hook_over_env(env: &Env) -> GroupMcpHookImpl {
        let dir = env.dir.join("control");
        std::fs::create_dir_all(&dir).expect("control dir");
        let seed = GroupSeed {
            name: "Home".to_owned(),
            hub_peer_id: env.own_peer.clone(),
            member_ids: vec![env.target.wire_id.clone()],
        };
        let (store, _) = GroupStore::open(&dir, &seed, env.now).expect("group store");
        GroupMcpHookImpl::new(env.state.clone(), Arc::new(store))
    }

    fn resolve(env: &Env, requested: &str, resolution: Resolution) {
        env.control
            .resolutions
            .lock()
            .unwrap()
            .insert(requested.to_owned(), resolution);
    }

    fn page_call(device: &str, request: Value) -> GroupMcpCall {
        GroupMcpCall {
            caller_peer_id: "dd".repeat(32),
            caller_role: GroupRole::Member,
            local: false,
            device: Some(device.to_owned()),
            fleet_token: None,
            page: true,
            request,
        }
    }

    fn gateway_call(request: Value, fleet_token: Option<String>) -> GroupMcpCall {
        GroupMcpCall {
            caller_peer_id: "ee".repeat(32),
            caller_role: GroupRole::Member,
            local: false,
            device: None,
            fleet_token,
            page: false,
            request,
        }
    }

    fn tool_call(tool: &str, arguments: Value) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        })
    }

    #[tokio::test]
    async fn page_call_mints_an_exact_tool_member_grant_and_audits_the_group_actor() {
        let env = Env::new();
        resolve(
            &env,
            &env.target.wire_id,
            Resolution::Resolved(env.target.clone()),
        );
        resolve(&env, "Beta", Resolution::Resolved(env.target.clone()));
        let hook = hook_over_env(&env);
        let reply = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "content": [{ "type": "text", "text": "ok" }] },
        });
        env.dialer.set_reply(Ok(reply.clone()));

        let request = tool_call("state.get", json!({}));
        let answer = hook
            .call(page_call(&env.target.wire_id, request.clone()))
            .await
            .expect("the page call is forwarded");
        assert_eq!(
            answer, reply,
            "the target's JSON-RPC answer is returned verbatim"
        );

        // The target is resolved by name as well as by wire id, always inside the group.
        let by_name = hook
            .call(page_call("Beta", request.clone()))
            .await
            .expect("a unique group name resolves");
        assert_eq!(by_name, reply);

        let calls = env.dialer.calls();
        assert_eq!(calls.len(), 2);
        let dialed = &calls[0];
        assert_eq!(
            dialed.target, env.target.peer_id,
            "the route names the target peer"
        );
        assert_eq!(dialed.mcp, request);
        let grant = dialed.grant.as_ref().expect("a child grant is minted");
        assert_eq!(grant.grant.device_id, env.target.peer_id);
        assert_eq!(grant.grant.tools, vec!["state.get".to_owned()]);
        assert!(
            grant.grant.allow_destructive,
            "member page authority is the local operator"
        );
        let ttl = grant.grant.expires_at_ms.saturating_sub(env.now);
        assert!(
            (1..=60_000).contains(&ttl),
            "the page grant is a short one-call grant, got {ttl} ms"
        );

        let mcp_rows = env.mcp_rows();
        assert_eq!(mcp_rows.len(), 2);
        let row = &mcp_rows[0];
        assert_eq!(row["device_id"], env.target.wire_id);
        assert_eq!(row["caller"], "console");
        assert!(
            row["token_id"].is_null(),
            "a page call carries no token id: {row}"
        );
        assert_eq!(row["actor"], format!("group:{}", "dd".repeat(32)));
        assert_eq!(row["tool"], "state.get");
        assert_eq!(row["status"], 200);

        let ingress = env.ingress_rows();
        assert_eq!(ingress.len(), 2);
        assert_eq!(ingress[0]["route"], "group.mcp.call");
        assert_eq!(ingress[0]["target"], env.target.peer_id);
        assert_eq!(ingress[0]["trace"], dialed.trace);
        assert_eq!(
            row["trace"], dialed.trace,
            "ingress and mcp rows share the trace"
        );
    }

    #[tokio::test]
    async fn page_call_refuses_unknown_targets_wrappers_and_non_registry_tools_without_a_dial() {
        let env = Env::new();
        resolve(
            &env,
            &env.target.wire_id,
            Resolution::Resolved(env.target.clone()),
        );
        resolve(&env, "elsewhere", Resolution::OutOfScope);
        let hook = hook_over_env(&env);

        let unknown = "ab".repeat(32);
        let error = hook
            .call(page_call(&unknown, tool_call("state.get", json!({}))))
            .await
            .expect_err("an unknown target is closed");
        assert_eq!(error.code, "unknown_device");

        let error = hook
            .call(page_call("elsewhere", tool_call("state.get", json!({}))))
            .await
            .expect_err("an out-of-group target collapses to the same closed answer");
        assert_eq!(error.code, "unknown_device");

        // A wrapper target selector is refused before resolution.
        let wrapped = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": { "device": env.target.wire_id } },
        });
        let error = hook
            .call(page_call(&env.target.wire_id, wrapped))
            .await
            .expect_err("a second target selector is refused");
        assert_eq!(error.code, "device_in_wrapper");

        // A plugin tool is not callable through a member page grant (static registry only); the
        // refusal is a JSON-RPC error and mints no grant/route.
        let not_a_tool = "definitely_not_a_summrise_tool";
        let answer = hook
            .call(page_call(
                &env.target.wire_id,
                tool_call(not_a_tool, json!({})),
            ))
            .await
            .expect("a local JSON-RPC error is not a group error");
        assert_eq!(answer["error"]["code"], -32601);
        assert!(
            env.dialer.calls().is_empty(),
            "no grant, route or dial for a refused tool"
        );
        assert!(env.ingress_rows().is_empty());

        let denied = env.denied_rows();
        let details: Vec<&str> = denied
            .iter()
            .filter_map(|row| row["detail"].as_str())
            .collect();
        assert_eq!(
            details,
            vec![
                "unknown_device",
                "unknown_device",
                "device_in_wrapper",
                "unknown_tool"
            ]
        );
        for row in &denied {
            assert_eq!(row["caller"], "console", "{row}");
            assert_eq!(row["actor"], format!("group:{}", "dd".repeat(32)), "{row}");
            assert!(row["trace"].as_str().is_some_and(|trace| trace.len() == 32));
        }
    }

    #[tokio::test]
    async fn page_tools_list_uses_a_state_get_ticket_and_returns_the_target_answer() {
        let env = Env::new();
        resolve(
            &env,
            &env.target.wire_id,
            Resolution::Resolved(env.target.clone()),
        );
        let hook = hook_over_env(&env);
        let reply = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [{ "name": "state.get" }] },
        });
        env.dialer.set_reply(Ok(reply.clone()));
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
        let answer = hook
            .call(page_call(&env.target.wire_id, request))
            .await
            .expect("tools/list is admitted");
        assert_eq!(answer, reply);
        let calls = env.dialer.calls();
        assert_eq!(calls.len(), 1);
        let grant = calls[0].grant.as_ref().expect("a ticket grant");
        assert_eq!(grant.grant.tools, vec!["state.get".to_owned()]);
        assert!(!grant.grant.allow_destructive);
        assert_eq!(env.mcp_rows()[0]["caller"], "console");
    }

    #[tokio::test]
    async fn gateway_call_runs_the_aggregate_door_in_process_and_records_the_gateway_actor() {
        let env = Env::new();
        resolve(
            &env,
            &env.target.wire_id,
            Resolution::Resolved(env.target.clone()),
        );
        let hook = hook_over_env(&env);
        let reply = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "content": [{ "type": "text", "text": "ok" }] },
        });
        env.dialer.set_reply(Ok(reply.clone()));

        // A fleet token scoped to the one target: the JSON-RPC `arguments.device` names it.
        let token = token_string("gw1");
        env.control.token(
            &token,
            fleet_facts("tok-1", vec![env.target.clone()], &["state.get"]),
        );
        let request = tool_call("state.get", json!({ "device": env.target.wire_id }));
        let result = hook
            .call(gateway_call(request, Some(token.clone())))
            .await
            .expect("the aggregate answer is relayed as a value");
        assert_eq!(result["status"], 200, "{result}");
        assert_eq!(
            result["body"], reply,
            "the aggregate JSON-RPC body is relayed"
        );
        let calls = env.dialer.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].target, env.target.peer_id);
        assert!(
            calls[0].mcp.pointer("/params/arguments/device").is_none(),
            "the aggregate strips its target selector"
        );
        let row = &env.mcp_rows()[0];
        assert_eq!(row["caller"], "client");
        assert_eq!(row["token_id"], "tok-1");
        assert_eq!(row["actor"], format!("gateway:{}", "ee".repeat(32)));

        // H1: the gateway never names a `device`; an aggregate call with a one-device token scope
        // may omit `params.arguments.device` and the aggregate resolves the target itself.
        let token2 = token_string("gw2");
        env.control.token(
            &token2,
            fleet_facts("tok-2", vec![env.target.clone()], &["state.get"]),
        );
        let no_device = tool_call("state.get", json!({}));
        let result = hook
            .call(gateway_call(no_device, Some(token2)))
            .await
            .expect("an aggregate call without a device is not refused by the group wrapper");
        assert_eq!(result["status"], 200, "{result}");
        assert_eq!(result["body"], reply);
        let calls = env.dialer.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1].target, env.target.peer_id);
        assert_eq!(env.mcp_rows()[1]["token_id"], "tok-2");
        assert_eq!(
            env.mcp_rows()[1]["actor"],
            format!("gateway:{}", "ee".repeat(32))
        );
    }

    #[tokio::test]
    async fn gateway_call_relays_token_refusals_and_never_becomes_a_page_authority() {
        let env = Env::new();
        resolve(
            &env,
            &env.target.wire_id,
            Resolution::Resolved(env.target.clone()),
        );
        let hook = hook_over_env(&env);
        let token = token_string("bad");
        let request = tool_call("state.get", json!({ "device": env.target.wire_id }));
        let result = hook
            .call(gateway_call(request, Some(token)))
            .await
            .expect("a token refusal is a relayed HTTP answer, not a group error");
        assert_eq!(result["status"], 401, "{result}");
        assert_eq!(result["body"]["error"], "unauthorized", "{result}");
        assert!(
            env.dialer.calls().is_empty(),
            "no grant, route or dial for a bad token"
        );
        assert!(env.ingress_rows().is_empty());
        assert_eq!(
            env.control.denied().len(),
            1,
            "the aggregate wrote its one denied row"
        );

        // The gateway request is an AI-client call: `page:false` is what the host op set; the
        // fleet token is required (no implicit member authority).
        let request = tool_call("state.get", json!({ "device": env.target.wire_id }));
        let error = hook
            .call(gateway_call(request, None))
            .await
            .expect_err("a gateway call without a fleet token is closed");
        assert_eq!(error.code, "invalid_request");
        assert!(env.dialer.calls().is_empty());
    }
}
