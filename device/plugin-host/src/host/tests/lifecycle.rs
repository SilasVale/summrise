//! The supervisor half: start, restart, backoff, removal and the whole-host stops.

use std::fs;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use serde_json::Value;
use summrise_core::plugins::MANIFEST_FILE;

use super::super::*;
use super::support::*;
use crate::test_support::host;
use crate::test_support::options as test_options;
use crate::test_support::plugin_dir;
use crate::test_support::wait_until;
use crate::test_support::ScriptedLauncher;
use crate::test_support::TempDir;

#[tokio::test]
async fn add_starts_the_plugin_advertises_its_tools_and_routes_a_call() {
    let dir = TempDir::new("plugin-add");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "hello");

    let (status, tools) = host.add(&source).await.expect("the plugin starts");
    assert_eq!(status.state, PluginState::Running);
    assert_eq!(status.namespace, "hello");
    assert_eq!(status.name, "hello plugin");
    assert_eq!(status.version, "0.1.0");
    assert_eq!(status.tools, 1);
    assert_eq!(tools, 1);
    assert_eq!(status.last_error, None);
    assert_eq!(
        status.path,
        fs::canonicalize(&source).unwrap().display().to_string()
    );

    let listed = host.list().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, PluginState::Running);
    assert_eq!(listed[0].tools, 1);

    let views = host.tools();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "hello.greet");
    assert_eq!(views[0].title.as_deref(), Some("Greet someone"));
    assert!(!views[0].destructive, "the plugin said it is read-only");
    assert_eq!(host.destructive("hello.greet"), Some(false));
    assert_eq!(host.destructive("hello.unknown"), None);
    assert_eq!(host.destructive("files.read"), None);
    assert!(host.is_running("hello"));
    assert!(!host.is_running("hello2"));

    // The plugin is sent its own tool name, not the namespaced one the device advertises.
    let text = host
        .call("hello.greet", json!({ "name": "Bob" }))
        .await
        .expect("the call reaches the scripted plugin");
    assert_eq!(text, "greet says hi Bob");
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 1);

    let registry =
        fs::read_to_string(dir.join("data").join("plugins.json")).expect("the registry is written");
    let registry: Value = serde_json::from_str(&registry).expect("the registry is JSON");
    assert_eq!(registry["version"], 1);
    assert_eq!(registry["plugins"][0]["manifest"]["namespace"], "hello");
    assert_eq!(registry["plugins"][0]["path"], status.path);
}

#[tokio::test]
async fn an_initialize_failure_returns_a_failed_status_and_writes_no_record() {
    let dir = TempDir::new("plugin-init-failure");
    let launcher = ScriptedLauncher::hello();
    launcher.fail_initialize.store(true, Ordering::SeqCst);
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "hello");

    let (status, tools) = host
        .add(&source)
        .await
        .expect("a plugin that will not start is a status, not a failed install");
    assert_eq!(status.state, PluginState::Failed);
    assert_eq!(tools, 0);
    assert!(
        status
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("handshake")),
        "the sentence names the handshake: {:?}",
        status.last_error
    );
    assert!(
        host.list().await.is_empty(),
        "a failed start is not recorded"
    );
    assert!(
        !dir.join("data").join("plugins.json").exists(),
        "nothing is promised for the next boot"
    );
    assert!(
        launcher.kills.load(Ordering::SeqCst) >= 1,
        "the child that failed its handshake is not left running"
    );
}

#[tokio::test]
async fn a_namespace_that_is_a_built_in_capability_is_refused_and_nothing_is_spawned() {
    let dir = TempDir::new("plugin-reserved-namespace");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "files");

    let error = host
        .add(&source)
        .await
        .expect_err("a plugin cannot take the files capability's namespace");
    assert!(
        matches!(&error, PluginError::ReservedNamespace { namespace } if namespace == "files"),
        "{error:?}"
    );
    assert_eq!(error.code(), "PLUGIN_NAMESPACE_RESERVED");
    assert!(error.to_string().contains("files"), "{error}");
    assert_eq!(
        launcher.launches.load(Ordering::SeqCst),
        0,
        "the reserved namespace is refused before a process is started"
    );
    assert!(host.list().await.is_empty());
}

