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
//! The bump is not reversible in code: a rollback restores the backup of `<data>/control/`,
//! `role.json` and the epoch-N custody files before the hub starts again.

use std::path::Path;

use ed25519_dalek::VerifyingKey;

use crate::audit::ControlAudit;
use crate::config::{ControlConfig, ControlConfigError};
use crate::hex;
use crate::store::lock::{LockError, LockGuard};
use crate::store::workspace::Workspace;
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
}
