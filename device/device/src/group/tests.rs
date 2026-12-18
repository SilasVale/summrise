//! Group core unit tests: protocol framing, the persisted store and migration, role admission,
//! join/pair codes, presence, the control adapter's role gates and audit, and the MCP hook.
//!
//! Every integration-style test runs over a real temp control state: a real `ControlRole` opened
//! on a fresh temp data directory with real subkey files, a real `ControlState` with the real
//! hub audit index (`AuditLog`) as its audit sink, the real control router behind
//! `ControlAdapter`, and a fixed test clock so the online window, code TTLs and audit timestamps
//! are deterministic.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use axum::http::Method;
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use summrise_control::audit::ControlAudit;
use summrise_control::config::{ControlConfig, SubkeyConfig};
use summrise_control::devices::Device;
use summrise_control::hash::sha256_hex;
use summrise_control::role::{ControlRole, OpenMode};
use summrise_control::serve::state::{Clock, ControlState, SelfPresence};

use crate::entry::audit_log::AuditLog;

use super::adapter::ControlAdapter;
use super::store::{
    is_peer_id, normalize_group_name, parse_migration_allowlist, validate_doc, CodeError, GroupDoc,
    GroupRole, GroupSeed, GroupStore, RoleError, StoreError, GROUP_VERSION, JOIN_CODE_TTL_MS,
    MAX_LIVE_JOIN_CODES, MAX_LIVE_PAIR_CODES, PAIR_CODE_TTL_MS,
};
use super::{
    codes, is_group_frame, request, GroupError, GroupHost, GroupHostError, GroupMcpCall,
    GroupMcpFuture, GroupMcpHook, GroupOp,
};

/// The fixed instant every test starts from (2023-11-14 22:13:20 UTC; comfortably after local
/// midnight in every timezone, so the audit day read never straddles a boundary).
const NOW0: u64 = 1_700_000_000_000;

/// A deterministic clock the host, control state and audit index share.
struct TestClock(AtomicU64);

impl TestClock {
    fn new(now: u64) -> Arc<TestClock> {
        Arc::new(TestClock(AtomicU64::new(now)))
    }

    fn now(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn advance(&self, by: u64) {
        self.0.fetch_add(by, Ordering::SeqCst);
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        self.now()
    }
}

/// The 64-hex device/peer id of a deterministic Ed25519 key.
fn key_id(seed: u8) -> String {
    let key = SigningKey::from_bytes(&[seed; 32]);
    summrise_control::hex::encode(&key.verifying_key().to_bytes())
}

fn write_private(path: &Path, text: &str) {
    fs::write(path, text).expect("write fixture file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod fixture file");
    }
}

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "summrise-group-{}-{}-{}",
        std::process::id(),
        tag,
        nanos
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("fixture dir");
    dir
}

/// A real control state fixture: the hub's control role, audit index, devices and clock.
struct Fixture {
    dir: PathBuf,
    control: ControlState,
    audit: Arc<AuditLog>,
    clock: Arc<TestClock>,
    workspace: String,
    hub: String,
    device_a: String,
    device_b: String,
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let dir = unique_dir(tag);
        let data = dir.join("data");
        let control_dir = data.join("control");
        fs::create_dir_all(&control_dir).expect("control dir");
        let now = NOW0;
        let clock = TestClock::new(now);
        let root = SigningKey::from_bytes(&[0x11; 32]);
        let subkey = SigningKey::from_bytes(&[0x22; 32]);
        let key_file = control_dir.join("subkey.seed");
        let cert_file = control_dir.join("subkey.cert.json");
        write_private(
            &key_file,
            &format!("{}\n", summrise_control::hex::encode(&subkey.to_bytes())),
        );
        let certificate =
            summrise_protocol::sign_subkey(&root, 1, &subkey.verifying_key(), now - 1_000);
        write_private(
            &cert_file,
            &serde_json::to_string(&certificate.to_value()).expect("cert json"),
        );
        let hub = key_id(0x33);
        let config = ControlConfig::for_store(
            &data,
            SubkeyConfig {
                key_file,
                certificate_file: cert_file,
                min_epoch: 1,
            },
        );
        let role = Arc::new(
            ControlRole::open(
                &control_dir,
                &config,
                &hub,
                &root.verifying_key(),
                OpenMode::Open,
                now,
            )
            .expect("control role opens"),
        );
        let workspace_id = role.workspace_id();
        let workspace = workspace_id.as_hex();
        let clock_for_audit = Arc::clone(&clock);
        let audit = Arc::new(
            AuditLog::open(&data, Arc::new(move || clock_for_audit.now_ms()))
                .expect("audit index opens"),
        );
        let control = ControlState::new(Arc::clone(&role))
            .with_audit(Arc::clone(&audit) as Arc<dyn ControlAudit>)
            .with_clock(Arc::clone(&clock) as Arc<dyn Clock>)
            .with_presence(Arc::new(SelfPresence::new(workspace_id, hub.clone())));
        Fixture {
            dir,
            control,
            audit,
            clock,
            workspace,
            hub,
            device_a: key_id(0x44),
            device_b: key_id(0x45),
        }
    }

    fn now(&self) -> u64 {
        self.clock.now()
    }

    /// Register one extra device row in the real control registry (no channel token; the group
    /// never opens a device channel, it reads the registry rows the control workspace holds).
    fn register(&self, id: &str, name: &str, version: &str) {
        let role = self.control.role();
        let workspace = role.workspace_id();
        let now = self.now();
        role.devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .register_for(
                Device {
                    id: id.to_owned(),
                    public_key: id.to_owned(),
                    name: Some(name.to_owned()),
                    registered_at_ms: now,
                    last_seen_ms: now,
                    last_version: Some(version.to_owned()),
                    owner: workspace,
                },
                &workspace,
            )
            .expect("fixture device registers");
    }

    fn register_device_a(&self) {
        self.register(&self.device_a, "workshop", "2.0.0");
    }

    fn register_device_b(&self) {
        self.register(&self.device_b, "laptop", "2.0.1");
    }

    fn group_file(&self) -> PathBuf {
        GroupStore::path(&self.control.role().control_dir)
    }

    fn group_text(&self) -> String {
        fs::read_to_string(self.group_file()).expect("group.json is readable")
    }

    fn open_host(&self) -> (GroupHost, bool) {
        let (store, migrated) =
            GroupStore::open_for_control(&self.control, self.now()).expect("group store opens");
        let host = GroupHost::new(store, self.control.clone())
            .expect("group host")
            .with_audit_index(Arc::clone(&self.audit));
        (host, migrated)
    }

    fn open_host_with_hook(&self, hook: Arc<dyn GroupMcpHook>) -> (GroupHost, bool) {
        let (store, migrated) =
            GroupStore::open_for_control(&self.control, self.now()).expect("group store opens");
        let host = GroupHost::new(store, self.control.clone())
            .expect("group host")
            .with_audit_index(Arc::clone(&self.audit))
            .with_mcp_hook(hook);
        (host, migrated)
    }

    fn open_host_without_audit(&self) -> (GroupHost, bool) {
        let (store, migrated) =
            GroupStore::open_for_control(&self.control, self.now()).expect("group store opens");
        let host = GroupHost::new(store, self.control.clone()).expect("group host");
        (host, migrated)
    }

    fn audit_rows(&self, limit: usize) -> Vec<Value> {
        self.audit.newest(limit)
    }

    fn audit_count(&self, kind: &str) -> usize {
        self.audit_rows(500)
            .iter()
            .filter(|row| row["kind"].as_str() == Some(kind))
            .count()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

async fn call(host: &GroupHost, peer: &str, op: &str, params: Value) -> Value {
    host.handle_rpc(peer, &request(op, params, 7))
        .await
        .expect("a group frame always returns an envelope")
}

async fn local(host: &GroupHost, op: &str, params: Value) -> Value {
    host.handle_local_admin(&request(op, params, 9)).await
}

fn result_of(envelope: &Value) -> Value {
    let group = &envelope["group"];
    assert_eq!(group["ok"], json!(true), "expected ok, got {envelope}");
    group["result"].clone()
}

fn error_of(envelope: &Value) -> (String, String) {
    let group = &envelope["group"];
    assert_eq!(
        group["ok"],
        json!(false),
        "expected an error, got {envelope}"
    );
    (
        group["error"]["code"].as_str().unwrap_or("").to_owned(),
        group["error"]["message"].as_str().unwrap_or("").to_owned(),
    )
}

async fn expect_ok(host: &GroupHost, peer: &str, op: &str, params: Value) -> Value {
    result_of(&call(host, peer, op, params).await)
}

async fn expect_error(host: &GroupHost, peer: &str, op: &str, params: Value) -> (String, String) {
    error_of(&call(host, peer, op, params).await)
}

async fn local_ok(host: &GroupHost, op: &str, params: Value) -> Value {
    result_of(&local(host, op, params).await)
}

async fn local_error(host: &GroupHost, op: &str, params: Value) -> (String, String) {
    error_of(&local(host, op, params).await)
}

/// A recording MCP hook: captures each call and answers a scripted reply or error.
struct RecordingHook {
    calls: std::sync::Mutex<Vec<GroupMcpCall>>,
    reply: std::sync::Mutex<Result<Value, GroupError>>,
}

impl RecordingHook {
    fn new(reply: Value) -> Arc<RecordingHook> {
        Arc::new(RecordingHook {
            calls: std::sync::Mutex::new(Vec::new()),
            reply: std::sync::Mutex::new(Ok(reply)),
        })
    }

    fn failing(error: GroupError) -> Arc<RecordingHook> {
        Arc::new(RecordingHook {
            calls: std::sync::Mutex::new(Vec::new()),
            reply: std::sync::Mutex::new(Err(error)),
        })
    }

    fn calls(&self) -> Vec<GroupMcpCall> {
        self.calls.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl GroupMcpHook for RecordingHook {
    fn call<'a>(&'a self, call: GroupMcpCall) -> GroupMcpFuture<'a> {
        self.calls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(call);
        let reply = self.reply.lock().unwrap_or_else(|p| p.into_inner()).clone();
        Box::pin(async move { reply })
    }
}

// ── Protocol framing ─────────────────────────────────────────────────────────────────────────

#[test]
fn protocol_ops_and_envelopes_are_closed_and_stable() {
    assert_eq!(GroupOp::ALL.len(), 16);
    for op in GroupOp::ALL {
        assert_eq!(
            GroupOp::parse(op.as_str()),
            Some(op),
            "round trip {}",
            op.as_str()
        );
    }
    assert_eq!(GroupOp::parse("nope"), None);
    assert_eq!(
        GroupOp::ALL.map(GroupOp::as_str),
        [
            "status",
            "fleet",
            "audit",
            "mcp",
            "tokens.list",
            "tokens.create",
            "tokens.revoke",
            "enroll",
            "pair",
            "pair.redeem",
            "join",
            "rename",
            "machines.remove",
            "leave",
            "epoch",
            "heartbeat",
        ]
    );
    for op in [
        GroupOp::TokensList,
        GroupOp::TokensCreate,
        GroupOp::TokensRevoke,
        GroupOp::Enroll,
        GroupOp::Pair,
        GroupOp::Rename,
        GroupOp::MachinesRemove,
    ] {
        assert!(op.requires_admin(), "{} must be admin", op.as_str());
        assert!(
            op.requires_membership(),
            "{} must require membership",
            op.as_str()
        );
    }
    for op in [
        GroupOp::Status,
        GroupOp::Fleet,
        GroupOp::Audit,
        GroupOp::Mcp,
        GroupOp::PairRedeem,
        GroupOp::Join,
        GroupOp::Leave,
        GroupOp::Epoch,
        GroupOp::Heartbeat,
    ] {
        assert!(!op.requires_admin(), "{} must not be admin", op.as_str());
    }
    for op in [GroupOp::Status, GroupOp::Join, GroupOp::PairRedeem] {
        assert!(
            !op.requires_membership(),
            "{} is registered-only",
            op.as_str()
        );
    }

    // Exact envelope shapes (the contract group-mesh and group-device code against).
    let req = request("status", json!({"a": 1}), 5);
    assert_eq!(
        req,
        json!({"group": {"op": "status", "params": {"a": 1}, "id": 5}})
    );
    let ok = super::success("status", 5, json!({"joined": true}));
    assert_eq!(
        ok,
        json!({"group": {"ok": true, "op": "status", "id": 5, "result": {"joined": true}}})
    );
    let err = super::failure("status", 5, codes::ADMIN_REQUIRED, "admin role is required");
    assert_eq!(
        err,
        json!({"group": {
            "ok": false, "op": "status", "id": 5,
            "error": {"code": "admin_required", "message": "admin role is required"}
        }})
    );
    assert!(is_group_frame(&req));
    assert!(!is_group_frame(
        &json!({"jsonrpc": "2.0", "method": "tools/list", "id": 1})
    ));
    assert!(!is_group_frame(&json!([1, 2, 3])));
    assert!(!is_group_frame(&json!("text")));
    assert!(is_group_frame(&json!({"group": "malformed still counts"})));

    // Error helpers.
    assert_eq!(error_of(&err).0, codes::ADMIN_REQUIRED);
    assert!(error_of(&err).1.contains("admin"));
    let error = GroupError::new("x", "y");
    assert!(error.is("x"));
    assert_eq!(error.to_string(), "x: y");
}

#[tokio::test]
async fn handle_rpc_ignores_non_group_frames_and_refuses_malformed_group_frames() {
    let fixture = Fixture::new("frames");
    let (host, _) = fixture.open_host();

    // Not group frames: the handler returns None so mesh routes them as before.
    for payload in [
        json!({"jsonrpc": "2.0", "method": "tools/list", "id": 1}),
        json!({"jsonrpc": "2.0", "method": "tools/call", "params": {"name": "state.get"}}),
        json!([1, 2, 3]),
        json!("text"),
        json!(7),
        json!({"params": {"group": {"op": "status"}}}), // nested, not top-level
    ] {
        assert!(
            host.handle_rpc(&fixture.hub, &payload).await.is_none(),
            "not a group frame: {payload}"
        );
    }

    // Malformed group frames: `Some(failure)` with the echo that can be read.
    for (payload, expected_id, expected_op) in [
        (json!({"group": "nope"}), 0u64, ""),
        (json!({"group": null}), 0, ""),
        (json!({"group": []}), 0, ""),
        (json!({"group": {}}), 0, ""),
        (json!({"group": {"op": "", "id": 3}}), 3, ""),
        (json!({"group": {"op": "status", "id": "x"}}), 0, "status"),
        (json!({"group": {"op": "status", "id": -1}}), 0, "status"),
        (
            json!({"group": {"op": "status", "id": 4, "params": []}}),
            4,
            "status",
        ),
        (
            json!({"group": {"op": "status", "id": 4, "params": "x"}}),
            4,
            "status",
        ),
        (json!({"group": {"op": 7, "id": 5}}), 5, ""),
        (json!({"group": {"id": 6}}), 6, ""),
    ] {
        let envelope = host
            .handle_rpc(&fixture.hub, &payload)
            .await
            .unwrap_or_else(|| panic!("group frame {payload} must answer"));
        let (code, message) = error_of(&envelope);
        assert_eq!(code, codes::INVALID_REQUEST, "{payload}");
        assert!(!message.is_empty(), "{payload}");
        assert_eq!(envelope["group"]["id"], json!(expected_id), "{payload}");
        assert_eq!(envelope["group"]["op"], json!(expected_op), "{payload}");
    }

    // The local admin path answers the same failure envelope for a payload without a group.
    let envelope = host.handle_local_admin(&json!({"jsonrpc": "2.0"})).await;
    assert_eq!(error_of(&envelope).0, codes::INVALID_REQUEST);
    // Malformed frames are protocol noise: never audited, never touch the store.
    assert!(fixture.audit_rows(10).is_empty());
    assert!(host.store().snapshot().presence.len() == 1);
}

#[tokio::test]
async fn unknown_ops_are_refused_with_the_echoed_id_and_not_audited() {
    let fixture = Fixture::new("unknownop");
    let (host, _) = fixture.open_host();
    let envelope = host
        .handle_rpc(
            &fixture.hub,
            &json!({"group": {"op": "tokens.rotate", "params": {"id": "x"}, "id": 42}}),
        )
        .await
        .expect("group frame");
    let (code, message) = error_of(&envelope);
    assert_eq!(code, codes::UNKNOWN_OP);
    assert!(message.contains("tokens.rotate"), "{message}");
    assert_eq!(envelope["group"]["op"], "tokens.rotate");
    assert_eq!(envelope["group"]["id"], 42);
    assert!(fixture.audit_rows(10).is_empty());
    // The local admin path is closed the same way.
    let envelope = host
        .handle_local_admin(&json!({"group": {"op": "admin.everything", "id": 43}}))
        .await;
    assert_eq!(error_of(&envelope).0, codes::UNKNOWN_OP);
    assert_eq!(envelope["group"]["id"], 43);
}

#[test]
fn identifier_and_name_helpers_are_strict() {
    assert!(is_peer_id(&"ab".repeat(32)));
    assert!(
        !is_peer_id(&"AB".repeat(32)),
        "uppercase hex is not canonical"
    );
    assert!(!is_peer_id(&"ab".repeat(31)));
    assert!(!is_peer_id(&"gg".repeat(32)));
    assert_eq!(normalize_group_name("  Lab  "), Some("Lab".to_owned()));
    assert_eq!(normalize_group_name("Local"), Some("Local".to_owned()));
    assert_eq!(normalize_group_name(""), None);
    assert_eq!(normalize_group_name("   "), None);
    assert_eq!(normalize_group_name("line\nbreak"), None);
    assert_eq!(normalize_group_name(&"x".repeat(65)), None);
    assert_eq!(normalize_group_name(&"x".repeat(64)), Some("x".repeat(64)));
    assert_eq!(
        normalize_group_name("Ünïcode group ✓"),
        Some("Ünïcode group ✓".to_owned())
    );
}

// ── Fresh group and migration ────────────────────────────────────────────────────────────────

#[tokio::test]
async fn fresh_group_has_only_the_host_admin_and_zero_stale_rows() {
    let fixture = Fixture::new("fresh");
    let (host, migrated) = fixture.open_host();
    assert!(migrated, "the first open creates the group store");

    let doc = host.store().snapshot();
    assert_eq!(doc.v, GROUP_VERSION);
    assert_eq!(doc.name, "Local");
    assert_eq!(doc.hub_peer_id, fixture.hub);
    assert_eq!(doc.hub_device_id, fixture.hub);
    assert_eq!(doc.roles.len(), 1, "fresh group: host admin only");
    assert_eq!(doc.roles.get(&fixture.hub), Some(&GroupRole::Admin));
    assert!(doc.join_codes.is_empty());
    assert!(doc.pairing_codes.is_empty());
    assert_eq!(doc.presence.len(), 1, "only the host's own presence row");
    assert!(doc.presence.contains_key(&fixture.hub));

    // File: 0600 on Unix, no temp file left behind, readable JSON with the contract fields.
    let path = fixture.group_file();
    assert!(path.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path)
            .expect("group.json metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "group.json is 0600");
    }
    assert!(
        !path.with_extension("json.tmp").exists(),
        "no temp file left behind"
    );
    let raw: Value = serde_json::from_str(&fixture.group_text()).expect("group.json is JSON");
    assert_eq!(raw["v"], 1);
    assert_eq!(raw["name"], "Local");
    assert_eq!(raw["hub_peer_id"], fixture.hub.as_str());
    assert_eq!(raw["hub_device_id"], fixture.hub.as_str());
    assert_eq!(raw["roles"], json!({ (fixture.hub.clone()): "admin" }));
    assert_eq!(raw["join_codes"], json!([]));
    assert_eq!(raw["pairing_codes"], json!([]));

    // Local admin status: joined, admin, total 1, online 1, with the page-facing group block.
    let status = local_ok(&host, "status", json!({})).await;
    assert_eq!(status["joined"], true);
    assert_eq!(status["role"], "admin");
    assert_eq!(status["online"], 1);
    assert_eq!(status["total"], 1);
    assert_eq!(status["version"], 1);
    assert_eq!(status["group"]["name"], "Local");
    assert_eq!(status["group"]["id"], fixture.workspace);
    assert_eq!(status["group"]["host"], fixture.hub);
    assert_eq!(status["group"]["role"], "admin");
    assert_eq!(
        status["group"]["mcp"],
        json!({"local": null, "group": null})
    );
    assert_eq!(status["hub_peer_id"], fixture.hub);
    assert_eq!(status["host_peer_id"], fixture.hub);
    assert_eq!(status["workspace_id"], fixture.workspace);
    assert_eq!(status["grant_epoch"], 1);
    let members = status["group"]["members"].as_array().expect("members");
    assert_eq!(members.len(), 1);
    assert_eq!(members[0]["id"], fixture.hub);
    assert_eq!(members[0]["role"], "admin");
    assert_eq!(members[0]["online"], true);

    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 1);
    assert_eq!(fleet["online"], 1);
    let machine = &fleet["machines"][0];
    assert_eq!(machine["id"], fixture.hub);
    assert_eq!(machine["role"], "admin");
    assert_eq!(machine["online"], true);
    assert_eq!(machine["name"], "hub");
    assert!(machine["last_seen_ms"].as_u64().is_some());
    assert!(machine["registered_at_ms"].as_u64().is_some());

    // Rename persists; a re-open returns the stored document (no re-migration, no rewrite).
    let renamed = local_ok(&host, "rename", json!({"name": "Home"})).await;
    assert_eq!(renamed["name"], "Home");
    let snapshot = host.store().snapshot();
    drop(host);
    let (reopened, migrated_again) = fixture.open_host();
    assert!(!migrated_again);
    assert_eq!(reopened.store().snapshot(), snapshot);
    assert_eq!(reopened.store().name(), "Home");

    // A device registered after the group exists is not auto-added by a later open: the seed
    // member list is only used when group.json is absent.
    drop(reopened);
    fixture.register_device_a();
    let (host, migrated_third) = fixture.open_host();
    assert!(!migrated_third);
    assert_eq!(host.store().role_of(&fixture.device_a), None);
    assert_eq!(host.store().snapshot().roles.len(), 1);
    let status = local_ok(&host, "status", json!({})).await;
    assert_eq!(
        status["total"], 1,
        "a registered non-member is not a group machine"
    );
}

