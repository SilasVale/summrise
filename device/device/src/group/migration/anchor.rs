//! Offline recovery-anchor tooling (design §9, §10.1, §10.6; operator decision §13.3).
//!
//! The recovery anchor is an Ed25519 key pair generated and kept off the runtime machines. Only
//! its public key enters the migration bundle and the genesis fence; the seed lives on the
//! operator's offline medium. This module provides the ceremony pieces the hostless design needs:
//!
//! - [`keygen`] creates a fresh anchor pair directly on an offline medium (refusing a directory
//!   that looks like a runtime data directory, so the seed cannot be minted onto a machine);
//! - [`inspect_seed`] prints the public key and fingerprint of a seed for custody records;
//! - [`sign_recovery`] verifies an unsigned recovery (or anchor-rotation) fence against a supplied
//!   canonical head (`prev_fence`) — including newly added admin/member acceptances and the
//!   anchor-rotation rules — and signs it with the current anchor seed. Only the anchor key that
//!   signed the previous fence may sign the next one; rotation is an anchor-signed recovery fence
//!   whose snapshot names the new anchor public key, after which the new anchor signs next.
//!
//! The runtime never holds the anchor seed. A stale or losing `prev_fence` is refused here (the
//! caller must supply the canonical head from an honest member's synced state or the offline
//! backup); the state core's own chain check remains the final authority when the materialized
//! fence meets a ledger.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::group::fence::{
    verify_recovery_anchor, FenceKind, FenceReason, FenceRecord, HostlessStore, Ledger,
};

use super::error::{err, fail, MigrationError, Result};
use super::util::{
    self, decode_hex_exact, encode_hex, is_id, key_id, parse_pubkey, read_seed_key, sha256_hex,
    sign_domain, verify_domain, DOMAIN_ADMIN_ACCEPT, DOMAIN_MEMBER_ACCEPT, DOMAIN_RECOVERY,
};

/// File name of the anchor seed written by [`keygen`] (owner-only; offline medium only).
pub const ANCHOR_SEED_FILE: &str = "anchor.seed";
/// File name of the anchor public key written by [`keygen`].
pub const ANCHOR_PUB_FILE: &str = "anchor.pub";
/// Format marker accepted by [`parse_recovery_proposal`].
pub const RECOVERY_PROPOSAL_FORMAT: &str = "summrise-hostless-recovery-proposal";
/// Proposal schema version.
pub const RECOVERY_PROPOSAL_VERSION: u32 = 1;

/// What [`keygen`] created.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeygenReport {
    /// Directory the offline pair was written to.
    pub dir: String,
    /// Path of the private seed file (owner-only; keep offline).
    pub seed_path: String,
    /// Path of the public key file.
    pub public_path: String,
    /// The 64-hex anchor public key to carry into the bundle/genesis.
    pub pubkey: String,
    /// Short fingerprint for custody records and screenshots.
    pub fingerprint: String,
}

/// Public facts about an anchor seed (never the seed itself).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AnchorInspectReport {
    /// Path of the seed file inspected.
    pub seed_path: String,
    /// The 64-hex public key derived from the seed.
    pub pubkey: String,
    /// Short fingerprint for custody records.
    pub fingerprint: String,
}

/// A recovery proposal: the canonical head the recovery extends and the unsigned recovery fence.
///
/// The same JSON file may instead be a bare unsigned [`FenceRecord`] when `--prev-fence` is
/// supplied separately; the wrapper is the self-contained export form the runbook recommends so
/// the `prev_fence` a recovery was prepared against travels with it and can be re-verified before
/// signing.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryProposal {
    /// [`RECOVERY_PROPOSAL_FORMAT`].
    pub format: String,
    /// [`RECOVERY_PROPOSAL_VERSION`].
    pub version: u32,
    /// The canonical head the recovery fence must extend (`prev_fence`).
    pub prev_fence: FenceRecord,
    /// The unsigned recovery fence (no admin signatures, no anchor signature yet).
    pub fence: FenceRecord,
}

