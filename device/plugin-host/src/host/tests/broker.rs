//! The broker half: endpoint budgets, call tokens and the listener lifecycle around a start.

use std::collections::VecDeque;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;
use serde_json::Value;

use super::super::inner::prepare_broker_endpoint;
use super::super::*;
use super::support::*;
use crate::test_support::host;
use crate::test_support::options as test_options;
use crate::test_support::plugin_dir;
use crate::test_support::wait_until;
use crate::test_support::ScriptedLauncher;
use crate::test_support::TempDir;

struct SuccessExecutor(AtomicUsize);

#[async_trait::async_trait]
impl crate::ssh_exec::SshExecutor for SuccessExecutor {
    async fn exec(
        &self,
        _profile: &crate::ssh_profiles::SshProfile,
        _argv: &[String],
        _limits: crate::ssh_exec::ExecLimits,
    ) -> Result<crate::ssh_exec::ExecOutcome, crate::ssh_exec::ExecError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(crate::ssh_exec::ExecOutcome {
            exit_code: Some(0),
            stdout: "ok".to_owned(),
            stderr: String::new(),
            duration_ms: 1,
            stdout_truncated: false,
            stderr_truncated: false,
        })
    }
}

#[tokio::test]
async fn an_ssh_exec_plugin_gets_a_private_broker_and_call_token() {
    let dir = TempDir::new("plugin-broker");
    write_ssh_profiles(&dir);
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let status = host
        .add(&ssh_plugin_dir(&dir, "kiln"))
        .await
        .expect("the brokered plugin starts")
        .0;
    assert_eq!(status.state, PluginState::Running);

    let spec = launcher.specs().pop().expect("one launch spec");
    assert_eq!(spec.plugin_id.as_deref(), Some("com.example.kiln"));
    assert!(spec
        .capabilities
        .iter()
        .any(|capability| capability == "ssh.exec"));
    let endpoint = spec.broker_endpoint.expect("broker endpoint");
    let broker_token = spec.broker_token.clone().expect("broker token");
    assert!(!broker_token.is_empty());
    #[cfg(unix)]
    assert!(Path::new(&endpoint).exists(), "the broker listener is live");

    host.call("kiln.greet", json!({ "name": "Bob" }))
        .await
        .expect("the brokered tool call answers");
    let calls = launcher.calls.lock().unwrap().clone();
    let token = calls
        .last()
        .expect("one call")
        .pointer("/_meta/summrise_call")
        .and_then(Value::as_str)
        .expect("the host injected a call token");
    assert!(!token.is_empty());

    #[cfg(unix)]
    {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        use tokio::net::UnixStream;

        let request = json!({
            "kind": "ssh.exec",
            "broker_token": broker_token.clone(),
            "tool_name": "kiln.projects",
            "profile": "work-build",
            "argv": ["super-secret-argv"],
            "timeout_ms": 1000,
            "max_output_bytes": 1024,
            "call_token": "super-secret-call-token"
        });
        let mut stream = UnixStream::connect(&endpoint).await.unwrap();
        stream
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["ok"], false);
        let log = fs::read_to_string(dir.join("data/logs/plugin-kiln.log")).unwrap();
        assert!(log.contains("broker audit"), "{log}");
        assert!(log.contains("com.example.kiln"), "{log}");
        assert!(!log.contains("super-secret"), "{log}");
        assert!(!log.contains(&broker_token), "{log}");
    }

    host.stop_all().await;
    #[cfg(unix)]
    assert!(
        !Path::new(&endpoint).exists(),
        "stop closes and removes the broker"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn host_call_tokens_bind_tool_consent_and_replay() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    use tokio::net::UnixStream;

    async fn call(
        endpoint: &str,
        broker_token: &str,
        tool_name: &str,
        call_token: &str,
        argv: Vec<String>,
    ) -> Value {
        let request = json!({
            "kind": "ssh.exec",
            "broker_token": broker_token,
            "tool_name": tool_name,
            "profile": "work-build",
            "argv": argv,
            "timeout_ms": 1000,
            "max_output_bytes": 1024,
            "call_token": call_token
        });
        let mut stream = UnixStream::connect(endpoint).await.unwrap();
        stream
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let mut reader = tokio::io::BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        serde_json::from_str(&line).unwrap()
    }

    let dir = TempDir::new("plugin-broker-token-binding");
    write_ssh_profiles(&dir);
    let launcher = ScriptedLauncher::new(vec![
        json!({
            "name": "greet",
            "inputSchema": { "type": "object", "properties": { "name": { "type": "string" } } },
            "annotations": { "readOnlyHint": true, "destructiveHint": false }
        }),
        json!({
            "name": "build",
            "inputSchema": { "type": "object", "properties": { "name": { "type": "string" } } },
            "annotations": { "readOnlyHint": false, "destructiveHint": true }
        }),
    ]);
    let executor = Arc::new(SuccessExecutor(AtomicUsize::new(0)));
    let mut options = test_options();
    options.call_timeout = Duration::from_millis(50);
    let host = host_with(&dir, Arc::clone(&launcher), options);
    *host
        .inner
        .executor_override
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(executor.clone());
    host.add(&ssh_plugin_dir(&dir, "kiln")).await.unwrap();
    let spec = launcher.specs().pop().unwrap();
    let endpoint = spec.broker_endpoint.unwrap();
    let broker_token = spec.broker_token.unwrap();
    for name in ["one", "two", "three"] {
        host.call("kiln.greet", json!({ "name": name }))
            .await
            .unwrap();
    }
    host.call("kiln.build", json!({ "name": "build" }))
        .await
        .unwrap();
    let calls = launcher.calls.lock().unwrap().clone();
    let tokens: Vec<String> = calls
        .iter()
        .map(|call| call["_meta"]["summrise_call"].as_str().unwrap().to_owned())
        .collect();
    let command = std::env::current_exe().unwrap().display().to_string();
    let read = vec![
        command.clone(),
        "--json".to_owned(),
        "projects".to_owned(),
        "list".to_owned(),
    ];
    let destructive = vec![
        command,
        "--json".to_owned(),
        "build".to_owned(),
        "start".to_owned(),
    ];
    assert_eq!(
        call(
            &endpoint,
            &broker_token,
            "kiln.other",
            &tokens[0],
            read.clone()
        )
        .await["ok"],
        false
    );
    assert_eq!(executor.0.load(Ordering::SeqCst), 0);
    assert_eq!(
        call(
            &endpoint,
            &broker_token,
            "kiln.greet",
            &tokens[1],
            read.clone()
        )
        .await["ok"],
        true
    );
    assert_eq!(executor.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        call(
            &endpoint,
            &broker_token,
            "kiln.greet",
            &tokens[1],
            read.clone()
        )
        .await["ok"],
        false
    );
    assert_eq!(
        call(
            &endpoint,
            &broker_token,
            "kiln.greet",
            &tokens[2],
            destructive.clone()
        )
        .await["ok"],
        false
    );
    assert_eq!(executor.0.load(Ordering::SeqCst), 1);
    assert_eq!(
        call(
            &endpoint,
            &broker_token,
            "kiln.build",
            &tokens[3],
            destructive
        )
        .await["ok"],
        true
    );
    assert_eq!(executor.0.load(Ordering::SeqCst), 2);
    host.call("kiln.greet", json!({ "name": "expiry" }))
        .await
        .unwrap();
    let expired = launcher.calls.lock().unwrap()[4]["_meta"]["summrise_call"]
        .as_str()
        .unwrap()
        .to_owned();
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    assert_eq!(
        call(&endpoint, &broker_token, "kiln.greet", &expired, read).await["ok"],
        false
    );
    assert_eq!(executor.0.load(Ordering::SeqCst), 2);
    host.stop_all().await;
}

