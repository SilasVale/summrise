use super::aggregate_resolution::{device_resolution_refusal, DeviceResolution};
use super::mesh::{join_in_order, readiness_body, Readiness};
use super::ops::{self, capability::Refusal};
use super::*;
use axum::body::Body;
use axum::http::Request;
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;

mod audit_denial;
mod bearer_attribution;
mod frame_relay;
mod frames_queries;
mod mesh_records;
mod mesh_state;
mod next_hint;
mod panel_door;
mod route_table;
mod wire_errors;

fn test_device_id() -> String {
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    crate::hex::encode(&key.verifying_key().to_bytes())
}

/// A real console loaded from a throwaway data dir — no network, no edge, no env flag.
pub(super) fn real_console() -> Console {
    real_console_with_frames(None)
}

/// The same console, with a frame upstream (and a grant-mode credential) configured, so the
/// pre-upgrade frame checks are reachable.
fn real_console_with_frames(upstream: Option<&str>) -> Console {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("m0-t4-router-{unique}"));
    std::fs::create_dir_all(&dir).unwrap();
    let token = dir.join("operator.token");
    let key = dir.join("grant.key");
    for (path, secret) in [(&token, "11".repeat(32)), (&key, "22".repeat(32))] {
        std::fs::write(path, secret).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config = Config {
        operator_token_file: token,
        grant_key_file: key,
        data: dir.clone(),
        bind: "127.0.0.1".parse().unwrap(),
        port: 0,
        access: None,
        trusted_proxy: None,
        ops_policy: OpsPolicy::default(),
        mesh_broker: None,
        mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
        ops_frame_upstream: upstream.map(str::to_owned),
        ops_device_token_file: None,
        ops_frame_device: upstream.map(|_| "ab".repeat(32)),
        version: "m0-t4-test".to_owned(),
        entry_listener: false,
    };
    Console::load_with_clock(&config, || 1_000).unwrap()
}

/// A real, live operator session is the credential. A client-supplied capability header is
/// never enough to authenticate an ops request.
async fn session_bearer(console: &Console) -> HeaderValue {
    let (_session, token) = new_session(
        &console.inner,
        "token",
        &console.inner.workspace_id(),
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
}

/// The same bearer for a chosen role and workspace: the admin guard is a role AND a
/// workspace check, so a test must be able to present each half.
async fn session_bearer_as(console: &Console, role: Role, workspace: WorkspaceId) -> HeaderValue {
    let (_session, token) = new_session(
        &console.inner,
        "token",
        &workspace,
        role,
        PrincipalId::OWNER,
    )
    .await;
    HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
}

/// One of the console's records, oldest first: the read the integration tests make of
/// `audit.db`, available here because the record crate is a regular dependency.
fn record_lines(console: &Console, stem: &str) -> Vec<Value> {
    let path = console.inner.data.join(format!("{stem}.db"));
    if !path.exists() {
        return Vec::new();
    }
    let record =
        summrise_record::Record::open_file(&path, u64::MAX).expect("the console record opens");
    record
        .read_from(0)
        .expect("the record is readable")
        .iter()
        .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
        .collect()
}

/// One MCP request, with the peer address axum's connect-info service would insert.
fn mcp_request(uri: &str, authorization: Option<&str>, peer: Option<SocketAddr>) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("accept", "application/json");
    if let Some(value) = authorization {
        builder = builder.header("authorization", value);
    }
    let mut request = builder
        .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
        .expect("the request builds");
    if let Some(peer) = peer {
        request.extensions_mut().insert(ConnectInfo(peer));
    }
    request
}

/// The peer address a test request comes from.
fn peer() -> SocketAddr {
    SocketAddr::from(([203, 0, 113, 7], 40_000))
}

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
