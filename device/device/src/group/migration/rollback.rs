//! Executable rollback plan for the hostless flag-day cutover (design §10.6, §13.9).
//!
//! Operator decision §13.9 selects rollback option (b): restore the 2.2.0 backup/reinstall,
//! revoke the **named pre-cutover tokens** on the restored host, re-enrol every member, and
//! require every member to leave 2.2.0 host mode before hostless is retried. Option (a) — the
//! restored 2.2.0 host holds real epoch `E+1` custody and performs a genuine epoch bump — is
//! reported with its constraints and is not assumed (the 2.2.0 canary has no `E+1` subkey
//! custody installed; only epoch-1 and epoch-2 files existed and the workspace stayed at
//! `grant_epoch: 1`).
//!
//! [`build_rollback_plan`] compares the signed bundle with the hostless ledger present on the
//! device: whether any hostless admin write happened after genesis (clean vs lossy rollback),
//! which pre-cutover tokens must be revoked by id/hash (the full named list plus the subset
//! actually revoked during the hostless period), which tokens were minted hostless and are
//! lost, and the exact re-enrollment/leave-host-mode steps. [`rollback_check`] verifies that
//! member data directories carry no 2.2.0 host-mode authority before hostless is retried.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::group::fence::HostlessStore;

use super::bundle::{verify_bundle, Bundle, PreCutoverToken};
use super::error::{err, MigrationError, Result};
use super::genesis::{verify_genesis, GenesisFile};
use super::legacy::{self, LegacyFacts};

/// Format marker of a rollback plan file.
pub const ROLLBACK_PLAN_FORMAT: &str = "summrise-hostless-rollback-plan";
/// Rollback plan schema version.
pub const ROLLBACK_PLAN_VERSION: u32 = 1;

/// One token minted hostless; lost when the hostless state is discarded on rollback.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostlessTokenRef {
    /// Token id.
    pub id: String,
    /// Token hash (SHA-256 of the bearer; never the bearer).
    pub token_hash: String,
    /// Token name.
    pub name: String,
    /// Explicit device scope.
    pub device_ids: Vec<String>,
}

/// Option (a) custody facts reported alongside the selected option (b).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct OptionAStatus {
    /// Whether this tool assumes option (a) is available: always false until the operator
    /// confirms `E+1` custody out of band.
    pub available: bool,
    /// Whether the 2.2.0 canary has `E+1` custody installed: false (epoch-1/2 files only, workspace
    /// at `grant_epoch: 1`; operator decision §13.9 selected option (b)).
    pub canary_available: bool,
    /// Whether option (a) is the selected rollback path: false (option (b) is selected).
    pub selected: bool,
    /// Constraints that must hold before option (a) could be used instead:
    pub requires: Vec<String>,
    /// One-line note explaining the default.
    pub note: String,
}

impl OptionAStatus {
    fn new() -> Self {
        Self {
            available: false,
            canary_available: false,
            selected: false,
            requires: vec![
                "a pre-signed epoch E+1 subkey seed and certificate installed under the restored host's custody paths".to_owned(),
                "role.json pointing at the E+1 files with min_epoch >= E+1".to_owned(),
                "the restored 2.2.0 host stopped, then `summrise-device --control-bump-epoch --expect-epoch E` run as the owner, then the host started and every member confirming E+1".to_owned(),
                "an operator-confirmed custody inventory (the 2.2.0 canary has no E+1 custody; do not plan around it)".to_owned(),
            ],
            note: "operator decision §13.9 selected option (b): restore + named pre-cutover token revocations + every member leaves 2.2.0 host mode; option (a) is not assumed".to_owned(),
        }
    }
}

