//! Real-binary integration gate for restart-safe `runs.exec` (Task 7).
//!
//! The unit proofs in `capabilities/runs.rs` simulate a restart by dropping a registry and building
//! a new one over the same `<data>`. This file proves the stronger claim against the *product*:
//! `summrise-device` is spawned, its only process is killed, and a NEW process is spawned on the
//! same `<data>` and workspace. A client that lost the first response and reconnects gets the
//! original id back with `state: "unknown"` and no fabricated output, and no second process ran.
//!
//! Everything here goes through the public MCP wire (`runs.exec`, `runs.get`, `files.read`,
//! `txn.begin`) driven by `rmcp`'s own streamable-HTTP client with the install token as bearer, or
//! through filesystem bytes the test reads directly under its private temp `<data>`. There is no
//! `lib.rs` to import: no crate-internal type or `pub(crate)` constant is used, and the ledger
//! filenames are spelled literally.
//!
//! Windows-native behavior is not exercised by this file (`#![cfg(unix)]`); the Windows targets get
//! a compile-only check, never a native run.

#![cfg(unix)]

use std::collections::HashMap;
use std::fs::{self, File};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{json, Value};

/// How long the device may take to answer `/api/health` after it is spawned.
const START_TIMEOUT: Duration = Duration::from_secs(20);

/// The install token the fixture mints: 32 bytes as 64 hex characters, the shape the installer
/// writes. This is fixture entropy, not a secret — it guards one loopback port for one test.
const TOKEN: [u8; 32] = [0x4d; 32];

static NEXT: AtomicU32 = AtomicU32::new(0);

