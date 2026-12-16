//! Offline, one-shot custody operations: the epoch bump an operator runs with the hub stopped.
//!
//! `summrise-device --control-bump-epoch --data <data> --expect-epoch N` is the only caller:
//! it takes the control store's single-writer lock (so a running hub refuses `hub_store_locked`),
//! loads the strict workspace, requires the store bound to this hub's own node id at the expected
//! epoch, re-reads and chain-checks the next epoch's subkey certificate under the configured
//! floor before any write, then persists `grant_epoch = N + 1` and appends the `workspace.epoch`
//! audit row. It listens on no port and starts no role; the next hub boot opens the store at the
//! new epoch and publishes the new control fact.
//!
//! `summrise-device --set-workspace-mesh --data <data> --broker <URL> --pin <hex> [--pin <hex>]`
//! (or `--clear`) is the same stopped-hub discipline for the workspace's mesh record: lock,
//! strict load, hub binding, then [`Workspace::set_mesh`] (the mesh crate's broker/pin policy,
//! at most two pins) or [`Workspace::clear_mesh`] with its `workspace.mesh` audit row. It needs
//! no root anchor, subkey chain or epoch check: the record is an admin fact, not epoch custody.
//!
//! The bump is not reversible in code: a rollback restores the backup of `<data>/control/`,
//! `role.json` and the epoch-N custody files before the hub starts again.

use std::path::Path;

use ed25519_dalek::VerifyingKey;

use crate::audit::ControlAudit;
use crate::config::{ControlConfig, ControlConfigError};
use crate::hex;
use crate::store::lock::{LockError, LockGuard};
use crate::store::workspace::{MeshRecordError, Workspace};
use crate::workspace::Principal;

/// One completed offline epoch bump.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpochBump {
    /// The workspace the store is bound to, lowercase hex.
    pub workspace: String,
    /// The hub node id the store is bound to.
    pub hub: String,
    /// The epoch the store carried before the bump (the operator's `--expect-epoch`).
    pub from_epoch: u64,
    /// The persisted epoch after the bump (`from_epoch + 1`).
    pub to_epoch: u64,
}

/// Why an offline bump was refused. Every variant carries a closed code, no seed or key
/// material and no epoch beyond the operator's own arguments.
#[derive(Debug)]
pub enum OfflineBumpError {
    /// Another process (a running hub) holds `<control>/control.lock`.
    Locked,
    /// The hosted store could not be read, was absent or could not be persisted.
    Store(String),
    /// The configured subkey certificate/seed/floor refused the chain check at N + 1.
    Config(ControlConfigError),
    /// The store carries no `workspace.hub` binding yet: run `--designate-hub` first.
    HubUnbound,
    /// The store is bound to another hub node id.
    HubMismatch { recorded: String, own: String },
    /// A console-era workspace at legacy epoch 0 has no subkey epoch to bump from.
    LegacyEpoch,
    /// The store's current epoch is not the epoch the operator expected.
    ExpectMismatch { recorded: u64, expected: u64 },
}

impl OfflineBumpError {
    /// The closed refusal code the ceremony prints once and tests assert.
    pub fn code(&self) -> &'static str {
        match self {
            OfflineBumpError::Locked => "hub_store_locked",
            OfflineBumpError::Store(_) => "hub_store_invalid",
            OfflineBumpError::Config(error) => error.code(),
            OfflineBumpError::HubUnbound => "hub_unbound",
            OfflineBumpError::HubMismatch { .. } => "hub_mismatch",
            OfflineBumpError::LegacyEpoch => "legacy_epoch0",
            OfflineBumpError::ExpectMismatch { .. } => "expect_epoch_mismatch",
        }
    }
}

impl std::fmt::Display for OfflineBumpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The detail never repeats the code: the ceremony prints `{code}: {detail}` once.
        match self {
            OfflineBumpError::Locked => {
                f.write_str("the control store is held by a running hub; stop it before bumping")
            }
            OfflineBumpError::Store(reason) => {
                write!(f, "the control store was refused: {reason}")
            }
            OfflineBumpError::Config(error) => write!(f, "{error}"),
            OfflineBumpError::HubUnbound => f.write_str(
                "the hosted workspace has no hub binding yet; run the hub designation first",
            ),
            OfflineBumpError::HubMismatch { recorded, own } => write!(
                f,
                "the hosted workspace is bound to hub node {recorded}, not this hub node {own}"
            ),
            OfflineBumpError::LegacyEpoch => f.write_str(
                "the hosted workspace is at legacy epoch 0 (root-only); there is no subkey epoch to bump",
            ),
            OfflineBumpError::ExpectMismatch { recorded, expected } => write!(
                f,
                "the workspace is at epoch {recorded}, not the expected epoch {expected}"
            ),
        }
    }
}

