//! Control-role open/refusal/mint/removal contract (C5b M3b §5.2, §5.4, §5.7).

use ed25519_dalek::{SigningKey, VerifyingKey};
use summrise_control::assertion::{Caller, MintRequest};
use summrise_control::audit::{Audit, ControlAudit};
use summrise_control::config::{ControlConfig, SubkeyConfig};
use summrise_control::role::{ControlRole, OpenError, OpenMode};
use summrise_control::workspace::{Principal, Role};

const NOW: u64 = 1_700_000_000_000;
const ROOT_SEED: [u8; 32] = [0x31; 32];
const SUBKEY_SEED: [u8; 32] = [0x32; 32];
const HUB_SEED: [u8; 32] = [0x33; 32];
const OTHER_SEED: [u8; 32] = [0x34; 32];

fn root() -> SigningKey {
    SigningKey::from_bytes(&ROOT_SEED)
}

fn subkey_key() -> SigningKey {
    SigningKey::from_bytes(&SUBKEY_SEED)
}

fn hub_id() -> String {
    summrise_control::hex::encode(&SigningKey::from_bytes(&HUB_SEED).verifying_key().to_bytes())
}

fn other_hub_id() -> String {
    summrise_control::hex::encode(
        &SigningKey::from_bytes(&OTHER_SEED)
            .verifying_key()
            .to_bytes(),
    )
}

fn temp(tag: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "summrise-control-role-{}-{}-{}",
        std::process::id(),
        tag,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("temp root");
    path
}

fn write_private(path: &std::path::Path, text: &str) {
    std::fs::write(path, text).expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }
}

fn config(dir: &std::path::Path, epoch: u64, min_epoch: u64) -> ControlConfig {
    let files = dir.join("cfg");
    std::fs::create_dir_all(&files).expect("cfg dir");
    let key_file = files.join("subkey.seed");
    write_private(
        &key_file,
        &format!("{}\n", summrise_control::hex::encode(&SUBKEY_SEED)),
    );
    let certificate_file = files.join("subkey.json");
    let cert =
        summrise_protocol::sign_subkey(&root(), epoch, &subkey_key().verifying_key(), NOW - 1_000);
    write_private(
        &certificate_file,
        &serde_json::to_string(&cert.to_value()).expect("cert json"),
    );
    let mut cfg = ControlConfig::for_store(
        dir.join("data"),
        SubkeyConfig {
            key_file,
            certificate_file,
            min_epoch,
        },
    );
    cfg.mesh_broker = Some("https://broker.example.test:8443".to_owned());
    cfg
}

fn root_vk() -> VerifyingKey {
    root().verifying_key()
}

fn open(cfg: &ControlConfig, hub: &str, mode: OpenMode) -> Result<ControlRole, OpenError> {
    ControlRole::open(&cfg.control_dir, cfg, hub, &root_vk(), mode, NOW)
}

