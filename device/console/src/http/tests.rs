    use super::middleware::not_found;
    use super::tools::catalogue_from_tools;
    use super::transport::{age_sentence, LinkState};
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

    #[tokio::test]
    async fn tool_outcomes_pre_send_proof_is_explicit_and_unknown_outcomes_have_none() {
        for (error, expected) in [
            (RequestError::Offline, Some("not_sent")),
            (RequestError::Busy, Some("not_sent")),
            (RequestError::Disconnected, None),
            (RequestError::SendTimeout, None),
            (RequestError::ReplyTimeout, None),
        ] {
            let response = failure_for(error, LinkState::Reconnecting, 1_000).into_response();
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                body.get("delivery").and_then(Value::as_str),
                expected,
                "{body}"
            );
        }
    }

    #[test]
    fn transport_failures_map_to_the_status_contract() {
        let now = 1_000_000_000_000;
        let offline = failure_for(
            RequestError::Offline,
            LinkState::NotConnected {
                since_ms: Some(now - 5 * 3_600_000),
            },
            now,
        );
        assert_eq!(offline.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(offline.error.code, "device not connected");
        assert_eq!(offline.error.retry_after_ms, None);

        let reconnecting = failure_for(RequestError::Offline, LinkState::Reconnecting, now);
        assert_eq!(reconnecting.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(reconnecting.error.code, "device reconnecting");
        assert_eq!(reconnecting.error.retry_after_ms, Some(1_000));

        let disconnected = failure_for(RequestError::Disconnected, LinkState::Reconnecting, now);
        assert_eq!(disconnected.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(disconnected.error.retry_after_ms, None);

        let busy = failure_for(RequestError::Busy, LinkState::Reconnecting, now);
        assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(busy.error.code, "device busy");
        assert_eq!(busy.error.retry_after_ms, Some(250));

        let send_timeout = failure_for(RequestError::SendTimeout, LinkState::Reconnecting, now);
        assert_eq!(send_timeout.status(), StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(send_timeout.error.retry_after_ms, None);
    }

    #[test]
    fn only_retryable_failures_carry_a_retry_after_header() {
        let now = 1_000_000_000_000;
        for error in [RequestError::Offline, RequestError::Busy] {
            let response = failure_for(error, LinkState::Reconnecting, now).into_response();
            assert!(
                response.headers().contains_key(header::RETRY_AFTER),
                "a safe retry names its delay"
            );
        }
        for error in [
            RequestError::Disconnected,
            RequestError::SendTimeout,
            RequestError::ReplyTimeout,
        ] {
            let response = failure_for(error, LinkState::Reconnecting, now).into_response();
            assert!(
                !response.headers().contains_key(header::RETRY_AFTER),
                "an unknown or timed-out outcome must not invite a blind retry"
            );
        }
        // A long silence has no retry promise: the age is the answer, not a delay.
        let offline = failure_for(
            RequestError::Offline,
            LinkState::NotConnected {
                since_ms: Some(now - 5 * 3_600_000),
            },
            now,
        );
        assert!(!offline
            .into_response()
            .headers()
            .contains_key(header::RETRY_AFTER));
    }

    #[test]
    fn the_link_sentence_has_one_state_and_the_age_of_the_last_frame() {
        let now = 1_000_000_000_000;
        let reconnecting = LinkRefusal::from_state(LinkState::Reconnecting, now);
        assert_eq!(
            reconnecting.message,
            "this machine is reconnecting; try again in a moment"
        );
        assert_eq!(reconnecting.detail, "device reconnecting");

        let away = LinkRefusal::from_state(
            LinkState::NotConnected {
                since_ms: Some(now - ((5 * 60 + 21) * 60_000)),
            },
            now,
        );
        assert_eq!(
            away.message,
            "this machine is not connected since 5h 21m ago; connect it, then try again"
        );
        assert_eq!(away.detail, "device not connected");
        assert_eq!(away.retry_after_ms, None);

        let never = LinkRefusal::from_state(LinkState::NotConnected { since_ms: None }, now);
        assert_eq!(
            never.message,
            "this machine is not connected; the console has not heard from it since it started. \
             Connect it, then try again"
        );
    }

    #[test]
    fn an_age_is_written_in_the_fleet_units() {
        assert_eq!(age_sentence(15_000), "15s");
        assert_eq!(age_sentence(7 * 60_000), "7m");
        assert_eq!(age_sentence((60 + 49) * 60_000), "1h 49m");
        assert_eq!(age_sentence(2 * 3_600_000), "2h");
        assert_eq!(age_sentence((24 + 5) * 3_600_000), "1d 5h");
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

    // ---- CSRF-1 (L34 pack): origin gate, Secure cookie mode, sign-in origin check ----
    //
    // RED-first per the task pack: these tests name the production functions
    // (`csrf_origin_ok`, `parse_allowed_origins`, `parse_secure_cookie`,
    // `secure_cookie`) that the fix must provide. Env parsing is tested only
    // through the pure parsers; integration fixtures inject `allowed_origins`
    // / `secure_cookie` into `Inner` instead of mutating process env.

    fn csrf_verb(verb: &str) -> axum::http::Method {
        verb.parse().expect("a method")
    }

    fn csrf_map(entries: &[(&'static str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in entries {
            headers.insert(
                name.parse::<axum::http::HeaderName>()
                    .expect("a header name"),
                value.parse().expect("a header value"),
            );
        }
        headers
    }

    const CSRF_COOKIE: &str = "summrise_session=00";
    const CSRF_EVIL_ORIGIN: &str = "https://evil.example";
    const CSRF_GOOD_ORIGIN: &str = "https://console.test";

    /// G-U1/G-U2: safe methods always pass; the state-changing set is exactly
    /// POST/PUT/PATCH/DELETE even though PUT/PATCH have no route today.
    #[test]
    fn csrf_pure_safe_methods_pass_and_state_changing_set_is_closed() {
        for verb in ["GET", "HEAD", "OPTIONS", "TRACE"] {
            let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
            assert!(
                csrf_origin_ok(&csrf_verb(verb), &headers, false, None, false, false),
                "G-U1: {verb} is a safe method and must pass"
            );
        }
        for verb in ["PUT", "PATCH", "DELETE", "POST"] {
            let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
            assert!(
                !csrf_origin_ok(&csrf_verb(verb), &headers, false, None, false, false),
                "G-U2: {verb} with a foreign origin and a session cookie is refused"
            );
        }
    }

    /// G-U3/G-U4/G-U15/G-U18: no usable Origin for an ambient-credential write
    /// is a refusal, including the device-paradigm deviation D1 (a
    /// `Sec-Fetch-Site: same-origin` header does not rescue it) and the
    /// literal `null` origin.
    #[test]
    fn csrf_pure_missing_or_unusable_origin_is_refused() {
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("sec-fetch-site", "same-origin")]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U3/D1: cookie POST without Origin is refused even with Sec-Fetch-Site: same-origin"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "null")]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U4: the literal null origin never matches"
        );
        let mut headers = csrf_map(&[("cookie", CSRF_COOKIE)]);
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_bytes(&[0xff, 0xfe]).expect("raw bytes"),
        );
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U15: a non-UTF-8 Origin is refused"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE)]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U18: derivation without a Host header cannot match, so it refuses"
        );
    }

    /// G-U5/G-U6/G-U7/G-U16: comparison is whole-string, ASCII case-insensitive,
    /// trailing-slash tolerant, port-literal, and an env list replaces (never
    /// augments) host derivation.
    #[test]
    fn csrf_pure_origin_comparison_rules() {
        let allowed = [CSRF_GOOD_ORIGIN.to_owned()];
        let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "https://console.test/")]);
        assert!(
            csrf_origin_ok(
                &csrf_verb("POST"),
                &pass,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U5: a trailing slash on Origin is ignored"
        );
        let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "HTTPS://CONSOLE.TEST")]);
        assert!(
            csrf_origin_ok(
                &csrf_verb("POST"),
                &pass,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U6: comparison ignores ASCII case"
        );
        let ported = ["https://console.test:7738".to_owned()];
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_GOOD_ORIGIN)]);
        assert!(
            !csrf_origin_ok(
                &csrf_verb("POST"),
                &headers,
                false,
                Some(&ported),
                false,
                false
            ),
            "G-U7: ports compare literally; no default-port normalisation"
        );
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "console.test"),
            ("origin", "http://console.test"),
        ]);
        assert!(
            !csrf_origin_ok(
                &csrf_verb("POST"),
                &headers,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U16: the derived origin is not consulted when an env list is set"
        );
    }

    /// G-U8/G-U9/G-U10/G-U11: no ambient credential passes; a Bearer scheme
    /// (any case) exempts; a non-Bearer Authorization does not; a verified
    /// entry principal exempts (L2 Q5).
    #[test]
    fn csrf_pure_exemptions_and_no_ambient_pass() {
        let headers = csrf_map(&[]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U8: no cookie, no Access header, no proxy header: nothing to ride, gate passes"
        );
        for scheme in ["Bearer x", "bearer x", "BEARER x"] {
            let headers = csrf_map(&[
                ("cookie", CSRF_COOKIE),
                ("authorization", scheme),
                ("origin", CSRF_EVIL_ORIGIN),
            ]);
            assert!(
                csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
                "G-U9: {scheme} exempts even beside a cookie"
            );
        }
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("authorization", "Basic x"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U10: a non-Bearer Authorization does not exempt"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, true, None, false, false),
            "G-U11: a verified entry principal exempts (extension present)"
        );
    }

    /// G-U12/G-U13/G-U14 plus the trusted-proxy trigger: ambient detection is
    /// existence-only across every Cookie header and the Access/proxy headers,
    /// and only when the corresponding feature is configured.
    #[test]
    fn csrf_pure_ambient_triggers() {
        let headers = csrf_map(&[
            ("cf-access-jwt-assertion", "x"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, true, false),
            "G-U12: configured Access plus its header triggers the gate before any session exists"
        );
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U13: the same header with Access unconfigured is not ambient"
        );
        let headers = csrf_map(&[
            ("x-forwarded-user", "operator"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, true),
            "the proxy identity header triggers only when a trusted proxy is configured"
        );
        let mut headers = csrf_map(&[("origin", CSRF_EVIL_ORIGIN)]);
        headers.append("cookie", "unrelated=1".parse().expect("a header value"));
        headers.append(
            "cookie",
            "other=2; summrise_session=00"
                .parse()
                .expect("a header value"),
        );
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U14: the session cookie in a second Cookie header still triggers"
        );
    }

    /// G-U17: host derivation carries the port and the forwarded-proto signal.
    #[test]
    fn csrf_pure_host_derivation() {
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "h:8443"),
            ("x-forwarded-proto", "https"),
            ("origin", "https://h:8443"),
        ]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U17: derived https://h:8443 matches the Origin"
        );
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "h:8443"),
            ("origin", "https://h:8443"),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "without the https signal the derived scheme is http, so https Origin refuses"
        );
    }

    /// G-E1..G-E5: the allowed-origins env parser.
    #[test]
    fn csrf_allowed_origins_env_parsing() {
        assert_eq!(parse_allowed_origins(None).unwrap(), None, "G-E1");
        assert_eq!(
            parse_allowed_origins(Some(
                "  https://a.example , https://b.example:8443/ ".to_owned()
            ))
            .unwrap(),
            Some(vec![
                "https://a.example".to_owned(),
                "https://b.example:8443".to_owned()
            ]),
            "G-E2: trim each entry and strip the trailing slash"
        );
        for raw in ["", " , ", "   "] {
            assert_eq!(
                parse_allowed_origins(Some(raw.to_owned())).unwrap(),
                None,
                "G-E3: {raw:?} is unset semantics"
            );
        }
        let bare_host = parse_allowed_origins(Some("a.example".to_owned()));
        assert!(
            matches!(
                bare_host,
                Err(StartupError::EnvValue {
                    name: ALLOWED_ORIGINS_ENV,
                    ..
                })
            ),
            "G-E4: a bare host without scheme fails startup naming the env var: {bare_host:?}"
        );
        for raw in [
            "https://a.example/path",
            "https://a.example?x=1",
            "ftp://a.example",
            "https://",
        ] {
            assert!(
                matches!(
                    parse_allowed_origins(Some(raw.to_owned())),
                    Err(StartupError::EnvValue { .. })
                ),
                "G-E5: {raw} is not a bare scheme://authority origin"
            );
        }
    }

    /// G-SEC1: the Secure-cookie env parser is a closed three-state domain.
    #[test]
    fn csrf_secure_cookie_env_parsing() {
        assert_eq!(
            parse_secure_cookie(None).unwrap(),
            SecureCookieMode::Auto,
            "G-SEC1: unset is automatic"
        );
        assert_eq!(
            parse_secure_cookie(Some("1".to_owned())).unwrap(),
            SecureCookieMode::Always,
            "G-SEC1: 1 is always Secure"
        );
        assert_eq!(
            parse_secure_cookie(Some("0".to_owned())).unwrap(),
            SecureCookieMode::Never,
            "G-SEC1: 0 is the plaintext escape hatch"
        );
        assert!(
            matches!(
                parse_secure_cookie(Some("yes".to_owned())),
                Err(StartupError::EnvValue {
                    name: SECURE_COOKIE_ENV,
                    ..
                })
            ),
            "G-SEC1: any other value fails startup naming the env var"
        );
    }

    /// A console for the gate matrix: env-equivalent fields injected into
    /// `Inner` (never process env), both feature flags on, one live session.
    async fn csrf_console(
        allowed: Option<Vec<String>>,
        secure: SecureCookieMode,
    ) -> (Console, String) {
        let mut console = super::ops_http_tests::real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.allowed_origins = allowed;
            inner.secure_cookie = secure;
            inner.c1_assertions = true;
            inner.p3_principals = true;
        }
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        (console, format!("summrise_session={}", hex::encode(&token)))
    }

    #[derive(Clone, Copy, PartialEq)]
    enum CsrfCred {
        Cookie,
        None,
        Bearer,
    }

    /// The 32 write endpoints of the pack's D-COUNT enumeration (15 A + 8 B +
    /// 6 C + 3 D), as (method, path, credential shape).
    fn csrf_endpoints() -> Vec<(&'static str, String, CsrfCred)> {
        let id = "ab".repeat(32);
        let mid = "cd".repeat(32);
        let cookie = CsrfCred::Cookie;
        let mut table: Vec<(&'static str, String, CsrfCred)> = vec![
            // A: cookie-ambient with a JSON body (15)
            ("POST", format!("/fleet/{id}/name"), cookie),
            ("POST", format!("/fleet/{id}/connections"), cookie),
            ("POST", "/grants".to_owned(), cookie),
            ("POST", "/tokens".to_owned(), cookie),
            ("POST", "/workspace/policy".to_owned(), cookie),
            ("POST", "/workspace/grants".to_owned(), cookie),
            ("POST", "/workspace/services".to_owned(), cookie),
            ("POST", "/workspace/services/revoke".to_owned(), cookie),
            ("POST", "/workspace/shares".to_owned(), cookie),
            ("POST", "/workspace/shares/revoke".to_owned(), cookie),
            ("POST", "/workspace/mesh".to_owned(), cookie),
            ("POST", "/members/join-codes".to_owned(), cookie),
            ("POST", format!("/members/{mid}/role"), cookie),
            ("POST", "/mcp".to_owned(), cookie),
            ("POST", assertion::MINT_PATH.to_owned(), cookie),
            // B: cookie-ambient without a body (8)
            ("POST", "/logout".to_owned(), cookie),
            ("POST", "/enroll".to_owned(), cookie),
            ("POST", format!("/tokens/{id}/rotate"), cookie),
            ("POST", format!("/members/{mid}/remove"), cookie),
            ("DELETE", format!("/fleet/{id}"), cookie),
            ("DELETE", format!("/fleet/{id}/connections/conn1"), cookie),
            ("DELETE", format!("/tokens/{id}"), cookie),
            ("DELETE", "/workspace/mesh".to_owned(), cookie),
            // C: credential-shaped (6)
            ("POST", "/auth".to_owned(), cookie),
            ("POST", "/join".to_owned(), cookie),
            ("POST", "/devices".to_owned(), CsrfCred::None),
            ("POST", "/peer/resolve".to_owned(), cookie),
            ("POST", "/mcp/all".to_owned(), CsrfCred::Bearer),
            ("POST", format!("/mcp/{id}"), CsrfCred::Bearer),
            // D: ops (3)
            ("POST", "/ops/takeover".to_owned(), cookie),
            ("POST", "/ops/heartbeat".to_owned(), cookie),
            ("POST", "/ops/capability".to_owned(), cookie),
        ];
        table.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
        table
    }

    fn csrf_request(
        method: &str,
        path: &str,
        cred: CsrfCred,
        cookie: &str,
        origin: Option<&str>,
        body: &str,
    ) -> Request<Body> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        request = match cred {
            CsrfCred::Cookie => request.header(header::COOKIE, cookie),
            CsrfCred::Bearer => request.header(header::AUTHORIZATION, "Bearer invalid-token"),
            CsrfCred::None => request,
        };
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        request
            .body(Body::from(body.to_owned()))
            .expect("a request")
    }

    async fn csrf_status_error(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let body = body_json(response).await;
        (status, body)
    }

    /// G-A1: a foreign Origin on an ambient-credential write is refused by the
    /// gate on every one of the 32 endpoints (the no-cookie and Bearer rows
    /// reach their handlers instead, proving the refusal is the gate's).
    #[tokio::test]
    async fn csrf_gate_refuses_foreign_origin_on_every_write_endpoint() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let endpoints = csrf_endpoints();
        assert_eq!(endpoints.len(), 32, "D-COUNT: the route enumeration is 32");
        for (method, path, cred) in &endpoints {
            let request = csrf_request(method, path, *cred, &cookie, Some(CSRF_EVIL_ORIGIN), "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let (status, body) = csrf_status_error(response).await;
            if *cred == CsrfCred::Cookie {
                assert_eq!(
                    status,
                    StatusCode::FORBIDDEN,
                    "G-A1 {method} {path}: {body}"
                );
                assert_eq!(
                    body["error"],
                    json!("csrf_origin_refused"),
                    "G-A1 {method} {path}"
                );
            } else {
                assert_ne!(
                    body["error"],
                    json!("csrf_origin_refused"),
                    "G-A1 {method} {path} carries no ambient credential, so the gate must not refuse it: {body}"
                );
            }
        }
    }

    /// G-A2: the matching Origin reaches the handler on every endpoint; the
    /// answer is whatever the handler says, never the gate's code.
    #[tokio::test]
    async fn csrf_gate_passes_matching_origin_on_every_write_endpoint() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        for (method, path, cred) in csrf_endpoints() {
            let request = csrf_request(method, &path, cred, &cookie, Some(CSRF_GOOD_ORIGIN), "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let (_status, body) = csrf_status_error(response).await;
            assert_ne!(
                body["error"],
                json!("csrf_origin_refused"),
                "G-A2 {method} {path} must reach its handler: {body}"
            );
        }
    }

    /// G-A3: no Origin at all refuses every cookie-bearing write (D1), with
    /// the refusal carrying `Cache-Control: no-store` and no CORS grant.
    #[tokio::test]
    async fn csrf_gate_refuses_missing_origin_on_cookie_writes() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let mut checked = 0usize;
        for (method, path, cred) in csrf_endpoints() {
            if cred != CsrfCred::Cookie {
                continue;
            }
            checked += 1;
            let request = csrf_request(method, &path, cred, &cookie, None, "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let cache_control_missing_origin = response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let cors = response
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN);
            let (status, body) = csrf_status_error(response).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "G-A3 {method} {path}");
            assert_eq!(
                body["error"],
                json!("csrf_origin_refused"),
                "G-A3 {method} {path}"
            );
            assert_eq!(
                cache_control_missing_origin.as_deref(),
                Some("no-store"),
                "the gate refusal is no-store (it sits outside the no_store layer)"
            );
            assert!(!cors, "the gate never writes a CORS grant");
        }
        assert_eq!(checked, 29, "every cookie-cred row of the 32 was exercised");
    }

    /// The four side-effect proofs: a refused write executes no handler.
    #[tokio::test]
    async fn csrf_refused_writes_execute_no_handler() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let router = console.router();

        // POST /logout refused -> the session is still authenticated.
        let request = csrf_request(
            "POST",
            "/logout",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let request = Request::builder()
            .method("GET")
            .uri("/session")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("a request");
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            body_json(response).await["authenticated"],
            json!(true),
            "a refused cross-origin logout must not clear the session"
        );

        // Seed one token directly; refused rotate and delete leave it listed.
        let workspace_id = console.inner.workspace_id();
        let (meta, _secret) = lock(&console.inner.tokens)
            .create_for(
                crate::tokens::Draft {
                    name: "csrf-probe".to_owned(),
                    scope: crate::tokens::TokenScope::Device("ab".repeat(32)),
                    tools: vec!["files.read".to_owned()],
                    advertised_tools: std::collections::BTreeSet::new(),
                    allow_destructive: false,
                    expires_in_s: None,
                    grant_epoch: None,
                    role: None,
                },
                |_| true,
                1_000,
                &workspace_id,
            )
            .expect("the seed token mints");
        for (method, path) in [
            ("POST", format!("/tokens/{}/rotate", meta.id)),
            ("DELETE", format!("/tokens/{}", meta.id)),
        ] {
            let request = csrf_request(
                method,
                &path,
                CsrfCred::Cookie,
                &cookie,
                Some(CSRF_EVIL_ORIGIN),
                "",
            );
            let response = router.clone().oneshot(request).await.expect("answers");
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "G-A side-effect {method} {path}"
            );
            let listed = lock(&console.inner.tokens).list_for(&workspace_id);
            assert!(
                listed.iter().any(|token| token.id == meta.id),
                "the refused {method} {path} left the seed token in place"
            );
        }

        // POST /enroll refused -> no new outstanding code.
        let before = lock(&console.inner.codes).status(1_000).outstanding_codes;
        let request = csrf_request(
            "POST",
            "/enroll",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let after = lock(&console.inner.codes).status(1_000).outstanding_codes;
        assert_eq!(
            after, before,
            "a refused cross-origin enroll issues no code (state-count observable)"
        );
    }

    /// §5 observable change + the flag note: the gate precedes 405/404, so an
    /// unregistered method with a bad origin is the gate's 403, and the
    /// flag-off assertion route refuses by the gate before its absence shows.
    #[tokio::test]
    async fn csrf_gate_precedes_405_and_flag_off_404() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let request = csrf_request(
            "PUT",
            "/tokens",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "{}",
        );
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "PUT is in the gated set: {body}"
        );
        assert_eq!(body["error"], json!("csrf_origin_refused"));

        // Flag off is the real-console default; csrf_console turned it on, so
        // build the off case from a fresh console with only the session added.
        let mut off = super::ops_http_tests::real_console();
        {
            let inner = Arc::get_mut(&mut off.inner).expect("the test owns the console");
            inner.allowed_origins = Some(vec![CSRF_GOOD_ORIGIN.to_owned()]);
        }
        let (_session, token) = new_session(
            &off.inner,
            "token",
            &off.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let off_cookie = format!("summrise_session={}", hex::encode(&token));
        let request = csrf_request(
            "POST",
            assertion::MINT_PATH,
            CsrfCred::Cookie,
            &off_cookie,
            Some(CSRF_EVIL_ORIGIN),
            "{}",
        );
        let response = off.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "flag off + foreign origin: the gate refuses before the missing route: {body}"
        );
        assert_eq!(body["error"], json!("csrf_origin_refused"));
        let request = csrf_request(
            "POST",
            assertion::MINT_PATH,
            CsrfCred::Cookie,
            &off_cookie,
            Some(CSRF_GOOD_ORIGIN),
            "{}",
        );
        let response = off.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        // Measured, not assumed: with the flag off the path is unregistered, and
        // the merged page fallback answers its destination redirect (303 to
        // /#principal/assertion), not a JSON 404. The gate's part is only that
        // the request reached the router at all.
        assert_eq!(
            status,
            StatusCode::SEE_OTHER,
            "flag off + good origin reaches the router (page fallback redirect): {body}"
        );
        assert_ne!(body["error"], json!("csrf_origin_refused"));
    }

    /// G-B2/G-B4 (+ invalid-bearer shapes of G-B1/G-B3): Bearer API clients
    /// are never the gate's business. Valid-grant Bearer flows are covered by
    /// the pre-existing MCP/entry suites (G-SIGN7 / full-package run).
    #[tokio::test]
    async fn csrf_bearer_clients_pass_the_gate() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let bearer = format!("Bearer {}", hex::encode(&token));
        let token_body = json!({ "name": "bearer-probe", "tools": ["files.read"] }).to_string();

        // G-B2: session-token Bearer, no cookie, no Origin.
        let make_token_request = |bearer: &str, body: &str| {
            Request::builder()
                .method("POST")
                .uri("/tokens")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, bearer.to_owned())
                .body(Body::from(body.to_owned()))
                .expect("a request")
        };
        let mut request = make_token_request(&bearer, &token_body);
        let response = console
            .router()
            .oneshot(make_token_request(&bearer, &token_body))
            .await
            .expect("answers");
        let (_status, body) = csrf_status_error(response).await;
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-B2: {body}");

        // G-B4: Bearer and cookie together, foreign Origin: Bearer wins (step 3).
        request
            .headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        request
            .headers_mut()
            .insert(header::ORIGIN, CSRF_EVIL_ORIGIN.parse().unwrap());
        let response = console.router().oneshot(request).await.expect("answers");
        let (_status, body) = csrf_status_error(response).await;
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-B4: {body}");

        // G-B1/G-B3 shapes: the MCP doors with a Bearer and no Origin reach
        // their own authentication, never the gate.
        for path in ["/mcp/all".to_owned(), format!("/mcp/{}", "ab".repeat(32))] {
            let request = Request::builder()
                .method("POST")
                .uri(path.as_str())
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer invalid-token")
                .body(Body::from(
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string(),
                ))
                .expect("a request");
            let response = console.router().oneshot(request).await.expect("answers");
            let (_status, body) = csrf_status_error(response).await;
            assert_ne!(
                body["error"],
                json!("csrf_origin_refused"),
                "Bearer on {path} must not be gate-refused: {body}"
            );
        }
    }

    /// G-S1/G-S2/G-S3: safe methods are untouched, including the side-effect
    /// GET /next without a code (its source gate is the SIGN phase, below).
    #[tokio::test]
    async fn csrf_safe_methods_keep_todays_answers() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        // G-S1
        let request = Request::builder()
            .method("GET")
            .uri("/session")
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK, "G-S1");
        assert_eq!(
            body_json(response).await["authenticated"],
            json!(true),
            "G-S1"
        );
        // G-S2
        let request = Request::builder()
            .method("GET")
            .uri("/fleet")
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(
            response.status(),
            StatusCode::FORBIDDEN,
            "G-S2 reaches its handler"
        );
        // G-S3: /next without a code just redirects home, whatever the Origin.
        let request = Request::builder()
            .method("GET")
            .uri("/next")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(response.status(), StatusCode::FORBIDDEN, "G-S3");
        // OPTIONS is not state-changing: the router's own 405 stands.
        let request = csrf_request(
            "OPTIONS",
            "/tokens",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(
            response.status(),
            StatusCode::FORBIDDEN,
            "OPTIONS passes the gate to the router"
        );
    }

    /// G-SEC2..G-SEC6/G-SEC8 over the real `/auth` Set-Cookie, plus the
    /// G-SEC7 mirror pair (set and clear agree under identical headers).
    #[tokio::test]
    async fn csrf_secure_cookie_modes_over_auth() {
        async fn auth_set_cookie(
            mode: SecureCookieMode,
            host: &str,
            proto: Option<&str>,
        ) -> String {
            let (console, _cookie) = csrf_console(None, mode).await;
            let request = Request::builder()
                .method("POST")
                .uri("/auth")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::HOST, host)
                .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
                .expect("a request");
            let mut request = request;
            if let Some(proto) = proto {
                request
                    .headers_mut()
                    .insert("x-forwarded-proto", proto.parse().unwrap());
            }
            let response = console.router().oneshot(request).await.expect("answers");
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "the auth itself succeeds"
            );
            response
                .headers()
                .get(header::SET_COOKIE)
                .and_then(|value| value.to_str().ok())
                .expect("a session cookie")
                .to_owned()
        }
        let set = auth_set_cookie(SecureCookieMode::Auto, "console.example.com", None).await;
        assert!(set.contains("; Secure"), "G-SEC2 (RED on main): {set}");
        let set = auth_set_cookie(SecureCookieMode::Auto, "localhost:7738", None).await;
        assert!(
            !set.contains("; Secure"),
            "G-SEC3 loopback dev fallback: {set}"
        );
        let set = auth_set_cookie(SecureCookieMode::Auto, "127.0.0.1:7738", Some("https")).await;
        assert!(
            set.contains("; Secure"),
            "G-SEC4 loopback with https signal: {set}"
        );
        let set = auth_set_cookie(SecureCookieMode::Always, "localhost", None).await;
        assert!(set.contains("; Secure"), "G-SEC5: {set}");
        let set = auth_set_cookie(
            SecureCookieMode::Never,
            "console.example.com",
            Some("https"),
        )
        .await;
        assert!(!set.contains("; Secure"), "G-SEC6: {set}");
        let set = auth_set_cookie(SecureCookieMode::Auto, "nas.lan", None).await;
        assert!(
            set.contains("; Secure"),
            "G-SEC8: plaintext LAN hosts fail closed by design (operator sets env=0): {set}"
        );

        // G-SEC7: /auth set and /logout clear under the same headers agree.
        let (console, _unused) = csrf_console(
            Some(vec!["http://console.example.com".to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "console.example.com")
            .header(header::ORIGIN, "http://console.example.com")
            .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        let set_cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("set cookie")
            .to_owned();
        let token = body_json(response).await["token"]
            .as_str()
            .expect("the minted token")
            .to_owned();
        let request = Request::builder()
            .method("POST")
            .uri("/logout")
            .header(header::HOST, "console.example.com")
            .header(header::ORIGIN, "http://console.example.com")
            .header(header::COOKIE, format!("summrise_session={token}"))
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        let clear_cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("clear cookie")
            .to_owned();
        assert_eq!(
            set_cookie.contains("; Secure"),
            clear_cookie.contains("; Secure"),
            "G-SEC7 mirror pair: set={set_cookie} clear={clear_cookie}"
        );
        assert!(
            set_cookie.contains("; Secure"),
            "G-SEC7 pair is Secure here: {set_cookie}"
        );
    }

    /// G-SIGN1..G-SIGN4: credential-bearing sign-ins (no ambient cookie to
    /// trigger the gate) carry their own source check.
    #[tokio::test]
    async fn csrf_sign_in_handlers_refuse_cross_origin() {
        let (console, _cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let good_token = json!({ "token": "11".repeat(32) }).to_string();

        // G-SIGN1: foreign Origin on /auth mints nothing.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::from(good_token.clone()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert!(
            !response.headers().contains_key(header::SET_COOKIE),
            "G-SIGN1 mints no session"
        );
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN1");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN1");

        // G-SIGN2: no Origin but a cross-site fetch marker.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "cross-site")
            .body(Body::from(good_token.clone()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN2");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN2");

        // G-SIGN3: neither marker, wrong token: today's shape stands.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "token": "00".repeat(32) }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "G-SIGN3");
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-SIGN3");

        // G-SIGN4: foreign Origin on /join.
        let request = Request::builder()
            .method("POST")
            .uri("/join")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::from(json!({ "code": "whatever" }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN4");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN4");
    }

    /// G-SIGN5/G-SIGN6: a cross-site-framed /next refuses before spending the
    /// one-time code; the same code then redeems under a `none` navigation.
    #[tokio::test]
    async fn csrf_login_link_refuses_cross_site_without_spending() {
        let (console, _cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let code = "a".repeat(64);
        crate::store::write_login_code(
            &console.inner.data,
            &crate::store::LoginCode {
                code: code.clone(),
                expires_at_ms: 9_999,
            },
        )
        .expect("the login code is written");
        let next = |site: &str| {
            Request::builder()
                .method("GET")
                .uri(format!("/next?code={code}"))
                .header("sec-fetch-site", site.to_owned())
                .body(Body::empty())
                .expect("a request")
        };
        let response = console
            .router()
            .oneshot(next("cross-site"))
            .await
            .expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "G-SIGN5");
        // G-SIGN6: the code survived the refusal and redeems as a navigation.
        let response = console
            .router()
            .oneshot(next("none"))
            .await
            .expect("answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "G-SIGN6");
        assert!(
            response.headers().contains_key(header::SET_COOKIE),
            "G-SIGN6 sets the session cookie"
        );
    }
