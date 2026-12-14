use super::*;

#[tokio::test]
async fn a_socket_that_never_accepts_a_frame_is_a_send_timeout() {
    let registry = ChannelRegistry::with_send_timeout(Duration::from_millis(50));
    // A channel exists, but no serving task ever accepts the frame: the socket is wedged.
    let _open = registry.open(&device_id()).await;

    let result = registry
        .request(
            &device_id(),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &RequestAuth::Grant(&grant(), None),
            "test-trace",
        )
        .await;

    assert_eq!(result, Err(RequestError::SendTimeout));
    assert_eq!(
        registry.peak_queued_frames(),
        1,
        "one frame waited for the wedged socket: the queue is bounded, not unbounded"
    );
}

/// The canary's wedged device: the frame is accepted, the answer never arrives, and the
/// operator's request waited for ever. The bound turns that into a 504 that says the device may
/// still be working on it (a blind retry could execute twice).
#[tokio::test]
async fn a_device_that_accepts_and_never_answers_is_a_reply_timeout() {
    let registry = Arc::new(ChannelRegistry::with_timeouts(
        Duration::from_millis(50),
        Duration::from_millis(50),
    ));
    let open = registry.open(&device_id()).await;
    let commands = open.commands;
    // A device that accepts every frame and answers none.
    let acceptor = tokio::spawn(async move {
        let mut commands = commands;
        while let Some(Outbound::Text { accepted, .. }) = commands.recv().await {
            let _ = accepted.send(Ok(()));
        }
    });

    let result = registry
        .request(
            &device_id(),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &RequestAuth::Grant(&grant(), None),
            "test-trace",
        )
        .await;

    assert_eq!(result, Err(RequestError::ReplyTimeout));
    acceptor.abort();
}

/// A run's channel wait follows the run, not the general answer bound. Without this, a command
/// that outlives [`REPLY_TIMEOUT`] would be answered 504 by the channel while the device was still
/// running it — the exact case the Runs page's timeout field made visible.
#[tokio::test]
async fn a_run_waits_past_the_general_reply_bound() {
    // The general bound is 20 ms; this device answers after 120 ms.
    let registry = Arc::new(ChannelRegistry::with_timeouts(
        Duration::from_millis(50),
        Duration::from_millis(20),
    ));
    let open = registry.open(&device_id()).await;
    let mut commands = open.commands;
    let pending = open.pending.clone();
    let streams: Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let device = tokio::spawn(async move {
        while let Some(Outbound::Text {
            accepted, frame, ..
        }) = commands.recv().await
        {
            let _ = accepted.send(Ok(()));
            let pending = pending.clone();
            let streams = Arc::clone(&streams);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(120)).await;
                let id = serde_json::from_str::<serde_json::Value>(&frame)
                    .ok()
                    .and_then(|value| value.get("id").cloned())
                    .unwrap_or(serde_json::Value::Null);
                let answer =
                    format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"answered":true}}}}"#);
                let _ = deliver(&pending, &streams, &answer);
            });
        }
    });

    // The general bound gives up first.
    let general = registry
        .request(
            &device_id(),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            &RequestAuth::Grant(&grant(), None),
            "test-trace",
        )
        .await;
    assert_eq!(general, Err(RequestError::ReplyTimeout));

    // A run's own wait lets the same device answer.
    let run = registry
        .request_within_acknowledged(
            &device_id(),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call" }),
            &RequestAuth::Grant(&grant(), None),
            "test-trace",
            Duration::from_millis(500),
        )
        .await
        .map(|answered| answered.reply);
    assert!(
        matches!(run, Ok(Reply::Result(ref value)) if value["answered"] == json!(true)),
        "the run's wait reads the late answer: {run:?}"
    );
    device.abort();
}

#[tokio::test]
async fn the_in_flight_cap_refuses_rather_than_grows() {
    let registry = Arc::new(ChannelRegistry::with_send_timeout(Duration::from_millis(
        100,
    )));
    let _open = registry.open(&device_id()).await;

    let mut calls = Vec::new();
    for _ in 0..MAX_IN_FLIGHT_PER_DEVICE {
        let registry = registry.clone();
        calls.push(tokio::spawn(async move {
            registry
                .request(
                    &device_id(),
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                    &RequestAuth::Grant(&grant(), None),
                    "test-trace",
                )
                .await
        }));
    }
    // Wait until every spawned request has claimed its slot; a fixed sleep would make the
    // assertion depend on the scheduler.
    for _ in 0..1_000 {
        let in_flight = *lock(&registry.in_flight).get(&device_id()).unwrap_or(&0);
        if in_flight == MAX_IN_FLIGHT_PER_DEVICE {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(
        *lock(&registry.in_flight).get(&device_id()).unwrap_or(&0),
        MAX_IN_FLIGHT_PER_DEVICE,
        "all slots are held before the overflow is attempted"
    );

    let overflow = registry
        .request(
            &device_id(),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            &RequestAuth::Grant(&grant(), None),
            "test-trace",
        )
        .await;
    assert_eq!(
        overflow,
        Err(RequestError::Busy),
        "the request past the cap is refused, never queued"
    );

    for call in calls {
        call.abort();
    }
}
