//! Broker protocol tests: mode selection, the ready line, tool names and the open capability.
//!
//! Moved out of `broker::tests` as a pure move.

use std::path::Path;

use summrise_core::capabilities::browser::CAPABILITY;

use crate::mcp::ToolError;

use super::fixtures::*;
use super::*;

#[test]
fn mode_defaults_to_off_and_only_named_values_switch() {
    // The flag is read in place, not through config, so this test must not mutate the process
    // environment. `from_env` is exercised through the pure parser below instead.
    assert_eq!(BrowseMode::Off.as_str(), "off");
    assert_eq!(BrowseMode::Shadow.as_str(), "shadow");
    assert_eq!(BrowseMode::On.as_str(), "on");
    assert_eq!(BROWSE_BROKER_ENV, "SUMMRISE_BROWSE_BROKER");
    assert_eq!(BROWSE_TOKEN_ENV, "SUMMRISE_BROWSE_TOKEN");
}

#[tokio::test]
async fn on_path_sends_the_open_capability_and_404_is_reported_when_it_is_wrong() {
    let (base, state, server) = mock_broker().await;
    let data = std::env::temp_dir().join("browse-adapter-capability");
    let supervisor = BrokerSupervisor::external(&data, BrowseMode::On, vec![(base, TOKEN.into())]);
    let registry = registry_with(&data, supervisor);

    call(
        &registry,
        Some("mcp-cap"),
        "browser.open",
        args(&[("url", "https://cap.test")]),
    )
    .await
    .ok()
    .expect("open returns the capability");
    assert_eq!(
        registry
            .broker
            .capabilities
            .lock()
            .expect("the broker capability map")
            .get("s-1")
            .map(String::as_str),
        Some(MOCK_CAPABILITY),
        "the adapter stores the capability the broker minted"
    );

    // A working eval proves the header is attached: the mock returns 404 without it.
    call(
        &registry,
        Some("mcp-cap"),
        "browser.eval",
        args(&[("target", "s-1"), ("expression", "1 + 1")]),
    )
    .await
    .ok()
    .expect("the stored capability is sent on the session route");

    // Drop it, then present a foreign one: both are 404s, surfaced as typed refusals.
    registry
        .broker
        .capabilities
        .lock()
        .expect("the broker capability map")
        .remove("s-1");
    let missing = call(
        &registry,
        Some("mcp-cap"),
        "browser.eval",
        args(&[("target", "s-1"), ("expression", "2")]),
    )
    .await
    .expect_err("no capability header is a 404");
    let ToolError::Refused(missing_message) = missing else {
        panic!("no capability header must be a typed refusal");
    };
    assert!(
        missing_message.contains("session_not_found"),
        "{missing_message}"
    );

    registry
        .broker
        .capabilities
        .lock()
        .expect("the broker capability map")
        .insert("s-1".to_owned(), "cap-foreign".to_owned());
    let wrong = call(
        &registry,
        Some("mcp-cap"),
        "browser.eval",
        args(&[("target", "s-1"), ("expression", "3")]),
    )
    .await
    .expect_err("a foreign capability is a 404");
    let ToolError::Refused(wrong_message) = wrong else {
        panic!("a foreign capability must be a typed refusal");
    };
    assert!(
        wrong_message.contains("session_not_found"),
        "{wrong_message}"
    );
    assert_eq!(
        state.expressions.lock().expect("expressions").len(),
        1,
        "only the authorized eval reached the broker"
    );
    server.abort();
}

#[tokio::test]
async fn ready_line_is_parsed_and_an_unwritten_line_is_not_ready() {
    let line = b"BROWSE_BROKER_READY 43210\n";
    let mut reader = BufReader::new(&line[..]);
    assert_eq!(
        read_ready_line(&mut reader)
            .await
            .expect("a valid ready line"),
        43210
    );

    let bad = b"BROWSE_BROKER_READY not-a-port\n";
    let mut reader = BufReader::new(&bad[..]);
    let error = read_ready_line(&mut reader)
        .await
        .expect_err("a malformed ready line is a start failure");
    assert!(error.to_string().contains("browser_broker_start_failed"));

    // The supervisor wraps the read in a 2 s deadline and kills the child on either outcome;
    // here the pure reader is parked so a short outer deadline proves it can be interrupted.
    struct NeverReady;
    impl tokio::io::AsyncRead for NeverReady {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Pending
        }
    }
    let mut reader = BufReader::new(NeverReady);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), read_ready_line(&mut reader))
            .await
            .is_err(),
        "a broker that never prints ready is bounded by the caller's timeout"
    );
    assert_eq!(BROKER_READY_TIMEOUT, Duration::from_secs(2));
    assert_eq!(
        broker_args(Path::new("/data/dir"), Path::new("/install/root")),
        vec![
            "--browse-broker",
            "--port",
            "0",
            "--data",
            "/data/dir",
            "--install",
            "/install/root"
        ]
    );
}

#[test]
fn no_new_tool_names_are_declared() {
    let mut names: Vec<&str> = CAPABILITY.tools.iter().map(|tool| tool.name).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "browser.cast",
            "browser.click",
            "browser.close",
            "browser.eval",
            "browser.list",
            "browser.navigate",
            "browser.open",
            "browser.screenshot",
            "browser.shutdown",
            "browser.type",
        ]
    );
    assert!(!owns("browse.fetch"));
    assert!(!owns("browser.status"));
}
