//! The reachability monitor capability (design §4.5).
//!
//! A monitor is one `{id, kind, host, port, path?, expect?, interval_ms}` target and a loop that
//! probes it on its own timer. `tcp` asks whether a TCP connection can be made; `http` performs a
//! GET and is up when the status is below 500 and, when `expect` is set, the body contains that
//! text — a page that answers 200 with a login stub is DOWN when the caller said what it wanted to
//! see. The last [`SAMPLE_CAP`] samples stay in memory for the summary (`up_now`, `since_ms`,
//! `up_pct`, `drops`, `last_status`); the targets themselves are persisted to
//! `<data>/monitors.json` with an atomic rename, so a watch outlives a restart. A corrupt file is
//! quarantined to `monitors.json.bad` and the event is recorded in the device's `events.jsonl`;
//! the registry starts empty rather than guessing at a damaged list.
//!
//! Every tool this capability declares is non-destructive: `monitor.add` and `monitor.remove`
//! only configure (and persist) this capability's own target list, and `monitor.list`,
//! `monitor.probe` and `monitor.status` only observe. No monitor tool starts a process, writes
//! outside the capability's data file, or changes anything a later read cannot see.

mod model;
mod persist;
mod probe;
mod registry;

pub use model::*;
pub(crate) use persist::*;
pub(crate) use probe::*;
pub(crate) use registry::*;

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;

use crate::fsutil::create_new_sibling;

/// The most targets one device watches.
pub const MAX_TARGETS: usize = 16;

/// The declaration's cap: the schema and this implementation read the same number.
pub use summrise_core::capabilities::monitor::MIN_INTERVAL_MS;

/// How long a TCP connect may take before the probe is DOWN.
pub const TCP_TIMEOUT_MS: u64 = 3_000;

/// How long an HTTP probe may take (headers and the body it reads) before it is DOWN.
pub const HTTP_TIMEOUT_MS: u64 = 5_000;

