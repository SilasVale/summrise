//! The frames door's device resolution (`/ops/frames`): a bare id and `panel://<id>` name
//! the same machine in this workspace, and the door's existing 404 / 503 answers are kept.

use super::*;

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
        subkey: None,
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

    let foreign_console = panel_door_console_from(&console.inner.data, &format!("panel://{id}"));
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
