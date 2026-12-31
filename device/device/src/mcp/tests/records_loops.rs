//! Operation records and repro loops through the real MCP doors: the task gate, the seven AI
//! record tools and the operator-only purge, the `task.begin` related-record suggestion, the
//! `task.end({record})` one-call capture (success, invalid-means-task-not-ended, storage failure
//! still ends, reserved-key dedupe), and an end-to-end loop with `runs.exec` (dry run, start,
//! wait, key replay/conflict, stop idempotency, evidence and audit attribution, survives end).

use super::super::*;
use super::fixture::*;
use super::helpers::*;

async fn call(client: &mut Client, name: &str, arguments: Value) -> Value {
    let response = client
        .request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )
        .await;
    assert_eq!(response.status(), 200, "tools/call {name} is answered");
    message_json(response).await
}

fn answer_of(message: &Value) -> Value {
    assert_eq!(
        message["result"]["isError"], false,
        "tool call succeeded: {message}"
    );
    let text = message["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("a text answer: {message}"));
    serde_json::from_str(text).unwrap_or_else(|error| panic!("answer is JSON ({error}): {text}"))
}

fn refusal_code(message: &Value) -> String {
    assert_eq!(
        message["result"]["isError"], true,
        "tool call was refused: {message}"
    );
    message["result"]["structuredContent"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// One raw JSON-RPC call to the local page's `/api/local/mcp` door (the panel holder). The
/// fixture boots with `config.port = 0`, so the same-origin page origin is `http://127.0.0.1:0`.
async fn page_call(device: &Device, id: u64, name: &str, arguments: Value) -> Value {
    let base = device.mcp_url.trim_end_matches("/mcp");
    let response = reqwest::Client::new()
        .post(format!("{base}/api/local/mcp"))
        .header("content-type", "application/json")
        .header("origin", "http://127.0.0.1:0")
        .body(
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
            .to_string(),
        )
        .send()
        .await
        .expect("the page door answers");
    assert_eq!(response.status(), 200, "the page door answers JSON-RPC");
    let body = response
        .text()
        .await
        .expect("the page door body is readable");
    serde_json::from_str(&body).unwrap_or_else(|error| panic!("JSON-RPC body: {error}: {body}"))
}

async fn begin(client: &mut Client, title: &str, plan: Option<Value>) -> String {
    let mut arguments = json!({ "title": title });
    if let Some(plan) = plan {
        arguments["plan"] = plan;
    }
    let begun = call(client, "task.begin", arguments).await;
    let badge = answer_of(&begun);
    assert_eq!(badge["state"], "running", "{badge}");
    badge["task_id"]
        .as_str()
        .expect("task.begin answers the id")
        .to_owned()
}

fn record_content(title: &str, scenario: &str, steps: &[&str]) -> Value {
    json!({
        "title": title,
        "scenario": scenario,
        "steps": steps,
        "verification": "the check prints ok",
        "notes": "none",
        "tags": ["runbook", "release"],
    })
}

async fn list_names(client: &mut Client) -> Vec<String> {
    let response = client.request("tools/list", json!({})).await;
    assert_eq!(response.status(), 200);
    let message = message_json(response).await;
    message["result"]["tools"]
        .as_array()
        .expect("tools/list answers tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("a tool name").to_owned())
        .collect()
}

#[tokio::test]
async fn records_and_loops_need_a_running_task_and_manage_is_never_on_the_ai_surface() {
    let device = start("mcp-records-task-gate").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // The catalogue is the core profile: records (7) and loops (4) are advertised; the
    // operator-only purge is not.
    let names = list_names(&mut client).await;
    for tool in [
        "records.save",
        "records.update",
        "records.delete",
        "records.restore",
        "records.get",
        "records.search",
        "records.list",
        "loops.start",
        "loops.status",
        "loops.stop",
        "loops.list",
    ] {
        assert!(
            names.iter().any(|name| name == tool),
            "{tool} advertised: {names:?}"
        );
    }
    assert!(
        !names.iter().any(|name| name == "records.manage"),
        "records.manage is operator-only and never advertised: {names:?}"
    );

    // No running task: both capabilities refuse `task_required` before any side effect, and
    // nothing is written to the records journal.
    let refused = call(
        &mut client,
        "records.save",
        record_content("must not land", "no task", &["one"]),
    )
    .await;
    assert_eq!(refusal_code(&refused), "task_required", "{refused}");
    let refused = call(&mut client, "loops.list", json!({})).await;
    assert_eq!(refusal_code(&refused), "task_required", "{refused}");
    let raw = fs::read_to_string(device.config.data.join("records.jsonl")).unwrap_or_default();
    assert!(
        raw.is_empty(),
        "no record was written without a task: {raw}"
    );

    // `records.manage` is refused as an internal/operator-only tool on the AI door, before
    // dispatch: the answer is a JSON-RPC error (-32602), never a tool success.
    let managed = client
        .request(
            "tools/call",
            json!({
                "name": "records.manage",
                "arguments": { "id": "rec-0123456789abcdef-boot-1", "op": "purge" }
            }),
        )
        .await;
    assert_eq!(managed.status(), 200);
    let managed = message_json(managed).await;
    assert_eq!(
        managed["error"]["code"],
        json!(-32602),
        "records.manage is refused as an internal tool (-32602): {managed}"
    );
    assert!(
        managed["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("internal tool is not available to AI clients"),
        "the refusal names the internal-tool rule: {managed}"
    );
}

#[tokio::test]
async fn the_record_lifecycle_over_the_ai_door_is_revision_checked_redacted_and_off_the_audit() {
    let device = start("mcp-records-lifecycle").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let task_id = begin(&mut client, "Record lifecycle", None).await;

    // Save: server-filled provenance, task link, revision 1.
    let mut content = record_content(
        "SECRET_TITLE_MARKER release runbook",
        "SECRET_SCENARIO_MARKER when preparing a release",
        &["SECRET_STEP_MARKER run scripts/check.sh --fast"],
    );
    content["key"] = json!("lifecycle-key");
    let saved = answer_of(&call(&mut client, "records.save", content.clone()).await);
    assert_eq!(saved["saved"], true, "{saved}");
    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["redacted"], false);
    assert_eq!(saved["task_id"], task_id.as_str());
    let id = saved["id"].as_str().expect("record id").to_owned();
    assert!(id.starts_with("rec-"), "{id}");
    assert_eq!(saved["next"]["get"]["tool"], "records.get");
    assert_eq!(saved["next"]["get"]["arguments"]["id"], id.as_str());

    // The same key with the same content replays; different content answers record_key_conflict.
    let replay = answer_of(&call(&mut client, "records.save", content.clone()).await);
    assert_eq!(
        replay["id"],
        id.as_str(),
        "key replay returns the same record"
    );
    assert_eq!(replay["revision"], 1);
    let mut different = content.clone();
    different["title"] = json!("different content");
    let conflict = call(&mut client, "records.save", different).await;
    assert_eq!(refusal_code(&conflict), "record_key_conflict", "{conflict}");

    // The reserved `task-end:` key namespace belongs to task.end.
    let mut reserved = record_content("reserved key", "reserved", &["one"]);
    reserved["key"] = json!(format!("task-end:{task_id}"));
    let reserved = call(&mut client, "records.save", reserved).await;
    assert_eq!(refusal_code(&reserved), "record_invalid", "{reserved}");

    // A secret pasted into notes is redacted before it lands on disk.
    let secret = "sk-live-0123456789abcdefSECRET";
    let mut leaky = record_content("leaky notes", "secret handling", &["do not paste secrets"]);
    leaky["notes"] = json!(format!("export API_TOKEN={secret}"));
    let leaky = answer_of(&call(&mut client, "records.save", leaky).await);
    assert_eq!(leaky["redacted"], true, "{leaky}");
    let leaky_id = leaky["id"].as_str().expect("id").to_owned();
    let raw_journal =
        fs::read_to_string(device.config.data.join("records.jsonl")).expect("records journal");
    assert!(
        !raw_journal.contains(secret),
        "the secret reached the journal"
    );
    assert!(
        raw_journal.contains("[已脱敏]"),
        "the redaction marker is stored"
    );
    let got = answer_of(&call(&mut client, "records.get", json!({ "id": leaky_id })).await);
    assert_eq!(got["redacted"], true);

    // Get: full content, counts a use, and carries the loop evidence fields.
    let got = answer_of(&call(&mut client, "records.get", json!({ "id": id })).await);
    assert_eq!(got["id"], id.as_str());
    assert_eq!(got["title"], "SECRET_TITLE_MARKER release runbook");
    assert_eq!(
        got["steps"][0],
        "SECRET_STEP_MARKER run scripts/check.sh --fast"
    );
    assert_eq!(got["revision"], 1);
    assert_eq!(got["use_count"], 1, "an AI get counts one use");
    assert_eq!(got["task_id"], task_id.as_str());
    assert_eq!(got["machine_id"].as_str().map(str::len), Some(16), "{got}");
    assert_eq!(got["author"]["kind"], "ai");
    assert_eq!(got["client"]["name"], "device-test");
    assert_eq!(got["last_loop"], Value::Null);
    assert_eq!(got["active_loop"], Value::Null);

    // Search and list: summaries without bodies, plus the documented fields.
    let searched = answer_of(
        &call(
            &mut client,
            "records.search",
            json!({ "query": "SECRET_TITLE_MARKER", "tags": ["runbook"] }),
        )
        .await,
    );
    assert_eq!(searched["count"], 1, "{searched}");
    let row = &searched["records"][0];
    assert_eq!(row["id"], id.as_str());
    assert!(
        row.get("steps").is_none(),
        "a summary has no step body: {row}"
    );
    assert!(row.get("scenario").is_none());
    for key in [
        "id",
        "title",
        "scenario_preview",
        "tags",
        "revision",
        "source",
        "author",
        "use_count",
        "last_used_at_ms",
        "updated_at_ms",
        "task_id",
        "machine_id",
        "deleted",
        "redacted",
        "has_repro",
        "last_loop_state",
        "last_loop_at_ms",
    ] {
        assert!(row.get(key).is_some(), "summary names {key}: {row}");
    }
    assert_eq!(row["use_count"], 1);
    assert_eq!(row["last_loop_state"], Value::Null);
    let listed = answer_of(&call(&mut client, "records.list", json!({})).await);
    assert!(listed["count"].as_u64().unwrap_or(0) >= 2);
    assert_eq!(listed["usage"]["active"], 2);
    assert_eq!(listed["usage"]["active_max"], 5_000);

    // Update: revision-checked; a stale revision answers record_conflict with the current one.
    let updated = answer_of(
        &call(
            &mut client,
            "records.update",
            json!({ "id": id, "revision": 1, "steps": ["new first step", "new second step"] }),
        )
        .await,
    );
    assert_eq!(updated["updated"], true);
    assert_eq!(updated["revision"], 2);
    assert_eq!(updated["use_count"], 1);
    let stale = call(
        &mut client,
        "records.update",
        json!({ "id": id, "revision": 1, "notes": "stale write" }),
    )
    .await;
    assert_eq!(refusal_code(&stale), "record_conflict", "{stale}");
    assert_eq!(stale["result"]["structuredContent"]["current_revision"], 2);
    let got = answer_of(&call(&mut client, "records.get", json!({ "id": id })).await);
    assert_eq!(got["steps"][0], "new first step");

    // Delete -> recycle bin; the active list hides it, `deleted: true` shows it.
    let deleted = answer_of(
        &call(
            &mut client,
            "records.delete",
            json!({ "id": id, "revision": 2 }),
        )
        .await,
    );
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["revision"], 3);
    let got_deleted = answer_of(&call(&mut client, "records.get", json!({ "id": id })).await);
    assert_eq!(got_deleted["deleted"], true);
    let active = answer_of(
        &call(
            &mut client,
            "records.search",
            json!({ "query": "SECRET_TITLE_MARKER" }),
        )
        .await,
    );
    assert_eq!(
        active["count"], 0,
        "a deleted record leaves the active search: {active}"
    );
    let bin = answer_of(&call(&mut client, "records.list", json!({ "deleted": true })).await);
    assert_eq!(bin["records"][0]["id"], id.as_str());
    assert_eq!(bin["records"][0]["deleted"], true);

    // Restore: back to active at revision 4.
    let restored = answer_of(
        &call(
            &mut client,
            "records.restore",
            json!({ "id": id, "revision": 3 }),
        )
        .await,
    );
    assert_eq!(restored["restored"], true);
    assert_eq!(restored["deleted"], false);
    assert_eq!(restored["revision"], 4);
    let got_restored = answer_of(&call(&mut client, "records.get", json!({ "id": id })).await);
    assert_eq!(got_restored["deleted"], false);
    assert_eq!(got_restored["revision"], 4);
    assert_eq!(got_restored["use_count"], 4, "each AI get counted");

    // Unknown id and a stale delete answer the closed codes.
    let missing = call(
        &mut client,
        "records.get",
        json!({ "id": "rec-0123456789abcdef-boot-99" }),
    )
    .await;
    assert_eq!(refusal_code(&missing), "record_not_found", "{missing}");

    // The audit journal never carries record bodies (title/scenario/steps markers), only the
    // call facts; record content stays in records.jsonl.
    let audit = fs::read_to_string(device.config.data.join("events.jsonl")).expect("audit log");
    for marker in [
        "SECRET_TITLE_MARKER",
        "SECRET_SCENARIO_MARKER",
        "SECRET_STEP_MARKER",
        "SECRET_TITLE_MARKER release runbook",
        secret,
    ] {
        assert!(
            !audit.contains(marker),
            "the audit log carries record body text {marker:?}"
        );
    }
    // Task end (no record) answers the receipt with the link count and no `record` member.
    let ended = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await,
    );
    assert!(
        ended.get("record").is_none(),
        "no record argument, no record receipt: {ended}"
    );
    assert_eq!(
        ended["records"]["for_task"], 2,
        "the two active records belong to the task"
    );
}

#[tokio::test]
async fn task_end_record_saves_valid_content_and_an_invalid_record_leaves_the_task_running() {
    let device = start("mcp-task-end-record").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // 1. Valid record: saved under the reserved key and linked to the task, then the task ends.
    let task_id = begin(
        &mut client,
        "Task ending with a record",
        Some(json!(["Write the procedure", "End the task"])),
    )
    .await;
    let ended = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({
                "task_id": task_id,
                "outcome": "completed",
                "reason": "done",
                "record": {
                    "title": "End-with-record procedure",
                    "scenario": "When a task should save its procedure in one call",
                    "steps": ["Do the work", "Pass record to task.end"],
                    "verification": "records.search({task_id}) lists the record",
                    "notes": "the reserved key is automatic",
                    "tags": ["task-end", "runbook"]
                }
            }),
        )
        .await,
    );
    assert_eq!(ended["state"], "completed", "{ended}");
    assert_eq!(ended["record"]["saved"], true, "{ended}");
    assert_eq!(ended["record"]["revision"], 1);
    let record_id = ended["record"]["id"]
        .as_str()
        .expect("saved record id")
        .to_owned();
    assert!(record_id.starts_with("rec-"), "{record_id}");
    assert_eq!(ended["records"]["for_task"], 1, "{ended}");
    assert!(
        ended.get("record_hint").is_none(),
        "a record was saved: {ended}"
    );

    // The record is durable, linked to the ended task and carries the task's provenance. Reading
    // it back is non-ambient work, so it runs under a fresh running task.
    let observer = begin(&mut client, "Inspect the ended task's record", None).await;
    let found =
        answer_of(&call(&mut client, "records.search", json!({ "task_id": task_id })).await);
    assert_eq!(found["count"], 1, "{found}");
    assert_eq!(found["records"][0]["id"], record_id.as_str());
    assert_eq!(found["records"][0]["task_id"], task_id.as_str());
    let got = answer_of(&call(&mut client, "records.get", json!({ "id": record_id })).await);
    assert_eq!(got["title"], "End-with-record procedure");
    assert_eq!(got["task_id"], task_id.as_str());
    assert_eq!(got["author"]["kind"], "ai");
    assert_eq!(got["client"]["name"], "device-test");
    assert_eq!(got["source"], "ai");

    // A task that already ended refuses a second end; no duplicate record appears.
    let again = call(
        &mut client,
        "task.end",
        json!({
            "task_id": task_id,
            "outcome": "completed",
            "record": {
                "title": "duplicate",
                "scenario": "duplicate",
                "steps": ["one"]
            }
        }),
    )
    .await;
    assert_eq!(refusal_code(&again), "task_ended", "{again}");
    let journal = fs::read_to_string(device.config.data.join("records.jsonl")).expect("journal");
    assert_eq!(
        journal
            .lines()
            .filter(|line| line.contains("\"op\":\"save\""))
            .count(),
        1,
        "no duplicate record was written for the ended task: {journal}"
    );
    let ended_observer = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({ "task_id": observer, "outcome": "completed" }),
        )
        .await,
    );
    assert_eq!(ended_observer["state"], "completed", "{ended_observer}");

    // 2. Invalid record: record_invalid and the task stays running; it can then end without a
    //    record, and no record is stored for it.
    let invalid_task = begin(
        &mut client,
        "Task with an invalid record",
        Some(json!(["First step", "Second step"])),
    )
    .await;
    let invalid = call(
        &mut client,
        "task.end",
        json!({
            "task_id": invalid_task,
            "outcome": "completed",
            "record": { "title": "missing steps", "scenario": "still invalid" }
        }),
    )
    .await;
    assert_eq!(refusal_code(&invalid), "record_invalid", "{invalid}");
    assert_eq!(
        invalid["result"]["structuredContent"]["field"], "record.steps",
        "{invalid}"
    );
    let status = answer_of(
        &call(
            &mut client,
            "task.status",
            json!({ "task_id": invalid_task }),
        )
        .await,
    );
    assert_eq!(
        status["state"], "running",
        "an invalid record must not end the task"
    );
    let still_running = answer_of(
        &call(
            &mut client,
            "records.search",
            json!({ "task_id": invalid_task }),
        )
        .await,
    );
    assert_eq!(
        still_running["count"], 0,
        "nothing was saved for the invalid record"
    );

    // Without a record the same task ends cleanly; the receipt carries no `record` member and
    // the link count is zero.
    let ended_clean = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({ "task_id": invalid_task, "outcome": "aborted", "reason": "no procedure" }),
        )
        .await,
    );
    assert_eq!(ended_clean["state"], "aborted", "{ended_clean}");
    assert!(
        ended_clean.get("record").is_none(),
        "no record argument, no record receipt: {ended_clean}"
    );
    assert_eq!(ended_clean["records"]["for_task"], 0, "{ended_clean}");
    // The task declared a plan, so it is non-trivial and the hint points at the flywheel.
    assert!(
        ended_clean["record_hint"].as_str().is_some(),
        "a non-trivial task with no record carries record_hint: {ended_clean}"
    );
}

