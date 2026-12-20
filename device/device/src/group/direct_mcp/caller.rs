//! Caller-side direct routing: `/api/group/mcp` (page grant) and `/mcp/all` (fleet token), plus
//! the bounded member-authorized Activity fanout.
//!
//! Both routes resolve the target against this device's canonical member set, send one
//! `mcp.call` frame directly to the target over the serving mesh session (or run the target hook
//! in-process when the target is this device), and never look up or relay through a host. A
//! pre-dial refusal and a transport failure still write a caller-side group audit row; an answered
//! call writes both sides and the target row is authoritative (see [`super::audit`]).

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use summrise_core::task::{device_prefix, TaskId};
use tokio::task::JoinSet;

use crate::group::fence;

use super::audit::{merge_rows, GroupAuditRow, RowFacts, RowRole, MAX_ACTIVITY_ROWS};
use super::exec::DirectTarget;
use super::frame::{
    default_page_holder, is_fleet_token_shape, mint_page_grant, token_hash, validate_page_holder,
    DirectCallParams, DirectCredential, Door, GrantScope, GrantSpec, GRANT_TTL_MS,
};
use super::{DirectBackend, DirectError, DirectStateView};

/// The per-peer Activity fanout wait (design §6.7).
pub const FANOUT_PER_PEER: Duration = Duration::from_millis(1_500);
/// The overall Activity fanout wait (design §6.7).
pub const FANOUT_OVERALL: Duration = Duration::from_secs(5);
/// One failed call: the closed error plus the trace the caller minted for it.
///
/// A page failure keeps its HTTP mapping (`/api/group/mcp`). A fleet failure is presented by
/// `/mcp/all` as an MCP-readable HTTP-200 answer (`mcp_readable`: a JSON-RPC error or an
/// `isError` tool result carrying code/trace/cause/target/tool/`may_have_run`/retry advice);
/// only local token-auth failures stay `401` with the aggregate challenge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallError {
    pub error: DirectError,
    pub trace: String,
    /// The resolved target, when one was named (empty before resolution).
    pub target: String,
    /// Whether `/mcp/all` reshapes this failure to a 200 MCP answer.
    pub mcp_readable: bool,
    /// Whether a tool call may already have executed on the target (honest failure UX).
    pub may_have_run: bool,
}

impl CallError {
    pub fn new(error: DirectError, trace: String) -> Self {
        Self {
            error,
            trace,
            target: String::new(),
            mcp_readable: false,
            may_have_run: false,
        }
    }

    /// A fleet-path failure. `readable` false is reserved for local token-auth failures (401).
    fn fleet(
        error: DirectError,
        trace: String,
        target: &str,
        readable: bool,
        method: &str,
    ) -> Self {
        Self {
            may_have_run: fleet_may_have_run(method, &error),
            error,
            trace,
            target: target.to_owned(),
            mcp_readable: readable,
        }
    }
}

/// Whether a fleet failure could have executed a tool on the target. A transport failure or a
/// target timeout on `tools/call` may have run; a refusal, resolution failure or oversize never
/// did; a `tools/list` never runs a tool.
fn fleet_may_have_run(method: &str, error: &DirectError) -> bool {
    if method != "tools/call" {
        return false;
    }
    error.transport
        || matches!(
            error.code.as_str(),
            "timeout" | "target_timeout" | "internal_error" | "bad_gateway"
        )
}

/// The caller's audit identity for one attempt.
struct CallerAudit<'a> {
    trace: &'a str,
    group_id: &'a str,
    caller_device_id: &'a str,
    target_device_id: &'a str,
    door: &'a str,
    credential_kind: &'a str,
    credential_id: &'a str,
    token_id: &'a str,
    holder_id: &'a str,
    method: &'a str,
    tool: Option<&'a str>,
    epoch: u64,
}

impl CallerAudit<'_> {
    #[allow(clippy::too_many_arguments)]
    async fn write(
        &self,
        backend: &dyn DirectBackend,
        outcome: &str,
        refusal: Option<&str>,
        status: u16,
        reached: bool,
        duration_ms: u64,
        session_id: Option<&str>,
        txn_id: Option<&str>,
    ) {
        let row = GroupAuditRow::new(RowFacts {
            role: RowRole::Caller,
            ts_ms: backend.now_ms(),
            trace: self.trace,
            group_id: self.group_id,
            caller_device_id: self.caller_device_id,
            target_device_id: self.target_device_id,
            door: self.door,
            credential_kind: self.credential_kind,
            credential_id: self.credential_id,
            token_id: self.token_id,
            holder_id: self.holder_id,
            method: self.method,
            tool: self.tool,
            session_id,
            txn_id,
            epoch: self.epoch,
            duration_ms,
            status,
            outcome,
            refusal,
            reached,
        });
        backend.audit().append(&row).await;
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis() as u64
}

fn json_ok(body: Value) -> Response {
    (StatusCode::OK, Json(body)).into_response()
}

fn jsonrpc_error_body(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

fn jsonrpc_error_body_data(id: Value, code: i64, message: &str, data: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message, "data": data },
    })
}

/// The anti-oracle sentence for an unavailable fleet target: unknown, removed, non-member and
/// out-of-scope all read identically (review B1/R6); only the local audit row keeps the real cause.
fn unavailable_device_message(device: &str) -> String {
    format!("unknown device: {device} is not in this token's scope; check the id and the token's devices")
}

fn request_method(request: &Value) -> String {
    request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn request_id(request: &Value) -> Value {
    request.get("id").cloned().unwrap_or(Value::Null)
}

fn request_tool(request: &Value) -> Option<String> {
    request
        .pointer("/params/name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The caller's wait and the target execution deadline: the O10 class (`dial_wait`) minus a
/// one-second margin so the target returns its structured timeout before the caller's wait ends.
fn budget_for(request: &Value) -> (Duration, u64) {
    let wait = crate::entry::mcp::forward::dial_wait(request);
    let exec_ms = (wait.as_millis() as u64)
        .saturating_sub(1_000)
        .clamp(1_000, super::frame::MAX_DEADLINE_MS);
    (wait, exec_ms)
}

fn frame_over_budget(params: &Value) -> Option<usize> {
    let bytes = crate::group::hostless::client::request_frame_bytes("mcp.call", params);
    (bytes > summrise_mesh::frame::MAX_FRAME_BYTES).then_some(bytes)
}

/// Byte budget for the epoch proof attached to one direct frame (review R7). The whole request
/// shares the 1 MiB mesh frame cap, and a full export is up to 64 fence snapshots; keeping the
/// proof under this budget leaves room for the tool arguments and keeps a long chain from turning
/// every call into a 413. The newest fences are retained; older ones are dropped first, and an
/// oversized newest fence is skipped entirely (the call still goes, without proof).
pub(super) const MAX_EPOCH_PROOF_BYTES: usize = 192 * 1024;

pub(super) async fn caller_epoch_proof(
    backend: &dyn DirectBackend,
    upto_epoch: u64,
) -> Option<Vec<Value>> {
    let proof = backend.epoch_proof(upto_epoch).await;
    if proof.is_empty() {
        return None;
    }
    let mut chosen: Vec<Value> = Vec::new();
    let mut bytes = 2usize; // "[]"
    for record in proof.iter().rev() {
        let Ok(value) = serde_json::to_value(record) else {
            break;
        };
        let Ok(encoded) = serde_json::to_vec(&value) else {
            break;
        };
        if bytes.saturating_add(encoded.len()).saturating_add(1) > MAX_EPOCH_PROOF_BYTES {
            break;
        }
        bytes += encoded.len() + 1;
        chosen.push(value);
    }
    chosen.reverse();
    if chosen.is_empty() {
        None
    } else {
        Some(chosen)
    }
}

fn payload_too_large(bytes: usize) -> DirectError {
    DirectError::new(
        "payload_too_large",
        format!(
            "the request is larger than the 1 MiB group MCP frame limit (the frame would be {bytes} bytes); use local /mcp for larger calls"
        ),
    )
}

fn device_is_valid_id(device: &str) -> bool {
    fence::is_id(device)
}

/// Resolve the stable page-holder id: an optional valid `X-Summrise-Page-Holder` header, or the
/// deterministic `(caller, target)` default. An invalid header is a closed 400 (never silently
/// dropped). The value is a holder container id, never a secret, and is never logged.
pub(super) fn resolve_page_holder(
    header: Option<&str>,
    caller: &str,
    target: &str,
) -> Result<String, DirectError> {
    match header {
        Some(raw) => validate_page_holder(raw).ok_or_else(|| {
            DirectError::new(
                "invalid_request",
                "the X-Summrise-Page-Holder header must be 32 lowercase hex characters",
            )
        }),
        None => Ok(default_page_holder(caller, target)),
    }
}

/// What the caller can read from one JSON-RPC answer for the audit row.
fn response_facts(
    response: &Value,
    method: &str,
    tool: Option<&str>,
) -> (&'static str, Option<String>, Option<String>) {
    let mut outcome = "ok";
    if response.get("error").is_some()
        || response.pointer("/result/isError").and_then(Value::as_bool) == Some(true)
    {
        outcome = "error";
    }
    let mut session = None;
    let mut txn = None;
    let mut read_object = |object: &serde_json::Map<String, Value>| {
        if session.is_none() {
            session = object
                .get("session")
                .or_else(|| object.get("session_id"))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty() && text.chars().count() <= 128)
                .map(str::to_owned);
        }
        if txn.is_none() {
            txn = object
                .get("txn")
                .or_else(|| object.get("txn_id"))
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty() && text.chars().count() <= 128)
                .map(str::to_owned);
        }
    };
    if let Some(object) = response
        .pointer("/result/structuredContent")
        .and_then(Value::as_object)
    {
        read_object(object);
    }
    if let Some(text) = response
        .pointer("/result/content/0/text")
        .and_then(Value::as_str)
        .filter(|text| text.len() <= 16 * 1024)
    {
        if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(text) {
            read_object(&object);
        }
    }
    let _ = (method, tool);
    (outcome, session, txn)
}

/// The local `initialize` answer for a fleet-token call (no target dial: the gateway describes the
/// token's own scope, like the old aggregate door's local initialize).
fn fleet_initialize_result(devices: &[String]) -> Value {
    let list = devices.join(", ");
    let reach = if devices.is_empty() {
        "no machines are currently in this token's scope".to_owned()
    } else {
        format!("{} Summrise machine(s): {list}", devices.len())
    };
    let device_argument = if devices.len() == 1 {
        "Every tool takes a `device` argument: the device id. With one machine in scope it may be omitted and defaults to that machine."
    } else {
        "Every tool takes a required `device` argument: the device id. `tools/list` without a selector lists this machine's catalogue when it is in scope, otherwise the first machine in scope; pass `params.arguments.device` on `tools/list` to choose another machine's catalogue. `tools/call` requires `params.arguments.device` to choose the target."
    };
    json!({
        "protocolVersion": "2025-06-18",
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "summrise-group-gateway", "version": env!("CARGO_PKG_VERSION") },
        "instructions": format!(
            "This endpoint reaches {reach}. {device_argument} The tools it lists are the token's tools; every call is audited."
        ),
    })
}

