    use super::aggregate_resolution::{device_resolution_refusal, DeviceResolution};
    use super::mesh::{join_in_order, readiness_body, Readiness};
    use super::ops::{self, capability::Refusal};
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use std::os::unix::fs::PermissionsExt;
    use tower::ServiceExt;

    /// N4: the frame relay's device is a door argument. A bare id and `panel://<id>` name the
    /// same machine, resolved in this workspace once with the door's existing 404 / 503 answers.
    /// A plain GET is enough to observe the pre-upgrade decision.
    fn panel_door_console(device: Option<&str>) -> Console {
        let mut console = real_console_with_frames(Some("ws://127.0.0.1:7738/ops/frames"));
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.ops.mode = ops::OpsMode::Relay;
            // A registered test device's `last_seen` is the load moment (1_000 ms); a later clock
            // makes an absent channel honestly offline rather than merely reconnecting.
            inner.now = Arc::new(|| 200_000);
            inner.ops_frames = ops::frames::FeedRegistry::new(ops::frames::FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
                None,
                device.map(str::to_owned),
            ));
        }
        console
    }

    /// The same door, loaded from a data dir whose registry was edited externally: the registry
    /// rows are what a restart reads, so a foreign owner is seen only after this reload.
    fn panel_door_console_from(data: &std::path::Path, device: &str) -> Console {
        let config = Config {
            operator_token_file: data.join("operator.token"),
            grant_key_file: data.join("grant.key"),
            data: data.to_path_buf(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            ops_device_token_file: None,
            ops_frame_device: Some(device.to_owned()),
            version: "n4-test".to_owned(),
            entry_listener: false,
        };
        let mut console = Console::load_with_clock(&config, || 1_000).unwrap();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the console")
            .ops
            .mode = ops::OpsMode::Relay;
        console
    }

    fn panel_door_get(operator: &axum::http::HeaderValue) -> Request<Body> {
        Request::builder()
            .method("GET")
            .uri("/ops/frames")
            .header("authorization", operator.clone())
            .header("x-summrise-ops-capability", "ops:view:redacted")
            .body(Body::empty())
            .unwrap()
    }

    async fn panel_door_answer(
        router: Router,
        operator: &axum::http::HeaderValue,
    ) -> (StatusCode, Value) {
        let response = router.oneshot(panel_door_get(operator)).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    fn test_device_id() -> String {
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        crate::hex::encode(&key.verifying_key().to_bytes())
    }

    #[tokio::test]
    async fn a_panel_uri_device_resolves_at_the_frames_door() {
        let id = test_device_id();
        let console = panel_door_console(Some(&format!("panel://{id}")));
        lock(&console.inner.devices)
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(
            body["error"], "device not connected",
            "resolution passed authz"
        );
    }

    #[tokio::test]
    async fn an_unknown_panel_device_is_a_404() {
        let console = panel_door_console(Some(&format!("panel://{}", "cd".repeat(32))));
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    #[tokio::test]
    async fn an_offline_panel_device_keeps_the_existing_503() {
        let id = test_device_id();
        let console = panel_door_console(Some(&format!("panel://{id}")));
        lock(&console.inner.devices)
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("the registered device has no channel");
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["error"], "device not connected");
    }

    #[tokio::test]
    async fn a_foreign_workspace_panel_device_answers_exactly_like_an_unknown_one() {
        let id = test_device_id();
        let foreign = "f0".repeat(16);
        let console = panel_door_console(Some(&format!("panel://{id}")));
        lock(&console.inner.devices)
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("the foreign row is first held here, as an external edit would leave it");
        let path = console.inner.data.join("devices.json");
        let rows: Vec<Value> =
            serde_json::from_slice(&std::fs::read(&path).expect("the registry is readable"))
                .expect("the registry is JSON");
        let rows: Vec<Value> = rows
            .into_iter()
            .map(|mut row| {
                if row["id"] == json!(id) {
                    row["owner"] = json!(foreign);
                }
                row
            })
            .collect();
        std::fs::write(
            &path,
            serde_json::to_vec(&rows).expect("the registry serializes"),
        )
        .expect("the registry is writable");

        let foreign_console =
            panel_door_console_from(&console.inner.data, &format!("panel://{id}"));
        let router = foreign_console.router();
        let operator = session_bearer(&foreign_console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let unknown = panel_door_console(Some(&format!("panel://{id}")));
        let unknown_router = unknown.router();
        let (unknown_status, unknown_body) =
            panel_door_answer(unknown_router, &session_bearer(&unknown).await).await;
        assert_eq!(unknown_status, StatusCode::NOT_FOUND);
        assert_eq!(body, unknown_body, "the same answer, byte for byte");
        let rendered = body.to_string();
        assert!(
            !rendered.contains(&id),
            "the foreign id is not named: {rendered}"
        );
        assert!(
            !rendered.contains(&foreign),
            "its workspace is not named: {rendered}"
        );
    }

    #[tokio::test]
    async fn an_mcp_uri_at_the_frames_door_is_a_400_with_its_door() {
        let console = panel_door_console(Some("mcp://terminal"));
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            body["message"],
            "mcp:// addresses an MCP service; pass panel:// or a device id"
        );
    }

    /// A real console loaded from a throwaway data dir — no network, no edge, no env flag.
    pub(super) fn real_console() -> Console {
        real_console_with_frames(None)
    }

    /// The same console, with a frame upstream (and a grant-mode credential) configured, so the
    /// pre-upgrade frame checks are reachable.
    fn real_console_with_frames(upstream: Option<&str>) -> Console {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("m0-t4-router-{unique}"));
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join("operator.token");
        let key = dir.join("grant.key");
        for (path, secret) in [(&token, "11".repeat(32)), (&key, "22".repeat(32))] {
            std::fs::write(path, secret).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let config = Config {
            operator_token_file: token,
            grant_key_file: key,
            data: dir.clone(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: upstream.map(str::to_owned),
            ops_device_token_file: None,
            ops_frame_device: upstream.map(|_| "ab".repeat(32)),
            version: "m0-t4-test".to_owned(),
            entry_listener: false,
        };
        Console::load_with_clock(&config, || 1_000).unwrap()
    }

    fn route_table_router() -> Router {
        let mut router = Router::new();
        for route in ops::OPS_ROUTES {
            let handler: &'static str = route.handler;
            for method in route.methods {
                let method_router = match *method {
                    "GET" => axum::routing::get(move || async move { handler }),
                    "POST" => axum::routing::post(move || async move { handler }),
                    _ => unreachable!("the table only declares GET and POST"),
                };
                router = router.route(route.path, method_router);
            }
        }
        router
    }

    #[tokio::test]
    async fn every_declared_ops_route_registers_and_dispatches() {
        let router = route_table_router();
        let mut dispatched = Vec::new();
        for route in ops::OPS_ROUTES {
            for method in route.methods {
                let request = Request::builder()
                    .method(*method)
                    .uri(route.path)
                    .body(Body::empty())
                    .expect("a test request is buildable");
                let response = router
                    .clone()
                    .oneshot(request)
                    .await
                    .expect("the route is registered");
                assert_eq!(response.status(), StatusCode::OK, "{}", route.path);
                let bytes = axum::body::to_bytes(response.into_body(), 1024)
                    .await
                    .expect("the dispatch body is readable");
                assert_eq!(std::str::from_utf8(&bytes).unwrap(), route.handler);
                dispatched.push((*method, route.path));
            }
        }
        assert_eq!(dispatched.len(), 9, "one method per declared ops route");
    }

    #[test]
    fn off_flag_does_not_intercept_legacy_routes() {
        let viewer = ops::Viewer::default();
        for path in ["/events", "/audit", "/health", "/mcp", "/"] {
            assert!(
                !ops::is_ops_path(path),
                "{path} is not in the ops namespace"
            );
            assert!(
                ops::capability::authorize(&viewer, path, ops::OpsMode::Off, false).is_ok(),
                "the capability layer passes {path} through untouched"
            );
        }
        assert_eq!(
            ops::capability::authorize(&viewer, "/ops/query", ops::OpsMode::Off, false),
            Err(Refusal::Disabled)
        );
        assert!(
            ops::capability::authorize(&viewer, "/ops/health", ops::OpsMode::Off, false).is_ok()
        );
    }

    #[test]
    fn stubs_keep_route_semantics_without_frame_bytes() {
        for route in ops::OPS_ROUTES {
            if route.status.ends_with("stub") {
                assert!(
                    route.path.starts_with("/ops/frames") || route.path == "/ops/replay",
                    "only frame/replay doors are stubs: {}",
                    route.path
                );
            }
        }
    }

    /// A real, live operator session is the credential. A client-supplied capability header is
    /// never enough to authenticate an ops request.
    async fn session_bearer(console: &Console) -> HeaderValue {
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
    }

    /// The same bearer for a chosen role and workspace: the admin guard is a role AND a
    /// workspace check, so a test must be able to present each half.
    async fn session_bearer_as(
        console: &Console,
        role: Role,
        workspace: WorkspaceId,
    ) -> HeaderValue {
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &workspace,
            role,
            PrincipalId::OWNER,
        )
        .await;
        HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
    }

    /// Register one device through the real `/devices` door and return the answer body.
    async fn register_a_device(console: &Console, router: Router, seed: u8) -> Value {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let id = crate::hex::encode(key.verifying_key().as_bytes());
        let now = (console.inner.now)();
        let code = lock(&console.inner.codes)
            .issue_for(now, &console.inner.workspace_id())
            .expect("a code")
            .0;
        let message = format!("register\n{id}\n{code}\n{now}");
        let signature = crate::hex::encode(&key.sign(message.as_bytes()).to_bytes());
        let body = json!({
            "id": id,
            "public_key": id.clone(),
            "code": code,
            "ts_ms": now,
            "signature": signature,
        });
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/devices")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// The workspace record is the provisioning source: an admin writes it once, any operator
    /// reads it, a delete clears it, and every refusal is the audited workspace shape.
    #[tokio::test]
    async fn the_workspace_mesh_record_is_admin_written_read_and_cleared() {
        let console = real_console();
        let router = console.router();
        let admin = session_bearer(&console).await;
        let pin = summrise_mesh::Identity::generate().public_hex();
        let call = |method: &str, bearer: HeaderValue, body: Option<Value>| {
            let mut request = Request::builder()
                .method(method)
                .uri("/workspace/mesh")
                .header("authorization", bearer);
            if body.is_some() {
                request = request.header("content-type", "application/json");
            }
            request
                .body(match body {
                    Some(body) => Body::from(body.to_string()),
                    None => Body::empty(),
                })
                .unwrap()
        };
        let answer = |response: Response| async move {
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            (status, body)
        };

        // Anonymous callers are refused with 401, like every `OperatorSession` route.
        for method in ["GET", "POST", "DELETE"] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri("/workspace/mesh")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} anonymous: location={:?}",
                response.headers().get("location")
            );
        }

        // RED: without the route this is a 404, not a record.
        let response = router
            .clone()
            .oneshot(call(
                "POST",
                admin.clone(),
                Some(json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone()]})),
            ))
            .await
            .unwrap();
        let (status, body) = answer(response).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["configured"], json!(true));
        assert_eq!(body["broker"], json!("https://broker.example.test:8443"));
        assert_eq!(body["pins"], json!([pin]));

        let (status, body) = answer(
            router
                .clone()
                .oneshot(call("GET", admin.clone(), None))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["pins"], json!([pin]), "the record reads back");

        // The audit names the broker origin and the pin count, never the pin.
        let row = console
            .inner
            .audit
            .newest(1)
            .await
            .into_iter()
            .next()
            .expect("one audit row");
        assert_eq!(row["kind"], "workspace.mesh");
        let detail = row["detail"].as_str().expect("a detail");
        assert!(
            detail.contains("https://broker.example.test:8443"),
            "{detail}"
        );
        assert!(detail.contains("pins=1"), "{detail}");
        assert!(
            !detail.contains(&pin),
            "the pin never enters the audit: {detail}"
        );

        // A member reads but cannot write; an admin of another workspace is refused the same way.
        let member = session_bearer_as(&console, Role::Member, console.inner.workspace_id()).await;
        let (status, body) = answer(
            router
                .clone()
                .oneshot(call("GET", member.clone(), None))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "a member may read: {body}");
        let (status, body) = answer(
            router
                .clone()
                .oneshot(call(
                    "POST",
                    member,
                    Some(json!({"broker": "http://127.0.0.1:8080", "pins": []})),
                ))
                .await
                .unwrap(),
        )
        .await;
        let member_for_delete =
            session_bearer_as(&console, Role::Member, console.inner.workspace_id()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], json!("workspace_policy_denied"));
        // A member's delete is refused by the same guard (the extractor resolves the session to
        // this workspace, so the role is the half a route test can present).
        let (status, body) = answer(
            router
                .clone()
                .oneshot(call("DELETE", member_for_delete, None))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], json!("workspace_policy_denied"));

        // Validation is the mesh's one broker policy, applied to the record.
        for body in [
            json!({"broker": "https://broker.example.test:8443", "pins": []}),
            json!({"broker": "http://203.0.113.7:8080", "pins": []}),
            json!({"broker": "http://127.0.0.1:8080", "pins": [pin.clone()]}),
            json!({"broker": "https://broker.example.test:8443", "pins": ["zz"]}),
            json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone(), pin.clone()]}),
        ] {
            let (status, refused) = answer(
                router
                    .clone()
                    .oneshot(call("POST", admin.clone(), Some(body.clone())))
                    .await
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body} -> {refused}");
        }

        let (status, body) =
            answer(router.oneshot(call("DELETE", admin, None)).await.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["configured"], json!(false));
        assert_eq!(body["pins"], json!([]));
    }

    /// A registration into a workspace with a record delivers it; without one the member is
    /// absent, never null.
    #[tokio::test]
    async fn the_registration_answer_carries_the_workspace_mesh_record_when_set() {
        let console = real_console();
        let router = console.router();
        let answer = register_a_device(&console, router.clone(), 9).await;
        assert!(
            answer.get("mesh").is_none(),
            "an unset record is absent, not null: {answer}"
        );

        // The admin writes the record through the route under test, then a second device
        // registers: the answer is the workspace's record, not a per-device fact.
        let pin = summrise_mesh::Identity::generate().public_hex();
        let admin = session_bearer(&console).await;
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/workspace/mesh")
                    .header("authorization", admin)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone()]})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "the record is written before it can be delivered"
        );
        let answer = register_a_device(&console, router, 10).await;
        assert_eq!(
            answer["mesh"],
            json!({"broker": "https://broker.example.test:8443", "pins": [pin]}),
            "the workspace record is delivered"
        );
    }

    /// The rotation drill: a real TLS broker is restarted on the same origin with its next
    /// identity, and the pin set - not the broker's identity - decides who still connects.
    #[tokio::test]
    async fn a_two_pin_trust_carries_a_client_across_a_broker_identity_swap() {
        use summrise_mesh::{Broker, BrokerTrust, Identity, Rendezvous, RendezvousError};

        let current = Identity::generate();
        let next = Identity::generate();
        let (current_pin, next_pin) = (current.public_bytes(), next.public_bytes());
        let peer = Identity::generate();
        let dial = |trust: BrokerTrust| {
            Rendezvous::new(peer.clone(), Vec::new(), 30_000)
                .with_timeout(std::time::Duration::from_secs(5))
                .with_broker_trust(trust)
        };

        // 1. The broker serves its current identity on a loopback origin.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        let broker_url = format!("https://{address}");
        let serving = tokio::spawn(async move {
            Broker::new()
                .serve_tls(listener, current)
                .await
                .expect("the drill broker serves")
        });
        dial(BrokerTrust::pinned(vec![current_pin]))
            .register(&broker_url)
            .await
            .expect("the current identity is trusted");

        // 2. The identity swaps: the same origin now presents the next key.
        serving.abort();
        let _ = serving.await;
        let mut rebound = None;
        for _ in 0..50 {
            match tokio::net::TcpListener::bind(address).await {
                Ok(listener) => {
                    rebound = Some(listener);
                    break;
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
            }
        }
        let listener = rebound.expect("the origin is bindable again after the swap");
        tokio::spawn(async move {
            Broker::new()
                .serve_tls(listener, next)
                .await
                .expect("the drill broker serves")
        });

        // 3. A client that trusted [old, next] still connects; the old pin alone now refuses,
        //    and the new pin alone connects.
        dial(BrokerTrust::pinned(vec![current_pin, next_pin]))
            .register(&broker_url)
            .await
            .expect("the rotation pin carries the client across the swap");
        assert!(
            matches!(
                dial(BrokerTrust::pinned(vec![current_pin]))
                    .register(&broker_url)
                    .await,
                Err(RendezvousError::PinMismatch)
            ),
            "the old pin alone refuses the new identity"
        );
        dial(BrokerTrust::pinned(vec![next_pin]))
            .register(&broker_url)
            .await
            .expect("the new identity is trusted on its own");
    }

    /// `GET /mesh` reports the trust this console would dial with: the pins are public keys, so
    /// naming them is safe, and `pinned` is what tells an operator a TLS broker is configured.
    #[tokio::test]
    async fn the_mesh_status_reports_the_pins_it_trusts() {
        let mut console = real_console();
        let pin = summrise_mesh::Identity::generate().public_hex();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            // A loopback endpoint nothing listens on: the probe fails fast, and the test is about
            // what the view reports, not about a live broker.
            inner.mesh_broker = Some("https://127.0.0.1:1".to_owned());
            inner.mesh_broker_trust = summrise_mesh::BrokerTrust::from_hex(Some(&pin), None, false)
                .expect("the pin is a public key");
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let response = router
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/mesh")
                    .header("authorization", operator)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["broker"], json!("https://127.0.0.1:1"));
        assert_eq!(answer["pinned"], json!(true));
        assert_eq!(answer["pins"], json!([pin]));
    }

    /// Start a real broker on an ephemeral loopback port and return its origin.
    async fn start_test_broker() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("an ephemeral port binds");
        let address = listener.local_addr().expect("a bound address");
        tokio::spawn(async move {
            summrise_mesh::Broker::new()
                .serve(listener)
                .await
                .expect("the test broker serves");
        });
        format!("http://{address}")
    }

    /// Register `key`'s peer id at `broker`: registration alone is what readiness asks about.
    async fn register_test_peer(broker: &str, key: &SigningKey) {
        summrise_mesh::Rendezvous::new(
            summrise_mesh::Identity::from_private_bytes(key.to_bytes()),
            Vec::new(),
            30_000,
        )
        .register(broker)
        .await
        .expect("the test peer registers");
    }

    /// One operator GET, answered as `(status, JSON)`.
    async fn operator_get(console: &Console, uri: &str) -> (StatusCode, Value) {
        let router = console.router();
        let operator = session_bearer(console).await;
        let response = router
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(uri)
                    .header("authorization", operator)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    /// **THE MESH VIEW NAMES EVERY ENDPOINT AND NO PEER.** The console's mesh answer is addresses
    /// and booleans: the configured order is kept, each endpoint says whether it answered, and
    /// nothing from the broker's table (a peer id, a registration count) is copied into it.
    #[tokio::test]
    async fn the_console_mesh_status_shows_each_endpoint_and_no_peer_id() {
        let mut console = real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            // Two loopback ports nothing listens on: the view is about the endpoints, not a live
            // broker.
            inner.mesh_broker = Some("http://127.0.0.1:1,http://127.0.0.1:2".to_owned());
        }

        let (status, answer) = operator_get(&console, "/mesh").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["broker"], json!("http://127.0.0.1:1"));
        let brokers = answer["brokers"]
            .as_array()
            .expect("the endpoints are one array");
        assert_eq!(
            brokers.len(),
            2,
            "one member per configured endpoint: {answer}"
        );
        assert_eq!(brokers[0]["url"], json!("http://127.0.0.1:1"));
        assert_eq!(brokers[1]["url"], json!("http://127.0.0.1:2"));
        for broker in brokers {
            let object = broker.as_object().expect("an endpoint is an object");
            let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                ["reachable", "url"],
                "an address and a boolean: {broker}"
            );
            assert_eq!(
                broker["reachable"],
                json!(false),
                "nothing listens on that port: {broker}"
            );
        }
        assert!(
            !answer.to_string().contains("peer"),
            "the view names no peer: {answer}"
        );
    }

    /// **A LIVE BROKER IS REACHABLE ON THE `/mesh` HEALTH PROBE.** `/health` is liveness
    /// independent of the registration table: no peer is registered at this broker, and the
    /// live endpoint still answers `reachable:true` while the dead one before it does not.
    #[tokio::test]
    async fn the_console_mesh_status_reports_a_live_broker_as_reachable() {
        let broker = start_test_broker().await;
        let mut console = real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some(format!("http://127.0.0.1:1,{broker}"));
        }

        let (status, answer) = operator_get(&console, "/mesh").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["broker"], json!("http://127.0.0.1:1"));
        let brokers = answer["brokers"]
            .as_array()
            .expect("the endpoints are one array");
        assert_eq!(
            brokers.len(),
            2,
            "one member per configured endpoint: {answer}"
        );
        assert_eq!(brokers[0]["url"], json!("http://127.0.0.1:1"));
        assert_eq!(brokers[0]["reachable"], json!(false));
        assert_eq!(brokers[1]["url"], json!(broker));
        assert_eq!(brokers[1]["reachable"], json!(true));
        for broker in brokers {
            let object = broker.as_object().expect("an endpoint is an object");
            let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                ["reachable", "url"],
                "an address and a boolean: {broker}"
            );
        }
        assert!(
            !answer.to_string().contains("peer"),
            "the view names no peer: {answer}"
        );
    }

    /// **AN UNPARSEABLE CONFIGURATION IS NAMED, NOT EMPTIED.** A stored broker value the parser
    /// refuses (here an empty entry, set past startup validation on purpose) is refused whole
    /// on the mesh view: 502 naming the reason, never a silent `brokers:[]` under
    /// `configured:true`.
    #[tokio::test]
    async fn an_unparseable_mesh_broker_configuration_is_named_on_the_mesh_view() {
        let mut console = real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some("http://127.0.0.1:1,,http://127.0.0.1:2".to_owned());
        }

        let (status, answer) = operator_get(&console, "/mesh").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["error"], json!("invalid_broker_configuration"));
        let detail = answer["detail"]
            .as_str()
            .expect("the refusal names its reason");
        assert!(
            detail.contains("empty entry"),
            "the parse reason is kept: {answer}"
        );
        assert!(
            answer["broker"].is_null(),
            "no unvalidated broker: {answer}"
        );
        assert_eq!(answer["brokers"], json!([]));
    }

    /// **AN UNPARSEABLE CONFIGURATION IS NAMED ON READINESS TOO.** The same bad stored value
    /// refuses the readiness route with the same error and detail before any fan-out, and the
    /// device's presence answer does not move: a configuration error is not an offline device.
    #[tokio::test]
    async fn an_unparseable_mesh_broker_configuration_is_named_on_the_readiness_route() {
        let mut console = real_console();
        let workspace = console.inner.workspace_id();
        let key = SigningKey::from_bytes(&[0x63; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some("http://127.0.0.1:1,,http://127.0.0.1:2".to_owned());
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
            inner
                .channels
                .test_bring_online(&workspace, &device_id, &[])
                .await;
        }
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a frame just arrived: the device is present"
        );

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["error"], json!("invalid_broker_configuration"));
        let detail = answer["detail"]
            .as_str()
            .expect("the refusal names its reason");
        assert!(
            detail.contains("empty entry"),
            "the parse reason is kept: {answer}"
        );
        assert_eq!(answer["brokers"], json!([]));
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a configuration failure changes no presence answer: {answer}"
        );
    }

    /// **A PANICKED PROBE STILL ANSWERS ITS ENDPOINT, IN PLACE.** `join_in_order` fills a lost
    /// task's slot at its own index: the surviving answer keeps its position and the list is
    /// never shortened or renumbered.
    #[tokio::test]
    async fn a_panicked_mesh_probe_still_answers_its_endpoint_in_place() {
        let urls = vec!["a".to_owned(), "b".to_owned()];
        let mut probes: tokio::task::JoinSet<(usize, String)> = tokio::task::JoinSet::new();
        probes.spawn(async move { (1, "b".to_owned()) });
        probes.spawn(async move { panic!("the probe task is lost") });
        let answers = join_in_order(&urls, probes, |url| format!("{url}-missing")).await;
        assert_eq!(
            answers,
            vec!["a-missing".to_owned(), "b".to_owned()],
            "len 2, order kept, the panic filled at its own index"
        );
    }

    /// **A FAILED PROBE DOES NOT SHORTEN THE READINESS BROKERS.** The fill for a probe that did
    /// not complete is a named `broker_unreachable` member in place: beside a live registration
    /// the route still answers 200, and alone it is the 502 with one member per endpoint.
    #[tokio::test]
    async fn a_failed_mesh_probe_does_not_shorten_the_readiness_brokers() {
        let lost = || Readiness::Failed {
            kind: "broker_unreachable",
            detail: "the mesh broker probe did not complete".to_owned(),
        };
        let answers = vec![
            ("http://a".to_owned(), lost()),
            ("http://b".to_owned(), Readiness::Registered(Vec::new())),
        ];
        let (status, answer) = readiness_body(&answers);
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["reachable"], json!(true), "{answer}");
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
        assert_eq!(brokers[0]["error"], json!("broker_unreachable"));
        assert!(
            brokers[1].get("error").is_none(),
            "an answer is not an error: {answer}"
        );

        let answers = vec![
            ("http://a".to_owned(), lost()),
            ("http://b".to_owned(), lost()),
        ];
        let (status, answer) = readiness_body(&answers);
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
        assert_eq!(answer["error"], json!("broker_unreachable"));
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
    }

    /// **A BROKER OUTAGE IS NOT A DEVICE OUTAGE.** The readiness route failing is a fact about the
    /// broker hop; presence is the console channel's answer and does not move.
    #[tokio::test]
    async fn a_dead_broker_is_not_an_offline_device() {
        let mut console = real_console();
        let workspace = console.inner.workspace_id();
        let key = SigningKey::from_bytes(&[0x5d; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some("http://127.0.0.1:1".to_owned());
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
            inner
                .channels
                .test_bring_online(&workspace, &device_id, &[])
                .await;
        }
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a frame just arrived: the device is present"
        );

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(
            status,
            StatusCode::BAD_GATEWAY,
            "the broker is dead: {answer}"
        );
        assert_eq!(answer["error"], json!("broker_unreachable"));
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a broker failure changes no presence answer: {answer}"
        );
    }

    /// **ANY BROKER WITH THE REGISTRATION IS ENOUGH.** The readiness route asks every configured
    /// endpoint: a dead one is reported by name, and a registration at any live one answers yes.
    #[tokio::test]
    async fn the_readiness_route_is_reachable_if_any_broker_has_the_registration() {
        let broker = start_test_broker().await;
        let mut console = real_console();
        let key = SigningKey::from_bytes(&[0x5e; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        register_test_peer(&broker, &key).await;
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some(format!("http://127.0.0.1:1,{broker}"));
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
        }

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["reachable"], json!(true), "{answer}");
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
        assert_eq!(brokers[0]["reachable"], json!(false));
        assert_eq!(brokers[0]["error"], json!("broker_unreachable"));
        assert_eq!(brokers[1]["reachable"], json!(true));
        assert!(
            brokers[1].get("error").is_none(),
            "an answer is not an error"
        );
    }

    /// **A TIMEOUT IS NAMED PER ENDPOINT.** A broker that accepts the connection and never
    /// answers is a `broker_timeout` for that endpoint only; the other endpoint's registration
    /// still answers the route.
    #[tokio::test]
    async fn a_broker_that_times_out_is_reported_per_endpoint() {
        let hung = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("an ephemeral port binds");
        let hung_address = hung.local_addr().expect("a bound address");
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (socket, _) = hung.accept().await.expect("the listener accepts");
                held.push(socket);
            }
        });
        let broker = start_test_broker().await;
        let mut console = real_console();
        let key = SigningKey::from_bytes(&[0x5f; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        register_test_peer(&broker, &key).await;
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some(format!("http://{hung_address},{broker}"));
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
        }

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["reachable"], json!(true), "{answer}");
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers[0]["reachable"], json!(false));
        assert_eq!(brokers[0]["error"], json!("broker_timeout"));
        assert_eq!(brokers[1]["reachable"], json!(true));
    }

    /// The real `Console::router`, not a synthetic table: two devices share one ring, the snapshot
    /// for one device hands back that device's cursor, and resuming from it cannot cross streams.
    #[tokio::test]
    async fn real_router_resumes_only_the_requested_device() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            for seq in 1..=4 {
                for device in ["dev-a", "dev-b"] {
                    buffer.push(&json!({
                        "source":"device_journal","boot":"b1","device":device,"seq":seq,
                        "kind":"agent.step","ui_card":"agent_step","run":"r1","device_id":device,
                        "args":"srm_secret"
                    }));
                }
            }
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: String| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let open = router
            .clone()
            .oneshot(get("/ops/events?device=dev-a".to_owned()))
            .await
            .unwrap();
        assert_eq!(open.status(), StatusCode::OK);
        let open = body(open).await;
        assert!(open["snapshot"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["device"] == "dev-a"));
        let cursor = open["snapshot"]["cursor"].as_str().unwrap().to_owned();
        assert_eq!(
            cursor, "ops:device_journal:-:b1:dev-a:4",
            "no cross-device handback"
        );

        let resume = router
            .clone()
            .oneshot(get(format!("/ops/query?device=dev-a&after={cursor}")))
            .await
            .unwrap();
        assert_eq!(resume.status(), StatusCode::OK);
        let resume = body(resume).await;
        assert_eq!(resume["events"].as_array().unwrap().len(), 0);
        assert_eq!(resume["gaps"].as_array().unwrap().len(), 0);
        assert_eq!(resume["next"], cursor);
        assert_eq!(resume["events"].as_array().unwrap().len(), 0);

        // A stub still answers through the real router with 501, not a silent 200.
        let stub = router
            .clone()
            .oneshot(get("/ops/frames".to_owned()))
            .await
            .unwrap();
        assert_eq!(stub.status(), StatusCode::NOT_IMPLEMENTED);

        // The legacy SSE route keeps its own gate: 401 from the operator gate, never a capability
        // refusal from the ops-only layer.
        let legacy = router
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(legacy.status(), StatusCode::UNAUTHORIZED);
        let legacy = body(legacy).await;
        assert!(legacy
            .get("error")
            .is_none_or(|e| e.as_str() != Some("capability_refused")));
    }

    /// `/ops/replay` through the real router sits behind the same ops gate as query/events:
    /// anonymous is 401 before any slice logic runs, an operator session replays exactly the
    /// requested seq slice, and a reversed range is an explicit 400.
    #[tokio::test]
    async fn real_router_replays_a_seq_slice_behind_the_ops_gate() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            for seq in 1..=4 {
                buffer.push(&json!({
                    "source":"device_journal","boot":"b1","device":"dev-a","seq":seq,
                    "kind":"agent.step","args":"srm_secret"
                }));
            }
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: String| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let anonymous = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/replay?device=dev-a&from_seq=2&to_seq=3")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

        let replay = router
            .clone()
            .oneshot(get(
                "/ops/replay?device=dev-a&from_seq=2&to_seq=3".to_owned()
            ))
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::OK);
        let replay = body(replay).await;
        let seqs: Vec<u64> = replay["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, vec![2, 3]);
        assert_eq!(replay["count"], 2);
        assert_eq!(replay["last_cursor"], "ops:device_journal:-:b1:dev-a:3");
        assert_eq!(
            replay["frames"][0]["cursor"],
            "ops:device_journal:-:b1:dev-a:2"
        );

        let reversed = router
            .oneshot(get("/ops/replay?from_seq=3&to_seq=2".to_owned()))
            .await
            .unwrap();
        assert_eq!(reversed.status(), StatusCode::BAD_REQUEST);
        let reversed = body(reversed).await;
        assert_eq!(reversed["error"], "invalid_range");
    }

    /// `/ops/frames/pack` through the real router sits behind the same ops gate as query/replay:
    /// anonymous is 401 before any packing runs, an operator session packs exactly the requested
    /// seq slice as frames, and a reversed range is an explicit 400.
    #[tokio::test]
    async fn real_router_packs_a_seq_slice_behind_the_ops_gate() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            for seq in 1..=4 {
                buffer.push(&json!({
                    "source":"device_journal","boot":"b1","device":"dev-a","seq":seq,
                    "kind":"agent.step","args":"srm_secret"
                }));
            }
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: String| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let anonymous = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/frames/pack?device=dev-a&from_seq=2&to_seq=3")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

        let pack = router
            .clone()
            .oneshot(get(
                "/ops/frames/pack?device=dev-a&from_seq=2&to_seq=3".to_owned()
            ))
            .await
            .unwrap();
        assert_eq!(pack.status(), StatusCode::OK);
        let pack = body(pack).await;
        let seqs: Vec<u64> = pack["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(|frame| frame["event"]["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, vec![2, 3]);
        assert_eq!(pack["count"], 2);
        assert_eq!(pack["last_cursor"], "ops:device_journal:-:b1:dev-a:3");
        assert_eq!(
            pack["frames"][0]["cursor"],
            "ops:device_journal:-:b1:dev-a:2"
        );

        let reversed = router
            .oneshot(get("/ops/frames/pack?from_seq=3&to_seq=2".to_owned()))
            .await
            .unwrap();
        assert_eq!(reversed.status(), StatusCode::BAD_REQUEST);
        let reversed = body(reversed).await;
        assert_eq!(reversed["error"], "invalid_range");
    }

    /// Every ops door refuses a malformed input with one wire shape: a 400 JSON object carrying a
    /// named `error`. The exact body is the contract per door — a plain refusal is only the name,
    /// `invalid_range` is the one that echoes the bounds it rejected, and no serde detail leaks.
    /// A present body is never silently read as an absent one.
    #[tokio::test]
    async fn ops_error_bodies_share_one_wire_contract() {
        let mut console = real_console();
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            // Local enables every stream door; the takeover policy grants the action it gates.
            inner.ops.mode = ops::OpsMode::Local;
            inner.ops_policy.takeover = true;
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let request = |method: &str, uri: &str, payload: Option<&str>| {
            let builder = Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", operator.clone());
            match payload {
                Some(payload) => builder
                    .header("content-type", "application/json")
                    .body(Body::from(payload.to_owned()))
                    .unwrap(),
                None => builder.body(Body::empty()).unwrap(),
            }
        };

        for (method, uri, payload, expected) in [
            (
                "GET",
                "/ops/query?limit=abc",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/query?limit=-1",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/query?limit=1&limit=2",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/events?device=a&device=b",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/replay?from_seq=abc",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/replay?to_seq=-1",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/replay?limit=1.5",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/frames/pack?from_seq=abc",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/frames/pack?to_seq=-1",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/frames/pack?limit=1.5",
                None,
                json!({ "error": "invalid_query" }),
            ),
            (
                "GET",
                "/ops/replay?from_seq=3&to_seq=2",
                None,
                json!({ "error": "invalid_range", "from_seq": 3, "to_seq": 2 }),
            ),
            (
                "GET",
                "/ops/frames/pack?from_seq=3&to_seq=2",
                None,
                json!({ "error": "invalid_range", "from_seq": 3, "to_seq": 2 }),
            ),
            (
                "POST",
                "/ops/capability",
                Some("not-json"),
                json!({ "error": "invalid_body" }),
            ),
            (
                "POST",
                "/ops/heartbeat",
                Some("not-json"),
                json!({ "error": "invalid_body" }),
            ),
            (
                "POST",
                "/ops/takeover",
                Some("not-json"),
                json!({ "error": "invalid_body" }),
            ),
        ] {
            let response = router
                .clone()
                .oneshot(request(method, uri, payload))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{method} {uri}");
            assert_eq!(
                response
                    .headers()
                    .get("content-type")
                    .and_then(|value| value.to_str().ok()),
                Some("application/json"),
                "{method} {uri}"
            );
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                panic!("{method} {uri}: a JSON refusal, not axum's plain text")
            });
            assert!(
                body["error"]
                    .as_str()
                    .is_some_and(|error| !error.is_empty()),
                "{method} {uri}: the refusal is named"
            );
            assert_eq!(body, expected, "{method} {uri}: the exact contract body");
        }
    }

    /// The refusals before any handler runs share one shape too: an unauthenticated ops call is
    /// the bare `unauthorized`, and a signed-in operator without the server policy's grant is
    /// refused by name and told exactly which grant is missing.
    #[tokio::test]
    async fn ops_refusal_bodies_share_one_wire_contract() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        let router = console.router();
        let operator = session_bearer(&console).await;
        let request = |method: &str, uri: &str, auth: Option<HeaderValue>| {
            let builder = Request::builder().method(method).uri(uri);
            let builder = match auth {
                Some(auth) => builder.header("authorization", auth),
                None => builder,
            };
            builder.body(Body::empty()).unwrap()
        };
        let json_body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).expect("a refusal is JSON")
        };

        for (method, uri) in [
            ("GET", "/ops/query"),
            ("GET", "/ops/replay"),
            ("GET", "/ops/frames/pack"),
            ("POST", "/ops/heartbeat"),
        ] {
            let response = router
                .clone()
                .oneshot(request(method, uri, None))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{method} {uri}");
            assert_eq!(
                json_body(response).await,
                json!({ "error": "unauthorized" }),
                "{method} {uri}"
            );
        }

        // Takeover is an action: the policy default grants no operator the takeover door, and the
        // refusal names the exact grant instead of a generic forbidden.
        let response = router
            .oneshot(request("POST", "/ops/takeover", Some(operator)))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            json_body(response).await,
            json!({ "error": "capability_refused", "required": "ops:takeover" })
        );
    }

    /// The doors outside `/ops/*` keep their refusals on the wire too: the MCP transport names
    /// its door and asks for a bearer, and the page's own doors keep their shapes (the legacy
    /// stream is the bare JSON 401; a sign-in link the store does not accept is the page's
    /// plain-text sentence, because it is a browser navigation).
    #[tokio::test]
    async fn mcp_and_page_door_refusals_keep_their_wire_shape() {
        let console = real_console();
        let router = console.router();
        let answer = |response: Response| async move {
            let status = response.status();
            let challenge = response.headers().get("www-authenticate").cloned();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, challenge, String::from_utf8(bytes.to_vec()).unwrap())
        };

        // No bearer at the MCP transport: 401, the door and the wanted credential in the
        // sentence, and the HTTP challenge beside it.
        let (status, challenge, text) = answer(
            router
                .clone()
                .oneshot(mcp_request("/mcp/all", None, Some(peer())))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert!(challenge.is_some(), "a bearer door carries its challenge");
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["error"], "unauthorized");
        let message = body["message"].as_str().expect("the refusal says why");
        assert!(message.contains("/mcp/all"), "{message}");
        assert!(message.contains("bearer token"), "{message}");

        // A body the transport cannot read is refused by name before auth or parsing.
        let (status, _, text) = answer(
            router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/mcp/all")
                        .header("content-type", "text/plain")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({ "error": "unsupported_media_type" })
        );

        // A client that cannot accept JSON is refused by name too.
        let (status, _, text) = answer(
            router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/mcp/all")
                        .header("content-type", "application/json")
                        .header("accept", "text/event-stream")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_ACCEPTABLE);
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({ "error": "not_acceptable" })
        );

        // The page door's legacy stream is the bare JSON 401.
        let (status, _, text) = answer(
            router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/events")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({ "error": "unauthorized" })
        );

        // A sign-in link the store does not accept is the page's own sentence, not JSON.
        let (status, _, text) = answer(
            router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/next?code=not-a-code")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(text, "That sign-in link was not accepted.");

        // A cross-site fetch of that link is refused before the code is spent, as JSON.
        let (status, _, text) = answer(
            router
                .oneshot(
                    Request::builder()
                        .uri("/next?code=not-a-code")
                        .header("sec-fetch-site", "cross-site")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({ "error": "csrf_origin_refused" })
        );
    }

    /// The page's own JSON APIs keep one refusal shape too: the operator gate's 401, the named
    /// 400 of a bad audit window or limit, and the named 404 of a capture the store never held.
    #[tokio::test]
    async fn page_api_refusal_bodies_keep_their_wire_shape() {
        let console = real_console();
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: &str, auth: Option<HeaderValue>| {
            let builder = Request::builder().uri(uri);
            let builder = match auth {
                Some(auth) => builder.header("authorization", auth),
                None => builder,
            };
            builder.body(Body::empty()).unwrap()
        };
        let json_body = |response: Response| async move {
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).expect("a refusal is JSON"),
            )
        };

        // No session: the page API is behind the operator gate, and the refusal is the bare 401.
        for uri in ["/audit", "/audit/source", "/denials"] {
            let (status, body) =
                json_body(router.clone().oneshot(get(uri, None)).await.unwrap()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
            assert_eq!(body, json!({ "error": "unauthorized" }), "{uri}");
        }

        for (uri, expected) in [
            ("/audit?limit=abc", json!({ "error": "invalid_limit" })),
            ("/audit?from=1", json!({ "error": "invalid_range" })),
            ("/audit?from=abc&to=2", json!({ "error": "invalid_range" })),
            ("/audit?from=2&to=2", json!({ "error": "invalid_range" })),
            ("/audit/export", json!({ "error": "invalid_range" })),
            ("/denials?limit=abc", json!({ "error": "invalid_limit" })),
        ] {
            let (status, body) = json_body(
                router
                    .clone()
                    .oneshot(get(uri, Some(operator.clone())))
                    .await
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(body, expected, "{uri}");
        }

        // A capture id in the path is a guess, not a credential: an unknown machine is a named
        // 404, never a bare one and never a 500.
        let (status, body) = json_body(
            router
                .oneshot(get("/activity/shot/not-a-device/1", Some(operator)))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(body["error"], "unknown_device");
        assert!(body["message"].as_str().unwrap().contains("no machine"));
    }

    /// The journal and join doors parse their own query strings, so a malformed value is a named
    /// JSON 400 whose sentence names the knob, never axum's plain text and never a silent default.
    #[tokio::test]
    async fn journal_and_join_query_refusals_keep_their_wire_shape() {
        let console = real_console();
        let device = test_device_id();
        lock(&console.inner.devices)
            .register(&device, &device, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: &str, auth: Option<HeaderValue>| {
            let builder = Request::builder().uri(uri);
            let builder = match auth {
                Some(auth) => builder.header("authorization", auth),
                None => builder,
            };
            builder.body(Body::empty()).unwrap()
        };
        let json_body = |response: Response| async move {
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).expect("a refusal is JSON"),
            )
        };

        // No session: the page API is behind the operator gate.
        let (status, body) =
            json_body(router.clone().oneshot(get("/journal/read", None)).await.unwrap()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(body, json!({ "error": "unauthorized" }));

        for (uri, status, error, names) in [
            (
                "/journal/read".to_owned(),
                StatusCode::BAD_REQUEST,
                "device_required",
                "?device=",
            ),
            (
                "/journal/read?device=not-a-device".to_owned(),
                StatusCode::NOT_FOUND,
                "unknown_device",
                "Machines page",
            ),
            (
                format!("/journal/read?device={device}&limit=0"),
                StatusCode::BAD_REQUEST,
                "invalid_limit",
                "?limit=",
            ),
            (
                format!("/journal/read?device={device}&limit=abc"),
                StatusCode::BAD_REQUEST,
                "invalid_limit",
                "?limit=",
            ),
            (
                format!("/journal/read?device={device}&before=0"),
                StatusCode::BAD_REQUEST,
                "invalid_before",
                "?before=",
            ),
            (
                format!("/journal/day?device={device}"),
                StatusCode::BAD_REQUEST,
                "invalid_day_from",
                "?from=",
            ),
            (
                format!("/journal/day?device={device}&from=1"),
                StatusCode::BAD_REQUEST,
                "invalid_day_to",
                "?to=",
            ),
            (
                format!("/journal/day?device={device}&from=1&to=abc"),
                StatusCode::BAD_REQUEST,
                "invalid_day_to",
                "?to=",
            ),
            (
                format!("/audit/join?device={device}"),
                StatusCode::BAD_REQUEST,
                "invalid_traces",
                "?traces=",
            ),
            (
                format!("/audit/join?device={device}&traces=a,,b"),
                StatusCode::BAD_REQUEST,
                "invalid_traces",
                "empty entry",
            ),
        ] {
            let (actual_status, body) = json_body(
                router
                    .clone()
                    .oneshot(get(&uri, Some(operator.clone())))
                    .await
                    .unwrap(),
            )
            .await;
            assert_eq!(actual_status, status, "{uri}");
            assert_eq!(body["error"], error, "{uri}");
            let message = body["message"].as_str().unwrap_or_else(|| {
                panic!("{uri}: the refusal carries its sentence")
            });
            assert!(message.contains(names), "{uri}: {message}");
            let mut keys: Vec<&str> = body
                .as_object()
                .expect("the refusal is an object")
                .keys()
                .map(String::as_str)
                .collect();
            keys.sort_unstable();
            assert_eq!(keys, vec!["error", "message"], "{uri}");
        }
    }

    /// The `mode` query is a pre-upgrade decision: an unsupported value is a 400 that echoes it,
    /// and the only supported value falls through to the stub's 501 (this request upgrades
    /// nothing).
    #[tokio::test]
    async fn frames_mode_query_is_validated_before_the_upgrade() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: &str| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        for mode in ["poll", ""] {
            let response = router
                .clone()
                .oneshot(get(&format!("/ops/frames?mode={mode}")))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let value = body(response).await;
            assert_eq!(value["error"], "unsupported_mode");
            assert_eq!(value["mode"], mode);
        }
        let live = router.oneshot(get("/ops/frames?mode=live")).await.unwrap();
        assert_eq!(live.status(), StatusCode::NOT_IMPLEMENTED);
    }

    /// The target query is validated before the upgrade: the alphabet is a 400, a target other
    /// than the fixed one is a 409, and the fixed/absent ones fall through to the stub's 501.
    #[tokio::test]
    async fn frames_target_query_is_validated_before_the_upgrade() {
        let mut console =
            real_console_with_frames(Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1"));
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.ops.mode = ops::OpsMode::Relay;
            // Token mode has no configured device, so the target checks stay the only subject.
            inner.ops_frames = ops::frames::FeedRegistry::new(ops::frames::FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1".to_owned()),
                Some("server-token".to_owned()),
                None,
            ));
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: &str| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let invalid = router
            .clone()
            .oneshot(get("/ops/frames?target=a/b"))
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body(invalid).await["error"], "target_invalid");

        let fixed = router
            .clone()
            .oneshot(get("/ops/frames?target=cdp-2"))
            .await
            .unwrap();
        assert_eq!(fixed.status(), StatusCode::CONFLICT);
        assert_eq!(body(fixed).await["error"], "target_fixed");

        for uri in ["/ops/frames?target=cdp-1", "/ops/frames"] {
            let allowed = router.clone().oneshot(get(uri)).await.unwrap();
            assert_eq!(
                allowed.status(),
                StatusCode::NOT_IMPLEMENTED,
                "{uri} passes the target checks"
            );
        }
    }

    /// Flag off: an ops request is refused *after* authentication, and no legacy byte or route
    /// changes. An anonymous request gets 401, not the flag's 503 — auth precedes the flag.
    #[tokio::test]
    async fn flag_off_keeps_legacy_bytes_and_refuses_ops_after_auth() {
        let console = real_console(); // env flag is unset in the test process
        assert_eq!(console.inner.ops.mode, ops::OpsMode::Off);
        let router = console.router();
        let operator = session_bearer(&console).await;
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let anonymous = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/query")
                    .header("x-summrise-ops-capability", "ops:view:redacted")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body(anonymous).await["error"], "unauthorized");

        let authenticated = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/query")
                    .header("authorization", operator.clone())
                    .header("x-summrise-ops-capability", "ops:view:redacted")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authenticated.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body(authenticated).await["error"], "ops_disabled");

        let legacy_health = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(legacy_health.status(), StatusCode::OK);
        let legacy_events = router
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(legacy_events.status(), StatusCode::UNAUTHORIZED);
    }

    /// `/health` reports the staged cutover: the requested stage and the plane a call takes. With
    /// no route issuer in this build the plane is always the relay, whatever stage is requested.
    #[tokio::test]
    async fn health_reports_the_cutover_stage_and_the_plane_a_call_takes() {
        let console = real_console();
        let response = console
            .router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let features = &value["features"];
        let stage = features["cutover"].as_u64().expect("the stage is reported");
        assert!(stage <= 2, "0 legacy, 1 shadow, 2 cutover: {value}");
        assert_eq!(
            features["data_plane"],
            json!(0),
            "no route issuer means the relay: {value}"
        );
    }

    /// Local mounts the ops reads without relay, and the takeover door is authenticated,
    /// confirmed and audited before any receipt is returned.
    #[tokio::test]
    async fn local_mode_serves_ops_and_takeover_needs_auth_and_confirmation() {
        let mut console = real_console();
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            // Takeover is an action the server policy grants, not a header claim.
            inner.ops_policy.takeover = true;
        }
        // A takeover target is a device id, so the registry must know it. A real Ed25519 keypair
        // gives a self-certifying id; the channel token hash is irrelevant to this test.
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-a","seq":1,
                "kind":"agent.step","ui_card":"agent_step","device_id":"dev-a"
            }));
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let query = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/query?limit=5")
                    .header("authorization", operator.clone())
                    .header("x-summrise-ops-capability", "ops:view:redacted")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(query.status(), StatusCode::OK);
        let query = body(query).await;
        assert_eq!(query["events"].as_array().unwrap().len(), 1);
        assert_eq!(query["source_states"]["device"], "live");
        assert_eq!(query["source_states"]["relay"], "down");

        let takeover = |auth: bool, payload: &str| {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/ops/takeover")
                .header("x-summrise-ops-capability", "ops:takeover")
                .header("content-type", "application/json");
            if auth {
                builder = builder.header("authorization", operator.clone());
            }
            builder.body(Body::from(payload.to_owned())).unwrap()
        };
        let confirmed = format!(r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#);
        let unconfirmed_payload = format!(r#"{{"target":"{device_id}","lease_ms":30000}}"#);
        let anonymous = router
            .clone()
            .oneshot(takeover(false, &confirmed))
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body(anonymous).await["error"], "unauthorized");

        let unconfirmed = router
            .clone()
            .oneshot(takeover(true, &unconfirmed_payload))
            .await
            .unwrap();
        assert_eq!(unconfirmed.status(), StatusCode::FORBIDDEN);
        assert_eq!(body(unconfirmed).await["error"], "confirmation_required");

        let granted = router
            .clone()
            .oneshot(takeover(true, &confirmed))
            .await
            .unwrap();
        assert_eq!(granted.status(), StatusCode::OK);
        let granted = body(granted).await;
        assert_eq!(granted["receipt"]["recorded"]["kind"], "ops_takeover");
        assert_eq!(
            granted["receipt"]["recorded"]["device_id"].as_str(),
            Some(device_id.as_str())
        );
        assert_eq!(granted["device_ack"], "pending");

        // D8: a well-formed target that names no registered device is a 4xx refusal, never a 500.
        let unknown = router
            .clone()
            .oneshot(takeover(
                true,
                r#"{"target":"not-a-registered-device","lease_ms":30000,"confirm":true}"#,
            ))
            .await
            .unwrap();
        assert_eq!(
            unknown.status(),
            StatusCode::FORBIDDEN,
            "an unknown target is refused with a 4xx"
        );
        assert_eq!(body(unknown).await["error"], "invalid_takeover");
    }

    /// The header that used to *be* the capability is inert: with the policy off, a valid session
    /// plus `ops:takeover` is refused before the handler runs.
    #[tokio::test]
    async fn takeover_header_without_the_policy_is_refused() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Local;
        let router = console.router();
        let operator = session_bearer(&console).await;
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/ops/takeover")
                    .header("authorization", operator)
                    .header("x-summrise-ops-capability", "ops:takeover")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"target":"dev-a","lease_ms":30000,"confirm":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"], "capability_refused");
        // F-F: a refusal is an audit line too, and it carries the same principal actor.
        let audit = record_lines(&console, "audit");
        let denied = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_denied"))
            .expect("the refusal is audited");
        assert_eq!(denied["actor"], json!("session"));
    }

    /// The legacy headers are believed only from the peer `--trusted-proxy` names; the same header
    /// from anywhere else changes nothing.
    #[tokio::test]
    async fn ops_headers_are_believed_only_from_the_trusted_proxy() {
        let mut console = real_console();
        let trusted: IpAddr = "10.9.8.7".parse().unwrap();
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            inner.trusted_proxy = Some(trusted);
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let capability = |peer: Option<IpAddr>| {
            let mut request = Request::builder()
                .method("POST")
                .uri("/ops/capability")
                .header("authorization", operator.clone())
                .header("x-summrise-ops-viewer", "evil")
                .header("x-summrise-ops-capability", "ops:takeover ops:view")
                .body(Body::empty())
                .unwrap();
            if let Some(peer) = peer {
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from((peer, 4567))));
            }
            request
        };
        let json_body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let proxied = router
            .clone()
            .oneshot(capability(Some(trusted)))
            .await
            .unwrap();
        assert_eq!(proxied.status(), StatusCode::OK);
        let proxied = json_body(proxied).await;
        assert_eq!(proxied["viewer"], "evil");
        assert!(proxied["grants"]
            .as_array()
            .unwrap()
            .contains(&json!("ops:takeover")));

        let direct = router.oneshot(capability(None)).await.unwrap();
        assert_eq!(direct.status(), StatusCode::OK);
        let direct = json_body(direct).await;
        assert_eq!(direct["viewer"], "session");
        assert!(!direct["grants"]
            .as_array()
            .unwrap()
            .contains(&json!("ops:takeover")));
    }

    /// One of the console's records, oldest first: the read the integration tests make of
    /// `audit.db`, available here because the record crate is a regular dependency.
    fn record_lines(console: &Console, stem: &str) -> Vec<Value> {
        let path = console.inner.data.join(format!("{stem}.db"));
        if !path.exists() {
            return Vec::new();
        }
        let record =
            summrise_record::Record::open_file(&path, u64::MAX).expect("the console record opens");
        record
            .read_from(0)
            .expect("the record is readable")
            .iter()
            .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
            .collect()
    }

    /// The heartbeat is a host push, not an anonymous one: its Bearer must verify as a principal,
    /// the audit attributes the row to that principal, and the client's `trace` is not an identity.
    #[tokio::test]
    async fn heartbeat_requires_a_verified_principal_and_audits_the_derived_actor() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        let router = console.router();
        let operator = session_bearer(&console).await;
        let payload = r#"{"step":7,"host":"10.0.0.9","phase":"running","trace":"attacker-trace"}"#;

        let post = |auth: Option<HeaderValue>| {
            let mut request = Request::builder()
                .method("POST")
                .uri("/ops/heartbeat")
                .header("content-type", "application/json");
            if let Some(value) = auth {
                request = request.header("authorization", value);
            }
            request.body(Body::from(payload.to_owned())).unwrap()
        };

        let missing = router.clone().oneshot(post(None)).await.unwrap();
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
        let invalid = router
            .clone()
            .oneshot(post(Some(HeaderValue::from_static("Bearer not-a-token"))))
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);
        let accepted = router.oneshot(post(Some(operator))).await.unwrap();
        assert_eq!(accepted.status(), StatusCode::OK);

        let audit = record_lines(&console, "audit");
        let heartbeat = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_heartbeat"))
            .expect("the accepted heartbeat is audited");
        assert_eq!(heartbeat["actor"], json!("session"));
        assert!(
            heartbeat.get("trace").is_none(),
            "the client trace is not an identity: {heartbeat}"
        );
        assert!(
            !audit
                .iter()
                .any(|line| line["trace"] == json!("attacker-trace")),
            "an attacker trace never reaches the audit: {audit:?}"
        );
        let denials = record_lines(&console, "denials");
        assert_eq!(
            denials.len(),
            2,
            "each rejected credential is one denial line: {denials:?}"
        );
        assert!(denials.iter().all(|line| line["kind"] == json!("denied")));
    }

    /// F-F: every ops audit line attributes the action to the authenticated principal, in the
    /// bounded `Operator::label` vocabulary, and a header cannot choose that actor.
    #[tokio::test]
    async fn ops_audit_lines_attribute_the_authenticated_principal() {
        let mut console = real_console();
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            inner.ops_policy.takeover = true;
        }
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        let router = console.router();
        let operator = session_bearer(&console).await;

        let view = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/ops/query?limit=5")
                    .header("authorization", operator.clone())
                    // Inert without `--trusted-proxy`: it may not become the audit actor.
                    .header("x-summrise-ops-viewer", "evil")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(view.status(), StatusCode::OK);

        let takeover = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/ops/takeover")
                    .header("authorization", operator)
                    .header("content-type", "application/json")
                    .header("x-summrise-ops-viewer", "evil")
                    .body(Body::from(format!(
                        r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(takeover.status(), StatusCode::OK);

        let audit = record_lines(&console, "audit");
        let view = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_view"))
            .expect("the read is audited");
        assert_eq!(view["actor"], json!("session"));
        let takeover = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_takeover"))
            .expect("the takeover is audited");
        assert_eq!(takeover["actor"], json!("session"));
        assert!(
            audit.iter().all(|line| line["actor"] != json!("evil")),
            "a viewer header never becomes the audit actor: {audit:?}"
        );
    }

    /// F-D: an anonymous flood is refused into the denial log, bounded there, and never touches
    /// the operator's audit history -- including `/ops/health`, the one anonymous route that
    /// answers instead of refusing.
    #[tokio::test]
    async fn anonymous_ops_flood_is_bounded_by_the_denial_log() {
        let console = real_console();
        let router = console.router();
        let before = record_lines(&console, "audit");
        // One round probes every declared route and refuses on all but health; 14 rounds is
        // past the 100-line window without making the test spend a minute under load.
        for _ in 0..14 {
            for route in ops::OPS_ROUTES {
                for method in route.methods {
                    let response = router
                        .clone()
                        .oneshot(
                            Request::builder()
                                .method(*method)
                                .uri(route.path)
                                .body(Body::empty())
                                .unwrap(),
                        )
                        .await
                        .unwrap();
                    if route.path == "/ops/health" {
                        assert_eq!(
                            response.status(),
                            StatusCode::OK,
                            "health is the anonymous diagnostic"
                        );
                    } else {
                        assert_eq!(
                            response.status(),
                            StatusCode::UNAUTHORIZED,
                            "{} is refused without a credential",
                            route.path
                        );
                    }
                }
            }
        }
        assert_eq!(
            record_lines(&console, "audit"),
            before,
            "unauthenticated traffic never rotates the audit history"
        );
        let denials = record_lines(&console, "denials");
        let cap = crate::denials::DENIALS_PER_WINDOW as usize;
        let window = crate::denials::DENIAL_WINDOW_MS;
        assert!(
            denials.len() >= cap,
            "the flood is past the cap, so the cap was exercised: {}",
            denials.len()
        );
        // The bound is per window, not per file: a flood that spans a window boundary may leave
        // two windows' lines. The writer opens each window with a 429 summary line, so the lines
        // after each summary are exactly one window's.
        let mut in_window = 0;
        for line in &denials {
            if line["status"] == json!(429) {
                // The summary of the window that just ended; the next line opens a new window.
                in_window = 0;
                continue;
            }
            in_window += 1;
            assert!(
                in_window <= cap,
                "at most {cap} denial lines per {window} ms window, saw {in_window}: {denials:?}"
            );
        }
        assert!(denials.iter().all(|line| line["kind"] == json!("denied")));
        assert!(
            denials
                .iter()
                .any(|line| line["status"] == json!(401) && line["detail"] == json!("unauthorized")),
            "the refusal is the evidence: {denials:?}"
        );
    }

    /// F-F: the actor is bounded. `Operator::label` truncates any verified identity to 128
    /// characters, and the audit carries that label, never client text.
    #[test]
    fn the_audit_actor_label_is_bounded() {
        let operator = |via, email| Operator {
            email,
            via,
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        };
        for (via, email) in [
            ("access", "a".repeat(500)),
            ("proxy", "p".repeat(500)),
            ("access", "x@example.com".to_owned()),
        ] {
            let label = operator(via, Some(email)).label();
            assert!(label.chars().count() <= 128, "bounded: {label}");
        }
        assert_eq!(operator("session", None).label(), "session");
        assert_eq!(
            operator("access", Some("x@example.com".to_owned())).label(),
            "access:x@example.com"
        );
    }

    /// F-H: `ops:audit:read` was declared but never enforced, so it was removed. Neither viewer
    /// path may mint it again: the trusted-proxy header is canonicalised against a fixed
    /// vocabulary, and the principal path is a function of the policy's two booleans.
    #[test]
    fn the_retired_audit_grant_is_unreachable() {
        let request = Request::builder()
            .header(
                "x-summrise-ops-capability",
                "ops:audit:read,audit:read,ops:view,ops:view:redacted,ops:takeover,agent:heartbeat",
            )
            .body(())
            .unwrap();
        assert_eq!(
            ops::Viewer::from_headers(request.headers()).grants,
            vec![
                ops::Viewer::VIEW.to_owned(),
                ops::Viewer::REDACTED.to_owned(),
                ops::Viewer::TAKEOVER.to_owned(),
                ops::Viewer::HEARTBEAT.to_owned(),
            ],
            "a header asserting every known grant still mints no audit grant"
        );
        let operator = Operator {
            email: None,
            via: "session",
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        };
        for (view, takeover) in [(false, false), (true, false), (false, true), (true, true)] {
            let viewer = ops::Viewer::from_principal(&operator, &OpsPolicy { view, takeover });
            assert!(
                !viewer
                    .grants
                    .iter()
                    .any(|grant| grant.starts_with("ops:audit")),
                "no principal policy mints an audit grant: {:?}",
                viewer.grants
            );
        }
    }

    /// F-F: the sweep. Every route in the declared table goes through the gate, and every audit
    /// line any of them writes names the one bounded principal actor -- never a header.
    #[tokio::test]
    async fn every_ops_route_audits_the_bounded_principal_actor() {
        let mut console = real_console();
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            inner.ops_policy = OpsPolicy {
                view: true,
                takeover: true,
            };
        }
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-a","seq":1,
                "kind":"agent.step","ui_card":"agent_step","device_id":"dev-a"
            }));
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let before = record_lines(&console, "audit").len();

        for route in ops::OPS_ROUTES {
            for method in route.methods {
                // The one POST each door needs to reach its handler; the gate audits first.
                let body = match route.path {
                    "/ops/capability" => "{}".to_owned(),
                    "/ops/heartbeat" => {
                        r#"{"step":7,"host":"10.0.0.9","phase":"running","trace":"attacker-trace"}"#
                            .to_owned()
                    }
                    "/ops/takeover" => {
                        format!(r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#)
                    }
                    _ => String::new(),
                };
                let mut request = Request::builder()
                    .method(*method)
                    .uri(route.path)
                    .header("authorization", operator.clone())
                    // Inert without `--trusted-proxy`: it may never become the audit actor.
                    .header("x-summrise-ops-viewer", "evil");
                if *method == "POST" {
                    request = request.header("content-type", "application/json");
                }
                let response = router
                    .clone()
                    .oneshot(request.body(Body::from(body)).unwrap())
                    .await
                    .expect("the declared route answers");
                assert_ne!(response.status(), StatusCode::NOT_FOUND, "{}", route.path);
            }
        }

        let audit = record_lines(&console, "audit");
        let written = &audit[before..];
        assert_eq!(
            written
                .iter()
                .filter(|line| line["kind"] == json!("ops_view"))
                .count(),
            ops::OPS_ROUTES.len(),
            "the gate audits every declared route: {written:?}"
        );
        for line in written {
            let actor = line["actor"]
                .as_str()
                .unwrap_or_else(|| panic!("every ops line names an actor: {line}"));
            assert_eq!(actor, "session", "{line}");
            assert!(actor.chars().count() <= 128, "the actor is bounded: {line}");
        }
        for kind in ["ops_capability", "ops_heartbeat", "ops_takeover"] {
            assert!(
                written.iter().any(|line| line["kind"] == json!(kind)),
                "{kind} is audited: {written:?}"
            );
        }
        assert!(written.iter().all(|line| line["actor"] != json!("evil")));
    }

    /// One MCP request, with the peer address axum's connect-info service would insert.
    fn mcp_request(
        uri: &str,
        authorization: Option<&str>,
        peer: Option<SocketAddr>,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .header("accept", "application/json");
        if let Some(value) = authorization {
            builder = builder.header("authorization", value);
        }
        let mut request = builder
            .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
            .expect("the request builds");
        if let Some(peer) = peer {
            request.extensions_mut().insert(ConnectInfo(peer));
        }
        request
    }

    /// The peer address a test request comes from.
    fn peer() -> SocketAddr {
        SocketAddr::from(([203, 0, 113, 7], 40_000))
    }

    /// **A REFUSED BEARER IS ATTRIBUTABLE AND NEVER STORED.**
    ///
    /// The denial row carries a truncated hash of the presented value, its length class, the
    /// route and the peer, so an operator can match a stale client against the token store. It
    /// carries neither the value nor a prefix of it: the hash is one-way and the length is a
    /// class, so the line cannot be replayed as the credential.
    #[tokio::test]
    async fn a_refused_bearer_is_fingerprinted_without_storing_it() {
        let console = real_console();
        let presented = format!("srm_{}", "11".repeat(32));
        let response = console
            .router()
            .oneshot(mcp_request(
                "/mcp/all",
                Some(&format!("Bearer {presented}")),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["kind"], json!("denied"));
        assert_eq!(line["status"], json!(401));
        assert_eq!(line["detail"], json!("unknown_api_token"));
        let expected = &crate::tokens::hash_token(&presented)[..8];
        assert_eq!(line["credential_fp"], json!(expected));
        assert_eq!(line["credential_len"], json!("64-127"));
        assert_eq!(line["route"], json!("/mcp/all"));
        assert_eq!(line["source"], json!("203.0.113.7"));
        let text = line.to_string();
        assert!(
            !text.contains(&presented),
            "the token is never stored: {line}"
        );
        assert!(
            !text.contains(&presented[4..12]),
            "not even a token prefix beyond the public `srm_` convention: {line}"
        );
        assert!(
            line["detail"].as_str().expect("a detail").len() <= 200,
            "the detail stays bounded: {line}"
        );
    }

    /// The per-device door names its own route template, not the caller's path segment.
    #[tokio::test]
    async fn a_refused_bearer_on_a_device_door_names_that_route() {
        let console = real_console();
        let presented = format!("srm_{}", "22".repeat(32));
        let response = console
            .router()
            .oneshot(mcp_request(
                &format!("/mcp/{}", "ab".repeat(32)),
                Some(&format!("Bearer {presented}")),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["route"], json!("/mcp/:id"));
        assert_eq!(
            line["credential_fp"],
            json!(&crate::tokens::hash_token(&presented)[..8])
        );
        assert!(
            line.get("source").is_none(),
            "no peer is recorded when axum gave none: {line}"
        );
    }

    /// A refusal with no credential still names where it came from: the route and the peer are
    /// the only attribution there is, and neither is caller-chosen.
    #[tokio::test]
    async fn a_refusal_without_a_bearer_still_names_the_route_and_source() {
        let console = real_console();
        let response = console
            .router()
            .oneshot(mcp_request("/mcp/all", None, Some(peer())))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["route"], json!("/mcp/all"));
        assert_eq!(line["source"], json!("203.0.113.7"));
        assert!(
            line.get("credential_fp").is_none() && line.get("credential_len").is_none(),
            "there was no credential to fingerprint: {line}"
        );
    }

    /// The operator gate attributes a refusal on an ordinary route by its matched route, so the
    /// source of the 401s that never carried a credential is not lost either. The ops gate does
    /// the same for an ops path it refuses before dispatch.
    #[tokio::test]
    async fn an_operator_route_refusal_names_its_route_and_source() {
        let console = real_console();
        for uri in ["/tokens", "/ops/query"] {
            let mut request = Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("the request builds");
            request.extensions_mut().insert(ConnectInfo(peer()));
            let response = console.router().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");

            let denials = record_lines(&console, "denials");
            let line = denials.last().expect("the refusal is a denial line");
            assert_eq!(line["route"], json!(uri), "{uri}");
            assert_eq!(line["source"], json!("203.0.113.7"), "{uri}");
        }
    }

    /// A `txn_ended` JSON-RPC error gains a structured next step and keeps its own fields.
    #[test]
    fn a_txn_ended_error_names_the_next_call() {
        let mut reply = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 7,
            "error": {
                "code": -32000,
                "message": "runs.exec: txn_ended: that transaction has ended; begin a new one",
            },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Error(error) = reply else {
            panic!("the reply stays an error");
        };
        assert_eq!(error["id"], json!(7));
        assert_eq!(error["error"]["data"]["next"]["action"], json!("begin_txn"));
        assert_eq!(error["error"]["data"]["next"]["tool"], json!("txn.begin"));
        assert_eq!(error["error"]["data"]["next"]["reason"], json!("txn_ended"));
    }

    /// A tool-level `txn_ended` refusal gets the same data under `structuredContent`, merged.
    #[test]
    fn a_txn_ended_tool_refusal_merges_the_next_hint() {
        let mut reply = Reply::Result(json!({
            "content": [{ "type": "text", "text": "runs.exec: txn_ended: begin a new one" }],
            "isError": true,
            "structuredContent": { "txn": "txn-1" },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Result(result) = reply else {
            panic!("the reply stays a result");
        };
        assert_eq!(result["structuredContent"]["txn"], json!("txn-1"));
        assert_eq!(
            result["structuredContent"]["next"]["action"],
            json!("begin_txn")
        );
    }

    /// A `session_required` JSON-RPC error names the session step, bounded like every hint.
    #[test]
    fn a_session_required_error_names_the_session_step() {
        let mut reply = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "error": {
                "code": -32000,
                "message": "files.write: session_required: this call must ride a session",
            },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Error(error) = reply else {
            panic!("the reply stays an error");
        };
        assert_eq!(error["id"], json!(3));
        let next = &error["error"]["data"]["next"];
        assert_eq!(next["action"], json!("create_session"));
        assert_eq!(next["tool"], json!("terminal.create"));
        assert_eq!(next["reason"], json!("session_required"));
        let hint = next["hint"].as_str().expect("a hint");
        assert!(!hint.is_empty());
        assert!(
            hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
            "the hint stays bounded: {hint}"
        );
    }

    /// A tool-level `session_required` refusal merges its hint into structuredContent.
    #[test]
    fn a_session_required_tool_refusal_merges_the_next_hint() {
        let mut reply = Reply::Result(json!({
            "content": [{ "type": "text", "text": "txn.begin: session_required: create one" }],
            "isError": true,
            "structuredContent": { "hint": "the device's own field" },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Result(result) = reply else {
            panic!("the reply stays a result");
        };
        assert_eq!(
            result["structuredContent"]["hint"],
            json!("the device's own field"),
            "a device field is never overwritten"
        );
        assert_eq!(
            result["structuredContent"]["next"]["action"],
            json!("create_session")
        );
    }

    /// The full machine id the refusal came from: the value a caller passes as `device`.
    const REFUSING_DEVICE: &str =
        "4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687";

    /// The top denial must hand the caller the exact recovery call: which tool, on which device,
    /// with which arguments, rather than an English instruction the agent has to reconstruct.
    #[test]
    fn a_session_required_hint_carries_the_exact_next_call_on_the_refusing_device() {
        let mut reply = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 9,
            "error": {
                "code": -32000,
                "message": "files.list: session_required: this call must ride a session",
            },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Error(error) = reply else {
            panic!("the reply stays an error");
        };
        assert_eq!(
            error["error"]["message"],
            json!("files.list: session_required: this call must ride a session"),
            "the hint is additive; the device's refusal is untouched"
        );
        let next = &error["error"]["data"]["next"];
        assert_eq!(next["action"], json!("create_session"));
        assert_eq!(next["reason"], json!("session_required"));
        assert_eq!(next["call"]["tool"], json!("terminal.create"));
        assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
        assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
        let hint = next["hint"].as_str().expect("a hint");
        assert!(
            hint.contains("terminal.create"),
            "the prose names the next tool: {hint}"
        );
        assert!(
            hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
            "the hint stays bounded: {hint}"
        );
    }

    /// A tool-level `session_required` refusal carries the same exact call under structuredContent.
    #[test]
    fn a_session_required_tool_refusal_carries_the_exact_next_call() {
        let mut reply = Reply::Result(json!({
            "content": [{ "type": "text", "text": "host.facts: session_required: create one" }],
            "isError": true,
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Result(result) = reply else {
            panic!("the reply stays a result");
        };
        let next = &result["structuredContent"]["next"];
        assert_eq!(next["call"]["tool"], json!("terminal.create"));
        assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
        assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
    }

    /// Every other answer is left exactly as the device sent it.
    #[test]
    fn a_plain_refusal_is_not_given_a_next_hint() {
        let mut error = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32000, "message": "runs.exec: txn_required: begin a transaction" },
        }));
        add_refusal_next_hint(&mut error, REFUSING_DEVICE);
        let Reply::Error(error) = error else {
            panic!("the reply stays an error");
        };
        assert!(
            error["error"].get("data").is_none(),
            "a refusal with no next step is unchanged: {error}"
        );

        let mut result = Reply::Result(json!({
            "content": [{ "type": "text", "text": "ok" }],
            "isError": false,
        }));
        add_refusal_next_hint(&mut result, REFUSING_DEVICE);
        let Reply::Result(result) = result else {
            panic!("the reply stays a result");
        };
        assert!(
            result.get("structuredContent").is_none(),
            "a success answer is unchanged: {result}"
        );
    }

    /// An ambiguous device argument names the machine id as the next step; a scope refusal does not.
    #[test]
    fn an_ambiguous_device_refusal_carries_the_machine_id_step() {
        let (message, data) = device_resolution_refusal("SAME", &DeviceResolution::Ambiguous);
        assert!(message.contains("ambiguous"), "{message}");
        assert_eq!(data["device"], json!("SAME"));
        assert_eq!(data["next"]["action"], json!("use_machine_id"));
        assert!(
            data["next"]["hint"]
                .as_str()
                .expect("a hint")
                .chars()
                .count()
                <= crate::mcp::NEXT_HINT_MAX_CHARS
        );

        let candidates = vec![
            DeviceRef {
                id: "a".to_owned(),
                name: None,
            },
            DeviceRef {
                id: "b".to_owned(),
                name: None,
            },
        ];
        let (message, data) =
            device_resolution_refusal("files", &DeviceResolution::AmbiguousService(candidates));
        assert!(message.contains("ambiguous"), "{message}");
        assert_eq!(data["next"]["action"], json!("use_machine_id"));

        // The scope refusal keeps its answer: same sentence shape, data with only the device.
        let (message, data) = device_resolution_refusal("elsewhere", &DeviceResolution::OutOfScope);
        assert!(message.contains("not permitted"), "{message}");
        assert_eq!(data, json!({ "device": "elsewhere" }));
    }

    /// A bare `runs.exec` is the one-shot's case; every explicit value keeps the old path.
    #[test]
    fn a_bare_runs_exec_is_the_only_one_shot() {
        let call = |tool: &str, arguments: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments },
            })
        };
        assert!(bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname" })
        )));
        assert!(!bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname", "txn": "txn-1" })
        )));
        assert!(!bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname", "session": "session-1" })
        )));
        assert!(!bare_runs_exec(&call(
            "files.write",
            json!({ "path": "x", "content": "y" })
        )));
        // An empty txn is absent, the same rule tag_request applies.
        assert!(bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname", "txn": "" })
        )));
    }

    /// The one-shot's ids join the run's own facts in the result the caller reads back.
    #[test]
    fn a_one_shot_result_carries_its_ids() {
        let one = OneShot {
            session: "session-1".to_owned(),
            txn: "txn-1".to_owned(),
        };
        let run = json!({ "id": "run-1", "exit_code": 0 });
        let mut reply = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{ "type": "text", "text": run.to_string() }],
                "isError": false,
                "structuredContent": run,
            }
        }));
        attach_one_shot_ids(&mut reply, &one);
        let Reply::Result(response) = reply else {
            panic!("a result")
        };
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("the run's text");
        let body: Value = serde_json::from_str(text).expect("the run's JSON");
        assert_eq!(body["txn"], json!("txn-1"));
        assert_eq!(body["session"], json!("session-1"));
        assert_eq!(body["auto"], json!(true));
        assert_eq!(body["exit_code"], json!(0), "the run's own facts are kept");
        assert_eq!(
            response["result"]["structuredContent"]["txn"],
            json!("txn-1")
        );
    }

    // ---- C4-4: one bump path, acknowledged delivery ----

    /// One console with a live control-capable device channel, an admin bearer and a member to
    /// revoke. Every bump site starts from a fresh one.
    async fn bump_site_console() -> (
        Console,
        String,
        crate::channels::TestChannel,
        HeaderValue,
        PrincipalId,
    ) {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the console")
            .p3_principals = true;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let device_id = hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        console
            .inner
            .channels
            .admit_for(&device_id, &console.inner.workspace_id());
        console.inner.channels.announce_control_state(&device_id, 1);
        let channel = console.inner.channels.open_for_test(&device_id).await;
        let bearer = session_bearer(&console).await;
        let target = PrincipalId::from_hex(&"cd".repeat(16)).expect("a principal id");
        assert!(
            lock(&console.inner.workspace)
                .join_member(
                    crate::workspace::Member {
                        principal: target,
                        role: Role::Member,
                        joined_at_ms: 1_000,
                        label: None,
                    },
                    &console.inner.data,
                )
                .is_ok(),
            "the member joins"
        );
        (console, device_id, channel, bearer, target)
    }

    /// Every epoch bump reaches the connected device: the bump and the broadcast are one act.
    #[tokio::test]
    async fn every_bump_site_broadcasts_the_new_epoch() {
        #[derive(Clone, Copy, Debug)]
        enum Bump {
            DeviceRemoved,
            MemberRoleChanged,
            MemberRemoved,
        }

        for bump in [
            Bump::DeviceRemoved,
            Bump::MemberRoleChanged,
            Bump::MemberRemoved,
        ] {
            let (console, device_id, mut channel, bearer, target) = bump_site_console().await;
            let router = console.router();
            let before = lock(&console.inner.workspace).grant_epoch;
            let request = match bump {
                Bump::DeviceRemoved => Request::builder()
                    .method("DELETE")
                    .uri(format!("/fleet/{device_id}"))
                    .header(header::AUTHORIZATION, bearer.clone())
                    .body(Body::empty())
                    .expect("a request"),
                Bump::MemberRoleChanged => Request::builder()
                    .method("POST")
                    .uri(format!("/members/{}/role", target.as_hex()))
                    .header(header::AUTHORIZATION, bearer.clone())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "role": "operator" }).to_string()))
                    .expect("a request"),
                Bump::MemberRemoved => Request::builder()
                    .method("POST")
                    .uri(format!("/members/{}/remove", target.as_hex()))
                    .header(header::AUTHORIZATION, bearer.clone())
                    .body(Body::empty())
                    .expect("a request"),
            };
            let response = router.oneshot(request).await.expect("the router answers");
            assert!(
                response.status().is_success(),
                "{bump:?}: {}",
                response.status()
            );

            let frame = tokio::time::timeout(Duration::from_secs(2), channel.next_control_frame())
                .await
                .unwrap_or_else(|_| panic!("{bump:?} wrote no control frame"));
            assert_eq!(
                frame["control"]["grant_epoch"].as_u64(),
                Some(before + 1),
                "{bump:?}: the frame carries the new epoch"
            );
        }
    }

    // ---- R48: a grant the target device can actually verify ----

    /// One real `POST /grants`; `capability` announces the device's pin before the call.
    async fn grant_for(
        console: &Console,
        device_id: &str,
        bearer: &HeaderValue,
        capability: bool,
    ) -> crate::grants::GrantEnvelope {
        if capability {
            console.inner.channels.announce_control_state(device_id, 1);
        }
        let request = Request::builder()
            .method("POST")
            .uri("/grants")
            .header(header::AUTHORIZATION, bearer.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 })
                    .to_string(),
            ))
            .expect("a request");
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK, "the grant is issued");
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("the answer is readable");
        serde_json::from_slice(&bytes).expect("a grant envelope")
    }

    /// A device that never advertised the pin gets a legacy grant a 2.0.47 verifier accepts;
    /// one that did advertise it keeps the epoch-bearing form — no downgrade. Neither path
    /// adds an authorization step or writes a second audit row.
    #[tokio::test]
    async fn an_old_device_gets_a_verifiable_legacy_grant_and_a_new_one_keeps_its_epoch() {
        let console = real_console();
        let key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
        let device_id = hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the device registers");
        let bearer = session_bearer(&console).await;
        let workspace_epoch = lock(&console.inner.workspace).grant_epoch;
        assert!(workspace_epoch >= 1, "a workspace opens with an epoch");
        let verifying = console.inner.grant_key.verifying_key();

        // No status frame yet: the console has no pin capability for this device.
        let before = console.inner.audit.newest(50).await.len();
        let legacy = grant_for(&console, &device_id, &bearer, false).await;
        assert_eq!(
            legacy.grant.grant_epoch, 0,
            "no advertised pin means no epoch claim"
        );
        let canonical = crate::grants::canonical_2047(&legacy.grant);
        assert_eq!(
            summrise_core::grant::canonical_message(&legacy.grant),
            canonical,
            "the legacy message has no sixth line"
        );
        let bytes = hex::decode_64(&legacy.signature).expect("a 64-byte signature");
        verifying
            .verify_strict(
                canonical.as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&bytes),
            )
            .expect("the 2.0.47 device can verify the legacy grant");
        let rows = console.inner.audit.newest(50).await;
        assert_eq!(
            rows.len(),
            before + 1,
            "one POST writes exactly one audit row"
        );
        assert_eq!(rows[0]["detail"], json!("allow_destructive=false"));

        // The device then advertises the pin: the same handler signs the epoch-bearing form.
        let epoch = grant_for(&console, &device_id, &bearer, true).await;
        assert_eq!(
            epoch.grant.grant_epoch, workspace_epoch,
            "an advertised pin is not downgraded"
        );
        let canonical = summrise_core::grant::canonical_message(&epoch.grant);
        assert_ne!(
            canonical,
            crate::grants::canonical_2047(&epoch.grant),
            "the new device gets the sixth line"
        );
        let bytes = hex::decode_64(&epoch.signature).expect("a 64-byte signature");
        verifying
            .verify_strict(
                canonical.as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&bytes),
            )
            .expect("a new device verifies the epoch grant");
    }
