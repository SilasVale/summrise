//! The standard MCP transport's pure half: the bearer (a grant envelope, a permanent token, or the
//! C1 principal credential), the media types, the one local answer and the tool filter.
//!
//! The route itself (`POST /mcp/:id`) lives in `http.rs`, beside the custom envelope the page uses.
//! Everything here is a function of bytes the route has already decided are worth parsing: no state,
//! no I/O, no logging. That is what makes the protocol shape testable without a device channel or a
//! socket, and it keeps the handler's decisions readable as an order of checks rather than a body of
//! parsing.

use axum::http::{header, HeaderMap};
use serde_json::{json, Value};
use summrise_core::grant::GrantEnvelope;
use summrise_protocol::{PrincipalCredential, MAX_CREDENTIAL_BYTES};

/// The MCP protocol version this endpoint speaks.
///
/// It is the version the console answers, not the version a client asks for: a client that cannot
/// speak it must disconnect rather than be told a version the console does not implement.
pub(crate) const PROTOCOL_VERSION: &str = "2025-06-18";

/// What a standard MCP bearer is: a one-off grant, or a permanent token the console mints a grant
/// for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BearerKind {
    /// The grant envelope itself, in hex. Verified exactly as before.
    Grant(GrantEnvelope),
    /// A permanent token (`srm_` plus 64 lowercase hex). The route looks it up and mints a grant.
    Token(String),
    /// The C1 portable principal credential, forwarded whole: the console has no workspace pin,
    /// so the device's one authorize pass is the only decision about it.
    ///
    /// Boxed like [`summrise_protocol::AuthorityCredential::Principal`]: it is far larger than the
    /// other two variants, and this enum is built on every MCP request.
    Principal(Box<PrincipalCredential>),
}

/// The one request header a C1 principal credential arrives in.
pub(crate) const PRINCIPAL_CREDENTIAL_HEADER: &str = "x-summrise-principal-credential";

/// Why a presented principal credential was refused at the header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrincipalProblem {
    /// Two authorities on one request: more than one credential value, or a bearer beside it.
    Multiple,
    /// Not one textual value within the byte bound, not JSON, or not a valid credential shape.
    Malformed,
}

impl PrincipalProblem {
    /// The closed wire code the refusal carries.
    pub(crate) fn code(self) -> &'static str {
        match self {
            PrincipalProblem::Multiple => "multiple_authorities",
            PrincipalProblem::Malformed => "malformed",
        }
    }
}

/// Read the one principal credential a request may present.
///
/// Shape only. The console has no workspace pin, so it can never verify the assertion or the
/// holder proof: it forwards them whole and the device decides. What it does enforce is the wire
/// discipline every reader of this member shares - at most one value, at most
/// [`MAX_CREDENTIAL_BYTES`], JSON, and a credential that re-validates on read.
pub(crate) fn principal_from_headers(
    headers: &HeaderMap,
) -> Result<Option<PrincipalCredential>, PrincipalProblem> {
    let mut values = headers.get_all(PRINCIPAL_CREDENTIAL_HEADER).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(PrincipalProblem::Multiple);
    }
    let text = value
        .to_str()
        .ok()
        .filter(|text| text.len() <= MAX_CREDENTIAL_BYTES)
        .ok_or(PrincipalProblem::Malformed)?;
    let body = serde_json::from_str::<Value>(text).map_err(|_| PrincipalProblem::Malformed)?;
    PrincipalCredential::from_value(&body)
        .map(Some)
        .map_err(|_| PrincipalProblem::Malformed)
}

/// Why a request carried no usable bearer, as far as the header itself can say.
///
/// The 401 needs this: "missing token" and "a token this console never issued" are different
/// operator actions, and a bare `unauthorized` makes them the same.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BearerProblem {
    /// The request carried no `Authorization` header.
    Missing,
    /// The header exists but is not `Bearer <credential>`.
    NotBearer,
    /// A `Bearer` value that is neither an `srm_` token nor a grant envelope.
    Unreadable,
}

/// A cross-workspace MCP target was refused, at the header, the aggregate surface or a tool list.
///
/// The payload is only the wire denial code: it never names the device, the workspace or any tool
/// content from the other workspace. Task 8 maps `WorkspaceDenied(code)` to
/// `ApiError::forbidden(code)` with `WS_MCP_DENIED`, in the same shape as the other ownership gates.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum McpWorkspaceDenied {
    WorkspaceDenied(&'static str),
}

/// Classify a request that [`bearer_from_headers`] could not turn into a bearer.
///
/// Call only when that function returned `None`: this reads the same header a second time, so the
/// accepted path pays nothing.
pub(crate) fn bearer_problem(headers: &HeaderMap) -> BearerProblem {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return BearerProblem::Missing;
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return BearerProblem::NotBearer;
    };
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return BearerProblem::NotBearer;
    }
    BearerProblem::Unreadable
}

/// Classify the `Authorization` header: a permanent token, or a grant.
///
/// The token is recognized by its prefix, which is why the prefix exists: a bearer that is not a
/// token goes to [`grant_from_headers`] unchanged, so the grant path keeps its exact parsing and
/// every existing client behaves as before. A malformed token falls through to the grant parser and
/// fails there (hex has no `s`, `r`, `m` or `_`), which is one `None` for every bad credential.
pub(crate) fn bearer_from_headers(headers: &HeaderMap, principal: bool) -> Option<BearerKind> {
    let token = bearer_value(headers);
    if principal && headers.contains_key(PRINCIPAL_CREDENTIAL_HEADER) {
        // Two authorities are refused, never ranked: the door's problem detail names which.
        if token.is_some() {
            return None;
        }
        return principal_from_headers(headers)
            .ok()
            .flatten()
            .map(|credential| BearerKind::Principal(Box::new(credential)));
    }
    let token = token?;
    if let Some(permanent) = permanent_token(token) {
        return Some(BearerKind::Token(permanent));
    }
    grant_from_value(token).map(BearerKind::Grant)
}

/// The credential in `Authorization: Bearer …`, parsed once for both bearer types.
///
/// The denial log reads it again on the failure path only (see [`bearer_problem`]): the accepted
/// path never calls this twice.
pub(crate) fn bearer_value(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    Some(token.trim())
}

/// The permanent token this value is, when it has the prefix and the exact shape.
fn permanent_token(token: &str) -> Option<String> {
    let body = token.strip_prefix(crate::tokens::TOKEN_PREFIX)?;
    let well_formed = token.len() == crate::tokens::TOKEN_LEN
        && body
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    well_formed.then(|| token.to_owned())
}

