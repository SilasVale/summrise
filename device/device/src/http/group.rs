//! The local-first group routes: the page's `/api/group/*` proxy and the local `POST /mcp/all`
//! fleet-token gateway.
//!
//! # Two doors, two proofs
//!
//! - **`/api/group/*`** are browser routes: they sit under the local browser gate (loopback peer,
//!   loopback `Host`, same-origin on state-changing methods) exactly like `/api/local/mcp`. They
//!   read **no** operator token, cookie or principal — the mesh peer authenticated by the dial is
//!   the group authority, and the local OS account is the page boundary. The page's own local
//!   machine calls stay on `/api/local/mcp`; only another group machine's calls come here.
//! - **`POST /mcp/all`** is a programmatic AI-client door, beside `/mcp`: loopback peer and
//!   loopback `Host` only (no same-origin metadata; an AI client sends none) and **no** install
//!   token. It takes a fleet token as `Authorization: Bearer srm_…`, validates only the token's
//!   **shape** (the host validates the record, its epoch and its scope), and forwards the raw
//!   JSON-RPC request over the group RPC `mcp` op with `fleet_token` + `page:false`. The host's
//!   status and body are relayed unchanged. A token is never logged, audited or echoed.
//!
//! # The page's shapes
//!
//! Every route answers the exact document `localApi.ts`/`localDoor.ts` read, and errors carry
//! both a top-level `message` (the page's `messageOf`) and `{"error":{"code","message"}}`. The
//! joined status is shaped so `parseGroupInfo` reads the nested `group` document:
//! `{joined:true, group:{id,name,host,role,this_device_id,members,mcp}}`; fleet is
//! `{machines,online,total}`; audit is `{lines,...}`; tokens `{tokens:[...]}`; epoch an object.
//! When the host is down and the membership was previously confirmed, status answers `200
//! {joined:true, reachable:false, …}` inside the read budget (5 s, measured-plus-margin for the
//! 1.4–2.1 s canary reads), never a hang; an auto-join candidate with no confirmed membership
//! answers `{joined:false}`.
//!
//! # Ops
//!
//! All group work goes through [`super::group_client`]: the in-process hub local-admin dispatch
//! when this machine runs the group host, otherwise the mesh dial to the configured host. The
//! host owns role/admin gates, token scope and audit; this module only maps refusals to HTTP
//! statuses the page parses (403 for admin/member refusals, 409 for state conflicts, 400 for
//! malformed input, 503 for unreachable/unavailable, 502 for an unusable upstream answer).

use axum::body::Bytes;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use super::app_state::AppState;
use super::group_client::{
    call_group, call_group_to, clear_client_config, group_request_frame_bytes, is_unreachable,
    load_client_config, local_group_available, mcp_budget, normalize_peer_id, save_client_config,
    GroupCallError, GroupClientConfig, ACTION_BUDGET, READ_BUDGET,
};
use crate::group::direct_mcp;
use crate::mcp::MAX_BODY_BYTES;

/// A group name or token name longer than this is refused before any dial.
const MAX_NAME_CHARS: usize = 64;
/// A one-time code is short (the host's are 32 hex); anything longer is malformed input.
const MAX_CODE_CHARS: usize = 128;
/// A device id or token id carried in a path segment is a wire id (64 hex) or a short name.
const MAX_ID_CHARS: usize = 256;
/// The fleet token shape: `srm_` plus 64 lowercase hex characters.
const FLEET_TOKEN_LEN: usize = 68;
/// The mesh frame cap for one group request: the `{"group":{"op":"mcp",…}}` envelope the group
/// client sends in one `Frame`. A request whose frame would exceed it can never reach the host,
/// so both MCP routes answer `413 payload_too_large` before dialing instead of reporting the
/// deterministic size refusal as a retryable host outage.
const GROUP_FRAME_LIMIT: usize = summrise_mesh::frame::MAX_FRAME_BYTES;
/// The sentence both MCP routes and the host hook use for a request over the group frame cap.
const GROUP_FRAME_LIMIT_MESSAGE: &str =
    "the request is larger than the 1 MiB group MCP frame limit; use local /mcp or the host for larger calls";
/// The challenge the aggregate door sends when it was given a credential it does not accept;
/// the gateway attaches it to every relayed 401 so the AI client sees the same challenge.
const INVALID_TOKEN_CHALLENGE: &str = "Bearer realm=\"summrise-console\", error=\"invalid_token\"";
/// The challenge for a request that presented no bearer at all.
const BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\"";

/// The serialized group request frame size when it would not fit one 1 MiB mesh frame.
fn group_mcp_frame_over_budget(params: &Value) -> Option<usize> {
    let bytes = group_request_frame_bytes("mcp", params);
    (bytes > GROUP_FRAME_LIMIT).then_some(bytes)
}

// ── Wire helpers ─────────────────────────────────────────────────────────────────────────────

fn json_status(status: StatusCode, body: Value) -> Response {
    (status, Json(body)).into_response()
}

fn json_ok(body: Value) -> Response {
    json_status(StatusCode::OK, body)
}

/// The page's error document: a top-level `message` (`messageOf`) beside the closed
/// `{"error":{"code","message"}}` object.
fn error_body(code: &str, message: impl Into<String>) -> Value {
    let message = message.into();
    json!({ "error": { "code": code, "message": message }, "message": message })
}

fn group_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    json_status(status, error_body(code, message))
}

/// The HTTP status for a host refusal code. Admin/member refusals map to 403 (the page draws its
/// "only a group admin can do that" sentence for exactly that status); malformed input to 400;
/// state conflicts to 409; a missing target to 404; an unavailable/unreachable host to 503.
fn host_status(code: &str) -> StatusCode {
    match code {
        // Authority refusals: the page maps 403 to "only a group admin can do that".
        "admin_required"
        | "not_a_member"
        | "workspace_policy_denied"
        | "ambiguous_device"
        | "device_not_permitted"
        | "forbidden"
        | "not_permitted" => StatusCode::FORBIDDEN,
        // A registered device with no group role yet / not in the host workspace.
        "not_enrolled" => StatusCode::CONFLICT,
        // State conflicts and last-admin/host guards.
        "too_many_codes"
        | "too_many_tokens"
        | "last_admin"
        | "host_protected"
        | "already_member"
        | "already_admin"
        | "not_joined"
        | "group_host_required" => StatusCode::CONFLICT,
        // Malformed input.
        "invalid_request"
        | "invalid_code"
        | "invalid_name"
        | "invalid_host"
        | "invalid_limit"
        | "name_empty"
        | "name_too_long"
        | "empty_tools"
        | "unknown_tool"
        | "device_required"
        | "ambiguous_scope"
        | "device_in_wrapper"
        | "unsupported_authority" => StatusCode::BAD_REQUEST,
        "payload_too_large" | "frame_too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        // A missing target (anti-oracle: one status for unknown/removed).
        "no_such_machine" | "no_such_token" | "unknown_device" | "no_such_device" => {
            StatusCode::NOT_FOUND
        }
        // Storage/control faults.
        "storage_error" | "unknown_op" => StatusCode::INTERNAL_SERVER_ERROR,
        // Live but unusable upstream or an unavailable capability.
        "control_unavailable"
        | "audit_unavailable"
        | "mcp_unavailable"
        | "unavailable"
        | "offline"
        | "no_route"
        | "not_connected"
        | "host_unreachable"
        | "group_disabled"
        | "group_host_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        // A dial or the target answered badly.
        "unreachable" | "bad_gateway" | "dial_failed" | "malformed_answer" => {
            StatusCode::BAD_GATEWAY
        }
        _ => StatusCode::BAD_GATEWAY,
    }
}

/// Map one client failure to the page's error document for the `/api/group/*` routes.
fn group_failure(error: GroupCallError) -> Response {
    if is_unreachable(&error) {
        // No mesh, dial failure and timeout are the page's one `host_unreachable` code. The
        // status text is short; `message` says what happened.
        return group_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "host_unreachable",
            error.message(),
        );
    }
    match &error {
        GroupCallError::NoConfig => {
            group_error(StatusCode::CONFLICT, "not_joined", error.message())
        }
        GroupCallError::Protocol(_) => {
            group_error(StatusCode::BAD_GATEWAY, "group_protocol", error.message())
        }
        GroupCallError::Host { code, .. } => {
            let status = host_status(code);
            group_error(status, code, error.message())
        }
        GroupCallError::NoMesh | GroupCallError::Timeout | GroupCallError::Unreachable(_) => {
            unreachable!("the is_unreachable branch returned above")
        }
    }
}

/// Map one client failure for a remote page MCP call. Not-joined is a 409 with the sentence the
/// page shows ("use /api/local/mcp for this machine"); a host refusal keeps its own status and
/// sentence inside the same error object the terminal body classifier reads.
fn mcp_failure(error: GroupCallError) -> Response {
    // No mesh, a timeout/dial failure, or a host that is not serving group RPC yet (boot window /
    // no group backend) is the page's one `host_unreachable` answer with the read budget's bound.
    if is_unreachable(&error) {
        return group_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "host_unreachable",
            error.message(),
        );
    }
    match &error {
        GroupCallError::NoConfig => group_error(
            StatusCode::CONFLICT,
            "not_joined",
            "this device is not in a group; use /api/local/mcp for this machine",
        ),
        GroupCallError::Protocol(_) => {
            group_error(StatusCode::BAD_GATEWAY, "group_protocol", error.message())
        }
        GroupCallError::Host { code, .. } => {
            let status = host_status(code);
            group_error(status, code, error.message())
        }
        GroupCallError::NoMesh | GroupCallError::Timeout | GroupCallError::Unreachable(_) => {
            unreachable!("the is_unreachable branch returned above")
        }
    }
}

/// Parse one JSON request body into an object; a body that is not a JSON object is the route's
/// closed 400.
#[allow(clippy::result_large_err)]
fn parse_json_object(body: &Bytes) -> Result<serde_json::Map<String, Value>, Response> {
    let value: Value = serde_json::from_slice(body).map_err(|_| {
        group_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the request body must be one JSON object",
        )
    })?;
    match value {
        Value::Object(object) => Ok(object),
        _ => Err(group_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the request body must be one JSON object",
        )),
    }
}

/// Validate a group or token name: trimmed, 1..=64 characters, no control characters.
#[allow(clippy::result_large_err)]
fn parse_name(object: &serde_json::Map<String, Value>, what: &str) -> Result<String, Response> {
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if name.is_empty() {
        return Err(group_error(
            StatusCode::BAD_REQUEST,
            "invalid_name",
            format!("a {what} name is required"),
        ));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(group_error(
            StatusCode::BAD_REQUEST,
            "invalid_name",
            format!("a {what} name is at most {MAX_NAME_CHARS} characters"),
        ));
    }
    if name.chars().any(|ch| ch.is_control()) {
        return Err(group_error(
            StatusCode::BAD_REQUEST,
            "invalid_name",
            format!("a {what} name cannot contain control characters"),
        ));
    }
    Ok(name.to_owned())
}

/// Validate a one-time join/pairing code carried in a request body: present, trimmed, bounded,
/// no whitespace or control characters inside.
#[allow(clippy::result_large_err)]
fn parse_code(object: &serde_json::Map<String, Value>, what: &str) -> Result<String, Response> {
    let code = object
        .get("code")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if code.is_empty() {
        return Err(group_error(
            StatusCode::BAD_REQUEST,
            "invalid_code",
            format!("the one-time {what} code is required"),
        ));
    }
    if code.chars().count() > MAX_CODE_CHARS
        || code.chars().any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err(group_error(
            StatusCode::BAD_REQUEST,
            "invalid_code",
            format!("the one-time {what} code is not a well-formed code"),
        ));
    }
    Ok(code.to_owned())
}

/// This machine's own node id (its Ed25519 public hex), when the identity can be read.
fn this_device_id(app: &AppState) -> Option<String> {
    crate::identity::load_or_mint(&app.data)
        .ok()
        .map(|identity| identity.public_hex())
}

/// The local origin's MCP endpoints: the device's own `/mcp` and the group `/mcp/all` gateway.
fn mcp_endpoints(app: &AppState) -> Value {
    let base = format!("http://127.0.0.1:{}", app.port);
    json!({
        "local": format!("{base}/mcp"),
        "group": format!("{base}/mcp/all"),
    })
}

