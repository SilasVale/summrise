//! R48: a grant the target device can actually verify - one real POST /grants per pin
//! announcement, and a legacy device keeping a verifiable grant across an epoch change.

use super::*;

// ---- R48: a grant the target device can actually verify ----

/// One real `POST /grants`; `capability` announces the device's pin before the call.
async fn grant_for(
    console: &Console,
    device_id: &str,
    bearer: &HeaderValue,
    capability: bool,
) -> crate::grants::GrantEnvelope {
    if capability {
        console.inner.channels.announce_control_state(device_id, 1);
    }
    let request = Request::builder()
        .method("POST")
        .uri("/grants")
        .header(header::AUTHORIZATION, bearer.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 })
                .to_string(),
        ))
        .expect("a request");
    let response = console
        .router()
        .oneshot(request)
        .await
        .expect("the router answers");
    assert_eq!(response.status(), StatusCode::OK, "the grant is issued");
    let bytes = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .expect("the answer is readable");
    serde_json::from_slice(&bytes).expect("a grant envelope")
}

/// A device that never advertised the pin gets a legacy grant a 2.0.47 verifier accepts;
/// one that did advertise it keeps the epoch-bearing form — no downgrade. Neither path
/// adds an authorization step or writes a second audit row.
#[tokio::test]
async fn an_old_device_gets_a_verifiable_legacy_grant_and_a_new_one_keeps_its_epoch() {
    let console = real_console();
    let key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
    let device_id = hex::encode(&key.verifying_key().to_bytes());
    lock(&console.inner.devices)
        .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
        .expect("the device registers");
    let bearer = session_bearer(&console).await;
    let workspace_epoch = lock(&console.inner.workspace).grant_epoch;
    assert!(workspace_epoch >= 1, "a workspace opens with an epoch");
    let verifying = console.inner.grant_key.verifying_key();

    // No status frame yet: the console has no pin capability for this device.
    let before = console.inner.audit.newest(50).await.len();
    let legacy = grant_for(&console, &device_id, &bearer, false).await;
    assert_eq!(
        legacy.grant.grant_epoch, 0,
        "no advertised pin means no epoch claim"
    );
    let canonical = crate::grants::canonical_2047(&legacy.grant);
    assert_eq!(
        summrise_core::grant::canonical_message(&legacy.grant),
        canonical,
        "the legacy message has no sixth line"
    );
    let bytes = hex::decode_64(&legacy.signature).expect("a 64-byte signature");
    verifying
        .verify_strict(
            canonical.as_bytes(),
            &ed25519_dalek::Signature::from_bytes(&bytes),
        )
        .expect("the 2.0.47 device can verify the legacy grant");
    let rows = console.inner.audit.newest(50).await;
    assert_eq!(
        rows.len(),
        before + 1,
        "one POST writes exactly one audit row"
    );
    assert_eq!(rows[0]["detail"], json!("allow_destructive=false"));

    // The device then advertises the pin: the same handler signs the epoch-bearing form.
    let epoch = grant_for(&console, &device_id, &bearer, true).await;
    assert_eq!(
        epoch.grant.grant_epoch, workspace_epoch,
        "an advertised pin is not downgraded"
    );
    let canonical = summrise_core::grant::canonical_message(&epoch.grant);
    assert_ne!(
        canonical,
        crate::grants::canonical_2047(&epoch.grant),
        "the new device gets the sixth line"
    );
    let bytes = hex::decode_64(&epoch.signature).expect("a 64-byte signature");
    verifying
        .verify_strict(
            canonical.as_bytes(),
            &ed25519_dalek::Signature::from_bytes(&bytes),
        )
        .expect("a new device verifies the epoch grant");
}
