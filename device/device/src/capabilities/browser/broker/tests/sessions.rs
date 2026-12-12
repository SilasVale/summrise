//! Broker session and target ownership tests, moved out of `broker::tests` as a pure move.

use serde_json::Map;

use super::fixtures::*;
use super::*;

#[tokio::test]
async fn on_path_maps_every_routed_tool_and_preserves_shapes() {
    let (base, state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-on-mapping");
    let supervisor = BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
    let registry = registry_with(&data, supervisor);

    let opened = call(
        &registry,
        Some("mcp-session-1"),
        "browser.open",
        args(&[("url", "https://example.test/a")]),
    )
    .await
    .ok()
    .expect("open through the broker");
    assert_eq!(
        serde_json::from_str::<Value>(&opened).unwrap(),
        json!({ "target": "s-1", "url": "https://example.test/a" })
    );

    let navigated = call(
        &registry,
        Some("mcp-session-1"),
        "browser.navigate",
        args(&[("target", "s-1"), ("url", "https://example.test/b")]),
    )
    .await
    .ok()
    .expect("navigate through the broker");
    assert_eq!(
        serde_json::from_str::<Value>(&navigated).unwrap(),
        json!({ "navigated": true, "url": "https://example.test/b" })
    );
    assert_eq!(
        state.navigated.lock().expect("navigated urls").as_slice(),
        &["https://example.test/b".to_owned()]
    );

    let evaluated = call(
        &registry,
        Some("mcp-session-1"),
        "browser.eval",
        args(&[("target", "s-1"), ("expression", "1 + 41")]),
    )
    .await
    .ok()
    .expect("eval through the broker");
    assert_eq!(
        serde_json::from_str::<Value>(&evaluated).unwrap(),
        json!({ "type": "number", "value": 42 })
    );
    assert_eq!(
        state.expressions.lock().expect("expressions").as_slice(),
        &["1 + 41".to_owned()]
    );

    let screenshot = call(
        &registry,
        Some("mcp-session-1"),
        "browser.screenshot",
        args(&[("target", "s-1")]),
    )
    .await
    .ok()
    .expect("screenshot through the broker");
    assert_eq!(
        serde_json::from_str::<Value>(&screenshot).unwrap(),
        json!({ "format": "png", "data": "iVBORw0KGgo=", "bytes": 8 })
    );

    let listed = call(&registry, Some("mcp-session-1"), "browser.list", Map::new())
        .await
        .ok()
        .expect("list from broker-backed sessions");
    assert_eq!(
        serde_json::from_str::<Value>(&listed).unwrap(),
        json!([{ "id": "s-1", "title": "Mock title", "url": "https://example.test/b", "type": "page" }])
    );

    let closed = call(
        &registry,
        Some("mcp-session-1"),
        "browser.close",
        args(&[("target", "s-1")]),
    )
    .await
    .ok()
    .expect("close through the broker");
    assert_eq!(
        serde_json::from_str::<Value>(&closed).unwrap(),
        json!({ "closed": true })
    );
    assert_eq!(
        state.closed.lock().expect("closed targets").as_slice(),
        &["s-1".to_owned()]
    );

    let stopped = call(
        &registry,
        Some("mcp-session-1"),
        "browser.shutdown",
        Map::new(),
    )
    .await
    .ok()
    .expect("shutdown through the broker");
    assert_eq!(
        serde_json::from_str::<Value>(&stopped).unwrap(),
        json!({ "stopped": true })
    );
    server.abort();
}

#[tokio::test]
async fn on_path_closes_the_previous_session_when_a_new_mcp_session_arrives() {
    let (base, state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-session-end");
    let supervisor = BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
    let registry = registry_with(&data, supervisor);

    call(
        &registry,
        Some("mcp-A"),
        "browser.open",
        args(&[("url", "https://a.test")]),
    )
    .await
    .ok()
    .expect("first session's open");
    call(
        &registry,
        Some("mcp-B"),
        "browser.open",
        args(&[("url", "https://b.test")]),
    )
    .await
    .ok()
    .expect("second session's open");
    assert_eq!(
        state.closed.lock().expect("closed targets").as_slice(),
        &["s-1".to_owned()],
        "the old MCP session's broker context is closed when the new one appears"
    );
    server.abort();
}

#[tokio::test]
async fn session_end_closes_broker_contexts_without_a_following_browser_call() {
    let (base, state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-session-end-hook");
    let supervisor = BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
    let registry = registry_with(&data, supervisor);

    call(
        &registry,
        Some("mcp-ending"),
        "browser.open",
        args(&[("url", "https://end.test")]),
    )
    .await
    .ok()
    .expect("the session opens a broker context");

    // This is the helper the real end paths use (txn.commit/abort, the idle reaper and terminal
    // close). No browser tool is called after it: the close itself must drain the session.
    crate::mcp::close_browser_session_on_end(&registry, Some("mcp-ending")).await;

    assert_eq!(
        state.closed.lock().expect("closed targets").as_slice(),
        &["s-1".to_owned()],
        "the end path sends /session/s-1/close on its own"
    );
    assert!(
        registry
            .broker
            .targets
            .lock()
            .expect("the broker target map")
            .is_empty(),
        "the ended session's targets are forgotten"
    );
    assert!(
        state.expressions.lock().expect("expressions").is_empty()
            && state.navigated.lock().expect("navigated urls").is_empty(),
        "no later browser call was needed to trigger the close"
    );
    server.abort();
}

#[tokio::test]
async fn on_path_preserves_a_null_eval_value_shape() {
    let (base, _state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-eval-null");
    let supervisor = BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
    let registry = registry_with(&data, supervisor);

    call(
        &registry,
        Some("mcp-null"),
        "browser.open",
        args(&[("url", "https://null.test")]),
    )
    .await
    .ok()
    .expect("open before the null eval");
    let evaluated = call(
        &registry,
        Some("mcp-null"),
        "browser.eval",
        args(&[("target", "s-1"), ("expression", "null")]),
    )
    .await
    .ok()
    .expect("eval through the broker");
    assert_eq!(
        serde_json::from_str::<Value>(&evaluated).expect("a JSON answer"),
        json!({ "type": "object", "value": Value::Null }),
        "on mode forwards a present null value exactly as off mode does"
    );
    server.abort();
}

#[tokio::test]
async fn on_path_lists_targets_in_a_stable_order() {
    let (base, _state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-list-order");
    let supervisor = BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
    let registry = registry_with(&data, supervisor);

    // Insert in deliberately reverse order: the adapter's map is a HashMap, so without a sort
    // the array this tool returns would not be comparable across runs.
    {
        let mut targets = registry
            .broker
            .targets
            .lock()
            .expect("the broker target map");
        for (id, url) in [
            ("z", "https://z.test"),
            ("a", "https://a.test"),
            ("m", "https://m.test"),
        ] {
            targets.insert(
                id.to_owned(),
                BrokerTarget {
                    title: id.to_owned(),
                    url: url.to_owned(),
                },
            );
        }
    }
    let listed = call(&registry, Some("mcp-list"), "browser.list", Map::new())
        .await
        .ok()
        .expect("list from the broker-backed targets");
    let rows = serde_json::from_str::<Value>(&listed).expect("a JSON array");
    let ids: Vec<&str> = rows
        .as_array()
        .expect("an array of page rows")
        .iter()
        .map(|row| row["id"].as_str().expect("a row id"))
        .collect();
    assert_eq!(ids, vec!["a", "m", "z"]);
    server.abort();
}
