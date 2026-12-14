//! The tool catalogue routes (`/tools`, `/fleet/:id/tools`): the registry the grant form reads,
//! and a device's own live `tools/list` classified for the page.
//!
//! Split from `http.rs` as the contiguous tools section: the catalogue view, the live read over the
//! device channel and the classification that turns a device's tool entries into page rows. The
//! router in `http.rs` still owns the path registration; this module owns the handler bodies and
//! the shapes on their wire. Its reach into the parent is the shared seams every operator route
//! uses: `AppState`, the `OperatorSession` gate and the channel/audit vocabulary.

use super::*;

/// `GET /devices`: the registry, for the operator.
/// `GET /tools`: the registry, as the grant form reads it.
pub(super) async fn tool_catalogue(_: OperatorSession) -> Json<Vec<ToolView>> {
    let tools = summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| ToolView {
            name: tool.name,
            destructive: tool.destructive,
            description: tool.description,
        })
        .collect();
    Json(tools)
}

/// One tool as `/tools` serves it.
#[derive(serde::Serialize)]
pub(super) struct ToolView {
    name: &'static str,
    destructive: bool,
    description: &'static str,
}

/// `GET /fleet/:id/tools`: the selected device's live `tools/list`, classified by the console.
///
/// The device is the authority on what it advertises. The console adds only the two facts a page
/// cannot derive: where the tool comes from (`builtin`, or the plugin namespace) and, for a
/// built-in, the capability group the registry declares it under. A read never falls back to the
/// static registry: an offline device is an offline state, not a shorter list. The refusal's
/// sentence is the MCP door's own [`LinkState`] sentence, so one silence reads one way everywhere.
pub(super) async fn live_tool_catalogue(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
) -> Response {
    if let Err(error) = app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED) {
        return error.into_response();
    }
    match read_live_tools(&app, &device_id).await {
        Ok(tools) => match catalogue_from_tools(&tools) {
            Ok(tools) => (StatusCode::OK, Json(json!({ "tools": tools }))).into_response(),
            Err(()) => LiveToolsError::Malformed
                .refusal(&app, &device_id)
                .into_response(),
        },
        Err(error) => error.refusal(&app, &device_id).into_response(),
    }
}

/// One tool as `GET /fleet/:id/tools` serves it: the device's advertisement, plus the console's
/// source/capability classification. Field names are the fixed wire contract the page reads.
#[derive(Debug, PartialEq, serde::Serialize)]
pub(super) struct LiveToolView {
    name: String,
    description: String,
    #[serde(rename = "inputSchema")]
    input_schema: Value,
    source: String,
    capability: String,
    destructive: bool,
}

/// Why a live `tools/list` read produced no list.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum LiveToolsError {
    /// No channel, a queue at its cap, or a channel that closed: nothing was read.
    Unavailable,
    /// The device took the frame and did not answer inside the console's bound.
    Timeout,
    /// The device answered with something that is not a tool list.
    Malformed,
}

impl LiveToolsError {
    /// The catalogue route's answer: 503 offline, 504 timeout, 500 malformed, each with a sentence.
    ///
    /// The offline sentence comes from the same [`LinkState`] the MCP door uses, so the operator's
    /// read and an AI client's refused call never describe one silence two ways.
    pub(super) fn refusal(self, app: &AppState, device_id: &str) -> ApiError {
        match self {
            LiveToolsError::Unavailable => {
                let now = (app.now)();
                LinkRefusal::from_state(app.link_state(device_id, now), now).into_api_error()
            }
            LiveToolsError::Timeout => ApiError::gateway_timeout("device timeout")
                .saying("the device did not answer; it may still be working, so try again"),
            LiveToolsError::Malformed => ApiError::internal_code("malformed_tools").saying(
                "the device sent a tool list this console cannot read; update the device, then try again",
            ),
        }
    }
}

/// Send `tools/list` over the device's channel with the operator's own scope and return the raw
/// tool objects. The same helper answers the token form's plugin-tool check, so both read the one
/// list the device actually advertises.
pub(super) async fn read_live_tools(
    app: &AppState,
    device_id: &str,
) -> Result<Vec<Value>, LiveToolsError> {
    // A registered but disconnected device is offline now; asking the channel would wait out the
    // reconnect bound before saying the same thing.
    if !app
        .channels
        .online_for(&app.principal().workspace, device_id)
    {
        return Err(LiveToolsError::Unavailable);
    }

    let scope = operator_scope(device_id);
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    // `tools/list` is not a call: no capability runs, and no journal pair is written for it. The
    // frame still carries a trace, so every frame this console sends has one shape.
    let trace = app.channels.mint_trace();
    let answer = tokio::time::timeout(
        app.mcp_timeout,
        app.channels
            .request(device_id, request, &RequestAuth::Token(&scope), &trace),
    )
    .await;

    let reply = match answer {
        Err(_) => return Err(LiveToolsError::Timeout),
        Ok(Err(RequestError::Offline | RequestError::Busy | RequestError::Disconnected)) => {
            return Err(LiveToolsError::Unavailable)
        }
        Ok(Err(RequestError::SendTimeout | RequestError::ReplyTimeout)) => {
            return Err(LiveToolsError::Timeout)
        }
        Ok(Ok(reply)) => reply,
    };

    let Reply::Result(response) = reply else {
        // A JSON-RPC error envelope for `tools/list` is not a list. It is the device's answer, so
        // it is malformed upstream rather than a transport failure.
        return Err(LiveToolsError::Malformed);
    };
    response
        .get("result")
        .and_then(|result| result.get("tools"))
        .and_then(Value::as_array)
        .cloned()
        .ok_or(LiveToolsError::Malformed)
}

