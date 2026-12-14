use super::super::*;
use super::fixture::*;
use super::helpers::*;

#[tokio::test]
async fn the_forward_tools_add_list_and_remove_a_rule() {
    let device = start("mcp-forward").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;

    // A rule whose target is on loopback and whose `via` is this device's own sshd is too much
    // machinery for a wire test; binding a port that cannot exist is not one. What the wire
    // test owns is the SHAPE: the tool exists, takes four fields, persists, lists and removes.
    let added = client
        .call(
            "forward.add",
            json!({
                "name": "wire",
                "listen": "127.0.0.1:18899",
                "target": "127.0.0.1:18898",
                "via": "zss@127.0.0.1:22",
                "auth": { "kind": "password", "password": "wire-test" }
            }),
        )
        .await;
    assert!(added["error"].is_null(), "forward.add is accepted: {added}");
    let added: Value = serde_json::from_str(text_of(&added)).expect("the answer is JSON");
    assert_eq!(added["name"], "wire");

    let listed = client.call("forward.list", json!({})).await;
    let listed: Value = serde_json::from_str(text_of(&listed)).expect("the answer is JSON");
    let rows = listed
        .as_array()
        .unwrap_or_else(|| panic!("forward.list answers rows: {listed}"));
    assert_eq!(rows.len(), 1, "one rule is configured: {listed}");
    assert_eq!(rows[0]["name"], "wire");
    assert_eq!(rows[0]["listen"], "127.0.0.1:18899");
    // A rule whose `via` has no saved credential cannot reach anything, and the row SAYS so
    // rather than showing an unbound listener with no explanation.
    assert!(
        rows[0]["last_error"].as_str().is_some() || rows[0]["listening"] == true,
        "the row reports what happened: {listed}"
    );

    let removed = client
        .call("forward.remove", json!({ "name": "wire" }))
        .await;
    assert_eq!(text_of(&removed), "{\"removed\":true}", "it was configured");
    let after = client.call("forward.list", json!({})).await;
    assert_eq!(text_of(&after), "[]", "{after}");
}
#[tokio::test]
async fn the_tools_that_write_the_forward_table_are_the_destructive_ones() {
    // The registry is the single source of this fact for both surfaces: the console's catalogue
    // and the device's authorization read the same table.
    for tool in ["forward.add", "forward.remove"] {
        assert_eq!(
            summrise_core::registry::is_destructive(tool),
            Some(true),
            "{tool} writes a listening socket and a stored credential"
        );
    }
    assert_eq!(
        summrise_core::registry::is_destructive("forward.list"),
        Some(false),
        "a read changes nothing"
    );

    // AND THE WIRE AGREES: every tool the device serves reports the flag it was authorized by.
    let device = start("mcp-forward-destructive").await;
    let mut client = Client::authorized(&device);
    client.initialize().await;
    let list = message_json(client.request("tools/list", json!({})).await).await;
    let tools = list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list answers tools: {list}"));
    for tool in tools {
        let name = tool["name"].as_str().unwrap_or_default();
        if name.starts_with("forward.") {
            let expected = summrise_core::registry::is_destructive(name);
            assert_eq!(
                tool["annotations"]["destructiveHint"].as_bool(),
                expected,
                "{name} is annotated with the flag it is authorized by: {tool}"
            );
        }
    }
}
/// **THE PAGE THAT DRAWS A RULE'S STATE MUST KNOW EVERY FIELD THE DEVICE PUTS IN IT.**
///
/// `forward.list` is a hand-built `json!` in the dispatch below, and the console's
/// `ForwardRules.tsx` renders the nine fields it knows out of it. Neither side can see the
/// other's list: a field ADDED to the `json!` reaches no surface and a field REMOVED from it
/// reaches a page that shows a blank, and both are green on every test this repository runs —
/// the device's tests use `ForwardState`'s own serialization, which is the SOURCE the `json!`
/// duplicates, and the page's tests use a fixture copied from the `json!`.
///
/// **THE SOURCE IS READ, NOT THE PAGE'S TYPESCRIPT PARSED.** `forwardApi.ts`'s `ForwardRow` is a
/// type; its members are what the page draws. The check is that the `json!` and this
/// `ForwardState` agree key for key, and that every one of those keys appears in the page's own
/// type — so a field the device serves and the page ignores is a deliberate decision that has
/// to be written in this test, not an accident nobody sees.
#[test]
fn the_forward_list_serves_every_field_the_row_state_has() {
    // The `json!` in the dispatch, read back through serde so the comparison is between two
    // serialized objects rather than between a literal and a list somebody typed.
    let served: ForwardState = ForwardState {
        name: "shape".to_owned(),
        listen: "127.0.0.1:1".to_owned(),
        target: "127.0.0.1:2".to_owned(),
        via: "u@127.0.0.1:22".to_owned(),
        listening: true,
        since_ms: Some(1),
        last_error: Some("x".to_owned()),
        attempts: 1,
        connections: 1,
    };
    let source = serde_json::to_value(&served).expect("ForwardState serializes");
    let source_keys: Vec<String> = source
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    assert!(
        !source_keys.is_empty(),
        "ForwardState serialized to something that is not an object: {source}"
    );

    // THE DISPATCH'S OWN ANSWER, taken from the running handler rather than from a copy: the
    // registry's list is built by the same `json!`, so a test that restated it would be the
    // second copy this test exists to stop.
    let served_keys = forward_list_keys();
    let mut missing = Vec::new();
    for key in &source_keys {
        if !served_keys.iter().any(|served| served == key) {
            missing.push(key.clone());
        }
    }
    let mut invented = Vec::new();
    for key in &served_keys {
        if !source_keys.iter().any(|source| source == key) {
            invented.push(key.clone());
        }
    }
    assert!(
        missing.is_empty(),
        "ForwardState carries {missing:?}, and `forward.list` does not serve it — a field \
         this row's state has and the wire does not"
    );
    assert!(
        invented.is_empty(),
        "`forward.list` serves {invented:?}, which is not a field of ForwardState — a key with \
         no state behind it"
    );

    // AND THE PAGE DRAWS ALL OF THEM. `forwardApi.ts` is read as text because its `ForwardRow`
    // is a type, and its members are the surface's contract with this answer.
    let page = include_str!("../../../../console-page/web/src/forwardApi.ts");
    let absent: Vec<&String> = source_keys
        .iter()
        .filter(|key| {
            !page.contains(&format!("\n  {key}:")) && !page.contains(&format!("\n  {key}?:"))
        })
        .collect();
    assert!(
        absent.is_empty(),
        "forward.list serves {absent:?}, and console-page/web/src/forwardApi.ts's ForwardRow has no \
         member for it — the device sends a fact the page cannot draw"
    );
}