#[tokio::test]
async fn task_end_still_ends_when_the_record_cannot_be_stored() {
    // The storage-failure path needs a fault the HTTP door cannot inject: the in-process server
    // exposes the records store's test seam (`fail_next_append`).
    let (server, _config, _dir) = console_server("mcp-task-end-record-storage-fail");
    let begun = call_as(
        &server,
        Caller::Owner,
        "task.begin",
        json!({ "title": "Storage failure at end" }),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task id")
        .to_owned();

    server.records.fail_next_append();
    let ended = call_as(
        &server,
        Caller::Owner,
        "task.end",
        json!({
            "task_id": task_id,
            "outcome": "completed",
            "record": {
                "title": "Could not be stored",
                "scenario": "the append failed",
                "steps": ["the task still ends"]
            }
        }),
    )
    .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    let receipt = json_of(&ended);
    assert_eq!(
        receipt["state"], "completed",
        "storage failure never blocks ending: {receipt}"
    );
    assert_eq!(receipt["record"]["saved"], false, "{receipt}");
    assert_eq!(
        receipt["record"]["error"]["code"], "records_unwritable",
        "{receipt}"
    );
    assert!(
        receipt["record"]["error"]["message"].as_str().is_some(),
        "{receipt}"
    );
    assert!(
        receipt["record"]["error"]["next"].as_str().is_some(),
        "{receipt}"
    );
    assert_eq!(receipt["records"]["for_task"], 0, "{receipt}");
    // No record survived and no retry was attempted.
    assert_eq!(
        server.records.usage()["active"],
        0,
        "no record is in the live view"
    );
    let status = call_as(
        &server,
        Caller::Owner,
        "task.status",
        json!({ "task_id": task_id }),
    )
    .await;
    assert_eq!(json_of(&status)["state"], "completed");
    let raw = fs::read_to_string(_config.data.join("records.jsonl")).unwrap_or_default();
    assert!(raw.is_empty(), "the failed append wrote nothing: {raw}");
}

/// The operator page links a `records.save` to an existing task by `task_id`: the stored record
/// carries that task's id, run ids, client and an operator author, and `records.search({task_id})`
/// finds it. AI clients may not supply `task_id` (`operator_only`), an unknown or malformed
/// `task_id` is `record_invalid` on field `task_id`, and a page save without `task_id` stays
/// unlinked. The AI's normal save and `task.end` are unchanged.
#[tokio::test]
async fn operator_save_links_the_task_and_ai_cannot_supply_task_id() {
    let device = start("mcp-records-operator-link").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let task_id = begin(
        &mut client,
        "Operator-linked record task",
        Some(json!(["Collect the run", "Link the record"])),
    )
    .await;

    // One run under the AI task gives the linked record a real run id to inherit.
    let run = answer_of(
        &call(
            &mut client,
            "runs.exec",
            json!({ "command": "echo linked-run", "shell": true }),
        )
        .await,
    );
    let run_id = run["id"]
        .as_str()
        .expect("runs.exec answers the run id")
        .to_owned();

    // The page opens a device-scope work transaction for its Required calls.
    let begun = page_call(
        &device,
        1,
        "txn.begin",
        json!({ "purpose": "operator links a record to a task" }),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let txn = answer_of(&begun)["txn"]
        .as_str()
        .expect("txn.begin answers the page txn id")
        .to_owned();

    // 1. Operator page save linked to the AI task.
    let mut linked = record_content(
        "Operator-linked release runbook",
        "When an operator files a procedure from the task thread",
        &["Check the task", "Save the record"],
    );
    linked["key"] = json!(format!("operator-task:{task_id}:first"));
    linked["task_id"] = json!(task_id);
    linked["txn"] = json!(txn);
    let saved = page_call(&device, 2, "records.save", linked).await;
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    let saved = answer_of(&saved);
    assert_eq!(saved["saved"], true, "{saved}");
    assert_eq!(saved["task_id"], task_id.as_str(), "{saved}");
    let record_id = saved["id"].as_str().expect("record id").to_owned();

    // The stored record links the task, inherits its run ids and client, and is authored by the
    // operator rather than the AI client.
    let got = page_call(
        &device,
        3,
        "records.get",
        json!({ "id": record_id, "txn": txn }),
    )
    .await;
    assert_eq!(got["result"]["isError"], false, "{got}");
    let got = answer_of(&got);
    assert_eq!(got["task_id"], task_id.as_str(), "{got}");
    assert_eq!(got["run_ids"], json!([run_id]), "{got}");
    assert_eq!(got["client"]["name"], "device-test", "{got}");
    assert_eq!(got["author"]["kind"], "operator", "{got}");
    assert_eq!(got["source"], "operator", "{got}");

    // `records.search({task_id})` finds the linked record.
    let found = page_call(
        &device,
        4,
        "records.search",
        json!({ "task_id": task_id, "txn": txn }),
    )
    .await;
    assert_eq!(found["result"]["isError"], false, "{found}");
    let found = answer_of(&found);
    assert_eq!(found["count"], 1, "{found}");
    assert_eq!(found["records"][0]["id"], record_id.as_str(), "{found}");

    // 2. An AI client may not supply `task_id`: operator_only, even while it holds a running task.
    let mut ai_linked = record_content(
        "AI tries to link a task",
        "AI must not name a task id",
        &["One step"],
    );
    ai_linked["task_id"] = json!(task_id);
    let refused = call(&mut client, "records.save", ai_linked).await;
    assert_eq!(refusal_code(&refused), "operator_only", "{refused}");
    assert_eq!(
        refused["result"]["structuredContent"]["tool"], "records.save",
        "{refused}"
    );
    assert_eq!(
        refused["result"]["structuredContent"]["next"],
        "omit task_id; records.save links the running task automatically",
        "{refused}"
    );
    assert!(
        text_of(&refused).starts_with("records.save: operator_only: "),
        "{refused}"
    );

    // The AI's normal path is unchanged: without `task_id`, the save links its running task.
    let ai_plain = record_content(
        "AI auto-linked record",
        "The AI save still links its running task",
        &["Save without task_id"],
    );
    let ai_saved = answer_of(&call(&mut client, "records.save", ai_plain).await);
    assert_eq!(ai_saved["task_id"], task_id.as_str(), "{ai_saved}");
    let ai_id = ai_saved["id"].as_str().expect("AI record id").to_owned();
    let ai_got = answer_of(&call(&mut client, "records.get", json!({ "id": ai_id })).await);
    assert_eq!(ai_got["task_id"], task_id.as_str(), "{ai_got}");
    assert_eq!(ai_got["author"]["kind"], "ai", "{ai_got}");
    assert_eq!(ai_got["client"]["name"], "device-test", "{ai_got}");

    // 3. An unknown or malformed `task_id` is record_invalid on field task_id; nothing is written.
    for (id, task_id_arg) in [(5, "task-0123456789abcdef-boot-999"), (6, "not-a-task")] {
        let mut unknown = record_content(
            "Operator bogus task link",
            "An unknown task id is refused cleanly",
            &["One step"],
        );
        unknown["task_id"] = json!(task_id_arg);
        unknown["txn"] = json!(txn);
        let refused = page_call(&device, id, "records.save", unknown).await;
        assert_eq!(refusal_code(&refused), "record_invalid", "{refused}");
        assert_eq!(
            refused["result"]["structuredContent"]["field"], "task_id",
            "{refused}"
        );
    }

    // 4. A page save without `task_id` stays unlinked.
    let mut unlinked = record_content(
        "Operator unlinked record",
        "A page save without task_id stays unlinked",
        &["One step"],
    );
    unlinked["txn"] = json!(txn);
    let saved = page_call(&device, 7, "records.save", unlinked).await;
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    let saved = answer_of(&saved);
    assert!(saved["task_id"].is_null(), "{saved}");
    let unlinked_id = saved["id"].as_str().expect("unlinked record id").to_owned();
    let unlinked_got = page_call(
        &device,
        8,
        "records.get",
        json!({ "id": unlinked_id, "txn": txn }),
    )
    .await;
    assert_eq!(unlinked_got["result"]["isError"], false, "{unlinked_got}");
    let unlinked_got = answer_of(&unlinked_got);
    assert!(unlinked_got.get("task_id").is_none(), "{unlinked_got}");
    assert_eq!(unlinked_got["author"]["kind"], "operator", "{unlinked_got}");
    assert!(
        unlinked_got["run_ids"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "{unlinked_got}"
    );
    assert!(unlinked_got.get("client").is_none(), "{unlinked_got}");

    // Only the three successful saves reached the journal; the refused linked saves wrote nothing.
    let journal = fs::read_to_string(device.config.data.join("records.jsonl")).expect("journal");
    assert_eq!(
        journal
            .lines()
            .filter(|line| line.contains("\"op\":\"save\""))
            .count(),
        3,
        "refused linked saves wrote nothing: {journal}"
    );

    // `task.end` is unchanged: the task still ends cleanly and counts its two linked records.
    let ended = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await,
    );
    assert_eq!(ended["state"], "completed", "{ended}");
    assert_eq!(ended["records"]["for_task"], 2, "{ended}");
}

fn loop_record(title: &str) -> Value {
    json!({
        "title": title,
        "scenario": "When the loop end-to-end check runs",
        "steps": ["Run the command twice", "Check the loop report"],
        "verification": "loops.status shows state ok and iterations_log",
        "notes": "the workspace root is the files root",
        "tags": ["loop", "runbook"],
        "repro": {
            "workspace_root": ".",
            "actions": [
                {
                    "tool": "runs.exec",
                    "arguments": { "command": "sh", "args": ["-c", "printf loop-ok"] },
                    "expect": { "exit_code": 0, "output_matches": "loop-ok" }
                }
            ]
        }
    })
}

#[tokio::test]
async fn a_repro_loop_runs_waits_replays_and_is_evidenced_on_the_record_and_task_begin() {
    let device = start("mcp-loop-e2e").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let task_id = begin(
        &mut client,
        "Loop e2e runbook",
        Some(json!(["Start the loop", "Check the report"])),
    )
    .await;

    let saved =
        answer_of(&call(&mut client, "records.save", loop_record("Loop e2e runbook")).await);
    let record_id = saved["id"].as_str().expect("record id").to_owned();

    // dry_run: parsed actions and planned call count, no loop created, nothing runs.
    let dry = answer_of(
        &call(
            &mut client,
            "loops.start",
            json!({ "record_id": record_id, "iterations": 2, "dry_run": true }),
        )
        .await,
    );
    assert_eq!(dry["state"], "dry_run", "{dry}");
    assert_eq!(dry["dry_run"], true, "{dry}");
    assert_eq!(dry["actions_count"], 1);
    assert_eq!(dry["estimated_calls"], 2);
    assert_eq!(dry["actions"][0]["tool"], "runs.exec");
    assert!(dry["loop_id"].as_str().unwrap_or("").starts_with("loop-"));
    assert_eq!(dry["record_id"], record_id.as_str());
    let listed = answer_of(&call(&mut client, "loops.list", json!({})).await);
    assert_eq!(
        listed["count"], 0,
        "a dry run never enters the loop history: {listed}"
    );

    // The real start: validates synchronously, answers while the worker runs.
    let started = answer_of(
        &call(
            &mut client,
            "loops.start",
            json!({
                "record_id": record_id,
                "iterations": 2,
                "interval_ms": 0,
                "stop_on_failure": true,
                "key": "loop-e2e-key"
            }),
        )
        .await,
    );
    assert_eq!(started["state"], "running", "{started}");
    assert_eq!(started["iterations"], 2);
    assert_eq!(started["actions_count"], 1);
    assert_eq!(started["task_id"], task_id.as_str());
    assert_eq!(started["next"]["status"]["tool"], "loops.status");
    assert_eq!(started["next"]["stop"]["tool"], "loops.stop");
    let loop_id = started["loop_id"].as_str().expect("loop id").to_owned();

    // Wait for the terminal state through loops.status wait_ms.
    let mut status = answer_of(
        &call(
            &mut client,
            "loops.status",
            json!({ "loop_id": loop_id, "wait_ms": 5_000 }),
        )
        .await,
    );
    if status["state"] == "running" {
        status = answer_of(
            &call(
                &mut client,
                "loops.status",
                json!({ "loop_id": loop_id, "wait_ms": 5_000 }),
            )
            .await,
        );
    }
    assert_eq!(status["state"], "ok", "{status}");
    assert_eq!(status["completed_iterations"], 2, "{status}");
    assert_eq!(status["failures"], 0, "{status}");
    assert_eq!(status["failed_iteration"], Value::Null);
    assert_eq!(status["started_by"], "install", "{status}");
    assert_eq!(status["task_id"], task_id.as_str());
    assert_eq!(status["record_id"], record_id.as_str());
    assert_eq!(status["record_revision"], 1);
    assert_eq!(
        status["iterations_log"].as_array().map(Vec::len),
        Some(2),
        "{status}"
    );
    assert!(
        status["actions_hash"]
            .as_str()
            .is_some_and(|hash| hash.len() == 64),
        "{status}"
    );
    for log in status["iterations_log"].as_array().unwrap() {
        assert_eq!(log["ok"], true, "{log}");
        assert_eq!(log["actions"][0]["tool"], "runs.exec");
        assert_eq!(log["actions"][0]["outcome"], "ok");
        assert_eq!(log["actions"][0]["exit_code"], 0);
    }

    // Key replay: same key and parameters return the same loop, without starting a second run.
    let replay = answer_of(
        &call(
            &mut client,
            "loops.start",
            json!({
                "record_id": record_id,
                "iterations": 2,
                "interval_ms": 0,
                "stop_on_failure": true,
                "key": "loop-e2e-key"
            }),
        )
        .await,
    );
    assert_eq!(replay["loop_id"], loop_id.as_str());
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(replay["state"], "ok");
    let conflict = call(
        &mut client,
        "loops.start",
        json!({
            "record_id": record_id,
            "iterations": 3,
            "key": "loop-e2e-key"
        }),
    )
    .await;
    assert_eq!(refusal_code(&conflict), "record_key_conflict", "{conflict}");
    let listed = answer_of(&call(&mut client, "loops.list", json!({})).await);
    assert_eq!(
        listed["count"], 1,
        "the replay added no second loop: {listed}"
    );
    assert_eq!(listed["loops"][0]["loop_id"], loop_id.as_str());

    // Stop on a terminal loop is idempotent: terminal state unchanged, nothing requested.
    let stopped = answer_of(&call(&mut client, "loops.stop", json!({ "loop_id": loop_id })).await);
    assert_eq!(stopped["state"], "ok", "{stopped}");
    assert_eq!(stopped["stop_requested"], false, "{stopped}");
    assert_eq!(stopped["already_terminal"], true, "{stopped}");
    assert_eq!(stopped["completed_iterations"], 2);

    // Evidence: records.get, search/list summaries and task.begin carry the last loop.
    let got = answer_of(&call(&mut client, "records.get", json!({ "id": record_id })).await);
    assert_eq!(got["last_loop"]["state"], "ok", "{got}");
    assert_eq!(got["last_loop"]["loop_id"], loop_id.as_str());
    assert_eq!(got["last_loop"]["failed_iteration"], Value::Null);
    assert_eq!(got["active_loop"], Value::Null);
    let searched = answer_of(
        &call(
            &mut client,
            "records.search",
            json!({ "query": "Loop e2e runbook" }),
        )
        .await,
    );
    assert_eq!(searched["records"][0]["last_loop_state"], "ok");
    assert_eq!(searched["records"][0]["has_repro"], true);
    assert!(searched["records"][0]["last_loop_at_ms"].as_i64().is_some());

    // Audit: each loop action has its own begin/end pair with loop_id, started_by and task_id,
    // and no raw action output (the preview/output text) lands in the audit.
    let audit = audit_lines(&device);
    let loop_actions: Vec<&Value> = audit
        .iter()
        .filter(|line| {
            line["event"] == "begin"
                && line["tool"] == "runs.exec"
                && line["loop_id"] == loop_id.as_str()
        })
        .collect();
    assert_eq!(
        loop_actions.len(),
        2,
        "one begin row per executed action: {loop_actions:?}"
    );
    for row in &loop_actions {
        assert_eq!(row["tool"], "runs.exec", "{row}");
        assert_eq!(row["started_by"], "install", "{row}");
        assert_eq!(row["task_id"], task_id.as_str(), "{row}");
        assert!(
            row["call"]
                .as_str()
                .unwrap_or("")
                .starts_with(&format!("loop-{loop_id}-it")),
            "{row}"
        );
        let end = audit
            .iter()
            .find(|end| end["event"] == "end" && end["id"] == row["id"])
            .expect("the matching end row");
        assert_eq!(end["loop_id"], loop_id.as_str(), "{end}");
        assert_eq!(end["started_by"], "install", "{end}");
        assert_eq!(end["ok"], true, "{end}");
    }
    let raw_audit = fs::read_to_string(device.config.data.join("events.jsonl")).expect("audit");
    assert!(
        !raw_audit.contains("loop-ok"),
        "the action output never enters the audit journal"
    );

    // The loop survives the ending of the task that started it.
    let ended = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await,
    );
    assert_eq!(ended["state"], "completed", "{ended}");
    let next_task = begin(&mut client, "Loop e2e runbook follow-up", None).await;
    let started_again = answer_of(
        &call(
            &mut client,
            "loops.start",
            json!({
                "record_id": record_id,
                "iterations": 4,
                "interval_ms": 20,
                "key": "loop-after-task-end"
            }),
        )
        .await,
    );
    let loop2 = started_again["loop_id"]
        .as_str()
        .expect("second loop id")
        .to_owned();
    assert_ne!(loop2, loop_id);
    assert_eq!(started_again["task_id"], next_task.as_str());
    let ended2 = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({ "task_id": next_task, "outcome": "completed" }),
        )
        .await,
    );
    assert_eq!(ended2["state"], "completed", "{ended2}");
    // Reading the loop afterwards is non-ambient work and rides a fresh task; the loop itself
    // was started by the ended task and keeps running on its own.
    let watcher = begin(&mut client, "Watch the loop", None).await;
    let mut status2 = answer_of(
        &call(
            &mut client,
            "loops.status",
            json!({ "loop_id": loop2, "wait_ms": 5_000 }),
        )
        .await,
    );
    // A few short waits in case the machine is slow; the loop must keep running after its task
    // ended and reach ok on its own.
    for _ in 0..4 {
        if status2["state"] != "running" {
            break;
        }
        status2 = answer_of(
            &call(
                &mut client,
                "loops.status",
                json!({ "loop_id": loop2, "wait_ms": 5_000 }),
            )
            .await,
        );
    }
    assert_eq!(
        status2["state"], "ok",
        "the loop started by an ended task runs to completion: {status2}"
    );
    assert_eq!(status2["completed_iterations"], 4, "{status2}");
    let ended_watcher = answer_of(
        &call(
            &mut client,
            "task.end",
            json!({ "task_id": watcher, "outcome": "completed" }),
        )
        .await,
    );
    assert_eq!(ended_watcher["state"], "completed", "{ended_watcher}");

    // A fresh task with a similar title is offered the record as a related record, with its
    // successful loop evidence.
    let badge = answer_of(
        &call(
            &mut client,
            "task.begin",
            json!({ "title": "Loop e2e runbook again", "key": "third-begin" }),
        )
        .await,
    );
    let third_id = badge["task_id"].as_str().expect("third task id").to_owned();
    let related = badge["related_records"]
        .as_array()
        .unwrap_or_else(|| panic!("related_records present: {badge}"));
    let hit = related
        .iter()
        .find(|summary| summary["id"] == record_id.as_str())
        .unwrap_or_else(|| panic!("the loop record is related: {related:?}"));
    assert_eq!(hit["last_loop_state"], "ok", "{hit}");
    assert_eq!(hit["title"], "Loop e2e runbook");
    assert!(
        hit.get("steps").is_none(),
        "the summary carries no step body: {hit}"
    );
    assert!(hit.get("scenario").is_none());
    for key in [
        "id",
        "title",
        "tags",
        "use_count",
        "last_loop_state",
        "updated_at_ms",
    ] {
        assert!(hit.get(key).is_some(), "related summary names {key}: {hit}");
    }
    let _ = call(
        &mut client,
        "task.end",
        json!({ "task_id": third_id, "outcome": "completed" }),
    )
    .await;
}

