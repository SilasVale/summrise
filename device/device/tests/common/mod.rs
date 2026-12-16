//! Shared O23 fixture for the S4 hub-origin proof, the O18 page bridge proof, the S4b journal
//! fan-out proof (`journal_fanout.rs`, T5) and the no-console two-device fixture.
//!
//! Two real `summrise-device` processes (a hub and a target node) joined through an in-process
//! mesh broker on loopback, with the hub's control store seeded through `summrise_control`'s
//! public types: role file, epoch-1 subkey custody, hub/node/ghost devices, fleet/device/expired/
//! stale/member tokens, and one presented grant. No console process or console channel is used:
//! the hub entry is driven over plain loopback HTTP. Node B boots its workspace pin from a seeded
//! enrollment credential (the M5 pin source); its console URL is a dead loopback port and no
//! channel is ever opened, because a node without a pinned workspace refuses every principal.
//!
//! **Node B's pin is data-only fixture setup.** The enrollment credential in
//! `<node data>/console-token.json` and the dead loopback URL in `console.json` are just the two
//! files M5's boot reads; no console process or channel is started, and no production path is
//! altered. M5 D8 makes a persisted `workspace-pin.json` floor-only (no credential pin body) until
//! a later boot source exists, so the real restart path must still be covered by a dedicated test
//! once that pin source lands. This fixture deliberately keeps the enrollment credential as
//! test data rather than adding a production hack; see the S4/O18 report addendum for the handoff.
//!
//! ## Build-time root pin
//!
//! The hub opens its control store against `SUMMRISE_CONSOLE_GRANT_KEY` embedded at build time,
//! and both real processes only arm the mesh when that pin is present. This fixture's root seed is
//! [`ROOT_SEED`] (`[0x31; 32]`), whose public key is
//! `48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd`.
//!
//! Build and run the test with the pin exported:
//!
//! ```text
//! export SUMMRISE_CONSOLE_GRANT_KEY=48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd
//! cargo test --offline --manifest-path device/Cargo.toml -p summrise-device --test mcp_hub
//! ```
//!
//! If the binary was cached from a build without the pin (Cargo normally tracks `option_env!`,
//! but a stale target can survive), rebuild it:
//!
//! ```text
//! touch device/device/src/console.rs
//! cargo test --offline --manifest-path device/Cargo.toml -p summrise-device --test mcp_hub
//! ```
//!
//! [`Fixture::start`] scans the binary for the root public key and fails with that instruction when
//! the built pin does not match, so the fixture never silently tests an unpinned binary.
//!
//! ## Reuse seam for the T5 `journal_fanout` fixture (C5c-6)
//!
//! `tests/journal_fanout.rs` includes this module with `mod common;` and drives the real-process
//! J-read matrix and the no-console two-device proof. [`Fixture`] owns the seed/start/HTTP
//! helpers; [`Fixture::sign_in_with_login_code`] runs the real `--login-link` one-shot, redeems
//! the code through the entry's `/next` and returns the two cookies (never a test-only bypass or
//! a hand-minted cookie), and [`Fixture::stop_node`] stops node B while keeping the hub, broker
//! and relay alive. [`read_events`], [`ingress_rows`], [`begin_for_trace`], [`end_for_id`] and
//! [`assert_target_pair`] read `<data>/events.jsonl` and join the ingress row to the target audit
//! pair on the 32-hex trace.
//!
//! The in-process production read adapters and the R2 ownership-only contrast are also proven in
//! `entry::reads::tests`; the real-process fixture repeats the contrast through the public
//! `POST /workspace/policy` route when it can, and the in-process test stays the authority for
//! the policy-refused-dial cases that need injected presence.

#![allow(dead_code)]

/// The M5 real-process epoch-rotation drill fixture (hub + one/two nodes, real ceremony CLI).
pub mod drill;

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer, SigningKey};
use reqwest::header::HeaderMap;
use reqwest::StatusCode;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use summrise_control::config::{ControlConfig, SubkeyConfig};
use summrise_control::role::{ControlRole, OpenMode};
use summrise_control::store::devices::Device as ControlDevice;
use summrise_control::store::tokens::{Draft, TokenScope};
use summrise_control::store::workspace::Role as ControlRoleKind;
use summrise_core::grant::GrantEnvelope;
use summrise_mesh::broker::Broker;
use summrise_mesh::relay::RelayServer;
use summrise_protocol::{
    canonical_json, sign_subkey, AssertionEnvelope, Audience, HolderProof, Policy,
    PrincipalAssertion, PrincipalCredential, ProofEnvelope, Role as ProtocolRole, ServiceName,
    SubkeyCertificate, ASSERTION_VERSION, PROOF_VERSION,
};

/// Fixture workspace root seed. Its public key (`48075a…15dd`) is the build-time
/// `SUMMRISE_CONSOLE_GRANT_KEY` the hub and node binaries must be built with.
pub const ROOT_SEED: [u8; 32] = [0x31; 32];
/// Fixture root public key, lowercase hex: the `SUMMRISE_CONSOLE_GRANT_KEY` value.
pub const ROOT_PUBLIC_HEX: &str =
    "48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd";
/// Epoch-1 subkey seed; its certificate is signed by the fixture root.
pub const SUBKEY_SEED: [u8; 32] = [0x32; 32];
/// Hub node identity seed (the hub device row and the hub's mesh peer id).
pub const HUB_SEED: [u8; 32] = [0x33; 32];
/// Target node B identity seed.
pub const NODE_SEED: [u8; 32] = [0x34; 32];
/// A valid key that is registered only long enough to mint its token, then removed: the ghost
/// device's token exists, its device row does not.
pub const GHOST_SEED: [u8; 32] = [0x45; 32];
/// The holder key of the fixture's `/mcp` principal credentials.
pub const HOLDER_SEED: [u8; 32] = [0x46; 32];
/// The page-holder key of the fixture's O18 page-door credentials.
pub const PAGE_HOLDER_SEED: [u8; 32] = [0x47; 32];

/// How long each child process may take to answer health.
pub const START_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a call's ingress row or target pair may take to appear.
pub const EVENT_TIMEOUT: Duration = Duration::from_secs(5);
/// The tool set every fixture token carries: an exempt read (`state.get`) for the calls and
/// `files.read` to prove `/mcp/:device`'s tools/list filtering.
pub const TOOLS: [&str; 2] = ["state.get", "files.read"];
/// The non-MCP install token files (the fixture never calls the local MCP door).
const NODE_INSTALL_TOKEN: [u8; 32] = [0x61; 32];
const HUB_INSTALL_TOKEN: [u8; 32] = [0x62; 32];

static NEXT: AtomicU32 = AtomicU32::new(0);

/// Lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The public key hex of a fixture seed.
pub fn public_hex(seed: &[u8; 32]) -> String {
    let key = SigningKey::from_bytes(seed);
    hex(key.verifying_key().as_bytes())
}

/// The current wall clock in Unix milliseconds (the real processes use the wall clock).
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// A uniquely named directory under the system temp directory, removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(label: &str) -> TempDir {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "summrise-mcp-hub-{}-{nanos}-{}-{label}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("the fixture directory is creatable");
        TempDir(path)
    }

    pub fn join(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Write a file the device's private-file checks accept (0600 on Unix).
fn write_private(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("the fixture parent directory is creatable");
    }
    fs::write(path, text).expect("the fixture file is written");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    }
}

/// One free loopback port for a fixture listener (the port is released before the child binds).
fn free_port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .expect("bind a loopback port")
        .local_addr()
        .expect("the port is known")
        .port()
}

/// A free loopback port distinct from every port already chosen for this fixture.
///
/// `free_port` releases its listener before returning, so two calls can hand out the same port;
/// the fixture's three listeners (entry, hub local, node local) must never collide.
fn distinct_free_port(exclude: &[u16]) -> u16 {
    for _ in 0..64 {
        let port = free_port();
        if !exclude.contains(&port) {
            return port;
        }
    }
    panic!("no loopback port distinct from {exclude:?} was available");
}

/// A response captured by [`Fixture::post_raw`] / [`Fixture::mcp`].
pub struct HttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The numeric HTTP status.
    pub fn status(&self) -> u16 {
        self.status.as_u16()
    }

    /// The body parsed as JSON, or `Value::Null` when it is not JSON.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The body as UTF-8 text (lossy).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// One response header as a string, if present.
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    }
}