#[cfg(unix)]
#[tokio::test]
async fn stopping_during_start_closes_the_starting_broker() {
    let dir = TempDir::new("plugin-broker-stop-starting");
    let mut launcher = ScriptedLauncher::hello();
    Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
    let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
    host.start_all().await;
    assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
    let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    assert_eq!(host.status("kiln").unwrap().state, PluginState::Starting);
    host.stop_all().await;
    assert!(!Path::new(&endpoint).exists());
    assert_eq!(host.status("kiln").unwrap().state, PluginState::Stopped);
}

#[cfg(unix)]
#[tokio::test]
async fn dropping_the_host_during_start_closes_the_starting_broker() {
    let dir = TempDir::new("plugin-broker-drop-starting");
    let mut launcher = ScriptedLauncher::hello();
    Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
    let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
    host.start_all().await;
    assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
    let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    drop(host);
    assert!(wait_until(WAIT, || async { !Path::new(&endpoint).exists() }).await);
}

#[cfg(unix)]
#[tokio::test]
async fn restart_during_start_replaces_the_old_broker() {
    let dir = TempDir::new("plugin-broker-restart-starting");
    let mut launcher = ScriptedLauncher::hello();
    Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(200);
    let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
    host.start_all().await;
    assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
    let old_endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    let status = host.restart("kiln").await.unwrap();
    assert_eq!(status.state, PluginState::Running);
    let specs = launcher.specs();
    let new_endpoint = specs.last().unwrap().broker_endpoint.clone().unwrap();
    assert_ne!(old_endpoint, new_endpoint);
    assert!(!Path::new(&old_endpoint).exists());
    assert!(Path::new(&new_endpoint).exists());
    host.stop_all().await;
}

