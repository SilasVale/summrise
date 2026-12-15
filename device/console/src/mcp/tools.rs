//! The tool surface decisions: what a client may see of a device's `tools/list`, the stable
//! aliases beside dotted names, the call-time alias rewrite, and the capability groups.
//!
//! Split from `mcp.rs` (its first cut): every function here is a function of a JSON value and the
//! names a grant carries, with no state, I/O or logging. `mcp.rs` re-exports them, so the route
//! keeps reading `mcp::<function>`.

use serde_json::{json, Value};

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