/// A page assertion the entry's control role minted for a signed-in browser session, and the
/// page-door credential built around it for one `/mcp` wrapper.
pub struct PageMint {
    /// The minted assertion (`allow_destructive` is the session-derived consent).
    pub assertion: AssertionEnvelope,
    /// The `x-summrise-subkey` certificate that signed the assertion.
    pub subkey: SubkeyCertificate,
    /// The `x-summrise-principal-credential` header value for the wrapper.
    pub header: String,
}

/// One signed-in browser from the real one-time login-code flow (`--login-link` → `/next`).
///
/// The raw cookies live only in [`SignedIn::cookie`] (a `Cookie` request-header value); the
/// `Debug` impl redacts them so a failed assertion or log line never prints a credential.
pub struct SignedIn {
    /// The `Cookie` header value carrying `summrise_entry` and `summrise_entry_refresh`.
    pub cookie: String,
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SignedIn")
            .field("cookie", &"<redacted>")
            .finish()
    }
}

impl SignedIn {
    /// The `summrise_entry` assertion cookie value (for the cookie-tamper cases).
    pub fn assertion_cookie(&self) -> &str {
        cookie_value_in_header(&self.cookie, "summrise_entry")
    }

    /// The `summrise_entry_refresh` refresh cookie value.
    pub fn refresh_cookie(&self) -> &str {
        cookie_value_in_header(&self.cookie, "summrise_entry_refresh")
    }
}

/// Read one named value out of a `name=value; name=value` cookie header.
fn cookie_value_in_header<'a>(header: &'a str, name: &str) -> &'a str {
    let prefix = format!("{name}=");
    header
        .split(';')
        .map(str::trim)
        .find_map(|pair| pair.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("the cookie header carries {name}"))
}