#[cfg(unix)]
#[test]
fn broker_endpoints_fit_the_unix_socket_path_limit() {
    // `sun_path` is a hard kernel limit (NUL included), so the endpoint is budgeted even when
    // the data directory alone is longer than a socket path may be.
    const SUN_PATH_MAX: usize = if cfg!(target_os = "linux") { 107 } else { 103 };
    let dir = TempDir::new("broker-endpoint-budget");
    let first = prepare_broker_endpoint(dir.as_ref(), "kiln").expect("an endpoint is chosen");
    let second = prepare_broker_endpoint(dir.as_ref(), "kiln").expect("an endpoint is chosen");
    assert!(first.len() <= SUN_PATH_MAX);
    assert!(
        Path::new(&first).starts_with(dir.join("run"))
            || Path::new(&first).starts_with(std::env::temp_dir()),
        "the endpoint is in the run directory or the short fallback: {first}"
    );
    assert_ne!(first, second, "each broker gets its own endpoint");

    let long = dir.join(&"d".repeat(120));
    match prepare_broker_endpoint(&long, "kiln") {
        Ok(endpoint) => assert!(endpoint.len() <= SUN_PATH_MAX),
        // A temp directory that is itself too long is refused with a sentence, not handed to
        // the kernel to fail with a bare `InvalidInput`.
        Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn starting_timeout_closes_the_broker_and_records_failure() {
    let dir = TempDir::new("plugin-broker-start-timeout");
    let mut launcher = ScriptedLauncher::hello();
    Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
    let mut options = test_options();
    options.startup_timeout = Duration::from_millis(50);
    options.ping_interval = Duration::from_millis(10);
    let host = recorded_broker_host(&dir, Arc::clone(&launcher), options);
    host.start_all().await;
    assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
    let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    assert!(wait_until(WAIT, || async { !Path::new(&endpoint).exists() }).await);
    assert_eq!(host.status("kiln").unwrap().state, PluginState::Failed);
}

#[cfg(unix)]
#[tokio::test]
async fn removing_during_start_closes_the_broker() {
    let dir = TempDir::new("plugin-broker-remove-starting");
    let mut launcher = ScriptedLauncher::hello();
    Arc::get_mut(&mut launcher).unwrap().initialize_delay = Duration::from_millis(500);
    let host = recorded_broker_host(&dir, Arc::clone(&launcher), test_options());
    host.start_all().await;
    assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
    let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    host.remove("kiln").await.unwrap();
    assert!(!Path::new(&endpoint).exists());
    assert!(host.status("kiln").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn a_late_direct_add_cannot_overwrite_a_newer_restart() {
    let dir = TempDir::new("plugin-broker-stale-add");
    write_ssh_profiles(&dir);
    let mut launcher = ScriptedLauncher::hello();
    {
        let inner = Arc::get_mut(&mut launcher).unwrap();
        inner.initialize_delays =
            Mutex::new(VecDeque::from([Duration::from_millis(400), Duration::ZERO]));
    }
    let host = Arc::new(host_with(&dir, Arc::clone(&launcher), test_options()));
    let source = ssh_plugin_dir(&dir, "kiln");
    let adding = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.add(&source).await })
    };
    assert!(wait_until(WAIT, || async { !launcher.specs().is_empty() }).await);
    let old_endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    host.restart("kiln").await.unwrap();
    let new_endpoint = launcher
        .specs()
        .last()
        .unwrap()
        .broker_endpoint
        .clone()
        .unwrap();
    adding.await.unwrap().unwrap();
    tokio::time::sleep(Duration::from_millis(450)).await;
    assert_eq!(host.status("kiln").unwrap().state, PluginState::Running);
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 2);
    assert!(!Path::new(&old_endpoint).exists());
    assert!(Path::new(&new_endpoint).exists());
    host.stop_all().await;
}