#[tokio::test]
async fn migration_retains_devices_tokens_epoch_and_adds_no_fleet_rows() {
    let fixture = Fixture::new("migrate");
    fixture.register_device_a();
    fixture.register_device_b();

    // Pre-migration control facts through the real handlers (same adapter path the group uses);
    // minting a token and reading the fleet before the group exists proves migration keeps them.
    let adapter = ControlAdapter::new(fixture.control.clone());
    let before_fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .expect("control fleet");
    assert_eq!(
        before_fleet.as_array().map(Vec::len),
        Some(3),
        "hub + two device rows"
    );
    let created = adapter
        .call(
            Method::POST,
            "/tokens",
            GroupRole::Admin,
            Some(json!({
                "name": "pre-migration",
                "device_id": fixture.device_a,
                "tools": ["state.get"],
                "allow_destructive": false,
            })),
        )
        .await
        .expect("token minted before migration");
    let token_id = created["id"].as_str().expect("token id").to_owned();
    let token_secret = created["token"].as_str().expect("token secret").to_owned();
    let epoch_before = fixture.control.role().grant_epoch();
    let devices_before = fixture
        .control
        .role()
        .devices
        .lock()
        .unwrap()
        .list_for(&fixture.control.workspace_id())
        .len();

    let (host, migrated) = fixture.open_host();
    assert!(migrated);
    let doc = host.store().snapshot();
    assert_eq!(doc.name, "Local");
    assert_eq!(doc.hub_peer_id, fixture.hub);
    assert_eq!(doc.roles.len(), 3);
    assert_eq!(doc.roles[&fixture.hub], GroupRole::Admin);
    assert_eq!(doc.roles[&fixture.device_a], GroupRole::Member);
    assert_eq!(doc.roles[&fixture.device_b], GroupRole::Member);
    assert_eq!(doc.join_codes.len(), 0);
    assert_eq!(doc.pairing_codes.len(), 0);

    // Control state untouched: same fleet rows, token, epoch, devices. No fleet row added.
    let after_fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .expect("control fleet after");
    assert_eq!(
        after_fleet, before_fleet,
        "migration adds and rewrites no fleet row"
    );
    let after_tokens = adapter
        .call(Method::GET, "/tokens", GroupRole::Admin, None)
        .await
        .expect("tokens after");
    assert_eq!(after_tokens.as_array().map(Vec::len), Some(1));
    assert_eq!(after_tokens[0]["id"], token_id.as_str());
    assert_eq!(fixture.control.role().grant_epoch(), epoch_before);
    assert_eq!(
        fixture
            .control
            .role()
            .devices
            .lock()
            .unwrap()
            .list_for(&fixture.control.workspace_id())
            .len(),
        devices_before
    );

    // Group roles live only in group.json; no duplicate device rows were written anywhere.
    let raw: Value = serde_json::from_str(&fixture.group_text()).expect("group.json");
    assert_eq!(raw["hub_peer_id"], fixture.hub.as_str());
    assert_eq!(raw["roles"].as_object().map(|roles| roles.len()), Some(3));

    // Existing tokens still list and work through the group's real control adapter; no secret.
    let listed = local_ok(&host, "tokens.list", json!({})).await;
    assert_eq!(listed["tokens"].as_array().map(Vec::len), Some(1));
    assert_eq!(listed["tokens"][0]["id"], token_id.as_str());
    assert!(
        !listed.to_string().contains(&token_secret),
        "tokens.list has no secret"
    );
    assert!(listed["tokens"][0].get("token").is_none());

    // Group fleet = the same three machines, no duplicates; migrated members are not fabricated
    // online and no stale presence row was seeded for them. (One online window later the
    // control registration's last_seen is stale, so only the host is online.)
    fixture.clock.advance(60_000);
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 3);
    let rows = fleet["machines"].as_array().expect("machines");
    let mut ids: Vec<&str> = rows.iter().map(|row| row["id"].as_str().unwrap()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3, "no duplicated machines in the fleet");
    let machine_a = rows
        .iter()
        .find(|row| row["id"] == fixture.device_a.as_str())
        .expect("device_a row");
    assert_eq!(machine_a["role"], "member");
    assert_eq!(machine_a["name"], "workshop");
    assert_eq!(machine_a["version"], "2.0.0");
    assert_eq!(
        machine_a["online"], false,
        "migration seeds no stale presence"
    );
    let hub_row = rows
        .iter()
        .find(|row| row["id"] == fixture.hub.as_str())
        .expect("hub row");
    assert_eq!(hub_row["role"], "admin");
    assert_eq!(
        hub_row["online"], true,
        "hub self present through control presence"
    );
    assert_eq!(
        host.store().snapshot().presence.len(),
        1,
        "no stale presence rows for migrated devices"
    );

    // Idempotent: a second open keeps the exact document and never re-migrates a newer device.
    let snapshot = host.store().snapshot();
    drop(host);
    let newcomer = key_id(0x46);
    fixture.register(&newcomer, "newcomer", "2.0.2");
    let (reopened, migrated_again) = fixture.open_host();
    assert!(!migrated_again);
    assert_eq!(reopened.store().snapshot(), snapshot);
    assert_eq!(reopened.store().role_of(&newcomer), None);
}

#[test]
fn migration_allowlist_keeps_the_hub_and_named_rows_without_touching_control() {
    let fixture = Fixture::new("migrateallow");
    fixture.register_device_a();
    fixture.register_device_b();
    let epoch_before = fixture.control.role().grant_epoch();
    let allow = vec![fixture.hub.clone(), fixture.device_a.clone()];
    let (store, created) =
        GroupStore::open_for_control_allowing(&fixture.control, NOW0, Some(&allow))
            .expect("allowlisted migration");
    assert!(created);
    let doc = store.snapshot();
    assert_eq!(doc.roles.len(), 2);
    assert_eq!(doc.roles[&fixture.hub], GroupRole::Admin);
    assert_eq!(doc.roles[&fixture.device_a], GroupRole::Member);
    assert_eq!(doc.roles.get(&fixture.device_b), None);
    // The control store keeps every row and the epoch: the allowlist only filters the seed.
    assert_eq!(
        fixture
            .control
            .role()
            .devices
            .lock()
            .unwrap()
            .list_for(&fixture.control.workspace_id())
            .len(),
        3
    );
    assert_eq!(fixture.control.role().grant_epoch(), epoch_before);
}

#[test]
fn migration_allowlist_is_strict_and_deduplicates_ids() {
    assert_eq!(
        parse_migration_allowlist(" \t\n").expect("empty is None"),
        None
    );
    let one = key_id(0x21);
    let two = key_id(0x22);
    let raw = format!("{one}, {two},{one}");
    assert_eq!(
        parse_migration_allowlist(&raw).expect("valid allowlist"),
        Some(vec![one, two])
    );
    let error = parse_migration_allowlist("not-a-device-id").expect_err("malformed entry");
    assert!(matches!(error, StoreError::InvalidSeed(_)), "{error:?}");
}

// ── Store validation, safety and guards ──────────────────────────────────────────────────────