/// Extract one named cookie value from raw `Set-Cookie` header values.
fn set_cookie_value(set_cookies: &[String], name: &str) -> String {
    let prefix = format!("{name}=");
    set_cookies
        .iter()
        .find_map(|raw| {
            raw.split(';')
                .next()
                .and_then(|pair| pair.trim().strip_prefix(&prefix))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| panic!("the sign-in sets the {name} cookie"))
}

/// Assert the attributes every entry cookie carries: host-only, HttpOnly, Secure, Lax, Path=/.
fn assert_entry_cookie_attributes(raw: &str, name: &str) {
    assert!(
        raw.starts_with(&format!("{name}=")),
        "a Set-Cookie for {name} names the cookie"
    );
    for attribute in [
        "; Path=/",
        "; HttpOnly",
        "; Secure",
        "; SameSite=Lax",
        "; Max-Age=",
    ] {
        assert!(
            raw.contains(attribute),
            "the {name} cookie carries {attribute}"
        );
    }
    assert!(
        !raw.contains("Domain"),
        "the {name} cookie is host-only (no Domain)"
    );
}

/// The two refined processes and all seeded facts one O23 test drives.
pub struct Fixture {
    dir: TempDir,
    client: reqwest::Client,
    broker_url: String,
    broker_task: tokio::task::JoinHandle<()>,
    relay_task: tokio::task::JoinHandle<()>,
    hub_child: Child,
    node_child: Child,
    node_stopped: bool,
    hub_logs: PathBuf,
    node_logs: PathBuf,
    hub_data: PathBuf,
    node_data: PathBuf,
    /// Hub entry origin (e.g. `http://127.0.0.1:41234`).
    pub hub_entry_url: String,
    /// Hub local API origin.
    pub hub_local_url: String,
    /// Node local API origin.
    pub node_url: String,
    /// The 32-hex workspace id.
    pub workspace_hex: String,
    /// Hub device wire id and mesh peer id (the same key).
    pub hub_id: String,
    /// Node B device wire id and mesh peer id (the same key).
    pub node_id: String,
    /// The registered-then-removed ghost device id.
    pub ghost_id: String,
    /// The fixture root public key, lowercase hex.
    pub root_pub_hex: String,
    /// Fleet token over B and the hub (`Devices([node, hub])`).
    pub fleet_token: String,
    /// Fleet token over B only (`Devices([node])`): the hub is registered but out of scope.
    pub fleet_b_only: String,
    /// The hub's typed operator token at `<hub data>/secrets/operator.token` (the C5c-1 canonical
    /// `control.operator_token_file`): signs a browser in at `POST /auth` (the page's own real
    /// session path).
    pub operator_token: String,
    /// Device token for node B (`Device(node)`), tools `files.read`/`runs.exec`.
    pub node_token: String,
    /// Device token for the hub device (`Device(hub)`), tools `files.read`.
    pub hub_token: String,
    /// Device token for the ghost device, whose registry row was removed.
    pub ghost_token: String,
    /// A device token for node B whose `expires_at_ms` was rewritten into the past.
    pub expired_token: String,
    /// A device token for node B minted at epoch 0 (below the workspace epoch 1).
    pub stale_token: String,
    /// A device token for node B with role `member`.
    pub member_token: String,
    /// A well-shaped bearer that was never minted.
    pub unknown_token: String,
    /// Hex-encoded `GrantEnvelope` for node B, tools `files.read`/`runs.exec`.
    pub grant_bearer: String,
    /// The same grant with a corrupted signature (`invalid_grant_signature`).
    pub grant_bad_signature: String,
}

impl Fixture {
    /// Seed the store, start the broker + hub + node, and wait until both are serving on the mesh.
    pub async fn start() -> Fixture {
        assert_binary_pin();

        let dir = TempDir::new("o23");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .build()
            .expect("the HTTP client builds");
        let (broker_url, broker_task) = start_broker(&dir).await;
        wait_for_broker_health(&client, &broker_url).await;
        let (relay_addr, relay_task) = start_relay().await;

        let hub_data = dir.join("hub/data");
        let hub_install = dir.join("hub/install");
        let node_data = dir.join("node/data");
        let node_install = dir.join("node/install");
        let hub_logs = dir.join("logs/hub");
        let node_logs = dir.join("logs/node");
        for path in [
            &hub_data,
            &hub_install,
            &node_data,
            &node_install,
            &hub_logs,
            &node_logs,
        ] {
            fs::create_dir_all(path).expect("the fixture directory is creatable");
        }
        fs::create_dir_all(hub_data.join("workspace")).expect("the hub workspace");
        fs::create_dir_all(node_data.join("workspace")).expect("the node workspace");
        write_private(
            &hub_data.join("token"),
            &format!("{}\n", hex(&HUB_INSTALL_TOKEN)),
        );
        write_private(
            &node_data.join("token"),
            &format!("{}\n", hex(&NODE_INSTALL_TOKEN)),
        );

        let now = now_ms();
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let subkey = SigningKey::from_bytes(&SUBKEY_SEED);
        let root_pub_hex = hex(root.verifying_key().as_bytes());
        assert_eq!(
            root_pub_hex, ROOT_PUBLIC_HEX,
            "the fixture root public key moved"
        );
        let hub_id = public_hex(&HUB_SEED);
        let node_id = public_hex(&NODE_SEED);
        let ghost_id = public_hex(&GHOST_SEED);

        // Custody: identity, epoch-1 subkey seed and root-signed certificate.
        write_private(
            &hub_data.join("identity.key"),
            &format!("{}\n", hex(&HUB_SEED)),
        );
        write_private(
            &node_data.join("identity.key"),
            &format!("{}\n", hex(&NODE_SEED)),
        );
        write_private(
            &hub_data.join("control/subkey.seed"),
            &format!("{}\n", hex(&SUBKEY_SEED)),
        );
        let certificate = sign_subkey(&root, 1, &subkey.verifying_key(), now - 1_000);
        write_private(
            &hub_data.join("control/subkey.cert.json"),
            &serde_json::to_string(&certificate.to_value()).expect("the certificate serializes"),
        );

        let entry_port = free_port();
        let entry_addr = format!("127.0.0.1:{entry_port}");
        let operator_token = "6b".repeat(32);
        write_private(
            &hub_data.join("secrets/operator.token"),
            &format!("{operator_token}\n"),
        );
        write_private(
            &hub_data.join("role.json"),
            &serde_json::to_string(&json!({
                "role": "hub",
                "entry": {
                    "bind": entry_addr,
                    "allowed_hosts": ["localhost", "127.0.0.1"],
                },
                "control": {
                    "store_dir": "control",
                    "subkey_key_file": "control/subkey.seed",
                    "subkey_certificate_file": "control/subkey.cert.json",
                    "operator_token_file": "secrets/operator.token",
                    "min_epoch": 1,
                },
            }))
            .expect("the role file serializes"),
        );

        // Seed through the same public control role the hub opens. `OpenMode::Open` on a fresh
        // store binds the workspace to this hub and self-enrolls its device row.
        let (workspace_hex, expired_id, tokens, grant_bearer, grant_bad_signature) = {
            let subkey_config = SubkeyConfig {
                key_file: hub_data.join("control/subkey.seed"),
                certificate_file: hub_data.join("control/subkey.cert.json"),
                min_epoch: 1,
            };
            let mut config = ControlConfig::for_store(&hub_data, subkey_config);
            config.control_dir = hub_data.join("control");
            let role = ControlRole::open(
                &config.control_dir,
                &config,
                &hub_id,
                &root.verifying_key(),
                OpenMode::Open,
                now,
            )
            .unwrap_or_else(|error| {
                panic!("the O23 fixture cannot open the control store: {error}")
            });
            let workspace = role.workspace_id();
            let workspace_hex = workspace.as_hex();

            // Seed both nodes' persisted workspace pins (the M5 boot pin): the target admission
            // pass verifies a forwarded principal assertion against this pin. Each pin file is
            // signed by that node's own identity, as `boot_pin` writes it.
            write_workspace_pin(&hub_data, &HUB_SEED, &workspace_hex, 1, now);
            write_workspace_pin(&node_data, &NODE_SEED, &workspace_hex, 1, now);

            // Devices: node B and the ghost. The hub's own row was registered by `open`.
            let mut devices = role.devices.lock().expect("the device registry");
            for (id, name) in [(&node_id, "node-b"), (&ghost_id, "ghost")] {
                devices
                    .register_for(
                        ControlDevice {
                            id: id.clone(),
                            public_key: id.clone(),
                            name: Some(name.to_owned()),
                            registered_at_ms: now,
                            last_seen_ms: now,
                            last_version: Some("fixture".to_owned()),
                            owner: workspace,
                        },
                        &workspace,
                    )
                    .expect("a fixture device registers");
            }

            let mut tokens = role.tokens.lock().expect("the token store");
            let mut mint = |name: &str,
                            scope: TokenScope,
                            tools: &[&str],
                            grant_epoch: Option<u64>,
                            role_kind: Option<ControlRoleKind>,
                            expires_in_s: Option<u64>|
             -> (String, String) {
                let draft = Draft {
                    name: name.to_owned(),
                    scope,
                    tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
                    advertised_tools: BTreeSet::new(),
                    allow_destructive: false,
                    expires_in_s,
                    grant_epoch,
                    role: role_kind,
                };
                let (meta, secret) = tokens
                    .create_for(
                        draft,
                        |id| devices.get_for(id, &workspace).is_some(),
                        now,
                        &workspace,
                    )
                    .unwrap_or_else(|error| {
                        panic!("fixture token {name} cannot be minted: {error:?}")
                    });
                (meta.id, secret)
            };

            let operator = Some(ControlRoleKind::Operator);
            let epoch = Some(1);
            let node_scope = || TokenScope::Device(node_id.clone());
            let (_, fleet_token) = mint(
                "fleet-all",
                TokenScope::Devices(vec![node_id.clone(), hub_id.clone()]),
                &TOOLS,
                epoch,
                operator,
                None,
            );
            let (_, fleet_b_only) = mint(
                "fleet-b",
                TokenScope::Devices(vec![node_id.clone()]),
                &TOOLS,
                epoch,
                operator,
                None,
            );
            let (_, node_token) = mint(
                "device-b",
                TokenScope::Device(node_id.clone()),
                &TOOLS,
                epoch,
                operator,
                None,
            );
            let (_, hub_token) = mint(
                "device-hub",
                TokenScope::Device(hub_id.clone()),
                &TOOLS,
                epoch,
                operator,
                None,
            );
            let (_, ghost_token) = mint(
                "device-ghost",
                TokenScope::Device(ghost_id.clone()),
                &["files.read"][..],
                epoch,
                operator,
                None,
            );
            let (expired_id, expired_token) = mint(
                "device-expired",
                node_scope(),
                &["files.read"][..],
                epoch,
                operator,
                Some(3_600),
            );
            let (_, stale_token) = mint(
                "device-stale",
                node_scope(),
                &["files.read"][..],
                Some(0),
                operator,
                None,
            );
            let (_, member_token) = mint(
                "device-member",
                node_scope(),
                &["files.read"][..],
                epoch,
                Some(ControlRoleKind::Member),
                None,
            );

            // The ghost's token outlives its device row.
            assert!(
                devices
                    .remove_for(&ghost_id, &workspace)
                    .expect("the ghost device is removable"),
                "the ghost device row existed"
            );
            drop(tokens);
            drop(devices);

            // Seed node B's enrollment credential as a node's verified console token file: it
            // is the one supported source of the node's in-memory workspace pin body. No console
            // process or channel exists; the seeded link points at a dead loopback port and the
            // node's channel task never reaches anything.
            let minted = role
                .mint_enrollment(&node_id, &node_id, now)
                .expect("the node enrollment credential mints");
            let token_path = node_data.join("console-token.json");
            let mut token_doc = json!({
                "id": node_id,
                "token": "11".repeat(32),
                "enrollment": serde_json::to_value(&minted.envelope)
                    .expect("the enrollment envelope serializes"),
            });
            if let Some(subkey) = &minted.subkey {
                token_doc["subkey"] =
                    serde_json::to_value(subkey).expect("the subkey certificate serializes");
            }
            write_private(
                &token_path,
                &serde_json::to_string(&token_doc).expect("the node token serializes"),
            );
            write_private(
                &node_data.join("console.json"),
                &serde_json::to_string(&json!({
                    "url": "http://127.0.0.1:9",
                    "token_file": token_path.to_string_lossy(),
                }))
                .expect("the node console seed serializes"),
            );

            // Presented grant for node B under the epoch-1 subkey.
            let signed = role
                .mint_grant(
                    &node_id,
                    TOOLS.iter().map(|t| (*t).to_owned()).collect(),
                    300,
                    false,
                    now,
                )
                .expect("the fixture grant mints");
            let envelope = GrantEnvelope {
                grant: signed.grant.clone(),
                signature: hex(&signed.signature.to_bytes()),
            };
            let grant_bearer = hex(&serde_json::to_vec(&envelope).expect("the grant serializes"));
            let mut tampered = envelope.clone();
            let mut signature = tampered.signature.into_bytes();
            signature[0] = if signature[0] == b'0' { b'1' } else { b'0' };
            tampered.signature = String::from_utf8(signature).expect("hex is ASCII");
            let grant_bad_signature =
                hex(&serde_json::to_vec(&tampered).expect("the tampered grant serializes"));

            (
                workspace_hex,
                expired_id,
                TokenSecrets {
                    fleet_token,
                    fleet_b_only,
                    node_token,
                    hub_token,
                    ghost_token,
                    expired_token,
                    stale_token,
                    member_token,
                },
                grant_bearer,
                grant_bad_signature,
            )
        };
        // `role` drops here, releasing the control lock before the hub process opens it.
        mutate_expired_token(&hub_data.join("control/tokens.json"), &expired_id, now);

        let hub_port = distinct_free_port(&[entry_port]);
        let node_port = distinct_free_port(&[entry_port, hub_port]);
        let mut hub_cmd = command(env!("CARGO_BIN_EXE_summrise-device"));
        hub_cmd
            .arg("--install")
            .arg(&hub_install)
            .arg("--data")
            .arg(&hub_data)
            .arg("--port")
            .arg(hub_port.to_string())
            .arg("--mesh-broker")
            .arg(&broker_url)
            .arg("--mesh-relay")
            .arg(relay_addr.to_string());
        let mut node_cmd = command(env!("CARGO_BIN_EXE_summrise-device"));
        node_cmd
            .arg("--install")
            .arg(&node_install)
            .arg("--data")
            .arg(&node_data)
            .arg("--port")
            .arg(node_port.to_string())
            .arg("--mesh-broker")
            .arg(&broker_url)
            .arg("--mesh-relay")
            .arg(relay_addr.to_string());
        let mut hub_child = spawn_logged(&mut hub_cmd, &hub_logs, "hub");
        node_cmd.env("SUMMRISE_NODE", "1");
        let mut node_child = spawn_logged(&mut node_cmd, &node_logs, "node");

        let hub_entry_url = format!("http://{entry_addr}");
        let hub_local_url = format!("http://127.0.0.1:{hub_port}");
        let node_url = format!("http://127.0.0.1:{node_port}");

        wait_ready(
            "hub entry /health",
            &mut hub_child,
            &client,
            &format!("{hub_entry_url}/health"),
            &hub_logs,
        )
        .await;
        wait_ready(
            "node /api/health",
            &mut node_child,
            &client,
            &format!("{node_url}/api/health"),
            &node_logs,
        )
        .await;
        // The mesh link joins only after the router built the service; wait until the broker holds
        // both peers so the hub's route lookup can find node B and the hub can dial.
        wait_registered(&client, &broker_url, &hub_id, &mut hub_child, &hub_logs).await;
        wait_registered(&client, &broker_url, &node_id, &mut node_child, &node_logs).await;

        Fixture {
            dir,
            client,
            broker_url,
            broker_task,
            relay_task,
            hub_child,
            node_child,
            node_stopped: false,
            hub_logs,
            node_logs,
            hub_data,
            node_data,
            hub_entry_url,
            hub_local_url,
            node_url,
            workspace_hex,
            hub_id,
            node_id,
            ghost_id,
            root_pub_hex,
            fleet_token: tokens.fleet_token,
            fleet_b_only: tokens.fleet_b_only,
            operator_token,
            node_token: tokens.node_token,
            hub_token: tokens.hub_token,
            ghost_token: tokens.ghost_token,
            expired_token: tokens.expired_token,
            stale_token: tokens.stale_token,
            member_token: tokens.member_token,
            unknown_token: format!("srm_{}", "ab".repeat(32)),
            grant_bearer,
            grant_bad_signature,
        }
    }

    /// The fixture's HTTP client.
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// A hub-entry URL for `path`.
    pub fn entry(&self, path: &str) -> String {
        format!("{}{path}", self.hub_entry_url)
    }

    /// The hub data directory (where the hub's `events.jsonl` lives).
    pub fn hub_data(&self) -> &Path {
        &self.hub_data
    }

    /// The node data directory (where the node's `events.jsonl` lives).
    pub fn node_data(&self) -> &Path {
        &self.node_data
    }

    /// The hub's `events.jsonl` rows (ingress and hub-target pairs).
    pub fn hub_events(&self) -> Vec<Value> {
        read_events(&self.hub_data)
    }

    /// The node's `events.jsonl` rows (remote target pairs).
    pub fn node_events(&self) -> Vec<Value> {
        read_events(&self.node_data)
    }

    /// `POST path` with the exact headers and raw body (no implicit content type).
    pub async fn post_raw(
        &self,
        path: &str,
        headers: &[(&str, &str)],
        body: impl Into<Vec<u8>>,
    ) -> HttpResponse {
        let mut request = self.client.post(self.entry(path));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = request
            .body(body.into())
            .send()
            .await
            .unwrap_or_else(|error| panic!("POST {path} failed: {error}"));
        capture(response).await
    }

    /// Sign in at the entry's `POST /auth` with the hub's typed operator token (the browser's
    /// real session path) and return the `summrise_entry` assertion cookie value.
    pub async fn sign_in_operator(&self) -> String {
        let answer = self
            .post_raw(
                "/auth",
                &[
                    ("content-type", "application/json"),
                    ("origin", "https://localhost"),
                ],
                json!({ "token": self.operator_token }).to_string(),
            )
            .await;
        assert_eq!(answer.status(), 200, "operator sign-in: {}", answer.text());
        let cookies: Vec<String> = answer
            .headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .map(str::to_owned)
            .collect();
        let assertion = cookies
            .iter()
            .find_map(|pair| pair.strip_prefix("summrise_entry="))
            .unwrap_or_else(|| panic!("no summrise_entry cookie: {cookies:?}"));
        assertion.to_owned()
    }

    /// The fixture root (the temp directory holding `hub/` and `node/`).
    pub fn root(&self) -> &Path {
        &self.dir.0
    }

    /// Sign one browser in through the **real one-time login-code flow**:
    /// `summrise-device --login-link <entry> --data <hub data>` → `<control>/login.code` →
    /// `GET <entry>/next?code=<code>` → 303 `/` with the two cookies.
    ///
    /// The code and cookie values are never printed or included in assertion messages. The helper
    /// asserts the custody file's shape/permissions before redemption, that the code is spent and
    /// removed, and that `<hub data>/entry-sessions.json` keeps only hashes (one row, no raw
    /// cookie or code value).
    pub async fn sign_in_with_login_code(&self) -> SignedIn {
        let output = command(env!("CARGO_BIN_EXE_summrise-device"))
            .arg("--login-link")
            .arg(&self.hub_entry_url)
            .arg("--data")
            .arg(&self.hub_data)
            .output()
            .expect("the --login-link one-shot runs");
        assert!(
            output.status.success(),
            "--login-link exits 0: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            stderr.contains("login.code") && stderr.contains("valid two minutes"),
            "--login-link names <control>/login.code and its lifetime: {stderr}"
        );
        let printed = String::from_utf8(output.stdout)
            .expect("the login link is UTF-8")
            .trim_end()
            .to_owned();
        let prefix = format!("{}?code=", self.hub_entry_url.trim_end_matches('/'));
        let code = printed.strip_prefix(&prefix).unwrap_or_else(|| {
            panic!("the login link is <entry-origin>?code=<64 hex>, not the printed value")
        });
        assert!(
            code.len() == 64 && code.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "the login code is 64 hex characters"
        );
        let code = code.to_owned();

        // Pre-redemption custody: <control>/login.code is 0600, hash-only, for this workspace.
        let code_path = self.hub_data.join("control/login.code");
        assert!(
            code_path.exists(),
            "the one-shot wrote <control>/login.code"
        );
        assert!(
            !self.hub_data.join("login.code").exists(),
            "the code file is under control/, never the data root"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&code_path)
                .expect("the login.code metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "login.code is private (0600)");
        }
        let stored_text = fs::read_to_string(&code_path).expect("login.code is readable");
        let stored: Value = serde_json::from_str(&stored_text).expect("login.code is JSON");
        assert!(
            stored["code_hash"].as_str().is_some_and(
                |hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            ),
            "login.code stores a 64-hex code_hash"
        );
        assert_eq!(
            stored["workspace"], self.workspace_hex,
            "login.code names this fixture workspace"
        );
        assert!(
            stored["expires_at_ms"]
                .as_u64()
                .is_some_and(|expires| expires > now_ms()),
            "login.code is unexpired when redeemed"
        );
        assert!(
            !stored_text.contains(&code),
            "login.code does not hold the plaintext code"
        );

        // Redeem through /next without following the landing redirect.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .expect("the no-redirect HTTP client builds");
        let response = client
            .get(format!("{}/next?code={code}", self.hub_entry_url))
            .send()
            .await
            .expect("GET /next answers");
        assert_eq!(
            response.status(),
            303,
            "GET /next answers the landing redirect"
        );
        assert_eq!(
            response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok()),
            Some("/"),
            "the landing redirect is /"
        );
        let set_cookies: Vec<String> = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(str::to_owned)
            .collect();
        let assertion = set_cookie_value(&set_cookies, "summrise_entry");
        let refresh = set_cookie_value(&set_cookies, "summrise_entry_refresh");
        for raw in &set_cookies {
            if raw.starts_with("summrise_entry=") {
                assert_entry_cookie_attributes(raw, "summrise_entry");
            } else if raw.starts_with("summrise_entry_refresh=") {
                assert_entry_cookie_attributes(raw, "summrise_entry_refresh");
            }
        }

        // The code is spent and removed; the entry session store is hash-only.
        assert!(
            !code_path.exists(),
            "the login code is spent: <control>/login.code is removed"
        );
        let sessions_path = self.hub_data.join("entry-sessions.json");
        let sessions_text =
            fs::read_to_string(&sessions_path).expect("the entry wrote entry-sessions.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&sessions_path)
                .expect("the entry-sessions metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "entry-sessions.json is private (0600)");
        }
        let sessions: Value =
            serde_json::from_str(&sessions_text).expect("entry-sessions.json is JSON");
        assert_eq!(sessions["schema"], "entry.sessions.v1");
        let rows = sessions["rows"]
            .as_array()
            .expect("entry-sessions.json has rows");
        assert_eq!(rows.len(), 1, "one row for the one signed-in browser");
        let row = &rows[0];
        for field in [
            "id",
            "refresh_hash",
            "csrf",
            "principal_id",
            "workspace",
            "role",
            "epoch",
            "expires_at_ms",
            "created_at_ms",
        ] {
            assert!(
                row.get(field).is_some(),
                "entry-sessions.json row carries {field}"
            );
        }
        assert_eq!(
            row["workspace"], self.workspace_hex,
            "the session row names this fixture workspace"
        );
        let refresh_hash = row["refresh_hash"]
            .as_str()
            .expect("the row's refresh_hash is a string");
        assert!(
            refresh_hash.len() == 64 && refresh_hash.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "refresh_hash is 64 hex"
        );
        assert!(
            refresh_hash != refresh,
            "entry-sessions.json keeps the refresh hash, not the raw cookie"
        );
        assert!(
            !sessions_text.contains(&assertion)
                && !sessions_text.contains(&refresh)
                && !sessions_text.contains(&code),
            "entry-sessions.json holds no raw assertion, refresh or login code"
        );
        assert!(
            !self.hub_data.join("sessions.json").exists(),
            "the old console sessions.json is never written"
        );

        SignedIn {
            cookie: format!("summrise_entry={assertion}; summrise_entry_refresh={refresh}"),
        }
    }

    /// Stop node B (SIGTERM, wait up to 5 s, then SIGKILL and reap) while the hub, the in-process
    /// broker and the relay stay up. Used by the Unknown-presence dial-failure test.
    pub async fn stop_node(&mut self) {
        if self.node_stopped {
            return;
        }
        let pid = self.node_child.id();
        #[cfg(unix)]
        {
            use nix::sys::signal::{kill, Signal};
            use nix::unistd::Pid;
            let pid = i32::try_from(pid).expect("the node pid fits an i32");
            let _ = kill(Pid::from_raw(pid), Signal::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match self.node_child.try_wait() {
                Ok(Some(_status)) => {
                    self.node_stopped = true;
                    return;
                }
                Ok(None) => {}
                Err(_) => break,
            }
            if Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let _ = self.node_child.kill();
        let _ = self.node_child.wait();
        self.node_stopped = true;
    }

    /// Mint one page assertion through the entry's real `POST /principal/assertion` as the
    /// signed-in browser session, then build the page-door credential for `wrapper`: the page's
    /// holder key, `page:<32 hex>` proof target, `PageApi` binding and the subkey certificate
    /// from the mint response.
    pub async fn page_mint(&self, session_cookie: &str, wrapper: &Value) -> PageMint {
        let now = now_ms();
        let holder = SigningKey::from_bytes(&PAGE_HOLDER_SEED);
        let holder_hex = hex(holder.verifying_key().as_bytes());
        let cookie = format!("summrise_entry={session_cookie}");
        let answer = self
            .post_raw(
                "/principal/assertion",
                &[
                    ("content-type", "application/json"),
                    ("cookie", cookie.as_str()),
                    ("origin", "https://localhost"),
                ],
                json!({ "holder": holder_hex, "audience": "workspace", "ttl_ms": 60_000 })
                    .to_string(),
            )
            .await;
        assert_eq!(
            answer.status(),
            200,
            "page assertion mint: {}",
            answer.text()
        );
        let assertion =
            AssertionEnvelope::from_value(&answer.json()).expect("the mint returns an assertion");
        assert_eq!(assertion.assertion.holder, holder_hex);
        let subkey_json = answer
            .header("x-summrise-subkey")
            .unwrap_or_else(|| panic!("the mint carries the subkey header: {}", answer.text()));
        let subkey_value: Value =
            serde_json::from_str(&subkey_json).expect("the subkey header is JSON");
        let subkey = SubkeyCertificate::from_value(&subkey_value).expect("a subkey certificate");
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        let header = page_credential_from_mint(&assertion, &subkey, wrapper, &page_target, now);
        PageMint {
            assertion,
            subkey,
            header,
        }
    }

    /// `POST path` as JSON, optionally with a bearer and extra headers.
    pub async fn mcp(
        &self,
        path: &str,
        bearer: Option<&str>,
        extra: &[(&str, &str)],
        body: impl Into<Vec<u8>>,
    ) -> HttpResponse {
        let authorization = bearer.map(|token| format!("Bearer {token}"));
        let mut request = self
            .client
            .post(self.entry(path))
            .header("content-type", "application/json")
            .header("accept", "application/json");
        if let Some(value) = authorization.as_deref() {
            request = request.header("authorization", value);
        }
        for (name, value) in extra {
            request = request.header(*name, *value);
        }
        let response = request
            .body(body.into())
            .send()
            .await
            .unwrap_or_else(|error| panic!("POST {path} failed: {error}"));
        capture(response).await
    }

    /// A root-signed, holder-proven `/mcp` principal credential bound to `wrapper` for `target`.
    ///
    /// The assertion's workspace is the fixture workspace. `target` is a peer id (the credential's
    /// audience is that device and the proof's target is `mcp:<peer>`).
    pub fn principal_header(&self, target_peer: &str, wrapper: &Value) -> String {
        principal_header_for(target_peer, wrapper, &self.workspace_hex, now_ms())
    }

    /// A principal credential whose assertion names another workspace (`403 unknown`).
    pub fn foreign_workspace_principal_header(&self, target_peer: &str, wrapper: &Value) -> String {
        principal_header_for(target_peer, wrapper, &"aa".repeat(16), now_ms())
    }

    /// A root-signed principal credential whose holder proof signature was corrupted
    /// (`403 unauthorized`).
    pub fn tampered_principal_header(&self, target_peer: &str, wrapper: &Value) -> String {
        let mut credential =
            build_principal_credential(target_peer, wrapper, &self.workspace_hex, now_ms());
        let mut signature = credential.proof.signature.into_bytes();
        signature[0] = if signature[0] == b'0' { b'1' } else { b'0' };
        credential.proof.signature = String::from_utf8(signature).expect("hex is ASCII");
        serde_json::to_string(&credential).expect("a credential serializes")
    }

    /// A real-shape O18 page credential: control-signed under the epoch subkey for the page's
    /// ephemeral holder key, `page:<random 32 hex>` proof target (what `principal.ts`'s
    /// `pageTarget()` makes), `PageApi` binding over `POST /mcp` plus `wrapper`, operator role.
    pub fn page_header(&self, wrapper: &Value) -> String {
        let now = now_ms();
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Workspace,
            role: ProtocolRole::Operator,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            services: None,
            allow_destructive: false,
            tamper: PageTamper::None,
        })
    }

    /// The same page credential with the entry's own page target (`page:<hub peer prefix>`).
    pub fn page_header_entry_page(&self, wrapper: &Value) -> String {
        let now = now_ms();
        let page_target = format!("page:{}", &self.hub_id[..32]);
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Workspace,
            role: ProtocolRole::Operator,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            services: None,
            allow_destructive: false,
            tamper: PageTamper::None,
        })
    }

    /// A page credential naming a role (`member` is refused at the MCP entry; operator/admin pass).
    pub fn page_header_for_role(&self, wrapper: &Value, role: ProtocolRole) -> String {
        let now = now_ms();
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Workspace,
            role,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            services: None,
            allow_destructive: false,
            tamper: PageTamper::None,
        })
    }

    /// A page credential whose assertion is bound to another door (`device:<peer>`), not the
    /// page door its proof names.
    pub fn wrong_target_page_header(&self, wrapper: &Value) -> String {
        let now = now_ms();
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Device(self.node_id.clone()),
            role: ProtocolRole::Operator,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            services: None,
            allow_destructive: false,
            tamper: PageTamper::None,
        })
    }

    /// A page credential whose assertion expired a minute ago (`403 unauthorized`).
    pub fn expired_page_header(&self, wrapper: &Value) -> String {
        let now = now_ms();
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Workspace,
            role: ProtocolRole::Operator,
            issued_at_ms: now.saturating_sub(120_000),
            expires_at_ms: now.saturating_sub(60_000),
            services: None,
            allow_destructive: false,
            tamper: PageTamper::None,
        })
    }

    /// A page credential whose holder proof signature was corrupted (`403 unauthorized`).
    pub fn tampered_page_header(&self, wrapper: &Value) -> String {
        let now = now_ms();
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Workspace,
            role: ProtocolRole::Operator,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            services: None,
            allow_destructive: false,
            tamper: PageTamper::ProofSignature,
        })
    }

    /// A page credential whose assertion signature was corrupted (`403 unauthorized`).
    pub fn tampered_assertion_page_header(&self, wrapper: &Value) -> String {
        let now = now_ms();
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Workspace,
            role: ProtocolRole::Operator,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            services: None,
            allow_destructive: false,
            tamper: PageTamper::AssertionSignature,
        })
    }

    /// A page credential with a custom authority (services narrowing / destructive consent).
    pub fn page_header_with_authority(
        &self,
        wrapper: &Value,
        services: Option<Vec<ServiceName>>,
        allow_destructive: bool,
    ) -> String {
        let now = now_ms();
        let page_target = format!("page:{:032x}", NEXT.fetch_add(1, Ordering::Relaxed));
        page_credential_header(&PageCredentialSpec {
            workspace: &self.workspace_hex,
            wrapper,
            page_target: &page_target,
            audience: Audience::Workspace,
            role: ProtocolRole::Operator,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms: now + 60_000,
            services,
            allow_destructive,
            tamper: PageTamper::None,
        })
    }

    /// The hub entry URL.
    pub fn broker_url(&self) -> &str {
        &self.broker_url
    }

    /// Kill both children and wait for them; the temp directory removes itself.
    fn shutdown(&mut self) {
        let _ = self.hub_child.kill();
        if !self.node_stopped {
            let _ = self.node_child.kill();
        }
        let _ = self.hub_child.wait();
        if !self.node_stopped {
            let _ = self.node_child.wait();
        }
        self.broker_task.abort();
        self.relay_task.abort();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!(
                "=== hub logs ===\n{}\n=== node logs ===\n{}",
                log_text(&self.hub_logs, "hub"),
                log_text(&self.node_logs, "node")
            );
        }
        self.shutdown();
    }
}