/// The page's joined status from the host's `status` (or `join`/`create`) result.
fn reachable_status(app: &AppState, result: &Value, host_peer_id: &str) -> Value {
    let nested = result.get("group").and_then(Value::as_object);
    let name = nested
        .and_then(|group| group.get("name"))
        .and_then(Value::as_str)
        .or_else(|| result.get("group_name").and_then(Value::as_str))
        .unwrap_or("group")
        .to_owned();
    let role = result
        .get("role")
        .and_then(Value::as_str)
        .or_else(|| {
            nested
                .and_then(|group| group.get("role"))
                .and_then(Value::as_str)
        })
        .unwrap_or("member")
        .to_owned();
    let id = nested
        .and_then(|group| group.get("id"))
        .and_then(Value::as_str)
        .or_else(|| result.get("group_id").and_then(Value::as_str))
        .or_else(|| result.get("workspace_id").and_then(Value::as_str))
        .unwrap_or("")
        .to_owned();
    let this_device = this_device_id(app);
    let mcp = mcp_endpoints(app);
    let members = result
        .get("machines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let total = result
        .get("total")
        .and_then(Value::as_u64)
        .unwrap_or(members.len() as u64);
    let online = result.get("online").and_then(Value::as_u64).unwrap_or(0);
    json!({
        "joined": true,
        "reachable": true,
        "host_peer_id": host_peer_id,
        "group_name": name,
        "role": role,
        "this_device_id": this_device,
        "host": host_peer_id,
        "group": {
            "id": id,
            "name": name,
            "host": host_peer_id,
            "role": role,
            "this_device_id": this_device,
            "members": members,
            "mcp": mcp,
        },
        "mcp": mcp,
        "online": online,
        "total": total,
        "version": result.get("version").cloned().unwrap_or(Value::Null),
        "workspace_id": result.get("workspace_id").cloned().unwrap_or(Value::Null),
        "grant_epoch": result.get("grant_epoch").cloned().unwrap_or(Value::Null),
        "hub_peer_id": result.get("hub_peer_id").cloned().unwrap_or(Value::Null),
    })
}

/// The page's bounded "joined but unreachable" status: the last confirmed config facts only.
/// `parseGroupInfo` reads the nested `group`; members are empty until the host answers again.
fn unreachable_status(app: &AppState, config: &GroupClientConfig) -> Value {
    let role = config.role.clone().unwrap_or_else(|| {
        if config.local_admin == Some(true) {
            "admin".to_owned()
        } else {
            "member".to_owned()
        }
    });
    let name = config
        .group_name
        .clone()
        .unwrap_or_else(|| "group".to_owned());
    let host = config.host_peer_id.clone();
    let this_device = this_device_id(app);
    let mcp = mcp_endpoints(app);
    json!({
        "joined": true,
        "reachable": false,
        "cached": true,
        "host_peer_id": host,
        "group_name": name,
        "role": role,
        "this_device_id": this_device,
        "host": host,
        "group": {
            "name": name,
            "host": host,
            "role": role,
            "this_device_id": this_device,
            "members": [],
            "mcp": mcp,
        },
        "mcp": mcp,
    })
}

/// Persist the confirmed membership facts (only on a change, so a status poll is read-mostly and
/// the config file is not rewritten on every page refresh).
fn persist_config(
    app: &AppState,
    host_peer_id: &str,
    group_name: Option<&str>,
    role: Option<&str>,
    local_admin: bool,
) {
    let Some(host_peer_id) = normalize_peer_id(host_peer_id) else {
        return;
    };
    let next = GroupClientConfig {
        host_peer_id,
        group_name: group_name.map(str::to_owned),
        role: role.map(str::to_owned),
        local_admin: Some(local_admin),
    };
    if load_client_config(&app.data).as_ref() == Some(&next) {
        return;
    }
    if let Err(error) = save_client_config(&app.data, &next) {
        eprintln!("summrise-device: could not save the group client config: {error}");
    }
}

/// The group host's peer id for a response that carries it (`enroll`/`pair`): the configured
/// host, or the local hub's own peer id when this machine is the group host and the config has
/// not been written yet.
async fn current_host_peer_id(app: &AppState) -> Option<String> {
    if let Some(config) = load_client_config(&app.data) {
        if config.group_name.is_some() {
            return Some(config.host_peer_id);
        }
    }
    if local_group_available() {
        if let Ok(result) = call_group(app, "status", json!({}), READ_BUDGET).await {
            if result.get("joined").and_then(Value::as_bool) == Some(true) {
                let host = result
                    .get("hub_peer_id")
                    .and_then(Value::as_str)
                    .and_then(normalize_peer_id)
                    .or_else(|| this_device_id(app));
                if let Some(host) = host {
                    let name = result
                        .get("group")
                        .and_then(|group| group.get("name"))
                        .and_then(Value::as_str);
                    let role = result.get("role").and_then(Value::as_str);
                    persist_config(app, &host, name, role, true);
                    return Some(host);
                }
            }
        }
    }
    load_client_config(&app.data).map(|config| config.host_peer_id)
}

/// Add the host's peer id to a `code`-carrying response (`enroll`/`pair`) when the host did not
/// include it, so the page's "Host address" line names the group address.
async fn with_host(app: &AppState, result: Value) -> Value {
    let mut result = result;
    if let Some(object) = result.as_object_mut() {
        if !object.contains_key("host") {
            if let Some(host) = current_host_peer_id(app).await {
                object.insert("host".to_owned(), Value::String(host));
            }
        }
    }
    result
}

// ── Status ───────────────────────────────────────────────────────────────────────────────────

/// `GET /api/group/status`: not joined, joined (host reachable) or joined-but-unreachable, always
/// bounded by [`READ_BUDGET`]. Never a hang and never a 5xx for a host that is merely down.
pub(super) async fn group_status(State(app): State<AppState>) -> Response {
    // The hub's own page: call the installed group host in-process as the local admin.
    if local_group_available() {
        return match call_group(&app, "status", json!({}), READ_BUDGET).await {
            Ok(result) if result.get("joined").and_then(Value::as_bool) == Some(true) => {
                let host = result
                    .get("hub_peer_id")
                    .and_then(Value::as_str)
                    .and_then(normalize_peer_id)
                    .or_else(|| {
                        result
                            .pointer("/group/host")
                            .and_then(Value::as_str)
                            .and_then(normalize_peer_id)
                    })
                    .or_else(|| load_client_config(&app.data).map(|config| config.host_peer_id))
                    .or_else(|| this_device_id(&app))
                    .unwrap_or_default();
                let name = result
                    .pointer("/group/name")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let role = result
                    .get("role")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                persist_config(&app, &host, name.as_deref(), role.as_deref(), true);
                json_ok(reachable_status(&app, &result, &host))
            }
            Ok(_) => json_ok(json!({ "joined": false })),
            Err(error) => group_failure(error),
        };
    }

    // A member machine: no config is "not joined"; a config with only a host id is an auto-join
    // candidate resolved by dialing the host's status.
    let Some(config) = load_client_config(&app.data) else {
        return json_ok(json!({ "joined": false }));
    };
    match call_group_to(&app, &config.host_peer_id, "status", json!({}), READ_BUDGET).await {
        Ok(result) if result.get("joined").and_then(Value::as_bool) == Some(true) => {
            let name = result
                .pointer("/group/name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let role = result
                .get("role")
                .and_then(Value::as_str)
                .map(str::to_owned);
            persist_config(
                &app,
                &config.host_peer_id,
                name.as_deref(),
                role.as_deref(),
                false,
            );
            json_ok(reachable_status(&app, &result, &config.host_peer_id))
        }
        // The host knows the caller is not (or no longer) a group member: the page is not joined.
        Ok(result) => {
            if result.is_object() {
                json_ok(result)
            } else {
                json_ok(json!({ "joined": false }))
            }
        }
        // A closed membership refusal (removed from the group, never enrolled) is "not joined",
        // not an error the page should draw as a host outage.
        Err(GroupCallError::Host { code, .. })
            if matches!(
                code.as_str(),
                "not_a_member" | "not_enrolled" | "admin_required"
            ) =>
        {
            json_ok(json!({ "joined": false }))
        }
        // Unreachable: a confirmed membership answers the bounded cached shape; a bare auto-join
        // candidate was never confirmed, so it is simply not joined yet.
        Err(error) if is_unreachable(&error) => {
            if config.group_name.is_some() {
                json_ok(unreachable_status(&app, &config))
            } else {
                json_ok(json!({
                    "joined": false,
                    "reachable": false,
                    "host_peer_id": config.host_peer_id,
                }))
            }
        }
        Err(error) => group_failure(error),
    }
}

// ── Reads ────────────────────────────────────────────────────────────────────────────────────

/// `GET /api/group/fleet`: the host's `{machines,online,total}`.
pub(super) async fn group_fleet(State(app): State<AppState>) -> Response {
    match call_group(&app, "fleet", json!({}), READ_BUDGET).await {
        Ok(result) => json_ok(result),
        Err(error) => group_failure(error),
    }
}

#[derive(Deserialize)]
pub(super) struct AuditQuery {
    limit: Option<String>,
}

/// `GET /api/group/audit?limit=`: the host's audit window (`{window,lines,…}`).
pub(super) async fn group_audit(
    State(app): State<AppState>,
    Query(query): Query<AuditQuery>,
) -> Response {
    let limit = match query.limit.as_deref().map(str::trim) {
        None | Some("") => 50u64,
        Some(raw) => match raw.parse::<u64>() {
            Ok(value) => value.clamp(1, 1_000),
            Err(_) => {
                return group_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_limit",
                    "limit must be a whole number from 1 to 1000",
                )
            }
        },
    };
    // Hostless groups have no host audit index: Activity fans out over the members directly.
    if direct_mcp::enabled_for(&app.data) {
        return direct_mcp::caller::activity(limit).await;
    }
    match call_group(&app, "audit", json!({ "limit": limit }), READ_BUDGET).await {
        Ok(result) => json_ok(result),
        Err(error) => group_failure(error),
    }
}

/// `GET /api/group/tokens`: the host's `{tokens:[…]}` (admin-only at the host; 403 for a member).
pub(super) async fn group_tokens(State(app): State<AppState>) -> Response {
    match call_group(&app, "tokens.list", json!({}), READ_BUDGET).await {
        Ok(result) => json_ok(result),
        Err(error) => group_failure(error),
    }
}

/// `GET /api/group/epoch`: the host's epoch/custody facts object.
pub(super) async fn group_epoch(State(app): State<AppState>) -> Response {
    match call_group(&app, "epoch", json!({}), READ_BUDGET).await {
        Ok(result) => json_ok(result),
        Err(error) => group_failure(error),
    }
}

// ── Membership actions ───────────────────────────────────────────────────────────────────────

/// `POST /api/group/join {host|host_peer_id, code}`: dial the named host, redeem the one-time
/// code and save the client document. A host refusal (expired code, unregistered device) leaves
/// the config untouched and answers with the host's sentence.
pub(super) async fn group_join(State(app): State<AppState>, body: Bytes) -> Response {
    let object = match parse_json_object(&body) {
        Ok(object) => object,
        Err(response) => return response,
    };
    let raw_host = object
        .get("host")
        .or_else(|| object.get("host_peer_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if raw_host.is_empty() {
        return group_error(
            StatusCode::BAD_REQUEST,
            "invalid_host",
            "the group address is required (the host's 64-character peer id)",
        );
    }
    let Some(host) = normalize_peer_id(raw_host) else {
        return group_error(
            StatusCode::BAD_REQUEST,
            "invalid_host",
            "the group address must be the host's 64-character mesh peer id (the Group address shown on the host's admin panel)",
        );
    };
    let code = match parse_code(&object, "join") {
        Ok(code) => code,
        Err(response) => return response,
    };

    let local_host = local_group_available();
    if local_host {
        // A group host does not dial itself (nor join another group in this build).
        let self_host = current_host_peer_id(&app).await;
        if self_host.as_deref() != Some(host.as_str()) {
            return group_error(
                StatusCode::CONFLICT,
                "already_host",
                "this machine is the group host; it cannot join another group in this build",
            );
        }
    }
    let outcome = if local_host {
        call_group(&app, "join", json!({ "code": code }), ACTION_BUDGET).await
    } else {
        call_group_to(&app, &host, "join", json!({ "code": code }), ACTION_BUDGET).await
    };
    let result = match outcome {
        Ok(result) => result,
        Err(error) => return group_failure(error),
    };
    if result.get("joined").and_then(Value::as_bool) != Some(true) {
        return group_error(
            StatusCode::BAD_GATEWAY,
            "group_protocol",
            "the group host did not confirm the join",
        );
    }
    let group_name = result
        .pointer("/group/name")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let role = result
        .get("role")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or_else(|| Some("member".to_owned()));
    persist_config(
        &app,
        &host,
        group_name.as_deref(),
        role.as_deref(),
        local_host,
    );
    json_ok(reachable_status(&app, &result, &host))
}

/// `POST /api/group/create {name}`: on the group host, rename/return the admin group; on a plain
/// member install, 409 `group_host_required` (the canary boundary: the hub is the first host).
pub(super) async fn group_create(State(app): State<AppState>, body: Bytes) -> Response {
    let object = match parse_json_object(&body) {
        Ok(object) => object,
        Err(response) => return response,
    };
    let name = match parse_name(&object, "group") {
        Ok(name) => name,
        Err(response) => return response,
    };
    if !local_group_available() {
        if app.role == crate::config::Role::Hub {
            return group_error(
                StatusCode::SERVICE_UNAVAILABLE,
                "group_host_unavailable",
                "this hub did not start its group host; check the device log for the group store error",
            );
        }
        return group_error(
            StatusCode::CONFLICT,
            "group_host_required",
            "this machine is not the group host; create a group on a hub-role machine or join an existing group",
        );
    }
    // The local host dispatch is the host admin: the group already exists (migrated or fresh) and
    // "create" names it. Rename when the name differs, then read the membership back.
    let current = match call_group(&app, "status", json!({}), READ_BUDGET).await {
        Ok(result) => result,
        Err(error) => return group_failure(error),
    };
    if current.get("joined").and_then(Value::as_bool) != Some(true) {
        return group_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "group_host_unavailable",
            "the group host on this machine has no group to administer",
        );
    }
    let current_name = current
        .pointer("/group/name")
        .and_then(Value::as_str)
        .unwrap_or("");
    if current_name != name {
        if let Err(error) = call_group(&app, "rename", json!({ "name": name }), ACTION_BUDGET).await
        {
            return group_failure(error);
        }
    }
    let after = match call_group(&app, "status", json!({}), READ_BUDGET).await {
        Ok(result) if result.get("joined").and_then(Value::as_bool) == Some(true) => result,
        Ok(_) => {
            return group_error(
                StatusCode::BAD_GATEWAY,
                "group_protocol",
                "the group host did not report the group after it was named",
            )
        }
        Err(error) => return group_failure(error),
    };
    let host = after
        .get("hub_peer_id")
        .and_then(Value::as_str)
        .and_then(normalize_peer_id)
        .or_else(|| this_device_id(&app))
        .unwrap_or_default();
    let confirmed_name = after
        .pointer("/group/name")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let role = after.get("role").and_then(Value::as_str).map(str::to_owned);
    persist_config(
        &app,
        &host,
        confirmed_name.as_deref(),
        role.as_deref(),
        true,
    );
    json_ok(reachable_status(&app, &after, &host))
}

/// `POST /api/group/enroll`: mint a one-time join code (admin only at the host). The answer
/// carries the host's peer id so the page's "Add machine" panel can show the group address.
pub(super) async fn group_enroll(State(app): State<AppState>) -> Response {
    match call_group(&app, "enroll", json!({}), ACTION_BUDGET).await {
        Ok(result) => json_ok(with_host(&app, result).await),
        Err(error) => group_failure(error),
    }
}

/// `POST /api/group/pair`: mint a one-time admin pairing code (admin only at the host).
pub(super) async fn group_pair(State(app): State<AppState>) -> Response {
    match call_group(&app, "pair", json!({}), ACTION_BUDGET).await {
        Ok(result) => json_ok(with_host(&app, result).await),
        Err(error) => group_failure(error),
    }
}

/// `POST /api/group/pair/redeem {code}`: redeem an admin pairing code on this machine. On
/// success the cached role becomes admin so a later unreachable status still draws the right role.
pub(super) async fn group_pair_redeem(State(app): State<AppState>, body: Bytes) -> Response {
    let object = match parse_json_object(&body) {
        Ok(object) => object,
        Err(response) => return response,
    };
    let code = match parse_code(&object, "pairing") {
        Ok(code) => code,
        Err(response) => return response,
    };
    let result = match call_group(&app, "pair.redeem", json!({ "code": code }), ACTION_BUDGET).await
    {
        Ok(result) => result,
        Err(error) => return group_failure(error),
    };
    if let Some(mut config) = load_client_config(&app.data) {
        config.role = Some(
            result
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("admin")
                .to_owned(),
        );
        if config.local_admin != Some(true) {
            config.local_admin = Some(false);
        }
        if let Err(error) = save_client_config(&app.data, &config) {
            eprintln!("summrise-device: could not save the group client config: {error}");
        }
    }
    json_ok(result)
}

/// `POST /api/group/rename {name}`: rename the group (admin only at the host).
pub(super) async fn group_rename(State(app): State<AppState>, body: Bytes) -> Response {
    let object = match parse_json_object(&body) {
        Ok(object) => object,
        Err(response) => return response,
    };
    let name = match parse_name(&object, "group") {
        Ok(name) => name,
        Err(response) => return response,
    };
    let result = match call_group(&app, "rename", json!({ "name": name }), ACTION_BUDGET).await {
        Ok(result) => result,
        Err(error) => return group_failure(error),
    };
    let confirmed = result
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or(name);
    if let Some(mut config) = load_client_config(&app.data) {
        config.group_name = Some(confirmed);
        if let Err(error) = save_client_config(&app.data, &config) {
            eprintln!("summrise-device: could not save the group client config: {error}");
        }
    } else if local_group_available() {
        // A hub whose config was never written (a direct rename without a status read): record
        // the host id so the next status can answer from cache.
        let host = current_host_peer_id(&app).await;
        if let Some(host) = host {
            persist_config(&app, &host, Some(&confirmed), None, true);
        }
    }
    json_ok(result)
}

/// `POST /api/group/leave`: leave the group at the host and clear the local client document. A
/// refused leave (last admin, host protected) keeps the config so the page stays joined.
pub(super) async fn group_leave(State(app): State<AppState>) -> Response {
    let result = match call_group(&app, "leave", json!({}), ACTION_BUDGET).await {
        Ok(result) => result,
        Err(error) => return group_failure(error),
    };
    if let Err(error) = clear_client_config(&app.data) {
        eprintln!("summrise-device: could not clear the group client config after leave: {error}");
        return group_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "storage_error",
            "the group was left, but this machine could not clear its local group record; leave again",
        );
    }
    json_ok(result)
}

