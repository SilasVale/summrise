//! The event-bus half: a lifecycle change is published with its reason.

use std::sync::atomic::Ordering;

use serde_json::json;

use super::super::*;
use crate::test_support::host;
use crate::test_support::plugin_dir;
use crate::test_support::ScriptedLauncher;
use crate::test_support::TempDir;

#[tokio::test]
async fn a_plugin_lifecycle_is_published_on_the_bus() {
    let dir = TempDir::new("plugin-bus");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let bus = Arc::new(summrise_bus::Bus::open(dir.join("journal")).expect("the journal opens"));
    host.attach_bus(Arc::clone(&bus));
    let mut events = bus.subscribe(1).expect("the journal replays");

    host.add(&plugin_dir(&dir, "hello"))
        .await
        .expect("the plugin starts");

    let expected = json!({ "id": "com.example.hello", "namespace": "hello" });
    let starting = events.next().await.expect("plugin.starting");
    assert_eq!(starting.kind, "plugin.starting");
    assert_eq!(starting.payload, expected);

    let ready = events.next().await.expect("plugin.ready");
    assert_eq!(ready.kind, "plugin.ready");
    assert_eq!(ready.payload, expected);

    let registered = events.next().await.expect("plugin.tools_changed");
    assert_eq!(registered.kind, "plugin.tools_changed");
    assert_eq!(registered.payload, expected);

    host.remove("hello").await.expect("the plugin is removed");

    let stopped = events.next().await.expect("plugin.stopped");
    assert_eq!(stopped.kind, "plugin.stopped");
    assert_eq!(stopped.payload, expected);

    let unregistered = events.next().await.expect("plugin.tools_changed");
    assert_eq!(unregistered.kind, "plugin.tools_changed");
    assert_eq!(unregistered.payload, expected);
}

#[tokio::test]
async fn a_failed_start_publishes_its_reason_on_the_bus() {
    let dir = TempDir::new("plugin-bus-failure");
    let launcher = ScriptedLauncher::hello();
    launcher.fail_initialize.store(true, Ordering::SeqCst);
    let host = host(&dir, Arc::clone(&launcher));
    let bus = Arc::new(summrise_bus::Bus::open(dir.join("journal")).expect("the journal opens"));
    host.attach_bus(Arc::clone(&bus));
    let mut events = bus.subscribe(1).expect("the journal replays");

    let (status, tools) = host
        .add(&plugin_dir(&dir, "hello"))
        .await
        .expect("a failed handshake is a status, not a failed install");
    assert_eq!(status.state, PluginState::Failed);
    assert_eq!(tools, 0);

    let starting = events.next().await.expect("plugin.starting");
    assert_eq!(starting.kind, "plugin.starting");
    let failed = events.next().await.expect("plugin.failed");
    assert_eq!(failed.kind, "plugin.failed");
    assert_eq!(failed.payload["id"], "com.example.hello");
    assert_eq!(failed.payload["namespace"], "hello");
    assert!(
        failed.payload["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("handshake")),
        "the reason is the sentence the code already has: {:?}",
        failed.payload["reason"]
    );
}