struct TokenSecrets {
    fleet_token: String,
    fleet_b_only: String,
    node_token: String,
    hub_token: String,
    ghost_token: String,
    expired_token: String,
    stale_token: String,
    member_token: String,
}

fn command(binary: &str) -> Command {
    let mut command = Command::new(binary);
    // The child reads only the configuration flags and the few P5 flags set below: a stray
    // SUMMRISE_* variable in the test runner's environment must not silently steer the fixture.
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("SUMMRISE_") {
            command.env_remove(key);
        }
    }
    command
        .env("SUMMRISE_C1_VERIFY", "1")
        .env("SUMMRISE_P5_MESH", "1")
        .env("SUMMRISE_P5_DIAL", "1")
        .stdin(Stdio::null());
    command
}

fn spawn_logged(command: &mut Command, logs: &Path, label: &str) -> Child {
    let stdout = File::create(logs.join(format!("{label}.out"))).expect("the stdout log");
    let stderr = File::create(logs.join(format!("{label}.err"))).expect("the stderr log");
    command
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .unwrap_or_else(|error| panic!("cannot start the {label} device binary: {error}"))
}

fn log_text(logs: &Path, label: &str) -> String {
    let stdout = fs::read_to_string(logs.join(format!("{label}.out"))).unwrap_or_default();
    let stderr = fs::read_to_string(logs.join(format!("{label}.err"))).unwrap_or_default();
    format!("{label}.out:\n{stdout}\n{label}.err:\n{stderr}")
}