/// The executable rollback plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RollbackPlan {
    /// [`ROLLBACK_PLAN_FORMAT`].
    pub format: String,
    /// [`ROLLBACK_PLAN_VERSION`].
    pub version: u32,
    /// Plan generation instant (Unix ms).
    pub generated_at_ms: u64,
    /// Bundle hash the cutover used.
    pub bundle_hash: String,
    /// Genesis fence id imported at cutover.
    pub genesis_id: String,
    /// Hostless group id.
    pub group_id: String,
    /// Epoch carried by the bundle (the 2.2.0 workspace epoch E).
    pub bundle_epoch: u64,
    /// Epoch of the last hostless state examined (may be higher after epoch-bump fences).
    pub hostless_epoch: u64,
    /// Last canonical hostless fence (genesis or the current head).
    pub last_hostless_fence: String,
    /// Number of fences in the canonical hostless chain (1 = genesis only).
    pub canonical_chain_length: usize,
    /// Number of operations folded into the live hostless snapshot.
    pub hostless_ops_applied: usize,
    /// Whether any hostless admin write/fence/op exists after genesis.
    pub hostless_admin_writes: bool,
    /// Whether a hostless ledger was present on the inspected device.
    pub hostless_ledger_present: bool,
    /// `clean` (no hostless admin write: restore backup and revert; no token rotation required) or
    /// `lossy` (hostless writes exist: option (b) is required).
    pub rollback_class: String,
    /// Selected rollback option: `clean_restore` or `b`.
    pub rollback_option: String,
    /// Every pre-cutover token, sorted by id: the named revocation list option (b) applies on the
    /// restored 2.2.0 host (all of them, so nothing revoked during the hostless period revives).
    pub revoke_on_restored_host: Vec<PreCutoverToken>,
    /// Pre-cutover migrated tokens that are no longer active in the hostless state (tombstoned or
    /// removed by a fence decision) — the subset that would revive from the backup if not revoked.
    pub revoked_during_hostless: Vec<PreCutoverToken>,
    /// Tokens minted hostless (active at the head); lost when hostless state is discarded.
    pub hostless_minted_lost: Vec<HostlessTokenRef>,
    /// Pre-cutover `device`-kind tokens: excluded from hostless; on a hostless retry they must be
    /// re-minted as fleet tokens or replaced by the local `/mcp` door.
    pub device_kind_replacement_required: Vec<PreCutoverToken>,
    /// Members that must be re-enrolled on the restored 2.2.0 host.
    pub re_enroll_members: Vec<String>,
    /// Members that must leave 2.2.0 host mode (remove `group-client.json`/old host config,
    /// disable the old host service) before hostless is retried.
    pub leave_host_mode_required: Vec<String>,
    /// Option (a) status/constraints.
    pub option_a: OptionAStatus,
    /// Ordered operator steps for the selected option.
    pub steps: Vec<String>,
    /// Facts to record in the rollback evidence record.
    pub evidence_to_record: Vec<String>,
}

/// One member directory checked by [`rollback_check`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DirRollbackCheck {
    /// The data directory inspected.
    pub data_dir: String,
    /// Whether no 2.2.0 host-mode authority files remain (host mode left).
    pub clean: bool,
    /// Whether host-mode facts are present (`group-client.json`, hub role, old group doc, custody).
    pub host_mode: bool,
    /// Hard legacy authority files still present, relative slash paths.
    pub hard_files: Vec<String>,
    /// Whether a hostless ledger is present (move it aside before a fresh hostless retry).
    pub hostless_state_present: bool,
    /// This device's id from `identity.key`, when readable.
    pub identity_id: Option<String>,
    /// Any identity-key problem observed.
    pub identity_error: Option<String>,
    /// Old recorded device port, when present.
    pub device_port: Option<u16>,
}

/// Result of checking one or more member data directories for the "left 2.2.0 host mode"
/// precondition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RollbackCheckReport {
    /// True when every inspected directory is clean of 2.2.0 host-mode authority.
    pub clean: bool,
    /// Per-directory facts.
    pub dirs: Vec<DirRollbackCheck>,
}

