//! End-to-end MCP plugin tests against a fake capability broker.
//!
//! The tests drive the real SDK/broker wire protocol over a temporary Unix
//! socket. They assert the exact argv the plugin sends, that closed schemas
//! reject unknown fields, that call tokens are mandatory, and that broker
//! refusals and untrusted output never leak secrets or host paths.

#![cfg(unix)]

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use summrise_kiln::envelope::KIND_BUILD_STARTED;
use summrise_plugin_sdk::PluginSdk;

#[path = "../src/mcp.rs"]
mod mcp;
#[path = "../src/plugin/mod.rs"]
mod plugin;

use mcp::handle_request;
use plugin::{PluginExecutor, PROFILE};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::task::JoinHandle;

const CALL: &str = "call-secret";
const BROKER_TOKEN: &str = "broker-secret";
const ENDPOINT_SECRET: &str = "/tmp/summrise-endpoint-secret";
const HOST_PATH: &str = "/home/zhengsaisi/.local/bin/kiln";

#[derive(Debug)]
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "summrise-kiln-plugin-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn endpoint(&self) -> String {
        self.0.join("broker.sock").display().to_string()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct Seen {
    requests: Arc<Mutex<Vec<Value>>>,
}

impl Seen {
    fn all(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

type Responder = Arc<dyn Fn(&Value) -> Value + Send + Sync>;

/// A fake broker that records every wire request and replies via `responder`.
async fn fake_broker(endpoint: String, responder: Responder, seen: Seen) -> JoinHandle<()> {
    let listener = UnixListener::bind(endpoint).unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            if reader.read_line(&mut line).await.is_err() {
                continue;
            }
            let Ok(request) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            seen.requests.lock().unwrap().push(request.clone());
            let response = responder(&request);
            let mut bytes = serde_json::to_vec(&response).unwrap();
            bytes.push(b'\n');
            let _ = stream.write_all(&bytes).await;
            let _ = stream.flush().await;
        }
    })
}

fn exec_response(stdout: &str, truncated: bool) -> Value {
    json!({
        "ok": true,
        "kind": "exec",
        "exit_code": 0,
        "stdout": stdout,
        "stderr": "",
        "duration_ms": 3,
        "stdout_truncated": truncated,
        "stderr_truncated": false
    })
}

fn cli_envelope(kind: &str, data: Value) -> String {
    serde_json::to_string(&json!({
        "ok": true,
        "kind": kind,
        "message": "done",
        "data": data
    }))
    .unwrap()
}

fn request(id: Value, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn call(id: Value, name: &str, args: Value) -> Value {
    request(
        id,
        "tools/call",
        json!({
            "name": name,
            "arguments": args,
            "_meta": {"summrise_call": CALL}
        }),
    )
}

async fn harness(label: &str, response: Value) -> (TempDir, PluginSdk, Seen, JoinHandle<()>) {
    harness_with(label, Arc::new(move |_| response.clone())).await
}

async fn harness_with(
    label: &str,
    responder: Responder,
) -> (TempDir, PluginSdk, Seen, JoinHandle<()>) {
    let temp = TempDir::new(label);
    let seen = Seen {
        requests: Arc::new(Mutex::new(Vec::new())),
    };
    let broker = fake_broker(temp.endpoint(), responder, seen.clone()).await;
    let sdk = PluginSdk::new(temp.endpoint(), BROKER_TOKEN.to_owned());
    (temp, sdk, seen, broker)
}

fn result(response: &Value) -> Value {
    response
        .get("result")
        .cloned()
        .unwrap_or_else(|| panic!("expected a result, got {response}"))
}

fn error(response: &Value) -> Value {
    response
        .get("error")
        .cloned()
        .unwrap_or_else(|| panic!("expected an error, got {response}"))
}

fn content_text(response: &Value) -> String {
    result(response)["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected text content, got {response}"))
        .to_owned()
}