/// Result of verifying an anchor-signed recovery/rotation fence against a previous fence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RecoveryReport {
    /// The previous (canonical head) fence id.
    pub prev_fence_id: String,
    /// The recovery fence id.
    pub recovery_fence_id: String,
    /// The group id (must match the previous fence).
    pub group_id: String,
    /// Generation of the recovery fence (`prev + 1`).
    pub generation: u64,
    /// Epoch before the recovery.
    pub previous_epoch: u64,
    /// Epoch after the recovery (strictly greater).
    pub new_epoch: u64,
    /// Anchor public key that signed this recovery (the previous snapshot's anchor).
    pub signed_by_anchor: String,
    /// Anchor public key after the recovery (equal unless this is a rotation).
    pub anchor_after: String,
    /// Whether the recovery rotates the anchor public key.
    pub rotated: bool,
    /// Newly added/re-admitted devices whose acceptances were verified.
    pub accepted_members: Vec<String>,
    /// Newly added admins whose acceptances were verified.
    pub accepted_admins: Vec<String>,
    /// Whether the whole fence was checked through the state core (`prev` was genesis or a
    /// `--ledger` chain was supplied); false means the envelope/prev rules were checked only.
    pub ledger_validated: bool,
}

/// Short, stable anchor fingerprint for custody records: 32 hex of SHA-256 over a domain line
/// and the raw 32-byte public key.
pub fn fingerprint(pubkey: &str) -> Result<String> {
    let raw = decode_hex_exact::<32>(pubkey)
        .ok_or_else(|| MigrationError::new("invalid_anchor_key", "not a 64-hex Ed25519 key"))?;
    if parse_pubkey(pubkey).is_none() {
        return err("invalid_anchor_key", "not a valid Ed25519 public key");
    }
    let mut input = Vec::with_capacity(32 + 1 + 32);
    input.extend_from_slice(b"summrise-anchor-fingerprint-v1");
    input.push(0);
    input.extend_from_slice(&raw);
    Ok(sha256_hex(&input)[..32].to_owned())
}

/// Whether a directory looks like a runtime device data directory (anchor seeds must never be
/// generated inside one).
fn looks_like_runtime_data_dir(dir: &Path) -> bool {
    [
        "identity.key",
        "group-client.json",
        "role.json",
        "control/group.json",
        "group-hostless/v1/ledger.json",
        "group-hostless",
        "device.lock",
    ]
    .iter()
    .any(|relative| util::under(dir, relative).exists())
}

/// Generate a fresh offline recovery anchor pair in `dir`.
///
/// Refuses an existing seed/public file (never overwrites an anchor), refuses a directory that
/// looks like a runtime data directory, and writes both files owner-only. The public key is
/// printed/returned for the bundle; the seed is for the offline medium only.
pub fn keygen(dir: &Path) -> Result<KeygenReport> {
    if looks_like_runtime_data_dir(dir) {
        return err(
            "anchor_in_runtime_dir",
            format!(
                "{} looks like a runtime device data directory; generate the anchor on the offline medium, never inside a device data directory",
                dir.display()
            ),
        );
    }
    let seed_path = dir.join(ANCHOR_SEED_FILE);
    let public_path = dir.join(ANCHOR_PUB_FILE);
    if seed_path.exists() || public_path.exists() {
        return err(
            "anchor_exists",
            format!(
                "an anchor already exists in {}; refusing to overwrite it",
                dir.display()
            ),
        );
    }
    util::prepare_backup_dir(dir, "anchor_dir_unusable")?;
    let mut seed = [0u8; 32];
    OsRng.fill_bytes(&mut seed);
    let key = SigningKey::from_bytes(&seed);
    let pubkey = key_id(&key);
    let fingerprint = fingerprint(&pubkey)?;
    util::write_private_file(&seed_path, format!("{}\n", encode_hex(&seed)).as_bytes())?;
    util::write_private_file(&public_path, format!("{pubkey}\n").as_bytes())?;
    Ok(KeygenReport {
        dir: dir.display().to_string(),
        seed_path: seed_path.display().to_string(),
        public_path: public_path.display().to_string(),
        pubkey,
        fingerprint,
    })
}

/// Inspect an anchor seed file: derive the public key and fingerprint without printing the seed.
pub fn inspect_seed(seed_path: &Path) -> Result<AnchorInspectReport> {
    let key = read_seed_key(seed_path)?;
    let pubkey = key_id(&key);
    let fingerprint = fingerprint(&pubkey)?;
    Ok(AnchorInspectReport {
        seed_path: seed_path.display().to_string(),
        pubkey,
        fingerprint,
    })
}

