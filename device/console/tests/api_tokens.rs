//! The API-token surface at load: adopted legacy records get the local owner and stay private.
//
// The ownership unit tests live beside the crate-private store (`src/tokens.rs`). This one drives
// the public console load: a pre-ownership `tokens.json` is adopted at load, its owner is the
// persisted workspace id, the token hash is kept and no workspace field or recovery copy appears.
// The token *list* route and the `/mcp*` doors moved away from the console (C3b/S4), so the
// adopted credential's door check is the hub entry's (`device/device/tests/mcp_hub.rs`); the
// token adoption itself is still this crate's.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use summrise_console::{Config, Console};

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
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unique = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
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

#[tokio::test]
async fn an_adopted_token_is_persisted_with_its_owner_and_no_workspace() {
    use sha2::Digest;
    use sha2::Sha256;

    let dir = TempDir::new("owner-load");
    let operator = dir.join("operator.token");
    write_private(&operator, format!("{}\n", hex(&OPERATOR_TOKEN)));
    let grant = dir.join("grant.key");
    write_private(&grant, format!("{}\n", hex(&GRANT_SEED)));
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let key = ed25519_dalek::SigningKey::from_bytes(&[0x33; 32]);
    let public = hex(key.verifying_key().as_bytes());
    let plaintext = format!("srm_{}", "ab".repeat(32));
    let hash = hex(&Sha256::digest(plaintext.as_bytes()));
    // The file a pre-ownership build wrote: no owner field, one valid legacy token record.
    let path = data.join("tokens.json");
    write_private(
        &path,
        serde_json::json!([{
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
        mesh_broker: None,
        mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
    };
    let _console = Console::load(&config).expect("a legacy token file starts the console");

    let stored: Value = serde_json::from_slice(
        &fs::read(data.join("workspace.json")).expect("the workspace id is persisted"),
    )
    .expect("the workspace file is JSON");
    let id = stored["id"]
        .as_str()
        .expect("a persisted workspace id")
        .to_owned();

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
