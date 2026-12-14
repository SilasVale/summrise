//! The call half: in-flight failures and timeouts do not take the plugin down.

use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;

use super::super::*;
use super::support::*;
use crate::test_support::host;
use crate::test_support::options as test_options;
use crate::test_support::plugin_dir;
use crate::test_support::ScriptedLauncher;
use crate::test_support::TempDir;

#[tokio::test]
async fn an_in_flight_call_fails_with_exited_when_the_peer_dies() {
    let dir = TempDir::new("plugin-call-death");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");
    host.start_all().await;

    launcher.drop_on_call.store(true, Ordering::SeqCst);
    let started = std::time::Instant::now();
    let error = host
        .call("hello.greet", json!({ "name": "Bob" }))
        .await
        .expect_err("the peer closed instead of answering");
    assert!(
        matches!(&error, PluginError::Exited { namespace } if namespace == "hello"),
        "{error:?}"
    );
    assert_eq!(error.code(), "PLUGIN_EXITED");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "a dead peer fails the call now, not at the 2 s deadline: {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_slow_call_times_out_without_killing_the_plugin() {
    let dir = TempDir::new("plugin-call-timeout");
    let launcher = ScriptedLauncher::hello();
    let mut options = test_options();
    options.call_timeout = Duration::from_millis(100);
    let host = host_with(&dir, Arc::clone(&launcher), options);
    let source = plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");

    launcher.ignore_calls.store(true, Ordering::SeqCst);
    let error = host
        .call("hello.greet", json!({ "name": "Bob" }))
        .await
        .expect_err("the plugin never answered");
    assert!(
        matches!(
            &error,
            PluginError::Timeout {
                namespace,
                method,
                ..
            } if namespace == "hello" && method == "tools/call"
        ),
        "{error:?}"
    );
    assert_eq!(error.code(), "PLUGIN_TIMEOUT");
    assert!(
        error.to_string().contains("hello"),
        "the sentence names it: {error}"
    );
    assert_eq!(
        host.status("hello").map(|status| status.state),
        Some(PluginState::Running),
        "a slow call does not take the plugin down"
    );
    assert_eq!(
        launcher.kills.load(Ordering::SeqCst),
        0,
        "a slow call does not kill the plugin"
    );

    launcher.ignore_calls.store(false, Ordering::SeqCst);
    let text = host
        .call("hello.greet", json!({ "name": "Bob" }))
        .await
        .expect("the next call answers");
    assert_eq!(text, "greet says hi Bob");
}