#[test]
fn store_open_refuses_corrupt_insecure_mismatched_and_invalid_documents() {
    let fixture = Fixture::new("storeguard");
    let control_dir = fixture.control.role().control_dir.clone();
    let path = fixture.group_file();
    let seed = GroupSeed::from_control(fixture.control.role());
    assert_eq!(seed.hub_peer_id, fixture.hub);
    assert_eq!(seed.name, "Local");
    assert_eq!(
        seed.member_ids,
        vec![fixture.hub.clone()],
        "a fresh control workspace holds only the hub's own device row"
    );

    let (store, created) = GroupStore::open(&control_dir, &seed, NOW0).expect("fresh store");
    assert!(created);
    assert_eq!(store.hub_peer_id(), fixture.hub);
    assert_eq!(store.hub_device_id(), fixture.hub);
    drop(store);

    // A second open is not a migration and never rewrites the existing file.
    let before = fixture.group_text();
    let (_, created_again) = GroupStore::open(&control_dir, &seed, NOW0 + 1).expect("reopen");
    assert!(!created_again);
    assert_eq!(
        fixture.group_text(),
        before,
        "an existing group store is not rewritten on open"
    );

    // Another hub's seed is refused: group.json belongs to this control store.
    let mismatch = GroupStore::open(&control_dir, &GroupSeed::fresh(key_id(0x55)), NOW0)
        .expect_err("hub mismatch");
    assert!(
        matches!(mismatch, StoreError::HubMismatch { .. }),
        "{mismatch:?}"
    );

    // A loose mode is refused on Unix (the file holds roles and code hashes).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).expect("chmod loose");
        let loose = GroupStore::open(&control_dir, &seed, NOW0).expect_err("loose mode");
        assert!(
            matches!(loose, StoreError::InsecurePermissions { mode: 0o644, .. }),
            "{loose:?}"
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).expect("chmod back");
    }

    // Corrupt JSON is a closed error and the file is evidence, never overwritten.
    write_private(&path, "{ not json");
    let corrupt = GroupStore::open(&control_dir, &seed, NOW0).expect_err("corrupt");
    assert!(matches!(corrupt, StoreError::Corrupt(_)), "{corrupt:?}");
    assert_eq!(
        fixture.group_text(),
        "{ not json",
        "a corrupt store is never reset"
    );

    // Structurally invalid documents are refused, never repaired.
    let good: Value = serde_json::from_str(&before).expect("valid fixture document");
    let mut cases: Vec<(&str, Value)> = Vec::new();
    let mut mutate = |label: &'static str, change: &dyn Fn(&mut Value)| {
        let mut doc = good.clone();
        change(&mut doc);
        cases.push((label, doc));
    };
    mutate("zero admins", &|doc| {
        doc["roles"] = json!({});
    });
    mutate("unsupported version", &|doc| {
        doc["v"] = json!(2);
    });
    mutate("bad hub id", &|doc| {
        doc["hub_peer_id"] = json!("not-hex");
        doc["hub_device_id"] = json!("not-hex");
    });
    mutate("hub ids disagree", &|doc| {
        doc["hub_device_id"] = json!(key_id(0x66));
    });
    mutate("hub missing from roles", &|doc| {
        // Another admin exists, so the zero-admin guard is not what refuses the document.
        doc["roles"] = json!({ key_id(0x77): "admin" });
    });
    mutate("hub demoted to member", &|doc| {
        doc["roles"] = json!({ fixture.hub.clone(): "member", key_id(0x77): "admin" });
    });
    mutate("unnormalized name", &|doc| {
        doc["name"] = json!(" Local ");
    });
    mutate("unknown role", &|doc| {
        doc["roles"] = json!({ fixture.hub.clone(): "owner" });
    });
    mutate("bad role key", &|doc| {
        doc["roles"] = json!({ "not-a-peer": "admin" });
    });
    mutate("bad code hash", &|doc| {
        doc["join_codes"] = json!([{
            "id": "0123456789abcdef",
            "code_hash": "zz",
            "expires_at_ms": NOW0 + 1,
            "used_at_ms": null,
        }]);
    });
    mutate("duplicate code id", &|doc| {
        doc["pairing_codes"] = json!([
            {"id": "0123456789abcdef", "code_hash": sha256_hex(b"one"), "expires_at_ms": NOW0 + 1, "used_at_ms": null},
            {"id": "0123456789abcdef", "code_hash": sha256_hex(b"two"), "expires_at_ms": NOW0 + 1, "used_at_ms": null},
        ]);
    });
    mutate("bad presence key", &|doc| {
        doc["presence"] = json!({"nope": {"last_seen_ms": 1}});
    });
    for (label, doc) in cases {
        write_private(&path, &serde_json::to_string(&doc).expect("serialize case"));
        let refused = GroupStore::open(&control_dir, &seed, NOW0)
            .err()
            .unwrap_or_else(|| panic!("{label} must be refused"));
        assert!(
            matches!(refused, StoreError::Corrupt(_)),
            "{label}: {refused:?}"
        );
    }

    // Bad seeds are refused before anything is written.
    let clean_dir = fixture.dir.join("clean-control");
    let bad_seed = GroupSeed::fresh("not-hex");
    assert!(matches!(
        GroupStore::open(&clean_dir, &bad_seed, NOW0),
        Err(StoreError::InvalidSeed(_))
    ));
    let mut bad_member = GroupSeed::fresh(&fixture.hub);
    bad_member.member_ids = vec!["nope".to_owned()];
    assert!(matches!(
        GroupStore::open(&clean_dir, &bad_member, NOW0),
        Err(StoreError::InvalidSeed(_))
    ));
    assert!(
        !GroupStore::path(&clean_dir).exists(),
        "a refused seed writes nothing"
    );

    // The good document opens again.
    write_private(&path, &before);
    let (store, created) = GroupStore::open(&control_dir, &seed, NOW0).expect("good store");
    assert!(!created);
    assert_eq!(store.snapshot().v, GROUP_VERSION);
}

/// The host always holds an admin role row: a document with the hub missing from `roles` or
/// demoted to member is refused as corrupt (never repaired), even when another admin exists so
/// the store is not merely down to zero admins.
#[test]
fn store_validation_requires_the_hub_to_hold_an_admin_role() {
    let fixture = Fixture::new("store-hub-admin");
    let (host, _) = fixture.open_host();
    let good = host.store().snapshot();
    validate_doc(&good).expect("the fixture document is valid");
    let other = key_id(0x77);

    let mut missing = good.clone();
    missing.roles.remove(&fixture.hub);
    missing.roles.insert(other.clone(), GroupRole::Admin);
    let refused = validate_doc(&missing).expect_err("a hub with no role row");
    assert!(
        matches!(&refused, StoreError::Corrupt(reason) if reason.contains("hub")),
        "a missing hub row names the hub: {refused:?}"
    );

    let mut member = good.clone();
    member.roles.insert(fixture.hub.clone(), GroupRole::Member);
    member.roles.insert(other, GroupRole::Admin);
    let refused = validate_doc(&member).expect_err("a hub demoted to member");
    assert!(
        matches!(
            &refused,
            StoreError::Corrupt(reason) if reason.contains("hub") && reason.contains("admin")
        ),
        "a demoted hub names the admin invariant: {refused:?}"
    );

    validate_doc(&good).expect("the unmodified document remains valid");
}

#[test]
fn failed_persist_leaves_memory_unchanged_and_success_leaves_no_temp_file() {
    let fixture = Fixture::new("atomic");
    let control_dir = fixture.control.role().control_dir.clone();
    let seed = GroupSeed::fresh(&fixture.hub);
    let (store, _) = GroupStore::open(&control_dir, &seed, NOW0).expect("store");
    let issued = store.issue_join_code(NOW0 + 1).expect("a live join code");
    let before = store.snapshot();

    // Block the atomic write's temp path with a directory: the write fails deterministically
    // even as root, and memory must keep the last persisted document.
    let blocker = control_dir.join("group.json.tmp");
    fs::create_dir(&blocker).expect("blocker dir");
    let failed = store.touch_presence(&fixture.hub, NOW0 + 5);
    assert!(matches!(failed, Err(StoreError::Io(_))), "{failed:?}");
    assert_eq!(
        store.snapshot(),
        before,
        "failed presence write leaves memory unchanged"
    );
    let failed = store.issue_join_code(NOW0 + 5);
    assert!(matches!(failed, Err(CodeError::Storage(_))), "{failed:?}");
    assert_eq!(
        store.snapshot(),
        before,
        "failed code issue leaves memory unchanged"
    );
    let failed = store.rename("Home", NOW0 + 5);
    assert!(matches!(failed, Err(StoreError::Io(_))), "{failed:?}");
    assert_eq!(
        store.snapshot(),
        before,
        "failed rename leaves memory unchanged"
    );
    let failed = store.redeem_join(&issued.code, &fixture.device_a, NOW0 + 5);
    assert!(matches!(failed, Err(CodeError::Storage(_))), "{failed:?}");
    assert_eq!(
        store.snapshot(),
        before,
        "failed join leaves memory unchanged"
    );
    let on_disk: GroupDoc = serde_json::from_str(&fixture.group_text()).expect("group.json parses");
    assert_eq!(on_disk, before, "the persisted file was never replaced");

    fs::remove_dir(&blocker).expect("unblock");
    store
        .touch_presence(&fixture.hub, NOW0 + 5)
        .expect("write works again");
    assert_eq!(store.last_seen(&fixture.hub), Some(NOW0 + 5));
    assert!(
        !control_dir.join("group.json.tmp").exists(),
        "no temp file left after a write"
    );
    let on_disk: GroupDoc = serde_json::from_str(&fixture.group_text()).expect("group.json parses");
    assert_eq!(
        on_disk,
        store.snapshot(),
        "disk and memory agree after the successful write"
    );
}

