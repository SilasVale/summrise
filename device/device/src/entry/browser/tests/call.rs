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
    assert_eq!(
        seen[0].4, None,
        "a root-signed route carries no certificate to the dial"
    );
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

/// C4: a call whose route verified leaves its directory fact behind — the entry
/// learns who offers `state.get` in this workspace from the signed grant, with
/// no console in the data plane of this door.
#[tokio::test]
async fn a_verified_route_registers_its_target_in_the_entry_directory() {
    let (entry, _, _, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(11);
    let credential = credential_for(&target_peer(), &mcp);
    let (status, _) = request(entry.clone(), &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::OK);

    let service = ServiceName::parse("state.get").expect("a service name");
    let answer = entry.directory.query(&workspace(), service, 1);
    assert_eq!(answer.candidates.len(), 1, "{answer:?}");
    assert_eq!(answer.candidates[0].peer_id, target_peer());
    assert_eq!(answer.candidates[0].epoch, 1);
}

/// C4: with no console router leg, the directory decides only the refusal
/// spelling — `unknown` before any offerer is known, `unavailable` once one
/// is, because a directory fact alone never mints the signed route a dial needs.
#[tokio::test]
async fn the_directory_route_answers_unknown_then_unavailable_without_a_router_leg() {
    use summrise_protocol::directory::DirectoryRegistration;

    let store = Arc::new(DirectoryStore::new());
    let route = DirectoryRoute {
        directory: store.clone(),
    };
    let request_value = call_request(12);
    let credential = credential_for(&target_peer(), &request_value);
    let workspace = workspace();
    let service = ServiceName::parse("state.get").expect("a service name");
    assert_eq!(
        route
            .route(RouteRequest {
                credential: &credential,
                service: &service,
                workspace: &workspace,
            })
            .await,
        Err(RouteRefusal::Unknown)
    );

    let registration = DirectoryRegistration::new(
        &workspace,
        &target_peer(),
        service.clone(),
        &target_peer(),
        1,
    )
    .expect("a registration");
    assert!(store.insert(registration));

    assert_eq!(
        route
            .route(RouteRequest {
                credential: &credential,
                service: &service,
                workspace: &workspace,
            })
            .await,
        Err(RouteRefusal::Unavailable)
    );
}

// -------------------------------------------------------------------------------------------
// The epoch subkey on the principal path: an assertion signed by the control role's subkey
// is believed only when the certificate beside it chains to the root the entry pins.
// -------------------------------------------------------------------------------------------

/// The certificate these tests chain: epoch 1, the epoch the fixture assertion names.
fn assertion_certificate() -> SubkeyCertificate {
    summrise_protocol::sign_subkey(&root(), 1, &subkey_signing().verifying_key(), now())
}

#[tokio::test]
async fn a_call_dials_a_subkey_signed_route_whose_chain_verified() {
    let (grant, certificate) = subkey_route_to(&target_peer(), 2);
    let believed = route_from_answer(200, &subkey_answer(&grant, &certificate), &trust(), now())
        .expect("the chain verifies");
    let (entry, _, calls, _) = entry_believed(Ok(believed));
    let mcp = call_request(21);
    let credential = credential_for(&target_peer(), &mcp);
    let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["result"]["content"], "TARGET-BODY");
    let seen = calls.seen.lock().expect("the call record");
    assert_eq!(
        seen[0].4,
        Some(certificate),
        "the certificate is carried to the dial leg, not dropped at the entry"
    );
}

#[tokio::test]
async fn a_subkey_signed_assertion_is_believed_after_its_chain_verifies() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(31);
    let credential = credential_signed_by(&target_peer(), &mcp, &subkey_signing());
    let (status, answer) = request(
        entry,
        &[credential_header_with_subkey(
            &credential,
            &assertion_certificate(),
        )],
        mcp,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["result"]["content"], "TARGET-BODY");
    assert_eq!(calls.seen.lock().expect("the call record").len(), 1);
}

