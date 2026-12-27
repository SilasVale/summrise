//! Real-wire and real-process honesty witnesses for exit-durable runs (Task 7).
//!
//! Every assertion here is made against a real `summrise-device` process reached through rmcp's
//! streamable-HTTP client on loopback, plus the acceptance journal the process writes under its
//! data directory. The fixture glue only starts processes, calls tools, reads bounded journal
//! files and waits with deadlines; it adds no production hook. Where a test needs a fresh
//! registry, it starts a second device over the same data directory rather than constructing
//! `Runs` inside the test binary (this package has no library target).

#![cfg(unix)]

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;
use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{RoleClient, ServiceExt};
use serde_json::{json, Value};

/// How long a freshly spawned device may take to answer `/api/health`.
const START_TIMEOUT: Duration = Duration::from_secs(20);
/// The floor of the exit budget. The production teardown is itself bounded (one 2 s worker drain
/// and one 2 s browser close), but the host's durable writes and scheduler are not: on a loaded
/// host the SIGTERM-to-exit window measured 18-26 s, well past the old fixed 10 s budget that CI
/// failed on. The floor keeps more than twice the worst observed window.
const EXIT_TIMEOUT_FLOOR: Duration = Duration::from_secs(60);
/// The ceiling of the exit budget: a device that really does not exit still fails the test within
/// this bound, so the wait is never unbounded.
const EXIT_TIMEOUT_CEILING: Duration = Duration::from_secs(120);
/// Teardown repeats the work startup already paid for (process teardown, durable writes,
/// scheduling), so the budget scales with how long this host needed to bring the same binary up:
/// a host twice as slow as the worst observed one gets twice the floor.
const EXIT_TIMEOUT_PER_STARTUP: u32 = 4;
/// The production registry cap. It is not configurable from the wire, so the worker-limit witness
/// pins this many long-lived `wait: false` runs before attempting a refusal.
const MAX_WORKERS: usize = 64;
/// Fixture entropy: 32 bytes as 64 hex characters, the shape the installer writes.
const TOKEN: [u8; 32] = [0x5a; 32];

static NEXT: AtomicU32 = AtomicU32::new(0);

