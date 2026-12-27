use super::super::*;
use super::fixture::*;
use super::helpers::*;

use base64::Engine as _;

/// A direct fleet-token caller for the cross-holder ownership test.
fn token_direct<'a>(
    holder: &'a summrise_core::Holder,
    scopes: &'a [String],
    credential_id: &'a str,
    caller_device_id: &'a str,
    trace: &'a str,
) -> Caller<'a> {
    Caller::Direct {
        holder,
        scopes,
        allow_destructive: true,
        credential_kind: "fleet_token",
        credential_id,
        caller_device_id,
        arrival: Arrival::Mesh,
        trace: Some(trace),
    }
}

/// The fixture page for `browser.click`/`browser.type`: a real button, right/middle buttons and a
/// form (input + submit) whose handlers record what actually happened in `window.__log`.
fn actions_page() -> String {
    let html = r#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>SUMMRISE_MCP_ACTIONS</title>
<style>
  body { margin: 0; }
  button, input { display: inline-block; margin: 12px; padding: 8px 12px; width: 160px; height: 32px; }
</style></head>
<body>
<button id="btn">Click me</button>
<button id="btn-right">Right</button>
<form id="form">
  <input id="name" type="text" value="old">
  <button id="submit-btn" type="submit">Send</button>
</form>
<script>
window.__log = { left: 0, right: 0, mousedown: [], last: null, input: 0, enter: 0, submit: 0, submitted: null };
document.getElementById('btn').addEventListener('click', function (event) {
  window.__log.left += 1;
  window.__log.last = { x: event.clientX, y: event.clientY, button: event.button };
});
document.getElementById('btn-right').addEventListener('mousedown', function (event) {
  window.__log.right += 1;
  window.__log.mousedown.push(event.button);
});
document.getElementById('btn-right').addEventListener('contextmenu', function (event) {
  event.preventDefault();
});
document.getElementById('name').addEventListener('input', function () { window.__log.input += 1; });
document.getElementById('name').addEventListener('keydown', function (event) {
  if (event.key === 'Enter') { window.__log.enter += 1; }
});
document.getElementById('form').addEventListener('submit', function (event) {
  event.preventDefault();
  window.__log.submit += 1;
  window.__log.submitted = document.getElementById('name').value;
});
</script>
</body>
</html>"#;
    format!(
        "data:text/html;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(html)
    )
}

