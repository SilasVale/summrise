//! The registry half: the on-disk record, its ordering and the reload path.

use std::fs;
use std::sync::atomic::Ordering;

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
async fn add_refuses_a_duplicate_a_missing_manifest_and_an_unresolvable_command() {
    let dir = TempDir::new("plugin-add-refusals");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let source = plugin_dir(&dir, "hello");
    host.add(&source).await.expect("the first add starts");

    let error = host.add(&source).await.expect_err("the namespace is taken");
    assert!(
        matches!(&error, PluginError::Duplicate { field, .. } if *field == "namespace"),
        "{error:?}"
    );

    let missing = dir.join("plugins").join("empty");
    fs::create_dir_all(&missing).expect("the directory is creatable");
    let error = host
        .add(&missing)
        .await
        .expect_err("there is no plugin.json");
    assert!(matches!(error, PluginError::Manifest { .. }), "{error:?}");

    let invalid = dir.join("plugins").join("invalid");
    fs::create_dir_all(&invalid).expect("the directory is creatable");
    let command = std::env::current_exe().unwrap().display().to_string();
    fs::write(
        invalid.join(MANIFEST_FILE),
        json!({
            "id": "com.example.invalid",
            "namespace": "Bad",
            "name": "Bad",
            "version": "0.1.0",
            "command": [command],
        })
        .to_string(),
    )
    .expect("the manifest is written");
    let error = host
        .add(&invalid)
        .await
        .expect_err("the namespace rule fails");
    assert!(matches!(error, PluginError::Manifest { .. }), "{error:?}");
    assert!(error.to_string().contains("namespace"), "{error}");

    let bad_command = dir.join("plugins").join("bad-command");
    fs::create_dir_all(&bad_command).expect("the directory is creatable");
    fs::write(
        bad_command.join(MANIFEST_FILE),
        json!({
            "id": "com.example.bad-command",
            "namespace": "bad-command",
            "name": "Bad command",
            "version": "0.1.0",
            "command": ["definitely-not-a-real-command-for-this-test"],
        })
        .to_string(),
    )
    .expect("the manifest is written");
    let error = host
        .add(&bad_command)
        .await
        .expect_err("a command that does not resolve is refused");
    assert!(
        matches!(&error, PluginError::CommandMissing { command } if command == "definitely-not-a-real-command-for-this-test"),
        "{error:?}"
    );

    assert_eq!(
        launcher.launches.load(Ordering::SeqCst),
        1,
        "only the valid plugin was started"
    );
    assert_eq!(host.list().await.len(), 1);
}

#[tokio::test]
async fn the_registry_is_written_atomically_and_sorted_by_namespace() {
    let dir = TempDir::new("plugin-registry");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    host.add(&plugin_dir(&dir, "zulu"))
        .await
        .expect("zulu starts");
    host.add(&plugin_dir(&dir, "alpha"))
        .await
        .expect("alpha starts");

    let data = dir.join("data");
    let registry: Value = serde_json::from_str(
        &fs::read_to_string(data.join("plugins.json")).expect("the registry is written"),
    )
    .expect("the registry is JSON");
    assert_eq!(registry["version"], 1);
    let namespaces: Vec<&str> = registry["plugins"]
        .as_array()
        .expect("plugins is an array")
        .iter()
        .map(|record| {
            record["manifest"]["namespace"]
                .as_str()
                .expect("a namespace")
        })
        .collect();
    assert_eq!(namespaces, ["alpha", "zulu"], "sorted by namespace");

    let leftovers: Vec<String> = fs::read_dir(&data)
        .expect("the data directory is readable")
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name != "plugins.json" && name != "logs")
        .collect();
    assert!(
        leftovers.is_empty(),
        "no temporary registry file is left behind: {leftovers:?}"
    );
}

#[tokio::test]
async fn load_lists_recorded_plugins_as_stopped_and_starts_them_with_start_all() {
    let dir = TempDir::new("plugin-load");
    let source = plugin_dir(&dir, "hello");
    write_registry(&dir, vec![record_for(&source)]);
    let launcher = ScriptedLauncher::hello();
    let host = host_with(&dir, Arc::clone(&launcher), test_options());

    let listed = host.list().await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, PluginState::Stopped);
    assert_eq!(listed[0].tools, 0);
    assert_eq!(
        launcher.launches.load(Ordering::SeqCst),
        0,
        "loading the registry starts nothing"
    );
    assert!(host
        .logs("hello", 10)
        .await
        .expect("a missing log is an empty read")
        .is_empty());

    host.start_all().await;
    assert!(
        wait_until(WAIT, || is_state(&host, "hello", PluginState::Running)).await,
        "start_all starts the recorded plugins: {:?}",
        host.status("hello")
    );
}