/// The `initialize.clientInfo` of a fleet call, as bounded display attribution. A missing,
/// malformed or empty `clientInfo` is `None` (the fallback label is the token name); initialize
/// itself is never refused over display text.
fn parse_client_info(request: &Value) -> Option<summrise_core::ClientAttribution> {
    let info = request.pointer("/params/clientInfo")?.as_object()?;
    let name = info.get("name").and_then(Value::as_str)?;
    let version = info.get("version").and_then(Value::as_str);
    summrise_core::ClientAttribution::sanitized(name, version)
}

/// Extract and remove `params.arguments.device` from a fleet-token request.
enum TakenDevice {
    Absent,
    Named(String),
    Invalid,
}

fn take_device_argument(request: &mut Value) -> TakenDevice {
    let Some(arguments) = request
        .get_mut("params")
        .and_then(|params| params.get_mut("arguments"))
    else {
        return TakenDevice::Absent;
    };
    if arguments.is_null() {
        return TakenDevice::Absent;
    }
    let Some(arguments) = arguments.as_object_mut() else {
        return TakenDevice::Invalid;
    };
    match arguments.remove("device") {
        None => TakenDevice::Absent,
        Some(Value::String(device)) if !device.trim().is_empty() => {
            TakenDevice::Named(device.trim().to_owned())
        }
        Some(_) => TakenDevice::Invalid,
    }
}

/// Resolve a fleet-token target: explicit `device`, the single-device default, or (for
/// `tools/list` only) the gateway's own catalogue when it is in scope, else the first in scope.
///
/// Anti-oracle (review B1/R6): unknown, removed, non-member and out-of-scope targets all return
/// the same `Unavailable` refusal, which the caller renders as a byte-identical HTTP 200 JSON-RPC
/// -32602 with `data.device`; only the local audit row records the real cause (`unknown_device`
/// or `device_not_permitted`). An absent device on a multi-device `tools/call` is a named
/// ambiguous refusal (HTTP 200 JSON-RPC -32602); no dial happens on any refusal. A standard MCP
/// client cannot pass an argument to `tools/list`, so that method defaults to one in-scope
/// machine's catalogue; the tool-call `device` argument still chooses the target.
fn resolve_fleet_target(
    taken: TakenDevice,
    record: &fence::TokenRecord,
    view: &DirectStateView,
    self_id: &str,
    method: &str,
) -> Result<String, FleetTargetRefusal> {
    match taken {
        TakenDevice::Invalid => Err(FleetTargetRefusal::Invalid(
            "invalid params: params.arguments.device must be a non-empty machine id".to_owned(),
        )),
        TakenDevice::Named(device) => resolve_explicit_device(&device, record, view),
        TakenDevice::Absent => {
            let in_scope = in_scope_devices(record, view);
            match in_scope.as_slice() {
                [only] => Ok((*only).clone()),
                [] => Err(FleetTargetRefusal::Invalid(
                    "invalid params: omitted params.arguments.device, and no machine is in this token's scope"
                        .to_owned(),
                )),
                _ if method == "tools/list" => Ok(if in_scope.iter().any(|id| id == self_id) {
                    self_id.to_owned()
                } else {
                    in_scope[0].clone()
                }),
                _ => Err(FleetTargetRefusal::Ambiguous),
            }
        }
    }
}

/// The token's explicit machine list intersected with this device's canonical members.
fn in_scope_devices(record: &fence::TokenRecord, view: &DirectStateView) -> Vec<String> {
    record
        .device_ids
        .iter()
        .filter(|id| view.is_member(id))
        .cloned()
        .collect()
}

/// Validate one explicit `device`: a well-formed member id that is in the token's explicit list.
fn resolve_explicit_device(
    device: &str,
    record: &fence::TokenRecord,
    view: &DirectStateView,
) -> Result<String, FleetTargetRefusal> {
    if !device_is_valid_id(device) || !view.is_member(device) {
        return Err(FleetTargetRefusal::Unavailable {
            device: device.to_owned(),
            cause: "unknown_device",
        });
    }
    if !record.device_ids.iter().any(|id| id == device) {
        return Err(FleetTargetRefusal::Unavailable {
            device: device.to_owned(),
            cause: "device_not_permitted",
        });
    }
    Ok(device.to_owned())
}

/// Where a fleet `tools/call` resolved to, or why it was refused before any dial.
enum FleetCallRoute {
    Target(String),
    Refusal(FleetTargetRefusal),
    /// `task.update`/`task.end`/`task.status` with a task id whose 16-hex device prefix matches
    /// zero or several in-scope machines (or an explicit device that is not that machine): the
    /// closed tool-level `task_unknown`, never a guess and never a cross-device dial.
    TaskUnknown,
}

/// Route one fleet `tools/call` per the Task API contract:
///
/// * `task.begin`: optional `device`; omitted → this gateway's own device when it is in scope,
///   else the token's single in-scope machine, else `-32602` ambiguous;
/// * `task.update`/`task.end`/`task.status`: route by the task id's 16-hex device prefix when
///   `device` is omitted; an explicit `device` must resolve to that same machine; a prefix that
///   matches zero or several in-scope machines is `task_unknown` (never guessed);
/// * every other tool: the existing explicit-or-single-device rule.
fn resolve_call_target(
    tool: Option<&str>,
    taken: TakenDevice,
    request: &Value,
    record: &fence::TokenRecord,
    view: &DirectStateView,
    self_id: &str,
    method: &str,
) -> FleetCallRoute {
    if method == "tools/call" {
        match tool {
            Some("task.begin") => return resolve_task_begin(taken, record, view, self_id),
            Some(tool @ ("task.update" | "task.end" | "task.status")) => {
                return resolve_task_by_prefix(tool, taken, request, record, view);
            }
            _ => {}
        }
    }
    match resolve_fleet_target(taken, record, view, self_id, method) {
        Ok(target) => FleetCallRoute::Target(target),
        Err(refusal) => FleetCallRoute::Refusal(refusal),
    }
}

/// `task.begin` target: explicit device, else the gateway's own device when in scope, else the
/// token's single in-scope machine, else ambiguous `-32602` (or no machine in scope).
fn resolve_task_begin(
    taken: TakenDevice,
    record: &fence::TokenRecord,
    view: &DirectStateView,
    self_id: &str,
) -> FleetCallRoute {
    match taken {
        TakenDevice::Invalid => FleetCallRoute::Refusal(FleetTargetRefusal::Invalid(
            "invalid params: params.arguments.device must be a non-empty machine id".to_owned(),
        )),
        TakenDevice::Named(device) => match resolve_explicit_device(&device, record, view) {
            Ok(target) => FleetCallRoute::Target(target),
            Err(refusal) => FleetCallRoute::Refusal(refusal),
        },
        TakenDevice::Absent => {
            // The gateway's own device wins when the token includes it.
            if record.device_ids.iter().any(|id| id == self_id) && view.is_member(self_id) {
                return FleetCallRoute::Target(self_id.to_owned());
            }
            match in_scope_devices(record, view).as_slice() {
                [only] => FleetCallRoute::Target(only.clone()),
                [] => FleetCallRoute::Refusal(FleetTargetRefusal::Invalid(
                    "invalid params: omitted params.arguments.device, and no machine is in this token's scope"
                        .to_owned(),
                )),
                _ => FleetCallRoute::Refusal(FleetTargetRefusal::Ambiguous),
            }
        }
    }
}

/// The 16-hex device prefix a task id starts with, when the id has the closed task shape.
fn task_id_prefix(request: &Value) -> Option<&str> {
    let text = request
        .pointer("/params/arguments/task_id")
        .and_then(Value::as_str)?;
    // Validate the closed task shape first; the 16-hex prefix is then the fixed slice after
    // `task-` in the caller's own string (never echoed back in any answer).
    TaskId::parse(text)?;
    text.strip_prefix("task-").map(|rest| &rest[..16])
}