#[cfg(unix)]
#[tokio::test]
async fn broker_stops_before_the_mcp_shutdown_grace() {
    let dir = TempDir::new("plugin-broker-stop-order");
    write_ssh_profiles(&dir);
    let launcher = ScriptedLauncher::hello();
    let mut options = test_options();
    options.stop_grace = Duration::from_millis(500);
    let host = Arc::new(host_with(&dir, Arc::clone(&launcher), options));
    host.add(&ssh_plugin_dir(&dir, "kiln"))
        .await
        .expect("the brokered plugin starts");
    let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    let stopping = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.stop_all().await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!Path::new(&endpoint).exists(), "broker closes before grace");
    stopping.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn brokered_plugin_crash_closes_the_old_listener_before_restart() {
    let dir = TempDir::new("plugin-broker-crash");
    write_ssh_profiles(&dir);
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    host.add(&ssh_plugin_dir(&dir, "kiln")).await.unwrap();
    host.start_all().await;
    let old_endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    launcher.die.notify_one();
    assert!(
        wait_until(WAIT, || async {
            launcher.launches.load(Ordering::SeqCst) >= 2
        })
        .await
    );
    let specs = launcher.specs();
    let new_endpoint = specs.last().unwrap().broker_endpoint.clone().unwrap();
    assert_ne!(old_endpoint, new_endpoint);
    assert!(!Path::new(&old_endpoint).exists());
    assert!(Path::new(&new_endpoint).exists());
    host.stop_all().await;
}

#[cfg(unix)]
#[tokio::test]
async fn broker_closes_even_when_the_mcp_writer_is_blocked() {
    let dir = TempDir::new("plugin-broker-blocked-writer");
    write_ssh_profiles(&dir);
    let launcher = ScriptedLauncher::hello();
    launcher.block_after_list.store(true, Ordering::SeqCst);
    let host = Arc::new(host_with(&dir, Arc::clone(&launcher), test_options()));
    host.add(&ssh_plugin_dir(&dir, "kiln")).await.unwrap();
    let endpoint = launcher.specs()[0].broker_endpoint.clone().unwrap();
    let calling = {
        let host = Arc::clone(&host);
        tokio::spawn(async move {
            host.call("kiln.greet", json!({ "name": "x".repeat(1024 * 1024) }))
                .await
        })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    let stopping = {
        let host = Arc::clone(&host);
        tokio::spawn(async move { host.stop_all().await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !Path::new(&endpoint).exists(),
        "broker closes before writer shutdown"
    );
    calling.abort();
    stopping.abort();
}

#[tokio::test]
async fn a_plugin_without_capability_gets_no_broker_or_call_metadata() {
    let dir = TempDir::new("plugin-no-broker");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    host.add(&plugin_dir(&dir, "hello"))
        .await
        .expect("the plain plugin starts");
    let spec = launcher.specs().pop().expect("one launch spec");
    assert!(spec.broker_endpoint.is_none());
    assert!(spec.broker_token.is_none());
    assert!(spec.plugin_id.is_none());
    assert!(spec.capabilities.is_empty());
    assert!(spec.env.is_empty());

    host.call("hello.greet", json!({ "name": "Bob" }))
        .await
        .unwrap();
    let calls = launcher.calls.lock().unwrap().clone();
    assert!(calls.last().unwrap()["params"].get("_meta").is_none());
}

#[tokio::test]
async fn an_ssh_exec_plugin_without_a_profile_store_fails_before_launch() {
    let dir = TempDir::new("plugin-broker-no-profiles");
    let launcher = ScriptedLauncher::hello();
    let host = host(&dir, Arc::clone(&launcher));
    let (status, tools) = host
        .add(&ssh_plugin_dir(&dir, "kiln"))
        .await
        .expect("add reports the failed start");
    assert_eq!(status.state, PluginState::Failed);
    assert_eq!(tools, 0);
    assert_eq!(launcher.launches.load(Ordering::SeqCst), 0);
}