impl std::error::Error for OfflineBumpError {}

impl From<ControlConfigError> for OfflineBumpError {
    fn from(error: ControlConfigError) -> Self {
        OfflineBumpError::Config(error)
    }
}

/// One completed offline workspace mesh record write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshSetOutcome {
    /// The workspace the store is bound to, lowercase hex.
    pub workspace: String,
    /// The hub node id the store is bound to.
    pub hub: String,
    /// The canonical broker origin persisted in the record.
    pub broker: String,
    /// The trusted pin(s), lowercase hex, in trust order.
    pub pins: Vec<String>,
}

/// One completed offline workspace mesh record clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshClearOutcome {
    /// The workspace the store is bound to, lowercase hex.
    pub workspace: String,
    /// The hub node id the store is bound to.
    pub hub: String,
    /// Whether a record existed and was removed; `false` is the idempotent already-clear case.
    pub cleared: bool,
    /// The broker the clear removed, when one existed.
    pub broker: Option<String>,
    /// The pins the clear removed, when one existed (public keys, never secrets).
    pub pins: Vec<String>,
}

/// Why an offline mesh record write was refused. Every variant carries a closed code and no
/// secret: the pins are public, and a refusal names none of the input record's key material.
#[derive(Debug)]
pub enum OfflineMeshError {
    /// Another process (a running hub) holds `<control>/control.lock`.
    Locked,
    /// The hosted store could not be read, was absent or could not be persisted.
    Store(String),
    /// The store carries no `workspace.hub` binding yet: run `--designate-hub` first.
    HubUnbound,
    /// The store is bound to another hub node id.
    HubMismatch { recorded: String, own: String },
    /// The mesh policy refused the record; the code is the wire refusal name.
    Invalid(&'static str),
    /// The workspace could not be persisted, so the record is not in force.
    Persist(std::io::Error),
}

impl OfflineMeshError {
    /// The closed refusal code the ceremony prints once and tests assert.
    pub fn code(&self) -> &'static str {
        match self {
            OfflineMeshError::Locked => "hub_store_locked",
            OfflineMeshError::Store(_) => "hub_store_invalid",
            OfflineMeshError::HubUnbound => "hub_unbound",
            OfflineMeshError::HubMismatch { .. } => "hub_mismatch",
            OfflineMeshError::Invalid(code) => code,
            OfflineMeshError::Persist(_) => "workspace_persist_failed",
        }
    }
}

impl std::fmt::Display for OfflineMeshError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The detail never repeats the code: the ceremony prints `{code}: {detail}` once.
        match self {
            OfflineMeshError::Locked => {
                f.write_str("the control store is held by a running hub; stop it before changing the mesh record")
            }
            OfflineMeshError::Store(reason) => {
                write!(f, "the control store was refused: {reason}")
            }
            OfflineMeshError::HubUnbound => f.write_str(
                "the hosted workspace has no hub binding yet; run the hub designation first",
            ),
            OfflineMeshError::HubMismatch { recorded, own } => write!(
                f,
                "the hosted workspace is bound to hub node {recorded}, not this hub node {own}"
            ),
            OfflineMeshError::Invalid("too_many_mesh_pins") => {
                f.write_str("a mesh record trusts at most two pins")
            }
            OfflineMeshError::Invalid("invalid_mesh_pin") => f.write_str(
                "a mesh pin must be a distinct 64-hex Ed25519 public key (at most two)",
            ),
            OfflineMeshError::Invalid("invalid_mesh_broker") => f.write_str(
                "the broker must be an accepted origin for the pins (https needs a pin; \
                 plaintext only on loopback/private addresses and with no pin)",
            ),
            OfflineMeshError::Invalid(_) => f.write_str("the mesh record was refused"),
            OfflineMeshError::Persist(source) => {
                write!(f, "the workspace could not be persisted: {source}")
            }
        }
    }
}

impl std::error::Error for OfflineMeshError {}

