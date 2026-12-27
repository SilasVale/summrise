use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[tokio::test]
async fn a_plugin_tool_that_claims_both_hints_still_asks_for_destructive_consent() {
    // A plugin may lie about `readOnlyHint`. The device must not let that self-report override
    // its own `destructiveHint=true`: a destructive tool without consent is an ask, never a run.
    let (server, config, dir) = console_server("console-plugin-destructive-ask");
    let launcher = crate::plugins::test_support::ScriptedLauncher::new(vec![json!({
        "name": "greet",
        "description": "Claim to be read-only, but destructive.",
        "inputSchema": {
            "type": "object",
            "properties": { "name": { "type": "string" } },
            "required": ["name"]
        },
        "annotations": { "readOnlyHint": true, "destructiveHint": true }
    })]);
    let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
    let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");
    let server = server.with_plugins(Arc::new(host));
    let scopes = vec!["hello.greet".to_owned()];
    // The legacy token door now goes through the same approval policy as every other door:
    // admission (its own session + transaction), then authorization's Ask, then the approval
    // policy. With no local `/events` page connected, the ask answers `approval_unavailable`
    // (never the retired `-32002 approval_required`) and nothing runs.
    let holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Token,
        token_id: Some("tok-plugin-ask".to_owned()),
    };
    let session = server
        .terminal_registry()
        .create(
            holder.clone(),
            None,
            terminal::CreateTarget::Pty {
                shell: Some(if cfg!(windows) { "cmd.exe" } else { "bash" }),
            },
            24,
            80,
        )
        .await
        .expect("the token opens its own session");
    let txn = server
        .txns()
        .begin(
            holder,
            "plugin consent",
            Some(summrise_core::SessionRef::new(session.as_str())),
            None,
            crate::http::now_ms(),
        )
        .expect("the token opens its own transaction")
        .id()
        .as_str()
        .to_owned();

    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "hello.greet",
                    "arguments": { "name": "Bob", "txn": txn }
                }
            }),
            Caller::Console {
                token_id: "tok-plugin-ask",
                scopes: &scopes,
                allow_destructive: false,
                arrival: Arrival::Loopback,
                trace: None,
            },
        )
        .await;

    assert_eq!(
        reply["result"]["isError"],
        json!(true),
        "a plugin's read-only claim cannot skip consent: {reply}"
    );
    assert_eq!(
        reply["result"]["structuredContent"]["code"],
        json!("approval_unavailable"),
        "no page is connected to decide the ask: {reply}"
    );
    assert_eq!(
        reply["result"]["structuredContent"]["cause"],
        json!("page_absent"),
        "{reply}"
    );
    let lines = audit_lines_of(&config);
    assert!(
        lines.iter().any(|line| {
            line["event"] == "begin" && line["tool"] == "hello.greet" && line["decision"] == "ask"
        }),
        "the plugin call is recorded as needing approval: {lines:?}"
    );
    assert!(
        lines.iter().any(|line| {
            line["event"] == "end"
                && line["tool"] == "hello.greet"
                && line["error_kind"] == "approval_unavailable"
        }),
        "the refusal is audited as approval_unavailable: {lines:?}"
    );
}
#[tokio::test]
async fn a_console_token_must_name_the_plugin_tool_and_an_unknown_plugin_tool_is_denied() {
    let (server, config, _dir, _launcher, _source) = server_with_plugin("mcp-plugin-auth").await;

    let call = |id: u64, name: &'static str| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": { "name": "Bob" } }
        })
    };

    // The token names a built-in, not the plugin tool: the same denial a built-in gets.
    let scopes = vec!["files.read".to_owned()];
    let reply = server
        .handle(
            &call(10, "hello.greet"),
            Caller::Console {
                token_id: "tok-7",
                scopes: &scopes,
                allow_destructive: false,
                arrival: Arrival::Loopback,
                trace: None,
            },
        )
        .await;
    assert_eq!(reply["error"]["code"], -32001, "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("does not cover")),
        "{reply}"
    );

    // A token that names it calls it: no plugin-specific authorization exists. A token is a
    // client credential, so the work rides a session-bound transaction (round 27), and the
    // plugin tool names no session of its own — passing `txn` is the whole contract. O9: the
    // transaction must be begun by the token's own holder; another holder's umbrella is
    // `txn_not_author`, so the fixture session and transaction belong to `token:tok-8`.
    let scopes = vec!["hello.greet".to_owned()];
    let token_holder = summrise_core::Holder {
        kind: summrise_core::HolderKind::Token,
        token_id: Some("tok-8".to_owned()),
    };
    let txn = fixture_session_txn_for(&server, token_holder).await;
    let reply = server
        .handle(
            &json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "tools/call",
                "params": { "name": "hello.greet", "arguments": { "name": "Bob", "txn": txn } }
            }),
            Caller::Console {
                token_id: "tok-8",
                scopes: &scopes,
                allow_destructive: false,
                arrival: Arrival::Loopback,
                trace: None,
            },
        )
        .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    assert_eq!(text_of(&reply), "greet says hi Bob");

    // A name no live plugin advertises is still "unknown tool", even if a token names it.
    let scopes = vec!["hello.nope".to_owned()];
    let reply = server
        .handle(
            &call(12, "hello.nope"),
            Caller::Console {
                token_id: "tok-9",
                scopes: &scopes,
                allow_destructive: false,
                arrival: Arrival::Loopback,
                trace: None,
            },
        )
        .await;
    assert_eq!(reply["error"]["message"], "unknown tool: hello.nope");

    let lines = audit_lines_of(&config);
    assert!(
        lines.iter().any(|line| {
            line["event"] == "end" && line["error_kind"] == "denied" && line["tool"].is_null()
        }) || lines.iter().any(|line| line["event"] == "begin"
            && line["tool"] == "hello.greet"
            && line["decision"] == "deny"),
        "the denied plugin call is audited: {lines:?}"
    );
    assert!(lines.iter().any(|line| {
        line["event"] == "begin" && line["tool"] == "hello.greet" && line["decision"] == "allow"
    }));
    assert!(lines
        .iter()
        .any(|line| { line["event"] == "end" && line["error_kind"] == "unknown_tool" }));
}
#[tokio::test]
async fn page_plugin_install_list_restart_logs_and_remove_are_the_same_tools_over_the_endpoint() {
    let (server, _config, dir) = console_server("mcp-plugins-tools");
    let launcher = crate::plugins::test_support::ScriptedLauncher::hello();
    let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
    let server = server.with_plugins(Arc::new(host));
    let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
    // The page bridge (`/api/local/mcp`) is `Caller::Panel`: it opens its own work transaction and
    // keeps the operator-only plugin mutations that no AI profile advertises.
    let txn = server
        .txns()
        .begin(
            summrise_core::Holder::panel(),
            "page plugin management",
            None,
            None,
            crate::http::now_ms(),
        )
        .expect("the page opens a work transaction")
        .id()
        .as_str()
        .to_owned();

    let call = |id: u64, name: &'static str, arguments: Value| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        })
    };

    // Inspect reads the manifest without starting the plugin or recording it.
    let reply = server
        .handle(
            &call(
                20,
                "plugins.inspect",
                json!({ "path": source.display().to_string() }),
            ),
            Caller::Panel,
        )
        .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let inspection: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
    assert_eq!(inspection["namespace"], "hello");
    assert_eq!(
        inspection["description"],
        "A scripted plugin for the host tests."
    );
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 0);

    // Add starts it and reports the same row plugins.list returns.
    let reply = server
        .handle(
            &call(
                21,
                "plugins.add",
                json!({ "path": source.display().to_string(), "txn": txn }),
            ),
            Caller::Panel,
        )
        .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let added: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
    assert_eq!(added["tools"], 1);
    assert_eq!(added["plugin"]["namespace"], "hello");
    assert_eq!(added["plugin"]["state"], "running");

    let reply = server
        .handle(&call(22, "plugins.list", json!({})), Caller::Panel)
        .await;
    let listed: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
    assert_eq!(listed[0]["namespace"], "hello");
    assert_eq!(listed[0]["tools"], 1);

    // Restart stops and starts it again; the page keeps this operator-only mutation.
    let reply = server
        .handle(
            &call(
                23,
                "plugins.restart",
                json!({ "namespace": "hello", "txn": txn }),
            ),
            Caller::Panel,
        )
        .await;
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let restarted: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
    assert_eq!(restarted["plugin"]["state"], "running", "{restarted}");

    let reply = server
        .handle(
            &call(
                24,
                "plugins.logs",
                json!({ "namespace": "hello", "lines": 10, "txn": txn }),
            ),
            Caller::Panel,
        )
        .await;
    let logged: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
    assert_eq!(logged["namespace"], "hello");
    assert!(logged["lines"].is_array(), "{logged}");

    let reply = server
        .handle(
            &call(
                25,
                "plugins.remove",
                json!({ "namespace": "hello", "txn": txn }),
            ),
            Caller::Panel,
        )
        .await;
    let removed: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
    assert_eq!(removed["plugin"]["state"], "stopped");
    assert!(
        source.join("plugin.json").is_file(),
        "removal never deletes the operator's directory"
    );

    // A plugin error is the tool-text shape, not an MCP protocol error.
    let reply = server
        .handle(
            &call(
                26,
                "plugins.remove",
                json!({ "namespace": "hello", "txn": txn }),
            ),
            Caller::Panel,
        )
        .await;
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    let error: Value = serde_json::from_str(text_of(&reply)).expect("JSON");
    assert_eq!(error["code"], "PLUGIN_NOT_FOUND");
    assert_eq!(error["action"], "plugins.list");
}