/// How many probes one target retains in memory.
pub const SAMPLE_CAP: usize = 60;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use axum::{routing::get, Router};
    use serde_json::Value;
    use tokio::net::TcpListener;

    use super::*;
    use crate::test_support::TempDir;

    fn limits() -> Limits {
        Limits {
            max_targets: MAX_TARGETS,
            min_interval_ms: 100,
            tcp_timeout_ms: 500,
            http_timeout_ms: 250,
        }
    }

    fn registry(dir: &TempDir) -> Arc<MonitorRegistry> {
        Arc::new(MonitorRegistry::with_limits(&dir.join("data"), limits()))
    }

    fn tcp(port: u16) -> TargetSpec {
        TargetSpec::tcp("127.0.0.1", port, 100)
    }

    fn http(port: u16, path: &str, expect: Option<&str>) -> TargetSpec {
        TargetSpec::http("127.0.0.1", port, path, expect, 100)
    }

    async fn tcp_listener() -> (TcpListener, u16) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        (listener, port)
    }

    async fn closed_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        drop(listener);
        port
    }

    /// A real HTTP server whose pages all answer 200 with `body`.
    async fn http_server(body: &'static str) -> (u16, JoinHandle<()>) {
        let app = Router::new()
            .route("/", get(move || async move { body }))
            .route("/health", get(move || async move { body }));
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (port, server)
    }

    /// A server that accepts connections and never answers, so the HTTP probe must time out.
    async fn silent_server() -> (u16, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let port = listener.local_addr().expect("the bound address").port();
        let server = tokio::spawn(async move {
            let mut sockets = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                sockets.push(socket);
            }
        });
        (port, server)
    }

    #[tokio::test]
    async fn a_tcp_listener_is_up_and_a_closed_port_is_down() {
        let dir = TempDir::new("monitor-tcp");
        let registry = registry(&dir);
        registry.spawn();

        let (listener, port) = tcp_listener().await;
        let up = registry.add(tcp(port)).expect("a valid tcp target");
        let sample = registry.probe(&up.id).await.expect("the target is watched");
        assert!(sample.ok, "a listening socket accepts the connect");
        let latency = sample
            .latency_ms
            .expect("a connection that happened has a latency");
        assert!(
            latency < limits().tcp_timeout_ms,
            "a local connect is under the probe bound: {latency} ms"
        );
        assert!(sample.ts > 0);
        drop(listener);

        let port = closed_port().await;
        let down = registry
            .add(tcp(port))
            .expect("a valid tcp target on a closed port");
        let sample = registry
            .probe(&down.id)
            .await
            .expect("the target is watched");
        assert!(!sample.ok, "a refused connect is down");
        assert_eq!(
            sample.latency_ms, None,
            "a failed connect has no latency to report"
        );
    }

    #[tokio::test]
    async fn an_http_200_without_the_expected_text_is_down_only_when_expect_is_set() {
        let dir = TempDir::new("monitor-http-expect");
        let registry = registry(&dir);
        registry.spawn();
        let (port, server) = http_server("login page").await;

        let expected = registry
            .add(http(port, "/", Some("OpenWrt")))
            .expect("a valid http target");
        let sample = registry
            .probe(&expected.id)
            .await
            .expect("the target is watched");
        assert!(
            !sample.ok,
            "a 200 whose body does not contain the expected text is down"
        );
        let summary = registry
            .summary(&expected.id)
            .expect("the target has a summary");
        assert_eq!(
            summary.last_status,
            Some(200),
            "the status is recorded so the verdict can be explained"
        );
        assert_eq!(summary.up_now, Some(false));

        let plain = registry
            .add(http(port, "/health", None))
            .expect("a second path is a second target");
        let sample = registry
            .probe(&plain.id)
            .await
            .expect("the target is watched");
        assert!(
            sample.ok,
            "a 200 is up when the caller expected no particular text"
        );
        assert_eq!(
            registry
                .summary(&plain.id)
                .expect("the target has a summary")
                .last_status,
            Some(200)
        );
        server.abort();
    }

    #[tokio::test]
    async fn a_probe_returns_a_sample_within_its_timeout() {
        let dir = TempDir::new("monitor-timeout");
        let registry = registry(&dir);
        let (port, server) = silent_server().await;
        let target = registry
            .add(http(port, "/", None))
            .expect("a valid http target");

        let started = Instant::now();
        let sample = registry
            .probe(&target.id)
            .await
            .expect("a slow target still produces a sample");
        let elapsed = started.elapsed();

        assert!(!sample.ok, "a server that never answers is down");
        assert_eq!(sample.latency_ms, None);
        assert!(
            elapsed < Duration::from_secs(2),
            "the {} ms probe bound ends the wait: {elapsed:?}",
            limits().http_timeout_ms
        );
        assert!(sample.ts > 0);
        server.abort();
    }

    #[tokio::test]
    async fn list_and_status_have_the_documented_shape() {
        let dir = TempDir::new("monitor-shape");
        let registry = registry(&dir);
        let (listener, port) = tcp_listener().await;
        let target = registry.add(tcp(port)).expect("a valid target");
        let sample = registry
            .probe(&target.id)
            .await
            .expect("the target is watched");

        assert_eq!(
            registry.list(),
            vec![target.clone()],
            "list is the watched targets, in insertion order"
        );
        let summary = registry.summary(&target.id).expect("a summary");
        assert_eq!(summary.up_now, Some(true));
        assert_eq!(summary.up_pct, Some(100));
        assert_eq!(summary.drops, Some(0));
        assert_eq!(summary.since_ms, Some(sample.ts));
        assert_eq!(summary.last_status, None, "a tcp probe has no status");

        let status = serde_json::to_value(summary).expect("the summary serializes");
        let keys: Vec<&String> = status
            .as_object()
            .expect("the summary is an object")
            .keys()
            .collect();
        for key in ["up_now", "since_ms", "up_pct", "drops", "last_status"] {
            assert!(keys.iter().any(|present| *present == key), "{status}");
        }
        assert_eq!(keys.len(), 5, "the summary has exactly the documented keys");

        let wire = serde_json::to_value(&target).expect("the target serializes");
        assert_eq!(wire["id"], target.id);
        assert_eq!(wire["kind"], "tcp");
        assert_eq!(wire["host"], "127.0.0.1");
        assert_eq!(wire["port"], port);
        assert_eq!(wire["interval_ms"], 100);
        assert!(
            wire.get("path").is_none(),
            "an absent path is omitted from the persisted/wire form"
        );

        assert_eq!(registry.summary("unknown:1"), None);
        assert!(matches!(
            registry.probe("unknown:1").await,
            Err(MonitorError::UnknownTarget { .. })
        ));
        drop(listener);
    }

    #[tokio::test]
    async fn a_target_survives_a_registry_restart() {
        let dir = TempDir::new("monitor-restart");
        let data = dir.join("data");
        let target = {
            let registry = Arc::new(MonitorRegistry::with_limits(&data, limits()));
            registry.spawn();
            let (_listener, port) = tcp_listener().await;
            registry.add(tcp(port)).expect("a valid target")
        };

        let registry = Arc::new(MonitorRegistry::with_limits(&data, limits()));
        registry.spawn();
        assert_eq!(
            registry.list(),
            vec![target.clone()],
            "the target list is reloaded from monitors.json"
        );
        assert_eq!(
            registry.summary(&target.id),
            Some(Summary::default()),
            "samples are in-memory only; a restart starts a fresh series"
        );
    }

    #[tokio::test]
    async fn a_seventeenth_target_is_refused() {
        let dir = TempDir::new("monitor-cap");
        let registry = registry(&dir);
        for port in 1..=MAX_TARGETS as u16 {
            registry
                .add(tcp(port))
                .expect("targets up to the cap are accepted");
        }

        let error = registry
            .add(tcp(MAX_TARGETS as u16 + 1))
            .expect_err("a seventeenth target does not fit");
        assert!(
            matches!(error, MonitorError::TooManyTargets { max: MAX_TARGETS }),
            "{error:?}"
        );
        assert_eq!(registry.list().len(), MAX_TARGETS);
    }

    #[tokio::test]
    async fn a_corrupt_monitors_file_is_quarantined_and_the_registry_starts_empty() {
        let dir = TempDir::new("monitor-corrupt");
        let data = dir.join("data");
        fs::create_dir_all(&data).expect("the data directory is creatable");
        let corrupt = "{ this is not the target list";
        fs::write(data.join("monitors.json"), corrupt).expect("the corrupt fixture is written");

        let registry = Arc::new(MonitorRegistry::new(&data));

        assert!(
            registry.list().is_empty(),
            "a corrupt file starts an empty registry instead of a guessed list"
        );
        assert!(
            !data.join("monitors.json").exists(),
            "the corrupt file is moved out of the way"
        );
        assert_eq!(
            fs::read_to_string(data.join("monitors.json.bad"))
                .expect("the quarantine file is readable"),
            corrupt,
            "the evidence is kept, byte for byte"
        );

        let events = fs::read_to_string(data.join("events.jsonl")).expect("the event is recorded");
        let event: Value = serde_json::from_str(
            events
                .lines()
                .next()
                .expect("the quarantine writes one event line"),
        )
        .expect("the event is JSON");
        assert_eq!(event["event"], "monitors_quarantined");
        assert!(
            event["error"]
                .as_str()
                .is_some_and(|error| !error.is_empty()),
            "the event carries the reason: {event}"
        );

        let target = registry
            .add(TargetSpec::tcp("127.0.0.1", 9, MIN_INTERVAL_MS))
            .expect("the registry is usable after a quarantine");
        let persisted: Value = serde_json::from_str(
            &fs::read_to_string(data.join("monitors.json")).expect("a fresh file is written"),
        )
        .expect("the fresh file is JSON");
        assert_eq!(persisted["targets"][0]["id"], target.id);
    }

    #[test]
    fn the_caps_refuse_an_empty_host_a_short_interval_and_a_tcp_path() {
        let dir = TempDir::new("monitor-validation");
        let registry = Arc::new(MonitorRegistry::new(&dir.join("data")));

        let empty = registry
            .add(TargetSpec::tcp("   ", 80, MIN_INTERVAL_MS))
            .expect_err("an empty host names nothing");
        assert!(matches!(empty, MonitorError::EmptyHost), "{empty:?}");

        let short = registry
            .add(TargetSpec::tcp("127.0.0.1", 80, MIN_INTERVAL_MS - 1))
            .expect_err("the production minimum is five seconds");
        assert!(
            matches!(
                short,
                MonitorError::IntervalTooShort {
                    interval_ms: 4_999,
                    min: MIN_INTERVAL_MS
                }
            ),
            "{short:?}"
        );

        let zero = registry
            .add(TargetSpec::tcp("127.0.0.1", 0, MIN_INTERVAL_MS))
            .expect_err("port zero names no service");
        assert!(
            matches!(zero, MonitorError::InvalidPort { port: 0 }),
            "{zero:?}"
        );

        let mut with_path = TargetSpec::tcp("127.0.0.1", 80, MIN_INTERVAL_MS);
        with_path.path = Some("/".to_owned());
        let path = registry
            .add(with_path)
            .expect_err("a tcp probe does not request a path");
        assert!(matches!(path, MonitorError::TcpTakesNoPath), "{path:?}");
    }

    #[tokio::test]
    async fn the_scheduled_loop_probes_without_a_call() {
        let dir = TempDir::new("monitor-loop");
        let registry = registry(&dir);
        registry.spawn();
        let (_listener, port) = tcp_listener().await;
        let target = registry.add(tcp(port)).expect("a valid target");

        let deadline = Instant::now() + Duration::from_secs(5);
        while registry
            .summary(&target.id)
            .and_then(|summary| summary.up_now)
            != Some(true)
        {
            assert!(
                Instant::now() < deadline,
                "the 100 ms loop probes on its own"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            registry
                .summary(&target.id)
                .expect("a summary")
                .since_ms
                .is_some(),
            "the first probe starts the current state's clock"
        );

        assert!(
            matches!(registry.remove(&target.id), Ok(true)),
            "the removal reports that a watch existed"
        );
        assert_eq!(registry.summary(&target.id), None);
        assert!(
            matches!(registry.remove(&target.id), Ok(false)),
            "removing a target twice is an honest no-op"
        );
    }

    #[test]
    fn the_series_keeps_the_newest_sixty_samples() {
        let mut samples = VecDeque::new();
        for index in 0..SAMPLE_CAP as u64 + 5 {
            push_sample(
                &mut samples,
                Sample {
                    ts: index + 1,
                    ok: true,
                    latency_ms: Some(1),
                    status: None,
                },
            );
        }

        assert_eq!(samples.len(), SAMPLE_CAP);
        assert_eq!(samples.front().expect("a sample").ts, 6);
        assert_eq!(samples.back().expect("a sample").ts, 65);
    }

    #[test]
    fn the_summary_counts_drops_and_the_current_run_start() {
        let mut samples = VecDeque::new();
        for (ts, ok, status) in [
            (1_000, true, None),
            (2_000, true, None),
            (3_000, false, Some(503)),
            (4_000, true, None),
            (5_000, false, Some(200)),
        ] {
            push_sample(
                &mut samples,
                Sample {
                    ts,
                    ok,
                    latency_ms: ok.then_some(5),
                    status,
                },
            );
        }

        let summary = summarize(&samples);
        assert_eq!(summary.up_now, Some(false));
        assert_eq!(
            summary.since_ms,
            Some(5_000),
            "the current down run began at the newest flip"
        );
        assert_eq!(summary.up_pct, Some(60), "three of five probes answered");
        assert_eq!(summary.drops, Some(2), "up→down twice: at 3 s and at 5 s");
        assert_eq!(summary.last_status, Some(200));
    }

    #[test]
    fn a_target_id_names_the_address_and_its_path() {
        let tcp = target_from_spec(
            TargetSpec::tcp("LOCALHOST", 80, MIN_INTERVAL_MS),
            Limits::default(),
        )
        .expect("a valid tcp target");
        assert_eq!(tcp.id, "localhost:80");

        let http = target_from_spec(
            TargetSpec::http("127.0.0.1", 80, "health", None, MIN_INTERVAL_MS),
            Limits::default(),
        )
        .expect("a valid http target");
        assert_eq!(http.id, "127.0.0.1:80/health");
        assert_eq!(http.path.as_deref(), Some("/health"));
    }
}