// ── Admin writes ─────────────────────────────────────────────────────────────────────────────

/// Every static registry tool name: the tool scope of a fleet token minted from the page, where
/// the operator chooses only a name and whether destructive tools are allowed.
fn all_registry_tools() -> Vec<String> {
    summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools.iter())
        .map(|tool| tool.name.to_owned())
        .collect()
}

/// `POST /api/group/tokens {name, allow_destructive}`: mint one fleet token for the group.
///
/// The page names only the token and consent; the control `POST /tokens` body needs a fleet
/// scope (`device_ids` = every group machine) and a tool list. This handler fills those from the
/// host's `fleet` read and the static registry when the caller did not supply them (a richer
/// caller may pass `device_ids`/`tools`/`expires_in_s` directly). The host still enforces the
/// admin role, validates every device and the tool names, and returns the plaintext token once.
pub(super) async fn group_token_create(State(app): State<AppState>, body: Bytes) -> Response {
    let object = match parse_json_object(&body) {
        Ok(object) => object,
        Err(response) => return response,
    };
    let name = match parse_name(&object, "token") {
        Ok(name) => name,
        Err(response) => return response,
    };
    let allow_destructive = object
        .get("allow_destructive")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let explicit_tools: Vec<String> = object
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|tool| !tool.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let tools = if explicit_tools.is_empty() {
        all_registry_tools()
    } else {
        explicit_tools
    };

    let mut params = serde_json::Map::new();
    params.insert("name".to_owned(), Value::String(name));
    params.insert("tools".to_owned(), json!(tools));
    params.insert(
        "allow_destructive".to_owned(),
        Value::Bool(allow_destructive),
    );

    let explicit_device = object
        .get("device_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|device| !device.is_empty())
        .map(str::to_owned);
    let explicit_ids: Vec<String> = object
        .get("device_ids")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    if let Some(device) = explicit_device {
        // A single-device token is not a fleet token; pass it through for a richer caller, the
        // host's control handler refuses it at the aggregate door.
        params.insert("device_id".to_owned(), Value::String(device));
    } else if !explicit_ids.is_empty() {
        params.insert("device_ids".to_owned(), json!(explicit_ids));
    } else {
        // The page's fleet token: every machine the group currently lists.
        let fleet = match call_group(&app, "fleet", json!({}), READ_BUDGET).await {
            Ok(fleet) => fleet,
            Err(error) => return group_failure(error),
        };
        let mut ids: Vec<String> = fleet
            .get("machines")
            .and_then(Value::as_array)
            .map(|machines| {
                machines
                    .iter()
                    .filter_map(|machine| machine.get("id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            return group_error(
                StatusCode::CONFLICT,
                "no_machines",
                "the group lists no machines to scope a fleet token to",
            );
        }
        params.insert("device_ids".to_owned(), json!(ids));
    }
    if let Some(expires) = object.get("expires_in_s").and_then(Value::as_u64) {
        params.insert("expires_in_s".to_owned(), json!(expires));
    }

    match call_group(&app, "tokens.create", Value::Object(params), ACTION_BUDGET).await {
        Ok(result) => json_ok(result),
        Err(error) => group_failure(error),
    }
}

/// `DELETE /api/group/tokens/:id`: revoke one AI token (admin only at the host).
pub(super) async fn group_token_revoke(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let id = id.trim();
    if id.is_empty()
        || id.chars().count() > MAX_ID_CHARS
        || id
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '/')
    {
        return group_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the token id is not a well-formed id",
        );
    }
    match call_group(&app, "tokens.revoke", json!({ "id": id }), ACTION_BUDGET).await {
        Ok(result) => json_ok(result),
        Err(error) => group_failure(error),
    }
}

/// `POST /api/group/machines/:id/remove`: remove one machine from the group (admin only at the
/// host; the host and the last admin are protected there).
pub(super) async fn group_machine_remove(
    State(app): State<AppState>,
    Path(id): Path<String>,
) -> Response {
    let id = id.trim();
    if id.is_empty()
        || id.chars().count() > MAX_ID_CHARS
        || id
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '/')
    {
        return group_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "the machine id is not a well-formed id",
        );
    }
    match call_group(
        &app,
        "machines.remove",
        json!({ "device": id }),
        ACTION_BUDGET,
    )
    .await
    {
        Ok(result) => json_ok(result),
        Err(error) => group_failure(error),
    }
}

// ── Page remote MCP call ─────────────────────────────────────────────────────────────────────

/// Turn the host's `mcp` result into the page's response. The contract is the target's raw
/// JSON-RPC response; a host that reports `{status, body, content_type}` (an HTTP-shaped answer)
/// is relayed with that status/body unchanged.
fn relay_mcp_result(result: Value) -> Response {
    if let Some(object) = result.as_object() {
        if let Some(status) = object.get("status").and_then(Value::as_u64) {
            let status = StatusCode::from_u16(status as u16).unwrap_or(StatusCode::BAD_GATEWAY);
            if let Some(body) = object.get("body") {
                return telemetry_body(
                    status,
                    body,
                    object.get("content_type").and_then(Value::as_str),
                );
            }
        }
        if object.contains_key("jsonrpc")
            || object.contains_key("result")
            || object.contains_key("error")
        {
            return json_ok(result);
        }
    }
    json_ok(result)
}

/// One response carrying a JSON value or an already-serialized text body with an optional
/// content type (the host's relayed `/mcp/all` answer).
fn telemetry_body(status: StatusCode, body: &Value, content_type: Option<&str>) -> Response {
    let mut response = match body.as_str() {
        Some(text) => (status, text.to_owned()).into_response(),
        None => (status, Json(body.clone())).into_response(),
    };
    if let Some(content_type) = content_type {
        if let Ok(value) = HeaderValue::from_str(content_type) {
            response.headers_mut().insert(header::CONTENT_TYPE, value);
        }
    }
    response
}

/// `POST /api/group/mcp`: one remote machine tool call for the local page.
///
/// The page (same-origin, no credential) sends `{device_id, poll?, request}`. The mesh peer is the
/// authority: this route accepts no `Authorization` header and no `grant`/`token`/`principal`
/// field (`400 unsupported_authority`), and the target is named only by `device_id` (a second
/// `params.arguments.device` selector is refused). The group op `mcp` carries `page:true` and no
/// fleet token; the host mints member authority for exactly this call. The answer is the target's
/// raw JSON-RPC response (`terminalClassifyBody` reads it), or a closed error object the page's
/// terminal classifier names.
pub(super) async fn group_mcp(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if headers.contains_key(header::AUTHORIZATION) {
        return group_error(
            StatusCode::BAD_REQUEST,
            "unsupported_authority",
            "the page's group proxy takes no Authorization header; the mesh peer is the authority",
        );
    }
    let object = match parse_json_object(&body) {
        Ok(object) => object,
        Err(response) => return response,
    };
    for key in [
        "grant",
        "token",
        "principal",
        "fleet_token",
        "authorization",
        "operator_token",
    ] {
        if object.contains_key(key) {
            return group_error(
                StatusCode::BAD_REQUEST,
                "unsupported_authority",
                format!(
                    "the page's group proxy takes no {key} field; the mesh peer is the authority"
                ),
            );
        }
    }
    let device = object
        .get("device_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if device.is_empty()
        || device.chars().count() > MAX_ID_CHARS
        || device.chars().any(char::is_control)
    {
        return group_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "device_id is required and names one group machine",
        );
    }
    let Some(request) = object.get("request").filter(|value| value.is_object()) else {
        return group_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "request must be one JSON-RPC request object",
        );
    };
    if request.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || request.get("method").and_then(Value::as_str).is_none()
    {
        return group_error(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "request must be a JSON-RPC 2.0 request with a method",
        );
    }
    if request.pointer("/params/arguments/device").is_some() {
        return group_error(
            StatusCode::BAD_REQUEST,
            "device_in_wrapper",
            "name the target only in device_id; params.arguments.device is refused",
        );
    }
    // A notification has no response; accept it without dialing, as the MCP doors do.
    if request.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }
    // Hostless: one direct hop to the target under a page caller grant (no host, no relay).
    if direct_mcp::enabled_for(&app.data) {
        // An unjoined device has no canonical group state to route a page call: answer the
        // local-only contract's 409 `not_joined` before the direct path (no token read, no
        // dial), matching the legacy no-config answer. `/mcp/all` keeps its own 503 refusal.
        let joined = direct_mcp::joined_for(&app.data)
            || local_group_available()
            || load_client_config(&app.data).is_some();
        if !joined {
            return group_error(
                StatusCode::CONFLICT,
                "not_joined",
                "this device is not in a group; use /api/local/mcp for this machine",
            );
        }
        let page_holder = direct_mcp::page_holder_from_header(&headers);
        return direct_mcp::caller::page_mcp(page_holder.as_deref(), device, request).await;
    }
    let params = json!({ "device": device, "request": request, "page": true });
    // The request rides one group frame: refuse what cannot fit before dialing (413), rather than
    // letting the mesh frame cap surface as a retryable host outage.
    if let Some(bytes) = group_mcp_frame_over_budget(&params) {
        return group_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!(
                "{GROUP_FRAME_LIMIT_MESSAGE} (the group request frame is {bytes} bytes; the limit is {GROUP_FRAME_LIMIT})"
            ),
        );
    }
    let budget = mcp_budget(request);
    match call_group(&app, "mcp", params, budget).await {
        Ok(result) => relay_mcp_result(result),
        Err(error) => mcp_failure(error),
    }
}