/// The `Authorization: Bearer <lowercase hex of the GrantEnvelope JSON>` a grant arrives as.
///
/// The scheme is case-insensitive because HTTP says it is. The token is the envelope's own JSON
/// bytes in hex, the console's one wire encoding for secrets and keys, so a client does not need a
/// second serializer for this credential. Test-only: the route goes through [`bearer_from_headers`],
/// which uses the same single parse and the same [`grant_from_value`].
#[cfg(test)]
pub(crate) fn grant_from_headers(headers: &HeaderMap) -> Option<GrantEnvelope> {
    grant_from_value(bearer_value(headers)?)
}

/// Parse a grant bearer and refuse it unless its device belongs to `workspace`.
///
/// The registry, not the header and not the request, is the authority on ownership. The check runs
/// before any scope is minted or anything is proxied to the device, so a replayed grant for a
/// foreign machine yields only the wire denial code. A malformed bearer is refused the same way —
/// this is a pure gate, so there is no second, richer answer to give a caller here.
pub(crate) fn grant_from_headers_for(
    registry: &crate::devices::DeviceRegistry,
    headers: &HeaderMap,
    workspace: &crate::workspace::WorkspaceId,
) -> Result<GrantEnvelope, McpWorkspaceDenied> {
    let denied = McpWorkspaceDenied::WorkspaceDenied(crate::workspace::WS_MCP_DENIED);
    let token = bearer_value(headers).ok_or(denied)?;
    let grant = grant_from_value(token).ok_or(denied)?;
    device_ref_for(registry, &grant.grant.device_id, workspace)?;
    Ok(grant)
}

fn grant_from_value(token: &str) -> Option<GrantEnvelope> {
    let bytes = crate::hex::decode_bytes(token)?;
    serde_json::from_slice(&bytes).ok()
}

/// Whether the request body is JSON. A missing `Content-Type` is not JSON: the endpoint does not
/// guess what an unlabelled body means.
pub(crate) fn content_type_is_json(headers: &HeaderMap) -> bool {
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

/// Whether the client accepts a JSON answer.
///
/// An absent `Accept` is `*/*` by HTTP's rule. `text/event-stream` alone is refused: this endpoint
/// has no server-initiated messages to put on a stream, and answering a stream-only client with
/// JSON would be a contract it did not ask for.
pub(crate) fn accept_allows_json(headers: &HeaderMap) -> bool {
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

/// The `initialize` result: what this endpoint is and what it will answer.
///
/// The instructions name the one device, because an MCP client may talk to several servers and the
/// device id is the only fact that distinguishes this one from the same registry behind another
/// path.
pub(crate) fn initialize_result(device_id: &str, version: &str) -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "summrise-console", "version": version },
        "instructions": format!(
            "This endpoint reaches Summrise device {device_id}. The tools it lists are the grant's \
             tools; every call is audited."
        ),
    })
}

/// One device an aggregate token may reach: its registry id and the optional operator label.
///
/// The label is a convenience; the id is the identity. Keeping the pair in one type is what stops
/// the `(String, String)` shape from being rebuilt by hand at every call site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeviceRef {
    pub id: String,
    pub name: Option<String>,
}

/// Resolve a device id through the registry for `workspace`, or refuse it.
///
/// This is the gate a proxy crosses before it builds a scope or sends anything to a machine. The
/// registry is keyed by `(owner, id)`, so a device registered to another workspace is simply absent
/// for this one — the denial carries the wire code and no hint that the id exists elsewhere.
pub(crate) fn device_ref_for(
    registry: &crate::devices::DeviceRegistry,
    device_id: &str,
    workspace: &crate::workspace::WorkspaceId,
) -> Result<DeviceRef, McpWorkspaceDenied> {
    let device =
        registry
            .get_for(device_id, workspace)
            .ok_or(McpWorkspaceDenied::WorkspaceDenied(
                crate::workspace::WS_MCP_DENIED,
            ))?;
    Ok(DeviceRef {
        id: device.id.clone(),
        name: device.name.clone(),
    })
}

/// The devices `workspace` owns, in registry order, as the aggregate surface's scope.
///
/// `list_for` returns only rows keyed to this workspace, so the resulting `initialize` instructions
/// and injected `device` argument cannot name a machine from another workspace even when the same
/// registry holds both.
pub(crate) fn aggregate_devices_for(
    registry: &crate::devices::DeviceRegistry,
    workspace: &crate::workspace::WorkspaceId,
) -> Vec<DeviceRef> {
    registry
        .list_for(workspace)
        .into_iter()
        .map(|device| DeviceRef {
            id: device.id,
            name: device.name,
        })
        .collect()
}

/// The `initialize` result for the aggregate endpoint: the devices its token may reach and the one
/// argument every tool takes.
///
/// The list is `id (name)` so a client can pass either form; the console, not the schema, is the
/// authority that a name is unique and inside the token's scope.
pub(crate) fn aggregate_initialize_result(devices: &[DeviceRef], version: &str) -> Value {
    let list = device_list(devices);
    let reach = if devices.is_empty() {
        "no devices are currently registered in this token's scope".to_owned()
    } else {
        format!("{} Summrise device(s): {list}", devices.len())
    };
    let device_argument = if devices.len() == 1 {
        "Every tool takes a `device` argument: the device id, or a unique device name. With one \
         device in scope it may be omitted and defaults to that device."
    } else {
        "Every tool takes a required `device` argument: the device id, or a unique device name."
    };
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "summrise-console", "version": version },
        "instructions": format!(
            "This endpoint reaches {reach}. {device_argument} The tools it lists are the token's \
             tools; every call is audited."
        ),
    })
}

