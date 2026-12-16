use super::*;

// --- C3-6 N2: channel-side stream ingress (l432 R-N2-10, C1(A) pump wiring) ---

#[tokio::test]
async fn entry_stream_up_frame_routes_to_receive_arm_once() {
    let registry = ChannelRegistry::new();
    let seen: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_up = Arc::clone(&seen);
    registry.install_entry_stream(
        Arc::new(|_, _, _| Box::pin(async move { None })),
        Arc::new(move |key, _up| {
            seen_up
                .lock()
                .unwrap()
                .push(key.map(|key| key.target().to_owned()));
        }),
    );
    let (pump_tx, _pump_rx) = mpsc::channel::<(u64, PumpItem)>(crate::channels::CHANNEL_CAPACITY);
    let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
    registrations.insert(
        7,
        StreamRegistration {
            feed_key: Some(crate::entry::FeedKey::new("cdp-1")),
            cursor: Some(42),
        },
    );
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let frame = |id: u64, up: Value| json!({ "id": id, "entry_stream_up": up }).to_string();
    let ingress = registry
        .entry_ingress(
            "device-1",
            &frame(7, json!({"v": 1, "body": {"keyframe": true}})),
            &pump_tx,
            &mut registrations,
            &mut tasks,
        )
        .await;
    assert!(matches!(ingress, EntryIngress::Handled));
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [Some("cdp-1".to_owned())],
        "the upstream frame reaches the receive arm exactly once, with its feed key"
    );
    // An unknown frame shape forwards nothing and is still intercepted.
    let ingress = registry
        .entry_ingress(
            "device-1",
            &frame(7, json!({"v": 9, "body": {"keyframe": true}})),
            &pump_tx,
            &mut registrations,
            &mut tasks,
        )
        .await;
    assert!(matches!(ingress, EntryIngress::Handled));
    assert_eq!(
        seen.lock().unwrap().len(),
        1,
        "no second route for a bad shape"
    );
    // An ownerless id reaches the arm with no key (zero-forward there).
    let ingress = registry
        .entry_ingress(
            "device-1",
            &frame(8, json!({"v": 1, "body": {"keyframe": true}})),
            &pump_tx,
            &mut registrations,
            &mut tasks,
        )
        .await;
    assert!(matches!(ingress, EntryIngress::Handled));
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        [Some("cdp-1".to_owned()), None]
    );
    // A non-entry frame passes through to the answer parser untouched.
    let ingress = registry
        .entry_ingress(
            "device-1",
            "{\"id\":1,\"result\":{}}",
            &pump_tx,
            &mut registrations,
            &mut tasks,
        )
        .await;
    assert!(matches!(ingress, EntryIngress::PassThrough));
}

#[tokio::test]
async fn entry_stream_request_spawns_through_the_pump_channel() {
    let registry = ChannelRegistry::new();
    // Scripted stream arm: one chunk through the sink, then opened (None).
    registry.install_entry_stream(
        Arc::new(|_, _, sink| {
            Box::pin(async move {
                let frame = summrise_protocol::EntryStreamFrame {
                    v: summrise_protocol::ENTRY_CALL_VERSION,
                    kind: summrise_protocol::StreamKind::Chunk,
                    seq: 0,
                    body_b64: Some("eA==".to_owned()),
                    code: None,
                };
                assert!(sink(frame).await, "the pump channel accepts the chunk");
                None
            })
        }),
        Arc::new(|_, _| {}),
    );
    let (pump_tx, mut pump_rx) =
        mpsc::channel::<(u64, PumpItem)>(crate::channels::CHANNEL_CAPACITY);
    let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let text = json!({
        "id": 11,
        "entry": {
            "v": 1,
            "op": summrise_protocol::ENTRY_OP_STREAM_REQUEST,
            "body": {
                "schema": "entry.request.v1",
                "method": "GET",
                "route": "terminal.stream",
                "path": "/terminal/dev-1/session-1/stream",
                "query": "target=cdp-1",
                "headers": {},
                "body_b64": null,
                "assertion": "x",
                "entry_device": "cd".repeat(32),
                "request_id": "0123456789abcdef0123456789abcdef",
                "cursor": 42
            }
        }
    })
    .to_string();
    let ingress = registry
        .entry_ingress("device-1", &text, &pump_tx, &mut registrations, &mut tasks)
        .await;
    assert!(matches!(ingress, EntryIngress::Handled));
    assert_eq!(
        tasks.len(),
        1,
        "the stream task was spawned, not awaited inline"
    );
    let registration = registrations.get(&11).expect("registered at open");
    assert_eq!(
        registration.feed_key.as_ref().map(|key| key.target()),
        Some("cdp-1"),
        "stream_id -> FeedKey minimal registration (N3 same-shape table key)"
    );
    assert_eq!(
        registration.cursor,
        Some(42),
        "the cursor registers as passthrough"
    );
    let pumped = tokio::time::timeout(tokio::time::Duration::from_secs(5), pump_rx.recv())
        .await
        .expect("the pump delivers")
        .expect("a pump item");
    assert_eq!(pumped.0, 11, "the pump fills the opening frame id");
    assert!(matches!(pumped.1, PumpItem::Stream(_)));
    for task in tasks {
        task.await.expect("the stream task joins");
    }
}