#[tokio::test]
async fn initialize_and_ping_use_the_pinned_protocol_and_empty_result() {
    let (_temp, sdk, _seen, _broker) = harness("ping", exec_response("", false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let init = handle_request(&executor, request(json!(1), "initialize", json!({}))).await;
    let init = result(&init);
    assert_eq!(init["protocolVersion"], "2025-06-18");
    assert_eq!(init["serverInfo"]["name"], "kiln");

    let ping = handle_request(&executor, request(json!(2), "ping", json!({}))).await;
    assert_eq!(result(&ping), json!({}));
}

#[tokio::test]
async fn tools_list_is_exact_with_closed_schemas_and_annotations() {
    let (_temp, sdk, _seen, _broker) = harness("list", exec_response("", false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(&executor, request(json!(1), "tools/list", json!({}))).await;
    let tools = result(&response)["tools"].as_array().unwrap().clone();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "projects",
            "preflight",
            "build.start",
            "job.status",
            "job.logs",
            "job.cancel",
            "artifacts",
        ]
    );
    for tool in &tools {
        let schema = &tool["inputSchema"];
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert!(schema["properties"].is_object());
        let annotations = &tool["annotations"];
        let destructive = tool["name"] == "build.start" || tool["name"] == "job.cancel";
        assert_eq!(
            annotations["readOnlyHint"], !destructive,
            "{}",
            tool["name"]
        );
        assert_eq!(
            annotations["destructiveHint"], destructive,
            "{}",
            tool["name"]
        );
    }
}

#[tokio::test]
async fn read_only_tools_send_exact_cli_argv() {
    let cases = vec![
        (
            "projects",
            json!({}),
            vec!["--json", "projects", "list"],
            "projects",
            json!([]),
        ),
        (
            "preflight",
            json!({"project": "alpha"}),
            vec!["--json", "preflight", "--project", "alpha"],
            "preflight",
            json!({"checks": []}),
        ),
        (
            "job.status",
            json!({"job_id": "job-1"}),
            vec!["--json", "job", "status", "--job", "job-1"],
            "job_status",
            json!({"state": "succeeded"}),
        ),
        (
            "job.logs",
            json!({"job_id": "job-1", "cursor": 4, "limit": 20}),
            vec![
                "--json", "job", "logs", "--job", "job-1", "--cursor", "4", "--limit", "20",
            ],
            "job_logs",
            json!({"rows": [], "next_cursor": 4, "truncated": false}),
        ),
        (
            "artifacts",
            json!({"job_id": "job-1"}),
            vec!["--json", "artifacts", "list", "--job", "job-1"],
            "artifacts",
            json!({
                "job_id": "job-1",
                "items": [{
                    "relative_path": "out/firmware.bin",
                    "len": 11,
                    "sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                }],
                "total": 1,
            }),
        ),
    ];
    for (name, args, expected_argv, kind, data) in cases {
        let (_temp, sdk, seen, broker) =
            harness("argv", exec_response(&cli_envelope(kind, data), false)).await;
        let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
        let response = handle_request(&executor, call(json!(1), name, args)).await;
        assert!(response.get("result").is_some(), "{name}: {response}");
        assert_eq!(result(&response)["isError"], false, "{name}");
        let requests = seen.all();
        assert_eq!(requests.len(), 1, "{name}");
        assert_eq!(requests[0]["tool_name"], format!("kiln.{name}"));
        assert_eq!(requests[0]["profile"], PROFILE);
        assert_eq!(requests[0]["call_token"], CALL);
        let argv: Vec<&str> = requests[0]["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::as_str)
            .map(Option::unwrap)
            .collect();
        assert_eq!(argv[0], HOST_PATH);
        let n = expected_argv.len();
        assert_eq!(&argv[1..1 + n], expected_argv.as_slice(), "{name}");
        assert_eq!(argv.len(), n + 3, "{name}: {argv:?}");
        assert_eq!(argv[1 + n], "--request-id", "{name}");
        assert!(argv[2 + n].starts_with("kiln-"), "{name}: {argv:?}");
        assert!(requests[0]["max_output_bytes"].as_u64().unwrap() <= 256 * 1024);
        broker.abort();
    }
}

#[tokio::test]
async fn build_start_echoes_the_exact_request_id_and_durable_state() {
    // The fake broker echoes the id it actually received: a fabricated
    // response with an unrelated id would hide the idempotency bug (C3).
    let responder: Responder = Arc::new(|request| {
        let argv = request["argv"].as_array().expect("argv is sent");
        let id = argv
            .iter()
            .position(|arg| arg.as_str() == Some("--request-id"))
            .and_then(|index| argv.get(index + 1))
            .and_then(Value::as_str)
            .expect("--request-id is always sent");
        exec_response(
            &cli_envelope(
                KIND_BUILD_STARTED,
                json!({"job_id": "job-9", "request_id": id, "state": "running"}),
            ),
            false,
        )
    });
    let (_temp, sdk, seen, broker) = harness_with("start", responder).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());

    let response = handle_request(
        &executor,
        call(
            json!(1),
            "build.start",
            json!({"project": "alpha", "request_id": "client-chosen"}),
        ),
    )
    .await;
    assert_eq!(result(&response)["isError"], false, "{response}");
    let payload: Value = serde_json::from_str(&content_text(&response)).unwrap();
    assert_eq!(payload["request_id"], "client-chosen");
    assert_eq!(payload["job_id"], "job-9");
    assert_eq!(payload["state"], "running");

    let response = handle_request(
        &executor,
        call(json!(2), "build.start", json!({"project": "alpha"})),
    )
    .await;
    assert_eq!(result(&response)["isError"], false, "{response}");
    let generated: Value = serde_json::from_str(&content_text(&response)).unwrap();
    let generated_id = generated["request_id"].as_str().unwrap();
    assert!(generated_id.starts_with("kiln-"), "{generated_id}");
    assert_ne!(generated_id, "client-chosen");
    assert_eq!(generated["state"], "running");

    let requests = seen.all();
    assert_eq!(requests.len(), 2);
    for (request, expected_id) in requests.iter().zip(["client-chosen", generated_id]) {
        let argv: Vec<&str> = request["argv"]
            .as_array()
            .unwrap()
            .iter()
            .map(Value::as_str)
            .map(Option::unwrap)
            .collect();
        assert_eq!(&argv[1..5], ["--json", "build", "start", "--project"]);
        let id_index = argv.iter().position(|arg| *arg == "--request-id").unwrap();
        assert_eq!(
            argv[id_index + 1],
            expected_id,
            "the echoed id must be the exact id sent on the wire"
        );
    }
    broker.abort();
}

#[tokio::test]
async fn a_log_or_preflight_reply_for_another_target_is_refused() {
    // A plausible envelope whose top-level request_id names a different
    // caller must never be published as this call's result.
    let cases = [
        (
            "job.logs",
            "job_logs",
            json!({"rows": [], "next_cursor": 0, "truncated": false}),
            json!({"job_id": "job-1"}),
        ),
        (
            "preflight",
            "preflight",
            json!({"checks": []}),
            json!({"project": "alpha"}),
        ),
    ];
    for (name, kind, data, args) in cases {
        let responder: Responder = Arc::new(move |request| {
            let argv = request["argv"].as_array().expect("argv is sent");
            let _sent = argv
                .iter()
                .position(|arg| arg.as_str() == Some("--request-id"))
                .and_then(|index| argv.get(index + 1))
                .and_then(Value::as_str);
            let mut envelope: Value =
                serde_json::from_str(&cli_envelope(kind, data.clone())).unwrap();
            envelope["request_id"] = json!("someone-else");
            exec_response(&serde_json::to_string(&envelope).unwrap(), false)
        });
        let (_temp, sdk, seen, broker) = harness_with("wrong-target", responder).await;
        let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
        let response = handle_request(&executor, call(json!(1), name, args)).await;
        assert_eq!(result(&response)["isError"], true, "{name}: {response}");
        assert!(
            content_text(&response).contains("wrong_target"),
            "{name}: {response}"
        );
        assert_eq!(seen.all().len(), 1, "{name}: exactly one broker call");
        broker.abort();
    }
}

#[tokio::test]
async fn every_tool_sends_the_computed_request_id() {
    // The fake remote echoes the id it actually received. If a tool omits
    // --request-id, the wire id and the echoed id cannot agree.
    let cases = [
        (
            "job.logs",
            "job_logs",
            json!({"rows": [], "next_cursor": 0, "truncated": false}),
            json!({"job_id": "job-1"}),
        ),
        (
            "preflight",
            "preflight",
            json!({"checks": []}),
            json!({"project": "alpha"}),
        ),
    ];
    for (name, kind, data, args) in cases {
        let responder: Responder = Arc::new(move |request| {
            let argv = request["argv"].as_array().expect("argv is sent");
            let id = argv
                .iter()
                .position(|arg| arg.as_str() == Some("--request-id"))
                .and_then(|index| argv.get(index + 1))
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut data = data.clone();
            data["request_id"] = json!(id);
            exec_response(&cli_envelope(kind, data), false)
        });
        let (_temp, sdk, seen, broker) = harness_with("sent-id", responder).await;
        let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
        let response = handle_request(&executor, call(json!(1), name, args)).await;
        assert_eq!(result(&response)["isError"], false, "{name}: {response}");
        let payload: Value = serde_json::from_str(&content_text(&response)).unwrap();
        let echoed = if name == "job.logs" {
            payload["logs"]["request_id"].as_str()
        } else {
            payload["report"]["request_id"].as_str()
        };
        let echoed = echoed.unwrap_or_default();
        let requests = seen.all();
        assert_eq!(requests.len(), 1, "{name}: exactly one broker call");
        let argv = requests[0]["argv"].as_array().unwrap();
        let index = argv
            .iter()
            .position(|arg| arg.as_str() == Some("--request-id"))
            .unwrap_or_else(|| panic!("{name}: no --request-id on the wire: {argv:?}"));
        assert_eq!(
            argv.get(index + 1).and_then(Value::as_str),
            Some(echoed),
            "{name}: the wire id must be the id echoed in the successful reply"
        );
        broker.abort();
    }
}

#[tokio::test]
async fn destructive_calls_send_the_call_token_and_job_cancel_maps_state() {
    let (_temp, sdk, seen, broker) = harness(
        "cancel",
        exec_response(
            &cli_envelope("job_cancel", json!({"state": "cancelled"})),
            false,
        ),
    )
    .await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(json!(1), "job.cancel", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response)["isError"], false, "{response}");
    let requests = seen.all();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["call_token"], CALL);
    let argv: Vec<&str> = requests[0]["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(Value::as_str)
        .map(Option::unwrap)
        .collect();
    assert_eq!(&argv[1..6], ["--json", "job", "cancel", "--job", "job-1"]);
    assert_eq!(argv[6], "--request-id", "{argv:?}");
    assert!(argv[7].starts_with("kiln-"), "{argv:?}");
    broker.abort();
}

#[tokio::test]
async fn call_token_is_mandatory_for_tools_call() {
    let (_temp, sdk, seen, _broker) = harness("token", exec_response("", false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        request(
            json!(1),
            "tools/call",
            json!({"name": "projects", "arguments": {}}),
        ),
    )
    .await;
    assert!(error(&response)["message"]
        .as_str()
        .unwrap()
        .to_lowercase()
        .contains("token"));
    assert!(
        seen.all().is_empty(),
        "no broker call may be made without a token"
    );
}

#[tokio::test]
async fn unknown_fields_fail_before_the_broker() {
    let (_temp, sdk, seen, _broker) = harness("fields", exec_response("", false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(json!(1), "projects", json!({"project": "alpha"})),
    )
    .await;
    assert!(
        error(&response)["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("unknown"),
        "{response}"
    );
    assert!(
        seen.all().is_empty(),
        "schema failure must not reach the broker"
    );

    let response = handle_request(
        &executor,
        call(
            json!(2),
            "job.logs",
            json!({"job_id": "job-1", "include_secrets": true}),
        ),
    )
    .await;
    assert!(
        error(&response)["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("unknown"),
        "{response}"
    );
    assert!(seen.all().is_empty());
}

#[tokio::test]
async fn unknown_tools_fail_before_the_broker() {
    let (_temp, sdk, seen, _broker) = harness("unknown-tool", exec_response("", false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(&executor, call(json!(1), "kiln.shell", json!({}))).await;
    assert!(
        error(&response)["message"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("unknown"),
        "{response}"
    );
    assert!(seen.all().is_empty());
}

#[tokio::test]
async fn broker_refusal_maps_to_a_safe_tool_error() {
    let (_temp, sdk, seen, _broker) = harness(
        "refusal",
        json!({
            "ok": false,
            "kind": "refused",
            "message": format!("denied {BROKER_TOKEN} {CALL} {ENDPOINT_SECRET} {HOST_PATH}")
        }),
    )
    .await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(&executor, call(json!(1), "projects", json!({}))).await;
    assert_eq!(result(&response)["isError"], true);
    let text = content_text(&response);
    let payload: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(payload["code"], "broker_refused");
    assert!(!text.contains(BROKER_TOKEN), "{text}");
    assert!(!text.contains(CALL), "{text}");
    assert!(!text.contains(ENDPOINT_SECRET), "{text}");
    assert!(!text.contains(HOST_PATH), "{text}");
    assert_eq!(seen.all().len(), 1);
}

#[tokio::test]
async fn truncation_and_unknown_job_state_are_not_reported_as_success() {
    let oversized = "x".repeat(4096);
    let (_temp, sdk, _seen, _broker) = harness(
        "truncated",
        exec_response(
            &cli_envelope("job_status", json!({"state": "succeeded"})),
            true,
        ),
    )
    .await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(json!(1), "job.status", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response)["isError"], true);
    let text = content_text(&response);
    assert!(text.to_lowercase().contains("truncat"), "{text}");
    assert!(!text.contains(&oversized));

    let (_temp2, sdk2, _seen2, _broker2) = harness(
        "unknown-state",
        exec_response(
            &cli_envelope("job_status", json!({"state": "maybe"})),
            false,
        ),
    )
    .await;
    let executor2 = PluginExecutor::new(sdk2, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor2,
        call(json!(2), "job.status", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response)["isError"], true);
    let text = content_text(&response);
    assert!(text.to_lowercase().contains("unknown"), "{text}");
}

#[tokio::test]
async fn an_unknown_status_and_an_unknown_cancel_are_errors_not_successes() {
    // A truthful `unknown` from the CLI is never a successful MCP tool call.
    let (_temp, sdk, _seen, _broker) = harness(
        "status-unknown",
        exec_response(
            &cli_envelope("job_status", json!({"state": "unknown"})),
            false,
        ),
    )
    .await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(json!(1), "job.status", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response)["isError"], true, "{response}");
    assert!(
        content_text(&response).contains("unknown_state"),
        "{response}"
    );

    let (_temp2, sdk2, _seen2, _broker2) = harness(
        "cancel-unknown",
        exec_response(
            &cli_envelope("job_cancel", json!({"state": "unknown"})),
            false,
        ),
    )
    .await;
    let executor2 = PluginExecutor::new(sdk2, ENDPOINT_SECRET.to_owned());
    let response2 = handle_request(
        &executor2,
        call(json!(2), "job.cancel", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response2)["isError"], true, "{response2}");
    assert!(
        content_text(&response2).contains("unknown_state"),
        "{response2}"
    );

    // The rule rejects only `unknown`: known terminal states stay successful.
    let (_temp3, sdk3, _seen3, _broker3) = harness(
        "status-succeeded",
        exec_response(
            &cli_envelope("job_status", json!({"state": "succeeded"})),
            false,
        ),
    )
    .await;
    let executor3 = PluginExecutor::new(sdk3, ENDPOINT_SECRET.to_owned());
    let response3 = handle_request(
        &executor3,
        call(json!(3), "job.status", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response3)["isError"], false, "{response3}");

    let (_temp4, sdk4, _seen4, _broker4) = harness(
        "cancel-cancelled",
        exec_response(
            &cli_envelope("job_cancel", json!({"state": "cancelled"})),
            false,
        ),
    )
    .await;
    let executor4 = PluginExecutor::new(sdk4, ENDPOINT_SECRET.to_owned());
    let response4 = handle_request(
        &executor4,
        call(json!(4), "job.cancel", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response4)["isError"], false, "{response4}");
}

#[tokio::test]
async fn oversized_cli_output_is_rechecked_on_read() {
    let stdout = cli_envelope(
        "job_logs",
        json!({"rows": [{"line": "y".repeat(200_000)}], "next_cursor": 1, "truncated": false}),
    );
    let (_temp, sdk, _seen, _broker) = harness("caps", exec_response(&stdout, false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(
            json!(1),
            "job.logs",
            json!({"job_id": "job-1", "limit": 100}),
        ),
    )
    .await;
    assert_eq!(result(&response)["isError"], true, "{response}");
    let text = content_text(&response);
    let payload: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(payload["code"], "output_cap");
    assert!(!text.contains(&"y".repeat(200_000)));
}

#[tokio::test]
async fn secrets_and_host_paths_in_cli_output_are_redacted() {
    let stdout = cli_envelope(
        "projects",
        json!([{
            "id": "alpha",
            "root_present": true,
            "package_mode": false,
            "diagnostic": format!("token={BROKER_TOKEN} key={ENDPOINT_SECRET} home={HOST_PATH}")
        }]),
    );
    let (_temp, sdk, _seen, _broker) = harness("redaction", exec_response(&stdout, false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(&executor, call(json!(1), "projects", json!({}))).await;
    let text = serde_json::to_string(&response).unwrap();
    assert!(!text.contains(BROKER_TOKEN), "{text}");
    assert!(!text.contains(ENDPOINT_SECRET), "{text}");
    assert!(!text.contains(HOST_PATH), "{text}");
    assert!(text.contains("[REDACTED]"));
}

#[tokio::test]
async fn a_secret_in_an_object_key_or_bare_value_is_redacted_at_the_mcp_boundary() {
    let stdout = cli_envelope(
        "job_status",
        json!({
            "state": "succeeded",
            "token=abc123": "ok",
            "nested": {"password=xyz": "v"}
        }),
    );
    let (_temp, sdk, _seen, _broker) =
        harness("mcp-key-redaction", exec_response(&stdout, false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(json!(1), "job.status", json!({"job_id": "job-1"})),
    )
    .await;
    let text = content_text(&response);
    assert!(text.contains("[REDACTED]"), "{text}");
    assert!(!text.contains("abc123"), "{text}");
    assert!(!text.contains("xyz"), "{text}");
    assert!(text.contains("succeeded"), "{text}");
}

#[tokio::test]
async fn envelope_for_the_wrong_job_fails_closed() {
    let stdout = cli_envelope(
        "job_status",
        json!({"job_id": "some-other-job", "state": "succeeded"}),
    );
    let (_temp, sdk, _seen, _broker) = harness("wrong-target", exec_response(&stdout, false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(json!(1), "job.status", json!({"job_id": "job-1"})),
    )
    .await;
    assert_eq!(result(&response)["isError"], true, "{response}");
    let text = content_text(&response);
    let payload: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(payload["code"], "wrong_target");
}

#[tokio::test]
async fn nested_preflight_and_job_text_is_redacted_and_bounded() {
    let long = "A".repeat(9000);
    let stdout = cli_envelope(
        "preflight",
        json!({
            "checks": [{
                "id": "toolchain",
                "status": "fail",
                "message": format!("Authorization: Bearer {BROKER_TOKEN} {long}"),
                "next_action": format!("PASSWORD={BROKER_TOKEN} at {HOST_PATH}")
            }],
            "drift": {"status": "dirty", "summary": format!("-----BEGIN PRIVATE KEY----- {long}")}
        }),
    );
    let (_temp, sdk, _seen, _broker) = harness("nested", exec_response(&stdout, false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let response = handle_request(
        &executor,
        call(json!(1), "preflight", json!({"project": "alpha"})),
    )
    .await;
    let text = content_text(&response);
    assert!(!text.contains(BROKER_TOKEN), "{text}");
    assert!(!text.contains(HOST_PATH), "{text}");
    assert!(!text.contains(&long), "{text}");
    assert!(text.contains("[REDACTED]"));
}

#[test]
fn job_logs_schema_and_argument_bounds() {
    let tools = plugin::tools_list();
    let logs = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "job.logs")
        .unwrap();
    let schema = &logs["inputSchema"];
    assert_eq!(schema["additionalProperties"], false);
    let cursor = &schema["properties"]["cursor"];
    let limit = &schema["properties"]["limit"];
    assert_eq!(cursor["type"], "integer");
    assert_eq!(cursor["minimum"], 0);
    assert_eq!(cursor["maximum"], 16_777_216);
    assert_eq!(limit["type"], "integer");
    assert_eq!(limit["minimum"], 1);
    assert_eq!(limit["maximum"], 8192);

    let spec = plugin::tool("job.logs").unwrap();
    let args = |value: Value| value.as_object().cloned().unwrap();
    assert!(
        plugin::validate_arguments(spec, &args(json!({"job_id": "job-1", "cursor": 12345})))
            .is_ok()
    );
    assert!(plugin::validate_arguments(
        spec,
        &args(json!({"job_id": "job-1", "cursor": 16_777_216, "limit": 8192}))
    )
    .is_ok());
    for bad in [
        json!({"job_id": "job-1", "cursor": 16_777_217}),
        json!({"job_id": "job-1", "limit": 8193}),
        json!({"job_id": "job-1", "limit": 0}),
    ] {
        assert!(
            plugin::validate_arguments(spec, &args(bad.clone())).is_err(),
            "{bad} must be rejected"
        );
    }
}

#[tokio::test]
async fn invalid_job_logs_arguments_never_reach_the_broker() {
    let stdout = cli_envelope(
        "job_logs",
        json!({"rows": [], "next_cursor": 0, "truncated": false}),
    );
    let (_temp, sdk, seen, _broker) =
        harness("job-log-bounds", exec_response(&stdout, false)).await;
    let executor = PluginExecutor::new(sdk, ENDPOINT_SECRET.to_owned());
    let spec = plugin::tool("job.logs").unwrap();
    let args = |value: Value| value.as_object().cloned().unwrap();

    for bad in [
        json!({"job_id": "job-1", "cursor": 16_777_217}),
        json!({"job_id": "job-1", "limit": 8193}),
        json!({"job_id": "job-1", "limit": 0}),
    ] {
        let outcome = plugin::execute(&executor, spec, &args(bad.clone()), CALL).await;
        assert!(outcome.is_error, "{bad}: {}", outcome.payload);
        assert_eq!(outcome.payload["code"], "invalid_arguments", "{bad}");
    }
    assert!(
        seen.all().is_empty(),
        "invalid arguments must not produce a broker call"
    );

    let accepted = args(json!({"job_id": "job-1", "cursor": 12345}));
    let outcome = plugin::execute(&executor, spec, &accepted, CALL).await;
    assert!(!outcome.is_error, "{}", outcome.payload);
    assert_eq!(seen.all().len(), 1, "an accepted cursor reaches the broker");
}