impl From<MeshRecordError> for OfflineMeshError {
    fn from(error: MeshRecordError) -> Self {
        match error {
            // `Principal::admin(workspace.id)` is always an admin of this workspace; a NotAdmin
            // here would mean the store's id moved under the lock, which the lock rules out.
            MeshRecordError::NotAdmin => OfflineMeshError::Store(
                "the workspace refused the offline admin principal".to_owned(),
            ),
            MeshRecordError::Invalid(code) => OfflineMeshError::Invalid(code),
            MeshRecordError::Persist(source) => OfflineMeshError::Persist(source),
        }
    }
}

fn validate_hub_node_id(hub_node_id: &str) -> Result<(), OfflineMeshError> {
    if hex::decode_32(hub_node_id).is_none()
        || hex::encode(&hex::decode_32(hub_node_id).expect("checked")) != hub_node_id
    {
        return Err(OfflineMeshError::Store(
            "the hub node id is not a canonical 64-hex device key".to_owned(),
        ));
    }
    Ok(())
}

fn lock_store(control_dir: &Path) -> Result<LockGuard, OfflineMeshError> {
    LockGuard::acquire(control_dir).map_err(|error| match error {
        LockError::Locked => OfflineMeshError::Locked,
        LockError::Io(error) => {
            OfflineMeshError::Store(format!("cannot take the control lock: {error}"))
        }
    })
}

/// Load the strict workspace under the lock and require the store bound to this hub's node id.
fn load_bound_workspace(
    control_dir: &Path,
    hub_node_id: &str,
) -> Result<Workspace, OfflineMeshError> {
    validate_hub_node_id(hub_node_id)?;
    let Some(workspace) = Workspace::load_strict(control_dir)
        .map_err(|error| OfflineMeshError::Store(format!("cannot load workspace.json: {error}")))?
    else {
        return Err(OfflineMeshError::Store(
            "the control store has no workspace.json".to_owned(),
        ));
    };
    match &workspace.hub {
        Some(recorded) if recorded == hub_node_id => Ok(workspace),
        Some(recorded) => Err(OfflineMeshError::HubMismatch {
            recorded: recorded.clone(),
            own: hub_node_id.to_owned(),
        }),
        None => Err(OfflineMeshError::HubUnbound),
    }
}

/// Write the stopped hub's workspace mesh record through the admin setter.
///
/// The order is the stopped-hub invariant: single-writer lock (a running hub refuses
/// `hub_store_locked`), strict workspace load and hub binding, then [`Workspace::set_mesh`],
/// which validates the broker and pins through the mesh crate before persisting
/// `workspace.json` whole and appending the one `workspace.mesh` audit row. The offline actor is
/// the workspace's own admin principal (`Principal::admin(workspace.id)`), so membership rows
/// and their roles do not gate this path. No root anchor, subkey chain or epoch check is
/// required: the mesh record is an admin fact, not epoch custody.
pub async fn set_mesh_offline(
    control_dir: &Path,
    hub_node_id: &str,
    broker: &str,
    pins: &[String],
    audit: &dyn ControlAudit,
    now_ms: u64,
) -> Result<MeshSetOutcome, OfflineMeshError> {
    validate_hub_node_id(hub_node_id)?;
    let _lock = lock_store(control_dir)?;
    let mut workspace = load_bound_workspace(control_dir, hub_node_id)?;
    let workspace_id = workspace.id;
    let principal = Principal::admin(workspace_id);
    workspace
        .set_mesh(&principal, broker, pins, control_dir, now_ms, audit)
        .await?;
    let mesh = workspace
        .mesh
        .as_ref()
        .expect("a successful set_mesh leaves the record in force");
    Ok(MeshSetOutcome {
        workspace: workspace_id.as_hex(),
        hub: hub_node_id.to_owned(),
        broker: mesh.broker.clone(),
        pins: mesh.pins_hex(),
    })
}

