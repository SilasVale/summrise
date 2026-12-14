//! The call handler: one credential in, one forwarded call out.

use super::*;

#[tokio::test]
async fn a_signed_principal_assertion_verifies_offline_at_the_entry() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(7);
    let credential = credential_for(&target_peer(), &mcp);

    let (status, answer) = request(entry, &[credential_header(&credential)], mcp.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["result"]["content"], "TARGET-BODY");
    let seen = calls.seen.lock().expect("the call record");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, target_peer());
    assert_eq!(seen[0].1, format!("mcp:{}", target_peer()));
    assert_eq!(seen[0].2, mcp);
    assert_eq!(seen[0].3, "7");
}

#[tokio::test]
async fn a_cookie_or_edge_jwt_is_refused_by_the_entry() {
    let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
    for headers in [
        vec![("cookie", "session=abc".to_owned())],
        vec![("authorization", "Bearer edge-jwt".to_owned())],
        vec![
            ("cookie", "session=abc".to_owned()),
            ("authorization", "Bearer edge-jwt".to_owned()),
        ],
    ] {
        let (status, answer) = request(entry.clone(), &headers, call_request(7)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{headers:?}: {answer}");
        assert_eq!(answer, json!({ "error": "unauthorized" }));
    }
    assert!(routes.seen.lock().expect("the route record").is_empty());
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn the_entry_never_sees_a_target_tool_result_body() {
    let (entry, _, _, dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(8);
    let credential = credential_for(&target_peer(), &mcp);
    let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(answer["result"]["content"], "TARGET-BODY");

    // The one row the entry wrote carries the routing facts only: no result body, no mcp.
    let contents = std::fs::read_to_string(dir.join("data").join("events.jsonl"))
        .expect("the ingress row is written");
    assert!(!contents.contains("TARGET-BODY"), "{contents}");
    assert!(!contents.contains("params"), "{contents}");
}

#[tokio::test]
async fn the_entry_writes_an_ingress_row_with_the_target_call_id() {
    let (entry, _, _, dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(9);
    let credential = credential_for(&target_peer(), &mcp);
    let (status, _) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::OK);

    let contents = std::fs::read_to_string(dir.join("data").join("events.jsonl"))
        .expect("the ingress row is written");
    let lines: Vec<Value> = contents
        .lines()
        .map(|line| serde_json::from_str(line).expect("an audit line is JSON"))
        .collect();
    assert_eq!(lines.len(), 1, "one row, no end line: {lines:?}");
    assert_eq!(lines[0]["event"], "begin");
    assert_eq!(lines[0]["tool"], "mesh.dial");
    assert_eq!(lines[0]["decision"], "defer");
    assert_eq!(lines[0]["transport"], "mesh");
    assert_eq!(lines[0]["peer"], target_peer());
    assert_eq!(lines[0]["call"], "9", "the target call id");
}

#[tokio::test]
async fn a_cross_workspace_assertion_is_unknown_without_a_name_disclosure() {
    let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(10);
    let mut credential = credential_for(&target_peer(), &mcp);
    let foreign = "cd".repeat(16);
    credential.assertion.assertion.workspace = foreign.clone();

    let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer, json!({ "error": "unknown" }));
    let text = answer.to_string();
    assert!(!text.contains(&foreign), "no foreign workspace: {text}");
    assert!(!text.contains(&target_peer()), "no target id: {text}");
    assert!(routes.seen.lock().expect("the route record").is_empty());
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn a_route_for_another_caller_is_not_believed() {
    let mut route = route_to(&target_peer());
    route.route_grant.caller = "aa".repeat(32);
    let (entry, _, calls, _dir) = entry(Ok(route));
    let mcp = call_request(11);
    let credential = credential_for(&target_peer(), &mcp);

    let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
    assert_eq!(answer, json!({ "error": "bad_route" }));
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn an_unresolved_service_is_a_bare_unknown() {
    let (entry, _, calls, _dir) = entry(Err(RouteRefusal::Unknown));
    let mcp = call_request(12);
    let credential = credential_for(&target_peer(), &mcp);
    let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(answer, json!({ "error": "unknown" }));
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn a_proof_for_another_request_does_not_forward() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(13);
    // A different call, not just a different correlation id: the binding hashes method and
    // params, and `id` is deliberately not part of it.
    let other = json!({ "jsonrpc": "2.0", "id": 14, "method": "tools/list", "params": {} });
    let credential = credential_for(&target_peer(), &other);
    let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer, json!({ "error": "unauthorized" }));
    assert!(calls.seen.lock().expect("the call record").is_empty());
}