#[tokio::test]
async fn loop_preflight_refuses_a_non_whitelisted_tool_bad_arguments_and_paths_outside_the_workspace(
) {
    let device = start("mcp-loop-preflight").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let _task = begin(&mut client, "Loop preflight refusals", None).await;

    // A non-whitelisted tool is refused synchronously with loop_tool_denied; nothing starts.
    let mut denied = loop_record("Denied action runbook");
    denied["repro"]["actions"] = json!([{
        "tool": "system.process_kill",
        "arguments": { "name": "anything" }
    }]);
    let denied_id = answer_of(&call(&mut client, "records.save", denied).await)["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let refused = call(
        &mut client,
        "loops.start",
        json!({ "record_id": denied_id, "iterations": 1 }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "loop_tool_denied", "{refused}");
    assert_eq!(
        refused["result"]["structuredContent"]["reason"], "not_whitelisted",
        "{refused}"
    );
    let listed = answer_of(&call(&mut client, "loops.list", json!({})).await);
    assert_eq!(
        listed["count"], 0,
        "a refused start registers no loop: {listed}"
    );

    // A path escaping workspace_root is refused as record_invalid on the action path.
    let mut escape = loop_record("Escape path runbook");
    escape["repro"]["actions"] = json!([{
        "tool": "files.read",
        "arguments": { "path": "../outside.txt" }
    }]);
    let escape_id = answer_of(&call(&mut client, "records.save", escape).await)["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let refused = call(
        &mut client,
        "loops.start",
        json!({ "record_id": escape_id, "iterations": 1 }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "record_invalid", "{refused}");
    assert_eq!(
        refused["result"]["structuredContent"]["field"], "repro.actions[0].arguments.path",
        "{refused}"
    );

    // A missing repro.actions answers loop_not_ready, and an unknown record too.
    let plain = answer_of(
        &call(
            &mut client,
            "records.save",
            record_content("No repro runbook", "no actions", &["one"]),
        )
        .await,
    );
    let plain_id = plain["id"].as_str().expect("id");
    let refused = call(
        &mut client,
        "loops.start",
        json!({ "record_id": plain_id, "iterations": 1 }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "loop_not_ready", "{refused}");
    let refused = call(
        &mut client,
        "loops.start",
        json!({ "record_id": "rec-0123456789abcdef-boot-77", "iterations": 1 }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "loop_not_ready", "{refused}");

    // Nothing ran: no run, no loop from any refused start above.
    let runs = answer_of(&call(&mut client, "runs.list", json!({})).await);
    assert_eq!(
        runs["runs"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "{runs}"
    );
}

#[tokio::test]
async fn loops_start_bounds_answer_loop_limit_without_running_anything() {
    // A fresh caller so the refusal budget is untouched by the other preflight refusals.
    let device = start("mcp-loop-bounds").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let _task = begin(&mut client, "Loop parameter bounds", None).await;
    let saved = answer_of(&call(&mut client, "records.save", loop_record("Bounds runbook")).await);
    let ok_id = saved["id"].as_str().expect("id").to_owned();
    for bad in [0u64, 1_001] {
        let refused = call(
            &mut client,
            "loops.start",
            json!({ "record_id": ok_id, "iterations": bad }),
        )
        .await;
        assert_eq!(refusal_code(&refused), "loop_limit", "{bad}: {refused}");
    }
    let runs = answer_of(&call(&mut client, "runs.list", json!({})).await);
    assert_eq!(
        runs["runs"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "an out-of-range loop never ran: {runs}"
    );
    let listed = answer_of(&call(&mut client, "loops.list", json!({})).await);
    assert_eq!(listed["count"], 0, "{listed}");
}

#[tokio::test]
async fn a_loop_is_refused_when_its_tool_would_need_approval() {
    // In-process: the policy store is set directly so the preflight sees an Ask policy.
    let (server, _config, _dir) = console_server("mcp-loop-approval");
    let begun = call_as(
        &server,
        Caller::Owner,
        "task.begin",
        json!({ "title": "Loop approval policy" }),
    )
    .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");

    let record = loop_record("Approval runbook");
    let saved = call_as(&server, Caller::Owner, "records.save", record).await;
    assert_eq!(saved["result"]["isError"], false, "{saved}");
    let record_id = json_of(&saved)["id"].as_str().expect("id").to_owned();

    // Policy: runs.exec asks. The loop start must refuse loop_tool_denied (requires_approval),
    // never prompt, and never execute.
    let planned = server
        .operator
        .policy
        .plan_update(&crate::operator::policy::PolicyUpdate {
            ask_tools: Some(vec!["runs.exec".to_owned()]),
            ..Default::default()
        })
        .expect("policy plan");
    server
        .operator
        .policy
        .commit(planned, 1)
        .expect("policy commit");
    let refused = call_as(
        &server,
        Caller::Owner,
        "loops.start",
        json!({ "record_id": record_id, "iterations": 1 }),
    )
    .await;
    assert_eq!(refusal_code(&refused), "loop_tool_denied", "{refused}");
    assert_eq!(
        refused["result"]["structuredContent"]["reason"], "requires_approval",
        "{refused}"
    );
    let runs = call_as(&server, Caller::Owner, "runs.list", json!({})).await;
    assert_eq!(
        json_of(&runs)["runs"].as_array().map(Vec::len).unwrap_or(0),
        0,
        "the approval-required action never ran: {runs}"
    );
    // No loop was registered either.
    let listed = call_as(&server, Caller::Owner, "loops.list", json!({})).await;
    assert_eq!(json_of(&listed)["count"], 0, "{listed}");

    // The policy is per credential: allowing runs.exec again lets the same start succeed.
    let planned = server
        .operator
        .policy
        .plan_update(&crate::operator::policy::PolicyUpdate {
            ask_tools: Some(Vec::new()),
            ..Default::default()
        })
        .expect("policy plan");
    server
        .operator
        .policy
        .commit(planned, 2)
        .expect("policy commit");
    let started = call_as(
        &server,
        Caller::Owner,
        "loops.start",
        json!({ "record_id": record_id, "iterations": 1 }),
    )
    .await;
    assert_eq!(started["result"]["isError"], false, "{started}");
    let loop_id = json_of(&started)["loop_id"]
        .as_str()
        .expect("loop id")
        .to_owned();
    let mut status = call_as(
        &server,
        Caller::Owner,
        "loops.status",
        json!({ "loop_id": loop_id, "wait_ms": 5_000 }),
    )
    .await;
    for _ in 0..4 {
        if json_of(&status)["state"] != "running" {
            break;
        }
        status = call_as(
            &server,
            Caller::Owner,
            "loops.status",
            json!({ "loop_id": loop_id, "wait_ms": 5_000 }),
        )
        .await;
    }
    assert_eq!(json_of(&status)["state"], "ok", "{status}");
}