/// Build the rollback plan for one device's hostless data directory.
///
/// `genesis` binds the hostless ledger to the signed bundle: the ledger's genesis id must equal
/// the genesis fence id and its group id must equal the genesis group id, so a rollback plan can
/// never mix state from a different migration attempt.
pub fn build_rollback_plan(
    bundle: &Bundle,
    genesis: &GenesisFile,
    data_dir: &Path,
    now_ms: u64,
) -> Result<RollbackPlan> {
    verify_bundle(bundle, None)?;
    if genesis.bundle.bundle_hash != bundle.bundle_hash {
        return err(
            "rollback_mismatch",
            "the genesis document was built from a different bundle than the one supplied",
        );
    }
    let genesis_report = verify_genesis(genesis, true)?;
    if genesis_report.group_id != genesis.group_id {
        return err(
            "rollback_mismatch",
            "genesis group id disagrees with its report",
        );
    }

    let store = HostlessStore::new(data_dir);
    let ledger = store.load().map_err(|error| {
        MigrationError::new(
            "hostless_store_error",
            format!("cannot read the hostless ledger: {error}"),
        )
    })?;

    let (chain_length, head_id, epoch, snapshot, applied_ops, pending, rejected, ledger_present) =
        match &ledger {
            None => (
                1usize,
                genesis.fence.id.clone(),
                genesis.fence.snapshot.epoch,
                genesis.fence.snapshot.clone(),
                0usize,
                0usize,
                0usize,
                false,
            ),
            Some(ledger) => {
                if ledger.genesis_id() != genesis.fence.id || ledger.group_id() != genesis.group_id
                {
                    return err(
                        "rollback_ledger_mismatch",
                        format!(
                            "the hostless ledger in {} is group {} genesis {}, not the supplied genesis {} (group {}); refusing to plan a rollback across migrations",
                            data_dir.display(),
                            ledger.group_id(),
                            ledger.genesis_id(),
                            genesis.fence.id,
                            genesis.group_id
                        ),
                    );
                }
                let resolved = ledger.resolve().map_err(|error| {
                    MigrationError::new("hostless_store_error", error.to_string())
                })?;
                let live = ledger.live(now_ms).map_err(|error| {
                    MigrationError::new("hostless_store_error", error.to_string())
                })?;
                let pending = resolved.pending_fences.len()
                    + resolved.consumed_ops.len()
                    + live.pending_ops.len();
                let rejected = live.rejected_ops.len() + live.consumed_ops.len();
                (
                    resolved.chain.len(),
                    resolved.head.id.clone(),
                    live.snapshot.epoch,
                    live.snapshot.clone(),
                    live.applied_ops.len(),
                    pending,
                    rejected,
                    true,
                )
            }
        };

    let admin_writes = chain_length > 1
        || applied_ops > 0
        || pending > 0
        || rejected > 0
        || snapshot != genesis.fence.snapshot;
    let rollback_class = if admin_writes { "lossy" } else { "clean" };
    let rollback_option = if admin_writes { "b" } else { "clean_restore" };

    let pre_ids: BTreeSet<&str> = bundle
        .body
        .pre_cutover_tokens
        .iter()
        .map(|token| token.id.as_str())
        .collect();
    let migrate_ids: BTreeSet<&str> = bundle
        .body
        .tokens
        .iter()
        .map(|token| token.id.as_str())
        .collect();

    let active: BTreeMap<&str, &crate::group::fence::TokenRecord> = snapshot
        .tokens
        .iter()
        .map(|token| (token.id.as_str(), token))
        .collect();
    let tombstoned: BTreeSet<&str> = snapshot
        .revocations
        .iter()
        .map(|revocation| revocation.token_id.as_str())
        .collect();

    let revoked_during_hostless: Vec<PreCutoverToken> = bundle
        .body
        .pre_cutover_tokens
        .iter()
        .filter(|token| {
            token.migrated
                && (!active.contains_key(token.id.as_str())
                    || tombstoned.contains(token.id.as_str()))
        })
        .cloned()
        .collect();
    let hostless_minted_lost: Vec<HostlessTokenRef> = snapshot
        .tokens
        .iter()
        .filter(|token| !pre_ids.contains(token.id.as_str()))
        .map(|token| HostlessTokenRef {
            id: token.id.clone(),
            token_hash: token.token_hash.clone(),
            name: token.name.clone(),
            device_ids: token.device_ids.clone(),
        })
        .collect();
    let device_kind_replacement_required: Vec<PreCutoverToken> = bundle
        .body
        .excluded_tokens
        .iter()
        .filter(|token| token.reason == super::bundle::EXCLUDED_DEVICE_KIND)
        .filter_map(|token| {
            bundle
                .body
                .pre_cutover_tokens
                .iter()
                .find(|pre| pre.id == token.id)
                .cloned()
        })
        .collect();
    let _ = migrate_ids;

    let members: Vec<String> = bundle.body.members.iter().map(|m| m.id.clone()).collect();
    let option_a = OptionAStatus::new();
    let mut steps: Vec<String> = Vec::new();
    if admin_writes {
        steps.push("Stop the hostless candidate on every member; preserve each <data>/group-hostless/v1/ledger.json and this rollback plan as evidence; keep the old host offline.".to_owned());
        steps.push("Restore the 2.2.0 host backup (control/, role.json, group.json, epoch custody files, audit.db) into the hub data directory and reinstall/start the 2.2.0 host binaries.".to_owned());
        steps.push(format!(
            "On the restored 2.2.0 host, revoke each named pre-cutover token in `revoke_on_restored_host` ({} token(s)) through the host control API; verify the tokens list no longer shows them. Fresh hostless tokens ({}) are lost and must be re-minted if still needed.",
            bundle.body.pre_cutover_tokens.len(),
            hostless_minted_lost.len()
        ));
        steps.push(format!(
            "Re-enroll every member ({}) on the restored 2.2.0 host and verify the device registry and group roles.",
            members.join(", ")
        ));
        steps.push("Require every member to leave 2.2.0 host mode: stop the 2.2.0 host service, remove/move group-client.json and any old host config/credentials on each member, then run `summrise-device hostless-genesis rollback-check --data <member-data>` for every member until it exits 0.".to_owned());
        steps.push("Move any old <data>/group-hostless/ from the failed attempt to the offline evidence directory before a new hostless genesis import; record cutover window, bundle/genesis hashes, last hostless fence, revocations performed and the rollback decision. v2.2.0 tag/mirror are not moved.".to_owned());
    } else {
        steps.push("Stop the hostless candidate on every member; keep the old host offline. No hostless admin write, token mint/revocation or epoch change occurred, so this is a clean restore.".to_owned());
        steps.push("Restore the 2.2.0 host backup (control/, role.json, group.json, epoch custody files, audit.db) into the hub data directory and reinstall/start the 2.2.0 host binaries.".to_owned());
        steps.push("Move <data>/group-hostless/ on every member to the offline evidence directory (discarded); restore each member's archived group-client.json and reinstall the 2.2.0 binary if it was upgraded.".to_owned());
        steps.push("Start the 2.2.0 host, verify /mcp/all and group status answer, and verify every member rejoins; no token revocation or epoch bump is needed for a clean restore.".to_owned());
        steps.push("Record the rollback window, bundle/genesis hashes and the rollback decision in evidence; v2.2.0 tag/mirror are not moved.".to_owned());
    }
    // Option (a) is documented as an alternative but never the selected plan here.
    steps.push(format!(
        "Option (a) alternative (not selected): {}",
        option_a.note
    ));

    let evidence_to_record = vec![
        format!("cutover window end (plan generated_at_ms): {now_ms}"),
        format!("bundle hash: {}", bundle.bundle_hash),
        format!("genesis id: {}", genesis.fence.id),
        format!("group id: {}", genesis.group_id),
        format!("last hostless fence: {head_id} (chain length {chain_length})"),
        format!("rollback class: {rollback_class}; option: {rollback_option}"),
        format!(
            "named pre-cutover revocations: {}",
            bundle
                .body
                .pre_cutover_tokens
                .iter()
                .map(|token| token.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        format!(
            "hostless-minted tokens lost: {}",
            hostless_minted_lost
                .iter()
                .map(|token| token.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        "every member left 2.2.0 host mode: attach rollback-check output (exit 0)".to_owned(),
        "v2.2.0 tag/mirror/canary untouched; old store restored from the offline backup".to_owned(),
    ];

    Ok(RollbackPlan {
        format: ROLLBACK_PLAN_FORMAT.to_owned(),
        version: ROLLBACK_PLAN_VERSION,
        generated_at_ms: now_ms,
        bundle_hash: bundle.bundle_hash.clone(),
        genesis_id: genesis.fence.id.clone(),
        group_id: genesis.group_id.clone(),
        bundle_epoch: bundle.body.epoch,
        hostless_epoch: epoch,
        last_hostless_fence: head_id,
        canonical_chain_length: chain_length,
        hostless_ops_applied: applied_ops,
        hostless_admin_writes: admin_writes,
        hostless_ledger_present: ledger_present,
        rollback_class: rollback_class.to_owned(),
        rollback_option: rollback_option.to_owned(),
        revoke_on_restored_host: bundle.body.pre_cutover_tokens.clone(),
        revoked_during_hostless,
        hostless_minted_lost,
        device_kind_replacement_required,
        re_enroll_members: members.clone(),
        leave_host_mode_required: members,
        option_a,
        steps,
        evidence_to_record,
    })
}

/// Read a rollback plan file.
pub fn read_rollback_plan(path: &Path) -> Result<RollbackPlan> {
    super::util::read_json(path, "rollback_plan_unreadable", "rollback plan")
}

/// Write a rollback plan file owner-only.
pub fn write_rollback_plan(path: &Path, plan: &RollbackPlan) -> Result<()> {
    let bytes = super::util::pretty_json(plan)?;
    super::util::write_private_file(path, &bytes)
}

/// Check member data directories for the "left 2.2.0 host mode" precondition.
///
/// A directory is clean when it carries none of the old group authority (`group-client.json`,
/// `control/group.json`, a hub `role.json`, old custody files). A remaining
/// `<data>/group-hostless/` is reported so the operator moves it aside before a fresh retry.
pub fn rollback_check(dirs: &[PathBuf]) -> RollbackCheckReport {
    let mut reports = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let facts: LegacyFacts = legacy::inspect_legacy_facts(dir);
        reports.push(DirRollbackCheck {
            data_dir: dir.display().to_string(),
            clean: facts.hard_files.is_empty(),
            host_mode: facts.host_mode,
            hard_files: facts
                .hard_files
                .iter()
                .map(|file| file.relative_path.clone())
                .collect(),
            hostless_state_present: facts.hostless_state_present,
            identity_id: facts.identity_id,
            identity_error: facts.identity_error,
            device_port: facts.device_port,
        });
    }
    RollbackCheckReport {
        clean: reports.iter().all(|report| report.clean),
        dirs: reports,
    }
}