/// Whether the task-id argument is present with the right JSON shape; a missing or non-string
/// `task_id` is a `-32602` argument error, a malformed id string is `task_unknown`.
fn task_id_argument_shape_ok(request: &Value) -> bool {
    request
        .pointer("/params/arguments/task_id")
        .is_some_and(Value::is_string)
}

/// `task.update`/`task.end`/`task.status` target selection by task-id device prefix.
fn resolve_task_by_prefix(
    tool: &str,
    taken: TakenDevice,
    request: &Value,
    record: &fence::TokenRecord,
    view: &DirectStateView,
) -> FleetCallRoute {
    if !task_id_argument_shape_ok(request) {
        return FleetCallRoute::Refusal(FleetTargetRefusal::Invalid(format!(
            "invalid params: {tool} requires arguments.task_id as a string"
        )));
    }
    let Some(prefix) = task_id_prefix(request) else {
        // Malformed id shape: `task_unknown` at the tool level, exactly as a target answers for
        // an id it did not mint. No dial.
        return FleetCallRoute::TaskUnknown;
    };
    match taken {
        TakenDevice::Invalid => FleetCallRoute::Refusal(FleetTargetRefusal::Invalid(
            "invalid params: params.arguments.device must be a non-empty machine id".to_owned(),
        )),
        TakenDevice::Named(device) => match resolve_explicit_device(&device, record, view) {
            Err(refusal) => FleetCallRoute::Refusal(refusal),
            Ok(target) => {
                // An explicit device must resolve to the same machine the task id names.
                if device_prefix(&target) == prefix {
                    FleetCallRoute::Target(target)
                } else {
                    FleetCallRoute::TaskUnknown
                }
            }
        },
        TakenDevice::Absent => {
            let matching: Vec<String> = in_scope_devices(record, view)
                .into_iter()
                .filter(|id| device_prefix(id) == prefix)
                .collect();
            match matching.as_slice() {
                [only] => FleetCallRoute::Target(only.clone()),
                // Zero or several in-scope machines share the prefix: never guess, never dial.
                _ => FleetCallRoute::TaskUnknown,
            }
        }
    }
}

/// The closed tool-level `task_unknown` answer for a gateway-side task routing refusal.
fn task_unknown_tool_result(id: Value, tool: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{
                "type": "text",
                "text": format!("{tool}: task_unknown: no task in this token's scope matches that task id"),
            }],
            "isError": true,
            "structuredContent": { "code": "task_unknown" },
        },
    })
}

enum FleetTargetRefusal {
    /// Anti-oracle: rendered identically for unknown/removed/non-member/out-of-scope targets.
    Unavailable {
        device: String,
        cause: &'static str,
    },
    Ambiguous,
    Invalid(String),
}

impl FleetTargetRefusal {
    fn jsonrpc_message(&self) -> &str {
        match self {
            FleetTargetRefusal::Ambiguous => {
                "invalid params: this fleet token reaches more than one machine; pass params.arguments.device on tools/call to choose the target"
            }
            FleetTargetRefusal::Invalid(message) => message.as_str(),
            FleetTargetRefusal::Unavailable { .. } => "",
        }
    }

    fn audit_code(&self) -> &'static str {
        match self {
            FleetTargetRefusal::Ambiguous => "ambiguous_device",
            FleetTargetRefusal::Invalid(_) => "invalid_params",
            FleetTargetRefusal::Unavailable { cause, .. } => cause,
        }
    }

    fn audit_status(&self) -> u16 {
        match self {
            FleetTargetRefusal::Unavailable { cause, .. } => {
                if *cause == "unknown_device" {
                    404
                } else {
                    403
                }
            }
            _ => 400,
        }
    }
}

/// `POST /api/group/mcp` direct path: one page remote call, one hop, page caller grant.
// The error carries the refusal plus the call trace; boxing it would add a deref at every HTTP
// handler match site (the legacy group handlers carry the same allow).
#[allow(clippy::result_large_err)]
pub async fn call_page(
    backend: Arc<dyn DirectBackend>,
    target_hook: Option<Arc<DirectTarget>>,
    page_holder_header: Option<&str>,
    device: &str,
    request: &Value,
) -> Result<Value, CallError> {
    let started = Instant::now();
    let trace = crate::entry::mcp::forward::mint_trace();
    let Some(view) = backend.view().await else {
        return Err(CallError::new(
            DirectError::retry(
                "group_unavailable",
                "this device has no canonical group state for a direct call",
                1_000,
            ),
            trace,
        ));
    };
    let self_id = view.this_device_id.clone();
    let method = request_method(request);
    let tool = request_tool(request);
    let id = request_id(request);
    let epoch = view.epoch;
    let elapsed = |started: Instant| elapsed_ms(started);

    macro_rules! audit {
        ($target:expr, $hook:expr, $holder:expr, $method:expr, $tool:expr, $outcome:expr, $refusal:expr, $status:expr, $reached:expr, $started:expr, $session:expr, $txn:expr) => {
            CallerAudit {
                trace: &trace,
                group_id: &view.group_id,
                caller_device_id: &self_id,
                target_device_id: $target,
                door: "page",
                credential_kind: "page_grant",
                credential_id: $hook,
                token_id: "",
                holder_id: $holder,
                method: $method,
                tool: $tool,
                epoch,
            }
            .write(
                &*backend,
                $outcome,
                $refusal,
                $status,
                $reached,
                elapsed($started),
                $session,
                $txn,
            )
            .await
        };
    }

    // This machine must still be a member: a removed device's page cannot drive a remote call.
    if !view.is_member(&self_id) {
        let error = DirectError::new(
            "not_a_member",
            "this machine is not a current member of the group",
        );
        audit!(
            device,
            "",
            "",
            &method,
            tool.as_deref(),
            "refused",
            Some(error.code.as_str()),
            403,
            false,
            started,
            None,
            None
        );
        return Err(CallError::new(error, trace));
    }

    // The page-holder id is validated before anything is dialed; the default is deterministic
    // in (caller, target), so the current page contract needs no extra field.
    let page_holder = match resolve_page_holder(page_holder_header, &self_id, device) {
        Ok(holder) => holder,
        Err(error) => {
            audit!(
                device,
                "",
                "",
                &method,
                tool.as_deref(),
                "refused",
                Some(error.code.as_str()),
                error.http_status(),
                false,
                started,
                None,
                None
            );
            return Err(CallError::new(error, trace));
        }
    };
    let holder_id = format!("page:{self_id}:{page_holder}");

    // Target resolution: unknown, removed and non-member ids collapse to one `unknown_device`.
    if !device_is_valid_id(device) || !view.is_member(device) {
        let error = DirectError::new(
            "unknown_device",
            "that machine is not a member of this group",
        );
        audit!(
            device,
            &holder_id,
            &holder_id,
            &method,
            tool.as_deref(),
            "refused",
            Some(error.code.as_str()),
            404,
            false,
            started,
            None,
            None
        );
        return Err(CallError::new(error, trace));
    }

    // Only the page's two methods exist on this door, matching the 2.2.0 page proxy.
    let (scope, grant_tool) = match method.as_str() {
        "tools/call" => {
            let Some(name) = tool.as_deref() else {
                let error = DirectError::new("invalid_request", "tools/call requires params.name");
                audit!(
                    device,
                    &holder_id,
                    &holder_id,
                    &method,
                    None,
                    "refused",
                    Some(error.code.as_str()),
                    400,
                    false,
                    started,
                    None,
                    None
                );
                return Err(CallError::new(error, trace));
            };
            if summrise_core::registry::tool(name).is_none() {
                audit!(
                    device,
                    &holder_id,
                    &holder_id,
                    &method,
                    Some(name),
                    "refused",
                    Some("unknown_tool"),
                    200,
                    false,
                    started,
                    None,
                    None
                );
                return Ok(jsonrpc_error_body(
                    id,
                    -32601,
                    "this tool is not available through group page calls",
                ));
            }
            (GrantScope::Page, Some(name))
        }
        "tools/list" => (GrantScope::ToolsList, None),
        other => {
            audit!(
                device,
                &holder_id,
                &holder_id,
                &method,
                None,
                "refused",
                Some("unsupported_method"),
                200,
                false,
                started,
                None,
                None
            );
            let _ = other;
            return Ok(jsonrpc_error_body(
                id,
                -32601,
                "group page calls support tools/call and tools/list",
            ));
        }
    };

    // Mint one short-lived exact-tool grant for this call: fresh jti/iat/exp, same stable holder.
    let jti = crate::entry::auth::random_hex(16);
    let allow_destructive = view.snapshot.policy.allow_member_destructive;
    let issued_at = backend.now_ms();
    let mut grant = mint_page_grant(GrantSpec {
        group_id: &view.group_id,
        caller: &self_id,
        target: device,
        target_epoch: view.epoch,
        scope,
        tool: grant_tool,
        allow_destructive,
        page_holder: &page_holder,
        iat_ms: issued_at,
        exp_ms: issued_at.saturating_add(GRANT_TTL_MS),
        jti: &jti,
    });
    if let Err(error) = backend.sign_page_grant(&mut grant) {
        audit!(
            device,
            &holder_id,
            &holder_id,
            &method,
            tool.as_deref(),
            "refused",
            Some(error.code.as_str()),
            error.http_status(),
            false,
            started,
            None,
            None
        );
        return Err(CallError::new(error, trace));
    }
    let (wait, exec_ms) = budget_for(request);
    let params = DirectCallParams {
        group_id: view.group_id.clone(),
        target: device.to_owned(),
        trace: trace.clone(),
        request: request.clone(),
        caller_device_id: self_id.clone(),
        epoch: view.epoch,
        door: Door::Page,
        credential: DirectCredential::PageGrant { grant },
        deadline_ms: Some(exec_ms),
        epoch_proof: caller_epoch_proof(&*backend, view.epoch).await,
    };
    let params_value = match serde_json::to_value(&params) {
        Ok(value) => value,
        Err(_) => {
            let error = DirectError::new("invalid_request", "the page call could not be encoded");
            audit!(
                device,
                &holder_id,
                &holder_id,
                &method,
                tool.as_deref(),
                "refused",
                Some(error.code.as_str()),
                400,
                false,
                started,
                None,
                None
            );
            return Err(CallError::new(error, trace));
        }
    };
    if let Some(bytes) = frame_over_budget(&params_value) {
        let error = payload_too_large(bytes);
        audit!(
            device,
            &holder_id,
            &holder_id,
            &method,
            tool.as_deref(),
            "refused",
            Some(error.code.as_str()),
            413,
            false,
            started,
            None,
            None
        );
        return Err(CallError::new(error, trace));
    }

    // One hop: the target hook in-process for this device, otherwise the target peer directly.
    let result = if device == self_id {
        let target = target_hook.or_else(super::installed_target);
        match target {
            Some(target) => target.mcp_call(&self_id, &params_value).await,
            None => Err(DirectError::retry(
                "group_unavailable",
                "this device's direct MCP target hook is not installed",
                1_000,
            )),
        }
    } else {
        backend
            .call_peer(device, "mcp.call", params_value, wait)
            .await
    };
    match result {
        Ok(response) => {
            if let Err(error) = validate_target_response(request, &response) {
                let status = error.http_status();
                audit!(
                    device,
                    &holder_id,
                    &holder_id,
                    &method,
                    tool.as_deref(),
                    "error",
                    Some(error.code.as_str()),
                    status,
                    true,
                    started,
                    None,
                    None
                );
                return Err(CallError::new(error, trace));
            }
            let (outcome, session, txn) = response_facts(&response, &method, tool.as_deref());
            audit!(
                device,
                &holder_id,
                &holder_id,
                &method,
                tool.as_deref(),
                outcome,
                None,
                200,
                true,
                started,
                session.as_deref(),
                txn.as_deref()
            );
            Ok(response)
        }
        Err(mut error) => {
            // A structured target timeout is a served timeout (the target wrote its own row),
            // not a transport failure; the contract code is `timeout` on the way out.
            if error.code == "target_timeout" {
                error.code = "timeout".to_owned();
            }
            let status = error.http_status();
            if error.transport {
                audit!(
                    device,
                    &holder_id,
                    &holder_id,
                    &method,
                    tool.as_deref(),
                    "sent_unacked",
                    Some(error.code.as_str()),
                    status,
                    false,
                    started,
                    None,
                    None
                );
            } else {
                audit!(
                    device,
                    &holder_id,
                    &holder_id,
                    &method,
                    tool.as_deref(),
                    "refused",
                    Some(error.code.as_str()),
                    status,
                    true,
                    started,
                    None,
                    None
                );
            }
            Err(CallError::new(error, trace))
        }
    }
}

