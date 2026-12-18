//! Canonical fence chain resolution and live operation reduction.
//!
//! Resolution is a pure recomputation over the stored records: it selects the canonical
//! fence at each generation, or stops at the previous fence when valid admin fences
//! conflict with different eligible signer sets. Re-resolving after a conflicting fence
//! or an anchor recovery fence therefore performs the required re-fold automatically.

use std::collections::{BTreeMap, BTreeSet};

use super::codec::{verify_domain, DOMAIN_ADMIN_ACCEPT, DOMAIN_FENCE, DOMAIN_MEMBER_ACCEPT};
use super::model::{
    verify_acceptance, verify_fence_signature, verify_recovery_anchor, FenceKind, FenceReason,
    FenceRecord, InviteView, OpBody, OpRecord, Snapshot, TokenRecord, TokenRevocation,
    MAX_FENCE_OPS, MAX_SNAPSHOT_BYTES,
};
use super::reduce::reduce_ops;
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
        Ok(Self {
            genesis: genesis.clone(),
            group_id,
            fences: BTreeMap::from([(id, vec![genesis])]),
            ops: BTreeMap::new(),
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
        fences.sort_by(|left, right| {
            left.id.cmp(&right.id).then_with(|| {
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

    /// Insert a fence record after envelope validation. Copies with the same record id
    /// are retained (mailbox-style signature assembly); no copy is ever silently merged.
    pub fn insert_fence(&mut self, fence: FenceRecord) -> Result<()> {
        fence.verify_envelope()?;
        if fence.group_id != self.group_id {
            return err("wrong_group", "fence belongs to another group");
        }
        if fence.kind != FenceKind::Fence {
            return err("invalid_genesis", "a ledger has exactly one genesis");
        }
        if let Some(copies) = self.fences.get_mut(&fence.id) {
            if !copies
                .iter()
                .any(|existing| same_fence_copy(existing, &fence))
            {
                copies.push(fence);
            }
        } else {
            self.fences.insert(fence.id.clone(), vec![fence]);
        }
        Ok(())
    }

    /// Insert an operation after envelope/signature validation.
    pub fn insert_op(&mut self, op: OpRecord) -> Result<()> {
        op.verify_envelope()?;
        if op.group_id != self.group_id {
            return err("wrong_group", "operation belongs to another group");
        }
        self.ops.entry(op.id.clone()).or_insert(op);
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
        let reduction = reduce_ops(&head.snapshot, ops, now_ms, false)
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
            Err(reason) => Check::Invalid(reason),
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

fn check_recovery(
    prev: &FenceRecord,
    fence: &FenceRecord,
) -> std::result::Result<ValidFence, String> {
    if !fence.ops.is_empty() {
        return Err("recovery carries no operations".to_owned());
    }
    if !fence.signatures.is_empty() {
        return Err("recovery carries no admin signatures".to_owned());
    }
    if fence.anchor_sig.is_none() {
        return Err("recovery requires an anchor signature".to_owned());
    }
    if !verify_recovery_anchor(&prev.snapshot.anchor_pubkey, fence) {
        return Err("bad_anchor_signature".to_owned());
    }
    let snap = &fence.snapshot;
    if snap.name != prev.snapshot.name {
        return Err("recovery cannot rename the group".to_owned());
    }
    if snap.policy != prev.snapshot.policy {
        return Err("recovery cannot change policy".to_owned());
    }
    if !snap.tokens.is_empty() || !snap.revocations.is_empty() {
        return Err("recovery carries no tokens at the new epoch".to_owned());
    }
    if snap.epoch <= prev.snapshot.epoch {
        return Err("recovery must bump the epoch".to_owned());
    }

    let old_members: BTreeSet<&str> = prev.snapshot.members.iter().map(String::as_str).collect();
    let new_members: BTreeSet<&str> = snap.members.iter().map(String::as_str).collect();
    let added_members: Vec<&str> = new_members.difference(&old_members).copied().collect();
    for device in added_members {
        let Some(entry) = fence
            .member_acceptances
            .iter()
            .find(|entry| entry.signer == device)
        else {
            return Err(format!("new member {device} did not accept"));
        };
        if !verify_domain(
            &entry.signer,
            &entry.sig,
            DOMAIN_MEMBER_ACCEPT,
            &fence.signing_payload().map_err(|error| error.to_string())?,
        ) {
            return Err(format!("bad member acceptance for {device}"));
        }
    }

    let old_admins: BTreeSet<&str> = prev.snapshot.admins.iter().map(String::as_str).collect();
    let new_admins: BTreeSet<&str> = snap.admins.iter().map(String::as_str).collect();
    let added_admins: Vec<&str> = new_admins.difference(&old_admins).copied().collect();
    for device in added_admins {
        let Some(entry) = fence
            .admin_acceptances
            .iter()
            .find(|entry| entry.signer == device)
        else {
            return Err(format!("new admin {device} did not accept"));
        };
        if !verify_domain(
            &entry.signer,
            &entry.sig,
            DOMAIN_ADMIN_ACCEPT,
            &fence.signing_payload().map_err(|error| error.to_string())?,
        ) {
            return Err(format!("bad admin acceptance for {device}"));
        }
    }

    Ok(ValidFence {
        id: fence.id.clone(),
        eligible: Vec::new(),
        recovery: true,
        record: fence.clone(),
    })
}

fn check_admin_fence(
    prev: &FenceRecord,
    fence: &FenceRecord,
    ops: &BTreeMap<String, OpRecord>,
) -> std::result::Result<ValidFence, FenceCheckError> {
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

    let reduction = reduce_ops(&prev.snapshot, selected, fence.as_of_ms, true)
        .map_err(|reason| side_error("invalid_operation", reason))?;
    let snap = &fence.snapshot;
    if snap.name != reduction.name {
        return Err(side_error(
            "snapshot_mismatch",
            "name does not match folded operations",
        ));
    }
    if snap.members != reduction.members {
        return Err(side_error(
            "snapshot_mismatch",
            "members do not match folded operations",
        ));
    }

    let prev_admins: BTreeSet<&str> = prev.snapshot.admins.iter().map(String::as_str).collect();
    let new_admins: BTreeSet<&str> = snap.admins.iter().map(String::as_str).collect();
    let removed: Vec<&str> = prev_admins.difference(&new_admins).copied().collect();
    let added: Vec<&str> = new_admins.difference(&prev_admins).copied().collect();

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

    let eligible: Vec<String> = match fence.reason {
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
            prev_admins
                .iter()
                .filter(|admin| **admin != removed[0])
                .map(|admin| (*admin).to_owned())
                .collect()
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
            prev_admins
                .iter()
                .map(|admin| (*admin).to_owned())
                .collect()
        }
        FenceReason::AdminAdd => {
            if !removed.is_empty() {
                return Err(side_error("admin_add", "admin_add cannot remove an admin"));
            }
            if added.is_empty() {
                return Err(side_error("admin_add", "admin_add must add an admin"));
            }
            prev_admins
                .iter()
                .map(|admin| (*admin).to_owned())
                .collect()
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
            prev_admins
                .iter()
                .map(|admin| (*admin).to_owned())
                .collect()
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
            prev_admins
                .iter()
                .map(|admin| (*admin).to_owned())
                .collect()
        }
        FenceReason::Compact => {
            if !removed.is_empty() || !added.is_empty() {
                return Err(side_error(
                    "compact",
                    "compact fence cannot change the admin set",
                ));
            }
            prev_admins
                .iter()
                .map(|admin| (*admin).to_owned())
                .collect()
        }
        FenceReason::Genesis | FenceReason::Recovery => {
            return Err(side_error("invalid_reason", "not an admin fence reason"));
        }
    };

    // Expected token state.
    let expected_tokens: Vec<TokenRecord>;
    let expected_revocations: Vec<TokenRevocation>;
    if new_epoch > prev_epoch {
        expected_tokens = Vec::new();
        expected_revocations = Vec::new();
    } else if fence.reason == FenceReason::Compact {
        expected_tokens = reduction
            .tokens
            .into_iter()
            .filter(|token| {
                token
                    .expires_at_ms
                    .is_none_or(|expiry| expiry > fence.as_of_ms)
            })
            .collect();
        expected_revocations = Vec::new();
    } else {
        expected_tokens = reduction.tokens;
        expected_revocations = reduction.revocations;
    }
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

    // Quorum: only signatures from the eligible set count; entries outside it are ignored
    // so attaching extra signatures cannot poison an otherwise valid fence.
    let eligible_set: BTreeSet<&str> = eligible.iter().map(String::as_str).collect();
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
    let needed = admin_quorum(prev_admins.len());
    if signers.len() < needed {
        return Err(side_error(
            "bad_quorum",
            format!("{} eligible signatures, {} required", signers.len(), needed),
        ));
    }
    if fence.reason == FenceReason::AdminLeave {
        let target = removed[0];
        if !signers.contains(target) {
            return Err(side_error(
                "leave_not_signed",
                "the leaving admin must sign the admin_leave fence",
            ));
        }
    }

    // Every newly added admin must be a member and sign admin acceptance. Extra
    // acceptance entries are ignored; required entries must verify.
    for device in &added {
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
        eligible,
        recovery: false,
        record: fence.clone(),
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
