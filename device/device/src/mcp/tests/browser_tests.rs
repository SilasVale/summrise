use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[cfg(target_os = "linux")]
#[tokio::test]
async fn browser_tools_round_trip_through_mcp() {
    if browser::chrome_or_skip().is_none() {
        return;
    }
    let _gate = browser::launch_gate().await;

    let device = start("mcp-browser-round-trip").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    let created = client
        .call(
            "terminal.create",
            json!({"kind": "pty", "shell": "/bin/cat"}),
        )
        .await;
    assert_eq!(created["result"]["isError"], false, "{created}");
    let created: Value = serde_json::from_str(text_of(&created)).expect("create is JSON");
    let session = created["id"]
        .as_str()
        .expect("create answers a session")
        .to_owned();
    let begun = client
        .call_raw(
            "txn.begin",
            json!({"session": session, "purpose": "own a browser tab"}),
        )
        .await;
    let txn = txn_id_of(&begun);
    let opened = client
        .call_raw(
            "browser.open",
            json!({"url": "data:text/html,<title>SUMMRISE_MCP_TITLE</title>", "txn": txn}),
        )
        .await;
    assert_eq!(opened["result"]["isError"], false, "{opened}");
    let opened: Value = serde_json::from_str(text_of(&opened)).expect("open is JSON");
    let target = opened["target"]
        .as_str()
        .expect("open answers the target")
        .to_owned();

    let owned = device
        .browser
        .list_for_session(Some(&session))
        .await
        .expect("the Session-owned list reads");
    assert!(owned.iter().any(|entry| entry.id == target));
    let machine = device
        .browser
        .list_for_session(None)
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

    let captured = client
        .call("browser.screenshot", json!({ "target": target }))
        .await;
    let captured: Value = serde_json::from_str(text_of(&captured)).expect("shot is JSON");
    assert_eq!(captured["format"], "png");
    assert!(
        captured["data"]
            .as_str()
            .is_some_and(|data| data.starts_with("iVBORw0KGgo")),
        "the screenshot is base64 PNG"
    );
    assert!(
        captured["bytes"].as_u64().is_some_and(|bytes| bytes > 100),
        "a real screenshot is more than 100 bytes: {captured}"
    );

    let closed = client
        .call("browser.close", json!({ "target": target }))
        .await;
    assert_eq!(closed["result"]["isError"], false, "{closed}");

    let stopped = client.call("browser.shutdown", json!({})).await;
    let stopped: Value = serde_json::from_str(text_of(&stopped)).expect("shutdown is JSON");
    assert_eq!(stopped["stopped"], true, "shutdown stopped the browser");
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