#[tokio::test]
async fn store_last_admin_and_host_protection_guards_refuse_before_mutating() {
    let fixture = Fixture::new("lastadmin");
    // A recovered/edited document whose only admin is a non-host device has no hub role row.
    // The fixed contract is that the host always holds an admin role, so this document is now
    // refused as corrupt at open and never repaired into a hostless group.
    let path = fixture.group_file();
    fs::create_dir_all(path.parent().unwrap()).expect("control dir");
    let hostless = json!({
        "v": 1,
        "name": "Local",
        "created_at_ms": NOW0,
        "updated_at_ms": NOW0,
        "hub_peer_id": fixture.hub,
        "hub_device_id": fixture.hub,
        "roles": { (fixture.device_a.clone()): "admin" },
        "join_codes": [],
        "pairing_codes": [],
        "presence": { (fixture.device_a.clone()): {"last_seen_ms": NOW0} },
    });
    write_private(
        &path,
        &serde_json::to_string(&hostless).expect("fixture doc"),
    );
    let refused = GroupStore::open_for_control(&fixture.control, NOW0)
        .expect_err("a hostless admin table is refused");
    assert!(matches!(refused, StoreError::Corrupt(_)), "{refused:?}");

    // A valid store always has the hub as an admin. Host protection refuses remove/leave before
    // any mutation; a member with no role is NotMember. (A non-host sole admin cannot exist in a
    // valid store, so the last-admin guard for that shape is tested directly on the document in
    // `group::store::tests`; the host's own last-admin refusal is HostProtected.)
    fs::remove_file(&path).expect("drop the refused fixture so a valid group can seed");
    let (store, migrated) = GroupStore::open_for_control(&fixture.control, NOW0)
        .expect("a valid store seeds after the corrupt fixture is removed");
    assert!(migrated);
    assert_eq!(store.role_of(&fixture.hub), Some(GroupRole::Admin));
    assert_eq!(store.admin_count(), 1);
    let doc = fixture.group_text();

    assert_eq!(
        store.precheck_remove(&fixture.hub),
        Err(RoleError::HostProtected)
    );
    assert_eq!(
        store.remove_role_for_admin(&fixture.hub, NOW0 + 1),
        Err(RoleError::HostProtected)
    );
    assert_eq!(
        store.precheck_leave(&fixture.hub),
        Err(RoleError::HostProtected),
        "the host machine cannot leave its own group"
    );
    assert_eq!(
        store.remove_role_for_leave(&fixture.hub, NOW0 + 1),
        Err(RoleError::HostProtected)
    );
    assert_eq!(store.precheck_remove(&fixture.device_a), Ok(None));
    assert_eq!(
        store.precheck_leave(&fixture.device_b),
        Err(RoleError::NotMember)
    );
    // Every guard refused (or answered "no role") before mutating: memory and file untouched.
    assert_eq!(store.role_of(&fixture.hub), Some(GroupRole::Admin));
    assert_eq!(fixture.group_text(), doc);
    drop(store);

    // With a second admin present, leaving is allowed for that admin; the host still cannot
    // leave, and a device that already left is no longer a member.
    fixture.register_device_b();
    let (host, _) = fixture.open_host();
    let pair = local_ok(&host, "pair", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let promoted = expect_ok(
        &host,
        &fixture.device_b,
        "pair.redeem",
        json!({"code": pair}),
    )
    .await;
    assert_eq!(promoted["role"], "admin");
    assert_eq!(host.store().admin_count(), 2);
    // device_b (admin) leaves: the host (admin) remains.
    let left = expect_ok(&host, &fixture.device_b, "leave", json!({})).await;
    assert_eq!(left["role"], "admin");
    assert_eq!(host.store().admin_count(), 1);
    assert_eq!(host.store().role_of(&fixture.device_b), None);
    // The host is the remaining admin and can never leave; a departed member was removed from
    // the control workspace, so a second leave is refused as no longer enrolled.
    let (code, _) = expect_error(&host, &fixture.hub, "leave", json!({})).await;
    assert_eq!(code, codes::HOST_PROTECTED);
    let (code, _) = expect_error(&host, &fixture.device_b, "leave", json!({})).await;
    assert_eq!(code, codes::NOT_ENROLLED);
    assert_eq!(host.store().role_of(&fixture.hub), Some(GroupRole::Admin));
}

// ── Admission, roles and the admin gate ──────────────────────────────────────────────────────

#[tokio::test]
async fn stranger_is_denied_not_enrolled_and_a_frame_cannot_claim_another_peer() {
    let fixture = Fixture::new("stranger");
    let (host, _) = fixture.open_host();
    let stranger = key_id(0x77);
    let attempts = [
        ("status", json!({})),
        ("fleet", json!({})),
        ("audit", json!({})),
        ("epoch", json!({})),
        ("heartbeat", json!({})),
        ("join", json!({"code": "00".repeat(16)})),
        ("pair.redeem", json!({"code": "00".repeat(16)})),
        ("tokens.list", json!({})),
        (
            "mcp",
            json!({
                "device": fixture.device_a,
                "request": {"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
                "page": true,
            }),
        ),
    ];
    for (op, params) in &attempts {
        // The frame claims the hub's identity and admin role; neither is consulted.
        let payload = json!({
            "group": {"op": op, "params": params, "id": 21},
            "peer": fixture.hub,
            "claimed_peer": fixture.hub,
            "role": "admin",
        });
        let envelope = host
            .handle_rpc(&stranger, &payload)
            .await
            .expect("group frame answers");
        let (code, message) = error_of(&envelope);
        assert_eq!(code, codes::NOT_ENROLLED, "{op}");
        assert!(!message.is_empty(), "{op}");
        assert_eq!(envelope["group"]["op"], *op);
        assert_eq!(envelope["group"]["id"], 21);
    }
    // Each denial is one audited `denied` row naming the stranger; no presence, no role, no code spent.
    let rows = fixture.audit_rows(100);
    assert_eq!(
        rows.len(),
        attempts.len(),
        "one denied row per attempt: {rows:?}"
    );
    for row in &rows {
        assert_eq!(row["kind"], "denied");
        assert_eq!(row["detail"], codes::NOT_ENROLLED);
        assert_eq!(row["device_id"], stranger.as_str());
        assert_eq!(row["status"], 403);
    }
    assert!(
        host.store().last_seen(&stranger).is_none(),
        "strangers never earn presence"
    );
    assert!(host.store().role_of(&stranger).is_none());
    assert_eq!(host.store().snapshot().presence.len(), 1);
    assert!(host.store().snapshot().join_codes.is_empty());
}

#[tokio::test]
async fn registered_non_member_sees_joined_false_and_bootstrap_ops_work() {
    let fixture = Fixture::new("nonmember");
    let (host, _) = fixture.open_host();
    // device_b registers in the control workspace after the group exists: registered, no role.
    fixture.register_device_b();

    let status = result_of(&call(&host, &fixture.device_b, "status", json!({})).await);
    assert_eq!(status, json!({"joined": false, "registered": true}));
    assert_eq!(
        host.store().last_seen(&fixture.device_b),
        Some(NOW0),
        "an authenticated registered call bumps presence even before membership"
    );

    // Every member/admin op is refused not_a_member; nothing is audited as admin_required.
    for (op, params) in [
        ("fleet", json!({})),
        ("audit", json!({})),
        ("epoch", json!({})),
        ("heartbeat", json!({})),
        ("leave", json!({})),
        (
            "mcp",
            json!({"device": fixture.device_b, "request": {}, "page": true}),
        ),
        ("tokens.list", json!({})),
        (
            "tokens.create",
            json!({"name": "x", "device_id": fixture.device_b, "tools": ["state.get"]}),
        ),
        ("tokens.revoke", json!({"id": "a".repeat(64)})),
        ("enroll", json!({})),
        ("pair", json!({})),
        ("rename", json!({"name": "Nope"})),
        ("machines.remove", json!({"device": fixture.device_b})),
    ] {
        let (code, _) = expect_error(&host, &fixture.device_b, op, params).await;
        assert_eq!(code, codes::NOT_A_MEMBER, "{op}");
    }
    assert_eq!(fixture.audit_count("denied"), 13);
    assert!(host.store().snapshot().join_codes.is_empty());
    assert!(host.store().snapshot().pairing_codes.is_empty());
    assert_eq!(host.store().role_of(&fixture.device_b), None);

    // A registered non-member is not in the group's fleet page.
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 1);
    assert!(fleet["machines"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["id"] != fixture.device_b.as_str()));

    // A pairing code promotes a registered non-member directly to admin (allowed bootstrap op).
    let pair = local_ok(&host, "pair", json!({})).await;
    let pair_code = pair["code"].as_str().expect("pairing code").to_owned();
    let promoted = expect_ok(
        &host,
        &fixture.device_b,
        "pair.redeem",
        json!({"code": pair_code}),
    )
    .await;
    assert_eq!(promoted, json!({"role": "admin"}));
    assert_eq!(
        host.store().role_of(&fixture.device_b),
        Some(GroupRole::Admin)
    );
    assert_eq!(fixture.audit_count("group.role"), 1);
    let row = fixture
        .audit_rows(200)
        .into_iter()
        .find(|row| row["kind"] == "group.role")
        .expect("role audit row");
    assert_eq!(row["device_id"], fixture.device_b.as_str());
    assert_eq!(row["detail"], "admin");
    assert_eq!(
        row["actor"],
        Value::Null,
        "the caller had no role before promotion"
    );
    let status = result_of(&call(&host, &fixture.device_b, "status", json!({})).await);
    assert_eq!(status["joined"], true);
    assert_eq!(status["role"], "admin");
    assert_eq!(status["total"], 2);
}

#[tokio::test]
async fn member_reads_work_and_every_admin_op_is_refused_before_control() {
    let fixture = Fixture::new("gates");
    fixture.register_device_a();
    let (host, _) = fixture.open_host(); // device_a is a migrated member
    let peer = fixture.device_a.as_str();

    // Member-allowed ops.
    let status = expect_ok(&host, peer, "status", json!({})).await;
    assert_eq!(status["joined"], true);
    assert_eq!(status["role"], "member");
    assert_eq!(status["total"], 2);
    let fleet = expect_ok(&host, peer, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 2);
    let audit = expect_ok(&host, peer, "audit", json!({"limit": 5})).await;
    assert!(audit["lines"].is_array());
    let epoch = expect_ok(&host, peer, "epoch", json!({})).await;
    assert_eq!(epoch["epoch"], 1);
    let beat = expect_ok(&host, peer, "heartbeat", json!({})).await;
    assert_eq!(beat["ok"], true);
    assert_eq!(beat["online"], true);
    assert_eq!(beat["last_seen_ms"], NOW0);
    assert_eq!(host.store().last_seen(peer), Some(NOW0));

    // Admin ops: every one refused with admin_required BEFORE the control adapter runs.
    let before_tokens = local_ok(&host, "tokens.list", json!({})).await["tokens"]
        .as_array()
        .map(Vec::len);
    let before_name = host.store().name();
    let before_epoch = fixture.control.role().grant_epoch();
    let before_devices = fixture
        .control
        .role()
        .devices
        .lock()
        .unwrap()
        .list_for(&fixture.control.workspace_id())
        .len();
    let denied_before = fixture.audit_count("denied");
    let admin_ops = [
        ("tokens.list", json!({})),
        (
            "tokens.create",
            json!({"name": "nope", "device_id": fixture.device_a, "tools": ["state.get"], "allow_destructive": false}),
        ),
        ("tokens.revoke", json!({"id": "a".repeat(64)})),
        ("enroll", json!({})),
        ("pair", json!({})),
        ("rename", json!({"name": "Taken"})),
        ("machines.remove", json!({"device": fixture.hub})),
    ];
    for (op, params) in &admin_ops {
        let (code, message) = expect_error(&host, peer, op, params.clone()).await;
        assert_eq!(code, codes::ADMIN_REQUIRED, "{op}");
        assert!(message.contains("admin"), "{op}: {message}");
    }
    assert_eq!(
        fixture.audit_count("denied"),
        denied_before + admin_ops.len(),
        "one denied row per refused admin op"
    );
    let denied_rows: Vec<Value> = fixture
        .audit_rows(200)
        .into_iter()
        .filter(|row| row["kind"] == "denied")
        .collect();
    assert!(denied_rows
        .iter()
        .all(|row| row["detail"] == codes::ADMIN_REQUIRED
            && row["device_id"] == peer
            && row["actor"] == "member"
            && row["status"] == 403));

    // Control state untouched: no token minted, name/epoch/devices unchanged, no code issued.
    assert_eq!(
        local_ok(&host, "tokens.list", json!({})).await["tokens"]
            .as_array()
            .map(Vec::len),
        before_tokens
    );
    assert_eq!(host.store().name(), before_name);
    assert_eq!(fixture.control.role().grant_epoch(), before_epoch);
    assert_eq!(
        fixture
            .control
            .role()
            .devices
            .lock()
            .unwrap()
            .list_for(&fixture.control.workspace_id())
            .len(),
        before_devices
    );
    assert!(host.store().snapshot().join_codes.is_empty());
    assert!(host.store().snapshot().pairing_codes.is_empty());
    // The control handlers never ran for the refusals: no `token` row, no control
    // `workspace_policy_denied` row, no `enroll` row.
    assert_eq!(fixture.audit_count("token"), 0);
    assert_eq!(fixture.audit_count("enroll"), 0);
    assert_eq!(fixture.audit_count("group.enroll"), 0);
    assert!(fixture
        .audit_rows(200)
        .iter()
        .all(|row| row["detail"] != "workspace_policy_denied"));

    // A member cannot claim admin through params or a frame field either.
    let payload = json!({
        "group": {
            "op": "tokens.create",
            "params": {"role": "admin", "name": "x", "device_id": fixture.device_a, "tools": ["state.get"]},
            "id": 3
        },
        "role": "admin",
        "peer": fixture.hub,
    });
    let envelope = host.handle_rpc(peer, &payload).await.expect("group frame");
    assert_eq!(error_of(&envelope).0, codes::ADMIN_REQUIRED);
}

#[tokio::test]
async fn hub_admin_runs_the_full_group_lifecycle() {
    let fixture = Fixture::new("lifecycle");
    fixture.register_device_a();
    let (host, _) = fixture.open_host();

    // The hub's own peer id over the mesh is the admin too.
    let status = expect_ok(&host, &fixture.hub, "status", json!({})).await;
    assert_eq!(status["role"], "admin");
    assert_eq!(status["total"], 2);

    // Rename: trimmed, persisted, audited once.
    let renamed = expect_ok(
        &host,
        &fixture.hub,
        "rename",
        json!({"name": "  Lab Group  "}),
    )
    .await;
    assert_eq!(renamed, json!({"name": "Lab Group"}));
    assert_eq!(host.store().name(), "Lab Group");
    assert_eq!(fixture.audit_count("group.rename"), 1);

    // Tokens: the real control handlers through the adapter; the secret appears once, in the
    // create answer only.
    let created = expect_ok(
        &host,
        &fixture.hub,
        "tokens.create",
        json!({
            "name": "fleet",
            "device_ids": [fixture.hub, fixture.device_a],
            "tools": ["state.get"],
            "allow_destructive": false,
        }),
    )
    .await;
    let token = created["token"]
        .as_str()
        .expect("token plaintext")
        .to_owned();
    assert!(token.starts_with("srm_"), "{token}");
    let token_id = created["id"].as_str().expect("token id").to_owned();
    assert_eq!(created["name"], "fleet");
    assert_eq!(created["kind"], "fleet");
    let listed = expect_ok(&host, &fixture.hub, "tokens.list", json!({})).await;
    let tokens = listed["tokens"].as_array().expect("tokens list");
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0]["id"], token_id.as_str());
    assert!(
        tokens[0].get("token").is_none(),
        "the list never carries the secret"
    );
    assert!(tokens[0].get("token_hash").is_none());
    assert!(!listed.to_string().contains(&token));
    let revoked = expect_ok(
        &host,
        &fixture.hub,
        "tokens.revoke",
        json!({"id": token_id}),
    )
    .await;
    assert_eq!(revoked, json!({"revoked": true, "id": token_id}));
    let listed = expect_ok(&host, &fixture.hub, "tokens.list", json!({})).await;
    assert!(listed["tokens"].as_array().unwrap().is_empty());

    // Rename validation through the mesh admin path.
    for (params, expected) in [
        (json!({}), codes::INVALID_REQUEST),
        (json!({"name": 7}), codes::INVALID_REQUEST),
        (json!({"name": ""}), codes::INVALID_NAME),
        (json!({"name": "   "}), codes::INVALID_NAME),
        (json!({"name": "x".repeat(65)}), codes::INVALID_NAME),
        (json!({"name": "line\nbreak"}), codes::INVALID_NAME),
    ] {
        let (code, _) = expect_error(&host, &fixture.hub, "rename", params).await;
        assert_eq!(code, expected);
    }
    assert_eq!(
        host.store().name(),
        "Lab Group",
        "invalid renames change nothing"
    );
    assert_eq!(
        fixture.audit_count("group.rename"),
        1,
        "invalid renames write no audit row"
    );

    // Epoch/custody facts.
    let epoch = expect_ok(&host, &fixture.hub, "epoch", json!({})).await;
    assert_eq!(epoch["epoch"], 1);
    assert_eq!(epoch["grant_epoch"], 1);
    assert_eq!(epoch["state"], "active");
    assert_eq!(epoch["custody"], "host");
    assert_eq!(epoch["updated_at_ms"], NOW0);
    assert_eq!(epoch["workspace_id"], fixture.workspace);
    assert_eq!(epoch["hub_peer_id"], fixture.hub);
    assert_eq!(epoch["revoked_peers"], 0);
    assert_eq!(
        epoch["revocation_epoch"],
        Value::Null,
        "no revocation snapshot yet"
    );

    // Group rows and control rows share the one audit index; no code or token leaks.
    let rows = fixture.audit_rows(200);
    let kinds: Vec<&str> = rows.iter().filter_map(|row| row["kind"].as_str()).collect();
    for expected in ["group.rename", "token", "token_revoke", "group.enroll"] {
        if expected == "group.enroll" {
            continue;
        }
        assert!(kinds.contains(&expected), "missing {expected}: {kinds:?}");
    }
    let everything = format!("{rows:?}{}", fixture.group_text());
    assert!(
        !everything.contains(&token),
        "token secret leaked into audit or store"
    );
}

#[tokio::test]
async fn local_admin_calls_are_in_process_admin_and_audited_as_admin() {
    let fixture = Fixture::new("local");
    let (host, _) = fixture.open_host();

    // No mesh peer needed: the host's own page calls in-process.
    let status = local_ok(&host, "status", json!({})).await;
    assert_eq!(status["joined"], true);
    assert_eq!(status["role"], "admin");
    let renamed = local_ok(&host, "rename", json!({"name": "Home Lab"})).await;
    assert_eq!(renamed, json!({"name": "Home Lab"}));
    let row = fixture
        .audit_rows(50)
        .into_iter()
        .find(|row| row["kind"] == "group.rename")
        .expect("rename audit row");
    assert_eq!(row["actor"], "admin");
    assert_eq!(row["detail"], "Home Lab");
    assert_eq!(row["device_id"], Value::Null);
    assert_eq!(row["status"], 200);

    // `handle_local_admin_op` is the same dispatch with id 0 and the same envelope.
    let envelope = host.handle_local_admin_op("heartbeat", json!({})).await;
    assert_eq!(envelope["group"]["ok"], true);
    assert_eq!(envelope["group"]["op"], "heartbeat");
    assert_eq!(envelope["group"]["id"], 0);
    assert_eq!(envelope["group"]["result"]["online"], true);

    // Local admin runs the real control handlers too.
    let listed = local_ok(&host, "tokens.list", json!({})).await;
    assert_eq!(listed["tokens"], json!([]));
    // Local admin refreshes the host's own presence row.
    assert_eq!(host.store().last_seen(&fixture.hub), Some(NOW0));
}

