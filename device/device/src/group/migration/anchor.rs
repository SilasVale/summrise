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
use std::path::Path;

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::group::fence::{
    verify_recovery_anchor, FenceKind, FenceReason, FenceRecord, HostlessStore, Ledger, OpRecord,
    Snapshot, TokenRevocation,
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
/// Format marker of a canonical-head proof exported by `anchor-head --proof-out` or embedded in
/// a recovery proposal.
pub const CANONICAL_HEAD_FORMAT: &str = "summrise-hostless-canonical-head";
/// Canonical-head proof schema version.
pub const CANONICAL_HEAD_VERSION: u32 = 1;
/// The slice-2 page/node recovery export kind (`recovery/export` envelope), accepted as a head
/// proof source by the offline tooling when saved as JSON or as its base64url blob.
pub const RECOVERY_HEAD_KIND: &str = "recovery_head";
/// Maximum decoded blob bytes accepted by [`blob_encode`]/[`blob_decode`] and the CLI blob
/// helper; matches slice-2's wire blob bound.
pub const MAX_RECOVERY_BLOB_BYTES: usize = 1024 * 1024;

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
    /// Chain proof for `prev_fence` (genesis + fence copies) so `anchor-sign` can validate a
    /// non-genesis head without trusting a bare fence. Optional because older proposals and
    /// genesis-only ceremonies can carry no proof.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_proof: Option<CanonicalHeadProof>,
    /// Acceptances the prepared body requires under core R9; informational for the operator and
    /// re-computed independently by `anchor-sign`/`anchor-verify`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acceptance_spec: Option<AcceptanceSpec>,
    /// The unsigned recovery fence (no admin signatures, no anchor signature yet).
    pub fence: FenceRecord,
}

/// Acceptance spec of a recovery body: newly added/re-admitted members sign member acceptance;
/// newly added admins that were not already members sign admin acceptance (core R9). Promoting an
/// existing member to admin needs no admin acceptance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcceptanceSpec {
    /// Newly added/re-admitted devices (old members absent, new members present), sorted.
    pub required_member_acceptances: Vec<String>,
    /// Added admins that were not already members, sorted.
    pub required_admin_acceptances: Vec<String>,
}

/// A canonical-head proof: the genesis fence and the stored fence copies of a synced member's
/// ledger, plus the canonical head they resolve to. [`verify_head_proof`] re-runs the state-core
/// resolution; a stale, losing or fabricated non-genesis head is refused.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanonicalHeadProof {
    /// [`CANONICAL_HEAD_FORMAT`].
    pub format: String,
    /// [`CANONICAL_HEAD_VERSION`].
    pub version: u32,
    /// The resolved canonical head this proof backs.
    pub head: FenceRecord,
    /// The genesis fence (chain root).
    pub genesis: FenceRecord,
    /// Stored fence copies after genesis (deterministic order); includes co-signed copies and
    /// pending/losing records, exactly as the member ledger stores them.
    pub fences: Vec<FenceRecord>,
    /// Stored operations referenced by the chain's fences (for example a committed token
    /// revocation). A fence whose `ops` are missing cannot be re-validated by the state core, so
    /// the proof carries them; older proofs and the page recovery blob may omit them (empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<OpRecord>,
}

/// Result of [`prepare_recovery`]: the unsigned proposal plus a human/machine report.
#[derive(Clone, Debug)]
pub struct PreparedRecovery {
    /// The wrapper the anchor signs (`prev_fence`, proof, acceptance spec, unsigned fence).
    pub proposal: RecoveryProposal,
    /// Report for the operator (fence id, retained tombstones, required acceptances).
    pub report: PrepareReport,
}

/// Report for `anchor-prepare`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PrepareReport {
    /// The canonical head the recovery extends.
    pub prev_fence_id: String,
    /// The computed unsigned recovery fence id (the anchor signs this record).
    pub recovery_fence_id: String,
    /// The group id (unchanged from `prev`).
    pub group_id: String,
    /// `prev.generation + 1`.
    pub generation: u64,
    /// Epoch before the recovery.
    pub previous_epoch: u64,
    /// Epoch the recovery sets (strictly greater).
    pub new_epoch: u64,
    /// Anchor public key before the recovery.
    pub anchor_before: String,
    /// Anchor public key after the recovery (equal unless this is a rotation).
    pub anchor_after: String,
    /// Whether the anchor rotates.
    pub rotated: bool,
    /// Full member set the recovery installs.
    pub members: Vec<String>,
    /// Full admin set the recovery installs.
    pub admins: Vec<String>,
    /// Unexpired prior tombstones the recovery carries (core `retained_revocations` rule).
    pub retained_revocations: Vec<TokenRevocation>,
    /// Acceptances the body requires before it can be applied.
    pub acceptance_spec: AcceptanceSpec,
    /// Whether the body was cross-checked against the core candidate inspection/ledger.
    pub ledger_validated: bool,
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
    /// Added admins whose admin acceptance is still missing. Empty unless the caller explicitly
    /// allowed pending acceptances (`--allow-pending-acceptances`): the fence then awaits the
    /// page-side acceptance round after import.
    pub missing_admin_acceptances: Vec<String>,
    /// Added/re-admitted members whose member acceptance is still missing. Empty unless the
    /// caller explicitly allowed pending acceptances.
    pub missing_member_acceptances: Vec<String>,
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

