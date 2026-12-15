//! The frame relay's sequence handling: resuming one device's stream, and replaying and
//! packing a sequence slice behind the ops gate.

use super::*;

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

    // `/events` is the entry's stream now: the console answers a closed empty 404, and the ops
    // gate never turns it into a capability refusal.
    let legacy = router
        .oneshot(
            Request::builder()
                .uri("/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(legacy.status(), StatusCode::NOT_FOUND);
    let legacy = axum::body::to_bytes(legacy.into_body(), 1 << 20)
        .await
        .unwrap();
    assert!(
        legacy.is_empty(),
        "a closed 404 carries no capability refusal: {legacy:?}"
    );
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
