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
//!
//! Both functions authenticate the rollback inputs before deriving anything: the genesis must be
//! complete and admin-signed, its [`GenesisBundleBinding`] commits the embedded bundle's hash and
//! the pre-cutover/excluded accounting digest, the bundle must be signed by the operator-pinned
//! old host id, and the supplied `--bundle` must equal the admin-attested bundle. The option-(b)
//! revocation list and the `device`-kind replacement list are derived only from the
//! genesis-embedded bundle, so a swapped bundle or altered metadata cannot shorten them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::group::fence::HostlessStore;

use super::bundle::{rollback_metadata_digest, verify_bundle, Bundle, PreCutoverToken};
use super::error::{err, MigrationError, Result};
use super::genesis::{verify_genesis, GenesisFile, GenesisReport};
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
    /// Old host id the bundle signature was verified against (operator-pinned `--host-pubkey`).
    pub host_signer: String,
    /// Admin-attested digest of the pre-cutover/excluded accounting (see
    /// [`super::bundle::rollback_metadata_digest`]).
    pub rollback_metadata_digest: String,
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
    /// Derived only from the admin-attested bundle embedded in the genesis; always equal to the
    /// admin-signed `pre_cutover_tokens` list.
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
    /// Whether the directory exists as a directory.
    pub exists: bool,
    /// Whether the directory exists, carries a readable identity and no 2.2.0 host-mode
    /// authority files remain (host mode left).
    pub clean: bool,
    /// Why the directory is not clean (missing directory/identity), when applicable.
    pub problems: Vec<String>,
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
    /// True when every inspected directory is an existing data directory with a readable
    /// identity and clean of 2.2.0 host-mode authority.
    pub clean: bool,
    /// Per-directory facts.
    pub dirs: Vec<DirRollbackCheck>,
    /// The pinned old host id the bundle signature was verified against.
    pub host_signer: String,
    /// Bundle hash committed by the genesis admin binding.
    pub bundle_hash: String,
    /// Admin-attested digest of the pre-cutover/excluded accounting.
    pub rollback_metadata_digest: String,
    /// Genesis record id.
    pub genesis_id: String,
    /// Hostless group id.
    pub group_id: String,
    /// Option (b)'s signed revocation list: every pre-cutover token from the admin-attested
    /// bundle, equal to `genesis.bundle.body.pre_cutover_tokens`.
    pub revoke_on_restored_host: Vec<PreCutoverToken>,
    /// Pre-cutover `device`-kind tokens that need re-minting/replacement on a hostless retry.
    pub device_kind_replacement_required: Vec<PreCutoverToken>,
}

/// Authenticated rollback inputs shared by [`build_rollback_plan`] and [`rollback_check`].
struct AuthenticatedRollback {
    genesis_report: GenesisReport,
    /// The bundle embedded in the admin-signed genesis: the only source for rollback lists.
    bundle: Bundle,
}

/// Authenticate the rollback inputs before any rollback decision is derived.
///
/// 1. the genesis is complete and verified against the operator-pinned old-host signer, including
///    the admin-signed [`GenesisBundleBinding`] that commits `bundle_hash` and
///    [`rollback_metadata_digest`];
/// 2. the supplied bundle verifies against the same pinned old-host signer and equals the bundle
///    embedded in the genesis (a swapped bundle or different host key is refused);
/// 3. the pre-cutover/excluded accounting digest equals the admin-signed binding.
fn authenticate_rollback_inputs(
    bundle: &Bundle,
    genesis: &GenesisFile,
    expected_host_signer: &str,
) -> Result<AuthenticatedRollback> {
    let genesis_report = verify_genesis(genesis, expected_host_signer, true)?;
    let supplied_report = verify_bundle(bundle, expected_host_signer)?;
    if supplied_report.bundle_hash != genesis_report.bundle_hash || *bundle != genesis.bundle {
        return err(
            "rollback_mismatch",
            "the supplied bundle is not the admin-attested bundle embedded in the genesis document; refusing to derive rollback lists from a swapped or unauthenticated bundle",
        );
    }
    let attested_digest = rollback_metadata_digest(&genesis.bundle.body)?;
    if attested_digest != genesis.bundle_binding.rollback_metadata_digest
        || attested_digest != genesis_report.rollback_metadata_digest
    {
        return err(
            "rollback_mismatch",
            "the pre-cutover/excluded accounting digest does not match the admin-signed genesis bundle binding",
        );
    }
    Ok(AuthenticatedRollback {
        genesis_report,
        bundle: genesis.bundle.clone(),
    })
}

