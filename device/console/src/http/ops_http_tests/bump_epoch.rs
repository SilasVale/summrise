//! The C4-4 bump sites: every path that changes the grant epoch delivers the new
//! epoch to the live control channel, acknowledged.

use super::*;

// ---- C4-4: one bump path, acknowledged delivery ----

/// One console with a live control-capable device channel, an admin bearer and a member to
/// revoke. Every bump site starts from a fresh one.
async fn bump_site_console() -> (
    Console,
    String,
    crate::channels::TestChannel,
    HeaderValue,
    PrincipalId,
) {
    let mut console = real_console();
    Arc::get_mut(&mut console.inner)
        .expect("the test owns the console")
        .p3_principals = true;
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let device_id = hex::encode(&key.verifying_key().to_bytes());
    lock(&console.inner.devices)
        .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
        .expect("the test device registers");
    console
        .inner
        .channels
        .admit_for(&device_id, &console.inner.workspace_id());
    console.inner.channels.announce_control_state(&device_id, 1);
    let channel = console.inner.channels.open_for_test(&device_id).await;
    let bearer = session_bearer(&console).await;
    let target = PrincipalId::from_hex(&"cd".repeat(16)).expect("a principal id");
    assert!(
        lock(&console.inner.workspace)
            .join_member(
                crate::workspace::Member {
                    principal: target,
                    role: Role::Member,
                    joined_at_ms: 1_000,
                    label: None,
                },
                &console.inner.data,
            )
            .is_ok(),
        "the member joins"
    );
    (console, device_id, channel, bearer, target)
}

/// Every epoch bump reaches the connected device: the bump and the broadcast are one act.
#[tokio::test]
async fn every_bump_site_broadcasts_the_new_epoch() {
    #[derive(Clone, Copy, Debug)]
    enum Bump {
        DeviceRemoved,
        MemberRoleChanged,
        MemberRemoved,
    }

    for bump in [
        Bump::DeviceRemoved,
        Bump::MemberRoleChanged,
        Bump::MemberRemoved,
    ] {
        let (console, device_id, mut channel, bearer, target) = bump_site_console().await;
        let router = console.router();
        let before = lock(&console.inner.workspace).grant_epoch;
        let request = match bump {
            Bump::DeviceRemoved => Request::builder()
                .method("DELETE")
                .uri(format!("/fleet/{device_id}"))
                .header(header::AUTHORIZATION, bearer.clone())
                .body(Body::empty())
                .expect("a request"),
            Bump::MemberRoleChanged => Request::builder()
                .method("POST")
                .uri(format!("/members/{}/role", target.as_hex()))
                .header(header::AUTHORIZATION, bearer.clone())
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "role": "operator" }).to_string()))
                .expect("a request"),
            Bump::MemberRemoved => Request::builder()
                .method("POST")
                .uri(format!("/members/{}/remove", target.as_hex()))
                .header(header::AUTHORIZATION, bearer.clone())
                .body(Body::empty())
                .expect("a request"),
        };
        let response = router.oneshot(request).await.expect("the router answers");
        assert!(
            response.status().is_success(),
            "{bump:?}: {}",
            response.status()
        );

        let frame = tokio::time::timeout(Duration::from_secs(2), channel.next_control_frame())
            .await
            .unwrap_or_else(|_| panic!("{bump:?} wrote no control frame"));
        assert_eq!(
            frame["control"]["grant_epoch"].as_u64(),
            Some(before + 1),
            "{bump:?}: the frame carries the new epoch"
        );
    }
}
