//! The API-token surface at the HTTP edge, driven through the public console.
//!
// ── the API-token surface at the HTTP edge ────────────────────────────────────────────────────────
//
// The ownership unit tests live beside the crate-private store (`src/tokens.rs`). This one drives
// the public console instead: a pre-change `tokens.json` is adopted at load, and the adopted token
// is still a live credential at the kept `/mcp/:id` door. The owner id the console now writes to
// disk never appears in an answer. (The token *list* route moved to `summrise-control` in C3b; the
// "no workspace id in the list" assertion is the control crate's list test now.)

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use summrise_console::{Config, Console, OpsPolicy};
use tower::ServiceExt;

const OPERATOR_TOKEN: [u8; 32] = [0x31; 32];
const GRANT_SEED: [u8; 32] = [0x32; 32];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "summrise-console-tokens-{}-{unique}-{label}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the test directory is creatable");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_private(path: &Path, body: String) {
    fs::write(path, body).expect("the fixture is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .expect("the fixture is private");
    }
}

async fn send(app: Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = app.oneshot(request).await.expect("the router answers");
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .expect("the body is readable");
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("the body is JSON")
    };
    (status, value)
}

#[tokio::test]
async fn an_adopted_token_still_opens_the_kept_mcp_door_without_naming_a_workspace() {
    use ed25519_dalek::SigningKey;
    use sha2::Digest;
    use sha2::Sha256;

    let dir = TempDir::new("owner-http");
    let operator = dir.join("operator.token");
    write_private(&operator, format!("{}\n", hex(&OPERATOR_TOKEN)));
    let grant = dir.join("grant.key");
    write_private(&grant, format!("{}\n", hex(&GRANT_SEED)));
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let key = SigningKey::from_bytes(&[0x33; 32]);
    let public = hex(key.verifying_key().as_bytes());
    let plaintext = format!("srm_{}", "ab".repeat(32));
    let hash = hex(&Sha256::digest(plaintext.as_bytes()));
    // The file a pre-ownership build wrote: no owner field, one valid legacy token record.
    let path = data.join("tokens.json");
    write_private(
        &path,
        json!([{
            "id": "aa".repeat(32),
            "name": "legacy-machine",
            "device_id": public,
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": hash,
        }])
        .to_string(),
    );

    let config = Config {
        operator_token_file: operator,
        grant_key_file: grant,
        subkey: None,
        data: data.clone(),
        bind: std::net::Ipv4Addr::LOCALHOST.into(),
        port: 0,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        entry_listener: false,
        access: None,
        trusted_proxy: None,
        ops_policy: OpsPolicy::default(),
        mesh_broker: None,
        mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
        ops_frame_upstream: None,
        ops_device_token_file: None,
        ops_frame_device: None,
    };
    let console = Console::load(&config).expect("a legacy token file starts the console");
    let device_id =
        summrise_console::testing::seed_device(&console, &public, None, &[0x44; 32], 1_000_000)
            .await
            .expect("the device the legacy token names exists");
    assert_eq!(device_id, public);

    let stored: Value = serde_json::from_slice(
        &fs::read(data.join("workspace.json")).expect("the workspace id is persisted"),
    )
    .expect("the workspace file is JSON");
    let id = stored["id"]
        .as_str()
        .expect("a persisted workspace id")
        .to_owned();

    let (status, body) = send(
        console.router(),
        Request::builder()
            .method("POST")
            .uri(format!("/mcp/{device_id}"))
            .header(header::AUTHORIZATION, format!("Bearer {plaintext}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(Body::from(
                json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string(),
            ))
            .expect("the token door request builds"),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the adopted token passed the door and its ping was answered: {body}"
    );
    assert_eq!(body["result"], json!({}), "{body}");
    assert!(
        !body.to_string().contains(&id),
        "an answer never names the workspace id: {body}"
    );

    let on_disk = fs::read_to_string(&path).expect("the rewritten file is readable");
    assert!(
        on_disk.contains(&format!("\"owner_hex\":\"{id}\"")),
        "adoption persisted the local owner on disk: {on_disk}"
    );
    assert!(
        on_disk.contains(&hash),
        "the token's hash is kept: {on_disk}"
    );
    assert!(
        !on_disk.contains("\"workspace\""),
        "the record carries no workspace field, only the owner hex: {on_disk}"
    );
    assert!(
        !data.join("tokens.json.bak").exists(),
        "adoption created no recovery copy of an ownerless list"
    );
}