/// Read a public-key file (trimmed 64-hex) or a literal 64-hex argument.
pub fn read_or_parse_pubkey_file(path: &Path) -> Result<String> {
    let text = fs::read_to_string(path).map_err(|error| {
        fail(
            "anchor_pubkey_unreadable",
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    let key = text.trim().to_owned();
    if !is_id(&key) || parse_pubkey(&key).is_none() {
        return err(
            "invalid_anchor_key",
            format!(
                "{} does not hold one 64-hex Ed25519 public key",
                path.display()
            ),
        );
    }
    Ok(key)
}

/// Read a recovery proposal (wrapper `{format, version, prev_fence, fence}` or a bare fence plus
/// a separate `--prev-fence` file). The returned pair is `(prev_fence, fence_to_sign)`.
pub fn read_recovery_proposal(
    proposal_path: &Path,
    prev_override: Option<&Path>,
) -> Result<(FenceRecord, FenceRecord)> {
    let value: serde_json::Value = util::read_json(
        proposal_path,
        "recovery_proposal_unreadable",
        "recovery proposal",
    )?;
    // A bare `FenceRecord` also carries `prev_fence`, so the wrapper is recognized by its
    // `fence` member (and the recovery-proposal format marker), never by `prev_fence` alone.
    let is_wrapper = value.as_object().is_some_and(|object| {
        object.contains_key("fence")
            || object.get("format").and_then(serde_json::Value::as_str)
                == Some(RECOVERY_PROPOSAL_FORMAT)
    });
    let (embedded_prev, fence) = if is_wrapper {
        let wrapper: RecoveryProposal = serde_json::from_value(value).map_err(|error| {
            fail(
                "recovery_proposal_invalid",
                format!(
                    "{} is not a recovery proposal: {error}",
                    proposal_path.display()
                ),
            )
        })?;
        if wrapper.format != RECOVERY_PROPOSAL_FORMAT
            || wrapper.version != RECOVERY_PROPOSAL_VERSION
        {
            return err(
                "recovery_proposal_invalid",
                format!(
                    "unsupported recovery proposal format/version {:?}/{}",
                    wrapper.format, wrapper.version
                ),
            );
        }
        (Some(wrapper.prev_fence), wrapper.fence)
    } else {
        let fence: FenceRecord = serde_json::from_value(value).map_err(|error| {
            fail(
                "recovery_proposal_invalid",
                format!("{} is not a fence record: {error}", proposal_path.display()),
            )
        })?;
        (None, fence)
    };
    let prev_from_file = match prev_override {
        Some(path) => Some(util::read_json::<FenceRecord>(
            path,
            "prev_fence_unreadable",
            "canonical head fence",
        )?),
        None => None,
    };
    let prev = match (embedded_prev, prev_from_file) {
        (Some(embedded), Some(overridden)) => {
            if embedded.id != overridden.id
                || embedded
                    .signing_payload()
                    .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?
                    != overridden
                        .signing_payload()
                        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?
            {
                return err(
                    "recovery_mismatch",
                    "the proposal's embedded prev_fence disagrees with --prev-fence",
                );
            }
            embedded
        }
        (Some(embedded), None) => embedded,
        (None, Some(overridden)) => overridden,
        (None, None) => {
            return err(
                "recovery_missing_prev",
                "a recovery fence must name its canonical head: include prev_fence in the proposal or pass --prev-fence <canonical-head.json>",
            )
        }
    };
    Ok((prev, fence))
}

fn verify_acceptances(
    fence: &FenceRecord,
    prev: &FenceRecord,
    payload: &[u8],
) -> Result<(Vec<String>, Vec<String>)> {
    let old_members: BTreeSet<&str> = prev.snapshot.members.iter().map(String::as_str).collect();
    let new_members: BTreeSet<&str> = fence.snapshot.members.iter().map(String::as_str).collect();
    let added_members: Vec<String> = new_members
        .difference(&old_members)
        .map(|id| (*id).to_owned())
        .collect();
    let old_admins: BTreeSet<&str> = prev.snapshot.admins.iter().map(String::as_str).collect();
    let new_admins: BTreeSet<&str> = fence.snapshot.admins.iter().map(String::as_str).collect();
    let added_admins: Vec<String> = new_admins
        .difference(&old_admins)
        .map(|id| (*id).to_owned())
        .collect();

    for entry in &fence.admin_acceptances {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_ADMIN_ACCEPT, payload) {
            return err(
                "bad_acceptance",
                format!("the admin acceptance by {} does not verify", entry.signer),
            );
        }
    }
    for entry in &fence.member_acceptances {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_MEMBER_ACCEPT, payload) {
            return err(
                "bad_acceptance",
                format!("the member acceptance by {} does not verify", entry.signer),
            );
        }
    }
    for admin in &added_admins {
        if !fence
            .admin_acceptances
            .iter()
            .any(|entry| &entry.signer == admin)
        {
            return err(
                "missing_acceptance",
                format!("newly added admin {admin} has not accepted the recovery fence"),
            );
        }
    }
    for member in &added_members {
        if !fence
            .member_acceptances
            .iter()
            .any(|entry| &entry.signer == member)
        {
            return err(
                "missing_acceptance",
                format!(
                    "newly added/re-admitted member {member} has not accepted the recovery fence"
                ),
            );
        }
    }
    Ok((added_members, added_admins))
}

/// Validate a recovery/rotation fence against `prev` and (when `require_anchor_sig`) its anchor
/// signature. With `require_anchor_sig = false` the fence is the unsigned proposal to be signed.
pub fn validate_recovery(
    prev: &FenceRecord,
    fence: &FenceRecord,
    require_anchor_sig: bool,
) -> Result<RecoveryReport> {
    // The previous fence must itself be a well-formed fence envelope (the caller obtained the
    // canonical head from an honest member's synced state or the offline backup).
    prev.verify_envelope()
        .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    if prev.kind == FenceKind::Genesis {
        // A genesis record must carry every genesis admin's signature.
        Ledger::new(prev.clone())
            .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    }

    if fence.v != 1 {
        return err("recovery_invalid", "the recovery fence version must be 1");
    }
    if fence.kind != FenceKind::Fence || fence.reason != FenceReason::Recovery {
        return err(
            "recovery_invalid",
            "only a recovery fence can be anchor-signed",
        );
    }
    if fence.group_id != prev.group_id {
        return err(
            "recovery_invalid",
            "the recovery fence belongs to another group",
        );
    }
    if fence.generation != prev.generation.saturating_add(1) {
        return err(
            "recovery_invalid",
            "the recovery generation must be exactly the previous generation + 1",
        );
    }
    if fence.prev_fence.as_deref() != Some(prev.id.as_str()) {
        return err(
            "stale_prev_fence",
            format!(
                "the recovery names prev_fence {:?}, but the supplied canonical head is {}; obtain the current head from an honest member's synced state or the backup and re-prepare",
                fence.prev_fence, prev.id
            ),
        );
    }
    if fence.as_of_ms == 0 {
        return err(
            "invalid_timestamp",
            "the recovery timestamp must be positive",
        );
    }
    if !fence.ops.is_empty() {
        return err("recovery_invalid", "a recovery fence carries no operations");
    }
    if !fence.signatures.is_empty() {
        return err(
            "recovery_invalid",
            "a recovery fence carries no admin signatures; it is anchor-signed only",
        );
    }
    if !fence.snapshot.tokens.is_empty() || !fence.snapshot.revocations.is_empty() {
        return err(
            "recovery_invalid",
            "a recovery fence carries no tokens or revocations at the new epoch (tokens are re-minted)",
        );
    }
    if fence.snapshot.name != prev.snapshot.name {
        return err("recovery_invalid", "a recovery cannot rename the group");
    }
    if fence.snapshot.policy != prev.snapshot.policy {
        return err("recovery_invalid", "a recovery cannot change policy");
    }
    if fence.snapshot.epoch <= prev.snapshot.epoch {
        return err(
            "recovery_invalid",
            "a recovery must bump the epoch strictly above the previous epoch",
        );
    }
    if fence.snapshot.admins.is_empty() {
        return err(
            "recovery_invalid",
            "a recovery must leave a non-empty admin set",
        );
    }
    if !fence
        .snapshot
        .admins
        .iter()
        .all(|admin| fence.snapshot.members.contains(admin))
    {
        return err("recovery_invalid", "every admin must be a member");
    }

    // Anchor signature: present in a signed fence, absent (None) in a proposal. The envelope
    // check in the core requires the signature for recovery, so validate shape on a placeholder
    // copy when it is still absent.
    let shape_fence = if fence.anchor_sig.is_none() {
        let mut placeholder = fence.clone();
        placeholder.anchor_sig = Some("00".repeat(64));
        placeholder
    } else {
        fence.clone()
    };
    shape_fence
        .verify_envelope()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
    if fence.id
        != fence
            .compute_id()
            .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?
    {
        return err(
            "recovery_invalid",
            "the recovery fence id does not match its unsigned content",
        );
    }

    let payload = fence
        .signing_payload()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;

    // Acceptances from newly added/re-admitted devices and newly added admins.
    let (accepted_members, accepted_admins) = verify_acceptances(fence, prev, &payload)?;

    // Anchor key: the recovery is signed by the anchor named in the previous snapshot. A
    // rotation sets a different, separately generated new anchor in the new snapshot.
    let previous_anchor = prev.snapshot.anchor_pubkey.clone();
    let new_anchor = fence.snapshot.anchor_pubkey.clone();
    if parse_pubkey(&new_anchor).is_none() {
        return err(
            "invalid_anchor_key",
            "the recovery snapshot's anchor public key is not a valid Ed25519 key",
        );
    }
    let rotated = new_anchor != previous_anchor;
    if rotated {
        let member_ids: BTreeSet<&str> =
            fence.snapshot.members.iter().map(String::as_str).collect();
        if member_ids.contains(new_anchor.as_str()) {
            return err(
                "anchor_is_member",
                "the rotated anchor public key equals a member device id; generate a separate offline anchor key pair",
            );
        }
        if new_anchor == previous_anchor {
            return err(
                "recovery_invalid",
                "anchor rotation must change the public key",
            );
        }
    }

    if require_anchor_sig {
        match fence.anchor_sig.as_deref() {
            None => {
                return err(
                    "recovery_unsigned",
                    "the recovery fence carries no anchor signature",
                )
            }
            Some(_) => {
                if !verify_recovery_anchor(&previous_anchor, fence) {
                    return err(
                        "bad_anchor_signature",
                        "the recovery fence is not signed by the anchor named in the previous snapshot",
                    );
                }
            }
        }
    } else if fence.anchor_sig.is_some() {
        return err(
            "recovery_already_signed",
            "the proposal already carries an anchor signature; pass the signed fence to anchor-verify instead of re-signing it",
        );
    }

    Ok(RecoveryReport {
        prev_fence_id: prev.id.clone(),
        recovery_fence_id: fence.id.clone(),
        group_id: fence.group_id.clone(),
        generation: fence.generation,
        previous_epoch: prev.snapshot.epoch,
        new_epoch: fence.snapshot.epoch,
        signed_by_anchor: previous_anchor,
        anchor_after: new_anchor,
        rotated,
        accepted_members,
        accepted_admins,
        ledger_validated: false,
    })
}

/// Sign a recovery/rotation proposal with the offline anchor seed.
///
/// `prev` is the canonical head the proposal extends; `seed_path` is the current anchor's seed.
/// The seed's public key must equal `prev.snapshot.anchor_pubkey` (rotation is signed by the
/// outgoing anchor and names the new anchor in the recovery snapshot).
pub fn sign_recovery(
    prev: &FenceRecord,
    proposal: &FenceRecord,
    seed_path: &Path,
) -> Result<(FenceRecord, RecoveryReport)> {
    let key = read_seed_key(seed_path)?;
    let signer = key_id(&key);
    if signer != prev.snapshot.anchor_pubkey {
        return err(
            "anchor_key_mismatch",
            format!(
                "the seed in {} derives {signer}, but the previous fence names {} as the recovery anchor; only the current anchor can sign (rotation is signed by the outgoing anchor and names the new anchor in the snapshot)",
                seed_path.display(),
                prev.snapshot.anchor_pubkey
            ),
        );
    }
    // Validate the proposal unsigned first (this also checks every acceptance and the rotation
    // rules and refuses an already-signed fence).
    validate_recovery(prev, proposal, false)?;
    let payload = proposal
        .signing_payload()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
    let mut signed = proposal.clone();
    signed.anchor_sig = Some(sign_domain(&key, DOMAIN_RECOVERY, &payload));
    let report = validate_recovery(prev, &signed, true)?;

    // If the previous fence is a genesis, validate the whole chain through the core. For a
    // deeper chain the caller verifies the signed fence with `verify_recovery_with_ledger` (or
    // supplies the chain in slice 2/4's import path); the envelope, quorum-free recovery rules,
    // acceptances and anchor signature are already checked.
    if prev.kind == FenceKind::Genesis {
        let mut ledger = Ledger::new(prev.clone())
            .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
        ledger
            .insert_fence(signed.clone())
            .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
        let resolved = ledger
            .resolve()
            .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
        if resolved.head.id != signed.id || resolved.snapshot != signed.snapshot {
            return err(
                "recovery_invalid",
                "the state core did not select the recovery fence as the canonical head",
            );
        }
    }
    Ok((signed, report))
}

/// Verify an anchor-signed recovery fence against `prev` without signing (for members importing
/// a recovery blob). `ledger` optionally supplies the chain from genesis through `prev` so the
/// state core can validate the whole path; without it, the recovery is checked against `prev` only.
pub fn verify_recovery(
    prev: &FenceRecord,
    signed: &FenceRecord,
    ledger: Option<&mut Ledger>,
) -> Result<RecoveryReport> {
    let mut report = validate_recovery(prev, signed, true)?;
    if let Some(ledger) = ledger {
        ledger
            .insert_fence(signed.clone())
            .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
        let resolved = ledger
            .resolve()
            .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
        if resolved.head.id != signed.id || resolved.snapshot != signed.snapshot {
            return err(
                "recovery_invalid",
                "the state core did not select the recovery fence as the canonical head",
            );
        }
        report.ledger_validated = true;
    } else if prev.kind == FenceKind::Genesis {
        let mut ledger = Ledger::new(prev.clone())
            .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
        ledger
            .insert_fence(signed.clone())
            .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
        let resolved = ledger
            .resolve()
            .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
        if resolved.head.id != signed.id || resolved.snapshot != signed.snapshot {
            return err(
                "recovery_invalid",
                "the state core did not select the recovery fence as the canonical head",
            );
        }
        report.ledger_validated = true;
    }
    Ok(report)
}

/// Write a signed recovery fence (or a recovery proposal) owner-only.
pub fn write_fence(path: &Path, fence: &FenceRecord) -> Result<()> {
    let bytes = util::pretty_json(fence)?;
    util::write_private_file(path, &bytes)
}

/// Read a fence record file.
pub fn read_fence(path: &Path, label: &'static str) -> Result<FenceRecord> {
    util::read_json(path, "fence_unreadable", label)
}

/// Export the canonical head fence from a synced member data directory for a recovery ceremony
/// (design §10.1: an honest member's synced state is a canonical-head source; the offline backup
/// is the other). A recovery prepared on an offline/removed device must re-verify against this
/// head before it is signed; a stale or losing head is refused by [`validate_recovery`].
pub fn canonical_head_from_ledger(
    data_dir: &Path,
    expected_fence_id: Option<&str>,
) -> Result<FenceRecord> {
    let store = HostlessStore::new(data_dir);
    let ledger = store
        .load()
        .map_err(|error| MigrationError::new("ledger_unreadable", error.to_string()))?
        .ok_or_else(|| {
            MigrationError::new(
                "ledger_unreadable",
                format!(
                    "no hostless ledger under {}; a recovery needs the canonical head from a synced honest member or the backup",
                    data_dir.display()
                ),
            )
        })?;
    let resolved = ledger
        .resolve()
        .map_err(|error| MigrationError::new("ledger_invalid", error.to_string()))?;
    if let Some(id) = expected_fence_id {
        if resolved.head.id != id {
            return err(
                "fence_not_canonical",
                format!(
                    "fence {id} is not the canonical head (current head {}); a recovery must extend the canonical head",
                    resolved.head.id
                ),
            );
        }
    }
    Ok(resolved.head)
}
