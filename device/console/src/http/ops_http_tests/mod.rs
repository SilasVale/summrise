use super::aggregate_resolution::{device_resolution_refusal, DeviceResolution};
use super::mesh::{join_in_order, readiness_body, Readiness};
use super::ops::{self, capability::Refusal};
use super::*;
use axum::body::Body;
use axum::http::Request;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;

mod audit_denial;
mod bearer_attribution;
mod bump_epoch;
mod frame_relay;
mod frames_queries;
mod grant_verifiability;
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
        #[cfg(unix)]
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let config = Config {
        operator_token_file: token,
        grant_key_file: key,
        subkey: None,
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