// ── Local `/mcp/all` fleet-token gateway ──────────────────────────────────────────────────────

/// A `WWW-Authenticate` challenge plus the `/mcp/all` closed error body.
fn gateway_unauthorized(challenge: &str, code: &str, message: &str) -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": code, "message": message })),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(challenge) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// The gateway's own closed error: `{"error":"<code>","message":"<sentence>"}`, matching the
/// entry aggregate door's wire shape (the AI client's parser reads `error`/`message`).
fn gateway_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let mut response = json_status(status, json!({ "error": code, "message": message.into() }));
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}

fn jsonrpc_failure(status: StatusCode, id: Value, code: i64, message: &str) -> Response {
    json_status(
        status,
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    )
}

/// Content-Type must be `application/json` (parameters allowed); a missing header is not JSON.
fn content_type_is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false)
}

/// Accept must allow JSON; an absent Accept is `*/*` by HTTP's rule.
fn accept_allows_json(headers: &HeaderMap) -> bool {
    let Some(accept) = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
    else {
        return true;
    };
    accept.split(',').any(|media| {
        let media = media.split(';').next().unwrap_or("").trim();
        media.eq_ignore_ascii_case("application/json")
            || media == "*/*"
            || media.eq_ignore_ascii_case("application/*")
    })
}