fn token_hex() -> String {
    TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A uniquely named directory under the system temp directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> TempDir {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-runs-restart-{}-{nanos}-{}-{label}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the fixture directory is creatable");
        TempDir(path)
    }

    fn join(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The stable paths that both device processes of one restart share. The install and data
/// directories are minted once; only the device process on top of them changes.
struct Fixture {
    dir: TempDir,
    install: PathBuf,
    data: PathBuf,
    workspace: PathBuf,
}

impl Fixture {
    fn new(label: &str) -> Fixture {
        let dir = TempDir::new(label);
        let install = dir.join("install");
        let data = dir.join("data");
        for path in [&install, &data] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        fs::write(data.join("token"), format!("{}\n", token_hex()))
            .expect("the install token is minted");

        // This integration gate is not about approvals: relax the ask list so the real binary
        // runs the ask tools (`runs.exec`, `host.restart`, ...) without a connected local page.
        fs::write(
            data.join("approval-policy.json"),
            r#"{"v":1,"revision":1,"updated_at_ms":1,"default":{"ask_tools":[],"browser_actions":"allow"},"clients":{}}"#,
        )
        .expect("the fixture approval policy is written");

        let workspace = data.join("workspace");
        Fixture {
            dir,
            install,
            data,
            workspace,
        }
    }
}

/// One running `summrise-device`, bound to a fixture's install/data and its own loopback port.
struct Device {
    child: Child,
    port: u16,
    stderr: PathBuf,
}

impl Device {
    fn start(fixture: &Fixture, label: &str) -> Device {
        let logs = fixture.dir.join(format!("logs-{label}"));
        fs::create_dir_all(&logs).expect("the log directory is creatable");
        let stderr_path = logs.join("device.err");
        let stdout = File::create(logs.join("device.out")).expect("the stdout log is created");
        let stderr = File::create(&stderr_path).expect("the stderr log is created");

        let port = free_port();
        let child = Command::new(env!("CARGO_BIN_EXE_summrise-device"))
            .arg("--install")
            .arg(&fixture.install)
            .arg("--data")
            .arg(&fixture.data)
            .arg("--port")
            .arg(port.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .spawn()
            .unwrap_or_else(|error| panic!("cannot start the device binary: {error}"));

        Device {
            child,
            port,
            stderr: stderr_path,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn stderr_text(&self) -> String {
        fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    /// Poll health until the app serves. A failed start carries the device's stderr, which is where
    /// a bad argument, an unparsable token file or a held single-instance lock says why.
    async fn wait_healthy(&self, http: &reqwest::Client) {
        let deadline = Instant::now() + START_TIMEOUT;
        let mut last = String::new();
        while Instant::now() < deadline {
            match http.get(self.url("/api/health")).send().await {
                Ok(response) if response.status().is_success() => match response.text().await {
                    Ok(body) => match serde_json::from_str::<Value>(&body) {
                        Ok(health) if health["status"] == "ok" => return,
                        Ok(_) => last = format!("health is not ok yet: {body}"),
                        Err(error) => last = format!("health is not JSON ({error}): {body}"),
                    },
                    Err(error) => last = format!("the health body is unreadable: {error}"),
                },
                Ok(response) => last = format!("/api/health answered {}", response.status()),
                Err(error) => last = format!("/api/health is not up yet: {error}"),
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "the device did not answer /api/health within {}s ({last})\n--- device stderr ---\n{}",
            START_TIMEOUT.as_secs(),
            self.stderr_text()
        );
    }

    /// Connect rmcp's own streamable-HTTP client with the install token as its bearer and the
    /// v2.2.16 AI hard-contract identity headers a product client sends on every request.
    async fn connect(&self) -> RunningService<RoleClient, ()> {
        let mut custom_headers = HashMap::new();
        for (name, value) in [
            ("x-summrise-client-id", "runs-restart"),
            ("x-summrise-client-name", "Runs restart wire"),
            ("x-summrise-client-version", "0.1.0"),
        ] {
            custom_headers.insert(
                reqwest::header::HeaderName::from_static(name),
                reqwest::header::HeaderValue::from_static(value),
            );
        }
        let mut config = StreamableHttpClientTransportConfig::with_uri(self.url("/mcp"))
            .auth_header(token_hex());
        config.custom_headers = custom_headers;
        ().serve(StreamableHttpClientTransport::from_config(config))
            .await
            .unwrap_or_else(|error| {
                panic!("rmcp's client cannot complete the MCP handshake: {error}")
            })
    }

    /// Kill the process and reap it, releasing the fixture's single-instance lock before another
    /// device starts on the same `<data>`.
    fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.kill();
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
    listener.local_addr().expect("the port is known").port()
}

/// One `tools/call`, with the arguments the tool's schema names.
async fn call(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    arguments: Value,
) -> CallToolResult {
    client
        .call_tool(
            CallToolRequestParams::new(tool).with_arguments(
                arguments
                    .as_object()
                    .unwrap_or_else(|| panic!("{tool}'s arguments are an object: {arguments}"))
                    .clone(),
            ),
        )
        .await
        .unwrap_or_else(|error| panic!("tools/call {tool} is answered: {error}"))
}

/// The single text block a successful tool result carries.
fn text_of(result: &CallToolResult) -> &str {
    result
        .content
        .iter()
        .find_map(|block| block.as_text())
        .map(|text| text.text.as_str())
        .unwrap_or_else(|| panic!("a text result: {result:?}"))
}

/// A successful tool call whose text is a JSON document. Machine calls need working context,
/// so `task.begin` is the first call on every fresh device (the Task API is the AI language).
async fn answer(
    client: &RunningService<RoleClient, ()>,
    tool: &'static str,
    arguments: Value,
) -> Value {
    let result = call(client, tool, arguments).await;
    assert_eq!(result.is_error, Some(false), "{tool} answered: {result:?}");
    serde_json::from_str(text_of(&result))
        .unwrap_or_else(|error| panic!("{tool} answered JSON: {error} ({})", text_of(&result)))
}

/// Begin a task; the following bare calls ride the connection's current task.
async fn begin_task(client: &RunningService<RoleClient, ()>) -> String {
    let begun = call(
        client,
        "task.begin",
        json!({ "title": "restart-safe runs proof" }),
    )
    .await;
    assert_eq!(
        begun.is_error,
        Some(false),
        "task.begin answered: {begun:?}"
    );
    let begun: Value = serde_json::from_str(text_of(&begun)).expect("task.begin answers JSON");
    begun["task_id"]
        .as_str()
        .expect("task.begin answers a task id")
        .to_owned()
}

/// `files.read` returns raw bytes as text, not a JSON document.
async fn read_text(client: &RunningService<RoleClient, ()>, path: &str) -> String {
    let result = call(client, "files.read", json!({ "path": path })).await;
    assert_eq!(
        result.is_error,
        Some(false),
        "files.read {path} answered: {result:?}"
    );
    text_of(&result).to_owned()
}

/// The counter command appends one line to `counter` in the files root (`<data>/workspace`). Its
/// line count is the number of processes that actually ran.
fn counter_exec() -> Value {
    json!({
        "command": "sh",
        "args": ["-c", "printf 'x\\n' >> counter"],
        "idempotency_key": "k",
        "wait": true,
    })
}

#[tokio::test]
async fn a_key_survives_a_restart_without_a_second_spawn() {
    let fixture = Fixture::new("one-spawn");

    // First process: the keyed exec spawns the only process and completes.
    let mut first = Device::start(&fixture, "first");
    let http = reqwest::Client::new();
    first.wait_healthy(&http).await;
    assert!(
        fixture.workspace.is_dir(),
        "the device creates the files root at startup"
    );
    let client = first.connect().await;
    begin_task(&client).await;
    let first_answer = answer(&client, "runs.exec", counter_exec()).await;
    let original_id = first_answer["id"]
        .as_str()
        .expect("a completed run names its id")
        .to_owned();
    assert_eq!(
        first_answer["exit_code"],
        json!(0),
        "the first run actually completed"
    );
    assert_eq!(
        read_text(&client, "counter").await,
        "x\n",
        "the first call spawned exactly once"
    );
    client
        .cancel()
        .await
        .expect("the first client closes cleanly");

    // A real kill, not a drop of an in-memory registry: the single-instance lock is released.
    first.kill();

    // NEW process on the SAME <data> and workspace. Only the durable ledger remembers the key.
    let second = Device::start(&fixture, "second");
    second.wait_healthy(&http).await;
    let client = second.connect().await;
    begin_task(&client).await;
    let replay = answer(&client, "runs.exec", counter_exec()).await;
    assert_eq!(
        replay,
        json!({ "id": &original_id, "state": "unknown", "replayed": true }),
        "a durable-only replay is exactly the original id, unknown state, with no exit/output/duration"
    );

    // The counter is still one line: the retry did not spawn a second process.
    assert_eq!(
        read_text(&client, "counter").await,
        "x\n",
        "a killed-and-restarted device never spawns a second process for a replayed key"
    );

    // The replay claims no outcome; `runs.get` is the documented path to the real one.
    // `runs.get` is a read-only lookup and does not take a transaction argument.
    let row = answer(&client, "runs.get", json!({ "id": &original_id })).await;
    assert_eq!(row["id"], json!(&original_id));
    assert_eq!(
        row["exit_code"],
        json!(0),
        "the durable row holds the run's real exit status"
    );

    client
        .cancel()
        .await
        .expect("the second client closes cleanly");
}

#[tokio::test]
async fn the_ledger_contains_only_digests() {
    let fixture = Fixture::new("digests-only");
    let device = Device::start(&fixture, "digests");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let client = device.connect().await;
    begin_task(&client).await;

    let secret_key = "digest-only-secret-key";
    let result = answer(
        &client,
        "runs.exec",
        json!({
            "command": "sh",
            "args": ["-c", "printf srm_digest_secret"],
            "idempotency_key": secret_key,
            "wait": true,
        }),
    )
    .await;
    assert_eq!(result["exit_code"], json!(0));

    // Read the at-rest bytes directly: the test owns the temp <data> tree.
    let ledger_text = fs::read_to_string(fixture.data.join("runs-dedupe.jsonl"))
        .expect("the ledger file exists after a keyed accept");
    let lines: Vec<&str> = ledger_text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(lines.len(), 1, "one keyed accept writes exactly one row");
    let row: Value = serde_json::from_str(lines[0]).expect("a ledger line is JSON");
    let object = row.as_object().expect("a ledger row is an object");
    let mut fields: Vec<&str> = object.keys().map(String::as_str).collect();
    fields.sort_unstable();
    assert_eq!(
        fields,
        ["accepted_at_ms", "id", "key_sha256", "request_sha256", "v"],
        "a row has exactly five fields and no raw request field"
    );
    for forbidden in ["key", "command", "args", "env", "output"] {
        assert!(
            !object.contains_key(forbidden),
            "no {forbidden} field reaches the ledger"
        );
    }
    assert_eq!(row["v"], json!(1));
    for field in ["key_sha256", "request_sha256"] {
        let digest = row[field].as_str().expect("a digest string");
        assert_eq!(digest.len(), 64, "{field} is 64 hex characters");
        assert!(
            digest
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{field} is lowercase hex: {digest}"
        );
    }
    assert!(
        !ledger_text.contains(secret_key),
        "the raw key is not stored"
    );
    assert!(
        !ledger_text.contains("srm_digest_secret"),
        "no command output is stored"
    );
    assert!(!ledger_text.contains("printf"), "no command text is stored");

    client.cancel().await.expect("the client closes cleanly");
}

#[tokio::test]
async fn no_key_or_env_value_is_written_to_disk() {
    let fixture = Fixture::new("secret-at-rest");
    let device = Device::start(&fixture, "secret");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let client = device.connect().await;
    begin_task(&client).await;

    let result = answer(
        &client,
        "runs.exec",
        json!({
            "command": "sh",
            "args": ["-c", "true"],
            "env": { "TOKEN": "srm_env_secret" },
            "idempotency_key": "srm_key_secret",
            "wait": true,
        }),
    )
    .await;
    assert_eq!(result["exit_code"], json!(0));

    // Neither the wire answer nor the at-rest bytes carry the key or the environment value.
    let answer_text = result.to_string();
    assert!(!answer_text.contains("srm_key_secret"));
    assert!(!answer_text.contains("srm_env_secret"));

    // Scan both ledger files and the durable history for the two secret-shaped literals.
    let mut at_rest = String::new();
    for name in ["runs-dedupe.jsonl", "runs-dedupe.1.jsonl", "runs.jsonl"] {
        let path = fixture.data.join(name);
        if path.exists() {
            at_rest.push_str(&fs::read_to_string(&path).expect("a data file is readable"));
        }
    }
    assert!(
        !at_rest.contains("srm_key_secret"),
        "the raw idempotency key is never persisted"
    );
    assert!(
        !at_rest.contains("srm_env_secret"),
        "the environment value is never persisted"
    );

    // Every ledger line is still exactly the digest-only five-field shape.
    let ledger_text =
        fs::read_to_string(fixture.data.join("runs-dedupe.jsonl")).expect("the ledger exists");
    for line in ledger_text.lines().filter(|line| !line.trim().is_empty()) {
        let row: Value = serde_json::from_str(line).expect("a ledger line is JSON");
        assert_eq!(
            row.as_object().expect("a ledger row is an object").len(),
            5,
            "digest-only fields only"
        );
    }

    client.cancel().await.expect("the client closes cleanly");
}

#[tokio::test]
async fn an_evicted_key_is_no_longer_replayed() {
    let fixture = Fixture::new("eviction");
    let device = Device::start(&fixture, "eviction");
    let http = reqwest::Client::new();
    device.wait_healthy(&http).await;
    let client = device.connect().await;
    let mut task_id = begin_task(&client).await;

    // The first keyed accept is the oldest row, the one a >512 fill will evict.
    let oldest = answer(
        &client,
        "runs.exec",
        json!({
            "command": "true",
            "idempotency_key": "evict-oldest",
            "wait": false,
        }),
    )
    .await;
    let oldest_id = oldest["id"]
        .as_str()
        .expect("an accepted run names its id")
        .to_owned();
    assert_eq!(oldest["state"], json!("accepted"));

    // Capture its key digest from the ledger before rotation, without computing it ourselves.
    let first_ledger = fs::read_to_string(fixture.data.join("runs-dedupe.jsonl"))
        .expect("the ledger exists after the first accept");
    let first_line = first_ledger
        .lines()
        .find(|line| !line.trim().is_empty())
        .expect("one ledger row");
    let first_row: Value = serde_json::from_str(first_line).expect("a ledger row is JSON");
    let oldest_digest = first_row["key_sha256"]
        .as_str()
        .expect("a key digest")
        .to_owned();

    // Fill past the 512-row bound with distinct keys. A task may attribute at most 32
    // sessions, so rotate to a fresh task every 16 runs.
    for i in 0..512 {
        if i > 0 && i % 16 == 0 {
            let ended = call(
                &client,
                "task.end",
                json!({ "task_id": &task_id, "outcome": "completed" }),
            )
            .await;
            assert_eq!(
                ended.is_error,
                Some(false),
                "a full task ends cleanly: {}",
                text_of(&ended)
            );
            task_id = begin_task(&client).await;
        }
        let key = format!("evict-{i}");
        let accepted = answer(
            &client,
            "runs.exec",
            json!({
            "command": "true",
            "idempotency_key": key,
            "wait": false,
            }),
        )
        .await;
        assert_eq!(
            accepted["state"],
            json!("accepted"),
            "key {key} is a fresh accept, not a replay"
        );
    }

    // The current file rotated and now holds only the newest row; the oldest digest is gone from
    // it. (The rotated file keeps the 512 newest rows; the reader keeps 512 across both files.)
    assert!(
        fixture.data.join("runs-dedupe.1.jsonl").exists(),
        "the ledger rotated at the 512-row bound"
    );
    let current = fs::read_to_string(fixture.data.join("runs-dedupe.jsonl"))
        .expect("the current ledger exists");
    assert!(
        !current.contains(&oldest_digest),
        "the evicted key's digest is not in the current ledger"
    );

    // Functional proof: the evicted key is accepted anew with a new id, never replayed.
    let again = answer(
        &client,
        "runs.exec",
        json!({
            "command": "true",
            "idempotency_key": "evict-oldest",
            "wait": false,
        }),
    )
    .await;
    assert_eq!(
        again["state"],
        json!("accepted"),
        "a key past the eviction bound is a fresh run"
    );
    assert_ne!(
        again["id"],
        json!(&oldest_id),
        "the fresh run has a different id from the evicted one"
    );

    let _ = task_id;
    client.cancel().await.expect("the client closes cleanly");
}