// ── Join and pairing codes ───────────────────────────────────────────────────────────────────

#[tokio::test]
async fn join_code_is_single_use_expiring_hashed_and_bounded() {
    let fixture = Fixture::new("joincode");
    let (host, _) = fixture.open_host();
    fixture.register_device_b();

    let enrolled = local_ok(&host, "enroll", json!({})).await;
    let code = enrolled["code"].as_str().expect("join code").to_owned();
    assert_eq!(code.len(), 32, "16 random bytes as lowercase hex");
    assert!(code
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
    assert_eq!(enrolled["expires_at_ms"], json!(NOW0 + JOIN_CODE_TTL_MS));

    // Wrong code: one closed code, denied audit, code stays live, caller stays a non-member.
    let (error, message) = expect_error(
        &host,
        &fixture.device_b,
        "join",
        json!({"code": "f".repeat(32)}),
    )
    .await;
    assert_eq!(error, codes::INVALID_CODE);
    assert!(!message.is_empty());
    assert_eq!(fixture.audit_count("denied"), 1);
    assert!(host.store().role_of(&fixture.device_b).is_none());

    // Only the hash is on disk; the plaintext code never is.
    let text = fixture.group_text();
    assert!(
        !text.contains(&code),
        "group.json must not hold the plaintext code"
    );
    assert!(text.contains(&sha256_hex(code.as_bytes())));
    let doc = host.store().snapshot();
    assert_eq!(doc.join_codes.len(), 1);
    assert_eq!(doc.join_codes[0].expires_at_ms, NOW0 + JOIN_CODE_TTL_MS);
    assert_eq!(doc.join_codes[0].used_at_ms, None);
    assert_eq!(doc.join_codes[0].code_hash, sha256_hex(code.as_bytes()));

    // Good code: joins as member; role, presence and `used_at_ms` land in the same write.
    let joined = expect_ok(&host, &fixture.device_b, "join", json!({"code": code})).await;
    assert_eq!(joined["joined"], true);
    assert_eq!(joined["role"], "member");
    assert_eq!(joined["group"]["name"], "Local");
    assert_eq!(joined["group"]["host"], fixture.hub);
    assert_eq!(joined["group"]["id"], fixture.workspace);
    assert_eq!(joined["hub_peer_id"], fixture.hub);
    assert_eq!(joined["workspace_id"], fixture.workspace);
    assert_eq!(joined["grant_epoch"], 1);
    assert_eq!(
        host.store().role_of(&fixture.device_b),
        Some(GroupRole::Member)
    );
    assert_eq!(
        host.store().last_seen(&fixture.device_b),
        Some(NOW0),
        "join sets presence"
    );
    let doc = host.store().snapshot();
    assert_eq!(doc.join_codes[0].used_at_ms, Some(NOW0));
    assert_eq!(fixture.audit_count("group.join"), 1);
    let row = fixture
        .audit_rows(50)
        .into_iter()
        .find(|row| row["kind"] == "group.join")
        .expect("join audit row");
    assert_eq!(row["device_id"], fixture.device_b.as_str());
    assert_eq!(row["detail"], "member");
    assert_eq!(row["actor"], "member");

    // Single use: another device cannot replay the spent code.
    let third = key_id(0x47);
    fixture.register(&third, "third", "2.0.2");
    let (error, _) = expect_error(&host, &third, "join", json!({"code": code})).await;
    assert_eq!(error, codes::INVALID_CODE);
    assert_eq!(host.store().role_of(&third), None);

    // Idempotent for an existing member: no code needed, no second audit row, role unchanged.
    let again = expect_ok(&host, &fixture.device_b, "join", json!({})).await;
    assert_eq!(again["joined"], true);
    assert_eq!(again["role"], "member");
    let again = expect_ok(&host, &fixture.device_b, "join", json!({"code": "ignored"})).await;
    assert_eq!(again["joined"], true);
    assert_eq!(
        fixture.audit_count("group.join"),
        1,
        "an idempotent join is not audited"
    );
    assert_eq!(
        host.store().role_of(&fixture.device_b),
        Some(GroupRole::Member)
    );

    // A missing code for a non-member is a bad request, not a code attempt; nothing is audited.
    let denied_before = fixture.audit_count("denied");
    let (error, _) = expect_error(&host, &third, "join", json!({})).await;
    assert_eq!(error, codes::INVALID_REQUEST);
    let (error, _) = expect_error(&host, &third, "join", json!({"code": "  "})).await;
    assert_eq!(error, codes::INVALID_REQUEST);
    assert_eq!(fixture.audit_count("denied"), denied_before);

    // Expiry: a fresh code is invalid once its TTL has passed and grants nothing.
    let expiring = local_ok(&host, "enroll", json!({})).await;
    let expiring_code = expiring["code"].as_str().unwrap().to_owned();
    fixture.clock.advance(JOIN_CODE_TTL_MS + 1);
    let (error, _) = expect_error(&host, &third, "join", json!({"code": expiring_code})).await;
    assert_eq!(error, codes::INVALID_CODE);
    assert_eq!(host.store().role_of(&third), None);
    assert_eq!(
        host.store()
            .snapshot()
            .join_codes
            .iter()
            .find(|row| row.code_hash == sha256_hex(expiring_code.as_bytes()))
            .map(|row| row.used_at_ms),
        Some(None),
        "an expired code is never marked used"
    );

    // Bound: at most MAX_LIVE_JOIN_CODES live codes; the next issue is refused without a write.
    for _ in 0..MAX_LIVE_JOIN_CODES {
        local_ok(&host, "enroll", json!({})).await;
    }
    let snapshot = host.store().snapshot();
    let (error, _) = local_error(&host, "enroll", json!({})).await;
    assert_eq!(error, codes::TOO_MANY_CODES);
    assert_eq!(
        host.store().snapshot(),
        snapshot,
        "a refused issue changes nothing"
    );
}

#[tokio::test]
async fn pairing_promotes_single_use_expiring_and_is_admin_only() {
    let fixture = Fixture::new("pair");
    fixture.register_device_a();
    let (host, _) = fixture.open_host(); // device_a is a migrated member

    // A member cannot issue a pairing code; the refusal is audited and nothing is issued.
    let (error, _) = expect_error(&host, &fixture.device_a, "pair", json!({})).await;
    assert_eq!(error, codes::ADMIN_REQUIRED);
    assert!(host.store().snapshot().pairing_codes.is_empty());
    assert_eq!(fixture.audit_count("denied"), 1);

    let pair = local_ok(&host, "pair", json!({})).await;
    let code = pair["code"].as_str().expect("pairing code").to_owned();
    assert_eq!(code.len(), 32);
    assert_eq!(pair["expires_at_ms"], json!(NOW0 + PAIR_CODE_TTL_MS));
    assert!(
        !fixture.group_text().contains(&code),
        "pairing code hash only"
    );
    assert!(fixture.group_text().contains(&sha256_hex(code.as_bytes())));
    assert_eq!(fixture.audit_count("group.pair"), 1);

    // Kinds do not cross: a join code cannot be redeemed as a pairing code, and vice versa.
    let join_code = local_ok(&host, "enroll", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let (error, _) = expect_error(
        &host,
        &fixture.device_a,
        "pair.redeem",
        json!({"code": join_code}),
    )
    .await;
    assert_eq!(error, codes::INVALID_CODE);
    fixture.register_device_b();
    let (error, _) = expect_error(
        &host,
        &fixture.device_b,
        "join",
        json!({"code": code.clone()}),
    )
    .await;
    assert_eq!(error, codes::INVALID_CODE);
    assert_eq!(host.store().role_of(&fixture.device_b), None);

    // Member redeems: admin role, code spent, one role audit row naming the caller.
    let promoted = expect_ok(
        &host,
        &fixture.device_a,
        "pair.redeem",
        json!({"code": code}),
    )
    .await;
    assert_eq!(promoted, json!({"role": "admin"}));
    assert_eq!(
        host.store().role_of(&fixture.device_a),
        Some(GroupRole::Admin)
    );
    assert_eq!(
        host.store().snapshot().pairing_codes[0].used_at_ms,
        Some(NOW0)
    );
    assert_eq!(fixture.audit_count("group.role"), 1);
    let row = fixture
        .audit_rows(100)
        .into_iter()
        .find(|row| row["kind"] == "group.role")
        .expect("role audit row");
    assert_eq!(row["device_id"], fixture.device_a.as_str());
    assert_eq!(row["detail"], "admin");
    assert_eq!(
        row["actor"], "member",
        "the role at call time, before promotion"
    );

    // The new admin can run admin ops immediately.
    let listed = expect_ok(&host, &fixture.device_a, "tokens.list", json!({})).await;
    assert_eq!(listed["tokens"], json!([]));

    // Single use: the spent code cannot be replayed by another device.
    let (error, _) = expect_error(
        &host,
        &fixture.device_b,
        "pair.redeem",
        json!({"code": code}),
    )
    .await;
    assert_eq!(error, codes::INVALID_CODE);
    assert_eq!(host.store().role_of(&fixture.device_b), None);

    // Already-admin redemption is idempotent and does NOT consume the fresh code.
    let fresh = local_ok(&host, "pair", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let again = expect_ok(
        &host,
        &fixture.device_a,
        "pair.redeem",
        json!({"code": fresh}),
    )
    .await;
    assert_eq!(again, json!({"role": "admin"}));
    assert_eq!(
        fixture.audit_count("group.role"),
        1,
        "no audit row when the role did not change"
    );
    let live = host
        .store()
        .snapshot()
        .pairing_codes
        .into_iter()
        .find(|row| row.code_hash == sha256_hex(fresh.as_bytes()))
        .expect("fresh pairing code row");
    assert_eq!(
        live.used_at_ms, None,
        "the fresh code stays live for its target"
    );

    // A registered non-member can redeem it: admin.
    let promoted_b = expect_ok(
        &host,
        &fixture.device_b,
        "pair.redeem",
        json!({"code": fresh}),
    )
    .await;
    assert_eq!(promoted_b, json!({"role": "admin"}));
    assert_eq!(
        host.store().role_of(&fixture.device_b),
        Some(GroupRole::Admin)
    );
    assert_eq!(fixture.audit_count("group.role"), 2);
    assert_eq!(host.store().admin_count(), 3);

    // Expiry: a code issued then left past its TTL is invalid and grants nothing.
    let expiring = local_ok(&host, "pair", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let fresh_peer = key_id(0x48);
    fixture.register(&fresh_peer, "fourth", "2.0.3");
    fixture.clock.advance(PAIR_CODE_TTL_MS + 1);
    let (error, _) =
        expect_error(&host, &fresh_peer, "pair.redeem", json!({"code": expiring})).await;
    assert_eq!(error, codes::INVALID_CODE);
    assert_eq!(host.store().role_of(&fresh_peer), None);

    // Bound: at most MAX_LIVE_PAIR_CODES live pairing codes.
    for _ in 0..MAX_LIVE_PAIR_CODES {
        local_ok(&host, "pair", json!({})).await;
    }
    let snapshot = host.store().snapshot();
    let (error, _) = local_error(&host, "pair", json!({})).await;
    assert_eq!(error, codes::TOO_MANY_CODES);
    assert_eq!(
        host.store().snapshot(),
        snapshot,
        "a refused issue changes nothing"
    );
}

// ── Host protections, removal and leave ──────────────────────────────────────────────────────

#[tokio::test]
async fn host_is_protected_and_admin_removal_leaves_the_host_as_admin() {
    let fixture = Fixture::new("hostguard");
    fixture.register_device_a();
    let (host, _) = fixture.open_host(); // hub admin, device_a member

    // The host cannot leave its own group (local admin path), even though it is an admin.
    let (code, message) = local_error(&host, "leave", json!({})).await;
    assert_eq!(code, codes::HOST_PROTECTED);
    assert!(message.contains("host"), "{message}");
    assert_eq!(host.store().role_of(&fixture.hub), Some(GroupRole::Admin));
    assert_eq!(fixture.audit_count("group.leave"), 0);
    assert_eq!(fixture.audit_count("group.machine.remove"), 0);
    assert_eq!(
        fixture.control.role().grant_epoch(),
        1,
        "no epoch bump on a refused leave"
    );

    // Pair device_a to admin; it still cannot remove the host, nor can it demote it.
    let pair = local_ok(&host, "pair", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    expect_ok(
        &host,
        &fixture.device_a,
        "pair.redeem",
        json!({"code": pair}),
    )
    .await;
    assert_eq!(
        host.store().role_of(&fixture.device_a),
        Some(GroupRole::Admin)
    );
    let (code, _) = expect_error(
        &host,
        &fixture.device_a,
        "machines.remove",
        json!({"device": fixture.hub}),
    )
    .await;
    assert_eq!(code, codes::HOST_PROTECTED);
    let (code, _) = expect_error(&host, &fixture.hub, "leave", json!({})).await;
    assert_eq!(code, codes::HOST_PROTECTED);
    assert_eq!(
        host.store().role_of(&fixture.hub),
        Some(GroupRole::Admin),
        "the host stays admin"
    );
    assert_eq!(
        fixture.audit_count("group.machine.remove"),
        0,
        "no removal happened"
    );
    assert_eq!(fixture.audit_count("group.leave"), 0);
    assert_eq!(fixture.control.role().grant_epoch(), 1, "no epoch bump");

    // The paired admin can remove a plain member (device_b) — allowed because the host remains admin.
    fixture.register_device_b();
    let enrolled = local_ok(&host, "enroll", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    expect_ok(&host, &fixture.device_b, "join", json!({"code": enrolled})).await;
    assert_eq!(
        host.store().role_of(&fixture.device_b),
        Some(GroupRole::Member)
    );
    let removed = expect_ok(
        &host,
        &fixture.device_a,
        "machines.remove",
        json!({"device": fixture.device_b}),
    )
    .await;
    assert_eq!(removed["removed"], fixture.device_b);
    assert_eq!(removed["role"], "member");
    assert_eq!(removed["control_removed"], true);
    assert_eq!(host.store().role_of(&fixture.device_b), None);
    assert_eq!(
        fixture.control.role().grant_epoch(),
        2,
        "control removal bumped the epoch"
    );

    // Removing the other admin (device_a) is allowed because the host is still an admin; the
    // host is then the sole admin and no other admin can leave or be removed.
    let removed = expect_ok(
        &host,
        &fixture.hub,
        "machines.remove",
        json!({"device": fixture.device_a}),
    )
    .await;
    assert_eq!(removed["removed"], fixture.device_a);
    assert_eq!(removed["role"], "admin");
    assert_eq!(removed["control_removed"], true);
    assert_eq!(host.store().role_of(&fixture.device_a), None);
    assert_eq!(host.store().admin_count(), 1);
    assert_eq!(host.store().role_of(&fixture.hub), Some(GroupRole::Admin));
    assert_eq!(fixture.audit_count("group.machine.remove"), 2);
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 1);
    assert_eq!(fleet["machines"][0]["id"], fixture.hub);
    // The removed admin's own token/identity is gone from the control workspace too.
    let adapter = ControlAdapter::new(fixture.control.clone());
    let fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .unwrap();
    assert_eq!(
        fleet.as_array().map(Vec::len),
        Some(1),
        "only the hub device row remains"
    );
}

#[tokio::test]
async fn removing_a_machine_removes_the_device_revokes_tokens_and_bumps_the_epoch() {
    let fixture = Fixture::new("remove");
    fixture.register_device_a();
    let (host, _) = fixture.open_host(); // hub admin, device_a member

    // Mint a token for device_a through the group's admin path; its secret appears once.
    let created = local_ok(
        &host,
        "tokens.create",
        json!({"name": "for-a", "device_id": fixture.device_a, "tools": ["state.get"], "allow_destructive": false}),
    )
    .await;
    let token_id = created["id"].as_str().expect("token id").to_owned();
    let token_secret = created["token"].as_str().expect("token secret").to_owned();
    let epoch_before = fixture.control.role().grant_epoch();

    let removed = local_ok(
        &host,
        "machines.remove",
        json!({"device": fixture.device_a}),
    )
    .await;
    assert_eq!(removed["removed"], fixture.device_a);
    assert_eq!(removed["role"], "member");
    assert_eq!(removed["control_removed"], true);
    let epoch_after = fixture.control.role().grant_epoch();
    assert_eq!(
        epoch_after,
        epoch_before + 1,
        "control removal bumps the workspace epoch"
    );
    assert_eq!(removed["grant_epoch"], epoch_after);

    // Group role and presence gone; control device row gone; token revoked; peer revoked.
    assert_eq!(host.store().role_of(&fixture.device_a), None);
    assert!(host.store().last_seen(&fixture.device_a).is_none());
    let adapter = ControlAdapter::new(fixture.control.clone());
    let fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .unwrap();
    assert!(fleet
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["id"] != fixture.device_a.as_str()));
    let tokens = adapter
        .call(Method::GET, "/tokens", GroupRole::Admin, None)
        .await
        .unwrap();
    assert!(tokens
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["id"] != token_id.as_str()));

    // The removed device is refused as not enrolled (no role, no device row, revoked peer).
    let (code, _) = expect_error(&host, &fixture.device_a, "status", json!({})).await;
    assert_eq!(code, codes::NOT_ENROLLED);

    // Group fleet is back to the host; the audit row names the removed device and detail.
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 1);
    let row = fixture
        .audit_rows(200)
        .into_iter()
        .find(|row| row["kind"] == "group.machine.remove")
        .expect("remove audit row");
    assert_eq!(row["device_id"], fixture.device_a.as_str());
    assert_eq!(row["detail"], "removed");
    assert_eq!(row["actor"], "admin");
    assert_eq!(row["status"], 200);
    // Control handler rows are present too (one token_revoke for the revoked token).
    assert!(fixture
        .audit_rows(200)
        .iter()
        .any(|row| row["kind"] == "token_revoke" && row["device_id"] == fixture.device_a.as_str()));
    // The revoked token secret never appears in the audit index or the group store.
    let everything = format!("{:?}{}", fixture.audit_rows(200), fixture.group_text());
    assert!(!everything.contains(&token_secret));

    // Epoch facts now carry the signed revocation snapshot for the removed peer.
    let snapshot = fixture
        .control
        .role()
        .revocation_snapshot()
        .expect("revocation snapshot after removal");
    assert_eq!(snapshot.peers, vec![fixture.device_a.clone()]);
    let epoch = local_ok(&host, "epoch", json!({})).await;
    assert_eq!(epoch["revocation_epoch"], snapshot.revocation_epoch);
    assert_eq!(epoch["revoked_peers"], 1);
    assert_eq!(epoch["epoch"], epoch_after);

    // A status read by the remaining admin reflects the new epoch.
    let status = local_ok(&host, "status", json!({})).await;
    assert_eq!(status["grant_epoch"], epoch_after);
    assert_eq!(status["total"], 1);
}

#[tokio::test]
async fn removing_a_registered_non_member_and_unknown_machines() {
    let fixture = Fixture::new("removenonmember");
    let (host, _) = fixture.open_host();
    fixture.register_device_b();

    // A registered non-member has a control device row but no group role: remove forgets the
    // device row; the group role was already absent.
    let removed = local_ok(
        &host,
        "machines.remove",
        json!({"device": fixture.device_b}),
    )
    .await;
    assert_eq!(removed["removed"], fixture.device_b);
    assert_eq!(removed["role"], Value::Null);
    assert_eq!(removed["control_removed"], true);
    let row = fixture
        .audit_rows(100)
        .into_iter()
        .find(|row| row["kind"] == "group.machine.remove")
        .expect("remove audit row");
    assert_eq!(row["detail"], "device_only");
    let adapter = ControlAdapter::new(fixture.control.clone());
    let fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .unwrap();
    assert_eq!(fleet.as_array().map(Vec::len), Some(1));

    // Unknown and malformed targets are closed no_such_machine answers: no control call, no
    // audit row, no epoch bump.
    let epoch_before = fixture.control.role().grant_epoch();
    for target in [key_id(0x79), "../etc".to_owned(), "hub".to_owned()] {
        let (code, _) = local_error(&host, "machines.remove", json!({"device": target})).await;
        assert_eq!(code, codes::NO_SUCH_MACHINE, "{target}");
    }
    let (code, _) = local_error(&host, "machines.remove", json!({})).await;
    assert_eq!(code, codes::INVALID_REQUEST);
    assert_eq!(fixture.control.role().grant_epoch(), epoch_before);
    assert_eq!(fixture.audit_count("group.machine.remove"), 1);
}

#[tokio::test]
async fn member_leave_removes_the_device_from_the_workspace_and_the_group() {
    let fixture = Fixture::new("leave");
    fixture.register_device_a();
    fixture.register_device_b();
    let (host, _) = fixture.open_host(); // a, b members; hub admin

    let epoch_before = fixture.control.role().grant_epoch();
    let left = expect_ok(&host, &fixture.device_a, "leave", json!({})).await;
    assert_eq!(left["left"], true);
    assert_eq!(left["role"], "member");
    assert_eq!(left["control_removed"], true);
    assert_eq!(left["grant_epoch"], epoch_before + 1);
    assert_eq!(fixture.control.role().grant_epoch(), epoch_before + 1);
    assert_eq!(host.store().role_of(&fixture.device_a), None);
    assert!(host.store().last_seen(&fixture.device_a).is_none());
    let adapter = ControlAdapter::new(fixture.control.clone());
    let fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .unwrap();
    assert!(
        fleet
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["id"] != fixture.device_a.as_str()),
        "leave removes the control device row (tokens revoked, epoch bumped)"
    );
    let group_fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(group_fleet["total"], 2, "host + device_b remain");
    let row = fixture
        .audit_rows(200)
        .into_iter()
        .find(|row| row["kind"] == "group.leave")
        .expect("leave audit row");
    assert_eq!(row["device_id"], fixture.device_a.as_str());
    assert_eq!(row["detail"], "member");
    assert_eq!(row["actor"], "member");
    assert_eq!(row["status"], 200);

    // A paired admin (device_b) leaving while the host is admin is allowed; it is a full
    // removal too, and the host stays as the one admin.
    let pair = local_ok(&host, "pair", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    expect_ok(
        &host,
        &fixture.device_b,
        "pair.redeem",
        json!({"code": pair}),
    )
    .await;
    let left = expect_ok(&host, &fixture.device_b, "leave", json!({})).await;
    assert_eq!(left["role"], "admin");
    assert_eq!(left["control_removed"], true);
    assert_eq!(host.store().role_of(&fixture.device_b), None);
    assert_eq!(host.store().admin_count(), 1, "the host remains the admin");
    let adapter = ControlAdapter::new(fixture.control.clone());
    let fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .unwrap();
    assert_eq!(
        fleet.as_array().map(Vec::len),
        Some(1),
        "only the host device row remains"
    );

    // A registered non-member cannot leave (not_a_member), and nothing is removed.
    let latecomer = key_id(0x49);
    fixture.register(&latecomer, "latecomer", "2.0.4");
    let epoch_before = fixture.control.role().grant_epoch();
    let (code, _) = expect_error(&host, &latecomer, "leave", json!({})).await;
    assert_eq!(code, codes::NOT_A_MEMBER);
    assert_eq!(fixture.control.role().grant_epoch(), epoch_before);
    let fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Admin, None)
        .await
        .unwrap();
    assert_eq!(
        fleet.as_array().map(Vec::len),
        Some(2),
        "the non-member device row stays"
    );

    // After leaving, the device is no longer enrolled: a further call is not_enrolled.
    let (code, _) = expect_error(&host, &fixture.device_b, "status", json!({})).await;
    assert_eq!(code, codes::NOT_ENROLLED);
}

// ── Presence and fleet merge ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn presence_tracks_authenticated_calls_and_the_online_window() {
    let fixture = Fixture::new("presence");
    fixture.register_device_a();
    let (host, _) = fixture.open_host(); // device_a is a migrated member
    let peer = fixture.device_a.as_str();

    // 60 s after migration with no call: the migrated member is offline (control last_seen is
    // old, no presence row) and no presence was fabricated.
    fixture.clock.advance(60_000);
    let fleet = local_ok(&host, "fleet", json!({})).await;
    let row_a = |fleet: &Value| {
        fleet["machines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == fixture.device_a.as_str())
            .cloned()
            .expect("device_a row")
    };
    let row = row_a(&fleet);
    assert_eq!(row["online"], false);
    assert_eq!(
        row["last_seen_ms"], NOW0,
        "the control registration last_seen"
    );
    assert_eq!(host.store().last_seen(peer), None);

    // An authenticated call bumps presence and is counted online in the same answer.
    let status = expect_ok(&host, peer, "status", json!({})).await;
    assert_eq!(status["online"], 2, "host + calling member");
    let fleet = local_ok(&host, "fleet", json!({})).await;
    let row = row_a(&fleet);
    assert_eq!(row["online"], true);
    assert_eq!(row["last_seen_ms"], NOW0 + 60_000);
    assert_eq!(host.store().last_seen(peer), Some(NOW0 + 60_000));

    // 10 s later still online; presence is persisted across a host reopen.
    fixture.clock.advance(10_000);
    drop(host);
    let (host, migrated) = fixture.open_host();
    assert!(!migrated);
    assert_eq!(host.store().last_seen(peer), Some(NOW0 + 60_000));
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(row_a(&fleet)["online"], true);

    // 60 s without a call: the 45 s window has passed -> offline; last_seen is unchanged.
    fixture.clock.advance(60_000);
    let fleet = local_ok(&host, "fleet", json!({})).await;
    let row = row_a(&fleet);
    assert_eq!(row["online"], false);
    assert_eq!(row["last_seen_ms"], NOW0 + 60_000);

    // Heartbeat bumps presence, counts as online, and is NOT audited.
    let rows_before = fixture.audit_rows(200);
    let beat = expect_ok(&host, peer, "heartbeat", json!({})).await;
    assert_eq!(
        beat,
        json!({"ok": true, "last_seen_ms": NOW0 + 130_000, "online": true})
    );
    assert_eq!(host.store().last_seen(peer), Some(NOW0 + 130_000));
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(row_a(&fleet)["online"], true);
    assert_eq!(
        fixture.audit_rows(200),
        rows_before,
        "heartbeat writes no audit row"
    );
    // A second heartbeat writes no audit row either.
    expect_ok(&host, peer, "heartbeat", json!({})).await;
    assert_eq!(fixture.audit_rows(200), rows_before);

    // A registered non-member's authenticated call also earns a presence row, without showing
    // up in the fleet or changing the member's online count.
    fixture.register_device_b();
    let status = expect_ok(&host, &fixture.device_b, "status", json!({})).await;
    assert_eq!(status, json!({"joined": false, "registered": true}));
    assert_eq!(
        host.store().last_seen(&fixture.device_b),
        Some(NOW0 + 130_000)
    );
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 2);
    assert!(fleet["machines"]
        .as_array()
        .unwrap()
        .iter()
        .all(|row| row["id"] != fixture.device_b.as_str()));
}

