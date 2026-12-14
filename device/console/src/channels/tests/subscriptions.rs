use super::*;

/// Drive the real request producer through socket acceptance, then revoke before any reply.
async fn accept_then_revoke(registry: &ChannelRegistry, open: &mut OpenChannel) -> Value {
    let Some(Outbound::Text {
        id,
        frame,
        accepted,
    }) = open.commands.recv().await
    else {
        panic!("the real request must queue a frame before revocation");
    };
    let frame: Value = serde_json::from_str(&frame).expect("the queued frame is JSON");
    assert_eq!(frame["id"], json!(id));
    assert!(lock(&open.pending).contains_key(&id));
    accepted
        .send(Ok(()))
        .expect("the request is still waiting for socket acceptance");
    registry.disconnect(&device_id());
    assert!(matches!(
        open.commands.recv().await,
        Some(Outbound::Close("the operator revoked this device"))
    ));
    frame
}

#[tokio::test]
async fn revoking_an_accepted_request_is_disconnected() {
    let registry = ChannelRegistry::with_timeouts(Duration::from_secs(2), Duration::from_secs(2));
    let device_id = device_id();
    let mut open = registry.open(&device_id).await;
    let grant = grant();
    let auth = RequestAuth::Grant(&grant, None);
    let request = registry.request_acknowledged(
        &device_id,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "runs.exec", "arguments": { "command": "stub-only" } } }),
        &auth,
        "accepted-request-revoked",
    );
    let (result, frame) = tokio::join!(request, accept_then_revoke(&registry, &mut open));
    assert_eq!(frame["mcp"]["params"]["name"], json!("runs.exec"));
    assert_eq!(result.unwrap_err(), RequestError::Disconnected);
    assert!(lock(&open.pending).is_empty());
    assert!(lock(&registry.in_flight).is_empty());
}

#[tokio::test]
async fn revoking_an_accepted_subscription_is_disconnected_and_cleans_its_sink() {
    let registry = ChannelRegistry::with_timeouts(Duration::from_secs(2), Duration::from_secs(2));
    let device_id = device_id();
    let mut open = registry.open(&device_id).await;
    let grant = grant();
    let auth = RequestAuth::Grant(&grant, None);
    let subscription = registry.subscribe(
            &device_id,
            "session-revoked",
            0,
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "terminal.read", "arguments": { "session": "session-revoked" } } }),
            &auth,
            "accepted-subscription-revoked",
        );
    let (result, frame) = tokio::join!(subscription, accept_then_revoke(&registry, &mut open));
    assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
    assert_eq!(result.err().unwrap(), RequestError::Disconnected);
    assert!(lock(&registry.state.streams).is_empty());
    assert!(lock(&open.pending).is_empty());
    assert!(lock(&registry.in_flight).is_empty());
}

/// A fake device under workspace A, a principal from B: no store serves B, and no frame
/// reaches the device on B's behalf. The same calls from A still work in the same test.
#[tokio::test]
async fn a_b_session_cannot_subscribe_to_as_stream_or_read_its_events() {
    use crate::audit::{Audit, AuditDenied};
    use crate::captures::Captures;
    use crate::workspace::{Workspace, WS_AUDIT_DENIED, WS_STREAM_DENIED};
    // A 1×1 PNG, the same evidence the captures module stores byte for byte.
    const ONE_PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";

    let a = Workspace::fixture(1);
    let b = Workspace::fixture(2);
    let device = device_id();

    let registry = ChannelRegistry::with_timeouts(Duration::from_secs(2), Duration::from_secs(2));
    let mut open = registry.open(&device).await;
    registry.admit_for(&device, &a.id);

    let dir = std::env::temp_dir().join(format!("summrise-t6-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let audit = Audit::new(&dir, crate::audit::AUDIT_MAX_BYTES);
    audit.admit_for(&device, &a.id);
    audit.publish(json!({
        "device_event": { "device": device, "event": { "seq": 7 } }
    }));

    let captures = Captures::new();
    let shot = captures
        .remember_for(&device, ONE_PIXEL, &a.id)
        .expect("a real PNG is evidence");

    // B is refused by every store, with no content and no frame bytes.
    assert!(
        captures.get_for(&device, &shot, &b.id).is_none(),
        "B must get no capture bytes"
    );
    assert_eq!(
        audit.events_after_for(&device, 0, &b.id),
        Err(AuditDenied::WorkspaceDenied(WS_AUDIT_DENIED))
    );
    let grant = grant();
    let auth = RequestAuth::Grant(&grant, None);
    let denied = registry
            .subscribe_for(
                &device,
                "session-b",
                0,
                json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": "terminal.read", "arguments": { "session": "session-b" } } }),
                &auth,
                "b-stream-denied",
                &b.id,
            )
            .await;
    assert_eq!(
        denied.err(),
        Some(StreamDenied::WorkspaceDenied(WS_STREAM_DENIED))
    );
    assert!(
        open.commands.try_recv().is_err(),
        "a refused subscription must write no frame bytes"
    );
    assert!(lock(&registry.in_flight).is_empty());
    assert!(lock(&registry.state.streams).is_empty());

    // The same calls from A succeed, without reclassifying B's refusal.
    assert!(captures.get_for(&device, &shot, &a.id).is_some());
    assert_eq!(audit.events_after_for(&device, 0, &a.id).unwrap().len(), 1);
    let subscription = registry.subscribe_for(
        &device,
        "session-a",
        0,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "terminal.read", "arguments": { "session": "session-a" } } }),
        &auth,
        "a-stream",
        &a.id,
    );
    let (result, frame) = tokio::join!(subscription, accept_then_revoke(&registry, &mut open));
    assert_eq!(frame["mcp"]["params"]["name"], json!("terminal.read"));
    // The revoke helper accepts the frame and then disconnects, exactly as it does for the
    // pre-existing subscribe test: A's frame reached the device, B's never did.
    assert_eq!(
        result.err(),
        Some(StreamDenied::Request(RequestError::Disconnected))
    );
    let _ = std::fs::remove_dir_all(&dir);
}