/// Validate the fleet token's **shape** only: `Authorization: Bearer srm_<64 lowercase hex>`.
/// The host validates the record, epoch and scope. A token value is never echoed or logged.
#[allow(clippy::result_large_err)]
fn fleet_bearer(headers: &HeaderMap) -> Result<String, Response> {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return Err(gateway_unauthorized(
            BEARER_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the request carried no bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return Err(gateway_unauthorized(
            BEARER_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the Authorization header is not a Bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    };
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return Err(gateway_unauthorized(
            BEARER_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the Authorization header is not a Bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    }
    let token = token.trim();
    let well_formed = token.len() == FLEET_TOKEN_LEN
        && token.starts_with("srm_")
        && token.as_bytes()[4..]
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if !well_formed {
        return Err(gateway_unauthorized(
            INVALID_TOKEN_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the bearer value is not a fleet token (srm_…). Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    }
    Ok(token.to_owned())
}

/// Map one host refusal from the `mcp` op onto the gateway's HTTP answer. The token families
/// become 401 (the AI client's parser reads that); a target refusal keeps its own status; an
/// unreachable target is 503 with `Retry-After`.
fn gateway_host_failure(code: &str, message: &str) -> Response {
    let token_family = matches!(
        code,
        "unauthorized"
            | "invalid_token"
            | "token_invalid"
            | "token_unknown"
            | "token_revoked"
            | "token_expired"
            | "stale_epoch"
            | "api_token_wrong_endpoint"
            | "api_token_device_mismatch"
            | "missing_token"
            | "not_an_aggregate_token"
    );
    if token_family {
        let mut response = gateway_unauthorized(INVALID_TOKEN_CHALLENGE, "unauthorized", message);
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        return response;
    }
    let status = host_status(code);
    let body = json!({ "error": code, "message": message });
    let mut response = json_status(status, body);
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}

fn gateway_failure(error: GroupCallError) -> Response {
    // A host that is down, times out, or is not serving group RPC yet (boot window / no group
    // backend) is one retryable `host_unreachable`, never "not joined" or a host-specific code.
    if is_unreachable(&error) {
        return gateway_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "host_unreachable",
            error.message(),
        );
    }
    match &error {
        GroupCallError::NoConfig => gateway_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_joined",
            "this device is not in a group; /mcp/all needs the group host",
        ),
        GroupCallError::Protocol(_) => {
            gateway_error(StatusCode::BAD_GATEWAY, "group_protocol", error.message())
        }
        GroupCallError::Host { code, message } => gateway_host_failure(code, message),
        GroupCallError::NoMesh | GroupCallError::Timeout | GroupCallError::Unreachable(_) => {
            unreachable!("the is_unreachable branch returned above")
        }
    }
}

/// Turn the host's `mcp` result into the gateway's HTTP response: a host `{status, body,
/// content_type}` answer is relayed byte-for-byte in meaning (status, JSON or text body and
/// content type), with the aggregate door's `invalid_token` challenge on any 401; a raw JSON-RPC
/// object is `200` JSON.
fn gateway_result(result: Value) -> Response {
    if let Some(object) = result.as_object() {
        if let Some(status) = object.get("status").and_then(Value::as_u64) {
            let status = StatusCode::from_u16(status as u16).unwrap_or(StatusCode::BAD_GATEWAY);
            if let Some(body) = object.get("body") {
                let mut response = telemetry_body(
                    status,
                    body,
                    object.get("content_type").and_then(Value::as_str),
                );
                if status == StatusCode::UNAUTHORIZED {
                    response.headers_mut().insert(
                        header::WWW_AUTHENTICATE,
                        HeaderValue::from_static(INVALID_TOKEN_CHALLENGE),
                    );
                }
                // The aggregate door's 503 carries `Retry-After` (from `retry_after_ms`); the
                // hook relays only the body, so the gateway restores the header from the body.
                if status == StatusCode::SERVICE_UNAVAILABLE {
                    if let Some(ms) = body.get("retry_after_ms").and_then(Value::as_u64) {
                        let seconds = ms.div_ceil(1_000).max(1).to_string();
                        if let Ok(value) = HeaderValue::from_str(&seconds) {
                            response.headers_mut().insert(header::RETRY_AFTER, value);
                        }
                    }
                }
                return response;
            }
        }
        if object.contains_key("jsonrpc")
            || object.contains_key("result")
            || object.contains_key("error")
        {
            return json_ok(result);
        }
    }
    json_ok(result)
}

/// `POST /mcp/all` on the local loopback listener: the AI-client fleet-token gateway.
///
/// Programmatic door: the outer loopback-peer/loopback-`Host` layer covers it; it is **not** under
/// the browser same-origin gate and **not** under the install-token gate. Body cap 8 MiB (the
/// same bound `/mcp` carries); declared length is refused before reading. The request is
/// forwarded as group op `mcp` with `{fleet_token, request, page:false}`; the host validates the
/// token, epoch and scope, routes to the target and audits both ends.
pub(super) async fn gateway_mcp_all(State(app): State<AppState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;

    // Body bound: the declared length first, then the collected bytes (8 MiB).
    if let Some(declared) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if declared > MAX_BODY_BYTES as u64 {
            return gateway_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                format!(
                    "the request body is {declared} bytes; the /mcp/all limit is {MAX_BODY_BYTES}"
                ),
            );
        }
    }
    let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return gateway_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                format!("the request body exceeds the /mcp/all limit of {MAX_BODY_BYTES} bytes"),
            )
        }
    };

    // Not in a group: answer before reading a token or dialing (no token oracle, no dial).
    let joined = direct_mcp::joined_for(&app.data)
        || local_group_available()
        || load_client_config(&app.data).is_some();
    if !joined {
        return gateway_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_joined",
            "this device is not in a group; /mcp/all needs the group host",
        );
    }

    // The aggregate door's HTTP shape gates, unchanged.
    if !content_type_is_json(&headers) {
        return gateway_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "this is the MCP door at /mcp/all; POST a JSON-RPC body with Content-Type: application/json",
        );
    }
    if !accept_allows_json(&headers) {
        return gateway_error(
            StatusCode::NOT_ACCEPTABLE,
            "not_acceptable",
            "this is the MCP door at /mcp/all; Accept must allow application/json",
        );
    }

    // The fleet token, by shape only; the host validates the record, epoch and scope.
    let token = match fleet_bearer(&headers) {
        Ok(token) => token,
        Err(response) => return response,
    };

    // Parse and shape-check the JSON-RPC request before dialing.
    let request: Value = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(_) => {
            return jsonrpc_failure(StatusCode::BAD_REQUEST, Value::Null, -32700, "parse error")
        }
    };
    let Some(object) = request.as_object() else {
        return jsonrpc_failure(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "invalid request",
        );
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return jsonrpc_failure(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "invalid request",
        );
    }
    let Some(id) = object.get("id").cloned() else {
        // A notification has no response and no work; accept it as the aggregate door does.
        return StatusCode::ACCEPTED.into_response();
    };
    if object.get("method").and_then(Value::as_str).is_none() {
        return jsonrpc_failure(StatusCode::BAD_REQUEST, id, -32600, "invalid request");
    }

    // Hostless: validate the fleet token locally, resolve the target and call it directly.
    if direct_mcp::enabled_for(&app.data) {
        return direct_mcp::caller::fleet_mcp(&token, &request).await;
    }
    let budget = mcp_budget(&request);
    let params = json!({
        "fleet_token": token,
        "request": request,
        "page": false,
    });
    // The forward rides one group frame: a request that cannot fit is a closed 413, never a
    // retryable host outage.
    if let Some(bytes) = group_mcp_frame_over_budget(&params) {
        return gateway_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!(
                "{GROUP_FRAME_LIMIT_MESSAGE} (the group request frame is {bytes} bytes; the limit is {GROUP_FRAME_LIMIT})"
            ),
        );
    }
    match call_group(&app, "mcp", params, budget).await {
        Ok(result) => gateway_result(result),
        Err(error) => gateway_failure(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::group_client::{set_test_dial, set_test_local_call, TestSeam};
    use crate::http::tests::{fixture, get, send, send_raw, token_hex, Fixture};
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::Request as HttpRequest;
    use serde_json::json;
    use std::net::SocketAddr;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use tower::ServiceExt;

    const HOST: &str = "aa11";

    fn host_peer() -> String {
        HOST.repeat(16)
    }

    fn member_peer() -> String {
        "bb22".repeat(16)
    }

    /// A positive `{"group":{"ok":true,...}}` envelope for the fake host.
    fn ok(op: &str, result: Value) -> Value {
        json!({ "group": { "ok": true, "op": op, "id": 1, "result": result } })
    }

    /// A closed host refusal envelope.
    fn refused(op: &str, code: &str, message: &str) -> Value {
        json!({
            "group": {
                "ok": false, "op": op, "id": 1,
                "error": { "code": code, "message": message }
            }
        })
    }

    /// The parsed refusal a dial answers with: the same `GroupCallError::Host` the client's
    /// envelope parser produces from a real `{"ok":false,…}` answer.
    fn host_refusal(code: &str, message: &str) -> Result<Value, GroupCallError> {
        Err(GroupCallError::Host {
            code: code.to_owned(),
            message: message.to_owned(),
        })
    }

    fn host_status_result() -> Value {
        json!({
            "joined": true,
            "group": { "name": "Local", "id": "cc33".repeat(16), "host": host_peer(), "role": "admin" },
            "role": "admin",
            "hub_peer_id": host_peer(),
            "workspace_id": "cc33".repeat(16),
            "grant_epoch": 7,
            "online": 1,
            "total": 2,
            "version": "2.2.0",
            "machines": [
                { "id": host_peer(), "name": "HUB", "role": "admin", "online": true,
                  "last_seen_ms": 1_700_000_000_000u64, "version": "2.2.0", "registered_at_ms": 1 },
                { "id": member_peer(), "name": "MEMBER", "role": "member", "online": false,
                  "last_seen_ms": 1_700_000_000_000u64, "version": "2.2.0", "registered_at_ms": 2 }
            ]
        })
    }

    /// A fixture with a fixed local port so the `mcp` endpoints in a status body are stable.
    fn ported_fixture(label: &str) -> Fixture {
        let mut fixture = fixture(label, Some(&token_hex()));
        fixture.config.port = 7737;
        fixture
    }

    fn write_member_config(fixture: &Fixture, group_name: Option<&str>) {
        save_client_config(
            &fixture.config.data,
            &GroupClientConfig {
                host_peer_id: host_peer(),
                group_name: group_name.map(str::to_owned),
                role: group_name.map(|_| "member".to_owned()),
                local_admin: Some(false),
            },
        )
        .expect("the fixture config saves");
    }

    fn post_json(uri: &str, body: Value) -> HttpRequest<Body> {
        HttpRequest::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .expect("the request builds")
    }

    fn delete_json(uri: &str) -> HttpRequest<Body> {
        HttpRequest::builder()
            .method("DELETE")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::empty())
            .expect("the request builds")
    }

    fn gateway_post(body: &str, token: Option<&str>) -> HttpRequest<Body> {
        let mut builder = HttpRequest::builder()
            .method("POST")
            .uri("/mcp/all")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json");
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        builder
            .body(Body::from(body.to_owned()))
            .expect("the gateway request builds")
    }

    fn fleet_token() -> String {
        format!("srm_{}", "ab".repeat(32))
    }

    fn rpc_call() -> Value {
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "state.get", "arguments": {} }
        })
    }

    /// Send one request and read its status, headers and JSON body (the shared `send` helper
    /// drops the headers a 401 challenge / content-type / Retry-After assertion needs).
    async fn send_with_headers(
        app: axum::Router,
        request: HttpRequest<Body>,
    ) -> (StatusCode, HeaderMap, Value) {
        let response = app.oneshot(request).await.expect("the router answers");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), 16 << 20)
            .await
            .expect("the body is readable");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("the body is JSON")
        };
        (status, headers, value)
    }

    /// One page MCP request body with `pad` `x` bytes in the arguments, and the exact group
    /// `mcp` params `/api/group/mcp` builds from it.
    fn page_pad_request(pad: usize) -> (Value, Value) {
        let mut request = rpc_call();
        request["params"]["arguments"]["pad"] = json!("x".repeat(pad));
        let body = json!({ "device_id": member_peer(), "request": request });
        let params = json!({ "device": member_peer(), "request": request, "page": true });
        (body, params)
    }

    /// One gateway request with `pad` `x` bytes in the arguments, and the exact group `mcp` params
    /// `/mcp/all` builds from it.
    fn gateway_pad_request(pad: usize, token: &str) -> (Value, Value) {
        let mut request = rpc_call();
        request["params"]["arguments"]["pad"] = json!("x".repeat(pad));
        let params = json!({ "fleet_token": token, "request": request, "page": false });
        (request, params)
    }

    /// The largest argument pad whose exact group request frame (with the widest `u64` id) still
    /// fits the 1 MiB mesh frame cap: the just-below boundary of the routes' frame pre-check.
    fn just_below_frame_cap(params_at_zero: &Value) -> usize {
        let base = group_request_frame_bytes("mcp", params_at_zero);
        assert!(base < GROUP_FRAME_LIMIT, "the empty request fits: {base}");
        GROUP_FRAME_LIMIT - base
    }

    // ── Status ──────────────────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn status_without_a_config_is_not_joined() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-status-none");
        let (status, answer) = send(fixture.app(), get("/api/group/status", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer, json!({ "joined": false }), "{answer}");
        // No operator credential is read or set: no cookie, and the route answered without one.
        let response = fixture
            .app()
            .oneshot(get("/api/group/status", None))
            .await
            .expect("the router answers");
        assert!(response.headers().get(header::SET_COOKIE).is_none());
    }

    #[tokio::test]
    async fn a_joined_machine_whose_host_is_down_answers_cached_and_bounded() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-status-down");
        write_member_config(&fixture, Some("Local"));

        let started = Instant::now();
        let (status, answer) = send(fixture.app(), get("/api/group/status", None)).await;
        let elapsed = started.elapsed();
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert!(
            elapsed < READ_BUDGET,
            "the unreachable status is bounded by the read budget: {elapsed:?} >= {READ_BUDGET:?}"
        );
        assert_eq!(answer["joined"], true, "{answer}");
        assert_eq!(answer["reachable"], false, "{answer}");
        assert_eq!(answer["host_peer_id"], host_peer(), "{answer}");
        assert_eq!(answer["group_name"], "Local", "{answer}");
        // `parseGroupInfo` reads the nested group: name, host, role and the MCP endpoints.
        assert_eq!(answer["group"]["name"], "Local", "{answer}");
        assert_eq!(answer["group"]["host"], host_peer(), "{answer}");
        assert_eq!(answer["group"]["role"], "member", "{answer}");
        assert_eq!(
            answer["group"]["mcp"]["local"], "http://127.0.0.1:7737/mcp",
            "{answer}"
        );
        assert_eq!(
            answer["group"]["mcp"]["group"], "http://127.0.0.1:7737/mcp/all",
            "{answer}"
        );
        assert_eq!(answer["group"]["members"], json!([]), "{answer}");
    }

    #[tokio::test]
    async fn an_auto_join_candidate_whose_host_is_down_is_not_joined_yet() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-status-candidate");
        write_member_config(&fixture, None);
        let (status, answer) = send(fixture.app(), get("/api/group/status", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["joined"], false, "{answer}");
        assert_eq!(answer["reachable"], false, "{answer}");
        assert_eq!(answer["host_peer_id"], host_peer(), "{answer}");
    }

    #[tokio::test]
    async fn status_joined_from_an_in_process_host_shapes_the_page_contract_and_saves_config() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-status-host");
        set_test_local_call(Arc::new(|request| {
            assert_eq!(request["group"]["op"], "status");
            Some(ok("status", host_status_result()))
        }));

        let (status, answer) = send(fixture.app(), get("/api/group/status", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["joined"], true, "{answer}");
        assert_eq!(answer["reachable"], true, "{answer}");
        assert_eq!(answer["host_peer_id"], host_peer(), "{answer}");
        assert_eq!(answer["group_name"], "Local", "{answer}");
        assert_eq!(answer["role"], "admin", "{answer}");
        assert_eq!(answer["group"]["id"], "cc33".repeat(16), "{answer}");
        assert_eq!(answer["group"]["name"], "Local", "{answer}");
        assert_eq!(answer["group"]["host"], host_peer(), "{answer}");
        assert_eq!(answer["group"]["role"], "admin", "{answer}");
        assert_eq!(
            answer["group"]["mcp"]["group"], "http://127.0.0.1:7737/mcp/all",
            "{answer}"
        );
        let members = answer["group"]["members"]
            .as_array()
            .unwrap_or_else(|| panic!("members are a list: {answer}"));
        assert_eq!(members.len(), 2, "{answer}");
        assert_eq!(members[0]["id"], host_peer(), "{answer}");
        assert_eq!(members[0]["online"], true, "{answer}");
        assert_eq!(members[1]["role"], "member", "{answer}");
        assert_eq!(members[1]["last_seen_ms"], 1_700_000_000_000u64, "{answer}");

        // The hub host's config document is written from the confirmed status.
        let config = load_client_config(&fixture.config.data).expect("the config is saved");
        assert_eq!(config.host_peer_id, host_peer());
        assert_eq!(config.group_name.as_deref(), Some("Local"));
        assert_eq!(config.role.as_deref(), Some("admin"));
        assert_eq!(config.local_admin, Some(true));
    }

    #[tokio::test]
    async fn status_on_a_member_dials_its_host_and_refreshes_the_cached_facts() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-status-member");
        // The candidate has the host id only; the host confirms the role and the name.
        write_member_config(&fixture, None);
        let dialed = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let recorded = Arc::clone(&dialed);
        set_test_dial(Arc::new(move |host, request| {
            recorded.lock().unwrap().push((
                host.to_owned(),
                request["group"]["op"].as_str().unwrap_or("").to_owned(),
            ));
            Ok(host_status_result())
        }));

        let (status, answer) = send(fixture.app(), get("/api/group/status", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["joined"], true, "{answer}");
        assert_eq!(answer["reachable"], true, "{answer}");
        assert_eq!(answer["role"], "admin", "{answer}");
        assert_eq!(
            *dialed.lock().unwrap(),
            vec![(host_peer(), "status".to_owned())],
            "the member dials the configured host peer id"
        );
        let config = load_client_config(&fixture.config.data).expect("the config is updated");
        assert_eq!(config.host_peer_id, host_peer());
        assert_eq!(config.group_name.as_deref(), Some("Local"));
        assert_eq!(config.role.as_deref(), Some("admin"));
        assert_eq!(config.local_admin, Some(false));
    }

    #[tokio::test]
    async fn status_for_a_removed_member_is_not_joined_again() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-status-removed");
        write_member_config(&fixture, Some("Local"));
        set_test_dial(Arc::new(|_, _| {
            host_refusal("not_a_member", "this device is not a member of the group")
        }));
        let (status, answer) = send(fixture.app(), get("/api/group/status", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["joined"], false, "{answer}");
        // The stale config is left for the operator to re-join or leave; status stays honest.
        assert!(load_client_config(&fixture.config.data).is_some());
    }

    // ── Actions ─────────────────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn create_on_a_plain_member_is_refused_group_host_required() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-create-member");
        let (status, answer) = send(
            fixture.app(),
            post_json("/api/group/create", json!({ "name": "Home" })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["error"]["code"], "group_host_required", "{answer}");
        assert!(
            answer["message"].as_str().is_some_and(|m| !m.is_empty()),
            "{answer}"
        );
        assert!(load_client_config(&fixture.config.data).is_none());
    }

    #[tokio::test]
    async fn create_on_the_host_renames_the_local_group_and_returns_the_admin_membership() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-create-host");
        let mut status_result = host_status_result();
        status_result["group"]["name"] = json!("Old");
        status_result["role"] = json!("admin");
        let renamed = Arc::new(Mutex::new(Vec::<String>::new()));
        let seen = Arc::clone(&renamed);
        set_test_local_call(Arc::new(move |request| {
            let op = request["group"]["op"].as_str().unwrap_or("");
            match op {
                "status" => {
                    let mut result = status_result.clone();
                    if !seen.lock().unwrap().is_empty() {
                        result["group"]["name"] = json!("Home");
                    }
                    Some(ok("status", result))
                }
                "rename" => {
                    seen.lock().unwrap().push(
                        request["group"]["params"]["name"]
                            .as_str()
                            .unwrap_or("")
                            .to_owned(),
                    );
                    Some(ok("rename", json!({ "name": "Home" })))
                }
                other => panic!("unexpected op {other}"),
            }
        }));

        let (status, answer) = send(
            fixture.app(),
            post_json("/api/group/create", json!({ "name": "Home" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["joined"], true, "{answer}");
        assert_eq!(answer["group"]["name"], "Home", "{answer}");
        assert_eq!(answer["role"], "admin", "{answer}");
        assert_eq!(*renamed.lock().unwrap(), vec!["Home".to_owned()]);
        let config = load_client_config(&fixture.config.data).expect("the host config is saved");
        assert_eq!(config.group_name.as_deref(), Some("Home"));
        assert_eq!(config.local_admin, Some(true));
    }

    #[tokio::test]
    async fn join_validates_its_input_and_saves_the_config_on_success() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-join");
        let host = host_peer();
        let dialed = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let recorded = Arc::clone(&dialed);
        let host_in_reply = host.clone();
        set_test_dial(Arc::new(move |target, request| {
            recorded
                .lock()
                .unwrap()
                .push((target.to_owned(), request["group"]["params"].clone()));
            Ok(json!({
                "joined": true,
                "role": "member",
                "group": { "name": "Home", "id": "dd44".repeat(16), "host": host_in_reply, "role": "member" },
                "hub_peer_id": host_in_reply,
                "workspace_id": "dd44".repeat(16),
                "grant_epoch": 1
            }))
        }));

        // Bad address shape and a missing code are refused before any dial.
        let (status, answer) = send(
            fixture.app(),
            post_json(
                "/api/group/join",
                json!({ "host": "100.85.163.159:8443", "code": "abc" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "invalid_host", "{answer}");
        let (status, answer) = send(
            fixture.app(),
            post_json("/api/group/join", json!({ "host": host })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "invalid_code", "{answer}");
        assert!(
            dialed.lock().unwrap().is_empty(),
            "no dial for malformed join input"
        );

        // A well-formed join dials the named host with {code} and saves the confirmed facts.
        let (status, answer) = send(
            fixture.app(),
            post_json(
                "/api/group/join",
                json!({ "host": host, "code": "0123456789abcdef0123456789abcdef" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["joined"], true, "{answer}");
        assert_eq!(answer["group"]["name"], "Home", "{answer}");
        assert_eq!(answer["host_peer_id"], host, "{answer}");
        assert_eq!(
            *dialed.lock().unwrap(),
            vec![(
                host.clone(),
                json!({ "code": "0123456789abcdef0123456789abcdef" })
            )]
        );
        let config = load_client_config(&fixture.config.data).expect("the config is saved");
        assert_eq!(config.host_peer_id, host);
        assert_eq!(config.group_name.as_deref(), Some("Home"));
        assert_eq!(config.role.as_deref(), Some("member"));
        assert_eq!(config.local_admin, Some(false));

        // The `host_peer_id` alias is accepted too.
        let (status, answer) = send(
            fixture.app(),
            post_json(
                "/api/group/join",
                json!({ "host_peer_id": host, "code": "0123456789abcdef0123456789abcdef" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }

    #[tokio::test]
    async fn join_refusals_are_mapped_and_never_save_a_config() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-join-refused");
        set_test_dial(Arc::new(|_, _| {
            host_refusal(
                "not_enrolled",
                "this machine is not registered in the group host's workspace",
            )
        }));
        let (status, answer) = send(
            fixture.app(),
            post_json(
                "/api/group/join",
                json!({ "host": host_peer(), "code": "abc123" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["error"]["code"], "not_enrolled", "{answer}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|message| message.contains("not registered")),
            "the page reads the host's own sentence: {answer}"
        );
        assert!(load_client_config(&fixture.config.data).is_none());
    }

    #[tokio::test]
    async fn admin_actions_proxy_to_the_host_and_carry_the_host_address() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-actions");
        let seen = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let recorded = Arc::clone(&seen);
        set_test_local_call(Arc::new(move |request| {
            let op = request["group"]["op"].as_str().unwrap_or("").to_owned();
            let params = request["group"]["params"].clone();
            recorded.lock().unwrap().push((op.clone(), params.clone()));
            let result = match op.as_str() {
                "status" => host_status_result(),
                "enroll" => {
                    json!({ "code": "0123456789abcdef0123456789abcdef", "expires_at_ms": 1_700_000_600_000u64 })
                }
                "pair" => {
                    json!({ "code": "fedcba9876543210fedcba9876543210", "expires_at_ms": 1_700_000_300_000u64 })
                }
                "pair.redeem" => json!({ "role": "admin" }),
                "rename" => json!({ "name": params["name"].clone() }),
                "leave" => json!({ "left": true, "role": "member" }),
                "machines.remove" => {
                    json!({ "removed": params["device"].clone(), "control_removed": true })
                }
                "epoch" => {
                    json!({ "epoch": 7, "grant_epoch": 7, "state": "active", "custody": "host", "updated_at_ms": 1_700_000_000_000u64 })
                }
                "fleet" => json!({ "machines": [], "online": 0, "total": 0 }),
                "tokens.list" => json!({ "tokens": [] }),
                "tokens.revoke" => json!({ "revoked": true, "id": params["id"].clone() }),
                other => return Some(refused(other, "unknown_op", "unknown op")),
            };
            Some(ok(&op, result))
        }));

        let app = fixture.app();

        // enroll / pair: minted code + the host's peer id on the page's Host address line.
        let (status, answer) = send(app.clone(), post_json("/api/group/enroll", json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer["code"], "0123456789abcdef0123456789abcdef",
            "{answer}"
        );
        assert_eq!(answer["host"], host_peer(), "{answer}");
        let (status, answer) = send(app.clone(), post_json("/api/group/pair", json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer["code"], "fedcba9876543210fedcba9876543210",
            "{answer}"
        );
        assert_eq!(answer["host"], host_peer(), "{answer}");

        // pair.redeem promotes the cached role to admin.
        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/pair/redeem",
                json!({ "code": "fedcba9876543210fedcba9876543210" }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["role"], "admin", "{answer}");

        // rename updates the cached group name.
        let (status, answer) = send(
            app.clone(),
            post_json("/api/group/rename", json!({ "name": "Home" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["name"], "Home", "{answer}");
        assert_eq!(
            load_client_config(&fixture.config.data)
                .and_then(|config| config.group_name)
                .as_deref(),
            Some("Home")
        );

        // epoch / fleet / tokens.list pass the host's document through.
        let (status, answer) = send(app.clone(), get("/api/group/epoch", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["epoch"], 7, "{answer}");
        let (status, answer) = send(app.clone(), get("/api/group/tokens", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["tokens"], json!([]), "{answer}");
        let (status, answer) = send(app.clone(), delete_json("/api/group/tokens/tok-9")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["revoked"], true, "{answer}");
        let device = member_peer();
        let (status, answer) = send(
            app.clone(),
            post_json(&format!("/api/group/machines/{device}/remove"), json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["removed"], device, "{answer}");

        // leave clears the local config after the host accepts it.
        let (status, answer) = send(app.clone(), post_json("/api/group/leave", json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["left"], true, "{answer}");
        assert!(load_client_config(&fixture.config.data).is_none());

        // The proxy sent exactly the contract ops/params (the host owns gates and audit).
        let ops: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(op, _)| op.clone())
            .collect();
        assert_eq!(
            ops,
            vec![
                "enroll",
                "status",
                "pair",
                "pair.redeem",
                "rename",
                "epoch",
                "tokens.list",
                "tokens.revoke",
                "machines.remove",
                "leave",
            ]
        );
        let calls = seen.lock().unwrap().clone();
        assert_eq!(
            calls[3].1,
            json!({ "code": "fedcba9876543210fedcba9876543210" })
        );
        assert_eq!(calls[4].1, json!({ "name": "Home" }));
        assert_eq!(calls[7].1, json!({ "id": "tok-9" }));
        assert_eq!(calls[8].1, json!({ "device": device }));
    }

    #[tokio::test]
    async fn admin_refusals_map_to_403_and_a_last_admin_leave_keeps_the_config() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-refusals");
        write_member_config(&fixture, Some("Local"));
        set_test_dial(Arc::new(|_, request| {
            let op = request["group"]["op"].as_str().unwrap_or("");
            match op {
                "enroll" => host_refusal("admin_required", "only a group admin can do that"),
                "leave" => host_refusal("last_admin", "the last admin cannot leave the group"),
                _ => Ok(json!({})),
            }
        }));
        let app = fixture.app();

        let (status, answer) = send(app.clone(), post_json("/api/group/enroll", json!({}))).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"]["code"], "admin_required", "{answer}");
        assert!(answer["message"]
            .as_str()
            .is_some_and(|m| m.contains("only a group admin")));

        let (status, answer) = send(app.clone(), post_json("/api/group/leave", json!({}))).await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["error"]["code"], "last_admin", "{answer}");
        assert!(
            load_client_config(&fixture.config.data).is_some(),
            "a refused leave keeps the membership cached"
        );
    }

    #[tokio::test]
    async fn a_member_whose_host_is_unreachable_gets_host_unreachable() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-unreachable");
        write_member_config(&fixture, Some("Local"));
        let app = fixture.app();
        for route in [
            "/api/group/fleet",
            "/api/group/audit",
            "/api/group/tokens",
            "/api/group/epoch",
        ] {
            let (status, answer) = send(app.clone(), get(route, None)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{route}: {answer}");
            assert_eq!(
                answer["error"]["code"], "host_unreachable",
                "{route}: {answer}"
            );
            assert!(
                answer["error"]["message"].as_str().is_some(),
                "{route}: {answer}"
            );
        }
        let (status, answer) = send(app.clone(), post_json("/api/group/enroll", json!({}))).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
        assert_eq!(answer["error"]["code"], "host_unreachable", "{answer}");
    }

    #[tokio::test]
    async fn token_create_fills_the_control_body_for_a_fleet_token() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-token-create");
        let seen = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let recorded = Arc::clone(&seen);
        set_test_local_call(Arc::new(move |request| {
            let op = request["group"]["op"].as_str().unwrap_or("").to_owned();
            let params = request["group"]["params"].clone();
            recorded.lock().unwrap().push((op.clone(), params.clone()));
            let result = match op.as_str() {
                "status" => host_status_result(),
                "fleet" => json!({
                    "machines": [
                        { "id": host_peer(), "name": "HUB", "role": "admin", "online": true,
                          "last_seen_ms": 1u64, "version": "2.2.0", "registered_at_ms": 1 },
                        { "id": member_peer(), "name": "MEMBER", "role": "member", "online": true,
                          "last_seen_ms": 2u64, "version": "2.2.0", "registered_at_ms": 2 }
                    ],
                    "online": 2, "total": 2
                }),
                "tokens.create" => json!({
                    "id": "ee55".repeat(32), "name": params["name"].clone(), "kind": "fleet",
                    "device_ids": params["device_ids"].clone(), "allow_destructive": params["allow_destructive"].clone(),
                    "created_at_ms": 1u64, "token": format!("srm_{}", "cd".repeat(32))
                }),
                other => return Some(refused(other, "unknown_op", "unknown op")),
            };
            Some(ok(&op, result))
        }));

        let app = fixture.app();
        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/tokens",
                json!({ "name": "workstation agent", "allow_destructive": true }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer["token"],
            format!("srm_{}", "cd".repeat(32)),
            "{answer}"
        );
        assert_eq!(answer["name"], "workstation agent", "{answer}");

        let calls = seen.lock().unwrap().clone();
        let create = calls
            .iter()
            .find(|(op, _)| op == "tokens.create")
            .map(|(_, params)| params.clone())
            .unwrap_or_else(|| panic!("tokens.create was sent: {calls:?}"));
        assert_eq!(
            create["device_ids"],
            json!([host_peer(), member_peer()]),
            "a fleet token covers every group machine: {create}"
        );
        assert_eq!(create["allow_destructive"], true, "{create}");
        let tools = create["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("the tool scope is a list: {create}"));
        assert!(
            tools.iter().any(|tool| tool == "terminal.create"),
            "the fleet token's tool scope is the static registry: {create}"
        );
        assert!(tools.iter().all(|tool| tool.is_string()), "{create}");

        // A blank name is refused before any host call.
        let before = seen.lock().unwrap().len();
        let (status, answer) =
            send(app, post_json("/api/group/tokens", json!({ "name": "  " }))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "invalid_name", "{answer}");
        assert_eq!(seen.lock().unwrap().len(), before);
    }

    #[tokio::test]
    async fn token_create_for_a_member_is_403_from_the_host() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-token-member");
        write_member_config(&fixture, Some("Local"));
        set_test_dial(Arc::new(|_, request| {
            let op = request["group"]["op"].as_str().unwrap_or("");
            match op {
                // The fleet read is member-allowed, so the proxy reaches the mint and the host
                // refuses the admin-only op.
                "fleet" => {
                    Ok(json!({ "machines": [ { "id": host_peer() } ], "online": 1, "total": 1 }))
                }
                _ => host_refusal("admin_required", "only a group admin can mint tokens"),
            }
        }));
        let (status, answer) = send(
            fixture.app(),
            post_json("/api/group/tokens", json!({ "name": "agent" })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"]["code"], "admin_required", "{answer}");
    }

    // ── Page remote MCP ─────────────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn page_mcp_forwards_member_authority_and_returns_the_raw_json_rpc_answer() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-page");
        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let recorded = Arc::clone(&seen);
        let rpc_answer = json!({
            "jsonrpc": "2.0", "id": 1,
            "result": { "content": [{ "type": "text", "text": "{\"ok\":true}" }] }
        });
        let answer_body = rpc_answer.clone();
        set_test_local_call(Arc::new(move |request| {
            recorded.lock().unwrap().push(request.clone());
            Some(ok("mcp", answer_body.clone()))
        }));
        let app = fixture.app();
        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/mcp",
                json!({ "device_id": member_peer(), "request": rpc_call() }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer, rpc_answer,
            "the target's JSON-RPC answer crosses unchanged"
        );
        let calls = seen.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        let group = &calls[0]["group"];
        assert_eq!(group["op"], "mcp");
        assert_eq!(group["params"]["device"], member_peer());
        assert_eq!(group["params"]["page"], true);
        assert!(
            group["params"].get("fleet_token").is_none(),
            "page calls carry no AI token"
        );
        assert_eq!(group["params"]["request"], rpc_call());
    }

    #[tokio::test]
    async fn page_mcp_refuses_any_authority_and_a_second_target_selector() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-authority");
        let dialed = Arc::new(Mutex::new(0usize));
        let count = Arc::clone(&dialed);
        set_test_local_call(Arc::new(move |_| {
            *count.lock().unwrap() += 1;
            Some(ok(
                "mcp",
                json!({ "jsonrpc": "2.0", "id": 1, "result": {} }),
            ))
        }));
        let app = fixture.app();

        let with_header = HttpRequest::builder()
            .method("POST")
            .uri("/api/group/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", token_hex()))
            .body(Body::from(
                json!({ "device_id": member_peer(), "request": rpc_call() }).to_string(),
            ))
            .expect("the request builds");
        let (status, answer) = send(app.clone(), with_header).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "unsupported_authority", "{answer}");

        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/mcp",
                json!({ "device_id": member_peer(), "request": rpc_call(), "grant": { "x": 1 } }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "unsupported_authority", "{answer}");

        let mut with_device = rpc_call();
        with_device["params"]["arguments"] = json!({ "device": member_peer() });
        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/mcp",
                json!({ "device_id": member_peer(), "request": with_device }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "device_in_wrapper", "{answer}");

        let (status, answer) = send(
            app.clone(),
            post_json("/api/group/mcp", json!({ "request": rpc_call() })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "invalid_request", "{answer}");

        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/mcp",
                json!({ "device_id": member_peer(), "request": [] }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], "invalid_request", "{answer}");

        assert_eq!(
            *dialed.lock().unwrap(),
            0,
            "no authority-carrying request dials"
        );

        // A notification is accepted without a dial or a body.
        let response = app
            .oneshot(post_json(
                "/api/group/mcp",
                json!({
                    "device_id": member_peer(),
                    "request": { "jsonrpc": "2.0", "method": "notifications/initialized" }
                }),
            ))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("the body is readable");
        assert!(body.is_empty());
        assert_eq!(*dialed.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn page_mcp_maps_not_joined_host_down_and_target_refusals() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-errors");
        let app = fixture.app();

        // Not joined: 409 with the page's actionable sentence, no dial.
        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/mcp",
                json!({ "device_id": member_peer(), "request": rpc_call() }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["error"]["code"], "not_joined", "{answer}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|m| m.contains("/api/local/mcp")),
            "{answer}"
        );

        // Joined, host down: 503 host_unreachable.
        write_member_config(&fixture, Some("Local"));
        let (status, answer) = send(
            app.clone(),
            post_json(
                "/api/group/mcp",
                json!({ "device_id": member_peer(), "request": rpc_call() }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
        assert_eq!(answer["error"]["code"], "host_unreachable", "{answer}");

        // Host refusals from the group MCP hook map through `host_status`: unavailable/control
        // (503), unknown target (404), authority refusals (403), oversize (413), unreachable
        // target (502), malformed request (400).
        let cases = [
            ("unavailable", StatusCode::SERVICE_UNAVAILABLE),
            ("control_unavailable", StatusCode::SERVICE_UNAVAILABLE),
            ("unknown_device", StatusCode::NOT_FOUND),
            ("not_a_member", StatusCode::FORBIDDEN),
            ("workspace_policy_denied", StatusCode::FORBIDDEN),
            ("ambiguous_device", StatusCode::FORBIDDEN),
            ("payload_too_large", StatusCode::PAYLOAD_TOO_LARGE),
            ("frame_too_large", StatusCode::PAYLOAD_TOO_LARGE),
            ("unreachable", StatusCode::BAD_GATEWAY),
            ("bad_gateway", StatusCode::BAD_GATEWAY),
            ("device_in_wrapper", StatusCode::BAD_REQUEST),
            ("invalid_request", StatusCode::BAD_REQUEST),
        ];
        for (code, expected) in cases {
            let code_owned = code.to_owned();
            set_test_dial(Arc::new(move |_, _| {
                host_refusal(
                    &code_owned,
                    &format!("{code_owned}: refused by the group host"),
                )
            }));
            let (status, answer) = send(
                app.clone(),
                post_json(
                    "/api/group/mcp",
                    json!({ "device_id": member_peer(), "request": rpc_call() }),
                ),
            )
            .await;
            assert_eq!(status, expected, "{code}: {answer}");
            assert_eq!(answer["error"]["code"], code, "{answer}");
            assert!(
                answer["message"].as_str().is_some_and(|m| !m.is_empty()),
                "{code}: {answer}"
            );
        }
    }

    /// M1: the fixed 1 MiB mesh frame limit is a closed 413 `payload_too_large` on both MCP
    /// routes, decided before any dial. The boundary is the exact group request frame (the
    /// `{"group":{"op":"mcp",…}}` envelope in one mesh frame, measured with the widest request
    /// id): one byte under dials, one byte over answers 413 and never dials.
    #[tokio::test]
    async fn mcp_routes_refuse_a_group_frame_over_one_mebibyte_before_dialing() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-frame-cap");
        write_member_config(&fixture, Some("Local"));
        let token = fleet_token();
        let dialed = Arc::new(Mutex::new(Vec::<String>::new()));
        let recorded = Arc::clone(&dialed);
        set_test_dial(Arc::new(move |_host, request| {
            recorded
                .lock()
                .unwrap()
                .push(request["group"]["op"].as_str().unwrap_or("").to_owned());
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }))
        }));
        let app = fixture.app();

        // Page route `/api/group/mcp`.
        let page_base = page_pad_request(0).1;
        let page_below = just_below_frame_cap(&page_base);
        let (body, _) = page_pad_request(page_below);
        let (status, answer) = send(app.clone(), post_json("/api/group/mcp", body)).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "a page request just under the frame cap is accepted: {answer}"
        );
        assert_eq!(*dialed.lock().unwrap(), vec!["mcp".to_owned()]);

        let (body, _) = page_pad_request(page_below + 1);
        let (status, answer) = send(app.clone(), post_json("/api/group/mcp", body)).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        assert_eq!(answer["error"]["code"], "payload_too_large", "{answer}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|message| message.contains("1 MiB group MCP frame limit")),
            "{answer}"
        );
        assert_eq!(
            dialed.lock().unwrap().len(),
            1,
            "an over-budget page request never dials"
        );

        // Gateway `/mcp/all`: the same boundary on the forwarded request.
        let gateway_base = gateway_pad_request(0, &token).1;
        let gateway_below = just_below_frame_cap(&gateway_base);
        let (request, _) = gateway_pad_request(gateway_below, &token);
        let (status, answer) = send(
            app.clone(),
            gateway_post(&request.to_string(), Some(&token)),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "a gateway request just under the frame cap is accepted: {answer}"
        );
        assert_eq!(dialed.lock().unwrap().len(), 2);

        let (request, _) = gateway_pad_request(gateway_below + 1, &token);
        let (status, answer) = send(
            app.clone(),
            gateway_post(&request.to_string(), Some(&token)),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        assert_eq!(answer["error"], "payload_too_large", "{answer}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|message| message.contains("1 MiB group MCP frame limit")),
            "{answer}"
        );
        assert_eq!(
            dialed.lock().unwrap().len(),
            2,
            "an over-budget gateway request never dials"
        );
    }

    // ── Local `/mcp/all` gateway ─────────────────────────────────────────────────────────────

    #[tokio::test]
    async fn mcp_all_separates_the_gateway_from_the_install_token_door() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-all-door");
        let app = fixture.app();

        // GET is not a gateway method.
        let (status, _) = send_raw(app.clone(), get("/mcp/all", None)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

        // Not in a group: 503 not_joined (no token oracle, no dial), with or without a bearer.
        let (status, answer) = send(app.clone(), gateway_post(&rpc_call().to_string(), None)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
        assert_eq!(answer["error"], "not_joined", "{answer}");
        let (status, answer) = send(
            app.clone(),
            gateway_post(&rpc_call().to_string(), Some(&fleet_token())),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
        assert_eq!(answer["error"], "not_joined", "{answer}");

        // The install-token `/mcp` door stays exactly as it was: no token is still 401.
        let bare = HttpRequest::builder()
            .method("POST")
            .uri("/mcp")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .body(Body::from(rpc_call().to_string()))
            .expect("the request builds");
        let (status, answer) = send(app, bare).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(answer, json!({ "error": "unauthorized" }), "{answer}");
    }

    #[tokio::test]
    async fn mcp_all_requires_a_well_formed_fleet_token_bearer() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-all-token-shape");
        write_member_config(&fixture, Some("Local"));
        let dialed = Arc::new(Mutex::new(0usize));
        let count = Arc::clone(&dialed);
        set_test_dial(Arc::new(move |_, _| {
            *count.lock().unwrap() += 1;
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} }))
        }));
        let app = fixture.app();
        let body = rpc_call().to_string();

        // Missing Authorization: the bare challenge and the aggregate door's sentence.
        let (status, answer) = send(app.clone(), gateway_post(&body, None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(answer["error"], "unauthorized", "{answer}");
        assert!(
            answer["message"]
                .as_str()
                .is_some_and(|m| m.contains("carried no bearer token")),
            "{answer}"
        );

        // A non-Bearer scheme and a malformed token are refused by shape only.
        for header_value in [
            format!("Basic {}", fleet_token()),
            format!("Bearer {}", "ab".repeat(32)),
            "Bearer srm_short".to_owned(),
            format!("Bearer srm_{}", "AB".repeat(32)),
            format!("Bearer srm_{}zz", "ab".repeat(31)),
        ] {
            let request = HttpRequest::builder()
                .method("POST")
                .uri("/mcp/all")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, header_value.clone())
                .body(Body::from(body.clone()))
                .expect("the request builds");
            let (status, answer) = send(app.clone(), request).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{header_value}: {answer}");
            assert_eq!(answer["error"], "unauthorized", "{header_value}: {answer}");
            assert!(
                !answer.to_string().contains(&"ab".repeat(32)),
                "an error never echoes the bearer: {answer}"
            );
        }
        assert_eq!(*dialed.lock().unwrap(), 0, "a malformed token never dials");

        // The wire gates mirror the aggregate door: JSON content type and a JSON Accept.
        let no_type = HttpRequest::builder()
            .method("POST")
            .uri("/mcp/all")
            .header(header::AUTHORIZATION, format!("Bearer {}", fleet_token()))
            .body(Body::from(body.clone()))
            .expect("the request builds");
        let (status, answer) = send(app.clone(), no_type).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{answer}");
        assert_eq!(answer["error"], "unsupported_media_type", "{answer}");

        let bad_accept = HttpRequest::builder()
            .method("POST")
            .uri("/mcp/all")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "text/event-stream")
            .header(header::AUTHORIZATION, format!("Bearer {}", fleet_token()))
            .body(Body::from(body.clone()))
            .expect("the request builds");
        let (status, answer) = send(app.clone(), bad_accept).await;
        assert_eq!(status, StatusCode::NOT_ACCEPTABLE, "{answer}");
        assert_eq!(answer["error"], "not_acceptable", "{answer}");
        assert_eq!(*dialed.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn mcp_all_forwards_the_token_and_raw_request_then_relays_the_host_status() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-all-forward");
        write_member_config(&fixture, Some("Local"));
        let token = fleet_token();
        let seen = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let recorded = Arc::clone(&seen);
        set_test_dial(Arc::new(move |host, request| {
            recorded
                .lock()
                .unwrap()
                .push((host.to_owned(), request["group"].clone()));
            Ok(json!({
                "status": 200,
                "content_type": "application/json",
                "body": { "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }
            }))
        }));
        let app = fixture.app();

        let (status, answer) = send(
            app.clone(),
            gateway_post(&rpc_call().to_string(), Some(&token)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(
            answer,
            json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }),
            "the host's body is relayed unchanged"
        );

        let calls = seen.lock().unwrap().clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, host_peer());
        let group = &calls[0].1;
        assert_eq!(group["op"], "mcp");
        assert_eq!(group["params"]["page"], false);
        assert_eq!(group["params"]["fleet_token"], token.as_str());
        assert!(
            group["params"].get("device").is_none(),
            "the aggregate target is chosen at the host"
        );
        assert_eq!(group["params"]["request"], rpc_call());

        // A host error status/body is relayed with its status: a 401 token family stays 401.
        set_test_dial(Arc::new(|_, _| {
            Ok(json!({
                "status": 401,
                "content_type": "application/json",
                "body": { "error": "unauthorized", "message": "the bearer token is stale" }
            }))
        }));
        let (status, answer) = send(
            app.clone(),
            gateway_post(&rpc_call().to_string(), Some(&token)),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(answer["error"], "unauthorized", "{answer}");
        assert_eq!(answer["message"], "the bearer token is stale", "{answer}");

        // A raw JSON-RPC result from the host is 200 JSON; a notification body is 202 with no dial.
        set_test_dial(Arc::new(|_, _| {
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} }))
        }));
        let (status, answer) = send(
            app.clone(),
            gateway_post(&rpc_call().to_string(), Some(&token)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["result"], json!({}), "{answer}");

        let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let response = app
            .clone()
            .oneshot(gateway_post(&notification.to_string(), Some(&token)))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn mcp_all_bounds_the_body_and_reports_an_unreachable_or_refusing_host() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-all-bounds");
        write_member_config(&fixture, Some("Local"));
        let token = fleet_token();
        let app = fixture.app();

        // Declared Content-Length over 8 MiB is refused from the header, before reading a body.
        let oversized = HttpRequest::builder()
            .method("POST")
            .uri("/mcp/all")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, (MAX_BODY_BYTES + 1).to_string())
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .expect("the request builds");
        let (status, answer) = send(app.clone(), oversized).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        assert_eq!(answer["error"], "payload_too_large", "{answer}");

        // A body actually over the cap is refused while collecting.
        let mut big = rpc_call();
        big["params"]["arguments"]["blob"] = json!("x".repeat(MAX_BODY_BYTES + 1));
        let (status, answer) =
            send(app.clone(), gateway_post(&big.to_string(), Some(&token))).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{answer}");
        assert_eq!(answer["error"], "payload_too_large", "{answer}");

        // Malformed JSON with a valid-shaped token is the JSON-RPC parse error.
        let (status, answer) = send(app.clone(), gateway_post("{not json", Some(&token))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], -32700, "{answer}");
        let (status, answer) = send(app.clone(), gateway_post("[]", Some(&token))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert_eq!(answer["error"]["code"], -32600, "{answer}");

        // No mesh dial: the gateway answers 503 host_unreachable, never hangs.
        let started = Instant::now();
        let (status, answer) = send(
            app.clone(),
            gateway_post(&rpc_call().to_string(), Some(&token)),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
        assert_eq!(answer["error"], "host_unreachable", "{answer}");
        assert!(started.elapsed() < Duration::from_secs(2));

        // Host refusals: token family → 401, target offline → 503 + Retry-After, removed member
        // → 403, payload too large → 413.
        for (code, expected) in [
            ("token_invalid", StatusCode::UNAUTHORIZED),
            ("stale_epoch", StatusCode::UNAUTHORIZED),
            ("unavailable", StatusCode::SERVICE_UNAVAILABLE),
            ("not_a_member", StatusCode::FORBIDDEN),
            ("not_enrolled", StatusCode::CONFLICT),
            ("payload_too_large", StatusCode::PAYLOAD_TOO_LARGE),
        ] {
            let code_owned = code.to_owned();
            set_test_dial(Arc::new(move |_, _| {
                host_refusal(
                    &code_owned,
                    &format!("{code_owned}: the host refused the call"),
                )
            }));
            let (status, answer) = send(
                app.clone(),
                gateway_post(&rpc_call().to_string(), Some(&token)),
            )
            .await;
            assert_eq!(status, expected, "{code}: {answer}");
            if expected == StatusCode::UNAUTHORIZED {
                assert_eq!(answer["error"], "unauthorized", "{code}: {answer}");
            } else {
                assert_eq!(answer["error"], code, "{code}: {answer}");
            }
            assert!(
                !answer.to_string().contains(&token),
                "no error echoes the token: {code}: {answer}"
            );
        }
    }

    /// M5: the gateway relays the host aggregate's answer unchanged — status, JSON body and
    /// content type — for every family the aggregate door can answer (401 token families, 403
    /// anti-oracle/authority, 404, 406, 413, 415, 400 JSON-RPC, 503), and attaches the aggregate
    /// door's `invalid_token` challenge to any relayed 401.
    #[tokio::test]
    async fn mcp_all_relays_the_hosts_status_body_and_content_type_and_challenges_401() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-all-relay");
        write_member_config(&fixture, Some("Local"));
        let token = fleet_token();
        let app = fixture.app();

        let cases: [(u16, Value, &str); 9] = [
            (
                401,
                json!({"error": "unauthorized", "message": "the bearer token is stale (epoch 2 < 7)"}),
                "application/json; charset=utf-8",
            ),
            (
                401,
                json!({"error": "unauthorized", "message": "the bearer token is not known"}),
                "application/json",
            ),
            (
                403,
                json!({"error": "not_a_member", "message": "the token's owner is not a member"}),
                "application/json",
            ),
            (
                404,
                json!({"error": "no_such_machine", "message": "no such machine"}),
                "application/json",
            ),
            (406, json!({"error": "not_acceptable"}), "application/json"),
            (
                413,
                json!({"error": "payload_too_large", "message": "the frame is too large"}),
                "application/json",
            ),
            (
                415,
                json!({"error": "unsupported_media_type"}),
                "application/json",
            ),
            (
                400,
                json!({"jsonrpc": "2.0", "id": 1, "error": {"code": -32600, "message": "invalid request"}}),
                "application/json",
            ),
            (
                503,
                json!({
                    "error": "unavailable",
                    "message": "no machine in this token's fleet is connected",
                    "retry_after_ms": 1000,
                }),
                "application/json",
            ),
        ];
        for (status, body, content_type) in cases {
            let host_status = status;
            let host_body = body.clone();
            let host_type = content_type.to_owned();
            set_test_dial(Arc::new(move |_, _| {
                Ok(json!({
                    "status": host_status,
                    "body": host_body,
                    "content_type": host_type,
                }))
            }));
            let (seen, headers, answer) = send_with_headers(
                app.clone(),
                gateway_post(&rpc_call().to_string(), Some(&token)),
            )
            .await;
            assert_eq!(seen.as_u16(), status, "{status}: {answer}");
            assert_eq!(answer, body, "{status}: the host body is relayed unchanged");
            assert_eq!(
                headers
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok()),
                Some(content_type),
                "{status}: the host content type is relayed"
            );
            let challenge = headers
                .get(header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok());
            if status == 401 {
                assert_eq!(
                    challenge,
                    Some(INVALID_TOKEN_CHALLENGE),
                    "{status}: the aggregate's invalid_token challenge is attached"
                );
            } else {
                assert!(
                    challenge.is_none(),
                    "{status}: no challenge except on a 401"
                );
            }
            let retry_after = headers
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok());
            if status == 503 {
                assert_eq!(
                    retry_after,
                    Some("1"),
                    "{status}: the aggregate's retry hint is restored from the body"
                );
            } else {
                assert!(
                    retry_after.is_none(),
                    "{status}: no Retry-After except on a 503"
                );
            }
        }
    }

    /// Boot race / H2: a host that is up on the mesh but not serving group RPC yet
    /// (`group_disabled`, or `group_host_unavailable` with no group backend) reads as an
    /// unreachable host, not as "not joined": member status answers the bounded 200 cached
    /// unreachable document, `/mcp/all` answers 503 `host_unreachable` with `Retry-After`, the
    /// page MCP route and the other group routes answer 503 `host_unreachable`.
    #[tokio::test]
    async fn a_host_not_yet_serving_group_rpc_reads_as_unreachable() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-boot-race");
        write_member_config(&fixture, Some("Local"));
        let token = fleet_token();
        let app = fixture.app();
        for code in ["group_disabled", "group_host_unavailable"] {
            let code_owned = code.to_owned();
            set_test_dial(Arc::new(move |_, _| {
                host_refusal(&code_owned, "this device does not serve group RPC")
            }));

            let (status, answer) = send(app.clone(), get("/api/group/status", None)).await;
            assert_eq!(status, StatusCode::OK, "{code}: {answer}");
            assert_eq!(answer["joined"], true, "{code}: {answer}");
            assert_eq!(answer["reachable"], false, "{code}: {answer}");
            assert_eq!(answer["cached"], true, "{code}: {answer}");
            assert_eq!(answer["host_peer_id"], host_peer(), "{code}: {answer}");
            assert_eq!(answer["group_name"], "Local", "{code}: {answer}");

            let (status, headers, answer) = send_with_headers(
                app.clone(),
                gateway_post(&rpc_call().to_string(), Some(&token)),
            )
            .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{code}: {answer}");
            assert_eq!(answer["error"], "host_unreachable", "{code}: {answer}");
            assert_eq!(
                headers
                    .get(header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok()),
                Some("1"),
                "{code}: the gateway answer tells the client to retry"
            );

            let (status, answer) = send(
                app.clone(),
                post_json(
                    "/api/group/mcp",
                    json!({ "device_id": member_peer(), "request": rpc_call() }),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{code}: {answer}");
            assert_eq!(
                answer["error"]["code"], "host_unreachable",
                "{code}: {answer}"
            );

            let (status, answer) = send(app.clone(), get("/api/group/fleet", None)).await;
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{code}: {answer}");
            assert_eq!(
                answer["error"]["code"], "host_unreachable",
                "{code}: {answer}"
            );
        }
    }

    /// L1: the hub's own (in-process, local-admin) `/mcp/all` still forwards the fleet token to
    /// the aggregate door and relays its 401; the gateway never treats being the local admin as
    /// token authority.
    #[tokio::test]
    async fn mcp_all_on_the_hub_still_validates_the_fleet_token_through_the_local_host() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-mcp-all-local-admin");
        let token = fleet_token();
        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let recorded = Arc::clone(&seen);
        set_test_local_call(Arc::new(move |request| {
            recorded.lock().unwrap().push(request.clone());
            Some(ok(
                "mcp",
                json!({
                    "status": 401,
                    "body": { "error": "unauthorized", "message": "the bearer token is not known" },
                    "content_type": "application/json",
                }),
            ))
        }));
        let app = fixture.app();
        // No member config: the in-process group host is what makes this machine part of a group.
        let (status, headers, answer) = send_with_headers(
            app.clone(),
            gateway_post(&rpc_call().to_string(), Some(&token)),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert_eq!(answer["error"], "unauthorized", "{answer}");
        assert_eq!(
            answer["message"], "the bearer token is not known",
            "the aggregate's refusal is relayed unchanged"
        );
        assert_eq!(
            headers
                .get(header::WWW_AUTHENTICATE)
                .and_then(|v| v.to_str().ok()),
            Some(INVALID_TOKEN_CHALLENGE)
        );
        let calls = seen.lock().unwrap().clone();
        assert_eq!(
            calls.len(),
            1,
            "the in-process host handled the gateway call"
        );
        let group = &calls[0]["group"];
        assert_eq!(group["op"], "mcp");
        assert_eq!(
            group["params"]["page"], false,
            "an AI-client call, never page authority"
        );
        assert_eq!(
            group["params"]["fleet_token"],
            token.as_str(),
            "the token is forwarded for the aggregate to validate"
        );
        assert!(
            group["params"].get("device").is_none(),
            "the aggregate resolves the target, never the gateway"
        );
    }

    // ── Gate, route table and no-secret checks ───────────────────────────────────────────────

    #[tokio::test]
    async fn group_routes_sit_under_the_local_browser_gate_and_set_no_cookie() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-gate");
        let app = fixture.app();

        // Cross-origin POST (a foreign Origin header carried on the request) is refused before
        // any handler runs: no config change, no dial.
        let mut cross = post_json("/api/group/create", json!({ "name": "Home" }));
        cross.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_static("http://evil.example"),
        );
        let (status, answer) = send(app.clone(), cross).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "origin_not_allowed", "{answer}");
        assert!(load_client_config(&fixture.config.data).is_none());

        // A cross-site fetch that omits Origin is refused by its fetch metadata.
        let mut cross_site = post_json(
            "/api/group/join",
            json!({ "host": host_peer(), "code": "abc" }),
        );
        cross_site
            .headers_mut()
            .insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        let (status, answer) = send(app.clone(), cross_site).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "origin_not_allowed", "{answer}");

        // A non-loopback peer is refused by the outer local gate even with loopback Host.
        let mut remote = post_json("/api/group/leave", json!({}));
        remote
            .extensions_mut()
            .insert(ConnectInfo(SocketAddr::from(([192, 0, 2, 10], 23_456))));
        let (status, answer) = send(app.clone(), remote).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["error"], "loopback_only", "{answer}");

        // A public Host forwarded to the local port is refused with 421.
        let mut foreign = get("/api/group/status", None);
        foreign
            .headers_mut()
            .insert(header::HOST, HeaderValue::from_static("console.example"));
        let (status, answer) = send(app.clone(), foreign).await;
        assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{answer}");
        assert_eq!(answer["error"], "host_not_allowed", "{answer}");

        // The exact local Origin is accepted; GET needs none. No operator token or cookie is read
        // or set by any group route.
        let mut local = post_json("/api/group/create", json!({ "name": "Home" }));
        local.headers_mut().insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:7737"),
        );
        let response = app
            .clone()
            .oneshot(local)
            .await
            .expect("the router answers");
        assert_eq!(
            response.status(),
            StatusCode::CONFLICT,
            "a member create reaches the handler"
        );
        assert!(response.headers().get(header::SET_COOKIE).is_none());
        let response = app
            .clone()
            .oneshot(get("/api/group/status", None))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(header::SET_COOKIE).is_none());
    }

    #[tokio::test]
    async fn every_supported_group_route_answers_and_none_is_404_or_405() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-route-table");
        let app = fixture.app();
        // The page's read endpoints all answer (not joined → 200 for status, 409 for the rest).
        for (route, expected) in [
            ("/api/group/status", StatusCode::OK),
            ("/api/group/fleet", StatusCode::CONFLICT),
            ("/api/group/audit?limit=50", StatusCode::CONFLICT),
            ("/api/group/tokens", StatusCode::CONFLICT),
            ("/api/group/epoch", StatusCode::CONFLICT),
        ] {
            let (status, answer) = send(app.clone(), get(route, None)).await;
            assert_eq!(status, expected, "{route}: {answer}");
            assert_ne!(status, StatusCode::NOT_FOUND, "{route}: {answer}");
            assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED, "{route}: {answer}");
        }
        // Every action route is mounted for its method (not joined → 409, or 400 for bad input).
        for (route, body) in [
            (
                "/api/group/join",
                json!({ "host": host_peer(), "code": "abc" }),
            ),
            ("/api/group/create", json!({ "name": "Home" })),
            ("/api/group/enroll", json!({})),
            ("/api/group/pair", json!({})),
            ("/api/group/pair/redeem", json!({ "code": "abc" })),
            ("/api/group/rename", json!({ "name": "Home" })),
            ("/api/group/leave", json!({})),
            ("/api/group/tokens", json!({ "name": "agent" })),
            (
                "/api/group/mcp",
                json!({ "device_id": member_peer(), "request": rpc_call() }),
            ),
            (
                &format!("/api/group/machines/{}/remove", member_peer()),
                json!({}),
            ),
        ] {
            let (status, answer) = send(app.clone(), post_json(route, body)).await;
            assert_ne!(status, StatusCode::NOT_FOUND, "{route}: {answer}");
            assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED, "{route}: {answer}");
        }
        // DELETE is the token-revoke method; it is mounted (not 404/405) and GET on that path is
        // not routed as a read.
        let (status, _) = send(
            app.clone(),
            delete_json(&format!("/api/group/tokens/{}", "ee".repeat(32))),
        )
        .await;
        assert_ne!(status, StatusCode::NOT_FOUND);
        assert_ne!(status, StatusCode::METHOD_NOT_ALLOWED);
        let (status, _) = send_raw(
            app.clone(),
            get(&format!("/api/group/tokens/{}", "ee".repeat(32)), None),
        )
        .await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        // A wrong method on an action is 405, not a 404 that the page reads as "not supported".
        let (status, _) = send_raw(app.clone(), get("/api/group/enroll", None)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        // L3: `/api/group/mcp` is a POST-only JSON-RPC proxy; a GET is 405, never a 404.
        let (status, _) = send_raw(app.clone(), get("/api/group/mcp", None)).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        // Unknown paths stay the closed local 404.
        let (status, answer) = send(app, get("/api/group/nope", None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{answer}");
        assert_eq!(answer["error"], "not_found", "{answer}");
    }

    #[test]
    fn the_loopback_route_table_names_every_group_route_and_the_mcp_all_gateway() {
        let table = crate::http::LOOPBACK_ROUTES;
        for route in [
            "/api/group/status",
            "/api/group/fleet",
            "/api/group/audit",
            "/api/group/tokens",
            "/api/group/tokens/:id",
            "/api/group/epoch",
            "/api/group/mcp",
            "/api/group/join",
            "/api/group/create",
            "/api/group/enroll",
            "/api/group/pair",
            "/api/group/pair/redeem",
            "/api/group/rename",
            "/api/group/leave",
            "/api/group/machines/:id/remove",
            "/mcp/all",
        ] {
            assert!(table.contains(&route), "loopback table names {route}");
        }
    }

    #[tokio::test]
    async fn no_group_response_ever_names_the_install_token_or_operator_secret() {
        let _seam = TestSeam::new();
        let fixture = ported_fixture("group-no-secret");
        let install = token_hex();
        write_member_config(&fixture, Some("Local"));
        let app = fixture.app();
        let (status, answer) = send(app.clone(), get("/api/group/status", None)).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert!(!answer.to_string().contains(&install));
        let (status, answer) = send(app, gateway_post(&rpc_call().to_string(), None)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
        assert!(!answer.to_string().contains(&install));
    }
}
