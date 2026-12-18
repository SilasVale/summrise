//! Canonical fence chain resolution and live operation reduction.
//!
//! Resolution is a pure recomputation over the stored records: it selects the canonical
//! fence at each generation, or stops at the previous fence when valid admin fences
//! conflict with different eligible signer sets. Re-resolving after a conflicting fence
//! or an anchor recovery fence therefore performs the required re-fold automatically.

use std::collections::{BTreeMap, BTreeSet};

use super::codec::{verify_domain, DOMAIN_ADMIN_ACCEPT, DOMAIN_FENCE, DOMAIN_MEMBER_ACCEPT};
use super::model::{
    verify_acceptance, verify_fence_signature, FenceKind, FenceReason, FenceRecord, InviteView,
    OpBody, OpRecord, Snapshot, TokenRecord, TokenRevocation, MAX_FENCE_COPIES_PER_ID,
    MAX_FENCE_OPS, MAX_FENCE_RECORDS, MAX_LEDGER_BYTES, MAX_SNAPSHOT_BYTES, MAX_STORED_OPS,
};
use super::reduce::{reduce_ops, AdminRemovalAllowance};
use super::{err, FenceError, Result};

/// The canonical fence chain and its state at the current head.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub head: FenceRecord,
    pub chain: Vec<String>,
    pub snapshot: Snapshot,
    /// Fences that could not be checked because an operation they cite has not arrived.
    pub pending_fences: Vec<String>,
    /// Operations included in valid competing fences at a deadlocked next generation.
    /// Their fences were retracted, so these operations are not replayed live at the
    /// previous fence and must be reissued (design §6.2 re-fold).
    pub consumed_ops: Vec<String>,
}

/// Canonical chain plus the valid operations applied after the head (tentative live state).
#[derive(Clone, Debug)]
pub struct Live {
    pub head: FenceRecord,
    pub chain: Vec<String>,
    pub snapshot: Snapshot,
    pub invites: BTreeMap<String, InviteView>,
    pub applied_ops: Vec<String>,
    pub ignored_ops: Vec<String>,
    pub pending_ops: Vec<String>,
    pub rejected_ops: BTreeMap<String, String>,
    pub consumed_ops: Vec<String>,
}

/// Result of folding one fence context's operations into a candidate post-state.
#[derive(Clone, Debug)]
pub struct FoldedOperations {
    pub name: String,
    pub members: Vec<String>,
    pub tokens: Vec<TokenRecord>,
    pub revocations: Vec<TokenRevocation>,
    pub invites: BTreeMap<String, InviteView>,
    pub applied: Vec<String>,
    pub ignored: Vec<String>,
    pub pending: Vec<String>,
    pub rejected: BTreeMap<String, String>,
}

/// Detailed inspection of a candidate next fence body for co-signing.
///
/// `valid` means the body, snapshot reconstruction and preconditions are valid as a next
/// fence from the current canonical head and that every attached signature/acceptance
/// verifies; it does NOT mean the quorum/acceptances are complete. `required_*`,
/// `present_*` and `missing_*` report what is still needed. A recovery candidate may omit
/// `anchor_sig` (the offline anchor signs later); `anchor_signature_required/present/valid`
/// report its state.
#[derive(Clone, Debug, Default)]
pub struct FenceInspection {
    pub valid: bool,
    pub reason: Option<FenceError>,
    pub recovery: bool,
    pub eligible_signers: Vec<String>,
    pub required_signatures: usize,
    pub present_signers: Vec<String>,
    pub missing_signers: Vec<String>,
    /// Signer ids of fence/acceptance entries whose signature did not verify.
    pub invalid_signers: Vec<String>,
    pub required_admin_acceptances: Vec<String>,
    pub present_admin_acceptances: Vec<String>,
    pub missing_admin_acceptances: Vec<String>,
    pub required_member_acceptances: Vec<String>,
    pub present_member_acceptances: Vec<String>,
    pub missing_member_acceptances: Vec<String>,
    pub anchor_signature_required: bool,
    pub anchor_signature_present: bool,
    pub anchor_signature_valid: bool,
}

/// All signed records known to one member. Insertion validates envelopes; chain validity
/// (quorum, recovery anchor, conflict, snapshot replay) is decided by [`Ledger::resolve`].
#[derive(Clone, Debug)]
pub struct Ledger {
    genesis: FenceRecord,
    group_id: String,
    /// Multiple copies of the same unsigned fence id may arrive with different signature
    /// sets (record ids exclude signatures). Any valid copy makes that id valid.
    fences: BTreeMap<String, Vec<FenceRecord>>,
    ops: BTreeMap<String, OpRecord>,
    /// Sum of the serialized sizes of all stored records, bounded by MAX_LEDGER_BYTES.
    stored_bytes: usize,
}

struct ValidFence {
    id: String,
    eligible: Vec<String>,
    recovery: bool,
    record: FenceRecord,
}

enum Check {
    Valid(Box<ValidFence>),
    Pending,
    Invalid(String),
}

impl Ledger {
    /// Create a ledger anchored at a fully validated genesis fence.
    pub fn new(genesis: FenceRecord) -> Result<Self> {
        validate_genesis(&genesis)?;
        let id = genesis.id.clone();
        let group_id = genesis.group_id.clone();
        let stored_bytes = record_bytes(&genesis)?;
        if stored_bytes > MAX_LEDGER_BYTES {
            return err("cap_exceeded", "genesis exceeds the ledger size cap");
        }
        Ok(Self {
            genesis: genesis.clone(),
            group_id,
            fences: BTreeMap::from([(id, vec![genesis])]),
            ops: BTreeMap::new(),
            stored_bytes,
        })
    }

    /// The genesis record, as persisted by the storage seam.
    pub(super) fn persisted_genesis(&self) -> &FenceRecord {
        &self.genesis
    }

    /// Every stored admin fence copy (never the genesis), in a deterministic order so the
    /// on-disk document is byte-stable for identical sets of records.
    pub(super) fn persisted_fences(&self) -> Vec<FenceRecord> {
        let mut fences: Vec<FenceRecord> = self
            .fences
            .values()
            .flatten()
            .filter(|fence| fence.kind == FenceKind::Fence)
            .cloned()
            .collect();
        // Generation order keeps an anchor-rotation chain verifiable when a peer replays
        // stored copies in this order; id and the serialized copy make ties deterministic.
        fences.sort_by(|left, right| {
            left.generation
                .cmp(&right.generation)
                .then_with(|| left.id.cmp(&right.id))
                .then_with(|| {
                    let left_copy = serde_json::to_string(left).unwrap_or_default();
                    let right_copy = serde_json::to_string(right).unwrap_or_default();
                    left_copy.cmp(&right_copy)
                })
        });
        fences
    }