#[test]
fn fresh_open_binds_hub_self_enrolls_at_epoch_one_and_holds_the_lock() {
    let dir = temp("fresh");
    let cfg = config(&dir, 1, 1);
    let role = open(&cfg, &hub_id(), OpenMode::Open).expect("fresh hub opens");
    assert_eq!(role.workspace().hub.as_deref(), Some(hub_id().as_str()));
    assert_eq!(role.grant_epoch(), 1);
    assert_eq!(role.hub_node_id(), hub_id());
    let enrollment = role.hub_enrollment().expect("fresh open self-enrolls");
    assert_eq!(enrollment.workspace, role.workspace_id().as_hex());
    assert_eq!(enrollment.grant_epoch, 1);
    assert_eq!(enrollment.device.id, hub_id());
    assert_eq!(enrollment.device.public_key, hub_id());
    assert!(enrollment.enrollment.enrollment.node == hub_id());
    assert!(enrollment.enrollment.enrollment.peer_key == hub_id());
    assert!(
        enrollment.subkey.is_some(),
        "subkey-only role always emits a cert"
    );
    assert!(enrollment.token.is_some());
    // The hub row is in devices.json and the enrollment verifies against the pinned root.
    let reg = role
        .devices
        .lock()
        .expect("devices")
        .list_for(&role.workspace_id());
    assert_eq!(reg.len(), 1);
    assert_eq!(reg[0].id, hub_id());
    summrise_control::control_plane::verify(
        &subkey_key().verifying_key(),
        &enrollment.enrollment,
        &role.workspace_id().as_hex(),
        &hub_id(),
    )
    .expect("hub enrollment verifies under the pinned root");

    // A second opener is refused by the single-writer lock; the refusal drops its lock.
    let second = open(&cfg, &hub_id(), OpenMode::Open).err();
    assert!(matches!(second, Some(OpenError::Locked)), "{second:?}");
    drop(role);

    // A re-open of the same bound store succeeds without minting a fresh hub enrollment.
    let reopened = open(&cfg, &hub_id(), OpenMode::Open).expect("re-open");
    assert_eq!(reopened.workspace().hub.as_deref(), Some(hub_id().as_str()));
    assert!(reopened.hub_enrollment().is_none());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_existing_unbound_store_refuses_open_and_designate_binds_it() {
    let dir = temp("designate");
    let cfg = config(&dir, 1, 1);
    std::fs::create_dir_all(&cfg.control_dir).expect("control dir");
    // Create a store, then turn it into an unbound store file (same workspace id, no hub):
    // it cannot be opened as a hub until designated.
    let first = open(&cfg, &other_hub_id(), OpenMode::Designate).expect("seed store");
    let expected_id = first.workspace_id();
    drop(first);
    let path = cfg.control_dir.join("workspace.json");
    let mut value =
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).expect("workspace file"))
            .expect("json");
    value["hub"] = serde_json::Value::Null;
    std::fs::write(&path, serde_json::to_vec(&value).expect("json")).expect("write");

    let refused = open(&cfg, &hub_id(), OpenMode::Open).err();
    assert!(
        matches!(refused, Some(OpenError::HubUnbound)),
        "{refused:?}"
    );

    // Bound to another hub: Open refuses with both ids, Designate rebinds.
    let bound_other = open(&cfg, &other_hub_id(), OpenMode::Open).err();
    assert!(
        matches!(bound_other, Some(OpenError::HubUnbound)),
        "still unbound: {bound_other:?}"
    );
    let designated = open(&cfg, &hub_id(), OpenMode::Designate).expect("designate binds");
    assert_eq!(
        designated.workspace().hub.as_deref(),
        Some(hub_id().as_str())
    );
    assert!(
        designated.hub_enrollment().is_some(),
        "designate self-enrolls"
    );
    assert!(designated.designation().is_some());
    drop(designated);

    let wrong = open(&cfg, &other_hub_id(), OpenMode::Open).err();
    match wrong {
        Some(OpenError::HubMismatch { recorded, own }) => {
            assert_eq!(recorded, hub_id());
            assert_eq!(own, other_hub_id());
        }
        other => panic!("expected HubMismatch, got {other:?}"),
    }
    let good = open(&cfg, &hub_id(), OpenMode::Open).expect("matching hub opens");
    assert_eq!(good.workspace().id, expected_id);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_broken_chain_or_wrong_epoch_refuses_open_without_writing() {
    let dir = temp("broken");
    // Fresh store at epoch 1, but the installed certificate names epoch 2.
    let cfg = config(&dir, 2, 1);
    let refused = open(&cfg, &hub_id(), OpenMode::Open).err();
    assert!(matches!(refused, Some(OpenError::Config(_))), "{refused:?}");
    assert!(
        !cfg.control_dir.join("workspace.json").exists(),
        "a refused fresh open writes no workspace binding"
    );
    assert!(
        !cfg.control_dir.join("devices.json").exists(),
        "a refused fresh open writes no device row"
    );

    // Floor above the certificate epoch also refuses.
    let dir2 = temp("floor");
    let cfg2 = config(&dir2, 1, 2);
    let refused = open(&cfg2, &hub_id(), OpenMode::Open).err();
    assert!(matches!(refused, Some(OpenError::Config(_))), "{refused:?}");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(dir2);
}