/// Scan the built binary for the fixture root public key so an unpinned/stale binary fails with
/// an actionable message instead of an opaque startup refusal.
fn assert_binary_pin() {
    static CHECK: OnceLock<Result<(), String>> = OnceLock::new();
    let result = CHECK.get_or_init(|| {
        let binary = env!("CARGO_BIN_EXE_summrise-device");
        let bytes = fs::read(binary).map_err(|error| format!("cannot read {binary}: {error}"))?;
        let needle = ROOT_PUBLIC_HEX.as_bytes();
        if bytes.windows(needle.len()).any(|window| window == needle) {
            Ok(())
        } else {
            Err(format!(
                "{binary} was not built with SUMMRISE_CONSOLE_GRANT_KEY={ROOT_PUBLIC_HEX} \
                 (the fixture root pin). Rebuild it with the pin exported:\n  \
                 touch device/device/src/console.rs\n  \
                 SUMMRISE_CONSOLE_GRANT_KEY={ROOT_PUBLIC_HEX} cargo test --offline \
                 --manifest-path device/Cargo.toml -p summrise-device --test mcp_hub"
            ))
        }
    });
    if let Err(message) = result {
        panic!("{message}");
    }
}

async fn start_broker(_dir: &TempDir) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("a loopback broker listener");
    let address = listener.local_addr().expect("the broker address");
    let broker = Broker::new();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, broker.router()).await;
    });
    (format!("http://{address}"), handle)
}