    /// Every stored operation, sorted by record id (the map's order).
    pub(super) fn persisted_ops(&self) -> Vec<OpRecord> {
        self.ops.values().cloned().collect()
    }

    pub fn genesis_id(&self) -> &str {
        &self.genesis.id
    }

    /// The genesis fence record.
    pub fn genesis(&self) -> &FenceRecord {
        &self.genesis
    }

    /// Every stored non-genesis fence copy, in deterministic order (id, then serialized
    /// copy). The genesis is returned by [`Ledger::genesis`]; sync/join sends
    /// `genesis()` plus these copies so a peer can union-assemble a co-signed fence.
    pub fn fences(&self) -> Vec<FenceRecord> {
        self.persisted_fences()
    }

    /// Every stored operation, sorted by record id (deterministic).
    pub fn ops(&self) -> Vec<OpRecord> {
        self.persisted_ops()
    }

    pub fn group_id(&self) -> &str {
        &self.group_id
    }

    /// Insert a fence record after envelope AND authentication validation. Copies with the
    /// same record id are retained (mailbox-style signature assembly); no copy is ever
    /// silently merged. Non-authenticated records (unsigned fences, invalid signatures,
    /// oversized records, growth over the caps) are refused instead of stored.
    pub fn insert_fence(&mut self, fence: FenceRecord) -> Result<()> {
        fence.verify_envelope()?;
        if fence.group_id != self.group_id {
            return err("wrong_group", "fence belongs to another group");
        }
        if fence.kind != FenceKind::Fence {
            return err("invalid_genesis", "a ledger has exactly one genesis");
        }
        self.authenticate_fence(&fence)?;
        let bytes = record_bytes(&fence)?;
        if let Some(copies) = self.fences.get(&fence.id) {
            if copies
                .iter()
                .any(|existing| same_fence_copy(existing, &fence))
            {
                return Ok(()); // idempotent replay: no growth
            }
            if copies.len() >= MAX_FENCE_COPIES_PER_ID {
                return err(
                    "cap_exceeded",
                    format!("fence id has {MAX_FENCE_COPIES_PER_ID} stored signature copies"),
                );
            }
        }
        let total_copies: usize = self.fences.values().map(Vec::len).sum();
        if !self.fences.contains_key(&fence.id) && total_copies >= MAX_FENCE_RECORDS {
            return err(
                "cap_exceeded",
                format!("ledger stores {MAX_FENCE_RECORDS} fence copies"),
            );
        }
        if self.stored_bytes.saturating_add(bytes) > MAX_LEDGER_BYTES {
            return err(
                "cap_exceeded",
                format!("ledger would exceed {MAX_LEDGER_BYTES} stored bytes"),
            );
        }
        self.fences.entry(fence.id.clone()).or_default().push(fence);
        self.stored_bytes = self.stored_bytes.saturating_add(bytes);
        Ok(())
    }

    /// Insert an operation after envelope/signature validation.
    pub fn insert_op(&mut self, op: OpRecord) -> Result<()> {
        op.verify_envelope()?;
        if op.group_id != self.group_id {
            return err("wrong_group", "operation belongs to another group");
        }
        if self.ops.contains_key(&op.id) {
            return Ok(()); // idempotent replay: no growth
        }
        if self.ops.len() >= MAX_STORED_OPS {
            return err(
                "cap_exceeded",
                format!("ledger stores {MAX_STORED_OPS} operations"),
            );
        }
        let bytes = record_bytes(&op)?;
        if self.stored_bytes.saturating_add(bytes) > MAX_LEDGER_BYTES {
            return err(
                "cap_exceeded",
                format!("ledger would exceed {MAX_LEDGER_BYTES} stored bytes"),
            );
        }
        self.ops.insert(op.id.clone(), op);
        self.stored_bytes = self.stored_bytes.saturating_add(bytes);
        Ok(())
    }

    /// Authenticate a fence at insertion time without full chain context:
    /// - an admin fence needs at least one valid admin signature from its own snapshot's
    ///   admin set, and every attached signature/acceptance must verify;
    /// - a recovery fence needs an anchor signature valid under the genesis anchor or a
    ///   previously stored recovery fence's anchor (rotation chain), and every attached
    ///   acceptance must verify for a signer in the snapshot and the right domain.
    fn authenticate_fence(&self, fence: &FenceRecord) -> Result<()> {
        let payload = fence.signing_payload()?;
        if fence.reason == FenceReason::Recovery {
            let Some(anchor_sig) = fence.anchor_sig.as_deref() else {
                return err(
                    "unauthenticated_fence",
                    "recovery fence requires an anchor signature",
                );
            };
            let mut anchors: BTreeSet<&str> = BTreeSet::new();
            anchors.insert(self.genesis.snapshot.anchor_pubkey.as_str());
            for copies in self.fences.values() {
                for stored in copies {
                    if stored.reason == FenceReason::Recovery {
                        anchors.insert(stored.snapshot.anchor_pubkey.as_str());
                    }
                }
            }
            let trusted = anchors.iter().any(|anchor| {
                verify_domain(anchor, anchor_sig, super::codec::DOMAIN_RECOVERY, &payload)
            });
            if !trusted {
                return err(
                    "bad_anchor_signature",
                    "recovery anchor signature does not verify under a trusted anchor key",
                );
            }
            for entry in &fence.member_acceptances {
                if !verify_domain(&entry.signer, &entry.sig, DOMAIN_MEMBER_ACCEPT, &payload) {
                    return err("bad_signature", "member acceptance does not verify");
                }
                if !fence.snapshot.members.iter().any(|m| m == &entry.signer) {
                    return err(
                        "invalid_acceptance",
                        "member acceptance signer is not a member in the snapshot",
                    );
                }
            }
            for entry in &fence.admin_acceptances {
                if !verify_domain(&entry.signer, &entry.sig, DOMAIN_ADMIN_ACCEPT, &payload) {
                    return err("bad_signature", "admin acceptance does not verify");
                }
                if !fence.snapshot.admins.iter().any(|a| a == &entry.signer) {
                    return err(
                        "invalid_acceptance",
                        "admin acceptance signer is not an admin in the snapshot",
                    );
                }
            }
            return Ok(());
        }

        // Admin fence: authenticate every attached signature, and require at least one
        // valid signature from the snapshot's own admin set (every valid admin fence has
        // one: quorum always includes at least one admin who remains an admin).
        let mut signed_by_snapshot_admin = false;
        for entry in &fence.signatures {
            if !verify_domain(&entry.signer, &entry.sig, DOMAIN_FENCE, &payload) {
                return err(
                    "bad_signature",
                    "fence signature does not verify at insertion",
                );
            }
            if fence
                .snapshot
                .admins
                .iter()
                .any(|admin| admin == &entry.signer)
            {
                signed_by_snapshot_admin = true;
            }
        }
        if !signed_by_snapshot_admin {
            return err(
                "unauthenticated_fence",
                "fence has no valid administrator signature",
            );
        }
        for entry in &fence.admin_acceptances {
            if !verify_domain(&entry.signer, &entry.sig, DOMAIN_ADMIN_ACCEPT, &payload) {
                return err("bad_signature", "admin acceptance does not verify");
            }
        }
        for entry in &fence.member_acceptances {
            if !verify_domain(&entry.signer, &entry.sig, DOMAIN_MEMBER_ACCEPT, &payload) {
                return err("bad_signature", "member acceptance does not verify");
            }
        }
        Ok(())
    }