#[tokio::test]
async fn a_recorded_plugin_that_collides_with_a_built_in_fails_instead_of_starting() {
    let dir = TempDir::new("plugin-builtin-collision");
    let source = plugin_dir(&dir, "files");
    write_registry(&dir, vec![record_for(&source)]);
    let launcher = ScriptedLauncher::new(vec![json!({
        "name": "read",
        "inputSchema": { "type": "object" }
    })]);
    let host = host_with(&dir, Arc::clone(&launcher), test_options());

    host.start_all().await;

    assert!(
        wait_until(WAIT, || is_state(&host, "files", PluginState::Failed)).await,
        "a hand-edited record cannot shadow files.read: {:?}",
        host.status("files")
    );
    let status = host.status("files").expect("the record is still listed");
    assert!(
        status
            .last_error
            .as_deref()
            .is_some_and(|error| error.contains("built-in capabilities")),
        "{:?}",
        status.last_error
    );
    assert!(
        host.tools().is_empty(),
        "a failed plugin advertises nothing"
    );
    assert!(launcher.kills.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn a_dead_plugin_leaves_the_catalogue_restarts_and_comes_back() {
    let dir = TempDir::new("plugin-crash-restart");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");
    host.start_all().await;
    assert_eq!(host.tools().len(), 1);

    // The peer stops, exactly as a crashed child's stdout would close.
    launcher.die.notify_one();

    assert!(
        wait_until(WAIT, || async {
            !is_state(&host, "hello", PluginState::Running).await
                || launcher.launches.load(Ordering::SeqCst) >= 2
        })
        .await,
        "the death is noticed: {:?}",
        host.status("hello")
    );
    assert!(
        wait_until(WAIT, || async {
            is_state(&host, "hello", PluginState::Running).await
                && launcher.launches.load(Ordering::SeqCst) >= 2
                && host.tools().len() == 1
        })
        .await,
        "the plugin comes back and its tools return: {:?}",
        host.status("hello")
    );

    let log = host
        .logs("hello", 200)
        .await
        .expect("the log is readable")
        .join("\n");
    assert!(log.contains("exited"), "the log has the death: {log}");
    assert!(log.contains("started"), "the log has the restart: {log}");
}

#[tokio::test]
async fn three_missed_pings_restart_the_plugin() {
    let dir = TempDir::new("plugin-health");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");
    host.start_all().await;

    launcher.ignore_pings.store(true, Ordering::SeqCst);
    assert!(
        wait_until(WAIT, || async {
            launcher.launches.load(Ordering::SeqCst) >= 2
        })
        .await,
        "three missed pings restart the plugin: {:?}",
        host.status("hello")
    );
    launcher.ignore_pings.store(false, Ordering::SeqCst);
    assert!(
        wait_until(WAIT, || async {
            is_state(&host, "hello", PluginState::Running).await
        })
        .await,
        "the restarted plugin is healthy: {:?}",
        host.status("hello")
    );

    let log = host.logs("hello", 200).await.expect("the log is readable");
    let log = log.join("\n");
    assert!(log.contains("ping 1/3 failed"), "{log}");
    assert!(log.contains("stopped answering pings"), "{log}");
}

#[tokio::test]
async fn remove_forgets_the_record_stops_the_process_and_never_deletes_the_source() {
    let dir = TempDir::new("plugin-remove");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the plugin starts");

    let status = host.remove("hello").await.expect("the plugin is removed");
    assert_eq!(status.state, PluginState::Stopped);
    assert!(host.list().await.is_empty());
    assert!(host.tools().is_empty());
    assert!(
        source.join(MANIFEST_FILE).is_file(),
        "removing forgets the record; the operator's files stay"
    );
    assert!(launcher.kills.load(Ordering::SeqCst) >= 1);

    let registry: Value = serde_json::from_str(
        &fs::read_to_string(dir.join("data").join("plugins.json")).expect("written"),
    )
    .expect("JSON");
    assert_eq!(
        registry["plugins"],
        json!([]),
        "the record is gone from the registry"
    );

    let error = host.remove("hello").await.expect_err("already removed");
    assert!(matches!(error, PluginError::NotFound { .. }), "{error:?}");
}

#[tokio::test]
async fn the_start_budget_fails_permanently_until_a_manual_restart_resets_it() {
    let dir = TempDir::new("plugin-start-budget");
    let source = plugin_dir(&dir, "hello");
    write_registry(&dir, vec![record_for(&source)]);
    let launcher = ScriptedLauncher::hello();
    launcher.fail_initialize.store(true, Ordering::SeqCst);
    let mut options = test_options();
    options.max_starts = 2;
    options.retry_base = Duration::from_millis(10);
    options.retry_cap = Duration::from_millis(20);
    let host = host_with(&dir, Arc::clone(&launcher), options);

    host.start_all().await;
    assert!(
        wait_until(WAIT, || async {
            launcher.launches.load(Ordering::SeqCst) >= 2
                && is_state(&host, "hello", PluginState::Failed).await
        })
        .await,
        "two failed starts exhaust the budget: {:?}",
        host.status("hello")
    );
    // Stay quiet for longer than the retry delay: the budget says stop, not retry forever.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        launcher.launches.load(Ordering::SeqCst),
        2,
        "a permanent failure does not keep spawning: {:?}",
        host.status("hello")
    );

    launcher.fail_initialize.store(false, Ordering::SeqCst);
    let status = host
        .restart("hello")
        .await
        .expect("a manual restart ignores the spent budget");
    assert_eq!(status.state, PluginState::Running);
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn an_empty_data_directory_is_an_empty_host() {
    let dir = TempDir::new("plugin-empty");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));

    assert!(host.list().await.is_empty());
    assert!(host.tools().is_empty());
    assert_eq!(host.destructive("hello.greet"), None);
    let error = host.logs("hello", 10).await.expect_err("no such plugin");
    assert!(matches!(error, PluginError::NotFound { .. }), "{error:?}");
}

#[tokio::test]
async fn stop_all_stops_every_plugin_and_leaves_no_live_child() {
    let dir = TempDir::new("plugin-stop-all");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    host.add(&plugin_dir(&dir, "alpha"))
        .await
        .expect("alpha starts");
    host.add(&plugin_dir(&dir, "beta"))
        .await
        .expect("beta starts");
    assert_eq!(host.tools().len(), 2);

    host.stop_all().await;

    for namespace in ["alpha", "beta"] {
        assert_eq!(
            host.status(namespace).map(|status| status.state),
            Some(PluginState::Stopped),
            "{namespace} is stopped"
        );
    }
    assert!(host.tools().is_empty());
    assert_eq!(
        launcher.kills.load(Ordering::SeqCst),
        2,
        "every child was killed"
    );

    host.stop_all().await; // idempotent
}