/// Generate a fresh offline recovery anchor pair in `dir`.
///
/// Refuses an existing seed/public file (never overwrites an anchor), refuses a target that is a
/// runtime device data directory **or any subdirectory of one** (ancestor check: a seed minted
/// under `<data>/offline-anchor` still lives on the runtime machine), and writes both files
/// owner-only. The public key is printed/returned for the bundle; the seed is for the offline
/// medium only.
pub fn keygen(dir: &Path) -> Result<KeygenReport> {
    if let Some(runtime_dir) = util::runtime_data_ancestor(dir) {
        return err(
            "anchor_in_runtime_dir",
            format!(
                "{} is inside runtime device data directory {}; generate the anchor on the offline medium, never inside or under a device data directory",
                dir.display(),
                runtime_dir.display()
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
    util::write_private_file_unchecked(&seed_path, format!("{}\n", encode_hex(&seed)).as_bytes())?;
    util::write_private_file_unchecked(&public_path, format!("{pubkey}\n").as_bytes())?;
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

/// A parsed recovery proposal/signed-recovery file: the previous head, the fence, the optional
/// embedded/preload chain proof, and the optional prepared acceptance spec.
#[derive(Clone, Debug)]
pub struct ProposalFile {
    /// The canonical head the fence extends.
    pub prev: FenceRecord,
    /// The unsigned proposal or signed recovery fence.
    pub fence: FenceRecord,
    /// A verified-basis chain proof for `prev`, if the file or `--prev-fence`/`--data` supplied
    /// one. `None` is only acceptable for a genesis `prev` (self-proving).
    pub proof: Option<CanonicalHeadProof>,
    /// Acceptance spec written by `anchor-prepare`, if present.
    pub acceptance_spec: Option<AcceptanceSpec>,
}

/// Read a recovery proposal wrapper (`{format, version, prev_fence, [prev_proof],
/// [acceptance_spec], fence}`), a bare fence, or a signed recovery fence, resolving the previous
/// head from (in order) the wrapper, `--prev-fence` (proof/head/page blob), or `--data` (synced
/// member ledger). A non-genesis prev with no chain proof or ledger is refused
/// `prev_fence_unverified` later by [`resolve_prev_context`]; this reader refuses a missing prev.
pub fn read_recovery_proposal_full(
    proposal_path: &Path,
    prev_override: Option<&Path>,
    data_dir: Option<&Path>,
) -> Result<ProposalFile> {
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
    let (embedded_prev, fence, embedded_proof, acceptance_spec) = if is_wrapper {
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
        (
            Some(wrapper.prev_fence),
            wrapper.fence,
            wrapper.prev_proof,
            wrapper.acceptance_spec,
        )
    } else {
        let fence: FenceRecord = serde_json::from_value(value).map_err(|error| {
            fail(
                "recovery_proposal_invalid",
                format!("{} is not a fence record: {error}", proposal_path.display()),
            )
        })?;
        (None, fence, None, None)
    };
    let (override_proof, override_head) = match prev_override {
        Some(path) => match read_head_input(path)? {
            HeadInput::Proof(proof) => {
                // A supplied head proof must itself resolve through the state core before use.
                let _ = verify_head_proof(&proof)?;
                let proof = *proof;
                (Some(proof.clone()), Some(proof.head))
            }
            HeadInput::Bare(fence) => (None, Some(*fence)),
        },
        None => (None, None),
    };
    if let Some(proof) = &embedded_proof {
        let _ = verify_head_proof(proof)?;
    }
    let (prev, proof) = match (embedded_prev, override_head, override_proof) {
        (Some(embedded), Some(head), maybe_proof) => {
            if !heads_match(&embedded, &head) {
                return err(
                    "recovery_mismatch",
                    "the proposal's embedded prev_fence disagrees with --prev-fence",
                );
            }
            if let Some(proof) = maybe_proof {
                if !heads_match(&proof.head, &embedded) {
                    return err(
                        "recovery_mismatch",
                        "the proposal's embedded prev_fence disagrees with --prev-fence",
                    );
                }
                (embedded, Some(proof))
            } else {
                // A bare head override (the page's plain canonical-head.json / anchor-head --out)
                // is only a cross-check; the embedded proof from anchor-prepare is the proof.
                if let Some(embedded_proof) = &embedded_proof {
                    if !heads_match(&embedded_proof.head, &embedded) {
                        return err(
                            "recovery_mismatch",
                            "the proposal's embedded prev_proof disagrees with prev_fence",
                        );
                    }
                    (embedded, Some(embedded_proof.clone()))
                } else {
                    (embedded, None)
                }
            }
        }
        (Some(embedded), None, None) => (embedded, embedded_proof),
        (Some(embedded), None, Some(proof)) => {
            if !heads_match(&proof.head, &embedded) {
                return err(
                    "recovery_mismatch",
                    "the proposal's embedded prev_fence disagrees with its prev_proof",
                );
            }
            (embedded, Some(proof))
        }
        (None, Some(head), maybe_proof) => (head, maybe_proof),
        (None, None, Some(proof)) => (proof.head.clone(), Some(proof)),
        (None, None, None) => {
            if let Some(data_dir) = data_dir {
                let (head, proof) = canonical_head_proof_from_ledger(data_dir, None)?;
                (head, Some(proof))
            } else {
                return err(
                    "recovery_missing_prev",
                    "a recovery fence must name its canonical head: include prev_fence in the proposal, pass --prev-fence <head-or-proof> (from anchor-head --proof-out or the page recovery blob), or pass --data <synced-member-data>",
                );
            }
        }
    };
    Ok(ProposalFile {
        prev,
        fence,
        proof,
        acceptance_spec,
    })
}

// Public convenience wrappers over the CLI's proof-aware / explicit-policy entries
// (`read_recovery_proposal_full`, `sign_recovery_with_context_opts`,
// `verify_recovery_with_context_opts`, `canonical_head_proof_from_ledger`, `blob_decode`). They
// are kept for embedders and exercised by the anchor and migration tests, so each carries a
// targeted dead-code allow in the non-test build (slice-5 review P1-5).
/// Read a recovery proposal (wrapper or bare fence plus a separate `--prev-fence` file) and
/// return `(prev_fence, fence_to_sign)`. See [`read_recovery_proposal_full`] for the proof-aware
/// reader used by the CLI.
#[allow(dead_code)]
pub fn read_recovery_proposal(
    proposal_path: &Path,
    prev_override: Option<&Path>,
) -> Result<(FenceRecord, FenceRecord)> {
    let file = read_recovery_proposal_full(proposal_path, prev_override, None)?;
    Ok((file.prev, file.fence))
}

/// The core's unexpired-tombstone rule (`retained_revocations` in `fence/chain.rs`): a recovery
/// must carry exactly the prior tombstones whose expiry is absent or after `as_of_ms`. Mirroring
/// it here keeps the anchor tooling from emitting a fence the state core would ignore; the tests
/// compare the result against `Ledger::resolve`/`inspect_candidate`.
fn retained_revocations(revocations: &[TokenRevocation], as_of_ms: u64) -> Vec<TokenRevocation> {
    revocations
        .iter()
        .filter(|revocation| {
            revocation
                .expires_at_ms
                .is_none_or(|expiry| expiry > as_of_ms)
        })
        .cloned()
        .collect()
}

struct RecoveryBodyCheck {
    report: RecoveryReport,
    required_members: Vec<String>,
    required_admins: Vec<String>,
}

fn verify_attached_acceptances(fence: &FenceRecord, payload: &[u8]) -> Result<()> {
    for entry in &fence.admin_acceptances {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_ADMIN_ACCEPT, payload) {
            return err(
                "bad_acceptance",
                format!("the admin acceptance by {} does not verify", entry.signer),
            );
        }
        if !fence
            .snapshot
            .admins
            .iter()
            .any(|admin| admin == &entry.signer)
        {
            return err(
                "invalid_acceptance",
                format!(
                    "the admin acceptance by {} is not from an admin in the recovery snapshot",
                    entry.signer
                ),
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
        if !fence
            .snapshot
            .members
            .iter()
            .any(|member| member == &entry.signer)
        {
            return err(
                "invalid_acceptance",
                format!(
                    "the member acceptance by {} is not from a member in the recovery snapshot",
                    entry.signer
                ),
            );
        }
    }
    Ok(())
}

/// Validate the recovery body, anchor shape/signature mode and rotation rules, and compute the
/// acceptances core R9 requires. Attached acceptance signatures are verified; presence of the
/// required ones is checked by [`require_acceptances`] (so `anchor-prepare` can emit an unsigned
/// proposal that names who must accept, while `anchor-sign`/`anchor-verify` require them).
fn check_recovery_body(
    prev: &FenceRecord,
    fence: &FenceRecord,
    require_anchor_sig: bool,
    history_members: &BTreeSet<String>,
) -> Result<RecoveryBodyCheck> {
    // The previous fence must itself be a well-formed fence envelope. Chain provenance is the
    // caller's job (`resolve_prev_context` in the CLI path); a genesis record is self-proving.
    prev.verify_envelope()
        .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    if prev.kind == FenceKind::Genesis {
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
    if !fence.snapshot.tokens.is_empty() {
        return err(
            "recovery_invalid",
            "a recovery fence carries no live tokens at the new epoch (tokens are re-minted)",
        );
    }
    // Core rule (fence/chain.rs analyze_recovery): a recovery carries only the unexpired prior
    // tombstones, never empty-revocation when the previous snapshot still has live tombstones.
    let expected_revocations = retained_revocations(&prev.snapshot.revocations, fence.as_of_ms);
    if fence.snapshot.revocations != expected_revocations {
        return err(
            "recovery_invalid",
            "a recovery must carry only the unexpired prior revocations (retained_revocations of the previous snapshot); prepare it with anchor-prepare",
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
    fence
        .snapshot
        .validate_shape()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;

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

    // R9 acceptances: newly added/re-admitted devices sign member acceptance; an added admin
    // that was already a member (promotion via recovery) needs no admin acceptance; a new
    // non-member admin signs both (admin required here, member required above).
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
    let required_admins: Vec<String> = added_admins
        .iter()
        .filter(|admin| !old_members.contains(admin.as_str()))
        .cloned()
        .collect();
    verify_attached_acceptances(fence, &payload)?;

    // Anchor key: the recovery is signed by the anchor named in the previous snapshot. A
    // rotation sets a different, separately generated new anchor; it must never be a current or
    // removed member, or a historical member such as the old host key.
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
        let mut forbidden: BTreeSet<&str> = new_members.iter().copied().collect();
        forbidden.extend(prev.snapshot.members.iter().map(String::as_str));
        forbidden.extend(history_members.iter().map(String::as_str));
        if forbidden.contains(new_anchor.as_str()) {
            return err(
                "anchor_is_member",
                "the rotated anchor public key equals a current or removed member device id (including the old host key); generate a separate offline anchor key pair",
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

    let required_members = added_members.clone();
    let report = RecoveryReport {
        prev_fence_id: prev.id.clone(),
        recovery_fence_id: fence.id.clone(),
        group_id: fence.group_id.clone(),
        generation: fence.generation,
        previous_epoch: prev.snapshot.epoch,
        new_epoch: fence.snapshot.epoch,
        signed_by_anchor: previous_anchor,
        anchor_after: new_anchor,
        rotated,
        accepted_members: required_members.clone(),
        accepted_admins: required_admins.clone(),
        missing_admin_acceptances: Vec::new(),
        missing_member_acceptances: Vec::new(),
        ledger_validated: false,
    };
    Ok(RecoveryBodyCheck {
        report,
        required_members,
        required_admins,
    })
}

fn require_acceptances(
    fence: &FenceRecord,
    required_members: &[String],
    required_admins: &[String],
) -> Result<()> {
    let (missing_admins, missing_members) =
        missing_required_acceptances(fence, required_members, required_admins);
    if let Some(admin) = missing_admins.first() {
        return err(
            "admin_acceptance",
            format!("newly added admin {admin} has not accepted the recovery fence"),
        );
    }
    if let Some(member) = missing_members.first() {
        return err(
            "missing_acceptance",
            format!("newly added/re-admitted member {member} has not accepted the recovery fence"),
        );
    }
    Ok(())
}

/// Required R9 acceptances that the fence does not carry yet, split into admin and member lists.
fn missing_required_acceptances(
    fence: &FenceRecord,
    required_members: &[String],
    required_admins: &[String],
) -> (Vec<String>, Vec<String>) {
    let missing_admins: Vec<String> = required_admins
        .iter()
        .filter(|admin| {
            !fence
                .admin_acceptances
                .iter()
                .any(|entry| &entry.signer == *admin)
        })
        .cloned()
        .collect();
    let missing_members: Vec<String> = required_members
        .iter()
        .filter(|member| {
            !fence
                .member_acceptances
                .iter()
                .any(|entry| &entry.signer == *member)
        })
        .cloned()
        .collect();
    (missing_admins, missing_members)
}

#[allow(dead_code)]
fn validate_recovery_with_history(
    prev: &FenceRecord,
    fence: &FenceRecord,
    require_anchor_sig: bool,
    history_members: &BTreeSet<String>,
) -> Result<RecoveryReport> {
    let check = check_recovery_body(prev, fence, require_anchor_sig, history_members)?;
    require_acceptances(fence, &check.required_members, &check.required_admins)?;
    Ok(check.report)
}

/// Validate a recovery/rotation fence against `prev` and (when `require_anchor_sig`) its anchor
/// signature. With `require_anchor_sig = false` the fence is the unsigned proposal to be signed.
///
/// This checks the fence body, acceptances and rotation rules. It assumes `prev` is the
/// canonical head the caller trusts; the CLI validates a non-genesis `prev` against a chain
/// proof/ledger through [`resolve_prev_context`] and [`sign_recovery_with_context`].
#[allow(dead_code)]
pub fn validate_recovery(
    prev: &FenceRecord,
    fence: &FenceRecord,
    require_anchor_sig: bool,
) -> Result<RecoveryReport> {
    let mut history: BTreeSet<String> = prev.snapshot.members.iter().cloned().collect();
    history.extend(fence.snapshot.members.iter().cloned());
    validate_recovery_with_history(prev, fence, require_anchor_sig, &history)
}

/// Build a canonical-head proof from a synced member's ledger (genesis + stored fence copies +
/// resolved head). This is the only accepted basis for a non-genesis `prev_fence`.
pub fn proof_from_ledger(ledger: &Ledger) -> Result<CanonicalHeadProof> {
    let resolved = ledger
        .resolve()
        .map_err(|error| MigrationError::new("ledger_invalid", error.to_string()))?;
    Ok(CanonicalHeadProof {
        format: CANONICAL_HEAD_FORMAT.to_owned(),
        version: CANONICAL_HEAD_VERSION,
        head: resolved.head,
        genesis: ledger.genesis().clone(),
        fences: ledger.fences(),
        ops: ledger.ops(),
    })
}

/// Re-run the state core over a claimed canonical-head proof and return the resolved ledger.
/// Refuses a proof whose genesis is invalid, whose fence copies do not authenticate, or whose
/// resolved head is not the declared head (a stale, losing or fabricated non-genesis head).
pub fn verify_head_proof(proof: &CanonicalHeadProof) -> Result<Ledger> {
    if proof.format != CANONICAL_HEAD_FORMAT || proof.version != CANONICAL_HEAD_VERSION {
        return err(
            "prev_fence_invalid",
            format!(
                "unsupported canonical-head proof format/version {:?}/{}; expected {CANONICAL_HEAD_FORMAT}/{CANONICAL_HEAD_VERSION}",
                proof.format, proof.version
            ),
        );
    }
    let mut ledger = Ledger::new(proof.genesis.clone())
        .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    for op in &proof.ops {
        ledger
            .insert_op(op.clone())
            .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    }
    for copy in &proof.fences {
        if copy.id == proof.genesis.id {
            continue;
        }
        ledger
            .insert_fence(copy.clone())
            .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    }
    let resolved = ledger
        .resolve()
        .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    let declared_payload = proof
        .head
        .signing_payload()
        .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    let resolved_payload = resolved
        .head
        .signing_payload()
        .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
    if resolved.head.id != proof.head.id
        || resolved_payload != declared_payload
        || resolved.head.snapshot != proof.head.snapshot
        || resolved.head.reason != proof.head.reason
    {
        let ops_hint = if !proof.head.ops.is_empty() && proof.ops.is_empty() {
            "; the proof carries no operations referenced by the head fence (the page recovery blob does not include operations yet) — export the head with `anchor-head --data <synced-member-data> --proof-out <proof.json>` or pass --data"
        } else {
            ""
        };
        return err(
            "prev_fence_invalid",
            format!(
                "the canonical-head proof resolves to {} (generation {}), not the declared head {}{ops_hint}",
                resolved.head.id, resolved.head.generation, proof.head.id
            ),
        );
    }
    Ok(ledger)
}

fn historical_members(ledger: &Ledger, prev: &FenceRecord) -> BTreeSet<String> {
    let mut members: BTreeSet<String> = ledger.genesis().snapshot.members.iter().cloned().collect();
    for copy in ledger.fences() {
        members.extend(copy.snapshot.members.iter().cloned());
    }
    members.extend(prev.snapshot.members.iter().cloned());
    members
}

fn heads_match(left: &FenceRecord, right: &FenceRecord) -> bool {
    left.id == right.id
        && left
            .signing_payload()
            .ok()
            .zip(right.signing_payload().ok())
            .is_some_and(|(left, right)| left == right)
        && left.snapshot == right.snapshot
}

/// A verified previous-head context: the canonical head, the chain proof for it, the resolved
/// ledger (genesis through head) and every member id that has ever appeared in the chain
/// (historical-member check for anchor rotation).
#[derive(Debug)]
pub struct PrevContext {
    /// The canonical head the recovery extends.
    pub head: FenceRecord,
    /// Proof binding `head` to the genesis chain.
    pub proof: CanonicalHeadProof,
    /// Resolved ledger at `head`.
    pub ledger: Ledger,
    /// Every member id seen in the genesis/chain (including removed members and the old host).
    pub historical_members: BTreeSet<String>,
}

/// Resolve and verify the previous-head context for a recovery ceremony.
///
/// - `data_dir`: a synced member's (or offline backup's) data directory; the canonical head must
///   equal `prev` and the chain is loaded from the hostless ledger.
/// - `proof`: a proof from `anchor-head --proof-out`/page recovery export/embedded proposal; the
///   state core must resolve it to `prev`.
/// - A genesis `prev` is self-proving (no proof needed); any non-genesis `prev` without a
///   ledger or chain proof is refused `prev_fence_unverified` — an arbitrary fence envelope is
///   never trusted as a head.
pub fn resolve_prev_context(
    prev: &FenceRecord,
    proof: Option<&CanonicalHeadProof>,
    data_dir: Option<&Path>,
) -> Result<PrevContext> {
    let data_ledger = match data_dir {
        Some(data_dir) => {
            let ledger = HostlessStore::new(data_dir)
                .load()
                .map_err(|error| MigrationError::new("ledger_unreadable", error.to_string()))?
                .ok_or_else(|| {
                    MigrationError::new(
                        "ledger_unreadable",
                        format!(
                            "no hostless ledger under {}; supply a synced honest member's data directory",
                            data_dir.display()
                        ),
                    )
                })?;
            let resolved = ledger
                .resolve()
                .map_err(|error| MigrationError::new("ledger_invalid", error.to_string()))?;
            if !heads_match(&resolved.head, prev) {
                return err(
                    "prev_fence_not_canonical",
                    format!(
                        "the supplied --data head is {} (generation {}), not the proposal's prev_fence {}; obtain the current head from an honest member and re-prepare",
                        resolved.head.id, resolved.head.generation, prev.id
                    ),
                );
            }
            Some(ledger)
        }
        None => None,
    };
    let proof_ledger = match proof {
        Some(proof) => {
            let ledger = verify_head_proof(proof)?;
            let resolved = ledger
                .resolve()
                .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
            if !heads_match(&resolved.head, prev) {
                return err(
                    "prev_fence_invalid",
                    format!(
                        "the chain proof resolves to {}, but the proposal names prev_fence {}",
                        resolved.head.id, prev.id
                    ),
                );
            }
            Some(ledger)
        }
        None => None,
    };
    let ledger = match (data_ledger, proof_ledger) {
        (Some(ledger), Some(other)) => {
            let resolved = ledger
                .resolve()
                .map_err(|error| MigrationError::new("ledger_invalid", error.to_string()))?;
            let other_resolved = other
                .resolve()
                .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?;
            if !heads_match(&resolved.head, &other_resolved.head) {
                return err(
                    "prev_fence_invalid",
                    "the chain proof disagrees with the canonical head in --data",
                );
            }
            ledger
        }
        (Some(ledger), None) | (None, Some(ledger)) => ledger,
        (None, None) => {
            if prev.kind == FenceKind::Genesis {
                Ledger::new(prev.clone())
                    .map_err(|error| MigrationError::new("prev_fence_invalid", error.to_string()))?
            } else {
                return err(
                    "prev_fence_unverified",
                    format!(
                        "prev_fence {} (generation {}) is a non-genesis head without a chain proof; pass --data <synced-member-data> or a proof from `anchor-head --proof-out` (or the page recovery blob); an arbitrary fence envelope is never trusted as the canonical head",
                        prev.id, prev.generation
                    ),
                );
            }
        }
    };
    let resolved = ledger
        .resolve()
        .map_err(|error| MigrationError::new("ledger_invalid", error.to_string()))?;
    if !heads_match(&resolved.head, prev) {
        return err(
            "prev_fence_not_canonical",
            format!(
                "the verified chain resolves to {}, not prev_fence {}",
                resolved.head.id, prev.id
            ),
        );
    }
    let prepared_proof = proof_from_ledger(&ledger)?;
    let members = historical_members(&ledger, prev);
    Ok(PrevContext {
        head: resolved.head,
        proof: prepared_proof,
        ledger,
        historical_members: members,
    })
}

/// Read a canonical-head proof/head file for `--prev-fence` / `anchor-prepare`:
/// - `anchor-head --proof-out` JSON (`summrise-hostless-canonical-head`),
/// - the page/node `recovery_head` export envelope as JSON or as its base64url blob,
/// - a bare **genesis** fence (self-proving; a bare non-genesis fence is refused
///   `prev_fence_unverified` because it carries no chain),
/// - or the base64url blob text of any of the above.
enum HeadInput {
    Proof(Box<CanonicalHeadProof>),
    Bare(Box<FenceRecord>),
}

fn read_head_input(path: &Path) -> Result<HeadInput> {
    let text = fs::read_to_string(path).map_err(|error| {
        fail(
            "prev_fence_unreadable",
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    let trimmed = text.trim();
    let value: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(value) => value,
        Err(_) => {
            let bytes = blob_decode(trimmed).map_err(|_| {
                fail(
                    "prev_fence_invalid",
                    format!(
                        "{} is neither JSON nor a base64url recovery blob",
                        path.display()
                    ),
                )
            })?;
            serde_json::from_slice(&bytes).map_err(|error| {
                fail(
                    "prev_fence_invalid",
                    format!("the blob in {} is not JSON: {error}", path.display()),
                )
            })?
        }
    };
    let object = value.as_object().ok_or_else(|| {
        MigrationError::new(
            "prev_fence_invalid",
            format!("{} does not hold a fence/head proof", path.display()),
        )
    })?;
    if object.get("format").and_then(serde_json::Value::as_str) == Some(CANONICAL_HEAD_FORMAT) {
        let proof: CanonicalHeadProof = serde_json::from_value(value).map_err(|error| {
            fail(
                "prev_fence_invalid",
                format!("{} is not a canonical-head proof: {error}", path.display()),
            )
        })?;
        return Ok(HeadInput::Proof(Box::new(proof)));
    }
    if object.get("kind").and_then(serde_json::Value::as_str) == Some(RECOVERY_HEAD_KIND)
        || (object.get("fence").is_some() && object.get("genesis").is_some())
    {
        // Slice-2/4 page recovery export: `{v, kind:"recovery_head", fence, genesis, fences, ...}`.
        let head: FenceRecord = object
            .get("fence")
            .cloned()
            .ok_or_else(|| {
                MigrationError::new("prev_fence_invalid", "the recovery head has no fence")
            })
            .and_then(|value| {
                serde_json::from_value(value).map_err(|error| {
                    MigrationError::new(
                        "prev_fence_invalid",
                        format!("the recovery head fence is malformed: {error}"),
                    )
                })
            })?;
        let genesis: FenceRecord = object
            .get("genesis")
            .cloned()
            .ok_or_else(|| {
                MigrationError::new("prev_fence_invalid", "the recovery head has no genesis")
            })
            .and_then(|value| {
                serde_json::from_value(value).map_err(|error| {
                    MigrationError::new(
                        "prev_fence_invalid",
                        format!("the recovery head genesis is malformed: {error}"),
                    )
                })
            })?;
        let mut fences: Vec<FenceRecord> = object
            .get("fences")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| {
                MigrationError::new(
                    "prev_fence_invalid",
                    format!("the recovery head fences are malformed: {error}"),
                )
            })?
            .unwrap_or_default();
        fences.retain(|copy| copy.id != genesis.id);
        let ops: Vec<OpRecord> = object
            .get("ops")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|error| {
                MigrationError::new(
                    "prev_fence_invalid",
                    format!("the recovery head ops are malformed: {error}"),
                )
            })?
            .unwrap_or_default();
        return Ok(HeadInput::Proof(Box::new(CanonicalHeadProof {
            format: CANONICAL_HEAD_FORMAT.to_owned(),
            version: CANONICAL_HEAD_VERSION,
            head,
            genesis,
            fences,
            ops,
        })));
    }
    let fence: FenceRecord = serde_json::from_value(value).map_err(|error| {
        fail(
            "prev_fence_invalid",
            format!("{} is not a fence record: {error}", path.display()),
        )
    })?;
    Ok(HeadInput::Bare(Box::new(fence)))
}

/// Read a head/proof file as a verified-basis chain proof. Accepts an `anchor-head --proof-out`
/// proof, the page `recovery_head` export JSON/blob, or a bare **genesis** fence; a bare
/// non-genesis fence is refused `prev_fence_unverified` because it carries no chain.
pub fn read_head_proof(path: &Path) -> Result<CanonicalHeadProof> {
    match read_head_input(path)? {
        HeadInput::Proof(proof) => Ok(*proof),
        HeadInput::Bare(fence) if fence.kind == FenceKind::Genesis => {
            let fence = *fence;
            Ok(CanonicalHeadProof {
                format: CANONICAL_HEAD_FORMAT.to_owned(),
                version: CANONICAL_HEAD_VERSION,
                head: fence.clone(),
                genesis: fence,
                fences: Vec::new(),
                ops: Vec::new(),
            })
        }
        HeadInput::Bare(fence) => err(
            "prev_fence_unverified",
            format!(
                "{} holds a bare non-genesis fence (generation {}); a bare fence is not a chain proof — export the head with `anchor-head --proof-out`, pass --data <synced-member-data>, or save the page recovery blob as --prev-fence",
                path.display(),
                fence.generation
            ),
        ),
    }
}

/// `anchor-head --proof-out` / report helper: load the canonical head and its chain proof from a
/// synced member's ledger.
pub fn canonical_head_proof_from_ledger(
    data_dir: &Path,
    expected_fence_id: Option<&str>,
) -> Result<(FenceRecord, CanonicalHeadProof)> {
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
    let proof = proof_from_ledger(&ledger)?;
    Ok((resolved.head, proof))
}

/// The recovery spec `anchor-prepare` builds a fence from: the full desired member/admin sets,
/// the new epoch (strictly above the previous), the anchor public key (the previous one, or a
/// new offline key for rotation) and the recovery timestamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoverySpec {
    /// Full member set after the recovery (sorted/deduped by the builder).
    pub members: Vec<String>,
    /// Full admin set after the recovery (must be a subset of members).
    pub admins: Vec<String>,
    /// New epoch; must be strictly greater than the previous snapshot's epoch.
    pub epoch: u64,
    /// Anchor public key after the recovery (may be the previous anchor when not rotating).
    pub anchor_pubkey: String,
    /// Recovery timestamp; controls which prior tombstones are retained.
    pub as_of_ms: u64,
}

fn normalized_id_list(values: &[String], label: &str) -> Result<Vec<String>> {
    let mut list = values.to_vec();
    list.sort();
    list.dedup();
    for id in &list {
        if !is_id(id) {
            return err(
                "invalid_id",
                format!("{label} contains {id:?}, which is not 64 lowercase hex"),
            );
        }
    }
    Ok(list)
}

/// Build the unsigned recovery fence (with computed id, retained prior tombstones and acceptance
/// spec) from a verified canonical-head context. `anchor-sign` consumes the resulting proposal;
/// operators never compute a record id by hand.
pub fn prepare_recovery(
    prev: &FenceRecord,
    proof: Option<&CanonicalHeadProof>,
    spec: &RecoverySpec,
    data_dir: Option<&Path>,
) -> Result<PreparedRecovery> {
    let context = resolve_prev_context(prev, proof, data_dir)?;
    let members = normalized_id_list(&spec.members, "members")?;
    let admins = normalized_id_list(&spec.admins, "admins")?;
    if members.is_empty() {
        return err(
            "recovery_invalid",
            "a recovery must leave a non-empty member set",
        );
    }
    if admins.is_empty() {
        return err(
            "recovery_invalid",
            "a recovery must leave a non-empty admin set",
        );
    }
    if !admins.iter().all(|admin| members.contains(admin)) {
        return err("recovery_invalid", "every admin must be a member");
    }
    if spec.as_of_ms == 0 {
        return err(
            "invalid_timestamp",
            "the recovery timestamp must be positive",
        );
    }
    let anchor = spec.anchor_pubkey.trim().to_owned();
    if parse_pubkey(&anchor).is_none() {
        return err(
            "invalid_anchor_key",
            "the recovery anchor public key is not a valid Ed25519 key",
        );
    }
    if spec.epoch <= prev.snapshot.epoch {
        return err(
            "recovery_invalid",
            "a recovery must bump the epoch strictly above the previous epoch",
        );
    }
    // Rotation check before snapshot shape so rotating to a current member, a member added by
    // this recovery, or a removed/historical member is named `anchor_is_member` rather than a
    // generic snapshot collision.
    if anchor != prev.snapshot.anchor_pubkey {
        let mut forbidden: BTreeSet<&str> = members.iter().map(String::as_str).collect();
        forbidden.extend(prev.snapshot.members.iter().map(String::as_str));
        forbidden.extend(context.historical_members.iter().map(String::as_str));
        if forbidden.contains(anchor.as_str()) {
            return err(
                "anchor_is_member",
                "the rotated anchor public key equals a current or removed member device id (including the old host key); generate a separate offline anchor key pair",
            );
        }
    }
    let snapshot = Snapshot {
        name: prev.snapshot.name.clone(),
        members: members.clone(),
        admins: admins.clone(),
        epoch: spec.epoch,
        anchor_pubkey: anchor.clone(),
        policy: prev.snapshot.policy.clone(),
        tokens: Vec::new(),
        revocations: retained_revocations(&prev.snapshot.revocations, spec.as_of_ms),
    };
    snapshot
        .validate_shape()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
    let mut fence = FenceRecord {
        v: 1,
        kind: FenceKind::Fence,
        group_id: prev.group_id.clone(),
        generation: prev.generation.saturating_add(1),
        prev_fence: Some(prev.id.clone()),
        reason: FenceReason::Recovery,
        as_of_ms: spec.as_of_ms,
        genesis_nonce: None,
        snapshot,
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    fence.id = fence
        .compute_id()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
    // Validate the body against the same rules anchor-sign/verify enforce (without requiring the
    // acceptance signatures the operator will still collect).
    let check = check_recovery_body(prev, &fence, false, &context.historical_members)?;
    // Cross-check against the slice-1 core's own candidate inspection: required acceptances and
    // body validity must agree exactly (the core remains the final authority when members import).
    let inspection = crate::group::fence::inspect_fence_candidate(&context.ledger, &fence);
    if !inspection.valid {
        let detail = inspection
            .reason
            .map(|error| error.to_string())
            .unwrap_or_else(|| "unknown core refusal".to_owned());
        return err(
            "recovery_invalid",
            format!("the state core refused the prepared recovery candidate: {detail}"),
        );
    }
    let mut required_admins = inspection.required_admin_acceptances.clone();
    required_admins.sort();
    let mut required_members = inspection.required_member_acceptances.clone();
    required_members.sort();
    if required_admins != check.required_admins || required_members != check.required_members {
        return err(
            "recovery_invalid",
            "the acceptance requirements computed by the anchor tool disagree with the state core; refusing to prepare a proposal that would not apply",
        );
    }
    let acceptance_spec = AcceptanceSpec {
        required_member_acceptances: check.required_members.clone(),
        required_admin_acceptances: check.required_admins.clone(),
    };
    let report = PrepareReport {
        prev_fence_id: prev.id.clone(),
        recovery_fence_id: fence.id.clone(),
        group_id: fence.group_id.clone(),
        generation: fence.generation,
        previous_epoch: prev.snapshot.epoch,
        new_epoch: fence.snapshot.epoch,
        anchor_before: prev.snapshot.anchor_pubkey.clone(),
        anchor_after: anchor,
        rotated: fence.snapshot.anchor_pubkey != prev.snapshot.anchor_pubkey,
        members,
        admins,
        retained_revocations: fence.snapshot.revocations.clone(),
        acceptance_spec: acceptance_spec.clone(),
        ledger_validated: true,
    };
    let proposal = RecoveryProposal {
        format: RECOVERY_PROPOSAL_FORMAT.to_owned(),
        version: RECOVERY_PROPOSAL_VERSION,
        prev_fence: prev.clone(),
        prev_proof: Some(context.proof),
        acceptance_spec: Some(acceptance_spec),
        fence,
    };
    Ok(PreparedRecovery { proposal, report })
}

/// Sign a recovery/rotation proposal with the offline anchor seed after validating the previous
/// head against a verified chain context (ledger or proof).
///
/// The CLI `anchor-sign` always uses this path; it validates the whole chain through the state
/// core before and after signing, so an arbitrary non-genesis `prev` cannot be signed.
#[allow(dead_code)]
pub fn sign_recovery_with_context(
    prev: &FenceRecord,
    proposal: &FenceRecord,
    seed_path: &Path,
    context: &PrevContext,
) -> Result<(FenceRecord, RecoveryReport)> {
    sign_recovery_with_context_opts(prev, proposal, seed_path, context, false)
}

/// [`sign_recovery_with_context`] with an explicit acceptance policy.
///
/// With `allow_pending_acceptances = true`, a recovery that adds/re-admits devices or a new
/// non-member admin may be signed while some R9 acceptances are still missing: the signed fence is
/// then imported as a pending recovery and the named devices accept on their pages
/// (`/api/group/recovery/accept`), after which it applies. Attached acceptances are always
/// verified, and the signed body/anchor signature is validated through the state core. The
/// default (false) stays strict and refuses any missing required acceptance.
pub fn sign_recovery_with_context_opts(
    prev: &FenceRecord,
    proposal: &FenceRecord,
    seed_path: &Path,
    context: &PrevContext,
    allow_pending_acceptances: bool,
) -> Result<(FenceRecord, RecoveryReport)> {
    if !heads_match(&context.head, prev) {
        return err(
            "prev_fence_mismatch",
            format!(
                "the supplied previous context head {} does not match prev_fence {}",
                context.head.id, prev.id
            ),
        );
    }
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
    let check = check_recovery_body(prev, proposal, false, &context.historical_members)?;
    if !allow_pending_acceptances {
        require_acceptances(proposal, &check.required_members, &check.required_admins)?;
    }
    let payload = proposal
        .signing_payload()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
    let mut signed = proposal.clone();
    signed.anchor_sig = Some(sign_domain(&key, DOMAIN_RECOVERY, &payload));
    let signed_check = check_recovery_body(prev, &signed, true, &context.historical_members)?;
    let (missing_admins, missing_members) = missing_required_acceptances(
        &signed,
        &signed_check.required_members,
        &signed_check.required_admins,
    );
    if !allow_pending_acceptances && (!missing_admins.is_empty() || !missing_members.is_empty()) {
        require_acceptances(
            &signed,
            &signed_check.required_members,
            &signed_check.required_admins,
        )?;
    }
    let mut report = signed_check.report;
    report.missing_admin_acceptances = missing_admins;
    report.missing_member_acceptances = missing_members;
    if report.missing_admin_acceptances.is_empty() && report.missing_member_acceptances.is_empty() {
        let mut ledger = context.ledger.clone();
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
    } else {
        // Pending acceptance: the core must still validate the body and the anchor signature
        // against the verified chain; only the named acceptances are outstanding.
        let inspection = crate::group::fence::inspect_fence_candidate(&context.ledger, &signed);
        if !inspection.valid || !inspection.anchor_signature_valid {
            return err(
                "recovery_invalid",
                "the state core refused the signed recovery fence awaiting acceptances",
            );
        }
    }
    report.ledger_validated = true;
    Ok((signed, report))
}

/// Sign a recovery/rotation proposal with the offline anchor seed.
///
/// `prev` is the canonical head the proposal extends; `seed_path` is the current anchor's seed.
/// The seed's public key must equal `prev.snapshot.anchor_pubkey` (rotation is signed by the
/// outgoing anchor and names the new anchor in the recovery snapshot).
///
/// This lower-level entry assumes the caller already established that `prev` is canonical (for
/// example, by building the chain in tests). Operator CLI `anchor-sign` validates a non-genesis
/// prev through [`resolve_prev_context`]/[`sign_recovery_with_context`].
#[allow(dead_code)]
pub fn sign_recovery(
    prev: &FenceRecord,
    proposal: &FenceRecord,
    seed_path: &Path,
) -> Result<(FenceRecord, RecoveryReport)> {
    let mut history: BTreeSet<String> = prev.snapshot.members.iter().cloned().collect();
    history.extend(proposal.snapshot.members.iter().cloned());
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
    validate_recovery_with_history(prev, proposal, false, &history)?;
    let payload = proposal
        .signing_payload()
        .map_err(|error| MigrationError::new("recovery_invalid", error.to_string()))?;
    let mut signed = proposal.clone();
    signed.anchor_sig = Some(sign_domain(&key, DOMAIN_RECOVERY, &payload));
    let mut report = validate_recovery_with_history(prev, &signed, true, &history)?;

    // If the previous fence is a genesis, validate the whole chain through the core. For a
    // deeper chain callers that have a ledger/proof use `sign_recovery_with_context`.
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
        report.ledger_validated = true;
    }
    Ok((signed, report))
}

/// Verify an anchor-signed recovery fence against a verified chain context (ledger or proof),
/// confirming through the state core that the signed fence becomes the canonical head.
#[allow(dead_code)]
pub fn verify_recovery_with_context(
    prev: &FenceRecord,
    signed: &FenceRecord,
    context: &PrevContext,
) -> Result<RecoveryReport> {
    verify_recovery_with_context_opts(prev, signed, context, false)
}

/// [`verify_recovery_with_context`] with an explicit acceptance policy. With
/// `allow_pending_acceptances = true`, a signed fence whose R9 acceptances are not complete yet
/// (to be collected on the devices' pages after import) verifies; the report names the missing
/// acceptances. The default (false) requires every required acceptance to be present.
pub fn verify_recovery_with_context_opts(
    prev: &FenceRecord,
    signed: &FenceRecord,
    context: &PrevContext,
    allow_pending_acceptances: bool,
) -> Result<RecoveryReport> {
    if !heads_match(&context.head, prev) {
        return err(
            "prev_fence_mismatch",
            format!(
                "the supplied previous context head {} does not match prev_fence {}",
                context.head.id, prev.id
            ),
        );
    }
    let check = check_recovery_body(prev, signed, true, &context.historical_members)?;
    let (missing_admins, missing_members) =
        missing_required_acceptances(signed, &check.required_members, &check.required_admins);
    if !allow_pending_acceptances && (!missing_admins.is_empty() || !missing_members.is_empty()) {
        require_acceptances(signed, &check.required_members, &check.required_admins)?;
    }
    let mut report = check.report;
    report.missing_admin_acceptances = missing_admins;
    report.missing_member_acceptances = missing_members;
    if report.missing_admin_acceptances.is_empty() && report.missing_member_acceptances.is_empty() {
        let mut ledger = context.ledger.clone();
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
    } else {
        let inspection = crate::group::fence::inspect_fence_candidate(&context.ledger, signed);
        if !inspection.valid || !inspection.anchor_signature_valid {
            return err(
                "recovery_invalid",
                "the state core refused the signed recovery fence awaiting acceptances",
            );
        }
    }
    report.ledger_validated = true;
    Ok(report)
}

/// Verify an anchor-signed recovery fence against `prev` without signing (for members importing
/// a recovery blob). `ledger` optionally supplies the chain from genesis through `prev` so the
/// state core can validate the whole path; without it, the recovery is checked against `prev` only
/// (genesis gets the full core check).
#[allow(dead_code)]
pub fn verify_recovery(
    prev: &FenceRecord,
    signed: &FenceRecord,
    ledger: Option<&mut Ledger>,
) -> Result<RecoveryReport> {
    let mut history: BTreeSet<String> = prev.snapshot.members.iter().cloned().collect();
    history.extend(signed.snapshot.members.iter().cloned());
    if let Some(existing) = ledger.as_deref() {
        history.extend(historical_members(existing, prev));
    }
    let mut report = validate_recovery_with_history(prev, signed, true, &history)?;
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

/// Read back a fence record file (anchor tests; the CLI parses fences through the verified
/// recovery/head paths).
#[cfg(test)]
pub fn read_fence(path: &Path, label: &'static str) -> Result<FenceRecord> {
    util::read_json(path, "fence_unreadable", label)
}

/// Export the canonical head fence from a synced member data directory for a recovery ceremony
/// (design §10.1: an honest member's synced state is a canonical-head source; the offline backup
/// is the other). A recovery prepared on an offline/removed device must re-verify against this
/// head before it is signed; a stale or losing head is refused by [`resolve_prev_context`].
#[allow(dead_code)]
pub fn canonical_head_from_ledger(
    data_dir: &Path,
    expected_fence_id: Option<&str>,
) -> Result<FenceRecord> {
    let (head, _) = canonical_head_proof_from_ledger(data_dir, expected_fence_id)?;
    Ok(head)
}

/// Write a canonical-head proof owner-only (`anchor-head --proof-out`).
pub fn write_head_proof(path: &Path, proof: &CanonicalHeadProof) -> Result<()> {
    let bytes = util::pretty_json(proof)?;
    util::write_private_file(path, &bytes)
}

// ── Base64url blob helper (`anchor-blob`, page import exchange) ──────────────────────────────

/// Build the fresh/removed-machine import wrapper `{fence, genesis, fences}` that slice 2's
/// `HostlessNode::recovery_import` accepts as raw JSON or as a base64url blob. The fence is the
/// anchor-signed recovery; genesis+fences are the chain proof through its `prev_fence`.
pub fn recovery_import_wrapper(
    signed: &FenceRecord,
    proof: &CanonicalHeadProof,
) -> Result<serde_json::Value> {
    let mut fences: Vec<FenceRecord> = proof
        .fences
        .iter()
        .filter(|copy| copy.id != proof.genesis.id)
        .cloned()
        .collect();
    fences.sort_by(|left, right| {
        left.generation
            .cmp(&right.generation)
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(serde_json::json!({
        "fence": signed,
        "genesis": proof.genesis,
        "fences": fences,
        "ops": proof.ops,
    }))
}

/// Cross-check the informational acceptance spec written by `anchor-prepare` against the
/// acceptance sets the state core requires now. A proposal edited between prepare and sign must
/// not carry a stale acceptance checklist.
pub fn check_proposal_acceptance_spec(file: &ProposalFile, report: &RecoveryReport) -> Result<()> {
    let Some(spec) = &file.acceptance_spec else {
        return Ok(());
    };
    let mut expected_members: Vec<String> = report.accepted_members.clone();
    expected_members.extend(report.missing_member_acceptances.iter().cloned());
    expected_members.sort();
    expected_members.dedup();
    let mut expected_admins: Vec<String> = report.accepted_admins.clone();
    expected_admins.extend(report.missing_admin_acceptances.iter().cloned());
    expected_admins.sort();
    expected_admins.dedup();
    let mut actual_members = spec.required_member_acceptances.clone();
    actual_members.sort();
    let mut actual_admins = spec.required_admin_acceptances.clone();
    actual_admins.sort();
    if actual_members != expected_members || actual_admins != expected_admins {
        return err(
            "recovery_invalid",
            "the proposal's acceptance_spec disagrees with the state core's R9 requirements (a member or admin set changed after anchor-prepare); re-run anchor-prepare",
        );
    }
    Ok(())
}

/// Encode raw JSON bytes as a base64url-no-pad blob, bounded to the wire limit.
pub fn blob_encode_bytes(bytes: &[u8]) -> Result<String> {
    if bytes.is_empty() {
        return err("invalid_blob", "the blob input is empty");
    }
    if bytes.len() > MAX_RECOVERY_BLOB_BYTES {
        return err(
            "blob_too_large",
            format!(
                "the JSON input is {} bytes, above the {} byte blob limit; the page/node will refuse it too",
                bytes.len(),
                MAX_RECOVERY_BLOB_BYTES
            ),
        );
    }
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// Encode a JSON value as the base64url blob the node's `recovery/import` accepts.
pub fn blob_encode_value(value: &serde_json::Value) -> Result<String> {
    let bytes =
        serde_json::to_vec(value).map_err(|error| fail("encode_failed", error.to_string()))?;
    blob_encode_bytes(&bytes)
}

/// Decode a base64url/base64 blob, bounded before and after decoding.
pub fn blob_decode(text: &str) -> Result<Vec<u8>> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_RECOVERY_BLOB_BYTES.saturating_mul(2) {
        return err("invalid_blob", "the blob is empty or too large");
    }
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(trimmed)
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(trimmed))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(trimmed))
        .map_err(|_| {
            MigrationError::new("invalid_blob", "the blob is not valid base64url/base64")
        })?;
    if bytes.is_empty() || bytes.len() > MAX_RECOVERY_BLOB_BYTES {
        return err(
            "blob_too_large",
            "the decoded blob is empty or above the 1 MiB limit",
        );
    }
    Ok(bytes)
}

/// Decode a blob whose payload must be JSON.
#[allow(dead_code)]
pub fn blob_decode_value(text: &str) -> Result<serde_json::Value> {
    let bytes = blob_decode(text)?;
    serde_json::from_slice(&bytes).map_err(|error| {
        MigrationError::new("invalid_blob", format!("the blob is not JSON: {error}"))
    })
}

#[cfg(test)]
#[path = "anchor_tests.rs"]
mod anchor_tests;
