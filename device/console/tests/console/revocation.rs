//! device revocation at the kept aggregate MCP door.
//!
//! When C3b removed the console control routes, device removal, re-enrollment and the peer-resolve
//! door moved to the control role; those tests are in the crate-lane handoff. One revocation
//! assertion still belongs to the console here: the aggregate MCP door (`/mcp/all`, S4-owned)
//! must not become a revocation bypass.

use crate::common::{
    aggregate_call, aggregate_token_for, audit_lines, denial_lines, hex, send, signing_key, Fixture,
};
use axum::http::StatusCode;
use ed25519_dalek::Signer;
use ed25519_dalek::SigningKey;
use serde_json::json;
use serde_json::Value;
use std::fs;

/// Seed a signed snapshot naming `peers` into the fixture's data directory and reload the
/// console over it: after the reload the snapshot is the console's own loaded fact, while the
/// registrations and tokens written before the reload are still on disk.
pub(crate) fn seed_revoked_snapshot(fixture: &mut Fixture, peers: &[String]) {
    let stored: Value = serde_json::from_slice(
        &fs::read(fixture.config.data.join("workspace.json")).expect("the workspace file"),
    )
    .expect("the workspace is JSON");
    let workspace = stored["id"].as_str().expect("the workspace id").to_owned();
    let key = SigningKey::from_bytes(&crate::common::GRANT_SEED);
    let mut snapshot = summrise_protocol::revocations::PeerRevocationsV1::new(
        &workspace,
        1,
        fixture.now_ms(),
        peers.to_vec(),
        &"00".repeat(64),
    )
    .expect("a valid revocation body");
    snapshot.signature = hex(&key.sign(snapshot.canonical_message().as_bytes()).to_bytes());
    fs::write(
        fixture.config.data.join("peer-revocations.json"),
        serde_json::to_string(&snapshot).expect("the snapshot serializes"),
    )
    .expect("the snapshot is seeded");
    fixture.console = fixture.restart();
}

/// Any audit or denial row reporting a `revoked_peer` refusal.
fn revoked_refusal_rows(fixture: &Fixture) -> Vec<Value> {
    audit_lines(fixture)
        .into_iter()
        .chain(denial_lines(fixture))
        .filter(|line| line["detail"] == json!("revoked_peer"))
        .collect()
}

/// **THE LEGACY AGGREGATE DOOR IS NOT A REVOCATION BYPASS.** A revoked peer named through an
/// aggregate token's legacy resolution gets the unknown-device wire answer, one denial row
/// saying `revoked_peer`, and no forwarded call.
#[tokio::test]
async fn a_revoked_peer_is_unknown_at_the_legacy_aggregate_door() {
    let mut fixture = Fixture::new("revoked-aggregate-door");
    let session = fixture.authenticate().await;
    let (victim, _) = fixture.register(&signing_key(0xa1)).await;
    let (_other, _other_token) = fixture.register(&signing_key(0xa2)).await;
    let (token_id, token) = aggregate_token_for(
        &fixture,
        &session,
        std::slice::from_ref(&victim),
        &["files.read"],
    )
    .await;

    seed_revoked_snapshot(&mut fixture, std::slice::from_ref(&victim));
    let (status, body) = send(fixture.app(), aggregate_call(&token, 21, &victim)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let message = body["error"]["message"].as_str().expect("a reason");
    assert!(
        message.contains("unknown device"),
        "the wire answer is the unknown-device one, never a revocation oracle: {message}"
    );
    let rows = revoked_refusal_rows(&fixture);
    assert!(
        rows.iter()
            .any(|line| line["device_id"] == json!(victim) && line["token_id"] == json!(token_id)),
        "one denial row says revoked_peer for the named machine: {rows:?}"
    );
    assert!(
        !audit_lines(&fixture)
            .iter()
            .any(|line| line["kind"] == json!("mcp")),
        "no call was forwarded to the revoked peer"
    );
}