/// A real relay on an ephemeral loopback port: the mesh floor when the direct path is unavailable.
async fn start_relay() -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let bind: std::net::SocketAddr = "127.0.0.1:0".parse().expect("a loopback address");
    let server = RelayServer::bind(bind, Duration::from_secs(5))
        .await
        .expect("a fixture relay");
    let address = server.local_addr();
    let handle = tokio::spawn(async move {
        let _ = server.run().await;
    });
    (address, handle)
}

async fn wait_for_broker_health(client: &reqwest::Client, broker_url: &str) {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Ok(response) = client.get(format!("{broker_url}/health")).send().await {
            if response.status().is_success() {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the in-process broker did not answer /health at {broker_url}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait until `url` answers 2xx, failing fast when the child exits and showing its logs.
async fn wait_ready(
    what: &str,
    child: &mut Child,
    client: &reqwest::Client,
    url: &str,
    logs: &Path,
) {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let label = if logs.ends_with("node") {
                "node"
            } else {
                "hub"
            };
            panic!(
                "the {label} process exited with {status} before {what} was ready; logs:\n{}",
                log_text(logs, label)
            );
        }
        if let Ok(response) = client.get(url).send().await {
            if response.status().is_success() {
                return;
            }
        }
        if Instant::now() >= deadline {
            let label = if logs.ends_with("node") {
                "node"
            } else {
                "hub"
            };
            panic!(
                "timed out waiting for {what} at {url}; logs:\n{}",
                log_text(logs, label)
            );
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Wait until the in-process broker holds `peer`'s registration (the mesh link joined).
async fn wait_registered(
    client: &reqwest::Client,
    broker_url: &str,
    peer: &str,
    child: &mut Child,
    logs: &Path,
) {
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let label = if logs.ends_with("node") {
                "node"
            } else {
                "hub"
            };
            panic!(
                "the {label} process exited with {status} before registering on the mesh; logs:\n{}",
                log_text(logs, label)
            );
        }
        if let Ok(response) = client
            .get(format!("{broker_url}/lookup/{peer}?now_ms={}", now_ms()))
            .send()
            .await
        {
            if response.status().is_success() {
                return;
            }
        }
        if Instant::now() >= deadline {
            let label = if logs.ends_with("node") {
                "node"
            } else {
                "hub"
            };
            let all = logs.parent().map(|root| {
                format!(
                    "hub logs:\n{}\nnode logs:\n{}",
                    log_text(&root.join("hub"), "hub"),
                    log_text(&root.join("node"), "node")
                )
            });
            panic!(
                "timed out waiting for {label} peer {peer} to register with {broker_url}; logs:\n{}\n{}",
                log_text(logs, label),
                all.unwrap_or_default()
            );
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn capture(response: reqwest::Response) -> HttpResponse {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response
        .bytes()
        .await
        .unwrap_or_else(|error| panic!("reading the response body failed: {error}"))
        .to_vec();
    HttpResponse {
        status,
        headers,
        body,
    }
}

/// Write `<data>/workspace-pin.json` as `node::boot_pin` persists it: a v1 document signed by
/// the node's identity over the fixed domain and the pin fields.
fn write_workspace_pin(data: &Path, seed: &[u8; 32], workspace: &str, epoch: u64, now: u64) {
    let identity = SigningKey::from_bytes(seed);
    let confirmed = now.to_string();
    let message = format!("summrise-workspace-pin-v1\n{workspace}\n{epoch}\n{confirmed}\n{now}");
    let signature = hex(&identity.sign(message.as_bytes()).to_bytes());
    let document = json!({
        "v": 1,
        "workspace": workspace,
        "grant_epoch": epoch,
        "confirmed_at_ms": now,
        "updated_at_ms": now,
        "signature": signature,
    });
    write_private(
        &data.join("workspace-pin.json"),
        &serde_json::to_string(&document).expect("the workspace pin serializes"),
    );
}

fn mutate_expired_token(path: &Path, token_id: &str, now: u64) {
    let text = fs::read_to_string(path).expect("the fixture tokens file exists");
    let mut records: Vec<Value> = serde_json::from_str(&text).expect("tokens.json is a JSON list");
    let mut found = false;
    for record in &mut records {
        if record["id"] == json!(token_id) {
            record["expires_at_ms"] = json!(now.saturating_sub(60_000));
            found = true;
        }
    }
    assert!(
        found,
        "the expired fixture token {token_id} is in tokens.json"
    );
    write_private(
        path,
        &serde_json::to_string(&records).expect("tokens serialize"),
    );
}

// ---------------------------------------------------------------------------------------------
// Principal credential helpers (`/mcp` PageApi binding)
// ---------------------------------------------------------------------------------------------

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex(&hasher.finalize())
}

/// Build a root-signed, holder-proven `/mcp` credential bound to `POST\n/mcp\n<canonical body>`.
fn build_principal_credential(
    target_peer: &str,
    wrapper: &Value,
    workspace: &str,
    now: u64,
) -> PrincipalCredential {
    let root = SigningKey::from_bytes(&ROOT_SEED);
    let holder = SigningKey::from_bytes(&HOLDER_SEED);
    let request = wrapper.get("request").cloned().unwrap_or(Value::Null);
    let method = request.get("method").cloned().unwrap_or(Value::Null);
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let request_hash = sha256_hex(&canonical_json(json!({
        "method": method,
        "params": params,
    })));
    let claims = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: workspace.to_owned(),
        principal: "00".repeat(16),
        role: ProtocolRole::Operator,
        services: None,
        grant_epoch: 1,
        issued_at_ms: now.saturating_sub(1_000),
        expires_at_ms: now + 60_000,
        audience: Audience::Device(target_peer.to_owned()),
        policy: Policy::Open,
        holder: hex(holder.verifying_key().as_bytes()),
        allow_destructive: false,
        nonce: "aa".repeat(16),
    };
    let root_signature = hex(&root.sign(claims.canonical_message().as_bytes()).to_bytes());
    let assertion_hash = {
        let mut hasher = Sha256::new();
        hasher.update(claims.canonical_message().as_bytes());
        hasher.update(b"\n");
        hasher.update(root_signature.as_bytes());
        hex(&hasher.finalize())
    };
    let mut proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash,
        nonce: "bb".repeat(16),
        issued_at_ms: now,
        target: format!("mcp:{target_peer}"),
        request_hash,
    };
    proof.nonce = format!("{:016x}{:016x}", now, NEXT.fetch_add(1, Ordering::Relaxed));
    let holder_signature = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
    PrincipalCredential {
        assertion: AssertionEnvelope {
            assertion: claims,
            signature: root_signature,
        },
        proof: ProofEnvelope {
            proof,
            signature: holder_signature,
        },
    }
}

fn principal_header_for(target_peer: &str, wrapper: &Value, workspace: &str, now: u64) -> String {
    let credential = build_principal_credential(target_peer, wrapper, workspace, now);
    serde_json::to_string(&credential).expect("a credential serializes")
}

// ---------------------------------------------------------------------------------------------
// O18 page-door credential helpers (`page:<32 hex>` target, `PageApi` binding)
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PageTamper {
    None,
    ProofSignature,
    AssertionSignature,
}

struct PageCredentialSpec<'a> {
    workspace: &'a str,
    wrapper: &'a Value,
    page_target: &'a str,
    audience: Audience,
    role: ProtocolRole,
    issued_at_ms: u64,
    expires_at_ms: u64,
    services: Option<Vec<ServiceName>>,
    allow_destructive: bool,
    tamper: PageTamper,
}

fn flip_hex_first(hex_text: String) -> String {
    let mut bytes = hex_text.into_bytes();
    bytes[0] = if bytes[0] == b'0' { b'1' } else { b'0' };
    String::from_utf8(bytes).expect("hex is ASCII")
}

/// Build a page-door principal credential with the real page shape:
/// control subkey-signed assertion for the page's ephemeral holder key, `page:<32 hex>` proof
/// target, and a holder proof bound to `POST\n/mcp\n<canonical wrapper>`. The epoch subkey
/// certificate rides as the credential's `subkey` sibling, exactly as `principalFetch` sends it.
fn page_credential_header(spec: &PageCredentialSpec<'_>) -> String {
    let root = SigningKey::from_bytes(&ROOT_SEED);
    let subkey = SigningKey::from_bytes(&SUBKEY_SEED);
    let holder = SigningKey::from_bytes(&PAGE_HOLDER_SEED);
    let claims = PrincipalAssertion {
        v: ASSERTION_VERSION,
        workspace: spec.workspace.to_owned(),
        principal: "00".repeat(16),
        role: spec.role,
        services: spec.services.clone(),
        grant_epoch: 1,
        issued_at_ms: spec.issued_at_ms,
        expires_at_ms: spec.expires_at_ms,
        audience: spec.audience.clone(),
        policy: Policy::Open,
        holder: hex(holder.verifying_key().as_bytes()),
        allow_destructive: spec.allow_destructive,
        nonce: format!(
            "{:016x}{:016x}",
            spec.issued_at_ms,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ),
    };
    let mut assertion_signature = hex(&subkey
        .sign(claims.canonical_message().as_bytes())
        .to_bytes());
    if spec.tamper == PageTamper::AssertionSignature {
        assertion_signature = flip_hex_first(assertion_signature);
    }
    let assertion_hash = {
        let mut hasher = Sha256::new();
        hasher.update(claims.canonical_message().as_bytes());
        hasher.update(b"\n");
        hasher.update(assertion_signature.as_bytes());
        hex(&hasher.finalize())
    };
    let request_hash = sha256_hex(&format!(
        "POST\n/mcp\n{}",
        canonical_json(spec.wrapper.clone())
    ));
    let proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash,
        nonce: format!(
            "{:016x}{:016x}",
            now_ms(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ),
        issued_at_ms: now_ms(),
        target: spec.page_target.to_owned(),
        request_hash,
    };
    let mut proof_signature = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
    if spec.tamper == PageTamper::ProofSignature {
        proof_signature = flip_hex_first(proof_signature);
    }
    let certificate = sign_subkey(
        &root,
        1,
        &subkey.verifying_key(),
        now_ms().saturating_sub(1_000),
    );
    let credential = PrincipalCredential {
        assertion: AssertionEnvelope {
            assertion: claims,
            signature: assertion_signature,
        },
        proof: ProofEnvelope {
            proof,
            signature: proof_signature,
        },
    };
    let mut body = serde_json::to_value(&credential).expect("a credential serializes");
    body.as_object_mut()
        .expect("a credential object")
        .insert("subkey".to_owned(), certificate.to_value());
    serde_json::to_string(&body).expect("a credential serializes")
}

/// Decode one `summrise_entry` assertion cookie value back to its envelope.
pub fn decode_entry_assertion(encoded: &str) -> AssertionEnvelope {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .expect("the cookie is base64url");
    let value: Value = serde_json::from_slice(&bytes).expect("the cookie is assertion JSON");
    AssertionEnvelope::from_value(&value).expect("an assertion envelope")
}

/// Build the page-door credential around an assertion the control role actually minted: the
/// page's ephemeral holder key, `page:<32 hex>` proof target and `PageApi` binding over
/// `POST /mcp` plus `wrapper`, with the mint's `x-summrise-subkey` certificate.
fn page_credential_from_mint(
    envelope: &AssertionEnvelope,
    subkey: &SubkeyCertificate,
    wrapper: &Value,
    page_target: &str,
    now: u64,
) -> String {
    let holder = SigningKey::from_bytes(&PAGE_HOLDER_SEED);
    let claims = &envelope.assertion;
    let assertion_hash = {
        let mut hasher = Sha256::new();
        hasher.update(claims.canonical_message().as_bytes());
        hasher.update(b"\n");
        hasher.update(envelope.signature.as_bytes());
        hex(&hasher.finalize())
    };
    let request_hash = sha256_hex(&format!("POST\n/mcp\n{}", canonical_json(wrapper.clone())));
    let proof = HolderProof {
        v: PROOF_VERSION,
        assertion_hash,
        nonce: format!("{:016x}{:016x}", now, NEXT.fetch_add(1, Ordering::Relaxed)),
        issued_at_ms: now,
        target: page_target.to_owned(),
        request_hash,
    };
    let signature = hex(&holder.sign(proof.canonical_message().as_bytes()).to_bytes());
    let credential = PrincipalCredential {
        assertion: envelope.clone(),
        proof: ProofEnvelope { proof, signature },
    };
    let mut body = serde_json::to_value(&credential).expect("a credential serializes");
    body.as_object_mut()
        .expect("a credential object")
        .insert("subkey".to_owned(), subkey.to_value());
    serde_json::to_string(&body).expect("a credential serializes")
}

// ---------------------------------------------------------------------------------------------
// Event-log readers and trace joins (the S4b reuse seam)
// ---------------------------------------------------------------------------------------------

/// Read `<data>/events.jsonl`; a missing file reads as no rows.
pub fn read_events(data_dir: &Path) -> Vec<Value> {
    let path = data_dir.join("events.jsonl");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => panic!("cannot read {}: {error}", path.display()),
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("bad events.jsonl line {line:?}: {error}"))
        })
        .collect()
}