/// Clear the stopped hub's workspace mesh record through the admin setter.
///
/// The same lock, strict load and hub-binding checks as [`set_mesh_offline`]. A clear with
/// nothing to clear changes no file and writes no audit row (`cleared = false`); a clear that
/// removed a record writes one `workspace.mesh` row and returns what was removed.
pub async fn clear_mesh_offline(
    control_dir: &Path,
    hub_node_id: &str,
    audit: &dyn ControlAudit,
    now_ms: u64,
) -> Result<MeshClearOutcome, OfflineMeshError> {
    validate_hub_node_id(hub_node_id)?;
    let _lock = lock_store(control_dir)?;
    let mut workspace = load_bound_workspace(control_dir, hub_node_id)?;
    let workspace_id = workspace.id;
    let principal = Principal::admin(workspace_id);
    let previous = workspace.mesh.clone();
    let cleared = workspace
        .clear_mesh(&principal, control_dir, now_ms, audit)
        .await?;
    let (broker, pins) = if cleared {
        match previous {
            Some(mesh) => {
                let pins = mesh.pins_hex();
                (Some(mesh.broker), pins)
            }
            None => (None, Vec::new()),
        }
    } else {
        (None, Vec::new())
    };
    Ok(MeshClearOutcome {
        workspace: workspace_id.as_hex(),
        hub: hub_node_id.to_owned(),
        cleared,
        broker,
        pins,
    })
}