fn token_hex() -> String {
    TOKEN.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind a loopback port");
    listener.local_addr().expect("the port is known").port()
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
            "summrise-runs-exit-{}-{nanos}-{}-{label}",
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

/// The fixture's data directory survives device restarts, so a second process can read back what
/// the first one left on disk.
#[derive(Clone)]
struct Fixture(Arc<TempDir>);

impl Fixture {
    fn new(label: &str) -> Fixture {
        Fixture(Arc::new(TempDir::new(label)))
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }

    fn data(&self) -> PathBuf {
        self.path("data")
    }

    /// Start a real device over this fixture's install and data directories.
    fn start(&self, label: &str) -> Device {
        let install = self.path("install");
        let data = self.data();
        let logs = self.path("logs");
        for path in [&install, &data, &logs] {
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

        let stdout =
            File::create(logs.join(format!("{label}.out"))).expect("the stdout log is created");
        let stderr =
            File::create(logs.join(format!("{label}.err"))).expect("the stderr log is created");
        let port = free_port();
        let started_at = Instant::now();
        let child = Command::new(env!("CARGO_BIN_EXE_summrise-device"))
            .arg("--install")
            .arg(&install)
            .arg("--data")
            .arg(&data)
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
            stderr_path: logs.join(format!("{label}.err")),
            started_at,
            startup: Cell::new(Duration::ZERO),
        }
    }

    /// A supervised start: the release facts make `host.restart` legal, so the real `serve()` hook
    /// (`restart::exit_soon`) is the one under test rather than a library seam.
    fn start_supervised(&self, label: &str) -> Device {
        let install = self.path("install");
        let data = self.data();
        let logs = self.path("logs");
        for path in [&install, &data, &logs] {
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

        let stdout =
            File::create(logs.join(format!("{label}.out"))).expect("the stdout log is created");
        let stderr =
            File::create(logs.join(format!("{label}.err"))).expect("the stderr log is created");
        let port = free_port();
        let started_at = Instant::now();
        let child = Command::new(env!("CARGO_BIN_EXE_summrise-device"))
            .arg("--install")
            .arg(&install)
            .arg("--data")
            .arg(&data)
            .arg("--port")
            .arg(port.to_string())
            .arg("--release-version")
            .arg("2.0.4")
            .arg("--release-sha")
            .arg("ab".repeat(32))
            .arg("--release-channel")
            .arg("canary")
            .env("SUMMRISE_SUPERVISED", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .spawn()
            .unwrap_or_else(|error| panic!("cannot start the supervised device binary: {error}"));

        Device {
            child,
            port,
            stderr_path: logs.join(format!("{label}.err")),
            started_at,
            startup: Cell::new(Duration::ZERO),
        }
    }
}

/// One running device process. Dropping it sends SIGTERM so the production drain runs and no
/// accepted child is orphaned by the fixture itself.
struct Device {
    child: Child,
    port: u16,
    stderr_path: PathBuf,
    started_at: Instant,
    startup: Cell<Duration>,
}

impl Device {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn stderr_text(&self) -> String {
        fs::read_to_string(&self.stderr_path).unwrap_or_default()
    }

    async fn wait_healthy(&self) {
        let http = reqwest::Client::new();
        let deadline = Instant::now() + START_TIMEOUT;
        let mut last = String::new();
        while Instant::now() < deadline {
            match http.get(self.url("/api/health")).send().await {
                Ok(response) if response.status().is_success() => match response.text().await {
                    Ok(body) => match serde_json::from_str::<Value>(&body) {
                        Ok(health) if health["status"] == "ok" => {
                            // The one measurement the exit budget scales from: this host's pace
                            // to bring the same binary up, taken before any test-specific wait
                            // can inflate it.
                            self.startup.set(self.started_at.elapsed());
                            return;
                        }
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

    /// rmcp's own client with the install token as its bearer and the v2.2.16 AI hard-contract
    /// identity headers a product client sends on every request. This is the "loopback MCP
    /// fixture": the wire is real HTTP, not a router call.
    async fn connect(&self) -> RunningService<RoleClient, ()> {
        self.wait_healthy().await;
        let mut custom_headers = HashMap::new();
        for (name, value) in [
            ("x-summrise-client-id", "runs-exit"),
            ("x-summrise-client-name", "Runs exit wire"),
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

    fn sigterm(&mut self) {
        let pid = Pid::from_raw(self.child.id() as i32);
        kill(pid, Signal::SIGTERM)
            .unwrap_or_else(|error| panic!("cannot SIGTERM the device: {error}"));
    }

    /// The exit budget for this device: the host's own measured startup pace, scaled, floored and
    /// capped. Only the budget is adaptive; the wait below still polls to it.
    fn exit_timeout(&self) -> Duration {
        (self.startup.get() * EXIT_TIMEOUT_PER_STARTUP)
            .clamp(EXIT_TIMEOUT_FLOOR, EXIT_TIMEOUT_CEILING)
    }

    /// Bounded, explicit exit wait. A timeout is a test failure, never a pass.
    fn wait_exit(&mut self) -> std::process::ExitStatus {
        let timeout = self.exit_timeout();
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) => {}
                Err(error) => panic!("cannot wait for the device: {error}"),
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "the device did not exit within {}s\n--- device stderr ---\n{}",
                    timeout.as_secs(),
                    self.stderr_text()
                );
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = kill(Pid::from_raw(self.child.id() as i32), Signal::SIGTERM);
        let deadline = Instant::now() + self.exit_timeout();
        while Instant::now() < deadline {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => {}
                Err(_) => break,
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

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

fn text_of(result: &CallToolResult) -> &str {
    result
        .content
        .iter()
        .find_map(|block| block.as_text())
        .map(|text| text.text.as_str())
        .unwrap_or_else(|| panic!("a text result: {result:?}"))
}

fn json_of(result: &CallToolResult) -> Value {
    let text = text_of(result);
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("a JSON tool answer ({error}): {text}"))
}

/// Every machine call needs working context; the Task API is the AI client's language, so the
/// client begins a task and the following bare calls ride the connection's current task.
async fn begin_task(client: &RunningService<RoleClient, ()>) -> String {
    let result = call(
        client,
        "task.begin",
        json!({ "title": "exit-durable runs wire witness" }),
    )
    .await;
    assert_eq!(
        result.is_error,
        Some(false),
        "a task begins: {}",
        text_of(&result)
    );
    json_of(&result)["task_id"]
        .as_str()
        .expect("task.begin answers a task id")
        .to_owned()
}

/// Accept one long `wait: false` run and return its id. The accepted answer is checked here so
/// each witness starts from a real, durable acceptance.
async fn accept_long(client: &RunningService<RoleClient, ()>, seconds: u64) -> String {
    let result = call(
        client,
        "runs.exec",
        json!({
            "command": "sleep",
            "args": [seconds.to_string()],
            "wait": false,
            "timeout_ms": 600_000,
        }),
    )
    .await;
    assert_eq!(
        result.is_error,
        Some(false),
        "a long run is accepted: {}",
        text_of(&result)
    );
    let answer = json_of(&result);
    assert_eq!(answer["state"], "accepted", "wire answer: {answer}");
    answer["id"]
        .as_str()
        .expect("an accepted answer names its id")
        .to_owned()
}

/// The acceptance journal is bounded (one rotation, 8 MiB cap) and carries only two line kinds:
/// `{k:"open",id,at,digest}` and `{k:"close",id,d}`. No command, output or exit code is in it.
fn pending_lines(data: &Path) -> Vec<Value> {
    let mut lines = Vec::new();
    for name in ["runs.pending.1.jsonl", "runs.pending.jsonl"] {
        if let Ok(text) = fs::read_to_string(data.join(name)) {
            for line in text.lines() {
                if let Ok(value) = serde_json::from_str::<Value>(line) {
                    lines.push(value);
                }
            }
        }
    }
    lines
}

/// Structured `update.*` rows in the same event journal the panel and `state.get` read.
fn update_event_rows(data: &Path) -> Vec<Value> {
    let mut rows = Vec::new();
    if let Ok(text) = fs::read_to_string(data.join("events.jsonl")) {
        for line in text.lines() {
            if let Ok(row) = serde_json::from_str::<Value>(line) {
                if row["event"]
                    .as_str()
                    .is_some_and(|name| name.starts_with("update."))
                {
                    rows.push(row);
                }
            }
        }
    }
    rows
}

fn close_lines<'a>(lines: &'a [Value], id: &str) -> Vec<&'a Value> {
    lines
        .iter()
        .filter(|line| line["k"] == "close" && line["id"] == id)
        .collect()
}

fn last_disposition<'a>(lines: &'a [Value], id: &str) -> Option<&'a str> {
    lines
        .iter()
        .rev()
        .find(|line| line["k"] == "close" && line["id"] == id)
        .and_then(|line| line["d"].as_str())
}

fn is_open(lines: &[Value], id: &str) -> bool {
    lines
        .iter()
        .rev()
        .find(|line| line["id"] == id)
        .is_some_and(|line| line["k"] == "open")
}

/// Whether `pid` is no longer running. A signalled child can be a zombie until it is reaped, so
/// Linux's `/proc/<pid>/stat` state `Z` is the honest answer there. Mirrors the device's own helper.
fn process_is_dead(pid: u32) -> bool {
    if pid <= 1 {
        return true;
    }
    if kill(Pid::from_raw(pid as i32), None::<Signal>).is_err() {
        return true;
    }
    if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) {
        if let Some((_, fields)) = stat.rsplit_once(')') {
            if fields.split_whitespace().next() == Some("Z") {
                return true;
            }
        }
    }
    false
}

fn wait_until_dead(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if process_is_dead(pid) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// The live pids that carry `marker` in their command line.
fn marker_pids(marker: &str) -> Vec<u32> {
    let mut pids = Vec::new();
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            if let Ok(cmdline) = fs::read(entry.path().join("cmdline")) {
                if String::from_utf8_lossy(&cmdline).contains(marker) {
                    if let Ok(pid) = name.parse::<u32>() {
                        pids.push(pid);
                    }
                }
            }
        }
    }
    pids
}

/// Wait until no live process carries `marker` in its command line.
///
/// A killed child is reaped before the refusal is answered, but its `/proc` entry can outlive
/// the reap by a scheduling tick, and a worker that raced this refusal for the same child reaps
/// it on its own thread. One snapshot can therefore read a process that is already on its way
/// out. The deadline is a hard cap, never a pass path: a real leak still fails, and the panic
/// dumps the surviving pids with their kernel state so the next occurrence is attributable
/// instead of being another bare count.
fn wait_no_marker_process(what: &str, marker: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    let mut polls = 0u32;
    loop {
        let alive = marker_pids(marker);
        if alive.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            let mut dump = String::new();
            for pid in &alive {
                let state = fs::read_to_string(format!("/proc/{pid}/stat"))
                    .ok()
                    .and_then(|stat| {
                        stat.rsplit_once(')').map(|(_, rest)| {
                            let fields: Vec<&str> = rest.split_whitespace().collect();
                            format!(
                                "state={} ppid={}",
                                fields.first().copied().unwrap_or("?"),
                                fields.get(1).copied().unwrap_or("?")
                            )
                        })
                    })
                    .unwrap_or_else(|| "state=unreadable".to_owned());
                let cmdline = fs::read(format!("/proc/{pid}/cmdline"))
                    .map(|bytes| String::from_utf8_lossy(&bytes).replace('\0', " "))
                    .unwrap_or_default();
                dump.push_str(&format!("\n  pid {pid}: {state} cmdline={cmdline:?}"));
            }
            panic!(
                "{what}: count={} after {polls} polls/{timeout:?}{dump}",
                alive.len()
            );
        }
        polls += 1;
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_pid_file(path: &Path, timeout: Duration) -> u32 {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(text) = fs::read_to_string(path) {
            if let Ok(pid) = text.trim().parse::<u32>() {
                return pid;
            }
        }
        if Instant::now() >= deadline {
            panic!("the child never wrote its pid to {}", path.display());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn an_accepted_run_is_durable_before_the_answer_on_the_wire() {
    let fixture = Fixture::new("runs-exit-wire-accepted");
    let device = fixture.start("device");
    let mut client = device.connect().await;
    begin_task(&client).await;

    let result = call(
        &client,
        "runs.exec",
        json!({
            "command": "sleep",
            "args": ["15"],
            "wait": false,
            "timeout_ms": 60_000,
        }),
    )
    .await;
    assert_eq!(
        result.is_error,
        Some(false),
        "the run is accepted: {}",
        text_of(&result)
    );
    let answer = json_of(&result);
    assert_eq!(answer["state"], "accepted", "wire answer: {answer}");
    assert_eq!(answer["accepted"], true, "wire answer: {answer}");
    assert!(
        answer.get("exit_code").is_none() && answer.get("output").is_none(),
        "an accepted answer invents no outcome: {answer}"
    );
    let id = answer["id"]
        .as_str()
        .expect("an accepted answer names its id")
        .to_owned();

    // Durability is checked against what is on disk when the answer is in hand: the open row was
    // written by `accept` before the answer, not reconstructed later.
    let lines = pending_lines(&fixture.data());
    let opens: Vec<&Value> = lines
        .iter()
        .filter(|line| line["k"] == "open" && line["id"] == id)
        .collect();
    assert_eq!(
        opens.len(),
        1,
        "one open acceptance row for {id}: {lines:?}"
    );
    assert_eq!(
        opens[0].as_object().expect("an object row").len(),
        4,
        "the open row carries only id/time/digest: {}",
        opens[0]
    );
    assert!(
        opens[0]["at"].as_u64().unwrap_or(0) > 0,
        "the open row records a start time: {}",
        opens[0]
    );
    assert!(
        opens[0]["digest"]
            .as_str()
            .unwrap_or_default()
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit()),
        "the open row carries a bounded hex digest, never the command: {}",
        opens[0]
    );
    assert!(opens[0].get("exit_code").is_none() && opens[0].get("output").is_none());
    client.close().await.expect("the MCP client closes");
}

#[tokio::test]
async fn an_interrupted_run_never_reads_back_as_success() {
    let fixture = Fixture::new("runs-exit-interrupted-readback");
    let mut first = fixture.start("first");
    let mut client = first.connect().await;
    begin_task(&client).await;
    let id = accept_long(&client, 30).await;

    // SIGTERM runs the production teardown, whose one bounded drain kills the still-live child
    // and closes its row `interrupted`. An integration test cannot call `Runs::drain_workers`
    // (this package has no library target), so the real process path is the stronger witness.
    // The MCP client holds a keep-alive connection; axum's graceful shutdown waits for it, so the
    // client closes before the stop is issued.
    client.close().await.expect("the MCP client closes");
    first.sigterm();
    let status = first.wait_exit();
    assert!(
        status.success(),
        "a graceful SIGTERM exits cleanly: {status}"
    );

    let lines = pending_lines(&fixture.data());
    assert_eq!(
        last_disposition(&lines, &id),
        Some("interrupted"),
        "the drain closes the live row interrupted: {lines:?}"
    );
    let closes = close_lines(&lines, &id);
    assert_eq!(closes.len(), 1, "one close line for {id}: {lines:?}");
    assert_eq!(
        closes[0].as_object().expect("an object row").len(),
        3,
        "the close carries no exit code or output: {}",
        closes[0]
    );
    assert!(closes[0].get("exit_code").is_none());

    // Read back from a fresh process over the same data directory: no terminal success may be
    // fabricated from an interrupted run.
    let second = fixture.start("second");
    let mut client = second.connect().await;
    let got = call(&client, "runs.get", json!({ "id": id })).await;
    if got.is_error != Some(true) {
        let row = json_of(&got);
        assert_ne!(row["exit_code"], json!(0), "runs.get: {row}");
        assert!(
            row["exit_code"].is_null(),
            "an interrupted run has no confirmed exit code: {row}"
        );
    }
    let status = call(&client, "runs.status", json!({ "id": id, "cursor": 0 })).await;
    if status.is_error != Some(true) {
        let page = json_of(&status);
        assert_ne!(page["state"], "succeeded", "runs.status: {page}");
        assert!(
            page["exit_code"].is_null() || page["exit_code"] != json!(0),
            "runs.status invents no success: {page}"
        );
    }
    client.close().await.expect("the MCP client closes");
}

#[tokio::test]
async fn an_interrupted_run_is_unknown_after_restart() {
    let fixture = Fixture::new("runs-exit-unknown-after-restart");
    let mut first = fixture.start("first");
    let mut client = first.connect().await;
    begin_task(&client).await;
    let id = accept_long(&client, 30).await;
    client.close().await.expect("the MCP client closes");
    first.sigterm();
    assert!(
        first.wait_exit().success(),
        "the first device exits cleanly"
    );

    let before = pending_lines(&fixture.data());
    assert_eq!(last_disposition(&before, &id), Some("interrupted"));

    // A fresh device is a fresh `Runs` over the same data dir. It must not turn an interrupted
    // acceptance into a terminal row, a replay or a second close.
    let second = fixture.start("second");
    let mut client = second.connect().await;

    // A fresh registry reports no live state. An honest history row may exist because the worker
    // closed the row `interrupted` and later recorded an unconfirmed ending; it carries no exit
    // code and no success verdict. That is not a fabricated terminal state.
    let got = call(&client, "runs.get", json!({ "id": id })).await;
    if got.is_error != Some(true) {
        let row = json_of(&got);
        assert!(
            row["exit_code"].is_null(),
            "an interrupted run has no fabricated exit code: {row}"
        );
        assert_ne!(row["exit_code"], json!(0), "no fabricated success: {row}");
    }

    let status = call(&client, "runs.status", json!({ "id": id, "cursor": 0 })).await;
    assert_eq!(
        status.is_error,
        Some(true),
        "no live terminal state is fabricated after restart: {}",
        text_of(&status)
    );

    let list = call(&client, "runs.list", json!({ "limit": 100 })).await;
    assert_eq!(
        list.is_error,
        Some(false),
        "runs.list works: {}",
        text_of(&list)
    );
    let rows = json_of(&list);
    assert!(
        rows.as_array()
            .expect("an array of rows")
            .iter()
            .all(|row| {
                row["id"].as_str() != Some(id.as_str())
                    || row["exit_code"].is_null()
                    || row["exit_code"] != json!(0)
            }),
        "no fabricated success row for {id}: {rows}"
    );

    let after = pending_lines(&fixture.data());
    assert_eq!(
        after.len(),
        before.len(),
        "restart writes no new journal line"
    );
    assert_eq!(last_disposition(&after, &id), Some("interrupted"));
    assert_eq!(
        close_lines(&after, &id).len(),
        1,
        "one close, no second disposition"
    );
    client.close().await.expect("the MCP client closes");
}

#[tokio::test]
async fn a_real_device_sigterm_leaves_no_orphan_and_closes_the_pending_row() {
    let fixture = Fixture::new("runs-exit-sigterm-orphan");
    let mut device = fixture.start("device");
    let mut client = device.connect().await;
    begin_task(&client).await;

    // The child writes its own pid before blocking, so the witness can prove that a real OS
    // process existed and then check that SIGTERM did not leave it behind.
    let pid_file = fixture.path("data/orphan.pid");
    let script = format!("echo $$ > '{}'; sleep 15", pid_file.display());
    let result = call(
        &client,
        "runs.exec",
        json!({
            "command": "sh",
            "args": ["-c", script],
            "wait": false,
            "timeout_ms": 60_000,
        }),
    )
    .await;
    assert_eq!(result.is_error, Some(false), "the run is accepted");
    let answer = json_of(&result);
    let id = answer["id"]
        .as_str()
        .expect("an accepted answer names its id")
        .to_owned();
    let pid = wait_for_pid_file(&pid_file, Duration::from_secs(5));
    assert!(!process_is_dead(pid), "the child is alive before SIGTERM");

    client.close().await.expect("the MCP client closes");
    device.sigterm();
    let status = device.wait_exit();
    assert!(
        status.success(),
        "the device exits cleanly: {status}\n--- device stderr ---\n{}",
        device.stderr_text()
    );
    assert!(
        wait_until_dead(pid, Duration::from_secs(5)),
        "pid {pid} is gone after SIGTERM — no orphan"
    );

    let lines = pending_lines(&fixture.data());
    assert_eq!(
        last_disposition(&lines, &id),
        Some("interrupted"),
        "the pending row is closed interrupted: {lines:?}"
    );
    let closes = close_lines(&lines, &id);
    assert_eq!(closes.len(), 1, "one close for {id}: {lines:?}");
    assert_eq!(
        closes[0].as_object().expect("an object row").len(),
        3,
        "the interrupted close has no exit code or output: {}",
        closes[0]
    );
    assert!(closes[0].get("exit_code").is_none());
    assert!(!is_open(&lines, &id), "the row is no longer open");
}

#[tokio::test]
async fn a_worker_limit_refusal_has_no_accepted_answer_no_side_effects_and_one_close() {
    let fixture = Fixture::new("runs-exit-worker-limit-refusal");
    let mut device = fixture.start("device");
    let mut client = device.connect().await;
    let mut task_id = begin_task(&client).await;

    // The production registry cap is 64 live `wait: false` workers. Pin every slot with a run
    // that cannot finish during this test; no test-only knob is added to the device. A task may
    // attribute at most `MAX_TASK_SESSIONS` sessions; ending every 16 runs keeps this fixture
    // well under the per-task cap.
    for i in 0..MAX_WORKERS {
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
        accept_long(&client, 300).await;
    }
    let _ = task_id;
    let before = pending_lines(&fixture.data());

    let marker = "SUMMRISE_EXIT_T7_WORKER_LIMIT_4C1D";
    let refused = call(
        &client,
        "runs.exec",
        json!({
            "command": "sh",
            "args": ["-c", format!("echo {marker}; sleep 30")],
            "wait": false,
            "timeout_ms": 300_000,
        }),
    )
    .await;
    assert_eq!(
        refused.is_error,
        Some(true),
        "the worker-limit call is refused, not accepted: {}",
        text_of(&refused)
    );
    let reason = text_of(&refused);
    assert!(
        reason.contains("the run was not started: no worker is available; retry the call"),
        "the refusal names the next action: {reason}"
    );
    assert!(
        !reason.contains("\"state\":\"accepted\""),
        "no accepted answer is returned: {reason}"
    );
    assert!(
        !reason.contains(marker),
        "no id or marker is echoed: {reason}"
    );

    let after = pending_lines(&fixture.data());
    let new_refusal_closes: Vec<&Value> = after
        .iter()
        .filter(|line| {
            line["k"] == "close"
                && line["d"] == "worker_unavailable"
                && !before.iter().any(|old| old["id"] == line["id"])
        })
        .collect();
    assert_eq!(
        new_refusal_closes.len(),
        1,
        "exactly one new worker_unavailable close: {after:?}"
    );
    let id = new_refusal_closes[0]["id"]
        .as_str()
        .expect("the close names the refused row")
        .to_owned();
    assert_eq!(
        new_refusal_closes[0]
            .as_object()
            .expect("an object row")
            .len(),
        3,
        "the refusal close has exactly k/id/d, no exit code: {}",
        new_refusal_closes[0]
    );
    assert_eq!(
        close_lines(&after, &id).len(),
        1,
        "exactly one close line for the refused id: {after:?}"
    );
    assert!(!is_open(&after, &id), "the refused row is not left open");

    // Fabricated ids in the same millisecond window must have no journal fact at all.
    let stamp = id
        .split('-')
        .nth(1)
        .expect("the id carries a millisecond stamp")
        .parse::<u64>()
        .expect("the stamp is numeric");
    let mut fabricated = Vec::new();
    for offset in 0..=2u64 {
        for sequence in 0..4u64 {
            let fake = format!("run-{}-{}", stamp.saturating_sub(offset), sequence);
            if fake != id {
                assert!(
                    close_lines(&after, &fake).is_empty() && !is_open(&after, &fake),
                    "no facts for fabricated {fake}"
                );
                fabricated.push(fake);
            }
        }
    }

    // No process carrying the refused command's marker may survive the refusal or the drain.
    // Bounded waits, not snapshots: the reap can finish a scheduling tick after the answer.
    wait_no_marker_process(
        "the refusal leaves no marker process",
        marker,
        Duration::from_secs(10),
    );
    client.close().await.expect("the MCP client closes");
    device.sigterm();
    assert!(device.wait_exit().success(), "the device exits cleanly");
    wait_no_marker_process(
        "the drain leaves no marker process",
        marker,
        Duration::from_secs(10),
    );

    // A fresh registry over the same data dir has no live/status entry for the real or any
    // fabricated id, and no child reservation masquerading as a run. O9 refusal storm control
    // budgets five refused calls per caller and tool per minute: probe the refused id and four
    // fabricated ids under that budget, then pin the sixth same-window refusal as the named
    // `rate_limited` answer rather than a fabricated status. The remaining fabricated ids are
    // covered by the journal and `runs.list` checks below.
    let second = fixture.start("after");
    let mut client = second.connect().await;
    let under_budget: Vec<String> = std::iter::once(id.clone())
        .chain(fabricated.iter().take(4).cloned())
        .collect();
    for probe in &under_budget {
        let status = call(&client, "runs.status", json!({ "id": probe, "cursor": 0 })).await;
        assert_eq!(
            status.is_error,
            Some(true),
            "no live/status entry for {probe}: {}",
            text_of(&status)
        );
        assert!(
            text_of(&status).contains("no run has that id"),
            "an unknown id stays unknown: {}",
            text_of(&status)
        );
    }
    let limited = call(
        &client,
        "runs.status",
        json!({ "id": fabricated[4], "cursor": 0 }),
    )
    .await;
    assert_eq!(
        limited.is_error,
        Some(true),
        "the sixth refused probe is still an error: {}",
        text_of(&limited)
    );
    assert!(
        text_of(&limited).contains("rate_limited"),
        "the sixth refused runs.status call in one window is named rate_limited, not answered: {}",
        text_of(&limited)
    );
    let got = call(&client, "runs.get", json!({ "id": id })).await;
    if got.is_error != Some(true) {
        let row = json_of(&got);
        assert!(
            row["exit_code"].is_null() || row["exit_code"] != json!(0),
            "a refused run never reads back as a success: {row}"
        );
    }
    let list = call(&client, "runs.list", json!({ "limit": 100 })).await;
    let rows = json_of(&list);
    let rows = rows.as_array().expect("an array of rows");
    assert!(
        rows.iter().all(|row| {
            !fabricated
                .iter()
                .any(|fake| row["id"].as_str() == Some(fake.as_str()))
                && (row["id"].as_str() != Some(id.as_str())
                    || row["exit_code"].is_null()
                    || row["exit_code"] != json!(0))
        }),
        "no fabricated success rows: {rows:?}"
    );
    client.close().await.expect("the MCP client closes");
}

/// **THE `serve()` ARMING PATH, NOT AN INJECTED SEAM.** `restart.rs:73` and
/// `capabilities/runs.rs:4602` inject the hook or call `close_open_pending` directly; neither can
/// catch a missing or misordered `restart::set_before_exit` at `http.rs:424`. This witness starts a
/// supervised binary, keeps an accepted `wait: false` run open, asks for the real `host.restart`,
/// and lets the production two-second thread exit the process. Only the armed pre-exit step can
/// close the row before `process::exit(0)` — delete that call and `last_disposition` stays `None`.
#[tokio::test]
async fn a_supervised_restart_closes_the_open_run_before_the_hook_exits() {
    let fixture = Fixture::new("runs-exit-supervised-restart");
    let mut first = fixture.start_supervised("first");
    let mut client = first.connect().await;
    begin_task(&client).await;
    // Fifteen seconds is comfortably alive at restart and does not leave a long orphan: the
    // pre-exit step closes the row honestly without killing the child.
    let id = accept_long(&client, 15).await;

    // The same served process also produces a real `update.*` row: the production swap watcher
    // folds a supervisor result and appends it before any restart is requested. This is the
    // check/apply half of the wiring the review asks to witness, driven through the real binary.
    fs::write(
        fixture.path("install/swap.result.json"),
        json!({ "outcome": "applied", "version": "2.0.4", "at_ms": 1_000 }).to_string(),
    )
    .expect("the swap result is written");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(row) = update_event_rows(&fixture.data())
            .into_iter()
            .find(|row| row["event"] == "update.applied")
        {
            assert_eq!(row["to"], "2.0.4", "the apply names its release: {row}");
            assert_eq!(row["reason_kind"], "none");
            break;
        }
        if Instant::now() >= deadline {
            panic!("the served process never recorded an update.applied row");
        }
        thread::sleep(Duration::from_millis(50));
    }

    let answer = call(&client, "host.restart", json!({})).await;
    assert_eq!(
        answer.is_error,
        Some(false),
        "a supervised restart is allowed: {}",
        text_of(&answer)
    );
    assert_eq!(
        json_of(&answer)["restarting"],
        true,
        "the answer precedes the exit"
    );
    client.close().await.expect("the MCP client closes");

    // No SIGTERM: only the armed pre-exit step runs, then `process::exit(0)`.
    let status = first.wait_exit();
    assert!(
        status.success(),
        "the supervised hook exits cleanly: {status}"
    );

    let lines = pending_lines(&fixture.data());
    assert_eq!(
        last_disposition(&lines, &id),
        Some("interrupted"),
        "the armed step closed the live row before exit: {lines:?}"
    );
    let closes = close_lines(&lines, &id);
    assert_eq!(
        closes.len(),
        1,
        "exactly one close, no duplicate: {lines:?}"
    );
    assert_eq!(
        closes[0].as_object().expect("an object row").len(),
        3,
        "the close carries no exit code or output: {}",
        closes[0]
    );
    assert!(!is_open(&lines, &id), "the row is no longer open");
    let history = fs::read_to_string(fixture.data().join("runs.jsonl")).unwrap_or_default();
    assert!(
        !history.contains(&id),
        "a restarted run has no fabricated terminal history row: {history}"
    );

    // A fresh registry over the same data dir must not invent a terminal state.
    let second = fixture.start("second");
    let mut client = second.connect().await;
    let got = call(&client, "runs.get", json!({ "id": &id })).await;
    if got.is_error != Some(true) {
        let row = json_of(&got);
        assert!(row["exit_code"].is_null(), "no fabricated exit code: {row}");
    }
    let status = call(&client, "runs.status", json!({ "id": &id, "cursor": 0 })).await;
    assert_eq!(
        status.is_error,
        Some(true),
        "no live terminal state after the restart: {}",
        text_of(&status)
    );
    client.close().await.expect("the MCP client closes");
}