#[tokio::test]
async fn fleet_merges_control_names_versions_roles_and_presence() {
    let fixture = Fixture::new("fleet");
    fixture.register_device_a();
    fixture.register_device_b();
    let (host, _) = fixture.open_host(); // a, b members (migrated), hub admin

    // device_a heartbeats at NOW0 and again at NOW0+60s; then 60 s pass with no call.
    expect_ok(&host, &fixture.device_a, "heartbeat", json!({})).await;
    fixture.clock.advance(60_000);
    expect_ok(&host, &fixture.device_a, "heartbeat", json!({})).await;
    fixture.clock.advance(60_000);
    let now = fixture.now();

    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["total"], 3);
    assert_eq!(
        fleet["online"], 1,
        "only the host's control self-presence is online"
    );
    let rows = fleet["machines"].as_array().expect("machines");

    let hub_row = rows
        .iter()
        .find(|row| row["id"] == fixture.hub.as_str())
        .expect("hub row");
    assert_eq!(hub_row["role"], "admin");
    assert_eq!(hub_row["online"], true);
    assert_eq!(hub_row["name"], "hub");
    assert_eq!(hub_row["registered_at_ms"], NOW0);
    assert!(hub_row["last_seen_ms"].as_u64().is_some());

    let a_row = rows
        .iter()
        .find(|row| row["id"] == fixture.device_a.as_str())
        .expect("device_a row");
    assert_eq!(a_row["name"], "workshop");
    assert_eq!(a_row["version"], "2.0.0");
    assert_eq!(a_row["role"], "member");
    assert_eq!(a_row["registered_at_ms"], NOW0);
    assert_eq!(
        a_row["last_seen_ms"],
        now - 60_000,
        "group presence is newer than the control registration"
    );
    assert_eq!(a_row["online"], false);

    let b_row = rows
        .iter()
        .find(|row| row["id"] == fixture.device_b.as_str())
        .expect("device_b row");
    assert_eq!(b_row["name"], "laptop");
    assert_eq!(b_row["version"], "2.0.1");
    assert_eq!(b_row["role"], "member");
    assert_eq!(b_row["registered_at_ms"], NOW0);
    assert_eq!(
        b_row["last_seen_ms"], NOW0,
        "control registration last_seen when no presence"
    );
    assert_eq!(
        b_row["online"], false,
        "a migrated member that never called is offline"
    );

    // A member that calls now is online in the host's next fleet read.
    expect_ok(&host, &fixture.device_b, "heartbeat", json!({})).await;
    let fleet = local_ok(&host, "fleet", json!({})).await;
    assert_eq!(fleet["online"], 2, "host + device_b");
    let b_row = fleet["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == fixture.device_b.as_str())
        .unwrap();
    assert_eq!(b_row["online"], true);
    assert_eq!(b_row["last_seen_ms"], now);

    // A member's own status view carries the same merged fleet (members + machines).
    let status = expect_ok(&host, &fixture.device_a, "status", json!({})).await;
    assert_eq!(status["role"], "member");
    assert_eq!(status["total"], 3);
    assert_eq!(status["online"], 3, "the calling member is online too");
    assert_eq!(status["group"]["members"].as_array().map(Vec::len), Some(3));
    assert_eq!(status["machines"].as_array().map(Vec::len), Some(3));
    assert_eq!(status["group"]["role"], "member");
}