    /// Resolve the canonical fence chain. Pure recomputation; never mutates the ledger.
    pub fn resolve(&self) -> Result<Resolved> {
        let mut head = self.genesis.clone();
        let mut chain = vec![head.id.clone()];
        let mut pending_fences = Vec::new();
        let mut consumed_ops: BTreeSet<String> = BTreeSet::new();

        loop {
            let next_generation = head.generation.saturating_add(1);
            let mut candidates: BTreeMap<String, Vec<&FenceRecord>> = BTreeMap::new();
            for copies in self.fences.values() {
                for fence in copies {
                    if fence.kind == FenceKind::Fence
                        && fence.generation == next_generation
                        && fence.prev_fence.as_deref() == Some(head.id.as_str())
                    {
                        candidates.entry(fence.id.clone()).or_default().push(fence);
                    }
                }
            }
            if candidates.is_empty() {
                break;
            }

            let mut valid_recovery: Vec<ValidFence> = Vec::new();
            let mut valid_admin: Vec<ValidFence> = Vec::new();
            let mut pending_here = Vec::new();
            for (id, copies) in &candidates {
                let mut chosen: Option<ValidFence> = None;
                let mut pending = false;
                for copy in copies {
                    match check_fence(&head, copy, &self.ops) {
                        Check::Valid(valid) => {
                            chosen = Some(*valid);
                            break;
                        }
                        Check::Pending => pending = true,
                        Check::Invalid(_) => {}
                    }
                }
                if let Some(valid) = chosen {
                    if valid.recovery {
                        valid_recovery.push(valid);
                    } else {
                        valid_admin.push(valid);
                    }
                } else if pending {
                    pending_here.push(id.clone());
                }
            }
            pending_fences.extend(pending_here);

            // Anchor recovery wins at the same generation; multiple anchor fences resolve
            // by lowest record id (anchor compromise is root compromise).
            if let Some(best) = valid_recovery
                .iter()
                .min_by(|left, right| left.id.cmp(&right.id))
            {
                head = best.record.clone();
                chain.push(best.id.clone());
                continue;
            }

            if !valid_admin.is_empty() {
                valid_admin.sort_by(|left, right| left.id.cmp(&right.id));
                let eligible = &valid_admin[0].eligible;
                if valid_admin
                    .iter()
                    .all(|candidate| &candidate.eligible == eligible)
                {
                    let best = &valid_admin[0];
                    head = best.record.clone();
                    chain.push(best.id.clone());
                    continue;
                }
                // Different eligible signer sets at the same generation: deadlock at the
                // previous fence. Only an anchor recovery fence at this generation resolves it.
                // Operations included in those valid fences were consumed by them and must
                // not be replayed live at the previous fence.
                for candidate in &valid_admin {
                    consumed_ops.extend(candidate.record.ops.iter().cloned());
                }
                break;
            }
            break;
        }

        Ok(Resolved {
            snapshot: head.snapshot.clone(),
            head,
            chain,
            pending_fences,
            consumed_ops: consumed_ops.into_iter().collect(),
        })
    }

    /// Resolve the canonical chain and fold the valid operations referencing its head.
    /// `now_ms` is the local clock for invite/code expiry checks; fence validation itself
    /// uses the fence's signed `as_of_ms`, never a local clock.
    pub fn live(&self, now_ms: u64) -> Result<Live> {
        let resolved = self.resolve()?;
        let head = resolved.head;
        let mut ops: BTreeMap<String, &OpRecord> = BTreeMap::new();
        for op in self.ops.values() {
            if op.fence_id == head.id && !resolved.consumed_ops.contains(&op.id) {
                ops.insert(op.id.clone(), op);
            }
        }
        let reduction = reduce_ops(
            &head.snapshot,
            ops,
            now_ms,
            false,
            AdminRemovalAllowance::default(),
        )
        .map_err(|reason| FenceError::new("reduce_failed", reason))?;
        let snapshot = Snapshot {
            name: reduction.name,
            members: reduction.members,
            admins: head.snapshot.admins.clone(),
            epoch: head.snapshot.epoch,
            anchor_pubkey: head.snapshot.anchor_pubkey.clone(),
            policy: head.snapshot.policy.clone(),
            tokens: reduction.tokens,
            revocations: reduction.revocations,
        };
        Ok(Live {
            head,
            chain: resolved.chain,
            snapshot,
            invites: reduction.invites,
            applied_ops: reduction.applied,
            ignored_ops: reduction.ignored,
            pending_ops: reduction.pending,
            rejected_ops: reduction.rejected,
            consumed_ops: resolved.consumed_ops,
        })
    }
}

fn record_bytes<T: serde::Serialize>(record: &T) -> Result<usize> {
    serde_json::to_vec(record)
        .map(|bytes| bytes.len())
        .map_err(|error| FenceError::new("record_encode", error.to_string()))
}

fn same_fence_copy(left: &FenceRecord, right: &FenceRecord) -> bool {
    left.id == right.id
        && left.signatures == right.signatures
        && left.admin_acceptances == right.admin_acceptances
        && left.member_acceptances == right.member_acceptances
        && left.anchor_sig == right.anchor_sig
}

fn admin_quorum(admins: usize) -> usize {
    admins / 2 + 1
}

