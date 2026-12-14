//! The next-hint unit cluster: what a refusal's structured next step says, keeps and
//! does not say, including the one-shot runs.exec ids.

use super::*;

/// A `txn_ended` JSON-RPC error gains a structured next step and keeps its own fields.
#[test]
fn a_txn_ended_error_names_the_next_call() {
    let mut reply = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 7,
        "error": {
            "code": -32000,
            "message": "runs.exec: txn_ended: that transaction has ended; begin a new one",
        },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Error(error) = reply else {
        panic!("the reply stays an error");
    };
    assert_eq!(error["id"], json!(7));
    assert_eq!(error["error"]["data"]["next"]["action"], json!("begin_txn"));
    assert_eq!(error["error"]["data"]["next"]["tool"], json!("txn.begin"));
    assert_eq!(error["error"]["data"]["next"]["reason"], json!("txn_ended"));
}

/// A tool-level `txn_ended` refusal gets the same data under `structuredContent`, merged.
#[test]
fn a_txn_ended_tool_refusal_merges_the_next_hint() {
    let mut reply = Reply::Result(json!({
        "content": [{ "type": "text", "text": "runs.exec: txn_ended: begin a new one" }],
        "isError": true,
        "structuredContent": { "txn": "txn-1" },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Result(result) = reply else {
        panic!("the reply stays a result");
    };
    assert_eq!(result["structuredContent"]["txn"], json!("txn-1"));
    assert_eq!(
        result["structuredContent"]["next"]["action"],
        json!("begin_txn")
    );
}

/// A `session_required` JSON-RPC error names the session step, bounded like every hint.
#[test]
fn a_session_required_error_names_the_session_step() {
    let mut reply = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "error": {
            "code": -32000,
            "message": "files.write: session_required: this call must ride a session",
        },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Error(error) = reply else {
        panic!("the reply stays an error");
    };
    assert_eq!(error["id"], json!(3));
    let next = &error["error"]["data"]["next"];
    assert_eq!(next["action"], json!("create_session"));
    assert_eq!(next["tool"], json!("terminal.create"));
    assert_eq!(next["reason"], json!("session_required"));
    let hint = next["hint"].as_str().expect("a hint");
    assert!(!hint.is_empty());
    assert!(
        hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
        "the hint stays bounded: {hint}"
    );
}

/// A tool-level `session_required` refusal merges its hint into structuredContent.
#[test]
fn a_session_required_tool_refusal_merges_the_next_hint() {
    let mut reply = Reply::Result(json!({
        "content": [{ "type": "text", "text": "txn.begin: session_required: create one" }],
        "isError": true,
        "structuredContent": { "hint": "the device's own field" },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Result(result) = reply else {
        panic!("the reply stays a result");
    };
    assert_eq!(
        result["structuredContent"]["hint"],
        json!("the device's own field"),
        "a device field is never overwritten"
    );
    assert_eq!(
        result["structuredContent"]["next"]["action"],
        json!("create_session")
    );
}

/// The full machine id the refusal came from: the value a caller passes as `device`.
const REFUSING_DEVICE: &str = "4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687";

/// The top denial must hand the caller the exact recovery call: which tool, on which device,
/// with which arguments, rather than an English instruction the agent has to reconstruct.
#[test]
fn a_session_required_hint_carries_the_exact_next_call_on_the_refusing_device() {
    let mut reply = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 9,
        "error": {
            "code": -32000,
            "message": "files.list: session_required: this call must ride a session",
        },
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Error(error) = reply else {
        panic!("the reply stays an error");
    };
    assert_eq!(
        error["error"]["message"],
        json!("files.list: session_required: this call must ride a session"),
        "the hint is additive; the device's refusal is untouched"
    );
    let next = &error["error"]["data"]["next"];
    assert_eq!(next["action"], json!("create_session"));
    assert_eq!(next["reason"], json!("session_required"));
    assert_eq!(next["call"]["tool"], json!("terminal.create"));
    assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
    assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
    let hint = next["hint"].as_str().expect("a hint");
    assert!(
        hint.contains("terminal.create"),
        "the prose names the next tool: {hint}"
    );
    assert!(
        hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
        "the hint stays bounded: {hint}"
    );
}

/// A tool-level `session_required` refusal carries the same exact call under structuredContent.
#[test]
fn a_session_required_tool_refusal_carries_the_exact_next_call() {
    let mut reply = Reply::Result(json!({
        "content": [{ "type": "text", "text": "host.facts: session_required: create one" }],
        "isError": true,
    }));
    add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
    let Reply::Result(result) = reply else {
        panic!("the reply stays a result");
    };
    let next = &result["structuredContent"]["next"];
    assert_eq!(next["call"]["tool"], json!("terminal.create"));
    assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
    assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
}

/// Every other answer is left exactly as the device sent it.
#[test]
fn a_plain_refusal_is_not_given_a_next_hint() {
    let mut error = Reply::Error(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "error": { "code": -32000, "message": "runs.exec: txn_required: begin a transaction" },
    }));
    add_refusal_next_hint(&mut error, REFUSING_DEVICE);
    let Reply::Error(error) = error else {
        panic!("the reply stays an error");
    };
    assert!(
        error["error"].get("data").is_none(),
        "a refusal with no next step is unchanged: {error}"
    );

    let mut result = Reply::Result(json!({
        "content": [{ "type": "text", "text": "ok" }],
        "isError": false,
    }));
    add_refusal_next_hint(&mut result, REFUSING_DEVICE);
    let Reply::Result(result) = result else {
        panic!("the reply stays a result");
    };
    assert!(
        result.get("structuredContent").is_none(),
        "a success answer is unchanged: {result}"
    );
}

/// An ambiguous device argument names the machine id as the next step; a scope refusal does not.
#[test]
fn an_ambiguous_device_refusal_carries_the_machine_id_step() {
    let (message, data) = device_resolution_refusal("SAME", &DeviceResolution::Ambiguous);
    assert!(message.contains("ambiguous"), "{message}");
    assert_eq!(data["device"], json!("SAME"));
    assert_eq!(data["next"]["action"], json!("use_machine_id"));
    assert!(
        data["next"]["hint"]
            .as_str()
            .expect("a hint")
            .chars()
            .count()
            <= crate::mcp::NEXT_HINT_MAX_CHARS
    );

    let candidates = vec![
        DeviceRef {
            id: "a".to_owned(),
            name: None,
        },
        DeviceRef {
            id: "b".to_owned(),
            name: None,
        },
    ];
    let (message, data) =
        device_resolution_refusal("files", &DeviceResolution::AmbiguousService(candidates));
    assert!(message.contains("ambiguous"), "{message}");
    assert_eq!(data["next"]["action"], json!("use_machine_id"));

    // The scope refusal keeps its answer: same sentence shape, data with only the device.
    let (message, data) = device_resolution_refusal("elsewhere", &DeviceResolution::OutOfScope);
    assert!(message.contains("not permitted"), "{message}");
    assert_eq!(data, json!({ "device": "elsewhere" }));
}

/// A bare `runs.exec` is the one-shot's case; every explicit value keeps the old path.
#[test]
fn a_bare_runs_exec_is_the_only_one_shot() {
    let call = |tool: &str, arguments: Value| {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        })
    };
    assert!(bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname" })
    )));
    assert!(!bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname", "txn": "txn-1" })
    )));
    assert!(!bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname", "session": "session-1" })
    )));
    assert!(!bare_runs_exec(&call(
        "files.write",
        json!({ "path": "x", "content": "y" })
    )));
    // An empty txn is absent, the same rule tag_request applies.
    assert!(bare_runs_exec(&call(
        "runs.exec",
        json!({ "command": "hostname", "txn": "" })
    )));
}

/// The one-shot's ids join the run's own facts in the result the caller reads back.
#[test]
fn a_one_shot_result_carries_its_ids() {
    let one = OneShot {
        session: "session-1".to_owned(),
        txn: "txn-1".to_owned(),
    };
    let run = json!({ "id": "run-1", "exit_code": 0 });
    let mut reply = Reply::Result(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "content": [{ "type": "text", "text": run.to_string() }],
            "isError": false,
            "structuredContent": run,
        }
    }));
    attach_one_shot_ids(&mut reply, &one);
    let Reply::Result(response) = reply else {
        panic!("a result")
    };
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("the run's text");
    let body: Value = serde_json::from_str(text).expect("the run's JSON");
    assert_eq!(body["txn"], json!("txn-1"));
    assert_eq!(body["session"], json!("session-1"));
    assert_eq!(body["auto"], json!(true));
    assert_eq!(body["exit_code"], json!(0), "the run's own facts are kept");
    assert_eq!(
        response["result"]["structuredContent"]["txn"],
        json!("txn-1")
    );
}