#[tokio::test]
async fn two_streams_pump_with_frame_id_isolation() {
    let registry = ChannelRegistry::new();
    registry.install_entry_stream(
        Arc::new(|_, _, sink| {
            Box::pin(async move {
                let frame = summrise_protocol::EntryStreamFrame {
                    v: summrise_protocol::ENTRY_CALL_VERSION,
                    kind: summrise_protocol::StreamKind::Chunk,
                    seq: 0,
                    body_b64: Some("eA==".to_owned()),
                    code: None,
                };
                assert!(sink(frame).await, "the pump channel accepts the chunk");
                None
            })
        }),
        Arc::new(|_, _| {}),
    );
    let (pump_tx, mut pump_rx) =
        mpsc::channel::<(u64, PumpItem)>(crate::channels::CHANNEL_CAPACITY);
    let mut registrations: HashMap<u64, StreamRegistration> = HashMap::new();
    let mut tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let request = |id_target: (u64, &str)| {
        let (id, target) = id_target;
        json!({
            "id": id,
            "entry": {
                "v": 1,
                "op": summrise_protocol::ENTRY_OP_STREAM_REQUEST,
                "body": {
                    "schema": "entry.request.v1",
                    "method": "GET",
                    "route": "terminal.stream",
                    "path": "/terminal/device-1/session-1/stream",
                    "query": format!("target={target}"),
                    "headers": {},
                    "body_b64": null,
                    "assertion": "x",
                    "entry_device": "cd".repeat(32),
                    "request_id": "0123456789abcdef0123456789abcdef"
                }
            }
        })
        .to_string()
    };
    for pair in [(11_u64, "cdp-1"), (12_u64, "cdp-2")] {
        let ingress = registry
            .entry_ingress(
                "device-1",
                &request(pair),
                &pump_tx,
                &mut registrations,
                &mut tasks,
            )
            .await;
        assert!(matches!(ingress, EntryIngress::Handled));
    }
    assert_eq!(
        tasks.len(),
        2,
        "both stream tasks spawned, never awaited inline"
    );
    assert_eq!(
        registrations
            .get(&11)
            .expect("first registered")
            .feed_key
            .as_ref()
            .map(|key| key.target()),
        Some("cdp-1")
    );
    assert_eq!(
        registrations
            .get(&12)
            .expect("second registered")
            .feed_key
            .as_ref()
            .map(|key| key.target()),
        Some("cdp-2")
    );
    let mut ids = Vec::new();
    for _ in 0..2 {
        let (id, item) = tokio::time::timeout(tokio::time::Duration::from_secs(5), pump_rx.recv())
            .await
            .expect("the pump delivers")
            .expect("a pump item");
        assert!(matches!(item, PumpItem::Stream(_)));
        ids.push(id);
    }
    ids.sort_unstable();
    assert_eq!(
        ids,
        [11, 12],
        "each chunk rides its own frame id through the one pump"
    );
    for task in tasks {
        task.await.expect("the stream task joins");
    }
}