fn validate_genesis(genesis: &FenceRecord) -> Result<()> {
    genesis.verify_envelope()?;
    if genesis.id != genesis.compute_id()? {
        return err(
            "bad_record_id",
            "genesis id does not match its unsigned content",
        );
    }
    if genesis.kind != FenceKind::Genesis || genesis.reason != FenceReason::Genesis {
        return err("invalid_genesis", "ledger requires a genesis fence");
    }
    if !genesis.snapshot.revocations.is_empty() {
        return err("invalid_genesis", "genesis carries no revocations");
    }
    let admins: BTreeSet<&str> = genesis.snapshot.admins.iter().map(String::as_str).collect();
    let signers: BTreeSet<&str> = genesis
        .signatures
        .iter()
        .map(|entry| entry.signer.as_str())
        .collect();
    if signers != admins {
        return err(
            "bad_quorum",
            "genesis must be signed by every genesis admin and no one else",
        );
    }
    for entry in &genesis.signatures {
        if !verify_fence_signature(entry, genesis) {
            return err("bad_signature", "genesis admin signature does not verify");
        }
    }
    Ok(())
}

fn check_fence(prev: &FenceRecord, fence: &FenceRecord, ops: &BTreeMap<String, OpRecord>) -> Check {
    if let Err(error) = fence.verify_envelope() {
        return Check::Invalid(error.to_string());
    }
    if fence.kind != FenceKind::Fence {
        return Check::Invalid("child is not a fence".to_owned());
    }
    if fence.group_id != prev.group_id {
        return Check::Invalid("wrong group".to_owned());
    }
    if fence.generation != prev.generation.saturating_add(1) {
        return Check::Invalid("generation must be parent + 1".to_owned());
    }
    if fence.prev_fence.as_deref() != Some(prev.id.as_str()) {
        return Check::Invalid("prev_fence is not the canonical head".to_owned());
    }
    if fence.reason == FenceReason::Recovery {
        match check_recovery(prev, fence) {
            Ok(valid) => Check::Valid(Box::new(valid)),
            Err(FenceCheckError::Invalid(reason)) => Check::Invalid(reason),
            Err(FenceCheckError::Pending) => Check::Invalid("pending".to_owned()),
        }
    } else {
        match check_admin_fence(prev, fence, ops) {
            Ok(valid) => Check::Valid(Box::new(valid)),
            Err(FenceCheckError::Pending) => Check::Pending,
            Err(FenceCheckError::Invalid(reason)) => Check::Invalid(reason),
        }
    }
}

enum FenceCheckError {
    Pending,
    Invalid(String),
}

impl From<String> for FenceCheckError {
    fn from(reason: String) -> Self {
        Self::Invalid(reason)
    }
}

fn side_error(code: &'static str, detail: impl Into<String>) -> FenceCheckError {
    FenceCheckError::Invalid(format!("{code}: {}", detail.into()))
}

/// Unexpired or never-expiring tombstones retained across compaction/epoch bumps (R5).
fn retained_revocations(revocations: Vec<TokenRevocation>, as_of_ms: u64) -> Vec<TokenRevocation> {
    revocations
        .into_iter()
        .filter(|revocation| {
            revocation
                .expires_at_ms
                .is_none_or(|expiry| expiry > as_of_ms)
        })
        .collect()
}

struct AdminFenceAnalysis {
    eligible: Vec<String>,
    required_signatures: usize,
    required_admin_acceptances: Vec<String>,
}

struct RecoveryAnalysis {
    required_admin_acceptances: Vec<String>,
    required_member_acceptances: Vec<String>,
}

fn validate_ops_for_fence<'a>(
    prev: &FenceRecord,
    fence: &FenceRecord,
    ops: &'a BTreeMap<String, OpRecord>,
) -> std::result::Result<BTreeMap<String, &'a OpRecord>, FenceCheckError> {
    let mut selected: BTreeMap<String, &OpRecord> = BTreeMap::new();
    for id in &fence.ops {
        let Some(op) = ops.get(id) else {
            return Err(FenceCheckError::Pending);
        };
        selected.insert(id.clone(), op);
    }
    for (id, op) in &selected {
        if op.group_id != fence.group_id || op.fence_id != prev.id {
            return Err(side_error(
                "stale_operation",
                format!("operation {id} does not reference the parent fence"),
            ));
        }
        for parent in &op.parents {
            if !fence.ops.iter().any(|included| included == parent) {
                return Err(side_error(
                    "missing_parent",
                    format!("operation {id} has a parent outside its fence"),
                ));
            }
        }
    }
    Ok(selected)
}