fn epoch_now(backend: &dyn DirectBackend) -> u64 {
    backend.now_ms()
}

/// Validate the target's JSON-RPC answer before relaying or auditing it as served (review B4):
/// one object, `jsonrpc: "2.0"`, the request's exact id echoed, exactly one of `result`/`error`,
/// well-formed error object / result object, and within the 1 MiB mesh frame bound. A malformed
/// answer is a closed `bad_gateway`, never a relayed "ok"; there is no automatic retry.
fn validate_target_response(request: &Value, response: &Value) -> Result<(), DirectError> {
    let malformed = |why: &str| {
        DirectError::new(
            "bad_gateway",
            format!("the target's answer could not be trusted: {why}; nothing can be concluded from this call"),
        )
    };
    let Some(object) = response.as_object() else {
        return Err(malformed("the answer was not a JSON object"));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(malformed("jsonrpc was not 2.0"));
    }
    let Some(expected_id) = request.get("id") else {
        return Err(malformed("the request carried no id"));
    };
    if object.get("id") != Some(expected_id) {
        return Err(malformed("the answer id did not echo the request id"));
    }
    let has_result = object.contains_key("result");
    let has_error = object.contains_key("error");
    if has_result == has_error {
        return Err(malformed(
            "the answer must carry exactly one of result or error",
        ));
    }
    if let Some(error) = object.get("error") {
        let valid_error = error.as_object().is_some_and(|error| {
            error.get("code").and_then(Value::as_i64).is_some()
                && error.get("message").and_then(Value::as_str).is_some()
        });
        if !valid_error {
            return Err(malformed(
                "the error object needs a numeric code and a message",
            ));
        }
    }
    if let Some(result) = object.get("result") {
        let Some(result_object) = result.as_object() else {
            return Err(malformed("the result was not an object"));
        };
        match request.get("method").and_then(Value::as_str) {
            Some("tools/list") => {
                if !result_object.get("tools").is_some_and(Value::is_array) {
                    return Err(malformed("the tools/list result had no tools array"));
                }
            }
            Some("tools/call") => {
                if let Some(content) = result_object.get("content") {
                    if !content.is_array() {
                        return Err(malformed("the tools/call content was not an array"));
                    }
                }
            }
            _ => {}
        }
    }
    let size = serde_json::to_vec(response)
        .map(|bytes| bytes.len())
        .unwrap_or(usize::MAX);
    if size > summrise_mesh::frame::MAX_FRAME_BYTES {
        return Err(malformed("the answer exceeded the 1 MiB mesh frame limit"));
    }
    Ok(())
}

/// Serialized size of a target's JSON-RPC answer; `None` only when it cannot be encoded.
fn response_frame_over_budget(response: &Value) -> Option<usize> {
    let bytes = serde_json::to_vec(response)
        .map(|encoded| encoded.len())
        .unwrap_or(usize::MAX);
    (bytes > summrise_mesh::frame::MAX_FRAME_BYTES).then_some(bytes)
}

/// The run id a target answer names, when it carries one (a `runs.exec` result or failure).
pub(super) fn response_run_id(response: &Value) -> Option<String> {
    let result = response.get("result")?;
    if let Some(structured) = result.get("structuredContent") {
        for key in ["run_id", "id"] {
            if let Some(id) = structured.get(key).and_then(Value::as_str) {
                return Some(id.to_owned());
            }
        }
    }
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| blocks.first())
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)?;
    let parsed: Value = serde_json::from_str(text).ok()?;
    ["run_id", "id"]
        .iter()
        .find_map(|key| parsed.get(*key).and_then(Value::as_str).map(str::to_owned))
}

/// The MCP-readable tool error for a target answer that exceeded the 1 MiB mesh frame: the tool
/// ran, the answer was not delivered, and the caller is told what to do (with the run id when
/// the answer named one).
fn oversized_answer(
    request: &Value,
    tool: Option<&str>,
    target: &str,
    trace: &str,
    bytes: usize,
    response: &Value,
) -> Value {
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let call = match tool {
        Some(tool) => format!("{tool} on {target}"),
        None => "the MCP call".to_owned(),
    };
    let run_id = response_run_id(response);
    let mut data = json!({
        "code": "answer_too_large",
        "trace": trace,
        "cause": "frame_limit",
        "target": target,
        "tool": tool,
        "may_have_run": true,
        "frame_bytes": bytes,
        "frame_limit": summrise_mesh::frame::MAX_FRAME_BYTES,
        "next_action": "The tool ran and its answer was over the 1 MiB group mesh frame, so the answer was not delivered. Check the target's Activity; for runs.exec redirect output to a file and read it with files.read; do not re-run blindly.",
    });
    if let Some(run_id) = &run_id {
        data["run_id"] = json!(run_id);
    }
    let text = format!(
        "{call} ran, but its answer ({bytes} bytes) exceeded the 1 MiB group mesh frame limit, so it was not delivered; the tool may have had side effects{}. Check the target's Activity before retrying; for runs.exec redirect the command's output to a file and read it with files.read.",
        run_id
            .as_ref()
            .map(|id| format!(" (run {id})"))
            .unwrap_or_default()
    );
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "content": [{ "type": "text", "text": text }],
            "isError": true,
            "structuredContent": data,
        },
    })
}

/// Keep only tools the token's `tools` allowlist covers (exact names and patterns via the core's
/// `permits`; the control-plane exemption lives there too). The target applies the same filter,
/// and the gateway re-applies it before presenting the catalogue (review R6). `txn.*` and
/// `browser.cast` are never advertised to an AI client on any profile, so the gateway strips them
/// even if an upstream answer carried them (defense in depth; the target already filters by the
/// credential's profile).
fn filter_fleet_tools_list(response: &mut Value, patterns: &[String]) {
    if let Some(tools) = response
        .pointer_mut("/result/tools")
        .and_then(Value::as_array_mut)
    {
        tools.retain(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .map(|name| {
                    !name.starts_with("txn.")
                        && name != "browser.cast"
                        && summrise_core::auth::permits(patterns, name)
                })
                .unwrap_or(false)
        });
    }
}

