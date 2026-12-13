    use super::tools::catalogue_from_tools;
    use super::*;

    /// A parked call's wait follows the argument the client sent; everything else leaves the
    /// general bound in charge.
    #[test]
    fn a_parked_call_waits_for_its_own_bound_and_other_tools_do_not() {
        let call = |name: &str, arguments: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
        };

        // Absent timeout_ms: the device's default 60 s plus the grace.
        assert_eq!(
            call_wait(&call("runs.exec", json!({"command": "ver"}))),
            Some(Duration::from_secs(65))
        );
        // A requested timeout is honoured, so a 45 s run is not cut at 30 s.
        assert_eq!(
            call_wait(&call(
                "runs.exec",
                json!({"command": "ver", "timeout_ms": 45_000})
            )),
            Some(Duration::from_secs(50))
        );
        // A ten-minute run is NOT waited for end to end: the proxy in front of the console gives up
        // at about a hundred seconds, so the console answers first and the run is collected later.
        assert_eq!(
            call_wait(&call(
                "runs.exec",
                json!({"command": "ver", "timeout_ms": 86_400_000})
            )),
            Some(RUNS_MAX_PROXY_WAIT)
        );
        assert!(
            RUNS_MAX_PROXY_WAIT < Duration::from_secs(100),
            "the bound must sit under the proxy's ceiling"
        );
        // **A READ'S WAIT IS THE DEVICE'S WAIT.** A 1.5 s long poll is not cut at the console's
        // general 30 s bound, and a 30 s one (the device's cap) gets the grace that keeps the
        // console from racing the device's own deadline.
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 1_500})
            )),
            Some(Duration::from_millis(11_500))
        );
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 30_000})
            )),
            Some(Duration::from_secs(40))
        );
        // The device clamps a larger wait to 30 s, so the console's bound must not grow past it.
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 86_400_000})
            )),
            Some(Duration::from_secs(40))
        );
        // No wait (or a malformed one) is not a long poll: the general bound stays in charge.
        assert_eq!(
            call_wait(&call("terminal.read", json!({"id": "session-1"}))),
            None
        );
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 0})
            )),
            None
        );
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": "1000"})
            )),
            None
        );
        // Anything that is not a run or a read, or is malformed, leaves the general bound alone.
        assert_eq!(call_wait(&call("memory.list", json!({}))), None);
        assert_eq!(
            call_wait(&json!({"method": "initialize", "params": {}})),
            None
        );
        assert_eq!(
            call_wait(&json!({"method": "tools/call", "params": {"name": "runs.exec"}})),
            Some(Duration::from_secs(65))
        );
    }

    #[test]
    fn a_tool_call_is_recognized_only_for_tools_call() {
        let call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "files.read", "arguments": {} },
        });
        assert_eq!(requested_tool(&call), Ok(Some("files.read")));

        let other = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        assert_eq!(requested_tool(&other), Ok(None));

        let missing = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "arguments": {} },
        });
        assert_eq!(requested_tool(&missing), Err(()));

        let empty = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "" },
        });
        assert_eq!(requested_tool(&empty), Err(()));
    }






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