/// Validate a candidate admin fence's body, snapshot reconstruction and preconditions
/// without requiring quorum or acceptances to be complete. Returns the eligible signer
/// set and required counts/acceptances, or the named refusal.
fn analyze_admin_fence(
    prev: &FenceRecord,
    fence: &FenceRecord,
    ops: &BTreeMap<String, OpRecord>,
) -> std::result::Result<AdminFenceAnalysis, FenceCheckError> {
    if fence.ops.len() > MAX_FENCE_OPS {
        return Err(side_error("cap_exceeded", "too many operations in fence"));
    }
    if fence.anchor_sig.is_some() || !fence.member_acceptances.is_empty() {
        return Err(side_error(
            "invalid_fence_shape",
            "admin fence carries no anchor or member acceptance",
        ));
    }
    if fence.snapshot.anchor_pubkey != prev.snapshot.anchor_pubkey {
        return Err(side_error(
            "anchor_rotation",
            "only a recovery fence can change the anchor key",
        ));
    }

    let snap = &fence.snapshot;
    let prev_epoch = prev.snapshot.epoch;
    let new_epoch = snap.epoch;
    if new_epoch < prev_epoch {
        return Err(side_error(
            "epoch_regression",
            "fence epoch must not decrease",
        ));
    }
    if snap.policy != prev.snapshot.policy && fence.reason != FenceReason::Policy {
        return Err(side_error(
            "policy_change",
            "only a policy fence may change policy",
        ));
    }

    let prev_admins: BTreeSet<&str> = prev.snapshot.admins.iter().map(String::as_str).collect();
    let new_admins: BTreeSet<&str> = snap.admins.iter().map(String::as_str).collect();
    let removed: Vec<&str> = prev_admins.difference(&new_admins).copied().collect();
    let added: Vec<&str> = new_admins.difference(&prev_admins).copied().collect();

    let (eligible, allowance): (Vec<String>, AdminRemovalAllowance<'_>) = match fence.reason {
        FenceReason::AdminRemove => {
            if removed.len() != 1 {
                return Err(side_error(
                    "admin_remove",
                    "at most one admin may be removed per fence",
                ));
            }
            if new_epoch <= prev_epoch {
                return Err(side_error(
                    "epoch_bump",
                    "admin removal must bump the epoch",
                ));
            }
            let target = removed[0];
            (
                prev_admins
                    .iter()
                    .filter(|admin| **admin != target)
                    .map(|admin| (*admin).to_owned())
                    .collect(),
                AdminRemovalAllowance {
                    member_remove: Some(target),
                    leave: None,
                },
            )
        }
        FenceReason::AdminLeave => {
            if removed.len() != 1 {
                return Err(side_error(
                    "admin_leave",
                    "admin_leave must remove exactly one admin",
                ));
            }
            if prev_admins.len() < 2 {
                return Err(side_error(
                    "last_admin",
                    "a sole admin cannot leave without the anchor",
                ));
            }
            if new_epoch <= prev_epoch {
                return Err(side_error("epoch_bump", "admin leave must bump the epoch"));
            }
            let target = removed[0];
            (
                prev_admins
                    .iter()
                    .map(|admin| (*admin).to_owned())
                    .collect(),
                AdminRemovalAllowance {
                    member_remove: None,
                    leave: Some(target),
                },
            )
        }
        FenceReason::AdminAdd => {
            if !removed.is_empty() {
                return Err(side_error("admin_add", "admin_add cannot remove an admin"));
            }
            if added.is_empty() {
                return Err(side_error("admin_add", "admin_add must add an admin"));
            }
            (
                prev_admins
                    .iter()
                    .map(|admin| (*admin).to_owned())
                    .collect(),
                AdminRemovalAllowance::default(),
            )
        }
        FenceReason::Policy => {
            if !removed.is_empty() || !added.is_empty() {
                return Err(side_error(
                    "policy",
                    "policy fence cannot change the admin set",
                ));
            }
            if snap.policy == prev.snapshot.policy {
                return Err(side_error("policy", "policy fence must change policy"));
            }
            if new_epoch <= prev_epoch {
                return Err(side_error(
                    "epoch_bump",
                    "policy change must bump the epoch",
                ));
            }
            (
                prev_admins
                    .iter()
                    .map(|admin| (*admin).to_owned())
                    .collect(),
                AdminRemovalAllowance::default(),
            )
        }
        FenceReason::EpochBump => {
            if !removed.is_empty() || !added.is_empty() {
                return Err(side_error(
                    "epoch_bump",
                    "epoch_bump cannot change the admin set",
                ));
            }
            if new_epoch <= prev_epoch {
                return Err(side_error("epoch_bump", "epoch_bump must bump the epoch"));
            }
            (
                prev_admins
                    .iter()
                    .map(|admin| (*admin).to_owned())
                    .collect(),
                AdminRemovalAllowance::default(),
            )
        }
        FenceReason::Compact => {
            if !removed.is_empty() || !added.is_empty() {
                return Err(side_error(
                    "compact",
                    "compact fence cannot change the admin set",
                ));
            }
            (
                prev_admins
                    .iter()
                    .map(|admin| (*admin).to_owned())
                    .collect(),
                AdminRemovalAllowance::default(),
            )
        }
        FenceReason::Genesis | FenceReason::Recovery => {
            return Err(side_error("invalid_reason", "not an admin fence reason"));
        }
    };

    let selected = validate_ops_for_fence(prev, fence, ops)?;
    let reduction = reduce_ops(&prev.snapshot, selected, fence.as_of_ms, true, allowance)
        .map_err(|reason| side_error("invalid_operation", reason))?;

    // R8 (Lead-approved ruling A, join-aware promotion — recorded deviation in
    // slice1-fixes/deviations.md): a non-recovery admin fence may promote only a device that
    // is a current member in the state folded from this fence's included operations. A device
    // admitted by a valid invite/witness + author-signed `member_add` op in this same fence
    // is a current member after folding and may be promoted in this fence: the `member_add`
    // op (admin-witnessed code proof plus the joining device's own author signature) is the
    // member's consent. The promoted device's `admin_acceptance` remains mandatory in
    // `check_admin_fence`; no separate `member_acceptances` entry is required for `AdminAdd`.
    // Anchor recovery (which explicitly resets both sets) is the only path that can add a
    // non-member admin.
    for device in &added {
        if !reduction.members.iter().any(|member| member == device) {
            return Err(side_error(
                "admin_add",
                format!("admin {device} is not a current member after this fence's operations"),
            ));
        }
    }

    if snap.name != reduction.name {
        return Err(side_error(
            "snapshot_mismatch",
            "name does not match folded operations",
        ));
    }
    // R1: an admin_remove/admin_leave fence may keep the target as a demoted member or
    // omit it from `members` in the same snapshot (with or without an included
    // member_remove/leave operation). Only that single target may differ.
    let target_removed = if matches!(
        fence.reason,
        FenceReason::AdminRemove | FenceReason::AdminLeave
    ) {
        Some(removed[0])
    } else {
        None
    };
    let members_match = match target_removed {
        Some(target) => {
            if snap.members == reduction.members {
                true
            } else {
                let mut without_target: Vec<String> = reduction.members.clone();
                let had_target = without_target.iter().any(|member| member == target);
                without_target.retain(|member| member != target);
                had_target && snap.members == without_target
            }
        }
        None => snap.members == reduction.members,
    };
    if !members_match {
        return Err(side_error(
            "snapshot_mismatch",
            "members do not match folded operations",
        ));
    }

    // Expected token/tombstone state (R5): an epoch bump drops active tokens and keeps
    // only unexpired/never-expiring tombstones; compaction prunes expired tokens and
    // expired tombstones but keeps unexpired/never-expiring tombstones; other fences carry
    // the folded state.
    let (expected_tokens, expected_revocations) = if new_epoch > prev_epoch {
        (
            Vec::new(),
            retained_revocations(reduction.revocations, fence.as_of_ms),
        )
    } else if fence.reason == FenceReason::Compact {
        let tokens = reduction
            .tokens
            .into_iter()
            .filter(|token| {
                token
                    .expires_at_ms
                    .is_none_or(|expiry| expiry > fence.as_of_ms)
            })
            .collect();
        (
            tokens,
            retained_revocations(reduction.revocations, fence.as_of_ms),
        )
    } else {
        (reduction.tokens, reduction.revocations)
    };
    if snap.tokens != expected_tokens {
        return Err(side_error(
            "snapshot_mismatch",
            "tokens do not match folded operations/epoch/compaction",
        ));
    }
    if snap.revocations != expected_revocations {
        return Err(side_error(
            "snapshot_mismatch",
            "revocations do not match folded operations/epoch/compaction",
        ));
    }
    if snap.admins.is_empty() {
        return Err(side_error("zero_admins", "the admin set cannot be empty"));
    }

    let required_admin_acceptances: Vec<String> =
        added.iter().map(|device| (*device).to_owned()).collect();
    Ok(AdminFenceAnalysis {
        eligible,
        required_signatures: admin_quorum(prev_admins.len()),
        required_admin_acceptances,
    })
}