/// Advertise the gateway's `device` selector on every fleet `tools/list` tool, matching host-mode
/// `entry::mcp::present::add_device_argument` (optional for a one-machine token, required when
/// the token reaches several machines). The selector chooses the call target, not the catalogue:
/// a multi-machine `tools/list` itself defaults to one in-scope machine's catalogue so standard
/// MCP clients can list tools. Also makes the selector discoverable to AI clients.
fn present_fleet_tools_list(response: &mut Value, scope_devices: &[String]) {
    let mut description = format!(
        "The device: the target machine id in this token's scope ({}).",
        scope_devices.join(", ")
    );
    let optional = scope_devices.len() == 1;
    if optional {
        description.push_str(" Optional here: it defaults to the only machine in scope.");
    } else {
        description.push_str(" Required when this token reaches several machines: choose the target machine for the call. A `tools/list` without it lists the gateway's own catalogue when in scope, otherwise the first in-scope machine's.");
    }
    let Some(tools) = response
        .get_mut("result")
        .and_then(|result| result.get_mut("tools"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for tool in tools {
        let Some(tool) = tool.as_object_mut() else {
            continue;
        };
        let schema = tool
            .entry("inputSchema")
            .or_insert_with(|| json!({ "type": "object" }));
        let Some(schema) = schema.as_object_mut() else {
            continue;
        };
        schema.entry("type").or_insert_with(|| json!("object"));
        let properties = schema.entry("properties").or_insert_with(|| json!({}));
        if let Some(properties) = properties.as_object_mut() {
            properties.insert(
                "device".to_owned(),
                json!({
                    "type": "string",
                    "description": description.clone(),
                    "enum": scope_devices,
                }),
            );
        }
        if !optional {
            let required = schema.entry("required").or_insert_with(|| json!([]));
            if let Some(required) = required.as_array_mut() {
                if !required.iter().any(|value| value == "device") {
                    required.push(json!("device"));
                }
            }
        }
    }
}

/// `POST /mcp/all` direct path: validate the fleet token locally, resolve the target, call it
/// directly with the token presented unchanged.
#[allow(clippy::result_large_err)]
#[allow(dead_code)]
pub async fn call_fleet(
    backend: Arc<dyn DirectBackend>,
    target_hook: Option<Arc<DirectTarget>>,
    token: &str,
    request: &Value,
) -> Result<Value, CallError> {
    call_fleet_observed(backend, target_hook, token, request, None).await
}

/// [`call_fleet`] with the gateway's boot-scoped Access state, so the observed `/mcp/all`
/// `initialize.clientInfo` (display attribution only) and last activity reach
/// `GET /api/local/clients`. Production passes `Some`; tests without an HTTP route pass `None`.
#[allow(clippy::result_large_err)]
pub(crate) async fn call_fleet_observed(
    backend: Arc<dyn DirectBackend>,
    target_hook: Option<Arc<DirectTarget>>,
    token: &str,
    request: &Value,
    access: Option<&crate::operator::access::AccessState>,
) -> Result<Value, CallError> {
    let started = Instant::now();
    let trace = crate::entry::mcp::forward::mint_trace();
    let method = request_method(request);
    let id = request_id(request);
    let tool = request_tool(request);
    let Some(view) = backend.view().await else {
        return Err(CallError::fleet(
            DirectError::retry(
                "group_unavailable",
                "this device has no canonical group state for a direct call",
                1_000,
            ),
            trace,
            "",
            true,
            &method,
        ));
    };
    let self_id = view.this_device_id.clone();
    let epoch = view.epoch;
    let elapsed = |started: Instant| elapsed_ms(started);

    macro_rules! audit {
        ($target:expr, $token_id:expr, $holder:expr, $method:expr, $tool:expr, $outcome:expr, $refusal:expr, $status:expr, $reached:expr, $started:expr, $session:expr, $txn:expr) => {
            CallerAudit {
                trace: &trace,
                group_id: &view.group_id,
                caller_device_id: &self_id,
                target_device_id: $target,
                door: "fleet",
                credential_kind: "fleet_token",
                credential_id: $token_id,
                token_id: $token_id,
                holder_id: $holder,
                method: $method,
                tool: $tool,
                epoch,
            }
            .write(
                &*backend,
                $outcome,
                $refusal,
                $status,
                $reached,
                elapsed($started),
                $session,
                $txn,
            )
            .await
        };
    }

    // A removed machine's gateway cannot forward any token, even an unrevoked one. Refuse as the
    // token family so the AI client re-authenticates rather than learning membership facts.
    if !view.is_member(&self_id) {
        let error = DirectError::new(
            "invalid_token",
            "this machine is not a current member of the group",
        );
        audit!(
            "",
            "",
            "",
            &method,
            tool.as_deref(),
            "refused",
            Some(error.code.as_str()),
            401,
            false,
            started,
            None,
            None
        );
        return Err(CallError::fleet(error, trace, "", false, &method));
    }

    // Local token validation (same rules the target re-applies authoritatively).
    let error = if !is_fleet_token_shape(token) {
        Some(DirectError::new(
            "invalid_token",
            "the bearer is not a well-formed fleet token",
        ))
    } else {
        let hash = token_hash(token);
        let record = view
            .snapshot
            .tokens
            .iter()
            .find(|record| record.token_hash == hash);
        match record {
            None => Some(DirectError::new(
                "invalid_token",
                "the fleet token is not valid for this group",
            )),
            Some(record)
                if view.snapshot.revocations.iter().any(|revocation| {
                    revocation.token_id == record.id || revocation.token_hash == hash
                }) =>
            {
                Some(DirectError::new(
                    "invalid_token",
                    "the fleet token is not valid for this group",
                ))
            }
            Some(record)
                if record
                    .expires_at_ms
                    .is_some_and(|expires| expires <= epoch_now(backend.as_ref())) =>
            {
                Some(DirectError::new(
                    "invalid_token",
                    "the fleet token has expired",
                ))
            }
            Some(record) if record.epoch != view.epoch => Some(DirectError::new(
                "stale_epoch",
                "the fleet token was minted for an older group epoch; re-mint it",
            )),
            Some(record) => {
                // Bind the request to this token record for the rest of the flow.
                let _ = record;
                None
            }
        }
    };
    if let Some(error) = error {
        audit!(
            "",
            "",
            "",
            &method,
            tool.as_deref(),
            "refused",
            Some(error.code.as_str()),
            error.http_status(),
            false,
            started,
            None,
            None
        );
        return Err(CallError::fleet(error, trace, "", false, &method));
    }
    let hash = token_hash(token);
    let record = view
        .snapshot
        .tokens
        .iter()
        .find(|record| record.token_hash == hash)
        .expect("the token was matched above");
    let token_id = record.id.clone();
    let holder_id = format!("token:{token_id}:{self_id}");
    let scope_devices: Vec<String> = record
        .device_ids
        .iter()
        .filter(|id| view.is_member(id))
        .cloned()
        .collect();

    // Gateway-side Access observation: last initialize's clientInfo (display attribution only;
    // "last initialize wins") and any holder activity on this device. Stateless between calls —
    // the observation is boot-scoped memory, never a claim about a live connection.
    if let Some(access) = access {
        let client = if method == "initialize" {
            parse_client_info(request)
        } else {
            None
        };
        access
            .observed
            .note_fleet_activity(&token_id, client, crate::http::now_ms());
    }

    // Local methods: initialize/ping describe/answer the gateway without a target dial.
    if method == "initialize" {
        audit!(
            "", &token_id, &holder_id, &method, None, "ok", None, 200, true, started, None, None
        );
        return Ok(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": fleet_initialize_result(&scope_devices),
        }));
    }
    if method == "ping" {
        audit!(
            "", &token_id, &holder_id, &method, None, "ok", None, 200, true, started, None, None
        );
        return Ok(json!({ "jsonrpc": "2.0", "id": id, "result": {} }));
    }
    if !matches!(method.as_str(), "tools/call" | "tools/list") {
        audit!(
            "",
            &token_id,
            &holder_id,
            &method,
            tool.as_deref(),
            "refused",
            Some("unsupported_method"),
            200,
            false,
            started,
            None,
            None
        );
        return Ok(jsonrpc_error_body(
            id,
            -32601,
            "the gateway supports initialize, ping, tools/list and tools/call",
        ));
    }
    if method == "tools/call" && tool.is_none() {
        audit!(
            "",
            &token_id,
            &holder_id,
            &method,
            None,
            "refused",
            Some("invalid_params"),
            200,
            false,
            started,
            None,
            None
        );
        return Ok(jsonrpc_error_body(
            id,
            -32602,
            "invalid params: tools/call requires params.name",
        ));
    }

    // Target selection: Task API routing for `task.begin`/`task.update`/`task.end`/`task.status`,
    // else the explicit-device-or-single-device default.
    let mut forwarded = request.clone();
    let taken = take_device_argument(&mut forwarded);
    let target = match resolve_call_target(
        tool.as_deref(),
        taken,
        request,
        record,
        &view,
        &self_id,
        &method,
    ) {
        FleetCallRoute::Target(target) => target,
        FleetCallRoute::TaskUnknown => {
            audit!(
                "",
                &token_id,
                &holder_id,
                &method,
                tool.as_deref(),
                "refused",
                Some("task_unknown"),
                200,
                false,
                started,
                None,
                None
            );
            return Ok(task_unknown_tool_result(
                id,
                tool.as_deref().unwrap_or("task"),
            ));
        }
        FleetCallRoute::Refusal(FleetTargetRefusal::Unavailable { device, cause }) => {
            let status = if cause == "unknown_device" { 404 } else { 403 };
            audit!(
                "",
                &token_id,
                &holder_id,
                &method,
                tool.as_deref(),
                "refused",
                Some(cause),
                status,
                false,
                started,
                None,
                None
            );
            return Ok(jsonrpc_error_body_data(
                id,
                -32602,
                &unavailable_device_message(&device),
                json!({ "device": device }),
            ));
        }
        FleetCallRoute::Refusal(refusal) => {
            let message = refusal.jsonrpc_message();
            let cause = refusal.audit_code();
            let status = refusal.audit_status();
            audit!(
                "",
                &token_id,
                &holder_id,
                &method,
                tool.as_deref(),
                "refused",
                Some(cause),
                status,
                false,
                started,
                None,
                None
            );
            return Ok(jsonrpc_error_body(id, -32602, message));
        }
    };

    // Build the direct frame: the opaque bearer travels unchanged; the target verifies it.
    let (wait, exec_ms) = budget_for(request);
    let params = DirectCallParams {
        group_id: view.group_id.clone(),
        target: target.clone(),
        trace: trace.clone(),
        request: forwarded,
        caller_device_id: self_id.clone(),
        epoch: view.epoch,
        door: Door::Fleet,
        credential: DirectCredential::FleetToken {
            token: token.to_owned(),
        },
        deadline_ms: Some(exec_ms),
        epoch_proof: caller_epoch_proof(&*backend, view.epoch).await,
    };
    let params_value = match serde_json::to_value(&params) {
        Ok(value) => value,
        Err(_) => {
            let error = DirectError::new("invalid_request", "the fleet call could not be encoded");
            audit!(
                &target,
                &token_id,
                &holder_id,
                &method,
                tool.as_deref(),
                "refused",
                Some(error.code.as_str()),
                400,
                false,
                started,
                None,
                None
            );
            return Err(CallError::fleet(error, trace, &target, true, &method));
        }
    };
    if let Some(bytes) = frame_over_budget(&params_value) {
        let error = payload_too_large(bytes);
        audit!(
            &target,
            &token_id,
            &holder_id,
            &method,
            tool.as_deref(),
            "refused",
            Some(error.code.as_str()),
            413,
            false,
            started,
            None,
            None
        );
        return Err(CallError::fleet(error, trace, &target, true, &method));
    }

    let result = if target == self_id {
        let hook = target_hook.or_else(super::installed_target);
        match hook {
            Some(hook) => hook.mcp_call(&self_id, &params_value).await,
            None => Err(DirectError::retry(
                "group_unavailable",
                "this device's direct MCP target hook is not installed",
                1_000,
            )),
        }
    } else {
        backend
            .call_peer(&target, "mcp.call", params_value, wait)
            .await
    };
    match result {
        Ok(response) => {
            // A target answer that executed but is larger than one 1 MiB mesh frame cannot be
            // relayed. Answer a clear MCP tool error naming the limit (and the run id when the
            // answer names one) instead of the misleading "nothing can be concluded" bad_gateway;
            // the target's own row and call audit still record that the tool ran.
            if method == "tools/call" {
                if let Some(bytes) = response_frame_over_budget(&response) {
                    let (_outcome, session, txn) =
                        response_facts(&response, &method, tool.as_deref());
                    audit!(
                        &target,
                        &token_id,
                        &holder_id,
                        &method,
                        tool.as_deref(),
                        "error",
                        Some("answer_too_large"),
                        200,
                        true,
                        started,
                        session.as_deref(),
                        txn.as_deref()
                    );
                    return Ok(oversized_answer(
                        request,
                        tool.as_deref(),
                        &target,
                        &trace,
                        bytes,
                        &response,
                    ));
                }
            }
            if let Err(error) = validate_target_response(request, &response) {
                let status = error.http_status();
                audit!(
                    &target,
                    &token_id,
                    &holder_id,
                    &method,
                    tool.as_deref(),
                    "error",
                    Some(error.code.as_str()),
                    status,
                    true,
                    started,
                    None,
                    None
                );
                return Err(CallError::fleet(error, trace, &target, true, &method));
            }
            let (outcome, session, txn) = response_facts(&response, &method, tool.as_deref());
            audit!(
                &target,
                &token_id,
                &holder_id,
                &method,
                tool.as_deref(),
                outcome,
                None,
                200,
                true,
                started,
                session.as_deref(),
                txn.as_deref()
            );
            let mut response = response;
            if method == "tools/list" {
                filter_fleet_tools_list(&mut response, &record.tools);
                present_fleet_tools_list(&mut response, &scope_devices);
            }
            Ok(response)
        }
        Err(mut error) => {
            // A structured target timeout is a served timeout (the target wrote its own row),
            // not a transport failure; the contract code is `timeout` on the way out.
            if error.code == "target_timeout" {
                error.code = "timeout".to_owned();
            }
            let status = error.http_status();
            if error.transport {
                audit!(
                    &target,
                    &token_id,
                    &holder_id,
                    &method,
                    tool.as_deref(),
                    "sent_unacked",
                    Some(error.code.as_str()),
                    status,
                    false,
                    started,
                    None,
                    None
                );
            } else {
                audit!(
                    &target,
                    &token_id,
                    &holder_id,
                    &method,
                    tool.as_deref(),
                    "refused",
                    Some(error.code.as_str()),
                    status,
                    true,
                    started,
                    None,
                    None
                );
            }
            Err(CallError::fleet(error, trace, &target, true, &method))
        }
    }
}