#[test]
fn a_legacy_epoch_zero_workspace_refuses_open() {
    let dir = temp("legacy");
    let cfg = config(&dir, 1, 1);
    // Create a valid bound store, then turn it into a console-era epoch-0 workspace.
    let created = open(&cfg, &hub_id(), OpenMode::Open).expect("seed store");
    drop(created);
    let path = cfg.control_dir.join("workspace.json");
    let mut value =
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).expect("read"))
            .expect("json");
    value["grant_epoch"] = serde_json::json!(0);
    std::fs::write(&path, serde_json::to_vec(&value).expect("json")).expect("write");
    let before = std::fs::read(&path).expect("read");
    let refused = open(&cfg, &hub_id(), OpenMode::Open).err();
    assert!(
        matches!(refused, Some(OpenError::LegacyEpoch)),
        "{refused:?}"
    );
    assert_eq!(
        std::fs::read(&path).expect("read"),
        before,
        "a legacy refusal writes nothing"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_non_canonical_hub_id_refuses_before_taking_the_lock() {
    let dir = temp("bad-id");
    let cfg = config(&dir, 1, 1);
    let refused = open(&cfg, "not-a-key", OpenMode::Open).err();
    assert!(
        matches!(refused, Some(OpenError::InvalidHubNodeId)),
        "{refused:?}"
    );
    assert!(!cfg.control_dir.join("control.lock").exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn mint_wrappers_are_subkey_only_and_assertions_verify_under_the_subkey_certificate() {
    let dir = temp("mint");
    let cfg = config(&dir, 1, 1);
    let role = open(&cfg, &hub_id(), OpenMode::Open).expect("open");
    let workspace = role.workspace();

    // Assertion: holder-bound, signed by the epoch subkey, certificate carried.
    let holder = SigningKey::from_bytes(&[0x55; 32]);
    let holder_hex = summrise_control::hex::encode(&holder.verifying_key().to_bytes());
    let caller = Caller {
        principal: Principal::admin(workspace.id),
        services: None,
        allow_destructive: false,
        device_scope: None,
        credential_expires_at_ms: None,
    };
    let request = MintRequest {
        holder: holder_hex,
        audience: "workspace".to_owned(),
        ttl_ms: Some(60_000),
    };
    let minted = role.mint_assertion(&caller, &request, NOW).expect("mints");
    let cert = minted.subkey.expect("subkey certificate carried");
    cert.verify_chain(&root_vk(), 1, 1, NOW)
        .expect("certificate chains to the pinned root at epoch 1");
    let signature = ed25519_dalek::Signature::from_bytes(
        &summrise_control::hex::decode_64(&minted.envelope.signature).expect("signature hex"),
    );
    subkey_key()
        .verifying_key()
        .verify_strict(
            minted.envelope.assertion.canonical_message().as_bytes(),
            &signature,
        )
        .expect("the epoch subkey signed the assertion");

    // Grant: epoch-bearing, signed by the same subkey, certificate carried.
    let signed = role
        .mint_grant(
            "ab".repeat(32).as_str(),
            vec!["files.read".to_owned()],
            60,
            false,
            NOW,
        )
        .expect("grant mints");
    assert_eq!(signed.grant.grant_epoch, 1);
    let cert = signed.subkey.expect("grant cert");
    cert.verify_chain(&root_vk(), 1, 1, NOW)
        .expect("grant cert chains");
    subkey_key()
        .verifying_key()
        .verify_strict(
            summrise_control::grants::canonical_message(&signed.grant).as_bytes(),
            &signed.signature,
        )
        .expect("the epoch subkey signed the grant");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn removing_a_device_revokes_tokens_bumps_epoch_and_revokes_the_peer() {
    let dir = temp("remove");
    let cfg = config(&dir, 1, 1);
    let role = open(&cfg, &hub_id(), OpenMode::Open).expect("open");
    let workspace_id = role.workspace_id();
    let audit = Audit::new(&cfg.control_dir, 1 << 20);

    // A second machine enrolls with a token scoped to it.
    let device_key = SigningKey::from_bytes(&[0x66; 32]);
    let device_id = summrise_control::hex::encode(&device_key.verifying_key().to_bytes());
    let channel_token = [0x77u8; 32];
    role.devices
        .lock()
        .expect("devices")
        .register(
            &device_id,
            &device_id,
            Some("laptop".to_owned()),
            &channel_token,
            NOW,
        )
        .expect("device registers");
    let draft = summrise_control::tokens::Draft {
        name: "laptop-token".to_owned(),
        scope: summrise_control::tokens::TokenScope::Device(device_id.clone()),
        tools: vec!["files.read".to_owned()],
        advertised_tools: Default::default(),
        allow_destructive: false,
        expires_in_s: None,
        grant_epoch: Some(1),
        role: None,
    };
    let (meta, _secret) = role
        .tokens
        .lock()
        .expect("tokens")
        .create_for(draft, |id| id == device_id, NOW, &workspace_id)
        .expect("token creates");
    assert_eq!(
        role.tokens
            .lock()
            .expect("tokens")
            .list_for(&workspace_id)
            .len(),
        1
    );

    let outcome = futures_block_on(role.remove_device(&device_id, NOW + 1_000, &audit))
        .expect("removal succeeds");
    assert_eq!(outcome.revoked_tokens, vec![meta.id.clone()]);
    assert_eq!(outcome.epoch, 2, "the workspace epoch bumped once");
    assert_eq!(
        outcome.revocation_epoch,
        Some(1),
        "peer snapshot epoch is 1"
    );
    assert!(
        !outcome.subkey_reloaded,
        "no N+1 certificate is installed yet, so the reload at epoch 2 refuses"
    );

    // State after removal: device row gone, token gone, epoch 2 persisted, snapshot names the peer.
    let rows = role
        .devices
        .lock()
        .expect("devices")
        .list_for(&workspace_id);
    assert!(
        rows.iter().all(|row| row.id != device_id),
        "the removed device row is gone: {rows:?}"
    );
    assert!(role
        .tokens
        .lock()
        .expect("tokens")
        .list_for(&workspace_id)
        .is_empty());
    assert_eq!(role.grant_epoch(), 2);
    let snapshot = role.revocation_snapshot().expect("snapshot persisted");
    assert!(snapshot.is_revoked(&device_id));
    // Audit rows: the removed device's token revoke, the epoch bump row, etc.
    let rows = futures_block_on(audit.newest(20));
    assert!(
        rows.iter().any(|row| row["kind"] == "workspace.epoch"),
        "{rows:?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

fn futures_block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(future)
}