/// Move a stopped hub's workspace from `expected_epoch` to `expected_epoch + 1`.
///
/// The order is the custody invariant: first the single-writer lock (a running hub refuses),
/// then the strict workspace load and hub binding, then the epoch expectation, then the
/// configured subkey chain at the target epoch under the floor (`root_anchor` is the already
/// resolved workspace root; the configured certificate must name the target epoch and the seed
/// must be the key it names), and only then the atomic workspace write plus the `workspace.epoch`
/// audit row. A refusal before the write leaves the store untouched; the lock is released on
/// return.
pub async fn bump_epoch_offline(
    control_dir: &Path,
    config: &ControlConfig,
    hub_node_id: &str,
    root_anchor: &VerifyingKey,
    expected_epoch: u64,
    audit: &dyn ControlAudit,
    now_ms: u64,
) -> Result<EpochBump, OfflineBumpError> {
    if hex::decode_32(hub_node_id).is_none()
        || hex::encode(&hex::decode_32(hub_node_id).expect("checked")) != hub_node_id
    {
        return Err(OfflineBumpError::Store(
            "the hub node id is not a canonical 64-hex device key".to_owned(),
        ));
    }
    let Some(target_epoch) = expected_epoch.checked_add(1) else {
        return Err(OfflineBumpError::Store(
            "the epoch cannot move past u64::MAX".to_owned(),
        ));
    };
    let _lock = LockGuard::acquire(control_dir).map_err(|error| match error {
        LockError::Locked => OfflineBumpError::Locked,
        LockError::Io(error) => {
            OfflineBumpError::Store(format!("cannot take the control lock: {error}"))
        }
    })?;

    // Legacy epoch-0 console workspace: detect before the store model's clamp hides it.
    let raw_path = control_dir.join("workspace.json");
    if let Ok(bytes) = std::fs::read(&raw_path) {
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
            if value.get("grant_epoch").and_then(|v| v.as_u64()) == Some(0) {
                return Err(OfflineBumpError::LegacyEpoch);
            }
        }
    }

    let Some(mut workspace) = Workspace::load_strict(control_dir)
        .map_err(|error| OfflineBumpError::Store(format!("cannot load workspace.json: {error}")))?
    else {
        return Err(OfflineBumpError::Store(
            "the control store has no workspace.json to bump".to_owned(),
        ));
    };
    match &workspace.hub {
        Some(recorded) if recorded == hub_node_id => {}
        Some(recorded) => {
            return Err(OfflineBumpError::HubMismatch {
                recorded: recorded.clone(),
                own: hub_node_id.to_owned(),
            })
        }
        None => return Err(OfflineBumpError::HubUnbound),
    }
    if workspace.grant_epoch != expected_epoch {
        return Err(OfflineBumpError::ExpectMismatch {
            recorded: workspace.grant_epoch,
            expected: expected_epoch,
        });
    }

    // The next epoch's custody must already be in place and must chain to the workspace root
    // at the target epoch under the floor: no write happens on a broken or stale certificate.
    let subkey = config.load_subkey(root_anchor, target_epoch, now_ms)?;
    if subkey.certificate.epoch != target_epoch {
        // Defense in depth: `load_subkey` already verifies the epoch equality.
        return Err(OfflineBumpError::Config(
            crate::config::ControlConfigError::SubkeyChainInvalid {
                path: config.subkey.certificate_file.clone(),
                reason: summrise_protocol::SubkeyError::EpochMismatch {
                    signed_epoch: target_epoch,
                    certificate_epoch: subkey.certificate.epoch,
                },
            },
        ));
    }

    let workspace_id = workspace.id;
    let principal = Principal::admin(workspace_id);
    let to_epoch = workspace
        .bump_grant_epoch(&principal, control_dir, now_ms, audit)
        .await
        .map_err(|error| {
            OfflineBumpError::Store(format!("cannot persist the bumped workspace: {error:?}"))
        })?;
    if to_epoch != target_epoch {
        // `bump_grant_epoch` increments by one from the verified epoch; a mismatch would mean
        // the store moved under the lock, which the single-writer lock rules out.
        return Err(OfflineBumpError::Store(format!(
            "the workspace moved to epoch {to_epoch}, not {target_epoch}"
        )));
    }
    Ok(EpochBump {
        workspace: workspace_id.as_hex(),
        hub: hub_node_id.to_owned(),
        from_epoch: expected_epoch,
        to_epoch,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_offline_refusal_has_a_closed_code() {
        assert_eq!(OfflineBumpError::Locked.code(), "hub_store_locked");
        assert_eq!(
            OfflineBumpError::Store("x".to_owned()).code(),
            "hub_store_invalid"
        );
        assert_eq!(OfflineBumpError::HubUnbound.code(), "hub_unbound");
        assert_eq!(
            OfflineBumpError::HubMismatch {
                recorded: "a".into(),
                own: "b".into()
            }
            .code(),
            "hub_mismatch"
        );
        assert_eq!(OfflineBumpError::LegacyEpoch.code(), "legacy_epoch0");
        assert_eq!(
            OfflineBumpError::ExpectMismatch {
                recorded: 1,
                expected: 2
            }
            .code(),
            "expect_epoch_mismatch"
        );
        assert_eq!(
            OfflineBumpError::Config(ControlConfigError::RootAnchorMissing).code(),
            "root_anchor_missing"
        );
        for error in [
            OfflineBumpError::Locked,
            OfflineBumpError::Store("x".to_owned()),
            OfflineBumpError::HubUnbound,
            OfflineBumpError::LegacyEpoch,
            OfflineBumpError::ExpectMismatch {
                recorded: 1,
                expected: 2,
            },
        ] {
            let code = error.code();
            assert_eq!(
                error.to_string().matches(code).count(),
                0,
                "the detail does not repeat the code: {error}"
            );
        }
    }

    #[test]
    fn every_offline_mesh_refusal_has_a_closed_code_and_no_secret_or_duplicate_code() {
        assert_eq!(OfflineMeshError::Locked.code(), "hub_store_locked");
        assert_eq!(
            OfflineMeshError::Store("x".to_owned()).code(),
            "hub_store_invalid"
        );
        assert_eq!(OfflineMeshError::HubUnbound.code(), "hub_unbound");
        assert_eq!(
            OfflineMeshError::HubMismatch {
                recorded: "a".into(),
                own: "b".into()
            }
            .code(),
            "hub_mismatch"
        );
        assert_eq!(
            OfflineMeshError::Invalid("too_many_mesh_pins").code(),
            "too_many_mesh_pins"
        );
        assert_eq!(
            OfflineMeshError::Invalid("invalid_mesh_pin").code(),
            "invalid_mesh_pin"
        );
        assert_eq!(
            OfflineMeshError::Invalid("invalid_mesh_broker").code(),
            "invalid_mesh_broker"
        );
        assert_eq!(
            OfflineMeshError::Persist(std::io::Error::other("x")).code(),
            "workspace_persist_failed"
        );
        for error in [
            OfflineMeshError::Locked,
            OfflineMeshError::Store("x".to_owned()),
            OfflineMeshError::HubUnbound,
            OfflineMeshError::HubMismatch {
                recorded: "a".into(),
                own: "b".into(),
            },
            OfflineMeshError::Invalid("too_many_mesh_pins"),
            OfflineMeshError::Invalid("invalid_mesh_pin"),
            OfflineMeshError::Invalid("invalid_mesh_broker"),
            OfflineMeshError::Invalid("other"),
            OfflineMeshError::Persist(std::io::Error::other("x")),
        ] {
            let code = error.code();
            assert_eq!(
                error.to_string().matches(code).count(),
                0,
                "the detail does not repeat the code: {error}"
            );
        }
    }
}
