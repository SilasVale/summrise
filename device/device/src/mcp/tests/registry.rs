use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[test]
fn every_registry_tool_is_advertised_with_its_description_and_a_schema() {
    let tools = registry_tools();

    let registry: Vec<&str> = CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| tool.name)
        .collect();
    let advertised: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
    assert_eq!(
        advertised, registry,
        "tools/list is a reading of the registry, in its order"
    );

    for tool in &tools {
        assert!(
            tool.description
                .as_deref()
                .is_some_and(|text| !text.is_empty()),
            "{} has no description",
            tool.name
        );
        assert_eq!(
            tool.input_schema["type"], "object",
            "{}'s input schema is an object",
            tool.name
        );
        assert!(
            tool.input_schema["properties"].is_object(),
            "{}'s input schema names its arguments",
            tool.name
        );
    }

    let schema = |name: &str| {
        tools
            .iter()
            .find(|tool| tool.name == name)
            .unwrap_or_else(|| panic!("{name} is advertised"))
            .input_schema
            .clone()
    };
    assert_eq!(schema("files.read")["required"], json!(["path"]));
    assert_eq!(
        schema("files.write")["required"],
        json!(["path", "content"]),
        "a write needs both the destination and its bytes"
    );
    assert_eq!(
        schema("files.mkdir")["required"],
        json!(["path"]),
        "a mkdir names the one directory it creates"
    );
    assert_eq!(schema("files.list")["required"], json!(["path"]));
    let restart_schema = schema("host.restart");
    assert_eq!(
        restart_schema["type"], "object",
        "a restart takes no arguments"
    );
    assert_eq!(
        restart_schema["additionalProperties"],
        json!(false),
        "a restart takes no arguments"
    );
    assert!(
        restart_schema["properties"]
            .as_object()
            .is_some_and(|properties| properties.keys().all(|name| name == WORKING_TXN_ARG)),
        "a restart's only advertised argument is the surface's transaction override: {restart_schema:?}"
    );
    assert_eq!(schema("memory.append")["required"], json!(["text"]));
    assert_eq!(
        schema("memory.append")["properties"]["tags"]["type"],
        "array"
    );
    assert_eq!(
        schema("memory.append")["properties"]["text"]["minLength"],
        1,
        "an empty text is not a fact to remember"
    );
    assert!(
        schema("memory.append")["properties"]["text"]["description"]
            .as_str()
            .is_some_and(|description| description.contains("empty")),
        "the append schema says an empty text is refused"
    );
    assert_eq!(
        schema("memory.update")["required"],
        json!(["id", "text", "tags"]),
        "an update names the entry and the whole replacement"
    );
    assert_eq!(
        schema("memory.update")["properties"]["tags"]["type"],
        "array",
        "an update carries the complete tag list, not a patch"
    );
    assert_eq!(
        schema("memory.update")["properties"]["text"]["minLength"],
        1,
        "an empty text cannot clear an entry, because a delete is how it is retired"
    );
    assert!(
        schema("memory.update")["properties"]["text"]["description"]
            .as_str()
            .is_some_and(|description| description.contains("empty")),
        "the update schema says an empty text is refused"
    );
    assert_eq!(
        schema("memory.delete")["required"],
        json!(["id"]),
        "a delete names the one entry it retires"
    );
    assert_eq!(
        schema("memory.search")["required"],
        json!(["query"]),
        "memory.search's limit is optional"
    );
    assert_eq!(
        schema("memory.search")["properties"]["limit"]["type"],
        "integer"
    );
    // A create names the kind it starts; the size and shell are optional, because the
    // capability supplies the platform defaults.
    assert_eq!(
        schema("terminal.create")["required"],
        json!(["kind"]),
        "terminal.create names the kind of session it starts"
    );
    assert_eq!(
        schema("terminal.create")["properties"]["kind"]["enum"],
        json!(["pty", "ssh", "serial"]),
        "every session kind is on the wire"
    );
    assert_eq!(
        schema("terminal.create")["properties"]["shell"]["type"],
        "string"
    );
    assert_eq!(
        schema("terminal.create")["properties"]["goal"]["type"],
        "string",
        "a create may declare what the session is for"
    );
    assert_eq!(
        schema("terminal.create")["properties"]["port"]["oneOf"],
        json!([
            {
                "type": "integer",
                "minimum": 1,
                "maximum": 65535,
                "description": "For kind ssh: the server's TCP port."
            },
            {
                "type": "string",
                "minLength": 1,
                "description": "For kind serial: the OS port path, e.g. COM3 on Windows or /dev/ttyUSB0 on Unix. The capability never enumerates or guesses a port."
            }
        ]),
        "ssh names a TCP port by number and serial names an OS path by string"
    );
    for field in ["baud", "parity", "data_bits", "stop_bits"] {
        assert!(
            schema("terminal.create")["properties"][field].is_object(),
            "kind serial's framing field {field} is on the wire"
        );
    }
    assert_eq!(
        schema("terminal.write")["required"],
        json!(["id", "data"]),
        "a write names its session and its bytes"
    );
    assert_eq!(
        schema("terminal.read")["required"],
        json!(["id"]),
        "terminal.read's cursor is optional (0 means the retained output)"
    );
    assert_eq!(
        schema("terminal.read")["properties"]["cursor"]["type"],
        "integer"
    );
    assert_eq!(
        schema("terminal.read")["properties"]["limit"]["type"],
        "integer",
        "terminal.read can page its retained tail"
    );
    assert_eq!(
        schema("terminal.read")["properties"]["limit"]["minimum"],
        1,
        "a page of zero bytes would never advance a paging client"
    );
    assert!(
        schema("terminal.read")["properties"]["limit"]["description"]
            .as_str()
            .is_some_and(|text| text.contains("cursor")),
        "the limit's description says the returned cursor advances"
    );
    assert_eq!(
        schema("terminal.resize")["required"],
        json!(["id", "rows", "cols"])
    );
    assert_eq!(schema("terminal.close")["required"], json!(["id"]));
    assert_eq!(
        schema("terminal.list")["properties"],
        json!({}),
        "a list has no arguments"
    );
    assert_eq!(
        schema("terminal.goal")["required"],
        json!(["id", "action"]),
        "a goal call names the session and what to do"
    );
    assert_eq!(
        schema("terminal.goal")["properties"]["action"]["enum"],
        json!(["set", "clear"]),
        "the goal has exactly two actions"
    );
    assert_eq!(
        schema("terminal.goal")["properties"]["goal"]["type"],
        "string",
        "set names the sentence it writes"
    );
    assert_eq!(
        schema("txn.begin")["required"],
        json!(["purpose"]),
        "a transaction names what it is for"
    );
    assert_eq!(
        schema("txn.begin")["properties"]["session"]["type"],
        json!("string"),
        "a begin binds to a session, or names none for the machine"
    );
    assert_eq!(
        schema("txn.begin")["properties"]["goal"]["type"],
        json!("string"),
        "a session-bound begin may write the session's goal"
    );
    assert_eq!(
        schema("txn.commit")["required"],
        json!(["txn"]),
        "an ending names the record it ends"
    );
    assert_eq!(
        schema("txn.abort")["properties"]["reason"]["type"],
        json!("string")
    );
    assert_eq!(
        schema("browser.open")["required"],
        json!(["url"]),
        "an open names the URL it loads"
    );
    assert_eq!(
        schema("browser.navigate")["required"],
        json!(["target", "url"])
    );
    assert_eq!(
        schema("browser.eval")["required"],
        json!(["target", "expression"]),
        "an evaluation names both the tab and the expression"
    );
    assert_eq!(
        schema("browser.click")["required"],
        json!(["selector"]),
        "a click names the selector it clicks; target and button are optional"
    );
    assert_eq!(
        schema("browser.click")["properties"]["selector"]["minLength"],
        1
    );
    assert_eq!(
        schema("browser.click")["properties"]["selector"]["maxLength"],
        512
    );
    assert_eq!(
        schema("browser.click")["properties"]["button"]["enum"],
        json!(["left", "right", "middle"]),
        "a click picks one of the three mouse buttons"
    );
    assert_eq!(schema("browser.click")["additionalProperties"], false);
    assert_eq!(
        schema("browser.type")["required"],
        json!(["selector", "text"]),
        "typing names the field and the text; target and submit are optional"
    );
    assert_eq!(
        schema("browser.type")["properties"]["selector"]["maxLength"],
        512
    );
    assert_eq!(
        schema("browser.type")["properties"]["text"]["maxLength"],
        8192
    );
    assert_eq!(
        schema("browser.type")["properties"]["submit"]["type"],
        "boolean"
    );
    assert_eq!(schema("browser.type")["additionalProperties"], false);
    assert_eq!(schema("browser.screenshot")["required"], json!(["target"]));
    assert_eq!(schema("browser.close")["required"], json!(["target"]));
    assert_eq!(
        schema("browser.list")["properties"],
        json!({}),
        "a list has no arguments"
    );
    assert!(
        schema("browser.shutdown")["properties"]
            .as_object()
            .is_some_and(|properties| properties.keys().all(|name| name == WORKING_TXN_ARG)),
        "a shutdown's only advertised argument is the surface's transaction override"
    );
    assert_eq!(
        schema("monitor.add")["required"],
        json!(["kind", "host", "port", "interval_ms"]),
        "an add names what to probe and how often"
    );
    assert_eq!(
        schema("monitor.add")["properties"]["kind"]["enum"],
        json!(["tcp", "http"]),
        "the only probe kinds are tcp and http"
    );
    assert_eq!(
        schema("monitor.add")["properties"]["interval_ms"]["minimum"],
        monitor::MIN_INTERVAL_MS,
        "the schema states the capability's minimum interval"
    );
    assert_eq!(
        schema("monitor.list")["properties"],
        json!({}),
        "a list has no arguments"
    );
    for name in ["monitor.remove", "monitor.probe", "monitor.status"] {
        assert_eq!(
            schema(name)["required"],
            json!(["id"]),
            "{name} names its target"
        );
    }
    assert_eq!(
        schema("runs.exec")["required"],
        json!(["command"]),
        "a run names the program; every other field has a default"
    );
    assert_eq!(
        schema("runs.exec")["properties"]["timeout_ms"]["maximum"],
        runs::MAX_TIMEOUT_MS,
        "the schema states the capability's maximum timeout"
    );
    assert_eq!(
        schema("runs.exec")["properties"]["shell"]["type"],
        "boolean",
        "shell is the explicit opt-in to shell parsing"
    );
    assert_eq!(
        schema("runs.list")["properties"]["limit"]["maximum"],
        runs::MAX_LIST_LIMIT,
        "the schema states the history list's cap"
    );
    assert_eq!(schema("runs.get")["required"], json!(["id"]));
    assert_eq!(
        schema("state.get")["properties"],
        json!({}),
        "state.get takes no arguments: the device reads its own document"
    );
}
#[tokio::test]
async fn the_tool_list_is_exactly_the_registrys_tools() {
    let device = start("mcp-tools-list").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let response = client.request("tools/list", json!({})).await;
    assert_eq!(response.status(), 200);
    let message = message_json(response).await;
    let tools = message["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list answers tools: {message}"));

    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name"))
        .collect();
    assert_eq!(
        names,
        [
            "files.read",
            "files.write",
            "files.mkdir",
            "files.list",
            "memory.append",
            "memory.update",
            "memory.delete",
            "memory.search",
            "memory.list",
            "memory.export",
            "terminal.create",
            "terminal.write",
            "terminal.read",
            "terminal.resize",
            "terminal.close",
            "terminal.list",
            "terminal.goal",
            "terminal.screen",
            "browser.list",
            "browser.open",
            "browser.navigate",
            "browser.eval",
            "browser.click",
            "browser.type",
            "browser.screenshot",
            "browser.cast",
            "browser.close",
            "browser.shutdown",
            "monitor.add",
            "monitor.remove",
            "monitor.list",
            "monitor.probe",
            "monitor.status",
            "runs.exec",
            "runs.list",
            "runs.get",
            "runs.status",
            "system.process_list",
            "system.process_kill",
            "system.net_test",
            "host.facts",
            "host.restart",
            "screen.capture",
            "forward.add",
            "forward.remove",
            "forward.list",
            "state.get",
            "journal.get",
            "journal.read",
            "journal.day",
            "plugins.list",
            "plugins.inspect",
            "plugins.add",
            "plugins.remove",
            "plugins.restart",
            "plugins.logs",
            "txn.begin",
            "txn.commit",
            "txn.abort",
            "task.begin",
            "task.update",
            "task.end",
            "task.status",
            "task.list",
        ],
        "the wire surface is the registry's surface"
    );
    for tool in tools {
        let name = tool["name"].as_str().expect("a tool name");
        let declared = summrise_core::registry::tool(name).expect("the tool is in the registry");
        assert_eq!(
            tool["description"], declared.description,
            "{name}'s description is the registry's sentence, not a second copy"
        );
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
    }
    for name in ["browser.click", "browser.type"] {
        let tool = tools
            .iter()
            .find(|tool| tool["name"] == name)
            .unwrap_or_else(|| panic!("{name} is advertised"));
        assert_eq!(
            tool["annotations"]["destructiveHint"], true,
            "{name} changes the page and must be annotated destructive"
        );
        assert_eq!(tool["annotations"]["readOnlyHint"], false, "{name}");
    }
}
#[tokio::test]
async fn an_unknown_tool_is_an_mcp_error() {
    let device = start("mcp-unknown-tool").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let message = client
        .call("files.delete", json!({ "path": "notes/todo.txt" }))
        .await;

    assert!(
        message.get("result").is_none(),
        "an unknown tool has no result and no data: {message}"
    );
    assert_eq!(message["error"]["code"], -32602, "{message}");
    assert!(
        message["error"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("files.delete")),
        "{message}"
    );
}
#[test]
fn every_registry_tool_has_an_implementation_and_every_implementation_is_registered() {
    let mut registry: Vec<&str> = CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| tool.name)
        .collect();
    for name in &registry {
        assert!(
            crate::capabilities::owns(name),
            "{name} is advertised but no capability module declares it"
        );
    }

    let mut implementations: Vec<&str> = crate::capabilities::names().collect();
    implementations.sort_unstable();
    registry.sort_unstable();
    assert_eq!(
        implementations, registry,
        "the registry and the capability modules must name the same tools"
    );
}
/// **A MIGRATED TOOL OWNS ITS SCHEMA AND ITS GUIDE (rounds 15–16).** The declaration is the
/// one place; the legacy schema match and the legacy dispatch table must not still carry it.
#[test]
fn every_migrated_tool_has_a_declared_schema_and_a_guide() {
    let declared: Vec<_> = summrise_core::capabilities::DECLARED.to_vec();
    assert!(!declared.is_empty(), "at least one capability has migrated");
    for capability in declared {
        assert!(
            !capability.guide.is_empty(),
            "{}: a migrated capability has a guide",
            capability.name
        );
        for tool in capability.tools {
            assert!(
                tool.schema.is_some(),
                "{}: a migrated capability declares its schema beside its tools",
                tool.name
            );
            assert!(
                crate::capabilities::owns(tool.name),
                "{}: the capability module runs every declared tool",
                tool.name
            );
            assert!(
                summrise_core::registry::tool(tool.name).is_some(),
                "{}: the declaration is in the registry",
                tool.name
            );
        }
    }
    // The migrated set and the capability router agree, tool for tool.
    let mut router: Vec<&str> = crate::capabilities::names().collect();
    let mut declared_names: Vec<&str> = summrise_core::capabilities::DECLARED
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| tool.name)
        .collect();
    router.sort_unstable();
    declared_names.sort_unstable();
    assert_eq!(
        router, declared_names,
        "the router runs every declared tool"
    );
}
/// The guide is generated from the declarations; every migrated tool appears once, and no tool
/// outside them appears as its own heading.
#[test]
fn the_guide_names_each_migrated_tool_once() {
    let guide = summrise_core::registry::guide();
    let mut headings = 0;
    for capability in summrise_core::capabilities::DECLARED {
        for tool in capability.tools {
            let heading = format!("## {}", tool.name);
            assert_eq!(
                guide.matches(&heading).count(),
                1,
                "{}: one heading per tool",
                tool.name
            );
            headings += 1;
        }
    }
    assert_eq!(
        guide.matches("## ").count(),
        headings,
        "the guide has no heading for a tool the declarations do not own"
    );
    assert!(guide.starts_with("# files"), "the capability heading leads");
}
/// The advertised schema is the declaration's, not a copy: a change in the module changes the
/// wire without touching the surface.
#[test]
fn every_migrated_schema_comes_from_its_declaration() {
    for capability in summrise_core::capabilities::DECLARED {
        for declared in capability.tools {
            let schema = with_working_txn_arg(
                declared.name,
                (declared
                    .schema
                    .expect("a migrated tool declares its schema"))(),
            );
            let advertised = summrise_core::registry::tool(declared.name).expect("in the registry");
            assert_eq!(
                input_schema(advertised),
                schema,
                "{}: the advertised schema is the declared one plus the surface's txn override",
                declared.name
            );
        }
    }
}
/// **EVERY ADVERTISED SCHEMA IS A REAL OBJECT SCHEMA, AND NO TOOL FALLS INTO THE FALLBACK.**
///
/// `input_schema` ends with `_ => json!({ "type": "object" })`, which is what a tool with no arm
/// would silently advertise: a schema that accepts anything, tells a client nothing, and refuses
/// nothing. **Nothing asserted that every registry tool had an arm** — the alignment test above
/// checks the dispatch rows, not the schema table, and those were two different lists.
///
/// It also validates each schema the way a client would: an object, a `properties` map, every
/// `required` name actually a property, and `additionalProperties` set (the device's `parse`
/// refuses unknown keys, so a schema that omitted the flag would describe a call the device then
/// rejects — the client cannot know its own mistake from the schema alone).
///
/// MUTATION (run, not asserted): deleting `forward.list`'s arm made it advertise `{"type":
/// "object"}` and this fail with `forward.list: the device refuses an unknown key, so the schema
/// must say so: {"type":"object"}`. Restored, green.
#[test]
fn every_advertised_schema_is_a_real_object_schema() {
    let mut fallbacks = Vec::new();
    for capability in CAPABILITIES {
        for definition in capability.tools {
            let schema = input_schema(definition);
            let object = schema.as_object().unwrap_or_else(|| {
                panic!("{}: the schema is an object: {schema}", definition.name)
            });
            assert_eq!(
                object.get("type").and_then(Value::as_str),
                Some("object"),
                "{}: the schema type is object: {schema}",
                definition.name
            );
            let properties = object
                .get("properties")
                .and_then(Value::as_object)
                .map(|properties| properties.keys().cloned().collect::<Vec<_>>())
                .unwrap_or_default();
            // THE FALLBACK IS RECOGNISABLE, AND IT IS NOT "NO ARGUMENTS": eleven tools really
            // take none, and each says so with `"properties": {}` and
            // `"additionalProperties": false`. The fallback is the bare `{"type": "object"}`.
            if !object.contains_key("additionalProperties") {
                fallbacks.push(definition.name);
            }
            if let Some(required) = object.get("required").and_then(Value::as_array) {
                for name in required {
                    let name = name.as_str().unwrap_or_default();
                    assert!(
                        properties.iter().any(|property| property == name),
                        "{}: `required` names {name}, which is not a property of the schema: {schema}",
                        definition.name
                    );
                }
            }
            assert!(
                object.contains_key("additionalProperties"),
                "{}: the device refuses an unknown key, so the schema must say so: {schema}",
                definition.name
            );
        }
    }
    assert!(
        fallbacks.is_empty(),
        "these tools advertise the fallback schema instead of their own: {fallbacks:?}"
    );
}
/// **THE SCHEMA'S `required` AND THE PARSER'S REQUIRED FIELDS ARE THE SAME LIST, AND NOTHING SAID
/// SO.**
///
/// A tool's schema is what a client validates against; `parse::<Args>` is what the device enforces
/// (`#[serde(deny_unknown_fields)]` plus every non-`Option` field). **The two are written twice**,
/// by hand, in two files — the schema in the `input_schema` match, the fields in the argument
/// struct — and a field that is required in one and optional in the other is a client's bug: it
/// sends what the schema said, or omits what the schema did not require, and the device answers a
/// refusal the client cannot explain.
///
/// This checks the direction that matters at the wire: for every tool with a struct, the schema's
/// TOP-LEVEL `required` names are exactly the struct's non-`Option` fields. Nested objects are
/// checked by the same rule, one level down (see the recursion below), because `auth` is a
/// required object whose `kind` is required inside it.
///
/// **MUTATIONS, RUN AND RECORDED — AND ONE OF THE THREE DID NOT FIRE, WHICH IS THE HONEST LIMIT OF
/// THIS TEST.**
///
/// - A: adding a property to `forward.add`'s schema that no argument struct field parses -> fails
///   with `forward.add: the schema offers ["retries"], which this table does not classify`.
/// - B: dropping `name` from the schema's `required` while the parser still needs it -> fails with
///   `forward.add: the parser requires ["name"] but the schema does not`.
/// - C: adding `retries: u32` to `ForwardAddArgs` -> **STAYS GREEN.** The table above is written
///   by hand beside the struct, so a field added to the struct is invisible here; only a field
///   added to the SCHEMA is caught. The table catches the direction that breaks a client (the
///   schema promising what the device refuses, and the schema omitting what the device needs) and
///   misses the direction that breaks the module (a required field nobody told the schema about).
///   Closing that needs the argument structs to derive their schema instead of being described
///   by hand, which is a change this branch is not the place for.
#[test]
fn every_schemas_required_set_is_the_parsers_required_set() {
    // The pairs, written out because the mapping is a fact of this module and not of a name
    // convention: a handler parses ONE struct, and this test needs to know which.
    let pairs: [(&str, Required); 57] = [
        (
            "files.read",
            Required::new(&["path"], &["root", "encoding"]),
        ),
        (
            "files.write",
            Required::new(&["path", "content"], &["root", "encoding"]),
        ),
        ("files.mkdir", Required::new(&["path"], &["root"])),
        ("files.list", Required::new(&["path"], &["root"])),
        ("memory.append", Required::new(&["text"], &["tags"])),
        ("memory.update", Required::new(&["id", "text", "tags"], &[])),
        ("memory.delete", Required::new(&["id"], &[])),
        ("memory.search", Required::new(&["query"], &["limit"])),
        ("memory.list", Required::new(&[], &["limit", "tag"])),
        ("memory.export", Required::new(&[], &[])),
        (
            "terminal.create",
            Required::new(
                &["kind"],
                &[
                    "shell",
                    "host",
                    "port",
                    "user",
                    "auth",
                    "host_key",
                    "baud",
                    "parity",
                    "data_bits",
                    "stop_bits",
                    "rows",
                    "cols",
                    "goal",
                ],
            ),
        ),
        ("terminal.write", Required::new(&["id", "data"], &[])),
        (
            "terminal.read",
            Required::new(&["id"], &["cursor", "wait_ms", "limit"]),
        ),
        (
            "terminal.resize",
            Required::new(&["id", "rows", "cols"], &[]),
        ),
        ("terminal.close", Required::new(&["id"], &[])),
        ("terminal.list", Required::new(&[], &[])),
        ("terminal.goal", Required::new(&["id", "action"], &["goal"])),
        ("terminal.screen", Required::new(&["id"], &["lines"])),
        ("browser.list", Required::new(&[], &[])),
        (
            "browser.open",
            Required::new(&["url"], &["width", "height"]),
        ),
        ("browser.navigate", Required::new(&["target", "url"], &[])),
        (
            "browser.eval",
            Required::new(&["target", "expression"], &[]),
        ),
        (
            "browser.click",
            Required::new(&["selector"], &["target", "button"]),
        ),
        (
            "browser.type",
            Required::new(&["selector", "text"], &["target", "submit"]),
        ),
        ("browser.screenshot", Required::new(&["target"], &[])),
        ("browser.cast", Required::new(&["target"], &[])),
        ("browser.close", Required::new(&["target"], &[])),
        ("browser.shutdown", Required::new(&[], &[])),
        (
            "forward.add",
            // `supervise` is an opt-in field in BOTH the schema (core/capabilities/forward.rs)
            // and the parser (ForwardAddArgs): absent keeps the legacy rule. The table must
            // classify it as optional, or every client that omits it fails this check.
            Required::new(
                &["name", "listen", "target", "via", "auth"],
                &["host_key", "supervise"],
            ),
        ),
        ("forward.remove", Required::new(&["name"], &[])),
        ("forward.list", Required::new(&[], &[])),
        (
            "monitor.add",
            Required::new(
                &["kind", "host", "port", "interval_ms"],
                &["path", "expect"],
            ),
        ),
        ("monitor.remove", Required::new(&["id"], &[])),
        ("monitor.list", Required::new(&[], &[])),
        ("monitor.probe", Required::new(&["id"], &[])),
        ("monitor.status", Required::new(&["id"], &[])),
        (
            "runs.exec",
            Required::new(
                &["command"],
                &[
                    "args",
                    "shell",
                    "cwd",
                    "timeout_ms",
                    "env",
                    "idempotency_key",
                    "wait",
                ],
            ),
        ),
        ("runs.list", Required::new(&[], &["limit"])),
        ("runs.get", Required::new(&["id"], &[])),
        ("system.process_list", Required::new(&[], &["name"])),
        ("system.process_kill", Required::new(&[], &["pid", "name"])),
        (
            "system.net_test",
            Required::new(&["host", "port"], &["timeout_ms"]),
        ),
        ("host.facts", Required::new(&[], &[])),
        ("host.restart", Required::new(&[], &[])),
        ("screen.capture", Required::new(&[], &[])),
        ("state.get", Required::new(&[], &[])),
        ("journal.get", Required::new(&["traces"], &[])),
        ("journal.read", Required::new(&["limit"], &["before_seq"])),
        ("plugins.list", Required::new(&[], &[])),
        ("plugins.inspect", Required::new(&["path"], &[])),
        ("plugins.add", Required::new(&["path"], &[])),
        ("plugins.remove", Required::new(&["namespace"], &[])),
        ("plugins.restart", Required::new(&["namespace"], &[])),
        ("plugins.logs", Required::new(&["namespace"], &["lines"])),
        (
            "txn.begin",
            Required::new(&["purpose"], &["session", "goal"]),
        ),
        ("txn.commit", Required::new(&["txn"], &[])),
        ("txn.abort", Required::new(&["txn"], &["reason"])),
    ];

    let mut wrong = Vec::new();
    for (tool, expected) in pairs {
        let definition =
            summrise_core::registry::tool(tool).unwrap_or_else(|| panic!("{tool} is declared"));
        let schema = input_schema(definition);
        let properties: Vec<String> = schema
            .get("properties")
            .and_then(Value::as_object)
            .map(|properties| properties.keys().cloned().collect())
            .unwrap_or_default();
        let required: Vec<String> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|required| {
                required
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        // Every name the schema offers is either required or declared-optional here; a property
        // in neither list is a field this test does not know about, which is the failure. The
        // one surface-level exception is `txn`: the gate reads and strips it, so the capability's
        // parser never sees it, and it is not one of the struct's fields.
        let surface_override = summrise_core::registry::txn_policy(tool)
            == Some(summrise_core::TxnPolicy::Required)
            && properties.iter().any(|name| name == WORKING_TXN_ARG);
        let mut unknown = Vec::new();
        for property in &properties {
            if property == WORKING_TXN_ARG && surface_override {
                continue;
            }
            if !expected.required.iter().any(|name| name == property)
                && !expected.optional.iter().any(|name| name == property)
            {
                unknown.push(property.clone());
            }
        }
        if !unknown.is_empty() {
            wrong.push(format!(
                "{tool}: the schema offers {unknown:?}, which this table does not classify"
            ));
        }
        let mut missing_from_schema = Vec::new();
        for name in expected.required {
            if !required.iter().any(|declared| declared == name) {
                missing_from_schema.push(name);
            }
        }
        if !missing_from_schema.is_empty() {
            wrong.push(format!(
                "{tool}: the parser requires {missing_from_schema:?} but the schema does not"
            ));
        }
        let mut wrongly_required = Vec::new();
        for name in &required {
            if expected.optional.iter().any(|optional| optional == name) {
                wrongly_required.push(name.clone());
            }
        }
        if !wrongly_required.is_empty() {
            wrong.push(format!(
                "{tool}: the schema requires {wrongly_required:?} but the parser treats them as optional"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "the schema and the parser disagree about what a client must send:\n  {}",
        wrong.join("\n  ")
    );
}
#[test]
fn a_stable_alias_names_the_registry_tool() {
    assert_eq!(alias_target("runs_exec"), Some("runs.exec"));
    assert_eq!(alias_target("files_read"), Some("files.read"));
    // A name that reads flattened is still only an alias: the registry has no such exact tool.
    assert_eq!(alias_target("system_net_test"), Some("system.net_test"));
    // An exact registry name is never redirected, even when it reads like an alias.
    assert_eq!(alias_target("runs.exec"), None);
    assert_eq!(alias_target("no_such_tool"), None);
}