/// Member-authorized Activity fanout: read this device's group rows and each other canonical
/// member's over `audit.read`, in parallel with bounded waits (5 s overall, 1.5 s per peer,
/// ≤200 rows/peer/page). Peer rows are strictly validated (group scope, this group, bounded
/// fields, concerns the returning peer) before merging by `(trace, caller, target)` (target
/// authoritative within the pair); label unreachable members and return `partial` when any
/// observation failed. Request-driven only; never a 1 Hz loop.
pub async fn activity_audit(
    backend: Arc<dyn DirectBackend>,
    limit: usize,
) -> Result<Value, DirectError> {
    let limit = limit.clamp(1, MAX_ACTIVITY_ROWS);
    let Some(view) = backend.view().await else {
        return Err(DirectError::retry(
            "group_unavailable",
            "this device has no canonical group state for Activity",
            1_000,
        ));
    };
    let self_id = view.this_device_id.clone();
    if !view.is_member(&self_id) {
        return Err(DirectError::new(
            "not_a_member",
            "this machine is not a current member of the group",
        ));
    }
    let started = Instant::now();
    let local_rows = backend.audit().read_newest(limit).await;
    let local_count = local_rows.len();
    let mut all_rows: Vec<GroupAuditRow> = local_rows;

    let peers: Vec<String> = view
        .snapshot
        .members
        .iter()
        .filter(|id| **id != self_id)
        .cloned()
        .collect();
    let mut results: std::collections::HashMap<String, Result<Value, DirectError>> =
        std::collections::HashMap::new();
    let mut set: JoinSet<(String, Result<Value, DirectError>)> = JoinSet::new();
    for (index, peer) in peers.iter().enumerate() {
        let backend = Arc::clone(&backend);
        let peer = peer.clone();
        let group_id = view.group_id.clone();
        // Small deterministic spread so 16 peers do not dial in lockstep (no timer, no 1 Hz).
        let jitter = (index as u64) * 37 % 75;
        set.spawn(async move {
            let params = json!({ "group_id": group_id, "limit": limit });
            let call = async {
                tokio::time::sleep(Duration::from_millis(jitter)).await;
                backend
                    .call_peer(&peer, "audit.read", params, FANOUT_PER_PEER)
                    .await
            };
            let outcome =
                match tokio::time::timeout(FANOUT_PER_PEER + Duration::from_millis(jitter), call)
                    .await
                {
                    Ok(result) => result,
                    Err(_) => Err(DirectError::transport(
                        "timeout",
                        "the peer did not answer the Activity read in time",
                        None,
                    )),
                };
            (peer, outcome)
        });
    }
    let deadline = tokio::time::Instant::now() + FANOUT_OVERALL;
    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            set.abort_all();
            break;
        }
        match tokio::time::timeout(deadline - now, set.join_next()).await {
            Ok(Some(Ok((peer, result)))) => {
                results.insert(peer, result);
            }
            Ok(Some(Err(_))) => {
                // A task panicked; continue collecting the rest and mark the others below.
            }
            Ok(None) => break,
            Err(_) => {
                set.abort_all();
                break;
            }
        }
    }

    let observed_ms = backend.now_ms();
    let mut members = vec![json!({
        "id": self_id,
        "name": view.member_name(&self_id),
        "reachable": true,
        "rows": local_count,
        "observed_ms": observed_ms,
        "error": null,
    })];
    let mut unreachable: Vec<Value> = Vec::new();
    let mut partial = false;
    for peer in &peers {
        let peer_observed = backend.now_ms();
        match results.get(peer) {
            Some(Ok(result)) => {
                let rows = result
                    .get("rows")
                    .and_then(Value::as_array)
                    .map(|rows| {
                        rows.iter()
                            .filter_map(|row| {
                                serde_json::from_value::<GroupAuditRow>(row.clone()).ok()
                            })
                            .filter(|row| row.validate_peer_row(peer, &view.group_id))
                            .take(limit)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let count = rows.len();
                all_rows.extend(rows);
                members.push(json!({
                    "id": peer,
                    "name": view.member_name(peer),
                    "reachable": true,
                    "rows": count,
                    "observed_ms": peer_observed,
                    "error": null,
                }));
            }
            other => {
                partial = true;
                let error = match other {
                    Some(Err(error)) => error.code.clone(),
                    Some(Ok(_)) => "invalid_response".to_owned(),
                    None => "timeout".to_owned(),
                };
                let error = if error == "target_unreachable" {
                    "unreachable".to_owned()
                } else {
                    error
                };
                members.push(json!({
                    "id": peer,
                    "name": view.member_name(peer),
                    "reachable": false,
                    "rows": 0,
                    "observed_ms": peer_observed,
                    "error": error,
                }));
                unreachable.push(json!({
                    "id": peer,
                    "name": view.member_name(peer),
                    "error": error,
                }));
            }
        }
    }
    let merged = merge_rows(all_rows, limit);
    let returned = merged.len();
    let lines = serde_json::to_value(&merged).unwrap_or_else(|_| json!([]));
    let _ = started;
    Ok(json!({
        "lines": lines,
        "window": { "limit": limit, "returned": returned },
        "partial": partial,
        "observed_ms": observed_ms,
        "members": members,
        "unreachable": unreachable,
        "note": "group rows from reachable machines only",
    }))
}

// ── HTTP handlers and closed error shapes ──────────────────────────────────────────────────

fn retry_after_header(response: &mut Response, error: &DirectError) {
    if let Some(ms) = error.retry_after_ms() {
        let seconds = ms.div_ceil(1_000).max(1).to_string();
        if let Ok(value) = HeaderValue::from_str(&seconds) {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
    }
}

/// The page's closed error document (`/api/group/mcp`, `/api/group/audit`): `message` beside
/// `{"error":{"code","message"}}`, with `trace` and `retry_after_ms` where meaningful.
pub fn page_error_response(error: &DirectError, trace: &str) -> Response {
    let status = StatusCode::from_u16(error.http_status()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut error_object = json!({ "code": error.code, "message": error.message });
    if !trace.is_empty() {
        error_object["trace"] = json!(trace);
    }
    let mut body = json!({
        "error": error_object,
        "message": error.message,
    });
    if !trace.is_empty() {
        body["trace"] = json!(trace);
    }
    if let Some(ms) = error.retry_after_ms() {
        body["retry_after_ms"] = json!(ms);
    }
    let mut response = (status, Json(body)).into_response();
    retry_after_header(&mut response, error);
    response
}

/// The `/mcp/all` closed error document: `{"error": code, "message": ...}`; a token-family 401
/// carries the aggregate door's `WWW-Authenticate` challenge, and 429/503/504 carry `Retry-After`.
pub fn fleet_error_response(error: &DirectError, trace: &str) -> Response {
    let status = StatusCode::from_u16(error.http_status()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut body = json!({ "error": error.code, "message": error.message });
    if !trace.is_empty() {
        body["trace"] = json!(trace);
    }
    if let Some(ms) = error.retry_after_ms() {
        body["retry_after_ms"] = json!(ms);
    }
    let mut response = (status, Json(body)).into_response();
    if status == StatusCode::UNAUTHORIZED && error.is_token_family() {
        response.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"summrise-console\", error=\"invalid_token\""),
        );
    }
    retry_after_header(&mut response, error);
    response
}

/// `POST /api/group/mcp` hostless branch. The caller (`http/group.rs`) has already applied the
/// route's anti-authority, body, JSON-RPC and notification checks; this resolves the backend,
/// runs the direct call and shapes the answer.
pub async fn page_mcp(page_holder_header: Option<&str>, device: &str, request: &Value) -> Response {
    let Some(backend) = super::installed_backend() else {
        return page_error_response(
            &DirectError::retry(
                "group_unavailable",
                "the hostless direct MCP path is not wired on this device",
                1_000,
            ),
            "",
        );
    };
    let target = super::installed_target();
    match call_page(backend, target, page_holder_header, device, request).await {
        Ok(value) => json_ok(value),
        Err(failure) => page_error_response(&failure.error, &failure.trace),
    }
}

/// The closed cause word a `/mcp/all` failure data carries (short, never a raw message).
fn fleet_failure_cause(error: &DirectError) -> &'static str {
    if error.transport {
        return match error.code.as_str() {
            "timeout" => "timeout",
            "target_unreachable" => "unreachable",
            _ => "transport",
        };
    }
    match error.code.as_str() {
        "timeout" | "target_timeout" => "timeout",
        "rate_limited" => "rate_limited",
        "group_unavailable" => "unavailable",
        "bad_gateway" | "internal_error" | "storage_error" => "bad_gateway",
        "token_not_synced" => "not_synced",
        "invalid_token" => "invalid_token",
        "stale_epoch" => match error.cause {
            Some("target_behind") => "target_behind",
            Some("token_stale") => "token_stale",
            _ => "caller_behind",
        },
        _ if error.http_status() >= 500 => "unavailable",
        _ => "refused",
    }
}

/// Whether retrying the same fleet call can help (closed; the `data.retryable` flag).
fn fleet_failure_retryable(error: &DirectError) -> bool {
    !matches!(
        error.code.as_str(),
        "payload_too_large"
            | "invalid_request"
            | "device_in_wrapper"
            | "tool_not_permitted"
            | "destructive_not_permitted"
            | "device_not_permitted"
            | "unknown_device"
            | "legacy_grant_refused"
            | "not_a_member"
            | "invalid_token"
            | "invalid_grant"
            | "unsupported_credential"
    )
}

fn fleet_failure_next_action(error: &DirectError, target: &str) -> String {
    let target_name = if target.is_empty() {
        "the target machine"
    } else {
        target
    };
    match error.code.as_str() {
        "target_unreachable" => {
            "check that the machine is online, then retry in about 1 second".to_owned()
        }
        "timeout" | "target_timeout" => format!(
            "check {target_name}'s Activity before retrying; a long run may still be finishing"
        ),
        "rate_limited" => "wait for the indicated retry delay, then retry".to_owned(),
        // R5: name the machine that is actually behind. A caller that is ahead must not be told
        // to sync itself; a stale mint gets re-mint advice.
        "stale_epoch" => match error.cause {
            Some("target_behind") => {
                "sync or refresh the target machine, then retry (this machine is ahead)".to_owned()
            }
            Some("token_stale") => "re-mint the fleet token, then retry".to_owned(),
            _ => "sync this device's group state, then retry".to_owned(),
        },
        // R12: a token the target has not synced yet converges by syncing the target, not by
        // re-minting in a loop; re-mint remains the fallback if syncing does not resolve it.
        "token_not_synced" => {
            "sync or refresh the target machine, then retry; re-mint only if it persists".to_owned()
        }
        "invalid_token" => "re-mint the fleet token, then retry".to_owned(),
        "not_a_member" => {
            "this machine is no longer in the group; re-join with a fresh invite".to_owned()
        }
        "unsupported_credential" | "legacy_grant_refused" => {
            "use a hostless fleet token".to_owned()
        }
        "tool_not_permitted" => "use a tool in the token's scope, or re-mint the token".to_owned(),
        "destructive_not_permitted" => {
            "re-mint the token with destructive consent if intended".to_owned()
        }
        "device_not_permitted" => "name a machine that is in the token's scope".to_owned(),
        "unknown_device" => "check the machine id and the token's scope".to_owned(),
        "payload_too_large" => "shorten the payload and retry".to_owned(),
        "group_unavailable" => {
            "retry in about 1 second; if it repeats, check the target's state".to_owned()
        }
        "bad_gateway" | "internal_error" => {
            "check the target's Activity before retrying; if it repeats, check the target's version"
                .to_owned()
        }
        _ if fleet_failure_retryable(error) => "retry in about 1 second".to_owned(),
        _ => "fix the request or credential, then retry".to_owned(),
    }
}

fn fleet_failure_data(
    error: &DirectError,
    trace: &str,
    target: &str,
    tool: Option<&str>,
    may_have_run: bool,
) -> Value {
    let mut data = json!({
        "code": error.code,
        "trace": trace,
        "cause": fleet_failure_cause(error),
        "target": target,
        "tool": tool,
        "may_have_run": may_have_run,
        "retryable": fleet_failure_retryable(error),
        "next_action": fleet_failure_next_action(error, target),
    });
    if let Some(ms) = error.retry_after_ms() {
        data["retry_after_ms"] = json!(ms);
    }
    data
}

/// A sentence an MCP client can act on: what was attempted, whether a tool may have run, and
/// what to do next. A bare HTTP 5xx is rendered by the DSH client as
/// `CLIENT_HTTP_NOT_IMPLEMENTED`, which hides all three (M1).
fn fleet_failure_text(
    error: &DirectError,
    target: &str,
    method: &str,
    tool: Option<&str>,
    may_have_run: bool,
) -> String {
    let target_name = if target.is_empty() {
        "the target machine"
    } else {
        target
    };
    let call = match tool {
        Some(tool) => format!("{tool} on {target_name}"),
        None if method.is_empty() => "the MCP call".to_owned(),
        None => format!("{method} from {target_name}"),
    };
    match error.code.as_str() {
        "target_unreachable" => format!(
            "{call} did not complete: the target machine could not be reached directly (it may be offline, restarting or have no mesh route). {}. Retry in about 1 second.",
            if may_have_run {
                "The tool may or may not have run; check the target's Activity before retrying"
            } else {
                "No tool ran"
            }
        ),
        "timeout" | "target_timeout" => format!(
            "{call} did not answer before its deadline. {}. Retry in about 1 second.",
            if may_have_run {
                format!("The tool may still be running on {target_name}; check its Activity before retrying")
            } else {
                "No tool ran".to_owned()
            }
        ),
        "rate_limited" => format!(
            "{call} was refused by the target (too many requests). Nothing ran. Retry after the indicated wait."
        ),
        // R5: direction-correct remediation. The caller is only told to sync itself when it is
        // the machine behind; an ahead caller is told to sync/refresh the target.
        "stale_epoch" => match error.cause {
            Some("target_behind") => format!(
                "{call} was refused because the target's group state is behind this machine's (the target could not verify this machine's epoch proof). Nothing ran. Sync or refresh the target machine and retry; this machine does not need to sync."
            ),
            Some("token_stale") => format!(
                "{call} was refused: the fleet token was minted for an older group epoch. Nothing ran. Re-mint the fleet token and retry."
            ),
            _ => format!(
                "{call} was refused because this machine's group state is behind the target's. Nothing ran. Sync this device's group state, then retry."
            ),
        },
        // R12: unsynced mint at the target is not a reason to loop on re-mint.
        "token_not_synced" => format!(
            "{call} was refused because the target has not synced this fleet token's mint yet (or the token is not valid for that target). Nothing ran. Sync or refresh the target machine and retry; if it persists, check the token or re-mint it."
        ),
        "not_a_member" => format!(
            "{call} was refused: this machine is not a current member of the group. Nothing ran. Re-join with a fresh invite."
        ),
        "invalid_token" => format!(
            "{call} was refused by the target: the fleet token is not valid there. Nothing ran. Re-mint the token and retry."
        ),
        "unsupported_credential" | "legacy_grant_refused" => format!(
            "{call} was refused: the target does not accept this credential. Nothing ran. Use a hostless fleet token."
        ),
        "tool_not_permitted" => format!(
            "{call} was refused: the fleet token does not include this tool. Nothing ran. Use a tool in the token's scope or re-mint the token."
        ),
        "destructive_not_permitted" => format!(
            "{call} was refused: the fleet token does not permit destructive tools on {target_name}. Nothing ran. Re-mint the token with destructive consent if intended."
        ),
        "device_not_permitted" => format!(
            "{call} was refused: the fleet token does not include {target_name}. Nothing ran. Name a machine in the token's scope."
        ),
        "unknown_device" => format!(
            "{call} was not sent: {target_name} is not a member of this group. Nothing ran. Check the machine id and the token's scope."
        ),
        "payload_too_large" => format!(
            "{call} is too large for one mesh frame (1 MiB); nothing was sent. Shorten the payload and retry."
        ),
        "group_unavailable" => format!(
            "{call} was not sent: the target does not serve direct group MCP right now. Retry in about 1 second."
        ),
        "bad_gateway" | "internal_error" => format!(
            "{call} got an answer the caller could not trust; the tool may have run. Check the target's Activity before retrying."
        ),
        "invalid_request" | "device_in_wrapper" => format!(
            "{call} was refused as malformed: {}. Nothing ran. Fix the request and retry.",
            error.message
        ),
        _ => format!(
            "{call} failed before completing ({}). Nothing ran. Retry in about 1 second.",
            error.code
        ),
    }
}

/// Present one `/mcp/all` backend/transport/refusal failure as an MCP-readable HTTP-200 answer:
/// an `isError` tool result for `tools/call`, a JSON-RPC error otherwise, always carrying
/// `data`/`structuredContent` with code, trace, cause, target, tool, `may_have_run` and retry
/// advice. Audit already recorded the real status (5xx/4xx).
pub(super) fn fleet_mcp_failure_response(
    error: &DirectError,
    trace: &str,
    request: &Value,
    target: &str,
    may_have_run: bool,
) -> Response {
    let id = request_id(request);
    let method = request_method(request);
    let tool = request_tool(request);
    let data = fleet_failure_data(error, trace, target, tool.as_deref(), may_have_run);
    let text = fleet_failure_text(error, target, &method, tool.as_deref(), may_have_run);
    if method == "tools/call" && tool.is_some() {
        let result = json!({
            "content": [{ "type": "text", "text": text }],
            "isError": true,
            "structuredContent": data,
        });
        return (
            StatusCode::OK,
            Json(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            })),
        )
            .into_response();
    }
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": -32000,
                "message": text,
                "data": data,
            },
        })),
    )
        .into_response()
}

