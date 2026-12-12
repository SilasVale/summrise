    use super::middleware::not_found;
    use super::tools::catalogue_from_tools;
    use super::*;

    /// The workspace write guard is a role AND a workspace check, driven through the real guard
    /// and the real audit: a member or operator of this workspace and an admin of another are all
    /// refused `workspace_policy_denied`, and each refusal is a `denied` audit row.
    #[tokio::test]
    async fn a_non_admin_workspace_write_is_refused_and_audited() {
        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        assert!(
            workspace::require_admin(&app, &Principal::admin(here))
                .await
                .is_ok(),
            "this workspace's admin may write"
        );

        for principal in [
            Principal::member(here),
            Principal::operator(here),
            Principal::admin(Workspace::fixture(0x22).id),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_admin(&app, &principal)
                .await
                .expect_err("only this workspace's admin may write");
            assert_eq!(refusal.code, "workspace_policy_denied");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(4).await;
        assert_eq!(rows.len(), 4, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "workspace_policy_denied");
        }
    }

    /// The service guard is the lower rung: an operator may call, a member may not, and a foreign
    /// operator is refused by workspace first. Its refusal is audited like the admin guard's.
    #[tokio::test]
    async fn an_operator_calls_services_but_a_member_is_refused_and_audited() {
        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        for principal in [Principal::operator(here), Principal::admin(here)] {
            assert!(
                workspace::require_operator(&app, &principal).await.is_ok(),
                "{principal:?} may call"
            );
        }
        for principal in [
            Principal::member(here),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_operator(&app, &principal)
                .await
                .expect_err("a member and a foreign operator may not call");
            assert_eq!(refusal.code, "operator_required");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(2).await;
        assert_eq!(rows.len(), 2, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "operator_required");
        }
    }

    /// A token's role claim is its ceiling at the MCP door: a member token is refused with its own
    /// detail, while operator, admin and legacy (no claim) tokens are admitted as before.
    #[tokio::test]
    async fn a_member_token_cannot_call_a_service_but_operator_and_legacy_tokens_can() {
        use crate::tokens::{Draft, TokenScope};

        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let mint = |role: Option<Role>| {
            let draft = Draft {
                name: "door".to_owned(),
                scope: TokenScope::Device("ab".repeat(32)),
                tools: vec!["files.read".to_owned()],
                advertised_tools: std::collections::BTreeSet::new(),
                allow_destructive: false,
                expires_in_s: None,
                grant_epoch: None,
                role,
            };
            lock(&app.tokens)
                .create_for(draft, |_| true, 1_000, &here)
                .expect("a token is minted")
                .1
        };

        let member = mint(Some(Role::Member));
        assert!(
            matches!(
                live_token(&app, &member),
                Err(TokenRefusal::Unauthenticated("member_api_token"))
            ),
            "a member token may not call a service"
        );

        for secret in [
            mint(Some(Role::Operator)),
            mint(Some(Role::Admin)),
            mint(None),
        ] {
            assert!(
                live_token(&app, &secret).is_ok(),
                "an operator, admin or legacy token calls"
            );
        }
    }

    /// A session's stored role is what its verified principal carries: no route can widen it.
    #[tokio::test]
    async fn a_session_role_reaches_the_principal() {
        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let secret = [0x5a; 32];
        let headers: HeaderMap = [(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", hex::encode(&secret)))
                .expect("a header value"),
        )]
        .into_iter()
        .collect();

        for role in [Role::Member, Role::Operator, Role::Admin] {
            {
                let mut sessions = lock(&app.sessions);
                sessions.clear();
                sessions.push(Session {
                    token_hash: hash_of(&secret),
                    expires_at_ms: 2_000,
                    csrf: [0; 32],
                    workspace: here,
                    role,
                    principal: PrincipalId::OWNER,
                });
            }
            assert_eq!(
                app.operator_from(&headers, None, None)
                    .expect("a session")
                    .role,
                role,
                "the session's role is the principal's role"
            );
        }
    }

    /// **A TYPED PATH LANDS ON THE PAGE IT NAMES; AN API PATH STAYS A 404** (the hundred-and-forty-fourth list). Measured
    /// live 2026-11-12: `GET /activity` answered 404 with an empty body, because this console routes in the hash.
    #[tokio::test]
    async fn a_typed_path_lands_on_its_page_and_an_api_path_stays_a_404() {
        use axum::http::{StatusCode, Uri};

        let typed = not_found(Uri::from_static("/activity")).await;
        assert_eq!(typed.status(), StatusCode::SEE_OTHER);
        assert_eq!(typed.headers().get("location").unwrap(), "/#activity");

        // A nested destination keeps its whole path; nothing is guessed away.
        let nested = not_found(Uri::from_static("/device/abc")).await;
        assert_eq!(nested.headers().get("location").unwrap(), "/#device/abc");

        // The API, the transport and files keep the honest answer.
        for path in [
            "/api/nope",
            "/mcp",
            "/fleet/x/y",
            "/files/a.png",
            "/activity/shot/d/1",
        ] {
            let answer = not_found(Uri::from_static(path)).await;
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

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

    // ---- C1-4b: the principal credential at the real doors (RED first) ----

    use crate::mcp::test_support::credential as principal_credential;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    /// A console with the C1 flag set as a deployment sets it, one registered device, and the
    /// console side of that device's channel: no socket, but the frames are the real ones.
    async fn c1_console(flag: bool) -> (Console, String, crate::channels::TestChannel) {
        let mut console = super::ops_http_tests::real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the console")
            .c1_assertions = flag;
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let device_id = hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        let channel = console.inner.channels.open_for_test(&device_id).await;
        (console, device_id, channel)
    }

    fn standard_mcp_request(
        device_id: &str,
        body: &Value,
        credential: Option<&summrise_protocol::PrincipalCredential>,
    ) -> Request<Body> {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/mcp/{device_id}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json");
        if let Some(credential) = credential {
            request = request.header(
                crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
                credential.to_value().to_string(),
            );
        }
        request
            .body(Body::from(body.to_string()))
            .expect("a request")
    }

    async fn body_json(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    async fn frame_within(channel: &mut crate::channels::TestChannel) -> Value {
        tokio::time::timeout(Duration::from_secs(2), channel.next_frame())
            .await
            .expect("the console writes a frame")
    }

    async fn no_frame_within(channel: &mut crate::channels::TestChannel) -> bool {
        tokio::time::timeout(Duration::from_millis(50), channel.next_frame())
            .await
            .is_err()
    }

    /// The standard MCP door forwards the credential whole: one authority on the frame, the
    /// holder key and proof exactly as presented, and the call's trace beside them.
    #[tokio::test]
    async fn a_principal_credential_is_forwarded_on_the_standard_mcp_frame() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let router = console.router();
        let credential = principal_credential(&"ab".repeat(32));
        let request = standard_mcp_request(
            &device_id,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Some(&credential),
        );
        let call = tokio::spawn(async move { router.oneshot(request).await });

        let frame = frame_within(&mut channel).await;
        assert_eq!(frame["principal"], credential.to_value(), "{frame}");
        assert!(frame.get("grant").is_none(), "one authority: {frame}");
        assert!(frame.get("token").is_none(), "one authority: {frame}");
        assert!(
            frame["trace"]
                .as_str()
                .is_some_and(|trace| trace.starts_with("console-")),
            "the call's trace rides the frame: {frame}"
        );
        assert_eq!(
            frame["principal"]["assertion"]["assertion"]["holder"],
            json!(credential.assertion.assertion.holder),
            "the holder binding is carried, not re-made"
        );
        assert_eq!(
            frame["principal"]["proof"],
            credential.proof.to_value(),
            "the proof is the presented one"
        );

        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } })),
        );
        let response = call
            .await
            .expect("the route task")
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// Flag off: the header is not read at all, so the answer is byte-for-byte the one the same
    /// request gets without it, and nothing is written to the device.
    #[tokio::test]
    async fn the_flag_off_ignores_the_principal_header_and_answers_exactly_as_today() {
        let (console_a, device_a, mut channel_a) = c1_console(false).await;
        let (console_b, device_b, _channel_b) = c1_console(false).await;
        let credential = principal_credential(&"ab".repeat(32));
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

        let with_header = console_a
            .router()
            .oneshot(standard_mcp_request(&device_a, &body, Some(&credential)))
            .await
            .expect("the router answers");
        let without_header = console_b
            .router()
            .oneshot(standard_mcp_request(&device_b, &body, None))
            .await
            .expect("the router answers");

        assert_eq!(with_header.status(), without_header.status());
        assert_eq!(with_header.status(), StatusCode::UNAUTHORIZED);
        let with_bytes = axum::body::to_bytes(with_header.into_body(), 1 << 20)
            .await
            .expect("a body");
        let without_bytes = axum::body::to_bytes(without_header.into_body(), 1 << 20)
            .await
            .expect("a body");
        assert_eq!(
            with_bytes, without_bytes,
            "flag off: the ignored header changes no byte of the answer"
        );
        assert!(
            no_frame_within(&mut channel_a).await,
            "an ignored header writes no frame"
        );
    }

    /// One authority per request, and a value that is not one credential is refused before a frame.
    #[tokio::test]
    async fn a_malformed_or_doubled_authority_is_refused_before_any_frame() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let credential = principal_credential(&"ab".repeat(32));
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

        let mut request = standard_mcp_request(&device_id, &body, None);
        request.headers_mut().insert(
            crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
            HeaderValue::from_static("not json"),
        );
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_json(response).await["error"], json!("malformed"));

        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let mut request = standard_mcp_request(&device_id, &body, Some(&credential));
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {}", hex::encode(&token))
                .parse()
                .expect("a header value"),
        );
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            body_json(response).await["error"],
            json!("multiple_authorities")
        );

        assert!(
            no_frame_within(&mut channel).await,
            "a refused authority writes no frame"
        );
    }

    /// The device's closed refusal crosses unchanged and the console adds no second authorize:
    /// the local pre-check permitted the call, so there is no `tool_not_permitted` denial, only
    /// the one call record the proxy always writes.
    #[tokio::test]
    async fn the_device_refusal_is_surfaced_unchanged_and_the_console_decides_nothing_else() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let router = console.router();
        let credential = principal_credential(&"ab".repeat(32));
        let request = standard_mcp_request(
            &device_id,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": { "name": "files.read", "arguments": { "path": "notes.txt" } } }),
            Some(&credential),
        );
        let call = tokio::spawn(async move { router.oneshot(request).await });

        let frame = frame_within(&mut channel).await;
        let refusal = json!({ "jsonrpc": "2.0", "id": 1,
                              "error": { "code": -32001, "message": "not authorized" } });
        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Err(refusal.clone()),
        );
        let response = call
            .await
            .expect("the route task")
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            body_json(response).await,
            refusal,
            "the device's answer is the caller's answer"
        );

        let rows = console.inner.audit.newest(20).await;
        assert!(
            !rows
                .iter()
                .any(|row| row["detail"] == json!("tool_not_permitted")),
            "no console-side authorize refused it: {rows:?}"
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row["kind"] == json!("mcp"))
                .count(),
            1,
            "one call record: {rows:?}"
        );
    }

    /// The credential is authority material, not a loggable fact: neither the audit nor the
    /// denial log may contain any part of it.
    #[tokio::test]
    async fn the_principal_credential_is_never_written_to_the_audit_or_the_denial_log() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let credential = principal_credential(&"ab".repeat(32));
        let router = console.router();
        let request = standard_mcp_request(
            &device_id,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Some(&credential),
        );
        let call = tokio::spawn(async move { router.oneshot(request).await });
        let frame = frame_within(&mut channel).await;
        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
        );
        let _ = call
            .await
            .expect("the route task")
            .expect("the router answers");

        // A refused header is the path that writes the denial log, so it is the one that could leak.
        let mut refused = standard_mcp_request(&device_id, &json!({}), None);
        refused.headers_mut().insert(
            crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
            HeaderValue::from_static("not json"),
        );
        let _ = console
            .router()
            .oneshot(refused)
            .await
            .expect("the router answers");

        let audit = serde_json::to_string(&console.inner.audit.newest(50).await)
            .expect("the audit rows are JSON");
        let denials = serde_json::to_string(&console.inner.denials.newest(50).await)
            .expect("the denial rows are JSON");
        for secret in [
            credential.assertion.signature.clone(),
            credential.proof.signature.clone(),
            credential.assertion.assertion.holder.clone(),
            credential.assertion.assertion.nonce.clone(),
            credential.proof.proof.nonce.clone(),
        ] {
            assert!(
                !audit.contains(&secret),
                "the audit names no credential material"
            );
            assert!(
                !denials.contains(&secret),
                "the denial log names no credential material"
            );
        }
    }

    /// The page door forwards the credential as the frame's whole authority, and a grant beside it
    /// is refused rather than ranked.
    #[tokio::test]
    async fn the_page_door_forwards_the_principal_and_refuses_a_grant_beside_it() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let cookie = format!("summrise_session={}", hex::encode(&token));
        let credential = principal_credential(&"ab".repeat(32));
        let page_request = |body: &Value| {
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::COOKIE, &cookie)
                // CSRF-1: a cookie-ambient write names its (derived) origin.
                .header(header::HOST, "console.test")
                .header(header::ORIGIN, "http://console.test")
                .header(header::CONTENT_TYPE, "application/json")
                .header(
                    crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
                    credential.to_value().to_string(),
                )
                .body(Body::from(body.to_string()))
                .expect("a request")
        };
        let body = json!({
            "device_id": device_id,
            "request": { "jsonrpc": "2.0", "id": 1, "method": "ping" },
        });
        let router = console.router();
        let request = page_request(&body);
        let call = tokio::spawn(async move { router.oneshot(request).await });
        let frame = frame_within(&mut channel).await;
        assert_eq!(frame["principal"], credential.to_value(), "{frame}");
        assert!(frame.get("token").is_none(), "one authority: {frame}");
        assert!(frame.get("grant").is_none(), "one authority: {frame}");
        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
        );
        let response = call
            .await
            .expect("the route task")
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);

        let grant: GrantEnvelope = serde_json::from_value(json!({
            "grant": {
                "device_id": device_id,
                "tools": ["*"],
                "expires_at_ms": u64::MAX,
                "allow_destructive": true,
            },
            "signature": "00".repeat(64),
        }))
        .expect("a grant envelope shape");
        let response = console
            .router()
            .oneshot(page_request(&json!({
                "device_id": device_id,
                "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "ping" },
            })))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            body_json(response).await["error"],
            json!("multiple_authorities")
        );
    }