/// Map the device's advertised tools onto the catalogue contract, or `Err(())` when one entry is
/// not a tool object with a non-empty name.
pub(super) fn catalogue_from_tools(tools: &[Value]) -> Result<Vec<LiveToolView>, ()> {
    tools
        .iter()
        .map(|tool| live_tool_view(tool).ok_or(()))
        .collect()
}

/// One advertised tool, classified. `None` when the entry cannot be a tool.
fn live_tool_view(tool: &Value) -> Option<LiveToolView> {
    let name = tool.get("name")?.as_str()?;
    if name.is_empty() {
        return None;
    }
    let description = tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    // MCP requires `inputSchema`; a device that omits it still advertises a callable object, so
    // the contract's field gets the empty object schema rather than disappearing.
    let input_schema = tool
        .get("inputSchema")
        .cloned()
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    let (source, capability, destructive) = match summrise_core::registry::tool(name) {
        Some(definition) => (
            "builtin".to_owned(),
            registry_capability(name).unwrap_or_default().to_owned(),
            definition.destructive,
        ),
        None => {
            // A plugin tool is `<namespace>.<X>` (spec §8.2). The first segment is the capability
            // the page groups it under and the source the row carries.
            let namespace = name.split('.').next().unwrap_or(name);
            (
                format!("plugin:{namespace}"),
                namespace.to_owned(),
                plugin_tool_destructive(tool),
            )
        }
    };
    Some(LiveToolView {
        name: name.to_owned(),
        description,
        input_schema,
        source,
        capability,
        destructive,
    })
}

/// The capability whose registry entry declares `name`.
fn registry_capability(name: &str) -> Option<&'static str> {
    summrise_core::registry::CAPABILITIES
        .iter()
        .find(|capability| capability.tools.iter().any(|tool| tool.name == name))
        .map(|capability| capability.name)
}

/// A plugin tool's destructive flag: the plugin's `destructiveHint`, and MCP's destructive default
/// when the plugin says nothing. A self-reported `readOnlyHint` never downgrades it — a plugin that
/// claims both hints is asking for the destructive path, not avoiding it. This is the device's rule,
/// restated here because the console classifies the row the device advertises.
fn plugin_tool_destructive(tool: &Value) -> bool {
    tool.get("annotations")
        .and_then(|annotations| annotations.get("destructiveHint"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The live catalogue's classification: the device's advertisement plus the console's source,
    /// capability and destructive rule. Built-ins come from the registry; a plugin tool's
    /// destructive flag follows `destructiveHint` (MCP's default is destructive), and a
    /// self-reported `readOnlyHint` never downgrades it. Its namespace is the first name segment.
    #[test]
    fn the_live_catalogue_classifies_builtins_and_plugin_tools() {
        let tools = vec![
            json!({
                "name": "terminal.create",
                "description": "Start a session.",
                "inputSchema": { "type": "object", "properties": {} },
            }),
            json!({
                "name": "hello.greet",
                "description": "Greet someone.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "who": { "type": "string" } },
                    "required": ["who"],
                },
                "annotations": { "destructiveHint": false },
            }),
            json!({
                "name": "hello.peek",
                "annotations": { "readOnlyHint": true, "destructiveHint": true },
            }),
            json!({ "name": "hello.boom" }),
        ];

        let views = catalogue_from_tools(&tools).expect("every entry is a tool");
        let served = serde_json::to_value(&views).expect("the views serialize");
        assert_eq!(
            served,
            json!([
                {
                    "name": "terminal.create",
                    "description": "Start a session.",
                    "inputSchema": { "type": "object", "properties": {} },
                    "source": "builtin",
                    "capability": "terminal",
                    "destructive": true,
                },
                {
                    "name": "hello.greet",
                    "description": "Greet someone.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "who": { "type": "string" } },
                        "required": ["who"],
                    },
                    "source": "plugin:hello",
                    "capability": "hello",
                    "destructive": false,
                },
                {
                    // A plugin's self-reported read-only hint never downgrades an explicit
                    // destructive hint: both hints together still require destructive consent.
                    "name": "hello.peek",
                    "description": "",
                    "inputSchema": { "type": "object", "properties": {} },
                    "source": "plugin:hello",
                    "capability": "hello",
                    "destructive": true,
                },
                {
                    // MCP's default for a plugin that says nothing: destructive.
                    "name": "hello.boom",
                    "description": "",
                    "inputSchema": { "type": "object", "properties": {} },
                    "source": "plugin:hello",
                    "capability": "hello",
                    "destructive": true,
                },
            ]),
            "the wire contract is six fields, exactly"
        );
    }

    /// A tool list the page cannot render is a 500 upstream fault, not a partial list: a tool with
    /// no name would otherwise reach the page as a nameless row.
    #[test]
    fn a_tool_without_a_name_makes_the_whole_list_malformed() {
        assert!(catalogue_from_tools(&[json!({ "name": "" })]).is_err());
        assert!(catalogue_from_tools(&[json!({ "description": "no name" })]).is_err());
        assert!(catalogue_from_tools(&[json!({ "name": 7 })]).is_err());
        assert_eq!(
            catalogue_from_tools(&[]).expect("an empty list is valid"),
            Vec::new()
        );
    }
}