#[test]
fn browser_action_summaries_keep_selector_and_never_echo_typed_text() {
    let summary = |tool: &str, value: Value| {
        super::super::summarize_args(tool, value.as_object().expect("object"))
    };
    assert_eq!(
        summary("browser.click", json!({ "selector": "#name" })),
        Some("selector=#name button=left".to_owned())
    );
    assert_eq!(
        summary(
            "browser.click",
            json!({ "selector": "form > button", "button": "right" })
        ),
        Some("selector=form > button button=right".to_owned())
    );
    assert_eq!(
        summary(
            "browser.click",
            json!({ "selector": "#x", "button": "middle" })
        ),
        Some("selector=#x button=middle".to_owned())
    );
    let typed = summary(
        "browser.type",
        json!({ "selector": "#password", "text": "hunter2-SENTINEL", "submit": true }),
    );
    assert_eq!(typed.as_deref(), Some("selector=#password submit=true"));
    assert!(
        !typed.as_deref().unwrap_or_default().contains("hunter2")
            && !typed.as_deref().unwrap_or_default().contains("SENTINEL"),
        "the typed text never reaches the audit summary"
    );
    assert_eq!(
        summary("browser.type", json!({ "selector": "#x", "text": "" })),
        Some("selector=#x submit=false".to_owned())
    );
    // A hostile selector with control bytes is not echoed at all.
    assert_eq!(
        summary("browser.click", json!({ "selector": "a\nb" })),
        None
    );
    assert_eq!(
        summary("browser.type", json!({ "selector": "", "text": "x" })),
        None
    );
    // The 200-character cap holds even for a schema-legal long selector.
    let long = summary(
        "browser.click",
        json!({ "selector": "y".repeat(400), "button": "left" }),
    )
    .expect("a long selector still summarizes");
    assert!(
        long.chars().count() <= 200,
        "{} chars: {long}",
        long.chars().count()
    );
    assert!(long.ends_with('…'), "the cap is visible: {long}");
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn browser_click_and_type_round_trip_through_mcp() {
    let Some(chrome) = browser::chrome_or_skip() else {
        return;
    };
    let _gate = browser::launch_gate().await;
    let _explicit = browser::ExplicitBrowser::set(&chrome);

    let device = start("mcp-browser-actions").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let page = actions_page();
    let begun = client
        .call_raw(
            "task.begin",
            json!({ "title": "Browser actions", "plan": [{"title": "Click"}, {"title": "Type"}] }),
        )
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let begin = json_of(&begun);
    let task_id = begin["task_id"]
        .as_str()
        .expect("task.begin answers the id")
        .to_owned();

    let opened = client
        .call_raw("browser.open", json!({ "url": page }))
        .await;
    assert_eq!(opened["result"]["isError"], false, "{opened}");
    let target = json_of(&opened)["target"]
        .as_str()
        .expect("open answers the target")
        .to_owned();

    // One page under the connection's current task: `target` may be omitted.
    let clicked = client
        .call_raw("browser.click", json!({ "selector": "#btn" }))
        .await;
    assert_eq!(clicked["result"]["isError"], false, "{clicked}");
    let receipt = json_of(&clicked);
    assert_eq!(receipt["clicked"], true, "{receipt}");
    assert_eq!(receipt["target"], target.as_str());
    assert_eq!(receipt["selector"], "#btn");
    assert_eq!(receipt["button"], "left");
    assert!(
        receipt["x"].as_f64().is_some() && receipt["y"].as_f64().is_some(),
        "the receipt names the clicked coordinates: {receipt}"
    );
    let state = json_of(
        &client
            .call_raw(
                "browser.eval",
                json!({ "target": target, "expression": "({left: window.__log.left, last: window.__log.last})" }),
            )
            .await,
    );
    assert_eq!(state["value"]["left"], 1, "{state}");
    let last_x = state["value"]["last"]["x"].as_f64().expect("event x");
    let last_y = state["value"]["last"]["y"].as_f64().expect("event y");
    assert!(
        (last_x - receipt["x"].as_f64().unwrap()).abs() <= 1.5
            && (last_y - receipt["y"].as_f64().unwrap()).abs() <= 1.5,
        "the page saw the click at the receipt's coordinates: {receipt} vs {state}"
    );

    // Right click: the receipt names the button and the page sees pointer button 2.
    let right = client
        .call_raw(
            "browser.click",
            json!({ "selector": "#btn-right", "button": "right" }),
        )
        .await;
    assert_eq!(right["result"]["isError"], false, "{right}");
    let right = json_of(&right);
    assert_eq!(right["button"], "right");
    assert_eq!(right["target"], target.as_str());
    let state = json_of(
        &client
            .call_raw(
                "browser.eval",
                json!({ "target": target, "expression": "({right: window.__log.right, buttons: window.__log.mousedown})" }),
            )
            .await,
    );
    assert_eq!(state["value"]["right"], 1, "{state}");
    assert_eq!(state["value"]["buttons"], json!([2]), "{state}");

    // Typing: unicode text replaces the selected value, and the receipt/result never echo it.
    let secret = "héllo 世界 🚀-SENTINEL";
    let typed = client
        .call_raw(
            "browser.type",
            json!({ "selector": "#name", "text": secret }),
        )
        .await;
    assert_eq!(typed["result"]["isError"], false, "{typed}");
    assert!(
        !text_of(&typed).contains("SENTINEL") && !text_of(&typed).contains("世界"),
        "the typed text is never echoed in the result: {}",
        text_of(&typed)
    );
    let typed = json_of(&typed);
    assert_eq!(typed["typed"], true, "{typed}");
    assert_eq!(typed["target"], target.as_str());
    assert_eq!(typed["selector"], "#name");
    assert_eq!(typed["submit"], false);
    let state = json_of(
        &client
            .call_raw(
                "browser.eval",
                json!({ "target": target, "expression": "({value: document.getElementById('name').value, input: window.__log.input, submit: window.__log.submit})" }),
            )
            .await,
    );
    assert_eq!(state["value"]["value"], secret, "{state}");
    assert!(
        state["value"]["input"]
            .as_u64()
            .is_some_and(|events| events >= 1),
        "{state}"
    );
    assert_eq!(
        state["value"]["submit"], 0,
        "typing without submit does not submit"
    );

    // submit:true sends Enter: the form submits and the page's Enter handler runs.
    let submitted_message = client
        .call_raw(
            "browser.type",
            json!({ "target": target, "selector": "#name", "text": "submitted value", "submit": true }),
        )
        .await;
    assert!(
        !text_of(&submitted_message).contains("submitted value"),
        "the typed text is never echoed in the result: {}",
        text_of(&submitted_message)
    );
    let submitted = submitted_message;
    assert_eq!(submitted["result"]["isError"], false, "{submitted}");
    let submitted = json_of(&submitted);
    assert_eq!(submitted["submit"], true, "{submitted}");
    assert_eq!(submitted["target"], target.as_str());
    let state = json_of(
        &client
            .call_raw(
                "browser.eval",
                json!({ "target": target, "expression": "({submit: window.__log.submit, submitted: window.__log.submitted, enter: window.__log.enter})" }),
            )
            .await,
    );
    assert_eq!(state["value"]["submit"], 1, "{state}");
    assert_eq!(state["value"]["submitted"], "submitted value", "{state}");
    assert!(
        state["value"]["enter"]
            .as_u64()
            .is_some_and(|enters| enters >= 1),
        "{state}"
    );

    // Invalid selector: closed refusal, structured code.
    let invalid = client
        .call_raw("browser.click", json!({ "selector": "[" }))
        .await;
    assert_eq!(invalid["result"]["isError"], true, "{invalid}");
    assert_eq!(
        invalid["result"]["structuredContent"]["code"], "selector_invalid",
        "{invalid}"
    );
    assert!(
        text_of(&invalid).starts_with("browser.click: selector_invalid: "),
        "{}",
        text_of(&invalid)
    );

    // Unknown arguments and an unknown button are malformed calls (-32602).
    let unknown_key = client
        .call_raw(
            "browser.click",
            json!({ "selector": "#btn", "bogus": true }),
        )
        .await;
    assert_eq!(unknown_key["error"]["code"], -32602, "{unknown_key}");
    let bad_button = client
        .call_raw(
            "browser.click",
            json!({ "selector": "#btn", "button": "double" }),
        )
        .await;
    assert_eq!(bad_button["error"]["code"], -32602, "{bad_button}");

    // A second page under the same task makes an omitted target ambiguous (-32602
    // `target_required`), and an explicit target still works.
    let second = json_of(
        &client
            .call_raw("browser.open", json!({ "url": page }))
            .await,
    )["target"]
        .as_str()
        .expect("the second target")
        .to_owned();
    let ambiguous = client
        .call_raw("browser.click", json!({ "selector": "#btn" }))
        .await;
    assert_eq!(ambiguous["error"]["code"], -32602, "{ambiguous}");
    assert!(
        ambiguous["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("target_required")),
        "{ambiguous}"
    );
    let explicit = client
        .call_raw(
            "browser.click",
            json!({ "target": second, "selector": "#btn" }),
        )
        .await;
    assert_eq!(explicit["result"]["isError"], false, "{explicit}");
    assert_eq!(json_of(&explicit)["target"], second.as_str());
    client
        .call_raw("browser.close", json!({ "target": second }))
        .await;

    // Explicit unknown target: closed target_unknown refusal.
    let unknown_target = client
        .call_raw(
            "browser.click",
            json!({ "target": "no-such-target", "selector": "#btn" }),
        )
        .await;
    assert_eq!(
        unknown_target["result"]["isError"], true,
        "{unknown_target}"
    );
    assert_eq!(
        unknown_target["result"]["structuredContent"]["code"], "target_unknown",
        "{unknown_target}"
    );
    assert!(text_of(&unknown_target).starts_with("browser.click: target_unknown: "));

    // The audit keeps selector/button/submit, task attribution and never the typed text.
    let lines = audit_lines(&device);
    let type_rows: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "browser.type" && line["event"] == "begin")
        .collect();
    assert_eq!(
        type_rows.len(),
        2,
        "one audit pair per browser.type call: {lines:?}"
    );
    assert_eq!(
        type_rows[0]["args"], "selector=#name submit=false",
        "{:?}",
        type_rows[0]
    );
    assert_eq!(
        type_rows[1]["args"], "selector=#name submit=true",
        "{:?}",
        type_rows[1]
    );
    for row in &lines {
        let text = row.to_string();
        assert!(
            !text.contains("SENTINEL") && !text.contains("世界"),
            "the typed text never reaches the audit: {text}"
        );
    }
    let click_rows: Vec<&Value> = lines
        .iter()
        .filter(|line| line["tool"] == "browser.click" && line["event"] == "begin")
        .collect();
    assert!(
        click_rows
            .iter()
            .any(|row| row["args"] == "selector=#btn button=left"),
        "{click_rows:?}"
    );
    assert!(
        click_rows
            .iter()
            .any(|row| row["args"] == "selector=#btn-right button=right"),
        "{click_rows:?}"
    );
    assert!(
        click_rows
            .iter()
            .filter(|row| row["args"] == "selector=#btn button=left")
            .all(|row| row["task_id"] == task_id.as_str()),
        "browser actions carry their task attribution: {click_rows:?}"
    );

    // `task.end` closes the task's browser pages; the page target is gone from the live list.
    let ended = client
        .call_raw(
            "task.end",
            json!({ "task_id": task_id, "outcome": "completed" }),
        )
        .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
    let after_list = client.call("browser.list", json!({})).await;
    assert_eq!(after_list["result"]["isError"], false, "{after_list}");
    let after_list: Value = serde_json::from_str(text_of(&after_list)).expect("list answers JSON");
    assert!(
        !after_list
            .as_array()
            .expect("a list")
            .iter()
            .any(|entry| entry["id"] == target.as_str()),
        "task.end closed its browser page: {after_list}"
    );
    let _ = client.call_raw("browser.shutdown", json!({})).await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn browser_targets_are_owned_by_the_holder_and_other_holders_are_refused() {
    let Some(chrome) = browser::chrome_or_skip() else {
        return;
    };
    let _gate = browser::launch_gate().await;
    let _explicit = browser::ExplicitBrowser::set(&chrome);
    let (server, _config, _dir) = console_server("mcp-browser-actions-holders");
    let caller_a = "a".repeat(64);
    let caller_b = "b".repeat(64);
    let holder_a = summrise_core::Holder::direct_token("tok-a", &caller_a);
    let holder_b = summrise_core::Holder::direct_token("tok-b", &caller_b);
    let cred_a = "tok-a".to_owned();
    let cred_b = "tok-b".to_owned();
    let scopes: Vec<String> = [
        "task.begin",
        "task.end",
        "browser.open",
        "browser.list",
        "browser.click",
        "browser.type",
        "browser.eval",
        "browser.close",
        "browser.shutdown",
    ]
    .iter()
    .map(|tool| (*tool).to_owned())
    .collect();
    let begun_a = call_as(
        &server,
        token_direct(&holder_a, &scopes, &cred_a, &caller_a, "trace-a-1"),
        "task.begin",
        json!({ "title": "Page A" }),
    )
    .await;
    assert_eq!(begun_a["result"]["isError"], false, "{begun_a}");
    let begun_b = call_as(
        &server,
        token_direct(&holder_b, &scopes, &cred_b, &caller_b, "trace-b-1"),
        "task.begin",
        json!({ "title": "Page B" }),
    )
    .await;
    assert_eq!(begun_b["result"]["isError"], false, "{begun_b}");

    let page = actions_page();
    let opened = call_as(
        &server,
        token_direct(&holder_a, &scopes, &cred_a, &caller_a, "trace-a-2"),
        "browser.open",
        json!({ "url": page }),
    )
    .await;
    assert_eq!(opened["result"]["isError"], false, "{opened}");
    let target = json_of(&opened)["target"]
        .as_str()
        .expect("open answers the target")
        .to_owned();

    let own_click = call_as(
        &server,
        token_direct(&holder_a, &scopes, &cred_a, &caller_a, "trace-a-3"),
        "browser.click",
        json!({ "selector": "#btn" }),
    )
    .await;
    assert_eq!(own_click["result"]["isError"], false, "{own_click}");
    assert_eq!(json_of(&own_click)["target"], target.as_str());

    // Another page holder's explicit target is `session_not_owned`, never a cross-holder action.
    let foreign = call_as(
        &server,
        token_direct(&holder_b, &scopes, &cred_b, &caller_b, "trace-b-2"),
        "browser.click",
        json!({ "target": target, "selector": "#btn" }),
    )
    .await;
    assert_eq!(foreign["result"]["isError"], true, "{foreign}");
    assert_eq!(
        foreign["result"]["structuredContent"]["code"], "session_not_owned",
        "{foreign}"
    );
    assert!(
        text_of(&foreign).starts_with("browser.click: session_not_owned: "),
        "{}",
        text_of(&foreign)
    );

    // B's omitted target never picks A's page: it has no page of its own.
    let omitted = call_as(
        &server,
        token_direct(&holder_b, &scopes, &cred_b, &caller_b, "trace-b-3"),
        "browser.click",
        json!({ "selector": "#btn" }),
    )
    .await;
    assert_eq!(omitted["result"]["isError"], true, "{omitted}");
    assert_eq!(
        omitted["result"]["structuredContent"]["code"], "target_unknown",
        "{omitted}"
    );

    // B's list does not show A's page.
    let listed = call_as(
        &server,
        token_direct(&holder_b, &scopes, &cred_b, &caller_b, "trace-b-4"),
        "browser.list",
        json!({}),
    )
    .await;
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    let seen: Value = serde_json::from_str(text_of(&listed)).expect("list answers JSON");
    assert!(
        !seen
            .as_array()
            .expect("a list")
            .iter()
            .any(|entry| entry["id"] == target.as_str()),
        "another holder's page is not listed: {seen}"
    );

    // A's page really was clicked once and not by B.
    let state = call_as(
        &server,
        token_direct(&holder_a, &scopes, &cred_a, &caller_a, "trace-a-4"),
        "browser.eval",
        json!({ "target": target, "expression": "window.__log.left" }),
    )
    .await;
    assert_eq!(json_of(&state)["value"], 1, "{state}");

    let _ = call_as(
        &server,
        token_direct(&holder_a, &scopes, &cred_a, &caller_a, "trace-a-5"),
        "browser.shutdown",
        json!({}),
    )
    .await;
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn browser_tools_round_trip_through_mcp() {
    let Some(chrome) = browser::chrome_or_skip() else {
        return;
    };
    let _gate = browser::launch_gate().await;
    let _explicit = browser::ExplicitBrowser::set(&chrome);

    let device = start("mcp-browser-round-trip").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // Task API: a task owns the page, not a legacy session transaction. `txn` is internal and
    // never available to the `/mcp` AI client (H2).
    let begun = client
        .call_raw("task.begin", json!({"title": "Browser round trip"}))
        .await;
    assert_eq!(begun["result"]["isError"], false, "{begun}");
    let task_id = json_of(&begun)["task_id"]
        .as_str()
        .expect("task.begin answers the id")
        .to_owned();
    let opened = client
        .call_raw(
            "browser.open",
            json!({"url": "data:text/html,<title>SUMMRISE_MCP_TITLE</title>"}),
        )
        .await;
    assert_eq!(opened["result"]["isError"], false, "{opened}");
    let opened: Value = serde_json::from_str(text_of(&opened)).expect("open is JSON");
    let target = opened["target"]
        .as_str()
        .expect("open answers the target")
        .to_owned();

    // The page belongs to this task, not to Machine work: the task scope sees it and a scope
    // without the task does not.
    let task = summrise_core::TaskId::new(task_id.clone());
    let install = summrise_core::Holder::install();
    let task_scope = browser::TargetScope {
        holder: Some(&install),
        task: Some(&task),
        session: None,
    };
    let owned = device
        .browser
        .list_for_scope(&task_scope)
        .await
        .expect("the task-scoped list reads");
    assert!(owned.iter().any(|entry| entry.id == target));
    let machine_scope = browser::TargetScope {
        holder: Some(&install),
        task: None,
        session: None,
    };
    let machine = device
        .browser
        .list_for_scope(&machine_scope)
        .await
        .expect("the Machine list reads");
    assert!(!machine.iter().any(|entry| entry.id == target));

    let evaluated = client
        .call(
            "browser.eval",
            json!({ "target": target, "expression": "document.title" }),
        )
        .await;
    let evaluated: Value = serde_json::from_str(text_of(&evaluated)).expect("eval is JSON");
    assert_eq!(evaluated["type"], "string");
    assert_eq!(evaluated["value"], "SUMMRISE_MCP_TITLE");

    let listed = client.call("browser.list", json!({})).await;
    let targets: Value = serde_json::from_str(text_of(&listed)).expect("list is JSON");
    assert!(
        targets
            .as_array()
            .expect("a list is an array")
            .iter()
            .any(|entry| entry["id"] == target.as_str() && entry["type"] == "page"),
        "the opened tab is listed: {targets}"
    );

    // The default screenshot answer is an MCP image content block plus a small JSON metadata
    // block: base64 lives inside the image block, never as base64 JSON in the model text.
    let captured = client
        .call("browser.screenshot", json!({ "target": target }))
        .await;
    assert_eq!(captured["result"]["isError"], false, "{captured}");
    let content = captured["result"]["content"]
        .as_array()
        .expect("the screenshot content is an array");
    assert_eq!(
        content.len(),
        2,
        "one image block plus one metadata block: {captured}"
    );
    assert_eq!(content[0]["type"], "image", "{captured}");
    assert_eq!(content[0]["mimeType"], "image/png", "{captured}");
    let data = content[0]["data"].as_str().expect("base64 image data");
    assert!(
        data.starts_with("iVBORw0KGgo"),
        "the image block carries base64 PNG"
    );
    let metadata_text = content[1]["text"]
        .as_str()
        .expect("the metadata block is text");
    assert!(
        metadata_text.len() < 1024 && !metadata_text.contains("iVBORw0KGgo"),
        "the metadata block is small JSON with no base64: {metadata_text}"
    );
    let metadata: Value = serde_json::from_str(metadata_text).expect("metadata is JSON");
    assert_eq!(metadata["mime"], "image/png", "{metadata}");
    let png = BASE64.decode(data).expect("the image block is base64 PNG");
    assert_eq!(
        metadata["bytes"].as_u64(),
        Some(png.len() as u64),
        "bytes is the decoded PNG's length: {metadata}"
    );
    assert!(
        metadata["bytes"].as_u64().is_some_and(|bytes| bytes > 100),
        "a real screenshot is more than 100 bytes: {metadata}"
    );
    let width = u32::from_be_bytes(png[16..20].try_into().expect("PNG width"));
    let height = u32::from_be_bytes(png[20..24].try_into().expect("PNG height"));
    assert_eq!(metadata["width"], width, "metadata names the PNG width");
    assert_eq!(metadata["height"], height, "metadata names the PNG height");
    assert!(
        width <= 1280 && height <= 1280,
        "the default AI-facing image is dimension-bounded: {width}x{height}"
    );
    assert!(
        metadata["bytes"]
            .as_u64()
            .is_some_and(|bytes| bytes <= 512 * 1024),
        "the default AI-facing image is byte-bounded: {metadata}"
    );
    assert_eq!(metadata["full"], false, "{metadata}");
    assert_eq!(
        metadata["truncated"], false,
        "a small screenshot is not cut: {metadata}"
    );

    // `format: "json"` is the non-vision fallback: one text block carrying the base64 JSON.
    let fallback = client
        .call(
            "browser.screenshot",
            json!({ "target": target, "format": "json" }),
        )
        .await;
    assert_eq!(fallback["result"]["isError"], false, "{fallback}");
    let fallback_content = fallback["result"]["content"]
        .as_array()
        .expect("the fallback content is an array");
    assert_eq!(
        fallback_content.len(),
        1,
        "format json is a single text block: {fallback}"
    );
    assert_eq!(fallback_content[0]["type"], "text", "{fallback}");
    let body: Value =
        serde_json::from_str(fallback_content[0]["text"].as_str().expect("JSON text"))
            .expect("the fallback is JSON");
    assert_eq!(body["format"], "png", "{body}");
    assert_eq!(body["mime"], "image/png", "{body}");
    assert!(
        body["data"]
            .as_str()
            .is_some_and(|data| data.starts_with("iVBORw0KGgo")),
        "the JSON fallback carries the base64 PNG: {body}"
    );

    let closed = client
        .call("browser.close", json!({ "target": target }))
        .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");

    // Best-effort cleanup: the page is already closed; the task ends below and the fixture
    // drops the browser registry. (`browser.shutdown` is a full-profile management call whose
    // answer shape is covered by the browser capability tests.)
    let _ = client.call("browser.shutdown", json!({})).await;
    let ended = client
        .call_raw(
            "task.end",
            json!({"task_id": task_id, "outcome": "completed"}),
        )
        .await;
    assert_eq!(ended["result"]["isError"], false, "{ended}");
}
#[test]
fn browser_url_summary_scrubs_credentials_query_and_fragment() {
    for tool in ["browser.open", "browser.navigate"] {
        let args = serde_json::json!({
            "url": "https://alice:password-secret@example.test/private/path?token=query-secret#fragment-secret"
        });
        let summary = super::super::summarize_args(tool, args.as_object().expect("object"))
            .expect("a valid Browser URL is summarized");

        assert_eq!(summary, "url=https://example.test/private/path");
        for secret in [
            "alice",
            "password-secret",
            "query-secret",
            "fragment-secret",
        ] {
            assert!(!summary.contains(secret), "credential leaked: {summary}");
        }
    }
}
#[test]
fn browser_url_summary_caps_and_rejects_invalid_urls() {
    let long = serde_json::json!({
        "url": format!("https://example.test/{}", "a".repeat(300))
    });
    let summary = super::super::summarize_args("browser.open", long.as_object().expect("object"))
        .expect("a long valid URL is summarized");
    assert!(
        summary.starts_with("url=https://example.test/"),
        "{summary}"
    );
    assert!(summary.chars().count() <= 200, "{summary}");

    for url in [
        "not a URL token=secret",
        "data:text/html,<title>secret</title>",
    ] {
        let args = serde_json::json!({ "url": url });
        assert_eq!(
            super::super::summarize_args("browser.navigate", args.as_object().expect("object")),
            None,
            "an invalid or hostless URL is never echoed raw: {url}"
        );
    }
}