/// Pre-cutover `device`-kind tokens that need re-minting as fleet tokens (or replacing with the
/// local `/mcp` door) on a hostless retry, derived from the admin-attested bundle.
fn device_kind_replacements(bundle: &Bundle) -> Vec<PreCutoverToken> {
    bundle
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
        .collect()
}

/// Build the rollback plan for one device's hostless data directory.
///
/// `genesis` binds the hostless ledger to the signed bundle: the ledger's genesis id must equal
/// the genesis fence id and its group id must equal the genesis group id, so a rollback plan can
/// never mix state from a different migration attempt. The bundle and genesis are authenticated
/// first (see [`authenticate_rollback_inputs`]); every rollback list is derived from the
/// admin-attested bundle embedded in the genesis.
pub fn build_rollback_plan(
    bundle: &Bundle,
    genesis: &GenesisFile,
    expected_host_signer: &str,
    data_dir: &Path,
    now_ms: u64,
) -> Result<RollbackPlan> {
    let authenticated = authenticate_rollback_inputs(bundle, genesis, expected_host_signer)?;
    let genesis_report = &authenticated.genesis_report;
    let auth_bundle = &authenticated.bundle;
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

    // Every rollback list below is derived from the admin-attested bundle embedded in the
    // genesis, never from an unauthenticated bundle argument.
    let pre_ids: BTreeSet<&str> = auth_bundle
        .body
        .pre_cutover_tokens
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

    let revoked_during_hostless: Vec<PreCutoverToken> = auth_bundle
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
    let device_kind_replacement_required = device_kind_replacements(auth_bundle);

    let members: Vec<String> = auth_bundle
        .body
        .members
        .iter()
        .map(|m| m.id.clone())
        .collect();
    let option_a = OptionAStatus::new();
    let mut steps: Vec<String> = Vec::new();
    if admin_writes {
        steps.push("Stop the hostless candidate on every member; preserve each <data>/group-hostless/v1/ledger.json and this rollback plan as evidence; keep the old host offline.".to_owned());
        steps.push("Restore the 2.2.0 host backup (control/, role.json, group.json, epoch custody files, audit.db) into the hub data directory and reinstall/start the 2.2.0 host binaries.".to_owned());
        steps.push(format!(
            "On the restored 2.2.0 host, revoke each named pre-cutover token in `revoke_on_restored_host` ({} token(s)) through the host control API; verify the tokens list no longer shows them. Fresh hostless tokens ({}) are lost and must be re-minted if still needed.",
            auth_bundle.body.pre_cutover_tokens.len(),
            hostless_minted_lost.len()
        ));
        steps.push(format!(
            "Re-enroll every member ({}) on the restored 2.2.0 host and verify the device registry and group roles.",
            members.join(", ")
        ));
        steps.push("Require every member to leave 2.2.0 host mode: stop the 2.2.0 host service, remove/move group-client.json and any old host config/credentials on each member, then run `summrise-device hostless-genesis rollback-check --bundle <bundle.json> --genesis <genesis.json> --host-pubkey <old-host-id> --data <member-data>` for every member until it exits 0.".to_owned());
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
        format!("bundle hash: {}", auth_bundle.bundle_hash),
        format!("old host signer (pinned): {}", genesis_report.bundle_signer),
        format!(
            "admin-attested rollback metadata digest: {}",
            genesis.bundle_binding.rollback_metadata_digest
        ),
        format!("genesis id: {}", genesis.fence.id),
        format!("group id: {}", genesis.group_id),
        format!("last hostless fence: {head_id} (chain length {chain_length})"),
        format!("rollback class: {rollback_class}; option: {rollback_option}"),
        format!(
            "named pre-cutover revocations: {}",
            auth_bundle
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
        bundle_hash: auth_bundle.bundle_hash.clone(),
        host_signer: genesis_report.bundle_signer.clone(),
        rollback_metadata_digest: genesis.bundle_binding.rollback_metadata_digest.clone(),
        genesis_id: genesis.fence.id.clone(),
        group_id: genesis.group_id.clone(),
        bundle_epoch: auth_bundle.body.epoch,
        hostless_epoch: epoch,
        last_hostless_fence: head_id,
        canonical_chain_length: chain_length,
        hostless_ops_applied: applied_ops,
        hostless_admin_writes: admin_writes,
        hostless_ledger_present: ledger_present,
        rollback_class: rollback_class.to_owned(),
        rollback_option: rollback_option.to_owned(),
        revoke_on_restored_host: auth_bundle.body.pre_cutover_tokens.clone(),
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

/// Write a rollback plan file owner-only.
pub fn write_rollback_plan(path: &Path, plan: &RollbackPlan) -> Result<()> {
    let bytes = super::util::pretty_json(plan)?;
    super::util::write_private_file(path, &bytes)
}

/// Check member data directories for the "left 2.2.0 host mode" precondition, tied to the
/// authenticated migration bundle.
///
/// First authenticates the bundle/genesis exactly like [`build_rollback_plan`] (so a swapped
/// bundle, wrong old-host key or altered pre-cutover/excluded metadata is a refusal, not a clean
/// report), then derives the option-(b) revocation list from the admin-attested bundle. A
/// directory is clean only when it exists as a directory, carries a readable `identity.key` and
/// has none of the old group authority (`group-client.json`, `control/group.json`, a hub
/// `role.json`, old custody files). A missing or typo path, a missing identity, or a remaining
/// `<data>/group-hostless/` is reported so the operator fixes it before a fresh retry.
pub fn rollback_check(
    dirs: &[PathBuf],
    bundle: &Bundle,
    genesis: &GenesisFile,
    expected_host_signer: &str,
) -> Result<RollbackCheckReport> {
    let authenticated = authenticate_rollback_inputs(bundle, genesis, expected_host_signer)?;
    let genesis_report = &authenticated.genesis_report;
    let auth_bundle = &authenticated.bundle;
    let mut reports = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let exists = dir.is_dir();
        let facts: LegacyFacts = legacy::inspect_legacy_facts(dir);
        let mut problems: Vec<String> = Vec::new();
        if !exists {
            problems.push(format!(
                "data directory {} does not exist or is not a directory",
                dir.display()
            ));
        } else if let Some(error) = &facts.identity_error {
            problems.push(format!("identity.key is unreadable: {error}"));
        } else if facts.identity_id.is_none() {
            problems
                .push("identity.key is missing; pass an existing member data directory".to_owned());
        }
        let clean = problems.is_empty() && facts.hard_files.is_empty();
        reports.push(DirRollbackCheck {
            data_dir: dir.display().to_string(),
            exists,
            clean,
            problems,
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
    Ok(RollbackCheckReport {
        clean: reports.iter().all(|report| report.clean),
        dirs: reports,
        host_signer: genesis_report.bundle_signer.clone(),
        bundle_hash: auth_bundle.bundle_hash.clone(),
        rollback_metadata_digest: genesis.bundle_binding.rollback_metadata_digest.clone(),
        genesis_id: genesis.fence.id.clone(),
        group_id: genesis.group_id.clone(),
        revoke_on_restored_host: auth_bundle.body.pre_cutover_tokens.clone(),
        device_kind_replacement_required: device_kind_replacements(auth_bundle),
    })
}