/// Every `entry_route` ingress row in `events`, in file order.
pub fn ingress_rows(events: &[Value]) -> Vec<Value> {
    events
        .iter()
        .filter(|row| row["kind"] == "entry_route")
        .cloned()
        .collect()
}

/// The `entry_route` rows for one trace.
pub fn ingress_for_trace<'a>(events: &'a [Value], trace: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|row| row["kind"] == "entry_route" && row["trace"] == trace)
        .collect()
}

/// Every target `begin` row carrying `call == trace`.
pub fn begin_for_trace<'a>(events: &'a [Value], trace: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|row| row["event"] == "begin" && row["call"] == trace)
        .collect()
}

/// Every target `end` row whose `id` matches the begin row's `id`.
pub fn end_for_id(events: &[Value], id: u64) -> Vec<&Value> {
    events
        .iter()
        .filter(|row| row["event"] == "end" && row["id"].as_u64() == Some(id))
        .collect()
}

/// Every target `begin` row in `events` (one per call attempt that reached admission).
pub fn begins(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|row| row["event"] == "begin")
        .collect()
}

/// The exact one ingress row for `trace`, asserting `route`, `target`, `status` and a 32-hex trace.
pub fn single_ingress<'a>(
    events: &'a [Value],
    trace: &str,
    expected_route: &str,
    expected_target: &str,
    expected_status: u16,
) -> &'a Value {
    let rows = ingress_for_trace(events, trace);
    assert_eq!(
        rows.len(),
        1,
        "exactly one ingress row for trace {trace}: {rows:?}"
    );
    let row = rows[0];
    assert_eq!(row["route"], expected_route, "{row}");
    assert_eq!(row["target"], expected_target, "{row}");
    assert_eq!(row["status"], expected_status, "{row}");
    assert_eq!(
        row["trace"].as_str().map(str::len),
        Some(32),
        "the ingress trace is 32 hex: {row}"
    );
    row
}

