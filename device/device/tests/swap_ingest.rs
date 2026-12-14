//! The app folds the stager's `swap.request.json` into the state document; the CLI never writes it.
//!
//! `--stage`/`--check-update` leave durable files (the staged pair and the request) and no state
//! write. This test drives the real binary over a data directory whose `state.json` the CLI never
//! touched: the app records `staged` at start from the request, then `applied` when the supervisor's
//! result appears, and the request staying on disk does not flip the document back to `staged`.

use std::fs::{self, File};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{json, Value};

/// A directory removed when the test ends, unique across parallel test binaries.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-device-swap-ingest-{}-{}-{label}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the fixture directory is creatable");
        TempDir(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A real device process that is killed and reaped when the test ends, including on a panic.
struct Running {
    child: Child,
    stderr: PathBuf,
    /// A known loopback port: the panel and MCP witnesses reach the real HTTP server rather than
    /// reading the journals behind it.
    port: u16,
}

impl Running {
    fn start(dir: &TempDir) -> Running {
        start_with(dir, &[])
    }

    /// A supervised-style start that claims a release, as the launcher's argv does.
    fn start_as(dir: &TempDir, version: &str) -> Running {
        let sha = "ab".repeat(32);
        start_with(
            dir,
            &[
                "--release-version",
                version,
                "--release-sha",
                &sha,
                "--release-channel",
                "canary",
            ],
        )
    }

    fn stderr_text(&self) -> String {
        fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    /// Wait until the state document satisfies `predicate`, or fail with the device's stderr.
    fn wait_for_state(
        &mut self,
        dir: &TempDir,
        what: &str,
        predicate: impl Fn(&serde_json::Value) -> bool,
    ) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if let Some(status) = self
                .child
                .try_wait()
                .expect("the child's status is readable")
            {
                panic!(
                    "the device exited ({status}) before it recorded {what}\n--- stderr ---\n{}",
                    self.stderr_text()
                );
            }
            if let Ok(text) = fs::read_to_string(dir.join("data").join("state.json")) {
                if let Ok(state) = serde_json::from_str::<serde_json::Value>(&text) {
                    if predicate(&state) {
                        return state;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!(
            "the device did not record {what} within 10s\n--- stderr ---\n{}",
            self.stderr_text()
        );
    }

    /// The real panel snapshot, over loopback HTTP, with no production hook in the fixture.
    /// The read needs this boot's panel token, which the S0/B5 bootstrap serves now that the
    /// server-rendered panel page retired (S4): ticket first, then a single-use redeem.
    async fn panel_snapshot(&self) -> Value {
        let http = reqwest::Client::new();
        let ticket: Value = http
            .get(format!(
                "http://127.0.0.1:{}/api/panel/bootstrap",
                self.port
            ))
            .send()
            .await
            .unwrap_or_else(|error| panic!("GET /api/panel/bootstrap is answered: {error}"))
            .text()
            .await
            .map(|body| serde_json::from_str::<Value>(&body).expect("the bootstrap ticket is JSON"))
            .unwrap_or_else(|error| panic!("the bootstrap answer is readable: {error}"));
        let ticket = ticket
            .get("ticket")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("the bootstrap answer carries a ticket: {ticket}"))
            .to_owned();
        let redeemed: Value = http
            .post(format!(
                "http://127.0.0.1:{}/api/panel/bootstrap/redeem",
                self.port
            ))
            .body(serde_json::json!({ "ticket": ticket }).to_string())
            .header("content-type", "application/json")
            .send()
            .await
            .unwrap_or_else(|error| panic!("POST bootstrap redeem is answered: {error}"))
            .text()
            .await
            .map(|body| serde_json::from_str::<Value>(&body).expect("the redeem answer is JSON"))
            .unwrap_or_else(|error| panic!("the redeem answer is readable: {error}"));
        let token = redeemed
            .get("panel_token")
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("the redeem answer carries the panel token: {redeemed}"))
            .to_owned();
        let response = http
            .get(format!("http://127.0.0.1:{}/api/panel", self.port))
            .header("x-summrise-panel", token)
            .send()
            .await
            .unwrap_or_else(|error| panic!("GET /api/panel is answered: {error}"));
        assert!(
            response.status().is_success(),
            "the panel answers: {}",
            response.status()
        );
        let body = response
            .text()
            .await
            .unwrap_or_else(|error| panic!("the panel answer is readable: {error}"));
        serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("the panel answer is JSON ({error}): {body}"))
    }

    /// The real MCP door, using the install token exactly as a product client does.
    async fn connect(&self) -> RunningService<RoleClient, ()> {
        let config = StreamableHttpClientTransportConfig::with_uri(format!(
            "http://127.0.0.1:{}/mcp",
            self.port
        ))
        .auth_header(token_hex());
        ().serve(StreamableHttpClientTransport::from_config(config))
            .await
            .unwrap_or_else(|error| panic!("the MCP client handshakes: {error}"))
    }

    fn stop(&mut self) {
        if self
            .child
            .try_wait()
            .expect("the child's status is readable")
            .is_none()
        {
            self.child.kill().expect("the app is killable");
        }
        self.child.wait().expect("the app is reaped");
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self
            .child
            .try_wait()
            .map(|status| status.is_none())
            .unwrap_or(true)
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Start the binary over `dir`, with whatever release flags the caller's argv adds.
fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port is free");
    listener.local_addr().expect("the port is known").port()
}

/// A fixed install token so the fixture can authenticate to the real MCP door.
fn token_hex() -> String {
    "5a".repeat(32)
}

fn start_with(dir: &TempDir, release: &[&str]) -> Running {
    let stderr = dir.join("device.err");
    let log = File::create(&stderr).expect("the log is created");
    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_summrise-device"))
        .arg("--install")
        .arg(dir.join("install"))
        .arg("--data")
        .arg(dir.join("data"))
        .arg("--port")
        .arg(port.to_string())
        .args(release)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(log))
        .spawn()
        .expect("the device binary starts");
    Running {
        child,
        stderr,
        port,
    }
}

/// The newest boot the device journalled for `version`, or a panic if it never appears.
fn wait_for_boot(dir: &TempDir, version: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = fs::read_to_string(dir.join("data").join("restarts.jsonl")) {
            if let Some(entry) = text.lines().rev().find_map(|line| {
                let entry: serde_json::Value = serde_json::from_str(line).ok()?;
                (entry["version"] == version).then_some(entry)
            }) {
                return entry;
            }
        }
        if Instant::now() >= deadline {
            panic!("the device did not journal a {version} boot within 10s");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The request the CLI writes, exactly as `summrise_device::update::request_swap` writes it.
fn write_request(install: &Path, version: &str, requested_at_ms: u64) {
    fs::create_dir_all(install).expect("the install directory is creatable");
    fs::write(
        install.join("swap.request.json"),
        serde_json::json!({
            "requested_at_ms": requested_at_ms,
            "version": version,
            "sha256": "b1946ac92492d2347c6235b4d2611184",
        })
        .to_string(),
    )
    .expect("the request is written");
}

/// The supervisor's answer, exactly as `summrise-launch` writes it.
fn write_result(install: &Path, outcome: &str, version: &str, at_ms: u64) {
    fs::write(
        install.join("swap.result.json"),
        serde_json::json!({
            "outcome": outcome,
            "version": version,
            "at_ms": at_ms,
        })
        .to_string(),
    )
    .expect("the result is written");
}

/// A result carrying the optional fields the launcher now writes: a free-text `reason` (which must
/// never reach an audit row) and a `reason_kind`, possibly one this build does not recognise.
fn write_result_full(
    install: &Path,
    outcome: &str,
    version: &str,
    at_ms: u64,
    reason: Option<&str>,
    reason_kind: Option<&str>,
) {
    fs::create_dir_all(install).expect("the install directory is creatable");
    let mut document = json!({
        "outcome": outcome,
        "version": version,
        "at_ms": at_ms,
    });
    if let Some(reason) = reason {
        document["reason"] = json!(reason);
    }
    if let Some(kind) = reason_kind {
        document["reason_kind"] = json!(kind);
    }
    fs::write(install.join("swap.result.json"), document.to_string())
        .expect("the result is written");
}

#[test]
fn the_app_records_the_request_as_staged_and_then_the_result_as_applied() {
    let dir = TempDir::new("staged-applied");
    let install = dir.join("install");
    // The stager already ran while no app was serving: the request is on disk before the start.
    write_request(&install, "2.0.4", 1_000);

    let mut device = Running::start(&dir);

    let staged = device.wait_for_state(&dir, "the stage", |state| {
        state["update"]["phase"] == "staged" && state["update"]["to"] == "2.0.4"
    });
    assert_eq!(
        staged["update"]["outcome"],
        serde_json::Value::Null,
        "a pending stage has no outcome yet: {staged}"
    );

    write_result(&install, "applied", "2.0.4", 1_001);
    let applied = device.wait_for_state(&dir, "the applied result", |state| {
        state["update"]["outcome"] == "applied" && state["update"]["phase"] == "idle"
    });
    assert_eq!(applied["update"]["to"], "2.0.4");
    assert_eq!(applied["update"]["lastResultAtMs"], 1_001);

    // The request file is still on disk (the supervisor removes it; this test does not). Repeated
    // polls must not turn the finished update back into `staged`.
    std::thread::sleep(Duration::from_millis(2_500));
    let after = fs::read_to_string(dir.join("data").join("state.json"))
        .expect("the state document is readable");
    let after: serde_json::Value = serde_json::from_str(&after).expect("the document is JSON");
    assert_eq!(
        after["update"]["outcome"], "applied",
        "a request the document already names is not recorded twice: {after}"
    );
    assert_eq!(
        after["update"]["phase"], "idle",
        "the finished swap is not downgraded to staged by a lingering request: {after}"
    );

    device.stop();
}

/// **THE VERSION CHANGE NO RESULT FILE NAMES IS STILL AN APPLY.** The versioned handoff
/// (`--install-version`/`--apply`) moves the pointer and restarts the app; it writes no
/// `swap.result.json`. The measured 9VH then read `applied to 0.3.273` two days and six starts
/// behind. This drives the real binary: the previous document names 0.3.288 (with an old apply),
/// the launcher starts 0.3.289, and the app records the apply at the boot moment its own restart
/// journal carries — the same instant, so the panel and the console cannot date it differently.
#[test]
fn a_new_release_start_records_the_apply_at_its_journalled_boot_moment() {
    let dir = TempDir::new("version-change");
    let mut first = Running::start_as(&dir, "0.3.288");
    first.wait_for_state(&dir, "the first release", |state| {
        state["install"]["version"] == "0.3.288"
    });
    first.stop();

    // The document the previous process left: the measured 9VH's old answer, unchanged by the
    // pointer move that has not started a process yet.
    let path = dir.join("data").join("state.json");
    let mut state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("the first document is readable"))
            .expect("the first document is JSON");
    state["update"] = serde_json::json!({
        "phase": "idle",
        "to": "0.3.273",
        "outcome": "applied",
        "lastResultAtMs": 1_793_819_465_957u64,
        "lastCheck": null,
    });
    fs::write(&path, state.to_string()).expect("the measured previous document is written");

    let mut second = Running::start_as(&dir, "0.3.289");
    let state = second.wait_for_state(&dir, "the apply of 0.3.289", |state| {
        state["install"]["version"] == "0.3.289"
            && state["update"]["to"] == "0.3.289"
            && state["update"]["outcome"] == "applied"
    });
    let boot = wait_for_boot(&dir, "0.3.289");
    assert_eq!(
        state["update"]["lastResultAtMs"], boot["at_ms"],
        "the apply's moment is the boot the restart journal records: {state} / {boot}"
    );
    assert_ne!(
        state["update"]["lastResultAtMs"],
        serde_json::json!(1_793_819_465_957u64),
        "the old apply's moment is not reused"
    );
    second.stop();
}

/// **THE ADDITIVE FIELD ON THE WIRE, NOT JUST IN THE JOURNAL.** The unit tests in `store.rs` prove
/// the writer; this drives the real binary and reads both doors that expose `updateEvents`: the
/// panel's loopback HTTP snapshot (`http.rs::panel_snapshot`) and the `state.get` capability over
/// rmcp's streamable-HTTP client (`capabilities/state.rs::call`). Removing either `"updateEvents"`
/// line, or the `tail_update_events` filter behind them, fails this test.
#[tokio::test]
async fn update_events_are_serialized_through_the_panel_and_state_wire() {
    let dir = TempDir::new("update-events-wire");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    fs::write(data.join("token"), format!("{}\n", token_hex()))
        .expect("the install token is minted before the device starts");

    // A real staged version gives the event both endpoints: `from` is the running version and `to`
    // is the one the request named.
    write_request(&install, "2.0.4", 1_000);
    let mut device = Running::start(&dir);
    device.wait_for_state(&dir, "the stage", |state| {
        state["update"]["phase"] == "staged" && state["update"]["to"] == "2.0.4"
    });

    // Eleven applies, one per real 1 s poll. One carries a reason kind this build does not know:
    // the whole result must still fold into state and emit an in-set `unspecified` row (A2).
    // Every result also carries a free-text `reason` that must never appear in an audit row.
    let secret = "never-copy-this-token-into-an-audit-row-8f3c1d";
    for i in 0..11u64 {
        let at_ms = 2_000 + i;
        let kind = (i == 5).then_some("a_future_launcher_code");
        write_result_full(&install, "applied", "2.0.4", at_ms, Some(secret), kind);
        device.wait_for_state(&dir, &format!("apply at {at_ms}"), move |state| {
            state["update"]["lastResultAtMs"] == at_ms
        });
    }

    let snapshot = device.panel_snapshot().await;
    assert!(
        snapshot["events"].as_array().is_some(),
        "the legacy tail is still present: {snapshot}"
    );
    let rows = snapshot["updateEvents"]
        .as_array()
        .expect("the panel exposes a parseable updateEvents array");
    assert_eq!(
        rows.len(),
        10,
        "EVENT_TAIL bounds the additive field even though 11 rows were emitted"
    );

    const CLOSED_EVENTS: [&str; 3] = ["update.check", "update.applied", "update.refused"];
    const CLOSED_OUTCOMES: [&str; 4] = ["checked", "applied", "refused", "rolled_back"];
    const CLOSED_REASONS: [&str; 9] = [
        "none",
        "request",
        "signature",
        "digest",
        "version",
        "health",
        "policy",
        "rollback",
        "unspecified",
    ];
    let mut stamps = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let object = row.as_object().expect("an object row");
        assert_eq!(object.len(), 8, "exact 8-key envelope: {row}");
        for key in [
            "event",
            "ts_ms",
            "from",
            "to",
            "sha256",
            "outcome",
            "reason_kind",
            "run_id",
        ] {
            assert!(object.contains_key(key), "the envelope names {key}: {row}");
        }
        assert_eq!(row["event"], "update.applied");
        assert!(CLOSED_EVENTS.contains(&row["event"].as_str().unwrap()));
        assert_eq!(row["outcome"], "applied");
        assert!(CLOSED_OUTCOMES.contains(&row["outcome"].as_str().unwrap()));
        let reason_kind = row["reason_kind"].as_str().expect("a string reason_kind");
        assert!(CLOSED_REASONS.contains(&reason_kind), "{row}");
        // Eleven events were emitted; the oldest (i=0) is outside the tail. i=5 is index 4 of the
        // retained ten, and must be the tolerated `unspecified`, not a parse failure.
        assert_eq!(
            reason_kind,
            if index == 4 { "unspecified" } else { "none" },
            "a future reason code maps into the closed set: {row}"
        );
        assert!(
            row["from"].is_string(),
            "the running version is named: {row}"
        );
        assert_eq!(row["to"], "2.0.4");
        assert!(
            row["sha256"].is_null()
                || row["sha256"]
                    .as_str()
                    .is_some_and(|digest| digest.len() == 64
                        && digest.bytes().all(|b| b.is_ascii_hexdigit())),
            "only a validated digest or null: {row}"
        );
        assert!(
            row["run_id"].is_null(),
            "an app reconcile invents no run id: {row}"
        );
        assert!(
            !row.to_string().contains(secret),
            "free text never reaches an audit row: {row}"
        );
        stamps.push(row["ts_ms"].as_u64().expect("a u64 timestamp"));
    }
    assert!(
        stamps.windows(2).all(|pair| pair[0] < pair[1]),
        "the tail is oldest first: {stamps:?}"
    );
    assert_eq!(stamps.last(), Some(&2_010), "the newest event is retained");
    assert!(
        !stamps.contains(&2_000),
        "the oldest of eleven is outside the tail"
    );
    assert!(
        !snapshot["updateEvents"].to_string().contains(secret),
        "no free text anywhere in the additive field"
    );

    // The same rows, read through `capabilities/state.rs` over the real MCP wire.
    let mut client = device.connect().await;
    let answer = client
        .call_tool(
            CallToolRequestParams::new("state.get")
                .with_arguments(json!({}).as_object().unwrap().clone()),
        )
        .await
        .expect("state.get is answered");
    assert_eq!(answer.is_error, Some(false), "state.get succeeds");
    let text = answer
        .content
        .iter()
        .find_map(|block| block.as_text())
        .expect("a text result")
        .text
        .as_str();
    let document: Value = serde_json::from_str(text).expect("state.get is one JSON document");
    assert_eq!(
        document["updateEvents"].as_array().expect("an array"),
        rows,
        "the state capability and the panel serve the same filtered view"
    );
    client.close().await.expect("the MCP client closes");
    device.stop();
}