// ── Audit op ─────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn audit_op_reads_newest_range_and_day_windows_and_filters_by_device() {
    let fixture = Fixture::new("audit");
    let (host, _) = fixture.open_host();
    fixture.register_device_b();

    // Rows at NOW0: enroll (no device), join (device_b), rename (no device).
    let code = local_ok(&host, "enroll", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    expect_ok(&host, &fixture.device_b, "join", json!({"code": code})).await;
    local_ok(&host, "rename", json!({"name": "Audit Lab"})).await;
    // One row later: token for device_b (control handler, device_id = device_b).
    fixture.clock.advance(1_000);
    let created = local_ok(
        &host,
        "tokens.create",
        json!({"name": "audited", "device_id": fixture.device_b, "tools": ["state.get"], "allow_destructive": false}),
    )
    .await;
    assert_eq!(created["name"], "audited");
    let now = fixture.now();

    // Newest window: newline-first, every line carries its stored fields plus `sentence`.
    let newest = expect_ok(&host, &fixture.device_b, "audit", json!({})).await;
    assert_eq!(newest["window"], "newest");
    let lines = newest["lines"].as_array().expect("lines");
    assert!(lines.len() >= 4, "{lines:?}");
    assert_eq!(lines[0]["kind"], "token", "newest first");
    assert_eq!(lines[0]["device_id"], fixture.device_b.as_str());
    assert_eq!(lines[0]["ts_ms"], now);
    assert!(lines.iter().all(|line| line["sentence"]
        .as_str()
        .is_some_and(|sentence| !sentence.is_empty())));
    assert_eq!(newest["at_limit"], false);
    assert_eq!(newest["limit"], 100);

    // Limit and at_limit.
    let two = expect_ok(&host, &fixture.device_b, "audit", json!({"limit": 2})).await;
    assert_eq!(two["lines"].as_array().map(Vec::len), Some(2));
    assert_eq!(two["at_limit"], true);

    // Device filter: only rows naming device_b (group.join and token).
    let filtered = expect_ok(
        &host,
        &fixture.device_b,
        "audit",
        json!({"device": fixture.device_b, "limit": 50}),
    )
    .await;
    let filtered_lines = filtered["lines"].as_array().expect("filtered lines");
    assert_eq!(filtered_lines.len(), 2, "{filtered_lines:?}");
    assert!(filtered_lines
        .iter()
        .all(|line| line["device_id"] == fixture.device_b.as_str()));
    let kinds: Vec<&str> = filtered_lines
        .iter()
        .filter_map(|line| line["kind"].as_str())
        .collect();
    assert!(kinds.contains(&"group.join"));
    assert!(kinds.contains(&"token"));

    // Range window [NOW0, NOW0+1): the rows written at NOW0, not the token row at NOW0+1000.
    let range = expect_ok(
        &host,
        &fixture.device_b,
        "audit",
        json!({"window": {"from_ms": NOW0, "to_ms": NOW0 + 1}, "limit": 100}),
    )
    .await;
    assert_eq!(range["window"], "range");
    assert_eq!(range["from_ms"], NOW0);
    assert_eq!(range["to_ms"], NOW0 + 1);
    let range_lines = range["lines"].as_array().expect("range lines");
    let range_kinds: Vec<&str> = range_lines
        .iter()
        .filter_map(|line| line["kind"].as_str())
        .collect();
    assert!(range_kinds.contains(&"group.rename"), "{range_kinds:?}");
    assert!(range_kinds.contains(&"group.join"), "{range_kinds:?}");
    assert!(range_kinds.contains(&"group.enroll"), "{range_kinds:?}");
    assert!(
        !range_kinds.contains(&"token"),
        "the later token row is outside the range"
    );
    assert!(range["lines_read"].as_u64().is_some());
    assert_eq!(range["bounded"], false);
    assert_eq!(range["at_limit"], false);
    assert!(range["since_ms"].is_null() || range["since_ms"].as_u64().is_some());

    // The same range via string window + top-level from_ms/to_ms.
    let range_again = expect_ok(
        &host,
        &fixture.device_b,
        "audit",
        json!({"window": "range", "from_ms": NOW0, "to_ms": NOW0 + 1}),
    )
    .await;
    assert_eq!(range_again["lines"], range["lines"]);

    // Device filter applies to ranges too.
    let range_filtered = expect_ok(
        &host,
        &fixture.device_b,
        "audit",
        json!({"from_ms": NOW0, "to_ms": NOW0 + 1, "device": fixture.device_b}),
    )
    .await;
    assert_eq!(range_filtered["lines"].as_array().map(Vec::len), Some(1));
    assert_eq!(range_filtered["lines"][0]["kind"], "group.join");

    // Day window: the bucket counts plus the newest lines.
    let day = expect_ok(
        &host,
        &fixture.device_b,
        "audit",
        json!({"window": "day", "limit": 10}),
    )
    .await;
    assert_eq!(day["window"], "day");
    let day_facts = day["day"].as_object().expect("day facts");
    for key in [
        "client_calls",
        "failed",
        "console",
        "console_failed",
        "poll",
        "poll_failed",
        "unattributed",
        "unattributed_failed",
        "day_start_ms",
        "lines_read",
    ] {
        assert!(day_facts.contains_key(key), "day missing {key}: {day}");
    }
    assert!(day_facts["day_start_ms"].as_u64().unwrap() <= NOW0);
    assert!(day_facts["lines_read"].as_u64().unwrap() >= 4);
    assert!(day["lines"]
        .as_array()
        .is_some_and(|lines| !lines.is_empty()));
    let day_device = expect_ok(
        &host,
        &fixture.device_b,
        "audit",
        json!({"window": "day", "device": fixture.device_b}),
    )
    .await;
    assert!(day_device["day"]["client_calls"].as_u64().is_some());
    assert_eq!(day_device["lines"].as_array().map(Vec::len), Some(2));

    // Bad parameters are closed invalid_request answers and never write an audit row.
    let rows_before = fixture.audit_rows(500);
    for params in [
        json!({"limit": 0}),
        json!({"limit": 1001}),
        json!({"limit": "10"}),
        json!({"device": 7}),
        json!({"window": "bogus"}),
        json!({"window": "newest", "from_ms": NOW0, "to_ms": NOW0 + 1}),
        json!({"from_ms": NOW0}),
        json!({"from_ms": NOW0 + 10, "to_ms": NOW0 + 10}),
        json!({"window": {"from_ms": NOW0}}),
        json!({"window": "range"}),
    ] {
        let (code, _) = expect_error(&host, &fixture.device_b, "audit", params.clone()).await;
        assert_eq!(code, codes::INVALID_REQUEST, "{params}");
    }
    assert_eq!(
        fixture.audit_rows(500),
        rows_before,
        "audit reads never write rows"
    );

    // A host with no audit index attached answers audit_unavailable for every caller; other
    // ops still work.
    drop(host);
    let (host, _) = fixture.open_host_without_audit();
    let (code, _) = local_error(&host, "audit", json!({})).await;
    assert_eq!(code, codes::AUDIT_UNAVAILABLE);
    let status = local_ok(&host, "status", json!({})).await;
    assert_eq!(status["joined"], true);
}

// ── MCP hook ─────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn mcp_op_forwards_validated_calls_to_the_hook_and_defaults_unavailable() {
    let fixture = Fixture::new("mcp");
    fixture.register_device_a();

    // No hook wired: mcp is a closed unavailable error, written as one `denied` row with the
    // page-call shape (caller console, actor group:<caller>, trace); other ops work.
    let (bare, _) = fixture.open_host_without_audit();
    let (code, message) = local_error(&bare, "mcp", json!({})).await;
    assert_eq!(code, codes::MCP_UNAVAILABLE);
    assert!(!message.is_empty());
    let rows = fixture.audit_rows(20);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["kind"], "denied");
    assert_eq!(rows[0]["detail"], "mcp_unavailable");
    assert_eq!(rows[0]["caller"], "console");
    assert_eq!(rows[0]["actor"], format!("group:{}", fixture.hub));
    assert!(rows[0]["trace"]
        .as_str()
        .is_some_and(|trace| trace.len() == 32));
    drop(bare);

    // Hook wired: device_a is a migrated member; device_b is a registered non-member.
    let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"tools": [{"name": "state.get"}]}});
    let hook = RecordingHook::new(reply.clone());
    let (host, _) = fixture.open_host_with_hook(hook.clone());
    fixture.register_device_b();
    let member = fixture.device_a.as_str();

    // Page remote call: member authority, no fleet token, target + JSON-RPC request forwarded.
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    let answer = expect_ok(
        &host,
        member,
        "mcp",
        json!({"device": fixture.device_b, "request": request, "page": true}),
    )
    .await;
    assert_eq!(
        answer, reply,
        "the hook's JSON-RPC response is the result verbatim"
    );
    let calls = hook.calls();
    assert_eq!(calls.len(), 1);
    let forwarded = &calls[0];
    assert_eq!(forwarded.caller_peer_id, member);
    assert_eq!(forwarded.caller_role, GroupRole::Member);
    assert!(!forwarded.local);
    assert_eq!(forwarded.device.as_deref(), Some(fixture.device_b.as_str()));
    assert_eq!(forwarded.fleet_token, None);
    assert!(forwarded.page);
    assert_eq!(forwarded.request, request);

    // AI-client `/mcp/all` forward: page false, fleet token carried to the hook (never audited).
    let fleet_token = format!("srm_{}", "ab".repeat(16));
    expect_ok(
        &host,
        member,
        "mcp",
        json!({"device": fixture.device_b, "request": request, "fleet_token": fleet_token}),
    )
    .await;
    let calls = hook.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].fleet_token.as_deref(), Some(fleet_token.as_str()));
    assert!(!calls[1].page);
    assert_eq!(calls[1].caller_role, GroupRole::Member);

    // Local admin path: same op in-process, flagged local, admin role.
    expect_ok(
        &host,
        &fixture.hub,
        "mcp",
        json!({"device": fixture.device_b, "request": request, "page": true}),
    )
    .await;
    // (that one came over the mesh as the hub peer id; role admin, not local)
    expect_ok(
        &host,
        &fixture.hub,
        "mcp",
        json!({"device": fixture.device_b, "request": request, "page": true}),
    )
    .await;
    let envelope = local(
        &host,
        "mcp",
        json!({"device": fixture.device_b, "request": request, "page": true}),
    )
    .await;
    assert_eq!(result_of(&envelope), reply);
    let calls = hook.calls();
    assert_eq!(calls.len(), 5);
    assert!(!calls[2].local);
    assert_eq!(calls[2].caller_role, GroupRole::Admin);
    assert_eq!(calls[4].caller_peer_id, fixture.hub);
    assert_eq!(calls[4].caller_role, GroupRole::Admin);
    assert!(calls[4].local, "the local page path is flagged local");

    // Bad params: closed invalid_request answers, hook never called.
    let calls_before = hook.calls().len();
    for (params, expected) in [
        (json!({}), codes::INVALID_REQUEST),
        (
            json!({"device": "", "request": request, "page": true}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": 7, "request": request, "page": true}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": "x".repeat(129), "request": request, "page": true}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": fixture.device_b, "page": true}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": fixture.device_b, "request": [], "page": true}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": fixture.device_b, "request": request, "page": "yes"}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": fixture.device_b, "request": request, "page": true, "fleet_token": "srm_x"}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": fixture.device_b, "request": request, "page": false}),
            codes::INVALID_REQUEST,
        ),
        (
            json!({"device": fixture.device_b, "request": request, "fleet_token": "   "}),
            codes::INVALID_REQUEST,
        ),
    ] {
        let (code, _) = expect_error(&host, member, "mcp", params.clone()).await;
        assert_eq!(code, expected, "{params}");
    }
    assert_eq!(
        hook.calls().len(),
        calls_before,
        "invalid params never reach the hook"
    );

    // Registered non-member: not_a_member (hook not called).
    let (code, _) = expect_error(
        &host,
        &fixture.device_b,
        "mcp",
        json!({"device": fixture.device_b, "request": request, "page": true}),
    )
    .await;
    assert_eq!(code, codes::NOT_A_MEMBER);
    // Stranger: not_enrolled (hook not called).
    let (code, _) = expect_error(
        &host,
        &key_id(0x7a),
        "mcp",
        json!({"device": fixture.device_b, "request": request, "page": true}),
    )
    .await;
    assert_eq!(code, codes::NOT_ENROLLED);
    assert_eq!(hook.calls().len(), calls_before);
    // The fleet token never reached the audit rows or the group store.
    let everything = format!("{:?}{}", fixture.audit_rows(200), fixture.group_text());
    assert!(
        !everything.contains(&fleet_token),
        "fleet token leaked into audit/store"
    );
    // The host wrote no call row for mcp: group rows so far are only the denial rows.
    assert!(fixture
        .audit_rows(200)
        .iter()
        .all(|row| !row["kind"].as_str().unwrap_or("").starts_with("mcp")));

    // Hook failures map to the RPC failure envelope with the hook's code and message.
    let failing = RecordingHook::failing(GroupError::new(
        "fleet_token_invalid",
        "the fleet token is not valid",
    ));
    let (host, _) = fixture.open_host_with_hook(failing.clone());
    let envelope = call(
        &host,
        member,
        "mcp",
        json!({"device": fixture.device_b, "request": request, "fleet_token": "srm_bad"}),
    )
    .await;
    let (code, message) = error_of(&envelope);
    assert_eq!(code, "fleet_token_invalid");
    assert_eq!(message, "the fleet token is not valid");
    assert_eq!(failing.calls().len(), 1);
}

// ── Control adapter: real handlers, real gates, real audit ───────────────────────────────────