/// `POST /mcp/all` hostless branch; the caller (`http/group.rs`) has already applied the body,
/// content-type, Accept, bearer-shape and JSON-RPC checks.
#[allow(dead_code)]
pub async fn fleet_mcp(token: &str, request: &Value) -> Response {
    fleet_mcp_observed(token, request, None).await
}

/// [`fleet_mcp`] with the gateway's boot-scoped Access state for `/mcp/all` observations.
pub(crate) async fn fleet_mcp_observed(
    token: &str,
    request: &Value,
    access: Option<&crate::operator::access::AccessState>,
) -> Response {
    let Some(backend) = super::installed_backend() else {
        let error = DirectError::retry(
            "group_unavailable",
            "the hostless direct MCP path is not wired on this device",
            1_000,
        );
        return fleet_mcp_failure_response(&error, "", request, "", false);
    };
    let target = super::installed_target();
    match call_fleet_observed(backend, target, token, request, access).await {
        Ok(value) => json_ok(value),
        Err(failure) => {
            if failure.mcp_readable {
                fleet_mcp_failure_response(
                    &failure.error,
                    &failure.trace,
                    request,
                    &failure.target,
                    failure.may_have_run,
                )
            } else {
                fleet_error_response(&failure.error, &failure.trace)
            }
        }
    }
}