/// The entry-to-target leg of Step 7: a subkey-signed assertion the entry verified offline
/// is forwarded with its certificate, and the same credential under that certificate is
/// admitted at the target's own door - the frame shape the dial leg's recording double
/// captured is the shape the target pass reads.
#[tokio::test]
async fn a_subkey_signed_assertion_reaches_the_target_door_with_its_certificate() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(33);
    let credential = credential_signed_by(&target_peer(), &mcp, &subkey_signing());
    let certificate = assertion_certificate();
    let (status, answer) = request(
        entry,
        &[credential_header_with_subkey(&credential, &certificate)],
        mcp.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["result"]["content"], "TARGET-BODY");

    let forwarded_certificate = {
        let seen = calls.seen.lock().expect("the call record");
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].4, None,
            "the route was root-signed: no route certificate"
        );
        seen[0].5.clone()
    };
    assert_eq!(
        forwarded_certificate,
        Some(certificate),
        "the entry hands the assertion's certificate to the dial leg, not the void"
    );

    // The target door admits that very credential under the forwarded certificate.
    let device_id = target_peer();
    let target = format!("mcp:{device_id}");
    let pin = crate::node::WorkspacePin::from_credential(&workspace(), 1);
    let replay = crate::principal::ReplayLog::new();
    let door = crate::remote::PrincipalDoor {
        target: &target,
        pin: Some(pin),
        replay: &replay,
        root_key: Some(root().verifying_key()),
        subkey_min_epoch: 0,
    };
    let mut frame = crate::remote::tests::door_frame(mcp, Some(credential));
    frame.subkey = forwarded_certificate;
    let admitted = crate::remote::admit_with_principal(
        &frame,
        &device_id,
        Some(&root().verifying_key()),
        now() as i64,
        crate::remote::Transport::Mesh,
        &crate::remote::NonceLog::new(),
        Some(&door),
    );
    assert!(
        matches!(admitted, Ok(crate::remote::Admitted::Principal(_))),
        "entry-verified and target-admitted under one chained certificate"
    );
}

#[tokio::test]
async fn a_subkey_signed_assertion_without_its_certificate_is_unauthorized() {
    let (entry, _, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(32);
    let credential = credential_signed_by(&target_peer(), &mcp, &subkey_signing());
    let (status, answer) = request(entry, &[credential_header(&credential)], mcp).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer, json!({ "error": "unauthorized" }));
    assert!(calls.seen.lock().expect("the call record").is_empty());
}

#[tokio::test]
async fn a_broken_assertion_subkey_chain_is_unauthorized() {
    let other_root = SigningKey::from_bytes(&[0x99; 32]);
    let cases = [
        (
            "bad root signature",
            summrise_protocol::sign_subkey(
                &other_root,
                1,
                &subkey_signing().verifying_key(),
                now(),
            ),
            trust(),
        ),
        (
            "revoked epoch",
            assertion_certificate(),
            SubkeyTrust {
                root_key: root().verifying_key(),
                min_epoch: 2,
            },
        ),
        (
            "epoch mismatch",
            summrise_protocol::sign_subkey(&root(), 2, &subkey_signing().verifying_key(), now()),
            trust(),
        ),
        (
            "expired",
            summrise_protocol::sign_subkey(&root(), 1, &subkey_signing().verifying_key(), 0),
            trust(),
        ),
    ];
    for (label, certificate, trust) in cases {
        let (entry, _, calls, _dir) = entry_believed_with_trust(
            Ok(BelievedRoute {
                grant: route_to(&target_peer()),
                certificate: None,
            }),
            trust,
        );
        let mcp = call_request(33);
        let credential = credential_signed_by(&target_peer(), &mcp, &subkey_signing());
        let (status, answer) = request(
            entry,
            &[credential_header_with_subkey(&credential, &certificate)],
            mcp,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{label}: {answer}");
        assert_eq!(answer, json!({ "error": "unauthorized" }), "{label}");
        assert!(
            calls.seen.lock().expect("the call record").is_empty(),
            "{label}"
        );
    }
}

#[tokio::test]
async fn a_malformed_subkey_member_is_malformed() {
    let (entry, routes, calls, _dir) = entry(Ok(route_to(&target_peer())));
    let mcp = call_request(34);
    let credential = credential_for(&target_peer(), &mcp);
    let mut value = credential.to_value();
    value["subkey"] = json!({ "epoch": 1 });
    let (status, answer) = request(
        entry,
        &[(PRINCIPAL_CREDENTIAL_HEADER, value.to_string())],
        mcp,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(answer, json!({ "error": "malformed" }));
    assert!(routes.seen.lock().expect("the route record").is_empty());
    assert!(calls.seen.lock().expect("the call record").is_empty());
}