/// Add the required `device` argument to every tool in a `tools/list` result.
///
/// The device's own schema is preserved; the new property is described with the token's
/// `id (name)` pairs and added to `required`. A tool that arrived without a schema still gets one
/// that admits the argument, rather than being dropped from the surface.
///
/// With exactly one device in scope the console fills the argument in, so it is described as
/// optional and left out of `required`; with none or several it stays required, because a call
/// without it would be refused.
pub(crate) fn add_device_argument(result: &mut Value, devices: &[DeviceRef]) {
    let mut description = format!(
        "The device: an id or a unique name in this token's scope ({}).",
        device_list(devices)
    );
    let optional = devices.len() == 1;
    if optional {
        description.push_str(" Optional here: it defaults to the only device in scope.");
    }
    let Some(tools) = result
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
                json!({ "type": "string", "description": description.clone() }),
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

/// `id (name)` pairs for instructions and tool descriptions.
fn device_list(devices: &[DeviceRef]) -> String {
    if devices.is_empty() {
        return "none".to_owned();
    }
    devices
        .iter()
        .map(device_label)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The most devices one refusal sentence names; a token's fleet can be long and an error is not a
/// directory.
const MAX_REFUSAL_DEVICES: usize = 10;

/// `id (name)` pairs for a refusal, capped at [`MAX_REFUSAL_DEVICES`] with the rest counted.
///
/// The sentence still tells the caller how many devices omitted `device` could mean, without
/// pasting a whole fleet into one JSON-RPC error.
pub(crate) fn device_list_bounded(devices: &[DeviceRef]) -> String {
    let mut list = devices
        .iter()
        .take(MAX_REFUSAL_DEVICES)
        .map(device_label)
        .collect::<Vec<_>>()
        .join(", ");
    if devices.len() > MAX_REFUSAL_DEVICES {
        list.push_str(&format!(
            ", and {} more",
            devices.len() - MAX_REFUSAL_DEVICES
        ));
    }
    list
}

/// One device as instruction and error text write it: `id (name)` when named, else the id.
fn device_label(device: &DeviceRef) -> String {
    match device.name.as_deref() {
        Some(name) if !name.is_empty() => format!("{} ({name})", device.id),
        _ => device.id.clone(),
    }
}

/// Retain the tools the grant names and the control plane, in the order the device returned them.
///
/// The device's `tools/list` is the authority on names, descriptions and input schemas; the grant is
/// the authority on which of them this client may see. The three `txn.*` verbs always survive: they
/// are how the protocol groups work, so a record that predates them is still told about them. A
/// response without a `result.tools` array is left alone, whatever it is.
pub(crate) fn filter_tools(response: &mut Value, allowed: &[String]) {
    let Some(tools) = response
        .get_mut("result")
        .and_then(|result| result.get_mut("tools"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    tools.retain(|tool| {
        tool.get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| summrise_core::auth::permits(allowed, name))
    });
}

/// The stable model-facing alias of a device tool name: every dot flattened to an underscore.
///
/// A harness normalizes an MCP tool name to its function-name contract and appends a hash whenever
/// the normalization changed something (`runs.exec` -> `runs_exec_<12 hex>`). The flattened name is
/// already legal, so it registers verbatim (`runs_exec`) and can be read back beside error text
/// that still names the device's `runs.exec`. `None` when the name needs no alias.
pub(crate) fn stable_alias(name: &str) -> Option<String> {
    let alias = name.replace('.', "_");
    (alias != name).then_some(alias)
}

/// Advertise the stable alias beside every tool whose device name a harness would hash.
///
/// The device's own entry is left exactly as it was: an existing client keeps the name it already
/// calls, and the alias is an addition, never a rename. An alias that would collide with a real
/// tool name (or with another alias) is skipped: a duplicate public name makes the whole server
/// fail to register, which is worse than a hashed name. A response without `result.tools` is left
/// alone.
pub(crate) fn add_tool_aliases(response: &mut Value) {
    let Some(tools) = response
        .get_mut("result")
        .and_then(|result| result.get_mut("tools"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    let mut taken: Vec<String> = tools
        .iter()
        .filter_map(|tool| tool.get("name").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let mut aliases = Vec::new();
    for tool in tools.iter() {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(alias) = stable_alias(name) else {
            continue;
        };
        if taken.contains(&alias) {
            continue;
        }
        let Some(mut entry) = tool.as_object().cloned() else {
            continue;
        };
        let description = entry
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        entry.insert("name".to_owned(), json!(alias));
        entry.insert(
            "description".to_owned(),
            json!(
                format!("Stable alias of `{name}`: the same tool and arguments. {description}")
                    .trim_end()
            ),
        );
        taken.push(alias);
        aliases.push(Value::Object(entry));
    }
    tools.extend(aliases);
}

/// Rewrite a `tools/call` that names a stable alias to the device tool it aliases.
///
/// Only a name the credential does not permit is considered: an exact (or wildcard) permission
/// always wins, so a real tool whose name happens to look flattened is never redirected. A match
/// must be unique in the credential's list; an ambiguous alias is left as it was and refused by the
/// ordinary permission check rather than guessed. Returns the device name the request was rewritten
/// to, if any.
pub(crate) fn resolve_tool_alias(request: &mut Value, allowed: &[String]) -> Option<String> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    let name = request
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)?;
    if name.is_empty() || summrise_core::auth::permits(allowed, name) {
        return None;
    }
    let mut matches = allowed
        .iter()
        .filter(|tool| stable_alias(tool).as_deref() == Some(name));
    let canonical = matches.next()?.clone();
    if matches.next().is_some() {
        return None;
    }
    let params = request.get_mut("params")?.as_object_mut()?;
    params.insert("name".to_owned(), json!(canonical));
    Some(canonical)
}

/// Whether a tool names a device the caller's workspace does not own.
///
/// A tool is bound when it carries an explicit `workspace`/`owner` marker beside a `device` value —
/// on the tool object itself or on its `inputSchema.properties.device` argument. The console's own
/// injected `device` argument has no such marker: it is built from `aggregate_devices_for`, so it is
/// owned by construction. A marked binding to any other workspace drops the whole tool; neither its
/// name, its schema nor its device id reaches the client.
fn tool_bound_elsewhere(tool: &Value, workspace: &crate::workspace::WorkspaceId) -> bool {
    let own_hex = workspace.as_hex();
    if let Some(marker) = tool
        .get("workspace")
        .or_else(|| tool.get("owner"))
        .and_then(Value::as_str)
    {
        return marker != own_hex;
    }
    let Some(binding) = tool.get("device").or_else(|| {
        tool.get("inputSchema")
            .and_then(|schema| schema.get("properties"))
            .and_then(|properties| properties.get("device"))
    }) else {
        return false;
    };
    binding
        .get("workspace")
        .or_else(|| binding.get("owner"))
        .and_then(Value::as_str)
        .is_some_and(|marker| marker != own_hex)
}

/// The allow-list filter plus a cross-workspace device-argument gate, for a `tools/list` answer.
///
/// The order matters: first keep only the tools the credential names (and the control plane), then
/// drop any surviving tool explicitly bound to another workspace. A response that is not a
/// `result.tools` array is left alone by both halves.
pub(crate) fn filter_tools_for(
    response: &mut Value,
    allowed: &[String],
    workspace: &crate::workspace::WorkspaceId,
) {
    filter_tools(response, allowed);
    let Some(tools) = response
        .get_mut("result")
        .and_then(|result| result.get_mut("tools"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    tools.retain(|tool| !tool_bound_elsewhere(tool, workspace));
}

/// The capability group a tool name belongs to: the segment before its first dot.
///
/// For every tool the registry declares this is the capability's own name (`memory.append` is
/// `memory`); a plugin's tools group under the namespace it registered (`kiln.compile` is `kiln`).
pub(crate) fn tool_group(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// The capability filter a `tools/list` request asks for, taken out of its params.
///
/// `capability` names one group and `capabilities` names several; together they are a union,
/// first-seen order, duplicates dropped. They are an extension this console answers itself, so
/// they are removed before the request is forwarded to a device that does not know them.
///
/// `None` is "no filter": the whole surface, exactly as an unfiltered request always got. A
/// malformed value is an error rather than a silent full list, because a client that asked for
/// one family should not be handed fifty tools it did not ask for.
pub(crate) fn take_tool_groups(request: &mut Value) -> Result<Option<Vec<String>>, String> {
    if request.get("method").and_then(Value::as_str) != Some("tools/list") {
        return Ok(None);
    }
    let Some(params) = request.get_mut("params").and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    let mut groups: Vec<String> = Vec::new();
    if let Some(value) = params.remove("capability") {
        let name = value
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| "invalid params: `capability` must be a non-empty string".to_owned())?;
        groups.push(name.to_owned());
    }
    if let Some(value) = params.remove("capabilities") {
        let list = value.as_array().ok_or_else(|| {
            "invalid params: `capabilities` must be an array of capability names".to_owned()
        })?;
        for value in list {
            let name = value
                .as_str()
                .filter(|name| !name.is_empty())
                .ok_or_else(|| {
                    "invalid params: `capabilities` must be an array of non-empty strings"
                        .to_owned()
                })?;
            groups.push(name.to_owned());
        }
    }
    let mut seen: Vec<String> = Vec::new();
    groups.retain(|group| {
        let fresh = !seen.contains(group);
        if fresh {
            seen.push(group.clone());
        }
        fresh
    });
    Ok((!groups.is_empty()).then_some(groups))
}

/// Keep only the tools whose capability group was asked for, or say which groups exist.
///
/// The device's answer is the authority on what it advertises: a group is known when some tool in
/// this answer names it. An unknown group is an error naming the groups that do exist, so a
/// client trimming its surface can plan the next request without a second full list. A response
/// that is not a `result.tools` array is left alone.
pub(crate) fn filter_tools_by_groups(
    response: &mut Value,
    groups: &[String],
) -> Result<(), String> {
    let Some(tools) = response
        .get_mut("result")
        .and_then(|result| result.get_mut("tools"))
        .and_then(Value::as_array_mut)
    else {
        return Ok(());
    };
    let mut present: Vec<String> = Vec::new();
    for tool in tools.iter() {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            continue;
        };
        let group = tool_group(name);
        if !present.iter().any(|known| known == group) {
            present.push(group.to_owned());
        }
    }
    if let Some(unknown) = groups.iter().find(|group| !present.contains(group)) {
        return Err(format!(
            "invalid params: unknown capability `{unknown}`; this endpoint advertises: {}",
            present.join(", ")
        ));
    }
    tools.retain(|tool| {
        tool.get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| groups.iter().any(|group| group == tool_group(name)))
    });
    Ok(())
}

/// A JSON-RPC 2.0 result envelope.
pub(crate) fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// A JSON-RPC 2.0 error envelope, as a value: the route decides the HTTP status.
pub(crate) fn jsonrpc_error_body(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

/// The longest `next.action` a refusal may carry.
pub(crate) const NEXT_ACTION_MAX_CHARS: usize = 40;

/// The longest `next.hint` a refusal may carry.
pub(crate) const NEXT_HINT_MAX_CHARS: usize = 200;

/// The bounded, machine-readable next step beside a refusal: `{ action, hint }`.
///
/// One shape for every refusal that can name a fix, so an agent acts on it without parsing
/// English: `action` is a short stable verb phrase and `hint` is one sentence saying what to do.
/// Both are capped ([`NEXT_ACTION_MAX_CHARS`], [`NEXT_HINT_MAX_CHARS`]): a refusal is copied into
/// the answer and the console's memory, so nothing unbounded goes in. A caller adds a `tool` or
/// `reason` key when it knows one, and never a secret: this object is part of the answer.
pub(crate) fn next_step(action: &str, hint: &str) -> Value {
    json!({
        "action": bounded(action, NEXT_ACTION_MAX_CHARS),
        "hint": bounded(hint, NEXT_HINT_MAX_CHARS),
    })
}

/// `text` at most `max` characters, cut on a character boundary like every other console detail.
fn bounded(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::{Device, DeviceRegistry};
    use crate::workspace::{Workspace, WorkspaceId, WS_MCP_DENIED};
    use summrise_core::grant::Grant;

    fn envelope() -> GrantEnvelope {
        GrantEnvelope {
            grant: Grant {
                device_id: "ab".repeat(32),
                tools: vec!["files.read".to_owned(), "terminal.list".to_owned()],
                expires_at_ms: 1_000,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
            signature: "cd".repeat(64),
        }
    }

    #[test]
    fn a_grant_header_round_trips_through_hex() {
        let envelope = envelope();
        let bytes = serde_json::to_vec(&envelope).expect("the envelope serializes");
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", crate::hex::encode(&bytes))
                .parse()
                .expect("a header value"),
        );

        assert_eq!(grant_from_headers(&headers), Some(envelope));
    }

    #[test]
    fn a_bearer_is_either_a_grant_envelope_or_a_permanent_token() {
        let envelope = envelope();
        let bytes = serde_json::to_vec(&envelope).expect("the envelope serializes");
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", crate::hex::encode(&bytes))
                .parse()
                .expect("a header value"),
        );
        assert_eq!(
            bearer_from_headers(&headers, false),
            Some(BearerKind::Grant(envelope))
        );

        let token = format!("srm_{}", "ab".repeat(32));
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().expect("a header value"),
        );
        assert_eq!(
            bearer_from_headers(&headers, false),
            Some(BearerKind::Token(token)),
            "an srm_ bearer is the token, never an attempt to hex-decode a grant"
        );
    }

    #[test]
    fn a_bearer_with_a_malformed_token_is_no_bearer() {
        for value in [
            // Not 64 hex after the prefix.
            format!("Bearer srm_{}", "ab".repeat(31)),
            format!("Bearer srm_{}", "ab".repeat(33)),
            // Uppercase is not the shape the console mints.
            format!("Bearer srm_{}", "AB".repeat(32)),
            // Not hex at all.
            format!("Bearer srm_{}", "zz".repeat(32)),
            "Bearer srm_".to_owned(),
            "Basic srm_ababababababababababababababababababababababababababababababababab"
                .to_owned(),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::AUTHORIZATION,
                value.parse().expect("a header value"),
            );
            assert_eq!(bearer_from_headers(&headers, false), None, "{value}");
        }
    }

    #[test]
    fn a_wrong_scheme_or_odd_hex_is_not_a_grant() {
        let bytes = serde_json::to_vec(&envelope()).expect("the envelope serializes");
        let token = crate::hex::encode(&bytes);

        for value in [
            format!("Basic {token}"),
            "Bearer 0".to_owned(),
            "Bearer zz".to_owned(),
            "Bearer".to_owned(),
            String::new(),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(
                header::AUTHORIZATION,
                value.parse().expect("a header value"),
            );
            assert_eq!(grant_from_headers(&headers), None, "{value}");
        }
    }

    #[test]
    fn only_the_allowed_tools_and_the_control_plane_survive_the_filter() {
        let mut response = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [
                { "name": "files.read", "description": "read" },
                { "name": "files.write", "description": "write" },
                { "name": "txn.begin", "description": "begin" },
            ]},
        });

        filter_tools(&mut response, &["files.read".to_owned()]);

        assert_eq!(
            response["result"]["tools"],
            json!([
                { "name": "files.read", "description": "read" },
                { "name": "txn.begin", "description": "begin" },
            ]),
            "the cap the credential names and the control plane it is never asked to name"
        );
    }

    #[test]
    fn a_response_without_a_tool_array_is_left_alone() {
        let mut error = json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32601 } });
        let before = error.clone();
        filter_tools(&mut error, &["files.read".to_owned()]);
        assert_eq!(error, before);
    }

    #[test]
    fn a_client_that_wants_only_sse_is_not_served_json() {
        let mut headers = HeaderMap::new();
        headers.insert(header::ACCEPT, "text/event-stream".parse().unwrap());
        assert!(!accept_allows_json(&headers));

        headers.insert(
            header::ACCEPT,
            "application/json, text/event-stream".parse().unwrap(),
        );
        assert!(accept_allows_json(&headers));

        headers.remove(header::ACCEPT);
        assert!(accept_allows_json(&headers));
    }

    #[test]
    fn json_is_the_only_content_type_the_endpoint_reads() {
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
        assert!(content_type_is_json(&headers));

        headers.insert(
            header::CONTENT_TYPE,
            "application/json; charset=utf-8".parse().unwrap(),
        );
        assert!(content_type_is_json(&headers));

        headers.insert(header::CONTENT_TYPE, "text/plain".parse().unwrap());
        assert!(!content_type_is_json(&headers));

        headers.remove(header::CONTENT_TYPE);
        assert!(!content_type_is_json(&headers));
    }

    #[test]
    fn the_initialize_answer_names_the_device_and_the_console() {
        let answer = initialize_result("ab".repeat(32).as_str(), "0.3.40");

        assert_eq!(answer["protocolVersion"], json!(PROTOCOL_VERSION));
        assert_eq!(answer["capabilities"]["tools"]["listChanged"], json!(false));
        assert_eq!(answer["serverInfo"]["name"], json!("summrise-console"));
        assert_eq!(answer["serverInfo"]["version"], json!("0.3.40"));
        assert!(answer["instructions"]
            .as_str()
            .expect("an instructions string")
            .contains(&"ab".repeat(32)));
    }

    fn device(id: &str, name: Option<&str>) -> DeviceRef {
        DeviceRef {
            id: id.to_owned(),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn the_aggregate_initialize_names_every_device() {
        let value = aggregate_initialize_result(
            &[device("a", Some("ALPHA")), device("b", Some("BETA"))],
            "0.3.43",
        );
        assert_eq!(value["serverInfo"]["name"], json!("summrise-console"));
        assert_eq!(value["serverInfo"]["version"], json!("0.3.43"));
        let text = value["instructions"].as_str().expect("instructions");
        assert!(text.contains("a (ALPHA)"), "{text}");
        assert!(text.contains("b (BETA)"), "{text}");
        assert!(text.contains("device"), "{text}");
    }

    #[test]
    fn an_unlabelled_device_is_listed_by_id_only() {
        let value = aggregate_initialize_result(&[device("a", None)], "0.3.43");
        let text = value["instructions"].as_str().expect("instructions");
        assert!(text.contains("a"), "{text}");
        assert!(!text.contains("unnamed"), "{text}");
    }

    #[test]
    fn the_aggregate_instructions_have_no_source_indentation() {
        let value = aggregate_initialize_result(
            &[device("a", Some("ALPHA")), device("b", Some("BETA"))],
            "0.3.43",
        );
        let text = value["instructions"].as_str().expect("instructions");
        assert!(!text.contains("  "), "{text}");
    }

    #[test]
    fn the_aggregate_initialize_with_no_devices_says_so() {
        let value = aggregate_initialize_result(&[], "0.3.43");
        let text = value["instructions"].as_str().expect("instructions");
        assert!(text.contains("no devices"), "{text}");
    }

    #[test]
    fn a_lone_device_is_an_optional_argument() {
        let mut result = json!({"result": {"tools": [
            {"name": "files.read", "inputSchema": {
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            }}
        ]}});
        add_device_argument(&mut result, &[device("a", Some("ALPHA"))]);
        let schema = &result["result"]["tools"][0]["inputSchema"];
        assert_eq!(schema["properties"]["device"]["type"], json!("string"));
        let description = schema["properties"]["device"]["description"]
            .as_str()
            .unwrap();
        assert!(description.contains("a (ALPHA)"), "{description}");
        assert!(description.contains("defaults"), "{description}");
        assert!(
            !schema["required"]
                .as_array()
                .unwrap()
                .iter()
                .any(|value| value == "device"),
            "a lone device is filled in, so the schema must not demand it: {schema}"
        );
        assert_eq!(schema["properties"]["path"]["type"], json!("string"));
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "path"));
    }

    #[test]
    fn several_devices_keep_the_argument_required() {
        let mut result = json!({"result": {"tools": [{"name": "x"}]}});
        add_device_argument(&mut result, &[device("a", None), device("b", None)]);
        let schema = &result["result"]["tools"][0]["inputSchema"];
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "device"));
    }

    #[test]
    fn no_device_keeps_the_argument_required() {
        let mut result = json!({"result": {"tools": [{"name": "x"}]}});
        add_device_argument(&mut result, &[]);
        let schema = &result["result"]["tools"][0]["inputSchema"];
        assert!(schema["required"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "device"));
    }

    #[test]
    fn a_refusal_names_at_most_ten_devices_and_counts_the_rest() {
        let devices: Vec<DeviceRef> = (0..12).map(|i| device(&format!("d{i}"), None)).collect();
        let list = device_list_bounded(&devices);
        assert!(list.contains("d0"), "{list}");
        assert!(list.contains("d9"), "{list}");
        assert!(!list.contains("d10"), "{list}");
        assert!(list.ends_with("and 2 more"), "{list}");
        // Under the cap nothing is counted away.
        assert_eq!(device_list_bounded(&devices[..3]), "d0, d1, d2");
    }

    #[test]
    fn injection_tolerates_a_tool_without_a_schema() {
        let mut result = json!({"result": {"tools": [{"name": "x"}]}});
        add_device_argument(&mut result, &[device("a", Some("ALPHA"))]);
        assert_eq!(
            result["result"]["tools"][0]["inputSchema"]["properties"]["device"]["type"],
            json!("string")
        );
    }

    #[test]
    fn injection_is_a_no_op_on_a_result_without_tools() {
        let mut result = json!({"result": {"tools": "not an array"}});
        let before = result.clone();
        add_device_argument(&mut result, &[device("a", Some("ALPHA"))]);
        assert_eq!(result, before);
    }

    fn temp_data(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("summrise-mcp-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// A real registry row: its id is the hex of a real Ed25519 public key, which is what
    /// `register_for` validates before it stores anything.
    fn registry_device(seed: u8, name: &str, owner: WorkspaceId) -> (String, Device) {
        let key = ed25519_dalek::SigningKey::from_bytes(&[seed; 32]);
        let id = crate::hex::encode(&key.verifying_key().to_bytes());
        (
            id.clone(),
            Device {
                id: id.clone(),
                public_key: id,
                name: Some(name.to_owned()),
                registered_at_ms: 1_000,
                last_seen_ms: 1_000,
                last_version: None,
                owner,
            },
        )
    }

    fn envelope_for(device_id: &str) -> GrantEnvelope {
        GrantEnvelope {
            grant: Grant {
                device_id: device_id.to_owned(),
                tools: vec!["files.read".to_owned()],
                expires_at_ms: 1_000,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
            signature: "cd".repeat(64),
        }
    }

    fn grant_headers(envelope: &GrantEnvelope) -> HeaderMap {
        let bytes = serde_json::to_vec(envelope).expect("the envelope serializes");
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", crate::hex::encode(&bytes))
                .parse()
                .expect("a header value"),
        );
        headers
    }

    #[test]
    fn aggregate_proxy_never_names_a_b_device() {
        let dir = temp_data("aggregate");
        let a = Workspace::local(&dir).expect("local workspace");
        let b = Workspace::fixture(2);
        let mut registry = DeviceRegistry::load(&dir).expect("registry");
        let (a_id, a_device) = registry_device(11, "ALPHA", a.id);
        let (b_id, b_device) = registry_device(12, "BETA", b.id);
        registry
            .register_for(a_device, &a.id)
            .expect("A's device registers");
        registry
            .register_for(b_device, &b.id)
            .expect("B's device registers");

        // The aggregate surface is built from owned rows only, so initialize cannot name B's
        // device even though the same registry holds it.
        let owned = aggregate_devices_for(&registry, &a.id);
        assert_eq!(owned, vec![device(&a_id, Some("ALPHA"))]);
        let answer = aggregate_initialize_result(&owned, "0.3.43");
        let text = answer["instructions"].as_str().expect("instructions");
        assert!(text.contains(&a_id), "{text}");
        assert!(text.contains("ALPHA"), "{text}");
        assert!(!text.contains(&b_id), "{text}: B's id must not be named");
        assert!(!text.contains("BETA"), "{text}: B's name must not be named");

        // Resolving a device is the gate before a proxy call; B's device is refused for A,
        // so no envelope can be built or forwarded for it. A's own call still resolves.
        assert_eq!(
            device_ref_for(&registry, &b_id, &a.id),
            Err(McpWorkspaceDenied::WorkspaceDenied(WS_MCP_DENIED))
        );
        assert_eq!(
            device_ref_for(&registry, &a_id, &a.id),
            Ok(device(&a_id, Some("ALPHA")))
        );
        assert_eq!(
            device_ref_for(&registry, &b_id, &b.id),
            Ok(device(&b_id, Some("BETA")))
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_grant_for_as_device_is_not_accepted_by_b() {
        let dir = temp_data("grant");
        let a = Workspace::local(&dir).expect("local workspace").id;
        let b = Workspace::fixture(3).id;
        let mut registry = DeviceRegistry::load(&dir).expect("registry");
        let (a_id, a_device) = registry_device(13, "ALPHA", a);
        registry.register_for(a_device, &a).expect("A's device");

        let headers = grant_headers(&envelope_for(&a_id));
        assert_eq!(
            grant_from_headers_for(&registry, &headers, &a),
            Ok(envelope_for(&a_id)),
            "the grant is accepted in the workspace that owns its device"
        );
        let denied = grant_from_headers_for(&registry, &headers, &b)
            .expect_err("the same grant is refused for B");
        assert_eq!(denied, McpWorkspaceDenied::WorkspaceDenied(WS_MCP_DENIED));
        let rendered = format!("{denied:?}");
        assert!(!rendered.contains(&a_id), "{rendered}");
        assert!(!rendered.contains(&b.as_hex()), "{rendered}");
        assert_eq!(
            rendered,
            format!("WorkspaceDenied(\"{WS_MCP_DENIED}\")"),
            "the refusal carries only the wire code"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_cross_workspace_device_argument_is_removed_from_tools_list() {
        let a = Workspace::fixture(1).id;
        let b = Workspace::fixture(2).id;
        let b_hex = b.as_hex();
        let a_hex = a.as_hex();
        let b_id = "ab".repeat(32);
        let mut response = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [
                { "name": "files.read", "device": { "id": b_id, "workspace": b_hex } },
                { "name": "files.write", "inputSchema": { "type": "object",
                    "properties": { "device": { "type": "string",
                        "const": b_id, "workspace": b_hex } } } },
                { "name": "terminal.list", "inputSchema": { "type": "object",
                    "properties": { "device": { "type": "string",
                        "description": "a device id in this token's scope" } } } },
                { "name": "files.exec", "device": { "id": "cd".repeat(32), "workspace": a_hex } },
                { "name": "txn.begin", "description": "begin" },
            ]},
        });

        filter_tools_for(
            &mut response,
            &[
                "files.read".to_owned(),
                "files.write".to_owned(),
                "terminal.list".to_owned(),
                "files.exec".to_owned(),
            ],
            &a,
        );

        let names = response["result"]["tools"]
            .as_array()
            .expect("the tool array survives")
            .iter()
            .map(|tool| tool["name"].as_str().expect("a tool name"))
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec!["terminal.list", "files.exec", "txn.begin"],
            "only tools bound to this workspace (or to no specific device) survive"
        );
    }

    #[test]
    fn a_dotted_tool_is_listed_beside_its_stable_alias() {
        let legacy = json!({
            "name": "runs.exec",
            "description": "Run a command.",
            "inputSchema": {"type": "object", "properties": {"command": {"type": "string"}}}
        });
        let mut result = json!({"result": {"tools": [legacy.clone(), {"name": "files.read"}]}});
        add_tool_aliases(&mut result);
        let tools = result["result"]["tools"].as_array().expect("tools");
        assert_eq!(
            tools.len(),
            4,
            "one alias per dotted tool, the originals kept"
        );
        assert_eq!(
            tools[0], legacy,
            "the existing entry is byte-for-byte unchanged"
        );
        assert_eq!(tools[2]["name"], json!("runs_exec"));
        assert_eq!(
            tools[2]["inputSchema"], legacy["inputSchema"],
            "the alias carries the same schema"
        );
        assert!(tools[2]["description"]
            .as_str()
            .expect("a description")
            .starts_with("Stable alias of `runs.exec`"));
    }

    #[test]
    fn an_alias_that_would_collide_is_skipped() {
        let mut result = json!({"result": {"tools": [{"name": "a.b"}, {"name": "a_b"}]}});
        add_tool_aliases(&mut result);
        let names = result["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|tool| tool["name"].as_str().expect("a name"))
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            vec!["a.b", "a_b"],
            "a duplicate public name is never minted"
        );
    }

    #[test]
    fn only_a_dotted_name_gets_an_alias() {
        let mut dotted = json!({"result": {"tools": [{"name": "txn.begin"}]}});
        add_tool_aliases(&mut dotted);
        assert_eq!(
            dotted["result"]["tools"].as_array().expect("tools").len(),
            2
        );
        let mut flat = json!({"result": {"tools": [{"name": "txn_begin"}]}});
        add_tool_aliases(&mut flat);
        assert_eq!(flat["result"]["tools"].as_array().expect("tools").len(), 1);
    }

    #[test]
    fn a_permitted_alias_is_rewritten_to_the_device_tool() {
        let mut request = json!({"method": "tools/call", "params": {"name": "runs_exec"}});
        let allowed = vec!["runs.exec".to_owned()];
        assert_eq!(
            resolve_tool_alias(&mut request, &allowed),
            Some("runs.exec".to_owned())
        );
        assert_eq!(request["params"]["name"], json!("runs.exec"));
    }

    #[test]
    fn an_exact_tool_name_is_never_rewritten() {
        // `system_net_test` is itself a real tool name; the exact permission wins over the
        // flattened reading of `system.net_test`.
        let mut request = json!({"method": "tools/call", "params": {"name": "system_net_test"}});
        let allowed = vec!["system.net_test".to_owned(), "system_net_test".to_owned()];
        assert_eq!(resolve_tool_alias(&mut request, &allowed), None);
        assert_eq!(request["params"]["name"], json!("system_net_test"));
    }

    #[test]
    fn an_ambiguous_alias_is_left_for_the_permission_check() {
        let mut request = json!({"method": "tools/call", "params": {"name": "a_b_c"}});
        let allowed = vec!["a.b_c".to_owned(), "a.b.c".to_owned()];
        assert_eq!(resolve_tool_alias(&mut request, &allowed), None);
        assert_eq!(request["params"]["name"], json!("a_b_c"));
    }

    #[test]
    fn an_unknown_name_and_a_non_call_are_left_alone() {
        let mut unknown = json!({"method": "tools/call", "params": {"name": "nope"}});
        assert_eq!(
            resolve_tool_alias(&mut unknown, &["runs.exec".to_owned()]),
            None
        );
        assert_eq!(unknown["params"]["name"], json!("nope"));
        let mut list = json!({"method": "tools/list"});
        assert_eq!(
            resolve_tool_alias(&mut list, &["runs.exec".to_owned()]),
            None
        );
    }

    #[test]
    fn the_capability_filter_is_read_from_a_tools_list_only() {
        let mut request = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": { "capability": "memory", "capabilities": ["terminal", "memory"] },
        });
        assert_eq!(
            take_tool_groups(&mut request),
            Ok(Some(vec!["memory".to_owned(), "terminal".to_owned()])),
            "one name and several names are one union, first-seen and deduplicated"
        );
        assert_eq!(
            request["params"],
            json!({}),
            "the extension is consumed, never forwarded to a device that does not know it"
        );

        // No params, an empty list, and every other method: no filter at all.
        let mut bare = json!({ "method": "tools/list" });
        assert_eq!(take_tool_groups(&mut bare), Ok(None));
        let mut empty = json!({ "method": "tools/list", "params": { "capabilities": [] } });
        assert_eq!(take_tool_groups(&mut empty), Ok(None));
        let mut call = json!({
            "method": "tools/call",
            "params": { "name": "runs.exec", "capability": "memory" },
        });
        assert_eq!(take_tool_groups(&mut call), Ok(None));
        assert_eq!(
            call["params"]["capability"],
            json!("memory"),
            "a call's arguments are not the console's to take"
        );
    }

    #[test]
    fn a_malformed_capability_filter_is_a_clear_error() {
        for (params, expected) in [
            (
                json!({ "capability": 7 }),
                "`capability` must be a non-empty string",
            ),
            (
                json!({ "capability": "" }),
                "`capability` must be a non-empty string",
            ),
            (
                json!({ "capabilities": "memory" }),
                "`capabilities` must be an array of capability names",
            ),
            (
                json!({ "capabilities": ["memory", 7] }),
                "`capabilities` must be an array of non-empty strings",
            ),
            (
                json!({ "capabilities": [""] }),
                "`capabilities` must be an array of non-empty strings",
            ),
        ] {
            let mut request = json!({ "method": "tools/list", "params": params });
            let error = take_tool_groups(&mut request).expect_err("malformed is refused");
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn a_filtered_tools_list_returns_only_the_requested_groups() {
        let mut response = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": [
                { "name": "files.read" },
                { "name": "memory.append" },
                { "name": "memory.list" },
                { "name": "terminal.create" },
                { "name": "txn.begin" },
            ]},
        });
        assert_eq!(
            filter_tools_by_groups(&mut response, &["memory".to_owned()]),
            Ok(())
        );
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|tool| tool["name"].as_str().expect("a name"))
            .collect();
        assert_eq!(names, ["memory.append", "memory.list"]);

        // Two groups are their union; the control plane is a group like any other, so a client
        // that needs to group work asks for it rather than having it silently added.
        let mut response = json!({
            "result": { "tools": [
                { "name": "memory.append" },
                { "name": "terminal.create" },
                { "name": "txn.begin" },
            ]},
        });
        assert_eq!(
            filter_tools_by_groups(&mut response, &["memory".to_owned(), "txn".to_owned()]),
            Ok(())
        );
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|tool| tool["name"].as_str().expect("a name"))
            .collect();
        assert_eq!(names, ["memory.append", "txn.begin"]);
    }

    #[test]
    fn an_unknown_capability_is_an_error_naming_what_is_advertised() {
        let mut response = json!({
            "result": { "tools": [
                { "name": "memory.append" },
                { "name": "terminal.create" },
            ]},
        });
        let error = filter_tools_by_groups(&mut response, &["browser".to_owned()])
            .expect_err("a group no tool names is unknown");
        assert!(error.contains("unknown capability `browser`"), "{error}");
        assert!(
            error.contains("this endpoint advertises: memory, terminal"),
            "the error is the next request's plan: {error}"
        );

        // A non-list answer is left alone: the device's error envelope is not a tool list.
        let mut error_envelope = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32601, "message": "method not found" },
        });
        let before = error_envelope.clone();
        assert_eq!(
            filter_tools_by_groups(&mut error_envelope, &["memory".to_owned()]),
            Ok(())
        );
        assert_eq!(error_envelope, before);
    }

    /// A next step is one shape everywhere, and both fields are capped.
    #[test]
    fn a_next_step_is_bounded_and_keeps_its_shape() {
        let step = next_step("create_session", "create a session first");
        assert_eq!(step["action"], json!("create_session"));
        assert_eq!(step["hint"], json!("create a session first"));

        let long_action = "a".repeat(NEXT_ACTION_MAX_CHARS + 20);
        let long_hint = "é".repeat(NEXT_HINT_MAX_CHARS + 20);
        let step = next_step(&long_action, &long_hint);
        assert_eq!(
            step["action"].as_str().expect("an action").chars().count(),
            NEXT_ACTION_MAX_CHARS
        );
        assert_eq!(
            step["hint"].as_str().expect("a hint").chars().count(),
            NEXT_HINT_MAX_CHARS
        );
        // A multibyte character is never split: the cap counts characters, not bytes.
        assert!(step["hint"]
            .as_str()
            .expect("a hint")
            .chars()
            .all(|c| c == 'é'));
    }

    // ---- C1-4b: the principal credential at the console's MCP door (RED first) ----

    use crate::mcp::test_support::credential;

    #[test]
    fn a_principal_header_is_read_whole_and_bound_to_its_holder() {
        let holder = "ab".repeat(32);
        let credential = credential(&holder);
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_CREDENTIAL_HEADER,
            credential
                .to_value()
                .to_string()
                .parse()
                .expect("a header value"),
        );
        let read = principal_from_headers(&headers)
            .expect("one credential")
            .expect("the header is present");
        assert_eq!(read, credential, "the whole credential, not a claim of it");
        assert_eq!(
            read.assertion.assertion.holder, holder,
            "the holder the assertion names is the one read back"
        );
    }

    #[test]
    fn an_absent_principal_header_is_no_authority() {
        assert_eq!(principal_from_headers(&HeaderMap::new()), Ok(None));
    }

    #[test]
    fn two_credential_values_are_refused_not_ranked() {
        let value = credential(&"ab".repeat(32)).to_value().to_string();
        let mut headers = HeaderMap::new();
        headers.append(
            PRINCIPAL_CREDENTIAL_HEADER,
            value.parse().expect("a header value"),
        );
        headers.append(
            PRINCIPAL_CREDENTIAL_HEADER,
            value.parse().expect("a header value"),
        );
        assert_eq!(
            principal_from_headers(&headers),
            Err(PrincipalProblem::Multiple)
        );
    }

    #[test]
    fn an_oversized_non_json_or_invalid_credential_is_malformed() {
        let oversized = "x".repeat(summrise_protocol::MAX_CREDENTIAL_BYTES + 1);
        let mut invalid = credential(&"ab".repeat(32)).to_value();
        invalid["assertion"]["assertion"]["holder"] = json!("AB");
        for value in [oversized.as_str(), "not json", &invalid.to_string(), "{}"] {
            let mut headers = HeaderMap::new();
            headers.insert(
                PRINCIPAL_CREDENTIAL_HEADER,
                value.parse().expect("a header value"),
            );
            assert_eq!(
                principal_from_headers(&headers),
                Err(PrincipalProblem::Malformed),
                "{value}"
            );
        }
    }

    /// One authority per request: a credential beside a bearer is neither read first nor ranked,
    /// and with the flag off the credential header is not read at all - today's path exactly.
    #[test]
    fn a_principal_is_the_authority_only_when_it_is_the_only_one() {
        let credential = credential(&"ab".repeat(32));
        let mut headers = HeaderMap::new();
        headers.insert(
            PRINCIPAL_CREDENTIAL_HEADER,
            credential
                .to_value()
                .to_string()
                .parse()
                .expect("a header value"),
        );
        assert_eq!(
            bearer_from_headers(&headers, true),
            Some(BearerKind::Principal(Box::new(credential)))
        );

        let bytes = serde_json::to_vec(&envelope()).expect("the envelope serializes");
        headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", crate::hex::encode(&bytes))
                .parse()
                .expect("a header value"),
        );
        assert_eq!(
            bearer_from_headers(&headers, true),
            None,
            "two authorities are refused, never ranked"
        );
        assert_eq!(
            bearer_from_headers(&headers, false),
            Some(BearerKind::Grant(envelope())),
            "flag off: the principal header is ignored exactly as an old console ignores it"
        );
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Wire-valid C1 fixtures shared by this crate's unit tests.

    use serde_json::json;
    use summrise_protocol::PrincipalCredential;

    /// A credential whose assertion names `holder` as its holder key.
    ///
    /// The signatures are well-formed hex, not valid signatures: the console never verifies a
    /// credential (it has no workspace pin), so a fixture only has to be a shape every wire reader
    /// accepts. The device-side tests sign real credentials against the real verifier.
    pub(crate) fn credential(holder: &str) -> PrincipalCredential {
        let value = json!({
            "assertion": {
                "assertion": {
                    "v": 1,
                    "workspace": "11".repeat(16),
                    "principal": "00".repeat(16),
                    "role": "operator",
                    "grant_epoch": 3,
                    "issued_at_ms": 1_000,
                    "expires_at_ms": 2_000,
                    "audience": "workspace",
                    "policy": "open",
                    "holder": holder,
                    "allow_destructive": false,
                    "nonce": "22".repeat(16),
                },
                "signature": "33".repeat(64),
            },
            "proof": {
                "proof": {
                    "v": 1,
                    "assertion_hash": "44".repeat(32),
                    "nonce": "55".repeat(16),
                    "issued_at_ms": 1_500,
                    "target": format!("mcp:{}", "66".repeat(32)),
                    "request_hash": "77".repeat(32),
                },
                "signature": "88".repeat(64),
            },
        });
        PrincipalCredential::from_value(&value).expect("the fixture is a wire-valid credential")
    }
}