/// `GET /api/group/audit` hostless branch: the bounded member-authorized fanout.
pub async fn activity(limit: u64) -> Response {
    let Some(backend) = super::installed_backend() else {
        return page_error_response(
            &DirectError::retry(
                "group_unavailable",
                "the hostless direct MCP path is not wired on this device",
                1_000,
            ),
            "",
        );
    };
    match activity_audit(backend, limit as usize).await {
        Ok(value) => json_ok(value),
        Err(error) => page_error_response(&error, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_names_the_tokens_scope_without_dialing() {
        let one = fleet_initialize_result(&["aa".repeat(32)]);
        assert_eq!(one["protocolVersion"], "2025-06-18");
        assert!(one["instructions"]
            .as_str()
            .unwrap()
            .contains("1 Summrise machine(s)"));
        let many = fleet_initialize_result(&["aa".repeat(32), "bb".repeat(32)]);
        assert!(many["instructions"]
            .as_str()
            .unwrap()
            .contains("2 Summrise machine(s)"));
        assert!(many["instructions"]
            .as_str()
            .unwrap()
            .contains("required `device`"));
    }

    #[test]
    fn taking_the_device_argument_removes_it_and_reports_its_shape() {
        let mut request = json!({"method":"tools/call","params":{"name":"files.list","arguments":{"device":"aa","x":1}}});
        match take_device_argument(&mut request) {
            TakenDevice::Named(device) => assert_eq!(device, "aa"),
            _ => panic!("expected a named device"),
        }
        assert!(request["params"]["arguments"].get("device").is_none());
        assert_eq!(request["params"]["arguments"]["x"], 1);
        let mut absent =
            json!({"method":"tools/call","params":{"name":"files.list","arguments":{}}});
        assert!(matches!(
            take_device_argument(&mut absent),
            TakenDevice::Absent
        ));
        let mut invalid =
            json!({"method":"tools/call","params":{"name":"files.list","arguments":{"device":3}}});
        assert!(matches!(
            take_device_argument(&mut invalid),
            TakenDevice::Invalid
        ));
    }

    #[test]
    fn page_holder_resolution_accepts_a_valid_header_and_rejects_a_bad_one() {
        let caller = "11".repeat(32);
        let target = "22".repeat(32);
        let header = "ab".repeat(16);
        assert_eq!(
            resolve_page_holder(Some(&header), &caller, &target),
            Ok(header.clone())
        );
        assert_eq!(
            resolve_page_holder(None, &caller, &target),
            Ok(default_page_holder(&caller, &target))
        );
        assert_eq!(
            resolve_page_holder(Some("not-hex"), &caller, &target)
                .unwrap_err()
                .code,
            "invalid_request"
        );
    }

    #[test]
    fn oversized_answer_is_a_structured_tool_error_with_the_run_id() {
        let request = json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": { "name": "runs.exec", "arguments": { "command": "x" } }
        });
        let response = json!({
            "jsonrpc": "2.0", "id": 9,
            "result": { "content": [{ "type": "text", "text": "{\"id\":\"run-xyz\"}" }], "isError": false }
        });
        let answer = oversized_answer(
            &request,
            Some("runs.exec"),
            "target-1",
            "trace-1",
            1_200_000,
            &response,
        );
        assert_eq!(answer["id"], 9, "{answer}");
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        let data = &answer["result"]["structuredContent"];
        assert_eq!(data["code"], "answer_too_large", "{answer}");
        assert_eq!(data["cause"], "frame_limit", "{answer}");
        assert_eq!(data["target"], "target-1", "{answer}");
        assert_eq!(data["tool"], "runs.exec", "{answer}");
        assert_eq!(data["may_have_run"], true, "{answer}");
        assert_eq!(data["frame_bytes"], 1_200_000, "{answer}");
        assert_eq!(data["frame_limit"], 1_048_576, "{answer}");
        assert_eq!(data["run_id"], "run-xyz", "{answer}");
        assert!(
            data["next_action"]
                .as_str()
                .is_some_and(|text| text.contains("files.read")),
            "{answer}"
        );
        let text = answer["result"]["content"][0]["text"]
            .as_str()
            .expect("a text block");
        assert!(
            text.contains("run run-xyz") && text.contains("1200000 bytes"),
            "{answer}"
        );
        let big = json!({"result": {"content": [{"type": "text", "text": "x".repeat(1_100_000)}]}});
        assert!(response_frame_over_budget(&big).is_some());
        assert!(response_frame_over_budget(&json!({"result": {"content": []}})).is_none());
    }
}