fn check_admin_fence(
    prev: &FenceRecord,
    fence: &FenceRecord,
    ops: &BTreeMap<String, OpRecord>,
) -> std::result::Result<ValidFence, FenceCheckError> {
    let analysis = analyze_admin_fence(prev, fence, ops)?;

    // Quorum: only signatures from the eligible set count; entries outside it are ignored
    // so attaching extra signatures cannot poison an otherwise valid fence.
    let eligible_set: BTreeSet<&str> = analysis.eligible.iter().map(String::as_str).collect();
    let payload = fence
        .signing_payload()
        .map_err(|error| side_error("fence_encode", error.to_string()))?;
    let mut signers: BTreeSet<&str> = BTreeSet::new();
    for entry in &fence.signatures {
        if !eligible_set.contains(entry.signer.as_str()) {
            continue;
        }
        let valid = verify_domain(&entry.signer, &entry.sig, DOMAIN_FENCE, &payload);
        if !valid {
            return Err(side_error(
                "bad_signature",
                "an eligible admin signature does not verify",
            ));
        }
        signers.insert(entry.signer.as_str());
    }
    if signers.len() < analysis.required_signatures {
        return Err(side_error(
            "bad_quorum",
            format!(
                "{} eligible signatures, {} required",
                signers.len(),
                analysis.required_signatures
            ),
        ));
    }
    if fence.reason == FenceReason::AdminLeave {
        let prev_admins: BTreeSet<&str> = prev.snapshot.admins.iter().map(String::as_str).collect();
        let new_admins: BTreeSet<&str> = fence.snapshot.admins.iter().map(String::as_str).collect();
        if let Some(target) = prev_admins.difference(&new_admins).next() {
            if !signers.contains(target) {
                return Err(side_error(
                    "leave_not_signed",
                    "the leaving admin must sign the admin_leave fence",
                ));
            }
        }
    }

    // Every attached acceptance must verify; every newly added admin must sign one.
    for entry in &fence.admin_acceptances {
        if !verify_acceptance(entry, DOMAIN_ADMIN_ACCEPT, fence) {
            return Err(side_error(
                "admin_acceptance",
                format!("admin acceptance for {} does not verify", entry.signer),
            ));
        }
    }
    for device in &analysis.required_admin_acceptances {
        let Some(entry) = fence
            .admin_acceptances
            .iter()
            .find(|entry| entry.signer == *device)
        else {
            return Err(side_error(
                "admin_acceptance",
                format!("new admin {device} did not sign acceptance"),
            ));
        };
        if !verify_acceptance(entry, DOMAIN_ADMIN_ACCEPT, fence) {
            return Err(side_error(
                "admin_acceptance",
                format!("bad admin acceptance for {device}"),
            ));
        }
    }

    Ok(ValidFence {
        id: fence.id.clone(),
        eligible: analysis.eligible,
        recovery: false,
        record: fence.clone(),
    })
}

/// Validate a recovery candidate's body, snapshot and acceptances requirements without
/// requiring the anchor signature or all acceptances to be present.
fn analyze_recovery(
    prev: &FenceRecord,
    fence: &FenceRecord,
) -> std::result::Result<RecoveryAnalysis, FenceCheckError> {
    if !fence.ops.is_empty() {
        return Err(side_error("recovery", "recovery carries no operations"));
    }
    if !fence.signatures.is_empty() {
        return Err(side_error(
            "recovery",
            "recovery carries no admin signatures",
        ));
    }
    let snap = &fence.snapshot;
    if snap.name != prev.snapshot.name {
        return Err(side_error("recovery", "recovery cannot rename the group"));
    }
    if snap.policy != prev.snapshot.policy {
        return Err(side_error("recovery", "recovery cannot change policy"));
    }
    if !snap.tokens.is_empty() {
        return Err(side_error(
            "recovery",
            "recovery carries no live tokens at the new epoch",
        ));
    }
    if snap.epoch <= prev.snapshot.epoch {
        return Err(side_error("recovery", "recovery must bump the epoch"));
    }
    if snap.revocations != retained_revocations(prev.snapshot.revocations.clone(), fence.as_of_ms) {
        return Err(side_error(
            "recovery",
            "recovery must carry only the unexpired prior revocations",
        ));
    }

    let old_members: BTreeSet<&str> = prev.snapshot.members.iter().map(String::as_str).collect();
    let new_members: BTreeSet<&str> = snap.members.iter().map(String::as_str).collect();
    let added_members: Vec<&str> = new_members.difference(&old_members).copied().collect();
    let old_admins: BTreeSet<&str> = prev.snapshot.admins.iter().map(String::as_str).collect();
    let new_admins: BTreeSet<&str> = snap.admins.iter().map(String::as_str).collect();
    let added_admins: Vec<&str> = new_admins.difference(&old_admins).copied().collect();

    // R9: newly added/re-admitted devices sign member acceptance; an added admin that was
    // already a member (promoted by recovery) needs no admin acceptance. An added admin
    // that is not an existing member is newly added/re-admitted and signs both.
    let required_member_acceptances: Vec<String> = added_members
        .iter()
        .map(|device| (*device).to_owned())
        .collect();
    let required_admin_acceptances: Vec<String> = added_admins
        .iter()
        .filter(|device| !old_members.contains(*device))
        .map(|device| (*device).to_owned())
        .collect();
    Ok(RecoveryAnalysis {
        required_admin_acceptances,
        required_member_acceptances,
    })
}