// ---------------------------------------------------------------------------------------------
// The declaration's implementation: the device side of `summrise_core::capabilities::monitor`.
// ---------------------------------------------------------------------------------------------

use serde_json::{Map, Value};

use crate::mcp::{parse, ToolError};
use summrise_core::capabilities::monitor::CAPABILITY;

/// Whether `tool` is one this capability declares.
pub fn owns(tool: &str) -> bool {
    CAPABILITY
        .tools
        .iter()
        .any(|declared| declared.name == tool)
}

/// Every tool this capability declares, for the registry-alignment test.
#[cfg(test)]
pub fn names() -> impl Iterator<Item = &'static str> {
    CAPABILITY.tools.iter().map(|tool| tool.name)
}

/// Run one of this capability's tools against the watch registry.
pub async fn call(
    monitors: &std::sync::Arc<MonitorRegistry>,
    tool: &str,
    arguments: Map<String, Value>,
) -> Result<String, ToolError> {
    match tool {
        "monitor.add" => {
            let arguments: MonitorAddArgs = parse(arguments, tool)?;
            let target = monitors
                .add(TargetSpec {
                    kind: arguments.kind,
                    host: arguments.host,
                    port: arguments.port,
                    path: arguments.path,
                    expect: arguments.expect,
                    interval_ms: arguments.interval_ms,
                })
                .map_err(|error| refused(tool, error))?;
            Ok(json!(target).to_string())
        }
        "monitor.remove" => {
            let arguments: MonitorIdArgs = parse(arguments, tool)?;
            let removed = monitors
                .remove(&arguments.id)
                .map_err(|error| refused(tool, error))?;
            Ok(json!({ "removed": removed }).to_string())
        }
        "monitor.list" => {
            let targets: Vec<Value> = monitors
                .list()
                .iter()
                .map(|target| {
                    json!({
                        "id": target.id,
                        "kind": target.kind,
                        "host": target.host,
                        "port": target.port,
                        "path": target.path,
                        "expect": target.expect,
                        "interval_ms": target.interval_ms,
                        "summary": monitors.summary(&target.id).unwrap_or_default(),
                    })
                })
                .collect();
            Ok(Value::Array(targets).to_string())
        }
        "monitor.probe" => {
            let arguments: MonitorIdArgs = parse(arguments, tool)?;
            let sample = monitors
                .probe(&arguments.id)
                .await
                .map_err(|error| refused(tool, error))?;
            Ok(json!(sample).to_string())
        }
        "monitor.status" => {
            let arguments: MonitorIdArgs = parse(arguments, tool)?;
            let summary = monitors.summary(&arguments.id).ok_or_else(|| {
                refused(
                    tool,
                    MonitorError::UnknownTarget {
                        id: arguments.id.clone(),
                    },
                )
            })?;
            Ok(json!(summary).to_string())
        }
        other => Err(ToolError::Internal(format!(
            "{other}: the monitor capability does not declare this tool"
        ))),
    }
}

fn refused(tool: &str, error: impl std::fmt::Display) -> ToolError {
    ToolError::Refused(format!("{tool}: {error}"))
}

/// The arguments `monitor.add` takes.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MonitorAddArgs {
    kind: Kind,
    host: String,
    port: u16,
    path: Option<String>,
    expect: Option<String>,
    interval_ms: u64,
}

/// The arguments `monitor.remove`, `monitor.probe` and `monitor.status` take.
#[allow(dead_code)] // constructed by serde, never by code
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MonitorIdArgs {
    id: String,
}
