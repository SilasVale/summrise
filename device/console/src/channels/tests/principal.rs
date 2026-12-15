use super::*;

// ---- C1-4b: the principal credential rides the console's outbound frame (RED first) ----

use crate::mcp::test_support::credential;

/// A request under a principal credential writes that credential, and only it, on the frame.
#[tokio::test]
async fn a_principal_request_carries_the_credential_and_no_grant_or_token() {
    let registry = Arc::new(ChannelRegistry::with_timeouts(
        Duration::from_millis(500),
        Duration::from_millis(500),
    ));
    let id = device_id();
    let mut device = registry.open_for_test(&id).await;
    let credential = credential(&"ab".repeat(32));
    let call = {
        let registry = Arc::clone(&registry);
        let id = id.clone();
        let credential = credential.clone();
        tokio::spawn(async move {
            registry
                .request(
                    &id,
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" }),
                    &RequestAuth::Principal(&credential, None),
                    "console-abc-7",
                )
                .await
        })
    };

    let frame = tokio::time::timeout(Duration::from_secs(2), device.next_frame())
        .await
        .expect("the console writes a frame");
    assert_eq!(frame["trace"], json!("console-abc-7"), "{frame}");
    assert_eq!(
        frame["principal"],
        credential.to_value(),
        "the credential is forwarded whole - claims, holder, proof and both signatures"
    );
    assert!(frame.get("grant").is_none(), "one authority: {frame}");
    assert!(frame.get("token").is_none(), "one authority: {frame}");
    assert!(
        frame.get("subkey").is_none(),
        "no certificate was presented: the root path carries no member: {frame}"
    );

    device.answer(
        frame["id"].as_u64().expect("the frame has an id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } })),
    );
    let answer = call
        .await
        .expect("the request task")
        .expect("the device answered");
    assert_eq!(
        answer,
        Reply::Result(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }))
    );
}

/// The follow frame (terminal subscription) is the second frame writer, and it carries the
/// same authority member.
#[tokio::test]
async fn a_principal_follow_carries_the_credential_too() {
    let registry = Arc::new(ChannelRegistry::with_timeouts(
        Duration::from_millis(500),
        Duration::from_millis(500),
    ));
    let id = device_id();
    let workspace = crate::workspace::Workspace::fixture(1).id;
    registry.admit_for(&id, &workspace);
    let mut device = registry.open_for_test(&id).await;
    let credential = credential(&"ab".repeat(32));
    let call = {
        let registry = Arc::clone(&registry);
        let id = id.clone();
        let credential = credential.clone();
        tokio::spawn(async move {
            registry
                .subscribe_for(
                    &id,
                    "session-1",
                    0,
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" }),
                    &RequestAuth::Principal(&credential, None),
                    "console-abc-8",
                    &workspace,
                )
                .await
        })
    };

    let frame = tokio::time::timeout(Duration::from_secs(2), device.next_frame())
        .await
        .expect("the console writes a frame");
    assert_eq!(frame["principal"], credential.to_value(), "{frame}");
    assert!(frame.get("grant").is_none(), "{frame}");
    assert!(frame.get("token").is_none(), "{frame}");
    device.answer(
        frame["id"].as_u64().expect("the frame has an id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
    );
    let (_, _stream, reply) = call
        .await
        .expect("the request task")
        .expect("the device answered");
    assert_eq!(
        reply,
        Reply::Result(json!({ "jsonrpc": "2.0", "id": 1, "result": {} }))
    );
}

/// The console has no pin, so it cannot turn the assertion's claims into a local allow-list:
/// the one device-side `authorize` pass is the decision, and the local pre-check permits all.
#[test]
fn a_principal_credential_is_not_a_second_local_authorize() {
    let credential = credential(&"ab".repeat(32));
    assert_eq!(
        RequestAuth::Principal(&credential, None).tools(),
        ["*".to_owned()]
    );
}

/// Step 7 (Q6): a principal credential presented with its epoch-subkey certificate sibling
/// carries that certificate on the frame's `subkey` member, so the device's door chain-checks
/// the same key the presenting entry did. The console still verifies nothing.
#[tokio::test]
async fn a_principal_request_with_a_certificate_carries_it_on_the_frame() {
    let registry = Arc::new(ChannelRegistry::with_timeouts(
        Duration::from_millis(500),
        Duration::from_millis(500),
    ));
    let id = device_id();
    let mut device = registry.open_for_test(&id).await;
    let credential = credential(&"ab".repeat(32));
    let certificate = summrise_protocol::sign_subkey(
        &ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]),
        1,
        &ed25519_dalek::SigningKey::from_bytes(&[0x45; 32]).verifying_key(),
        1_700_000_000_000,
    );
    let call = {
        let registry = Arc::clone(&registry);
        let id = id.clone();
        let credential = credential.clone();
        let certificate = certificate.clone();
        tokio::spawn(async move {
            registry
                .request(
                    &id,
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call" }),
                    &RequestAuth::Principal(&credential, Some(&certificate)),
                    "console-abc-9",
                )
                .await
        })
    };

    let frame = tokio::time::timeout(Duration::from_secs(2), device.next_frame())
        .await
        .expect("the console writes a frame");
    assert_eq!(
        frame["principal"],
        credential.to_value(),
        "the credential is forwarded whole: {frame}"
    );
    assert_eq!(
        frame["subkey"],
        certificate.to_value(),
        "and its certificate rides the frame member the device door reads"
    );
    assert!(frame.get("grant").is_none(), "one authority: {frame}");
    assert!(frame.get("token").is_none(), "one authority: {frame}");

    device.answer(
        frame["id"].as_u64().expect("the frame has an id"),
        Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } })),
    );
    let answer = call
        .await
        .expect("the request task")
        .expect("the device answered");
    assert_eq!(
        answer,
        Reply::Result(json!({ "jsonrpc": "2.0", "id": 1, "result": { "ok": true } }))
    );
}