fn check_recovery(
    prev: &FenceRecord,
    fence: &FenceRecord,
) -> std::result::Result<ValidFence, FenceCheckError> {
    let analysis = analyze_recovery(prev, fence)?;
    let Some(anchor_sig) = fence.anchor_sig.as_deref() else {
        return Err(side_error(
            "recovery",
            "recovery requires an anchor signature",
        ));
    };
    let payload = fence
        .signing_payload()
        .map_err(|error| side_error("fence_encode", error.to_string()))?;
    if !verify_domain(
        &prev.snapshot.anchor_pubkey,
        anchor_sig,
        super::codec::DOMAIN_RECOVERY,
        &payload,
    ) {
        return Err(side_error(
            "bad_anchor_signature",
            "anchor signature does not verify under the current anchor key",
        ));
    }

    // Every attached acceptance must verify; all required ones must be present.
    for entry in &fence.member_acceptances {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_MEMBER_ACCEPT, &payload) {
            return Err(side_error(
                "member_acceptance",
                format!("member acceptance for {} does not verify", entry.signer),
            ));
        }
    }
    for entry in &fence.admin_acceptances {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_ADMIN_ACCEPT, &payload) {
            return Err(side_error(
                "admin_acceptance",
                format!("admin acceptance for {} does not verify", entry.signer),
            ));
        }
    }
    for device in &analysis.required_member_acceptances {
        if !fence
            .member_acceptances
            .iter()
            .any(|entry| entry.signer == *device)
        {
            return Err(side_error(
                "member_acceptance",
                format!("new member {device} did not accept"),
            ));
        }
    }
    for device in &analysis.required_admin_acceptances {
        if !fence
            .admin_acceptances
            .iter()
            .any(|entry| entry.signer == *device)
        {
            return Err(side_error(
                "admin_acceptance",
                format!("new admin {device} did not accept"),
            ));
        }
    }

    Ok(ValidFence {
        id: fence.id.clone(),
        eligible: Vec::new(),
        recovery: true,
        record: fence.clone(),
    })
}

/// Validate a candidate next fence body/snapshot/preconditions for co-signing WITHOUT
/// requiring quorum or acceptances to be complete (or an anchor signature on a recovery
/// candidate). Returns the eligible signer set, required counts and present/missing
/// signatures/acceptances; never signs or mutates the ledger.
pub fn inspect_fence_candidate(ledger: &Ledger, candidate: &FenceRecord) -> FenceInspection {
    let mut report = FenceInspection::default();
    let resolved = match ledger.resolve() {
        Ok(resolved) => resolved,
        Err(error) => {
            report.reason = Some(error);
            return report;
        }
    };
    let prev = resolved.head;
    report.recovery = candidate.reason == FenceReason::Recovery;
    report.anchor_signature_required = report.recovery;
    report.anchor_signature_present = candidate.anchor_sig.is_some();

    if let Err(error) = candidate.verify_envelope_shape(report.recovery) {
        report.reason = Some(error);
        return report;
    }
    if candidate.kind != FenceKind::Fence {
        report.reason = Some(FenceError::new(
            "invalid_fence",
            "candidate must be a fence record",
        ));
        return report;
    }
    if candidate.group_id != prev.group_id {
        report.reason = Some(FenceError::new(
            "wrong_group",
            "candidate belongs to another group",
        ));
        return report;
    }
    if candidate.generation != prev.generation.saturating_add(1) {
        report.reason = Some(FenceError::new(
            "invalid_generation",
            "candidate generation must be the canonical head's generation + 1",
        ));
        return report;
    }
    if candidate.prev_fence.as_deref() != Some(prev.id.as_str()) {
        report.reason = Some(FenceError::new(
            "stale_prev_fence",
            "candidate prev_fence is not the current canonical head",
        ));
        return report;
    }

    // Verify every attached signature/acceptance; collect invalid signers.
    let payload = match candidate.signing_payload() {
        Ok(payload) => payload,
        Err(error) => {
            report.reason = Some(error);
            return report;
        }
    };
    let mut invalid = false;
    for entry in &candidate.signatures {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_FENCE, &payload) {
            report.invalid_signers.push(entry.signer.clone());
            invalid = true;
        }
    }
    for entry in &candidate.admin_acceptances {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_ADMIN_ACCEPT, &payload) {
            report.invalid_signers.push(entry.signer.clone());
            invalid = true;
        }
    }
    for entry in &candidate.member_acceptances {
        if !verify_domain(&entry.signer, &entry.sig, DOMAIN_MEMBER_ACCEPT, &payload) {
            report.invalid_signers.push(entry.signer.clone());
            invalid = true;
        }
    }
    report.invalid_signers.sort();
    report.invalid_signers.dedup();

    if report.recovery {
        match analyze_recovery(&prev, candidate) {
            Ok(analysis) => {
                report.required_admin_acceptances = analysis.required_admin_acceptances;
                report.required_member_acceptances = analysis.required_member_acceptances;
            }
            Err(FenceCheckError::Invalid(reason)) => {
                report.reason = Some(inspection_error(reason));
                return report;
            }
            Err(FenceCheckError::Pending) => {
                report.reason = Some(FenceError::new("pending_operations", "pending operations"));
                return report;
            }
        }
        if let Some(anchor_sig) = candidate.anchor_sig.as_deref() {
            report.anchor_signature_valid = verify_domain(
                &prev.snapshot.anchor_pubkey,
                anchor_sig,
                super::codec::DOMAIN_RECOVERY,
                &payload,
            );
            if !report.anchor_signature_valid {
                report.reason = Some(FenceError::new(
                    "bad_anchor_signature",
                    "anchor signature does not verify under the current anchor key",
                ));
            }
        }
    } else {
        // A recovery fence on the canonical chain must not carry a missing anchor; the
        // admin analysis does not use the anchor.
        match analyze_admin_fence(&prev, candidate, &ledger.ops) {
            Ok(analysis) => {
                let present: BTreeSet<&str> = candidate
                    .signatures
                    .iter()
                    .filter(|entry| {
                        analysis.eligible.iter().any(|e| e == &entry.signer)
                            && verify_domain(&entry.signer, &entry.sig, DOMAIN_FENCE, &payload)
                    })
                    .map(|entry| entry.signer.as_str())
                    .collect();
                report.eligible_signers = analysis.eligible.clone();
                report.required_signatures = analysis.required_signatures;
                report.present_signers = present.iter().map(|s| (*s).to_owned()).collect();
                report.missing_signers = analysis
                    .eligible
                    .iter()
                    .filter(|signer| !present.contains(signer.as_str()))
                    .cloned()
                    .collect();
                report.required_admin_acceptances = analysis.required_admin_acceptances;
            }
            Err(FenceCheckError::Invalid(reason)) => {
                report.reason = Some(inspection_error(reason));
                return report;
            }
            Err(FenceCheckError::Pending) => {
                report.reason = Some(FenceError::new(
                    "pending_operations",
                    "candidate cites operations that have not arrived yet",
                ));
                return report;
            }
        }
    }

    let present_admin = present_acceptance_signers(
        &report.required_admin_acceptances,
        &candidate.admin_acceptances,
        DOMAIN_ADMIN_ACCEPT,
        &payload,
    );
    report.missing_admin_acceptances = report
        .required_admin_acceptances
        .iter()
        .filter(|signer| !present_admin.iter().any(|present| present == *signer))
        .cloned()
        .collect();
    report.present_admin_acceptances = present_admin;

    let present_member = present_acceptance_signers(
        &report.required_member_acceptances,
        &candidate.member_acceptances,
        DOMAIN_MEMBER_ACCEPT,
        &payload,
    );
    report.missing_member_acceptances = report
        .required_member_acceptances
        .iter()
        .filter(|signer| !present_member.iter().any(|present| present == *signer))
        .cloned()
        .collect();
    report.present_member_acceptances = present_member;

    if report.reason.is_none() && invalid {
        report.reason = Some(FenceError::new(
            "bad_signature",
            format!(
                "attached signatures/acceptances did not verify for: {}",
                report.invalid_signers.join(", ")
            ),
        ));
    }
    report.valid = report.reason.is_none();
    report
}