#[tokio::test]
async fn adapter_preserves_control_role_gates_and_audit() {
    let fixture = Fixture::new("adapter");
    let adapter = ControlAdapter::new(fixture.control.clone());

    // A group member maps to the control Operator rung: reads work, admin writes are refused by
    // the real handler's own `require_admin`, with the handler's own `denied` audit row.
    let fleet = adapter
        .call(Method::GET, "/fleet", GroupRole::Member, None)
        .await
        .expect("member/operator may read the fleet");
    assert_eq!(fleet.as_array().map(Vec::len), Some(1), "hub self row");
    let tokens = adapter
        .call(Method::GET, "/tokens", GroupRole::Member, None)
        .await
        .expect("member/operator may list tokens through the control handler");
    assert_eq!(tokens, json!([]));
    let refused = adapter
        .call(
            Method::POST,
            "/tokens",
            GroupRole::Member,
            Some(json!({"name": "nope", "device_id": fixture.hub, "tools": ["state.get"], "allow_destructive": false})),
        )
        .await
        .expect_err("the control handler's own admin gate must still refuse a member");
    assert_eq!(refused.code, "workspace_policy_denied");
    assert!(
        fixture
            .audit_rows(50)
            .iter()
            .any(|row| row["kind"] == "denied" && row["detail"] == "workspace_policy_denied"),
        "the control handler wrote its own denial row: {:?}",
        fixture.audit_rows(50)
    );
    assert_eq!(
        adapter
            .call(Method::GET, "/tokens", GroupRole::Admin, None)
            .await
            .unwrap(),
        json!([]),
        "the refused member minted nothing"
    );

    // An admin mints and revokes through the same real handlers; the audit rows are theirs.
    let created = adapter
        .call(
            Method::POST,
            "/tokens",
            GroupRole::Admin,
            Some(json!({"name": "adapter", "device_id": fixture.hub, "tools": ["state.get"], "allow_destructive": false})),
        )
        .await
        .expect("admin mints");
    let token = created["token"].as_str().expect("token").to_owned();
    assert!(token.starts_with("srm_"));
    let token_id = created["id"].as_str().expect("id").to_owned();
    adapter
        .call(
            Method::DELETE,
            &format!("/tokens/{token_id}"),
            GroupRole::Admin,
            None,
        )
        .await
        .expect("admin revokes");
    let kinds: Vec<String> = fixture
        .audit_rows(100)
        .iter()
        .filter_map(|row| row["kind"].as_str().map(str::to_owned))
        .collect();
    assert!(kinds.contains(&"token".to_owned()), "{kinds:?}");
    assert!(kinds.contains(&"token_revoke".to_owned()), "{kinds:?}");
    assert!(
        fixture
            .audit_rows(100)
            .iter()
            .all(|row| !format!("{row:?}").contains(&token)),
        "the mint secret never enters an audit row"
    );

    // Role gates and audit are the control handlers', not a shadow implementation: a malformed
    // token create body reaches the handler and comes back as a closed shape refusal or a
    // handler error, never a silent success.
    let bad = adapter
        .call(
            Method::POST,
            "/tokens",
            GroupRole::Admin,
            Some(json!({"name": "", "tools": []})),
        )
        .await
        .expect_err("the control handler refuses an empty token scope");
    assert!(
        ["device_required", "invalid_request", "name_empty"].contains(&bad.code.as_str()),
        "unexpected code {} ({})",
        bad.code,
        bad.message
    );
    assert_eq!(
        adapter
            .call(Method::GET, "/tokens", GroupRole::Admin, None)
            .await
            .unwrap(),
        json!([]),
        "no token was minted by the malformed body"
    );
}

#[tokio::test]
async fn control_error_codes_pass_through_and_token_revoke_answers_closed() {
    let fixture = Fixture::new("tokens");
    let (host, _) = fixture.open_host();
    fixture.register_device_b();

    // Control handler validation errors pass their own code and message through the group RPC.
    let (code, message) = local_error(
        &host,
        "tokens.create",
        json!({"name": "no-scope", "tools": ["state.get"]}),
    )
    .await;
    assert_eq!(code, "device_required");
    assert!(!message.is_empty());
    let (code, _) = local_error(
        &host,
        "tokens.create",
        json!({"name": "bad-tool", "device_id": fixture.hub, "tools": ["not.a.tool"]}),
    )
    .await;
    assert_eq!(code, "unknown_tool");
    let (code, _) = local_error(
        &host,
        "tokens.create",
        json!({"name": "unknown-device", "device_id": key_id(0x7b), "tools": ["state.get"]}),
    )
    .await;
    assert_eq!(code, "unknown_device");
    let (code, _) = local_error(&host, "tokens.create", json!({"name": 7})).await;
    assert_eq!(
        code,
        codes::INVALID_REQUEST,
        "a body the handler cannot parse is invalid_request"
    );

    // Tokens mint, list without secrets, revoke; a revoke of an unknown or malformed id is the
    // control route's closed 404 code and never a path trick.
    let created = local_ok(
        &host,
        "tokens.create",
        json!({"name": "one", "device_id": fixture.device_b, "tools": ["state.get"], "allow_destructive": false}),
    )
    .await;
    let token_id = created["id"].as_str().unwrap().to_owned();
    let token = created["token"].as_str().unwrap().to_owned();
    let listed = local_ok(&host, "tokens.list", json!({})).await;
    assert_eq!(listed["tokens"].as_array().map(Vec::len), Some(1));
    assert_eq!(listed["tokens"][0]["id"], token_id.as_str());
    assert!(!listed.to_string().contains(&token));
    let revoked = local_ok(&host, "tokens.revoke", json!({"id": token_id})).await;
    assert_eq!(revoked, json!({"revoked": true, "id": token_id}));
    let (code, _) = local_error(&host, "tokens.revoke", json!({"id": token_id})).await;
    assert_eq!(code, "no_such_token");
    for bad in ["../fleet", "a/b", "", "x".repeat(200).as_str()] {
        let (code, _) = local_error(&host, "tokens.revoke", json!({"id": bad})).await;
        assert_eq!(code, "no_such_token", "{bad:?}");
    }
    let (code, _) = local_error(&host, "tokens.revoke", json!({})).await;
    assert_eq!(code, codes::INVALID_REQUEST);
    // The control token rows are in the index; the secrets are not.
    let rows_text = format!("{:?}", fixture.audit_rows(200));
    assert!(rows_text.contains("token_revoke"));
    assert!(!rows_text.contains(&token));
}

// ── Audit coverage and no-leak sweep ─────────────────────────────────────────────────────────

#[tokio::test]
async fn group_actions_write_audit_rows_and_never_leak_codes_or_tokens() {
    let fixture = Fixture::new("auditcoverage");
    fixture.register_device_a();
    let (host, _) = fixture.open_host(); // a member
    fixture.register_device_b(); // registered non-member
    fixture.register(&key_id(0x4a), "spare", "2.0.5"); // registered non-member (removal target)

    // one: enroll -> code_j (join code for device_b)
    let code_j = local_ok(&host, "enroll", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    // two: pair -> code_p (pairing code for device_a)
    let code_p = local_ok(&host, "pair", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    // three: join
    expect_ok(&host, &fixture.device_b, "join", json!({"code": code_j})).await;
    // four: pair.redeem (role change)
    expect_ok(
        &host,
        &fixture.device_a,
        "pair.redeem",
        json!({"code": code_p}),
    )
    .await;
    // five: rename
    local_ok(&host, "rename", json!({"name": "Coverage"})).await;
    // six: a member's refused admin op (denied row)
    let (code, _) = expect_error(
        &host,
        &fixture.device_b,
        "tokens.create",
        json!({"name": "x", "device_id": fixture.device_b, "tools": ["state.get"]}),
    )
    .await;
    assert_eq!(code, codes::ADMIN_REQUIRED);
    // seven: remove a registered non-member (device-only removal)
    local_ok(&host, "machines.remove", json!({"device": key_id(0x4a)})).await;
    // eight: mint a token as the new admin (control row; its secret must never be audited)
    let token = local_ok(
        &host,
        "tokens.create",
        json!({"name": "secret-holder", "device_id": fixture.device_b, "tools": ["state.get"], "allow_destructive": false}),
    )
    .await["token"]
        .as_str()
        .expect("token")
        .to_owned();
    // nine: member leaves (full removal)
    expect_ok(&host, &fixture.device_b, "leave", json!({})).await;

    let rows = fixture.audit_rows(500);
    let expected = [
        ("group.enroll", "admin", Value::Null, "join-code-issued"),
        ("group.pair", "admin", Value::Null, "pair-code-issued"),
        ("group.join", "member", json!(fixture.device_b), "member"),
        ("group.role", "member", json!(fixture.device_a), "admin"),
        ("group.rename", "admin", Value::Null, "Coverage"),
        (
            "group.machine.remove",
            "admin",
            json!(key_id(0x4a)),
            "device_only",
        ),
        ("group.leave", "member", json!(fixture.device_b), "member"),
    ];
    for (kind, actor, device_id, detail) in expected {
        let matches: Vec<&Value> = rows
            .iter()
            .filter(|row| row["kind"].as_str() == Some(kind))
            .collect();
        assert_eq!(
            matches.len(),
            1,
            "expected exactly one {kind} row: {rows:?}"
        );
        let row = matches[0];
        assert_eq!(row["actor"], actor, "{kind} actor");
        assert_eq!(row["device_id"], device_id, "{kind} device_id");
        assert_eq!(row["detail"], detail, "{kind} detail");
        assert_eq!(row["status"], 200, "{kind} status");
    }
    let denied: Vec<&Value> = rows.iter().filter(|row| row["kind"] == "denied").collect();
    assert!(
        denied
            .iter()
            .any(|row| row["detail"] == codes::ADMIN_REQUIRED
                && row["device_id"] == fixture.device_b.as_str()
                && row["actor"] == "member"),
        "the refused admin op left one denied row: {denied:?}"
    );

    // No plaintext code, token secret or token hash in any audit row or in group.json.
    let audit_text = format!("{rows:?}");
    let store_text = fixture.group_text();
    for secret in [&code_j, &code_p, &token] {
        assert!(
            !audit_text.contains(secret.as_str()),
            "audit row leaked a secret"
        );
        assert!(
            !store_text.contains(secret.as_str()),
            "group.json leaked a plaintext secret"
        );
    }
    assert!(
        !audit_text.contains("srm_"),
        "an AI token prefix appeared in the audit"
    );
    // group.json holds only the hashes of the issued codes.
    assert!(store_text.contains(&sha256_hex(code_j.as_bytes())));
    assert!(store_text.contains(&sha256_hex(code_p.as_bytes())));
    // And the group store never holds a token record.
    assert!(!store_text.contains("secret-holder"));
}

// ── Concurrency and atomicity ────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_join_spends_a_code_once_and_concurrent_rpcs_keep_the_store_valid() {
    let fixture = Fixture::new("concurrent");
    let (host, _) = fixture.open_host();
    fixture.register_device_a();
    fixture.register_device_b();
    let host = Arc::new(host);

    // Two devices race for one join code: exactly one joins and spends it.
    let code = local_ok(&host, "enroll", json!({})).await["code"]
        .as_str()
        .unwrap()
        .to_owned();
    let first = {
        let host = Arc::clone(&host);
        let device = fixture.device_a.clone();
        let code = code.clone();
        tokio::spawn(async move { call(&host, &device, "join", json!({"code": code})).await })
    };
    let second = {
        let host = Arc::clone(&host);
        let device = fixture.device_b.clone();
        let code = code.clone();
        tokio::spawn(async move { call(&host, &device, "join", json!({"code": code})).await })
    };
    let one = first.await.expect("first join task");
    let two = second.await.expect("second join task");
    let joined = [&one, &two]
        .into_iter()
        .filter(|envelope| envelope["group"]["ok"] == json!(true))
        .count();
    let refused = [&one, &two]
        .into_iter()
        .filter(|envelope| envelope["group"]["error"]["code"] == json!(codes::INVALID_CODE))
        .count();
    assert_eq!(joined, 1, "exactly one join wins: {one} {two}");
    assert_eq!(refused, 1, "the loser gets invalid_code: {one} {two}");
    let snapshot = host.store().snapshot();
    assert_eq!(snapshot.roles.len(), 2, "host + exactly one joined member");
    assert_eq!(snapshot.join_codes[0].used_at_ms, Some(NOW0));
    let winner = if one["group"]["ok"] == json!(true) {
        fixture.device_a.clone()
    } else {
        fixture.device_b.clone()
    };
    let loser = if winner == fixture.device_a {
        fixture.device_b.clone()
    } else {
        fixture.device_a.clone()
    };
    assert_eq!(host.store().role_of(&winner), Some(GroupRole::Member));
    assert_eq!(host.store().role_of(&loser), None);

    // Concurrent authenticated calls (status, fleet, heartbeat) keep group.json valid.
    let mut tasks = Vec::new();
    for index in 0..8 {
        let host = Arc::clone(&host);
        let peer = if index % 2 == 0 {
            winner.clone()
        } else {
            fixture.hub.clone()
        };
        tasks.push(tokio::spawn(async move {
            for step in 0..4 {
                let op = match (index + step) % 3 {
                    0 => "status",
                    1 => "heartbeat",
                    _ => "fleet",
                };
                let envelope = call(&host, &peer, op, json!({})).await;
                assert_eq!(envelope["group"]["ok"], json!(true), "{op}: {envelope}");
            }
        }));
    }
    for task in tasks {
        task.await.expect("concurrent task");
    }
    let doc = host.store().snapshot();
    validate_doc(&doc).expect("the document is still valid after concurrent writes");
    let on_disk: GroupDoc = serde_json::from_str(&fixture.group_text()).expect("group.json parses");
    assert_eq!(on_disk, doc, "disk copy equals the in-memory document");
    assert_eq!(host.store().role_of(&winner), Some(GroupRole::Member));
    assert_eq!(host.store().role_of(&loser), None);
    // A reopen loads exactly the same state.
    drop(host);
    let (reopened, migrated) = fixture.open_host();
    assert!(!migrated);
    assert_eq!(reopened.store().snapshot(), doc);
}

// ── Host construction guards ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn group_host_rejects_a_store_for_another_hub() {
    let fixture = Fixture::new("hostmismatch");
    let dir = unique_dir("hostmismatch-store");
    let other_hub = key_id(0x55);
    let (store, _) = GroupStore::open(&dir, &GroupSeed::fresh(&other_hub), NOW0).expect("store");
    let error = match GroupHost::new(store, fixture.control.clone()) {
        Ok(_) => panic!("a store for another hub must be refused"),
        Err(error) => error,
    };
    assert!(error.to_string().contains(&other_hub));
    match &error {
        GroupHostError::HubMismatch { group, control } => {
            assert_eq!(group, &other_hub);
            assert_eq!(control, &fixture.hub);
        }
        other => panic!("unexpected error {other:?}"),
    }
    let _ = fs::remove_dir_all(&dir);
    // The matching pair builds.
    let (host, _) = fixture.open_host();
    assert_eq!(host.hub_peer_id(), fixture.hub);
    assert_eq!(host.group_name(), "Local");
    assert_eq!(
        host.control_state().workspace_id().as_hex(),
        fixture.workspace
    );
}