/// Assert exactly one target audit pair for `trace` on `events`, owned by `expected_peer`.
///
/// Returns the begin row, the matching end row and the target call id. Fails when the target
/// wrote zero or more than one admission begin for the trace, when the ids do not pair, or when
/// the pair belongs to another peer.
pub fn assert_target_pair<'a>(
    events: &'a [Value],
    trace: &str,
    expected_peer: Option<&str>,
) -> (&'a Value, &'a Value, u64) {
    let begins = begin_for_trace(events, trace);
    assert_eq!(
        begins.len(),
        1,
        "exactly one target begin for trace {trace}, found {}: {begins:?}",
        begins.len()
    );
    let begin = begins[0];
    if let Some(expected_peer) = expected_peer {
        assert_eq!(begin["peer"], expected_peer, "target begin peer: {begin}");
    }
    assert_eq!(
        begin["transport"], "mesh",
        "target begin transport: {begin}"
    );
    let id = begin["id"]
        .as_u64()
        .unwrap_or_else(|| panic!("the target begin id is a u64: {begin}"));
    let ends = end_for_id(events, id);
    assert_eq!(
        ends.len(),
        1,
        "exactly one target end for id {id} (trace {trace}): {ends:?}"
    );
    let end = ends[0];
    if let Some(expected_peer) = expected_peer {
        assert_eq!(end["peer"], expected_peer, "target end peer: {end}");
    }
    assert_eq!(end["transport"], "mesh", "target end transport: {end}");
    assert_eq!(end["ok"], true, "the target call succeeded: {end}");
    (begin, end, id)
}

/// Assert no ingress row, no target begin and no target end mentions `trace`.
pub fn assert_no_rows_for_trace(hub_events: &[Value], node_events: &[Value], trace: &str) {
    assert!(
        ingress_for_trace(hub_events, trace).is_empty(),
        "no ingress row for {trace}"
    );
    assert!(
        begin_for_trace(hub_events, trace).is_empty(),
        "no hub target begin for {trace}"
    );
    assert!(
        begin_for_trace(node_events, trace).is_empty(),
        "no node target begin for {trace}"
    );
}

/// Wait until `predicate` holds or fail with `what` after [`EVENT_TIMEOUT`].
pub async fn wait_until(what: &str, predicate: impl Fn() -> bool) {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        if predicate() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// A short settle before a zero-row assertion, so a stray background audit write would be seen.
pub async fn settle() {
    tokio::time::sleep(Duration::from_millis(80)).await;
}

/// Build a `POST /mcp`, `/mcp/all` or `/mcp/<id>` JSON-RPC body.
pub fn jsonrpc(method: &str, id: Option<u64>, params: Value) -> Value {
    let mut body = json!({"jsonrpc": "2.0", "method": method});
    if let Some(id) = id {
        body["id"] = json!(id);
    }
    if !params.is_null() {
        body["params"] = params;
    }
    body
}

/// Build a `tools/call` JSON-RPC body.
pub fn tools_call(id: u64, name: &str, arguments: Value) -> Value {
    jsonrpc(
        "tools/call",
        Some(id),
        json!({"name": name, "arguments": arguments}),
    )
}

/// The `/mcp` proxy wrapper for an inner JSON-RPC request.
pub fn proxy_wrapper(device_id: &str, request: Value) -> Value {
    json!({"device_id": device_id, "request": request})
}

/// Assert one `state.get` tools/call answered the target's live health document.
pub fn assert_state_ok(response: &HttpResponse) {
    let body = response.json();
    let text = result_text(&body).unwrap_or_else(|| panic!("state.get has text: {body}"));
    let inner: Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("state.get text is JSON ({error}): {text}"));
    assert_eq!(inner["health"]["status"], "ok", "state.get health: {inner}");
}

/// Extract the first text content from a `tools/call` result, if present.
pub fn result_text(body: &Value) -> Option<String> {
    body["result"]["content"]
        .as_array()
        .and_then(|content| content.first())
        .and_then(|item| item["text"].as_str())
        .map(str::to_owned)
}
