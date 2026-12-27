//! Pure presentation decisions for the MCP doors: `initialize`, the injected device argument, tool
//! filtering/aliases/groups, bounded device lists, and the bounded `next` step.
//!
//! Ported from the retired console's MCP presentation (`mcp.rs`, `mcp/tools.rs`) with two changes:
//! `serverInfo.name` is [`SERVER_NAME`] (`summrise-entry`, O16), and a device is S4's [`DeviceRef`]
//! (wire id + name + peer id) rather than the legacy `(id, name)` pair.

use serde_json::{json, Value};

use super::control::DeviceRef;
use super::wire::{MAX_SCOPE_DEVICES, MAX_TARGET_TOOLS, PROTOCOL_VERSION, SERVER_NAME};

/// The longest `next.action` a refusal may carry.
pub(crate) const NEXT_ACTION_MAX_CHARS: usize = 40;

/// The longest `next.hint` a refusal may carry.
pub(crate) const NEXT_HINT_MAX_CHARS: usize = 200;

/// `text` at most `max` characters, cut on a character boundary.
fn bounded(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The bounded, machine-readable next step beside a refusal: `{ action, hint }`.
pub(crate) fn next_step(action: &str, hint: &str) -> Value {
    json!({
        "action": bounded(action, NEXT_ACTION_MAX_CHARS),
        "hint": bounded(hint, NEXT_HINT_MAX_CHARS),
    })
}

/// One device as instructions and error text write it: `id (name)` when named, else the id.
pub(crate) fn device_label(device: &DeviceRef) -> String {
    match device.name.as_deref() {
        Some(name) if !name.is_empty() => format!("{} ({name})", device.wire_id),
        _ => device.wire_id.clone(),
    }
}

/// `id (name)` pairs for instructions and tool descriptions.
pub(crate) fn device_list(devices: &[DeviceRef]) -> String {
    if devices.is_empty() {
        return "none".to_owned();
    }
    devices
        .iter()
        .map(device_label)
        .collect::<Vec<_>>()
        .join(", ")
}

/// The most devices one refusal sentence names.
const MAX_REFUSAL_DEVICES: usize = 10;

/// `id (name)` pairs for a refusal, capped at 10 with the rest counted.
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

/// Refuse a scope larger than the closed cap rather than truncating it.
pub(crate) fn scope_within_cap(devices: &[DeviceRef]) -> bool {
    devices.len() <= MAX_SCOPE_DEVICES
}

/// Refuse a target `tools/list` with more than 1024 tools, whole, rather than truncating it.
pub(crate) fn target_tools_within_cap(response: &Value) -> bool {
    match response
        .get("result")
        .and_then(|result| result.get("tools"))
        .and_then(Value::as_array)
    {
        Some(tools) => tools.len() <= MAX_TARGET_TOOLS,
        None => true,
    }
}

/// The `initialize` result for a single-device door (`/mcp/:device`): names the device it reaches.
pub(crate) fn initialize_result(device_id: &str, version: &str) -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": SERVER_NAME, "version": version },
        "instructions": format!(
            "This endpoint reaches Summrise device {device_id}. The tools it lists are the grant's \
             tools; every call is audited. {}",
            crate::mcp::SOP
        ),
    })
}

/// The `initialize` result for the aggregate door (`/mcp/all`): its scoped devices and the one
/// argument every tool takes.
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
        "serverInfo": { "name": SERVER_NAME, "version": version },
        "instructions": format!(
            "This endpoint reaches {reach}. {device_argument} The tools it lists are the token's \
             tools; every call is audited. {}",
            crate::mcp::SOP
        ),
    })
}

/// Add the required `device` argument to every tool in a `tools/list` result.
///
/// With exactly one device in scope the argument is optional and left out of `required`.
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

/// Retain the tools the credential names and the control plane, in the order the device returned
/// them. A response without a `result.tools` array is left alone.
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
pub(crate) fn stable_alias(name: &str) -> Option<String> {
    let alias = name.replace('.', "_");
    (alias != name).then_some(alias)
}