fn present_acceptance_signers(
    required: &[String],
    entries: &[super::model::SignatureEntry],
    domain: &str,
    payload: &[u8],
) -> Vec<String> {
    let mut present: Vec<String> = entries
        .iter()
        .filter(|entry| {
            required.iter().any(|signer| signer == &entry.signer)
                && verify_domain(&entry.signer, &entry.sig, domain, payload)
        })
        .map(|entry| entry.signer.clone())
        .collect();
    present.sort();
    present.dedup();
    present
}

fn inspection_error(reason: String) -> FenceError {
    if let Some((code, detail)) = reason.split_once(": ") {
        if !code.is_empty() && !code.contains(' ') {
            return FenceError::new(
                match code {
                    "admin_remove" => "admin_remove",
                    "admin_leave" => "admin_leave",
                    "admin_add" => "admin_add",
                    "admin_acceptance" => "admin_acceptance",
                    "invalid_operation" => "invalid_operation",
                    "policy" => "policy",
                    "epoch_bump" => "epoch_bump",
                    "compact" => "compact",
                    "recovery" => "recovery",
                    "snapshot_mismatch" => "snapshot_mismatch",
                    "cap_exceeded" => "cap_exceeded",
                    "bad_quorum" => "bad_quorum",
                    "stale_operation" => "stale_operation",
                    "missing_parent" => "missing_parent",
                    "anchor_rotation" => "anchor_rotation",
                    "epoch_regression" => "epoch_regression",
                    "policy_change" => "policy_change",
                    "zero_admins" => "zero_admins",
                    _ => "invalid_candidate",
                },
                detail.to_owned(),
            );
        }
    }
    FenceError::new("invalid_candidate", reason)
}

/// Fold `ops` (all referencing one fence) over `base` without requiring strict validity,
/// returning the post-state candidate fields and each operation's outcome. `now_ms` is
/// the local clock used for invite/code expiry. `admin_removal_target` lets the named
/// admin's membership be removed by `member_remove` or `leave` while folding an
/// `admin_remove`/`admin_leave` proposal; [`inspect_fence_candidate`] remains authoritative
/// on which form the reason accepts.
pub fn fold_operations(
    base: &Snapshot,
    ops: &[OpRecord],
    now_ms: u64,
    admin_removal_target: Option<&str>,
) -> Result<FoldedOperations> {
    let mut selected: BTreeMap<String, &OpRecord> = BTreeMap::new();
    for op in ops {
        op.verify_envelope()?;
        selected.entry(op.id.clone()).or_insert(op);
    }
    let allowance = AdminRemovalAllowance {
        member_remove: admin_removal_target,
        leave: admin_removal_target,
    };
    let reduction = reduce_ops(base, selected, now_ms, false, allowance)
        .map_err(|reason| FenceError::new("reduce_failed", reason))?;
    Ok(FoldedOperations {
        name: reduction.name,
        members: reduction.members,
        tokens: reduction.tokens,
        revocations: reduction.revocations,
        invites: reduction.invites,
        applied: reduction.applied,
        ignored: reduction.ignored,
        pending: reduction.pending,
        rejected: reduction.rejected,
    })
}

/// Verify a snapshot's canonical bytes fit the single-frame cap (used by tests/tools).
pub fn snapshot_fits_frame(snapshot: &Snapshot) -> Result<()> {
    let value = serde_json::to_value(snapshot)
        .map_err(|error| FenceError::new("snapshot_encode", error.to_string()))?;
    let bytes = super::codec::canonical_json(&value)?;
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return err("cap_exceeded", "snapshot exceeds 1 MiB");
    }
    Ok(())
}

/// Convenience for callers that only need the current canonical snapshot.
pub fn current_snapshot(ledger: &Ledger) -> Result<Snapshot> {
    Ok(ledger.resolve()?.snapshot)
}

/// Whether an operation payload is a member-add (used by tests/tools for diagnostics).
pub fn is_member_add(op: &OpRecord) -> bool {
    matches!(
        op.payload.get("kind").and_then(serde_json::Value::as_str),
        Some("member_add")
    ) && matches!(
        super::model::inspect_op_body(&op.payload),
        Ok(OpBody::MemberAdd(_))
    )
}

/// Test-only projection of a candidate fence's refusal through the same `check_fence` path
/// `Ledger::resolve` uses. `resolve` silently drops invalid fences (they are not canonical),
/// so tests that must assert a named refusal code (`admin_acceptance`, `admin_add`,
/// `invalid_operation`, `pending_operations`) call this instead.
#[cfg(test)]
pub(crate) fn check_candidate_error(
    ledger: &Ledger,
    candidate: &FenceRecord,
) -> Option<FenceError> {
    let resolved = ledger.resolve().ok()?;
    match check_fence(&resolved.head, candidate, &ledger.ops) {
        Check::Valid(_) => None,
        Check::Pending => Some(FenceError::new(
            "pending_operations",
            "candidate cites operations that have not arrived yet",
        )),
        Check::Invalid(reason) => Some(inspection_error(reason)),
    }
}
