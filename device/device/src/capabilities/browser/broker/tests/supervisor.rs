//! Broker supervisor tests: legacy shapes, health, restart and cast refusal.
//!
//! Moved out of `broker::tests` as a pure move.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde_json::Map;

use crate::mcp::ToolError;

use super::fixtures::*;
use super::*;

#[tokio::test]
async fn off_path_keeps_the_legacy_response_shapes() {
    let data = std::env::temp_dir().join("browse-adapter-off-regression");
    let registry = BrowserRegistry::with_chrome(&data, PathBuf::from("/nonexistent/chrome"));

    // No broker is contacted in `off` mode: the supervisor reports `off` and the tools take the
    // CDP path, whose empty-registry answers are the snapshot these tests pin.
    let browse = registry.broker_health().await;
    assert_eq!(browse.mode, "off");
    assert_eq!(browse.state, "off");
    assert_eq!(browse.pid, None);
    assert_eq!(
        call(&registry, Some("session-1"), "browser.shutdown", Map::new())
            .await
            .ok()
            .expect("shutdown of a registry with no browser"),
        json!({ "stopped": false }).to_string()
    );
    // `list` in `off` mode still goes through CDP and starts Chrome; with no executable it must
    // be the legacy refusal, never a broker-shaped array. This is the off-path regression pin.
    assert!(
        matches!(
            call(&registry, Some("session-1"), "browser.list", Map::new()).await,
            Err(ToolError::Refused(_))
        ),
        "off mode must not answer browser.list from the broker"
    );
}

#[tokio::test]
async fn on_path_refuses_cast_instead_of_starting_a_legacy_browser() {
    let (base, _state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-cast-refusal");
    let supervisor = BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
    let registry = registry_with(&data, supervisor);

    match call(
        &registry,
        Some("mcp-cast"),
        "browser.cast",
        args(&[("target", "s-1")]),
    )
    .await
    {
        Err(ToolError::Refused(message)) => assert!(
            message.contains("SUMMRISE_BROWSE_BROKER=off"),
            "the refusal says how to reach the legacy path: {message}"
        ),
        other => {
            assert!(
                other.is_err(),
                "cast must be refused while the broker is on"
            );
            panic!("cast must be refused with a typed refusal");
        }
    }
    server.abort();
}

#[tokio::test]
async fn health_reports_the_contract_shape_and_is_unavailable_when_broker_is_dead() {
    let (base, _state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-health-shape");
    let supervisor =
        BrokerSupervisor::external(&data, BrowseMode::On, vec![(base.clone(), TOKEN.into())]);
    let browse = supervisor.health().await;
    let value = serde_json::to_value(&browse).expect("the health object serializes");
    assert_eq!(value["mode"], "on");
    assert_eq!(value["state"], "serving");
    assert_eq!(value["pid"], 4242);
    assert_eq!(value["rss_mb"], 78.5);
    assert_eq!(value["contexts"], 1);
    assert_eq!(value["pages"], 1);
    assert!(value["last_error"].is_null());
    server.abort();

    // A dead broker must not fail the health object: it becomes `unavailable` with a reason.
    let dead_supervisor = BrokerSupervisor::external(
        &data,
        BrowseMode::Shadow,
        vec![("http://127.0.0.1:1".to_owned(), TOKEN.into())],
    );
    let dead = dead_supervisor.health().await;
    assert_eq!(dead.mode, "shadow");
    assert_eq!(dead.state, "unavailable");
    assert!(dead
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("broker_unreachable")));
}

#[tokio::test]
async fn supervisor_restarts_once_on_a_transport_failure() {
    let (base, _state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-restart");
    // First candidate is a closed port; the restart must consume the live one.
    let supervisor = BrokerSupervisor::external(
        &data,
        BrowseMode::On,
        vec![
            ("http://127.0.0.1:1".to_owned(), TOKEN.into()),
            (base, TOKEN.into()),
        ],
    );
    let opened = supervisor
        .request(
            reqwest::Method::POST,
            "/session/open",
            Some(json!({})),
            true,
        )
        .await
        .expect("one restart reaches the live broker");
    assert_eq!(opened["session"], "s-1");
    assert_eq!(supervisor.restarts.load(Ordering::SeqCst), 1);

    // The second transport failure has no restart budget left and is reported to the caller.
    // Repoint the live instance at a closed port: aborting axum's accept loop alone would leave
    // its pooled keep-alive connections usable, which is not the crash being simulated.
    {
        let mut guard = supervisor.instance.lock().await;
        if let Some(instance) = guard.as_mut() {
            instance.base = "http://127.0.0.1:1".to_owned();
        }
    }
    let failed = supervisor
        .request(
            reqwest::Method::POST,
            "/session/open",
            Some(json!({})),
            true,
        )
        .await
        .expect_err("the second death is not retried");
    assert!(failed.to_string().contains("broker_unreachable"));
    assert_eq!(
        supervisor.restarts.load(Ordering::SeqCst),
        1,
        "the single restart budget is not replenished by a second death"
    );
    server.abort();
}