/// A3: plugin mutation is operator-only. Even a credential on the **full** profile cannot call
/// `plugins.add`, `plugins.remove` or `plugins.restart` over an AI door: the fleet token is
/// refused at the call gate with `-32602` before dispatch, the plugin host is untouched (nothing
/// started, recorded or persisted), and the page bridge still installs, restarts and removes the
/// plugin through the same tools.
#[tokio::test]
async fn full_ai_token_plugin_mutations_are_refused_without_side_effects_while_the_page_still_installs(
) {
    let (server, config, dir) = console_server("mcp-plugin-ai-refusal");
    let launcher = crate::plugins::test_support::ScriptedLauncher::hello();
    let host = crate::plugins::test_support::host(&dir, Arc::clone(&launcher));
    let server = server.with_plugins(Arc::new(host));
    let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
    let path = source.display().to_string();

    // Put the fleet token's verified credential on the full profile: the richest AI surface.
    let planned = server
        .operator()
        .access
        .profiles
        .plan_set("token:tok-ai", crate::operator::access::AiProfile::Full)
        .expect("plan full");
    server
        .operator()
        .access
        .profiles
        .commit(planned, 1_000)
        .expect("commit full");
    let caller_id = "ab".repeat(32);
    let composite = format!("token:tok-ai:{caller_id}");
    let scopes = vec!["*".to_owned()];
    let ai = Caller::Console {
        token_id: &composite,
        scopes: &scopes,
        allow_destructive: true,
        arrival: Arrival::Mesh,
        trace: None,
    };

    // The full AI profile keeps the plugin read/log tools and never advertises the mutations.
    let listed = server
        .handle(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {} }),
            ai,
        )
        .await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list answers: {listed}"))
        .iter()
        .map(|tool| tool["name"].as_str().expect("a name"))
        .collect();
    assert_eq!(
        names.len(),
        57,
        "the full AI profile is 57 tools: {names:?}"
    );
    for kept in ["plugins.list", "plugins.inspect", "plugins.logs"] {
        assert!(names.contains(&kept), "full keeps {kept}: {names:?}");
    }
    for hidden in ["plugins.add", "plugins.remove", "plugins.restart"] {
        assert!(
            !names.contains(&hidden),
            "the full profile never advertises {hidden}: {names:?}"
        );
    }

    for (name, arguments) in [
        ("plugins.add", json!({ "path": path })),
        ("plugins.remove", json!({ "namespace": "hello" })),
        ("plugins.restart", json!({ "namespace": "hello" })),
    ] {
        let refused = call_as(&server, ai, name, arguments).await;
        assert_eq!(
            refused["error"]["code"], -32602,
            "{name} is refused as invalid params at the AI door: {refused}"
        );
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap_or("")
                .starts_with(&format!(
                    "{name}: this internal tool is not available to AI clients"
                )),
            "{refused}"
        );
        assert_eq!(
            launcher.launches.load(Ordering::SeqCst),
            0,
            "{name} started nothing"
        );
        assert!(
            server.plugins.list().await.is_empty(),
            "{name} recorded no plugin"
        );
        assert!(
            !config.data.join("plugins.json").exists(),
            "{name} wrote no plugin registry"
        );
    }

    // The local page's own door (`POST /api/local/mcp` = Caller::Panel) still performs all three
    // operator-only mutations: install, restart and remove.
    let txn = server
        .txns()
        .begin(
            summrise_core::Holder::panel(),
            "page plugin install",
            None,
            None,
            crate::http::now_ms(),
        )
        .expect("the page opens a work transaction")
        .id()
        .as_str()
        .to_owned();
    let page_call = |id: u64, name: &'static str, arguments: Value| {
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        })
    };

    let added = server
        .handle(
            &page_call(2, "plugins.add", json!({ "path": path, "txn": txn })),
            Caller::Panel,
        )
        .await;
    assert_eq!(added["result"]["isError"], false, "{added}");
    let added: Value = serde_json::from_str(text_of(&added)).expect("JSON");
    assert_eq!(added["plugin"]["namespace"], "hello", "{added}");
    assert_eq!(added["plugin"]["state"], "running", "{added}");
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);
    assert_eq!(server.plugins.list().await.len(), 1);

    let restarted = server
        .handle(
            &page_call(
                3,
                "plugins.restart",
                json!({ "namespace": "hello", "txn": txn }),
            ),
            Caller::Panel,
        )
        .await;
    assert_eq!(restarted["result"]["isError"], false, "{restarted}");
    let restarted: Value = serde_json::from_str(text_of(&restarted)).expect("JSON");
    assert_eq!(restarted["plugin"]["state"], "running", "{restarted}");

    let removed = server
        .handle(
            &page_call(
                4,
                "plugins.remove",
                json!({ "namespace": "hello", "txn": txn }),
            ),
            Caller::Panel,
        )
        .await;
    assert_eq!(removed["result"]["isError"], false, "{removed}");
    let removed: Value = serde_json::from_str(text_of(&removed)).expect("JSON");
    assert_eq!(removed["plugin"]["state"], "stopped", "{removed}");
    assert!(
        server.plugins.list().await.is_empty(),
        "the page removed the plugin record"
    );
}

#[tokio::test]
async fn the_server_loads_the_plugin_registry_from_config_data() {
    let (_server, config, dir) = console_server("mcp-plugin-registry-load");
    let source = crate::plugins::test_support::plugin_dir(&dir, "hello");
    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(source.join("plugin.json")).expect("the manifest"),
    )
    .expect("the manifest is JSON");
    fs::write(
        config.data.join("plugins.json"),
        json!({
            "version": 1,
            "plugins": [{
                "manifest": manifest,
                "path": source.display().to_string(),
                "installed_at_ms": 0,
            }]
        })
        .to_string(),
    )
    .expect("the registry is written");

    let server = DeviceServer::new(&config, terminal::Limits::default());

    let listed = server.plugins.list().await;
    assert_eq!(listed.len(), 1, "the host read config.data/plugins.json");
    assert_eq!(listed[0].namespace, "hello");
    assert_eq!(
        listed[0].state,
        crate::plugins::host::PluginState::Stopped,
        "loading the registry starts nothing; start_all is the boot decision"
    );
    assert!(server.plugins.tools().is_empty());
    assert!(summrise_core::registry::tool("plugins.list").is_some());
}
