//! The offline epoch bump (`--control-bump-epoch` seam): lock, hub binding, expectation,
//! next-epoch custody chain, atomic persist plus audit row, and the restart that follows.

mod common;

use std::path::Path;

use common::*;
use ed25519_dalek::SigningKey;
use summrise_control::audit::Audit;
use summrise_control::config::{ControlConfig, SubkeyConfig};
use summrise_control::hex;
use summrise_control::offline::{bump_epoch_offline, OfflineBumpError};
use summrise_control::role::{ControlRole, OpenError, OpenMode};
use summrise_control::store::workspace::store::persist;
use summrise_control::workspace::Workspace;

const NEXT_SUBKEY_SEED: [u8; 32] = [0x42; 32];

fn write_private(path: &Path, text: &str) {
    std::fs::write(path, text).expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }
}

/// The epoch-N+1 custody files plus the configuration that names them.
fn next_epoch_config(
    data_dir: &Path,
    cfg: &ControlConfig,
    epoch: u64,
    min_epoch: u64,
    root: &SigningKey,
) -> (ControlConfig, SigningKey) {
    let files = data_dir.join("cfg");
    let subkey = SigningKey::from_bytes(&NEXT_SUBKEY_SEED);
    let key_file = files.join(format!("epoch-{epoch}.seed"));
    write_private(&key_file, &format!("{}\n", hex::encode(&NEXT_SUBKEY_SEED)));
    let cert = summrise_protocol::sign_subkey(root, epoch, &subkey.verifying_key(), NOW - 1_000);
    let certificate_file = files.join(format!("epoch-{epoch}.cert.json"));
    write_private(
        &certificate_file,
        &serde_json::to_string(&cert.to_value()).expect("cert json"),
    );
    let mut cfg = cfg.clone();
    cfg.subkey = SubkeyConfig {
        key_file,
        certificate_file,
        min_epoch,
    };
    (cfg, subkey)
}

fn reopened_epoch(
    config: &ControlConfig,
    hub_id: &str,
    root: &SigningKey,
    now: u64,
) -> ControlRole {
    ControlRole::open(
        &config.control_dir,
        config,
        hub_id,
        &root.verifying_key(),
        OpenMode::Open,
        now,
    )
    .expect("the store opens at the bumped epoch")
}

#[tokio::test]
async fn an_offline_bump_persists_n_plus_one_writes_one_audit_row_and_restarts_at_the_new_epoch() {
    let fixture = Fixture::new("offline-bump", None).await;
    let Fixture {
        dir,
        cfg,
        workspace_id,
        hub_id,
        role,
        state,
        ..
    } = fixture;
    let root = SigningKey::from_bytes(&ROOT_SEED);
    let old_epoch = role.grant_epoch();
    assert_eq!(old_epoch, 1);
    // The hub is stopped: drop the one writer so the ceremony can take the lock.
    drop(state);
    drop(role);
    let (next_cfg, _next_subkey) = next_epoch_config(dir.path(), &cfg, 2, 2, &root);
    let audit = Audit::new(dir.path(), 1 << 20);

    // The old certificate cannot bump to epoch 2: the configured chain names epoch 1.
    let refused = bump_epoch_offline(
        &cfg.control_dir,
        &cfg,
        &hub_id,
        &root.verifying_key(),
        old_epoch,
        &audit,
        NOW,
    )
    .await
    .expect_err("a certificate for the old epoch refuses the bump");
    assert_eq!(refused.code(), "subkey_chain_invalid");
    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    assert_eq!(
        stored.grant_epoch, old_epoch,
        "a refused bump writes nothing"
    );

    // One audit row for the epoch: the store's own `workspace.epoch` row.
    let audit = Audit::new(dir.path(), 1 << 20);
    let bump = bump_epoch_offline(
        &cfg.control_dir,
        &next_cfg,
        &hub_id,
        &root.verifying_key(),
        old_epoch,
        &audit,
        NOW + 1_000,
    )
    .await
    .expect("the stopped store bumps to epoch 2");
    assert_eq!(bump.from_epoch, 1);
    assert_eq!(bump.to_epoch, 2);
    assert_eq!(bump.hub, hub_id);
    assert_eq!(bump.workspace, workspace_id.as_hex());

    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    assert_eq!(stored.grant_epoch, 2, "the bump is persisted");
    assert_eq!(
        stored.hub.as_deref(),
        Some(hub_id.as_str()),
        "the hub binding is untouched"
    );
    let rows = audit.newest(10).await;
    let epoch_rows: Vec<_> = rows
        .iter()
        .filter(|row| row.get("kind").and_then(|v| v.as_str()) == Some("workspace.epoch"))
        .collect();
    assert_eq!(epoch_rows.len(), 1, "one audit row for the bump: {rows:?}");
    assert_eq!(
        epoch_rows[0].get("detail").and_then(|v| v.as_str()),
        Some("grant_epoch 1 -> 2")
    );

    // The next hub start opens at epoch 2 with the epoch-2 custody files. The epoch-1
    // configuration is stale now: its certificate no longer names the workspace epoch.
    let role = reopened_epoch(&next_cfg, &hub_id, &root, NOW + 2_000);
    assert_eq!(role.grant_epoch(), 2);
    assert_eq!(role.subkey().certificate.epoch, 2);
    drop(role);
    let stale = ControlRole::open(
        &cfg.control_dir,
        &cfg,
        &hub_id,
        &root.verifying_key(),
        OpenMode::Open,
        NOW + 2_000,
    )
    .err()
    .expect("the epoch-1 certificate refuses at epoch 2");
    assert!(matches!(stale, OpenError::Config(_)));
    assert_eq!(stale.code(), "subkey_chain_invalid");
}

