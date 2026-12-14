use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[tokio::test]
async fn state_get_returns_the_document_and_health_over_mcp() {
    let device = start("mcp-state-get").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let reply = client.call("state.get", json!({})).await;

    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
    assert_eq!(
        document["state"]["schema"],
        summrise_core::SCHEMA_VERSION,
        "the state half is the document /api/state would answer: {document}"
    );
    assert_eq!(
        document["state"]["install"]["dir"],
        device.config.install.display().to_string()
    );
    assert_eq!(document["health"]["status"], "ok");
    assert_eq!(
        document["health"]["version"],
        env!("CARGO_PKG_VERSION"),
        "health names the release this process was started as"
    );
    assert_eq!(
        document["health"]["pid"].as_u64(),
        Some(u64::from(std::process::id()))
    );
    assert_eq!(
        document["health"]["poisoned"], false,
        "a readable document is not poisoned: {document}"
    );
    let events = document["events"]
        .as_array()
        .unwrap_or_else(|| panic!("state.get answers an event tail: {document}"));
    assert_eq!(
        events.len(),
        1,
        "this call is audited before it runs, so it is the quiet device's only event: {document}"
    );
    assert_eq!(events[0]["event"], "begin", "{document}");
    assert_eq!(events[0]["tool"], "state.get", "{document}");
}
#[tokio::test]
async fn state_get_names_the_record_and_its_bounds() {
    let (server, _config, _bus, _dir) = journaled_server("mcp-state-record");
    let reply = tools_call(&server, "state.get", json!({})).await;
    assert!(reply.get("error").is_none(), "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("state.get answers one document");
    let record = &document["record"];
    assert!(
        record["path"]
            .as_str()
            .is_some_and(|path| path.ends_with("record.db")),
        "the page can name the file: {document}"
    );
    assert_eq!(record["schema_version"], 1);
    assert!(
        record["last_seq"].as_u64().is_some_and(|seq| seq >= 1),
        "the audited call is a row: {document}"
    );
    assert!(
        record["oldest_seq"].as_u64().is_some_and(|seq| seq >= 1),
        "the retained window starts at the first row: {document}"
    );
}
#[tokio::test]
async fn state_get_returns_the_event_tail_oldest_first() {
    let device = start("mcp-state-events").await;
    fs::write(
        device.config.data.join("events.jsonl"),
        "{\"ts_ms\":1,\"kind\":\"repaired\",\"from\":\"baseline\"}\n\
         {\"ts_ms\":2,\"kind\":\"state_quarantined\"}\n\
         a line the device wrote but did not encode as JSON\n",
    )
    .expect("the event fixture is written");
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let reply = client.call("state.get", json!({})).await;

    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
    let events = document["events"]
        .as_array()
        .unwrap_or_else(|| panic!("state.get answers an event tail: {document}"));
    assert_eq!(
        events[..3],
        [
            json!({ "ts_ms": 1, "kind": "repaired", "from": "baseline" }),
            json!({ "ts_ms": 2, "kind": "state_quarantined" }),
            json!("a line the device wrote but did not encode as JSON"),
        ],
        "the tail is the device's lines, oldest first, and a line that is not JSON survives as text: {document}"
    );
    assert_eq!(
        events.len(),
        4,
        "the device wrote three lines and audited this call: {document}"
    );
    assert_eq!(
        events[3]["tool"], "state.get",
        "the call reading the tail is its newest event: {document}"
    );
}
#[tokio::test]
async fn state_get_still_answers_when_the_event_log_is_absent() {
    let device = start("mcp-state-no-events").await;
    assert!(
        !device.config.data.join("events.jsonl").exists(),
        "the fixture starts without an event log"
    );
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let reply = client.call("state.get", json!({})).await;

    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
    let events = document["events"]
        .as_array()
        .unwrap_or_else(|| panic!("state.get answers an event tail: {document}"));
    assert_eq!(
        events.len(),
        1,
        "a missing log contributes nothing; this call's own audit line is the only event: {document}"
    );
    assert_eq!(events[0]["event"], "begin", "{document}");
    assert_eq!(events[0]["tool"], "state.get", "{document}");
    assert_eq!(document["health"]["status"], "ok", "{document}");
}
#[tokio::test]
async fn state_get_survives_an_unreadable_event_log() {
    let device = start("mcp-state-events-unreadable").await;
    // A log that is not UTF-8 is unwritable as text but still appendable, so the call reaches
    // the handler and the best-effort read is the thing under test.
    fs::write(device.config.data.join("events.jsonl"), [0xff, 0xfe])
        .expect("the unreadable fixture is written");
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let reply = client.call("state.get", json!({})).await;

    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("state.get returns one JSON document");
    assert_eq!(
        document["events"],
        Value::Null,
        "an unreadable event log is 'the device cannot say', not a claim that nothing was recorded: {document}"
    );
    assert_eq!(
        document["health"]["status"], "ok",
        "the document half still answers: {document}"
    );
}
#[tokio::test]
async fn state_get_reports_a_poisoned_document_without_failing_the_call() {
    let device = start("mcp-state-poisoned").await;
    fs::write(
        device.config.data.join("state.json"),
        "{ this is not a state document",
    )
    .expect("the corrupt fixture is written");
    fs::write(
        device.config.data.join("events.jsonl"),
        "{\"ts_ms\":7,\"kind\":\"state_quarantined\"}\n",
    )
    .expect("the event fixture is written");
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let reply = client.call("state.get", json!({})).await;

    assert!(reply.get("error").is_none(), "{reply}");
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    let document: Value =
        serde_json::from_str(text_of(&reply)).expect("the failure is a document, not an error");
    assert_eq!(
        document["state"],
        Value::Null,
        "an unreadable document is reported as absent, not invented: {document}"
    );
    assert_eq!(
        document["health"]["status"], "degraded",
        "health is the same readiness answer /api/health gives: {document}"
    );
    assert_eq!(document["health"]["poisoned"], true);
    assert!(
        document["health"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("state:")),
        "the reason names the poisoned subsystem: {document}"
    );
    assert_eq!(
        document["events"][0],
        json!({ "ts_ms": 7, "kind": "state_quarantined" }),
        "a poisoned document does not hide the events the device still has: {document}"
    );
    assert_eq!(
        document["events"][1]["tool"], "state.get",
        "the events half still answers even though the document half is poisoned: {document}"
    );
}