/// Advertise the stable alias beside every tool whose device name a harness would hash.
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
/// Only a name the credential does not permit is considered; an exact or wildcard permission
/// always wins, and an ambiguous alias is left as it was.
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
fn tool_bound_elsewhere(tool: &Value, workspace_hex: &str) -> bool {
    if let Some(marker) = tool
        .get("workspace")
        .or_else(|| tool.get("owner"))
        .and_then(Value::as_str)
    {
        return marker != workspace_hex;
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
        .is_some_and(|marker| marker != workspace_hex)
}

/// The allow-list filter plus a cross-workspace device-argument gate, for a `tools/list` answer.
pub(crate) fn filter_tools_for(response: &mut Value, allowed: &[String], workspace_hex: &str) {
    filter_tools(response, allowed);
    let Some(tools) = response
        .get_mut("result")
        .and_then(|result| result.get_mut("tools"))
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    tools.retain(|tool| !tool_bound_elsewhere(tool, workspace_hex));
}

/// The capability group a tool name belongs to: the segment before its first dot.
pub(crate) fn tool_group(name: &str) -> &str {
    name.split('.').next().unwrap_or(name)
}

/// Take the capability filter a `tools/list` request asks for out of its params.
///
/// `None` is no filter; a malformed value is an error. The extension members are removed before
/// the request is forwarded to a device that does not know them.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, name: Option<&str>) -> DeviceRef {
        DeviceRef {
            wire_id: id.to_owned(),
            name: name.map(str::to_owned),
            peer_id: "ab".repeat(32),
        }
    }

    fn tools(names: &[&str]) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "tools": names.iter().map(|name| json!({"name": name})).collect::<Vec<_>>() },
        })
    }

    #[test]
    fn initialize_names_the_entry_and_one_device_version() {
        let result = initialize_result("device-a", "9.9.9");
        assert_eq!(result["protocolVersion"], PROTOCOL_VERSION);
        assert_eq!(result["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(result["serverInfo"]["name"], "summrise-entry");
        assert_eq!(result["serverInfo"]["version"], "9.9.9");
        let instructions = result["instructions"].as_str().unwrap();
        assert!(instructions.contains("device-a"));
        // Every AI-door initialize carries the same short hard-contract SOP.
        assert!(
            instructions.len() < 1536,
            "the SOP stays short: {} bytes",
            instructions.len()
        );
        for fact in [
            "task.begin",
            "task.end",
            "X-Summrise-Client-Id",
            "X-Summrise-Client-Name",
            "client_identity_required",
            "task_required",
            "approval_unavailable",
        ] {
            assert!(
                instructions.contains(fact),
                "the single-device instructions name {fact:?}: {instructions}"
            );
        }
    }

    #[test]
    fn aggregate_initialize_lists_scope_and_optional_argument_for_one_device() {
        let one = aggregate_initialize_result(&[device("a", Some("Alpha"))], "1.2.3");
        assert_eq!(one["serverInfo"]["name"], "summrise-entry");
        assert!(one["instructions"]
            .as_str()
            .unwrap()
            .contains("1 Summrise device(s): a (Alpha)"));
        assert!(one["instructions"]
            .as_str()
            .unwrap()
            .contains("may be omitted"));
        let several =
            aggregate_initialize_result(&[device("a", Some("Alpha")), device("b", None)], "1.2.3");
        assert!(several["instructions"]
            .as_str()
            .unwrap()
            .contains("required `device` argument"));
        let none = aggregate_initialize_result(&[], "1.2.3");
        let none = none["instructions"].as_str().unwrap();
        assert!(none.contains("no devices are currently registered"));
        for instructions in [
            one["instructions"].as_str().unwrap(),
            several["instructions"].as_str().unwrap(),
            none,
        ] {
            assert!(
                instructions.len() < 1536,
                "the aggregate SOP stays short: {} bytes",
                instructions.len()
            );
            for fact in [
                "task.begin",
                "task.end",
                "X-Summrise-Client-Id",
                "X-Summrise-Client-Name",
                "client_identity_required",
                "task_required",
                "approval_unavailable",
            ] {
                assert!(
                    instructions.contains(fact),
                    "the aggregate instructions name {fact:?}: {instructions}"
                );
            }
        }
    }

    #[test]
    fn device_list_bounded_caps_at_ten_and_counts_the_rest() {
        let many: Vec<DeviceRef> = (0..12)
            .map(|index| device(&format!("{index:064x}"), None))
            .collect();
        let list = device_list_bounded(&many);
        assert!(list.contains(", and 2 more"));
        assert_eq!(list.matches(", ").count(), 10);
    }

    #[test]
    fn device_argument_is_required_with_zero_or_several_devices_and_optional_with_one() {
        let mut one = tools(&["files.read"]);
        add_device_argument(&mut one, &[device("a", None)]);
        assert_eq!(
            one["result"]["tools"][0]["inputSchema"]["required"],
            json!(null)
        );
        assert!(
            one["result"]["tools"][0]["inputSchema"]["properties"]["device"]["description"]
                .as_str()
                .unwrap()
                .contains("Optional here")
        );

        let mut two = tools(&["files.read"]);
        add_device_argument(&mut two, &[device("a", None), device("b", Some("Bee"))]);
        assert_eq!(
            two["result"]["tools"][0]["inputSchema"]["required"],
            json!(["device"])
        );
        assert!(
            two["result"]["tools"][0]["inputSchema"]["properties"]["device"]["description"]
                .as_str()
                .unwrap()
                .contains("a, b (Bee)")
        );
    }

    #[test]
    fn add_device_argument_keeps_an_existing_schema_and_required_list() {
        let mut response = json!({"result": {"tools": [{
            "name": "files.read",
            "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}
        }]}});
        add_device_argument(&mut response, &[device("a", None), device("b", None)]);
        let schema = &response["result"]["tools"][0]["inputSchema"];
        assert_eq!(schema["required"], json!(["path", "device"]));
        assert_eq!(schema["properties"]["path"]["type"], "string");
    }

    #[test]
    fn only_allowed_tools_and_the_control_plane_survive_the_filter() {
        let mut response = tools(&["files.read", "files.write", "txn.begin"]);
        filter_tools(&mut response, &["files.read".to_owned()]);
        assert_eq!(
            response["result"]["tools"],
            json!([{"name":"files.read"},{"name":"txn.begin"}])
        );
    }

    #[test]
    fn aliases_are_added_beside_dotted_names_and_never_rename_or_collide() {
        let mut response = tools(&["runs.exec", "files.read", "runs_exec"]);
        add_tool_aliases(&mut response);
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["runs.exec", "files.read", "runs_exec", "files_read"]
        );
        let mut alone = tools(&["runs.exec"]);
        add_tool_aliases(&mut alone);
        assert_eq!(alone["result"]["tools"][1]["name"], "runs_exec");
        assert!(alone["result"]["tools"][1]["description"]
            .as_str()
            .unwrap()
            .starts_with("Stable alias of `runs.exec`"));
    }

    #[test]
    fn alias_rewrite_only_rewrites_unpermitted_unique_aliases() {
        let allowed = vec!["runs.exec".to_owned()];
        let mut call = json!({"method":"tools/call","params":{"name":"runs_exec","arguments":{}}});
        assert_eq!(
            resolve_tool_alias(&mut call, &allowed).as_deref(),
            Some("runs.exec")
        );
        assert_eq!(call["params"]["name"], "runs.exec");

        let mut exact = json!({"method":"tools/call","params":{"name":"runs.exec"}});
        assert_eq!(resolve_tool_alias(&mut exact, &allowed), None);
        let mut ambiguous = json!({"method":"tools/call","params":{"name":"ab_cd"}});
        assert_eq!(
            resolve_tool_alias(&mut ambiguous, &["ab.cd".to_owned(), "ab_cd".to_owned()]),
            None
        );
        let mut other = json!({"method":"tools/list"});
        assert_eq!(resolve_tool_alias(&mut other, &allowed), None);
    }

    #[test]
    fn cross_workspace_tool_markers_drop_the_whole_tool() {
        let own = "11".repeat(16);
        let mut response = json!({"result": {"tools": [
            {"name": "files.read", "workspace": own.clone()},
            {"name": "files.write", "workspace": "22".repeat(16)},
            {"name": "runs.exec", "inputSchema": {"properties": {"device": {"owner": "33".repeat(16)}}}},
            {"name": "memory.read"}
        ]}});
        filter_tools_for(
            &mut response,
            &[
                "files.read".to_owned(),
                "files.write".to_owned(),
                "runs.exec".to_owned(),
                "memory.read".to_owned(),
            ],
            &own,
        );
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["files.read", "memory.read"]);
    }

    #[test]
    fn tool_groups_take_both_spellings_drop_duplicates_and_remove_the_members() {
        let mut request = json!({"method":"tools/list","params":{"capability":"runs","capabilities":["files.runs","runs"],"cursor":"x"}});
        let groups = take_tool_groups(&mut request).unwrap();
        assert_eq!(
            groups,
            Some(vec!["runs".to_owned(), "files.runs".to_owned()])
        );
        assert_eq!(request["params"], json!({"cursor":"x"}));
    }

    #[test]
    fn malformed_group_filters_are_errors_not_silent_full_lists() {
        let mut bad_type = json!({"method":"tools/list","params":{"capability":1}});
        assert!(take_tool_groups(&mut bad_type)
            .unwrap_err()
            .contains("non-empty string"));
        let mut bad_list = json!({"method":"tools/list","params":{"capabilities":"runs"}});
        assert!(take_tool_groups(&mut bad_list)
            .unwrap_err()
            .contains("array of capability names"));
        let mut bad_element = json!({"method":"tools/list","params":{"capabilities":[1]}});
        assert!(take_tool_groups(&mut bad_element)
            .unwrap_err()
            .contains("non-empty strings"));
    }

    #[test]
    fn group_filter_keeps_requested_groups_and_names_the_known_ones_on_an_unknown() {
        let mut response = tools(&["files.read", "runs.exec", "runs.list"]);
        filter_tools_by_groups(&mut response, &["runs".to_owned()]).unwrap();
        assert_eq!(
            response["result"]["tools"],
            json!([{"name":"runs.exec"},{"name":"runs.list"}])
        );
        let mut response = tools(&["files.read", "runs.exec"]);
        let error = filter_tools_by_groups(&mut response, &["memory".to_owned()]).unwrap_err();
        assert_eq!(
            error,
            "invalid params: unknown capability `memory`; this endpoint advertises: files, runs"
        );
    }

    #[test]
    fn next_step_is_bounded_on_character_boundaries() {
        let long_action = "a".repeat(NEXT_ACTION_MAX_CHARS + 20);
        let long_hint = "é".repeat(NEXT_HINT_MAX_CHARS + 20);
        let step = next_step(&long_action, &long_hint);
        assert_eq!(
            step["action"].as_str().unwrap().chars().count(),
            NEXT_ACTION_MAX_CHARS
        );
        assert_eq!(
            step["hint"].as_str().unwrap().chars().count(),
            NEXT_HINT_MAX_CHARS
        );
    }

    #[test]
    fn caps_refuse_oversized_scopes_and_tool_lists_without_truncation() {
        let at_cap: Vec<DeviceRef> = (0..MAX_SCOPE_DEVICES).map(|_| device("a", None)).collect();
        assert!(scope_within_cap(&at_cap));
        let mut over = at_cap;
        over.push(device("b", None));
        assert!(!scope_within_cap(&over));

        let tools_at_cap: Value =
            json!({"result":{"tools": vec![json!({"name":"x.y"}); MAX_TARGET_TOOLS]}});
        assert!(target_tools_within_cap(&tools_at_cap));
        let tools_over: Value =
            json!({"result":{"tools": vec![json!({"name":"x.y"}); MAX_TARGET_TOOLS + 1]}});
        assert!(!target_tools_within_cap(&tools_over));
        assert!(target_tools_within_cap(&json!({"error": {"code": -1}})));
    }
}