#[tokio::test]
async fn an_offline_bump_refuses_a_running_hub_wrong_expectation_wrong_hub_and_missing_next_chain()
{
    let fixture = Fixture::new("offline-refusals", None).await;
    let Fixture {
        dir,
        cfg,
        hub_id,
        role,
        state,
        ..
    } = fixture;
    let root = SigningKey::from_bytes(&ROOT_SEED);
    let audit = Audit::new(dir.path(), 1 << 20);
    let (next_cfg, _next_subkey) = next_epoch_config(dir.path(), &cfg, 2, 2, &root);

    // A running hub holds the lock: the ceremony refuses `hub_store_locked` without touching it.
    let running = bump_epoch_offline(
        &cfg.control_dir,
        &next_cfg,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("a running hub refuses the bump");
    assert_eq!(running.code(), "hub_store_locked");
    assert_eq!(role.grant_epoch(), 1, "the running hub is untouched");
    drop(state);
    drop(role);

    // Wrong expectation: the store is at 1, the operator expected 2.
    let wrong_epoch = bump_epoch_offline(
        &cfg.control_dir,
        &next_cfg,
        &hub_id,
        &root.verifying_key(),
        2,
        &audit,
        NOW,
    )
    .await
    .expect_err("a wrong expectation refuses");
    assert_eq!(wrong_epoch.code(), "expect_epoch_mismatch");
    assert!(matches!(
        wrong_epoch,
        OfflineBumpError::ExpectMismatch {
            recorded: 1,
            expected: 2
        }
    ));

    // Another hub node id: the binding is not this hub's.
    let other_hub = hex::encode(
        &SigningKey::from_bytes(&[0x55; 32])
            .verifying_key()
            .to_bytes(),
    );
    let wrong_hub = bump_epoch_offline(
        &cfg.control_dir,
        &next_cfg,
        &other_hub,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("a foreign hub node id refuses");
    assert_eq!(wrong_hub.code(), "hub_mismatch");

    // The next epoch's seed is not the key its certificate names.
    let files = dir.path().join("cfg");
    let wrong_seed = files.join("epoch-2-wrong.seed");
    write_private(&wrong_seed, &hex::encode(&[0x43u8; 32]));
    let mut wrong_key = next_cfg.clone();
    wrong_key.subkey.key_file = wrong_seed;
    let mismatch = bump_epoch_offline(
        &cfg.control_dir,
        &wrong_key,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("a seed that is not the certificate's key refuses");
    assert_eq!(mismatch.code(), "subkey_key_mismatch");

    // The next certificate chains to a foreign root.
    let foreign_root = SigningKey::from_bytes(&[0x66; 32]);
    let foreign_cert = summrise_protocol::sign_subkey(
        &foreign_root,
        2,
        &SigningKey::from_bytes(&NEXT_SUBKEY_SEED).verifying_key(),
        NOW - 1_000,
    );
    let foreign_cert_file = files.join("epoch-2-foreign.cert.json");
    write_private(
        &foreign_cert_file,
        &serde_json::to_string(&foreign_cert.to_value()).expect("cert json"),
    );
    let mut foreign_chain = next_cfg.clone();
    foreign_chain.subkey.certificate_file = foreign_cert_file;
    let foreign = bump_epoch_offline(
        &cfg.control_dir,
        &foreign_chain,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("a foreign chain refuses the bump");
    assert_eq!(foreign.code(), "subkey_chain_invalid");

    // A floor above the target epoch revokes the next certificate.
    let mut high_floor = next_cfg.clone();
    high_floor.subkey.min_epoch = 3;
    let revoked = bump_epoch_offline(
        &cfg.control_dir,
        &high_floor,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("a floor above the target epoch refuses");
    assert_eq!(revoked.code(), "subkey_chain_invalid");

    // An expired next certificate refuses.
    let expired = summrise_protocol::sign_subkey(
        &root,
        2,
        &SigningKey::from_bytes(&NEXT_SUBKEY_SEED).verifying_key(),
        NOW - summrise_protocol::MAX_SUBKEY_CERT_AGE_MS - 1,
    );
    let expired_file = files.join("epoch-2-expired.cert.json");
    write_private(
        &expired_file,
        &serde_json::to_string(&expired.to_value()).expect("cert json"),
    );
    let mut expired_chain = next_cfg.clone();
    expired_chain.subkey.certificate_file = expired_file;
    let expired_error = bump_epoch_offline(
        &cfg.control_dir,
        &expired_chain,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("an expired next certificate refuses");
    assert_eq!(expired_error.code(), "subkey_chain_invalid");

    // Every refusal above left the store exactly where it was.
    let stored = Workspace::load_strict(&cfg.control_dir)
        .expect("workspace loads")
        .expect("workspace exists");
    assert_eq!(stored.grant_epoch, 1, "no refused bump moved the epoch");
    assert!(
        audit.newest(10).await.is_empty(),
        "no refused bump wrote a row"
    );
}

#[tokio::test]
async fn an_offline_bump_refuses_an_unbound_or_legacy_or_absent_workspace() {
    let root = SigningKey::from_bytes(&ROOT_SEED);
    let hub_id = hex::encode(&SigningKey::from_bytes(&HUB_SEED).verifying_key().to_bytes());
    let audit = Audit::new(std::path::Path::new("."), 1 << 20);
    let files = TempDir::new("offline-unbound");
    let control = files.path().join("data").join("control");
    std::fs::create_dir_all(&control).expect("control dir");
    let key_file = files.path().join("subkey.seed");
    write_private(&key_file, &format!("{}\n", hex::encode(&SUBKEY_SEED)));
    let cert = summrise_protocol::sign_subkey(
        &root,
        2,
        &SigningKey::from_bytes(&NEXT_SUBKEY_SEED).verifying_key(),
        NOW - 1_000,
    );
    let certificate_file = files.path().join("subkey.cert.json");
    write_private(
        &certificate_file,
        &serde_json::to_string(&cert.to_value()).expect("cert json"),
    );
    let cfg = ControlConfig::for_store(
        files.path().join("data"),
        SubkeyConfig {
            key_file,
            certificate_file,
            min_epoch: 1,
        },
    );

    // An unbound workspace: no hub binding yet.
    persist(&control.join("workspace.json"), &Workspace::fresh()).expect("persist");
    let unbound = bump_epoch_offline(
        &cfg.control_dir,
        &cfg,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("an unbound store refuses");
    assert_eq!(unbound.code(), "hub_unbound");

    // A legacy epoch-0 workspace is refused before the store clamps it to 1.
    let raw = std::fs::read_to_string(control.join("workspace.json")).expect("workspace");
    let value: serde_json::Value = serde_json::from_str(&raw).expect("json");
    let mut legacy = value.clone();
    legacy["grant_epoch"] = serde_json::json!(0);
    std::fs::write(
        control.join("workspace.json"),
        serde_json::to_vec(&legacy).expect("json"),
    )
    .expect("write legacy");
    let legacy_error = bump_epoch_offline(
        &cfg.control_dir,
        &cfg,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("a legacy epoch-0 store refuses");
    assert_eq!(legacy_error.code(), "legacy_epoch0");

    // No workspace file at all: nothing to bump.
    std::fs::remove_file(control.join("workspace.json")).expect("remove");
    let absent = bump_epoch_offline(
        &cfg.control_dir,
        &cfg,
        &hub_id,
        &root.verifying_key(),
        1,
        &audit,
        NOW,
    )
    .await
    .expect_err("an absent workspace refuses");
    assert_eq!(absent.code(), "hub_store_invalid");
}
