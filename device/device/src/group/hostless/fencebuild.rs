//! Genesis, operation and fence-proposal construction plus candidate inspection for co-signing.
//!
//! **Authority stays in [`crate::group::fence`].** This module only builds records and asks the
//! slice-1 core's `inspect_fence_candidate` for the co-signing report; it never re-implements a
//! quorum, epoch, recovery or snapshot rule. A fence becomes authoritative only through
//! [`Ledger::resolve`]; every refusal from the core remains the final word.
//!
//! The genesis group id is derived by the core from the unsigned genesis body (which includes a
//! random nonce covered by the record id); the nonce is kept in `node.json` only as a diagnostic.

use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use serde_json::{json, Value};

use crate::group::fence::{
    build_genesis as core_build_genesis, canonical_json, decode_key, derive_group_id, encode_hex,
    fold_operations, inspect_fence_candidate, invite_code_hash, normalize_group_name,
    normalize_token_name, sha256_hex, sign_invite_witness, verify_domain, verify_invite_witness,
    verify_recovery_anchor, FenceKind, FenceReason, FenceRecord, GroupPolicy, InviteWitness,
    Ledger, Live, MemberAddBody, OpRecord, SignatureEntry, Snapshot, TokenRevocation,
    DOMAIN_ADMIN_ACCEPT, DOMAIN_FENCE, DOMAIN_MEMBER_ACCEPT, MAX_FENCE_OPS, MAX_MEMBERS,
    RECORD_VERSION,
};

use super::protocol::is_hex_id;
use super::HostlessError;

/// Quorum law: `q(A) = floor(|A|/2) + 1`. Mirrors the core; used only for early, friendlier
/// refusals and page counts, never as authority.
pub fn quorum(admins: usize) -> usize {
    admins / 2 + 1
}

/// The device id (64-hex Ed25519 public key) of one signing key.
pub fn device_id_of(key: &SigningKey) -> String {
    encode_hex(&key.verifying_key().to_bytes())
}

/// A 64-hex random value from the OS CSPRNG (token ids, token hashes, recovery/request nonces).
pub fn random_hex_32() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    encode_hex(&bytes)
}

/// A 128-bit random invite code: 32 lowercase hex characters.
pub fn random_invite_code() -> String {
    let mut bytes = [0u8; 16];
    OsRng.fill_bytes(&mut bytes);
    encode_hex(&bytes)
}

// ── Genesis ─────────────────────────────────────────────────────────────────────────────────

/// Build and self-sign a fresh genesis: generation 0, epoch 1, this device as sole member/admin,
/// the supplied offline anchor public key and the default policy. Returns the signed fence and
/// the 32-byte random nonce recorded in the node document.
pub fn build_genesis(
    key: &SigningKey,
    name: &str,
    anchor_pubkey: &str,
    now_ms: u64,
) -> Result<(FenceRecord, [u8; 32]), HostlessError> {
    let name = normalize_group_name(name).ok_or_else(|| {
        HostlessError::new(
            "invalid_name",
            "the group name must be 1-64 printable characters",
        )
    })?;
    let now = now_ms.max(1);
    let self_id = device_id_of(key);
    if decode_key(anchor_pubkey).is_none() {
        return Err(HostlessError::new(
            "invalid_anchor",
            "anchor_pubkey must be a 64-hex Ed25519 public key generated offline",
        ));
    }
    if anchor_pubkey == self_id {
        return Err(HostlessError::new(
            "invalid_anchor",
            "the recovery anchor must be a separate offline key, not this machine's key",
        ));
    }
    let mut nonce = [0u8; 32];
    OsRng.fill_bytes(&mut nonce);
    let nonce_hex = encode_hex(&nonce);
    let members = vec![self_id.clone()];
    let genesis = core_build_genesis(
        &[key],
        &name,
        &members,
        1,
        now,
        anchor_pubkey,
        GroupPolicy::default(),
        Vec::new(),
        &nonce_hex,
    )?;
    Ok((genesis, nonce))
}

/// Verify a fetched genesis before it is used as a ledger root: envelope, derivation, anchors and
/// admin self-signature shape. [`Ledger::new`] performs the remaining root checks.
pub fn verify_genesis(genesis: &FenceRecord) -> Result<(), HostlessError> {
    genesis.verify_envelope()?;
    if genesis.kind != FenceKind::Genesis || genesis.reason != FenceReason::Genesis {
        return Err(HostlessError::new(
            "verification_failed",
            "the first record is not a genesis fence",
        ));
    }
    if genesis.generation != 0 || genesis.prev_fence.is_some() {
        return Err(HostlessError::new(
            "verification_failed",
            "the genesis fence must be generation 0 with no previous fence",
        ));
    }
    if derive_group_id(genesis)? != genesis.group_id {
        return Err(HostlessError::new(
            "verification_failed",
            "the genesis group id does not match its unsigned body",
        ));
    }
    if decode_key(&genesis.snapshot.anchor_pubkey).is_none() {
        return Err(HostlessError::new(
            "verification_failed",
            "the genesis anchor public key is not an Ed25519 key",
        ));
    }
    Ok(())
}

// ── Operation builders ─────────────────────────────────────────────────────────────────────

/// Invite creation: replicated `code_hash` only, never the raw code.
#[allow(clippy::too_many_arguments)]
pub fn build_invite_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    parents: &[String],
    code: &str,
    expires_at_ms: u64,
    target_device_id: Option<&str>,
) -> Result<OpRecord, HostlessError> {
    let payload = json!({
        "kind": "invite",
        "code_hash": invite_code_hash(code),
        "expires_at_ms": expires_at_ms,
        "target_device_id": target_device_id,
    });
    Ok(OpRecord::sign(key, group_id, fence_id, parents, payload)?)
}

/// Invite revocation.
pub fn build_invite_revoke_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    parents: &[String],
    invite_id: &str,
) -> Result<OpRecord, HostlessError> {
    let payload = json!({ "kind": "invite_revoke", "invite_id": invite_id });
    Ok(OpRecord::sign(key, group_id, fence_id, parents, payload)?)
}

/// Sign an invite witness as a current admin after checking the presented code against the
/// replicated invite hash. The raw code never enters an operation or the store.
pub fn build_invite_witness(
    admin_key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    invite_id: &str,
    code: &str,
    device_id: &str,
) -> Result<Value, HostlessError> {
    let code_hash = invite_code_hash(code);
    let witness = sign_invite_witness(
        admin_key, group_id, fence_id, invite_id, &code_hash, device_id,
    )?;
    serde_json::to_value(witness).map_err(|error| HostlessError::internal(error))
}

/// Member admission: the joiner signs `member.add` embedding the admin witness. The invite is
/// the sole parent (R3).
pub fn build_member_add_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    invite_id: &str,
    witness: &Value,
) -> Result<OpRecord, HostlessError> {
    let witness: InviteWitness = serde_json::from_value(witness.clone())
        .map_err(|_| HostlessError::new("invalid_witness", "the invite witness is malformed"))?;
    let payload = json!({
        "kind": "member_add",
        "invite_id": invite_id,
        "witness": witness,
    });
    Ok(OpRecord::sign(
        key,
        group_id,
        fence_id,
        &[invite_id.to_owned()],
        payload,
    )?)
}

/// Whether `op` is a `member.add` whose witness is valid for the current head and a known invite.
/// Used only to decide whether a *rejected* `member.add` is retained: slice-1's R3 rule makes a
/// valid-witness rejection consume the invite, so that record must stay observable; a forged
/// witness must never consume it and is dropped instead of persisted.
pub fn member_add_has_valid_witness(ledger: &Ledger, live: &Live, op: &OpRecord) -> bool {
    let _ = ledger;
    let Ok(body) = serde_json::from_value::<MemberAddBody>(op.payload.clone()) else {
        return false;
    };
    if op.fence_id != live.head.id {
        return false;
    }
    let Some(invite) = live.invites.get(&body.invite_id) else {
        return false;
    };
    if !live
        .snapshot
        .admins
        .iter()
        .any(|admin| admin == &body.witness.signer)
    {
        return false;
    }
    verify_invite_witness(
        &body.witness,
        &op.group_id,
        &op.fence_id,
        &body.invite_id,
        &invite.code_hash,
        &op.author,
    )
}

/// Admin removal of a non-admin member.
pub fn build_member_remove_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    parents: &[String],
    target: &str,
) -> Result<OpRecord, HostlessError> {
    let payload = json!({ "kind": "member_remove", "device_id": target });
    Ok(OpRecord::sign(key, group_id, fence_id, parents, payload)?)
}

/// Non-admin member leaves.
pub fn build_leave_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    parents: &[String],
) -> Result<OpRecord, HostlessError> {
    let payload = json!({ "kind": "leave" });
    Ok(OpRecord::sign(key, group_id, fence_id, parents, payload)?)
}

/// Group rename operation.
pub fn build_rename_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    parents: &[String],
    name: &str,
) -> Result<OpRecord, HostlessError> {
    let name = normalize_group_name(name).ok_or_else(|| {
        HostlessError::new(
            "invalid_name",
            "the group name must be 1-64 printable characters",
        )
    })?;
    let payload = json!({ "kind": "rename", "name": name });
    Ok(OpRecord::sign(key, group_id, fence_id, parents, payload)?)
}

/// Fleet token mint. The plaintext bearer never enters the payload; only its SHA-256 hash.
#[allow(clippy::too_many_arguments)]
pub fn build_token_mint_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    parents: &[String],
    token_id: &str,
    token_hash: &str,
    name: &str,
    device_ids: &[String],
    tools: &[String],
    allow_destructive: bool,
    expires_at_ms: Option<u64>,
) -> Result<OpRecord, HostlessError> {
    let name = normalize_token_name(name).ok_or_else(|| {
        HostlessError::new(
            "invalid_name",
            "the token name must be 1-80 printable characters",
        )
    })?;
    let mut device_ids = device_ids.to_vec();
    device_ids.sort();
    device_ids.dedup();
    let mut tools = tools.to_vec();
    tools.sort();
    tools.dedup();
    let payload = json!({
        "kind": "token_mint",
        "token_id": token_id,
        "name": name,
        "token_hash": token_hash,
        "device_ids": device_ids,
        "tools": tools,
        "allow_destructive": allow_destructive,
        "expires_at_ms": expires_at_ms,
    });
    Ok(OpRecord::sign(key, group_id, fence_id, parents, payload)?)
}

/// Fleet token revocation.
pub fn build_token_revoke_op(
    key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    parents: &[String],
    token_id: &str,
) -> Result<OpRecord, HostlessError> {
    let payload = json!({ "kind": "token_revoke", "token_id": token_id });
    Ok(OpRecord::sign(key, group_id, fence_id, parents, payload)?)
}

// ── Fence proposals ────────────────────────────────────────────────────────────────────────

/// The admin-fence changes the page/tooling can propose. Recovery bodies are built offline by
/// slice-5 anchor tooling and imported through `/api/group/recovery/import`.
#[derive(Clone, Debug)]
pub enum FenceChange {
    AdminAdd { target: String },
    AdminRemove { target: String, remove_member: bool },
    AdminLeave { target: String },
    Policy { policy: GroupPolicy },
    EpochBump,
    Compact,
}

impl FenceChange {
    pub fn target(&self) -> Option<&str> {
        match self {
            FenceChange::AdminAdd { target }
            | FenceChange::AdminRemove { target, .. }
            | FenceChange::AdminLeave { target } => Some(target.as_str()),
            FenceChange::Policy { .. } | FenceChange::EpochBump | FenceChange::Compact => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            FenceChange::AdminAdd { .. } => "admin_add",
            FenceChange::AdminRemove { .. } => "admin_remove",
            FenceChange::AdminLeave { .. } => "admin_leave",
            FenceChange::Policy { .. } => "policy",
            FenceChange::EpochBump => "epoch_bump",
            FenceChange::Compact => "compact",
        }
    }
}

fn retained_revocations(revocations: &[TokenRevocation], now_ms: u64) -> Vec<TokenRevocation> {
    revocations
        .iter()
        .filter(|revocation| {
            revocation
                .expires_at_ms
                .is_none_or(|expiry| expiry > now_ms)
        })
        .cloned()
        .collect()
}

fn sorted_unique(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    values.dedup();
    values
}

/// Select a deterministic, parent-closed subset of the live operations that fits `max_ops`.
///
/// Applied operations are preferred over ignored ones; within each group operations are taken by
/// ascending record id. A dependent operation is included only together with its live ancestors,
/// so the selected set folds cleanly over the previous snapshot with no pending or rejected op.
fn bounded_live_ops(ledger: &Ledger, live: &Live, max_ops: usize) -> Vec<String> {
    let by_id: BTreeMap<String, OpRecord> = ledger
        .ops()
        .into_iter()
        .map(|op| (op.id.clone(), op))
        .collect();
    let live_ids: BTreeSet<&str> = live
        .applied_ops
        .iter()
        .chain(live.ignored_ops.iter())
        .map(String::as_str)
        .collect();
    let mut order: Vec<&str> = live.applied_ops.iter().map(String::as_str).collect();
    order.sort_unstable();
    let mut ignored: Vec<&str> = live.ignored_ops.iter().map(String::as_str).collect();
    ignored.sort_unstable();
    order.extend(ignored);
    let mut chosen: BTreeSet<String> = BTreeSet::new();
    for id in order {
        if chosen.len() >= max_ops || chosen.contains(id) {
            continue;
        }
        let mut chain: Vec<String> = Vec::new();
        let mut stack: Vec<String> = vec![id.to_owned()];
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut closed = true;
        while let Some(current) = stack.pop() {
            if chosen.contains(current.as_str()) || !seen.insert(current.clone()) {
                continue;
            }
            let Some(op) = by_id.get(&current) else {
                closed = false;
                break;
            };
            chain.push(current.clone());
            for parent in &op.parents {
                if !chosen.contains(parent.as_str()) {
                    if !live_ids.contains(parent.as_str()) {
                        closed = false;
                        break;
                    }
                    stack.push(parent.clone());
                }
            }
            if !closed {
                break;
            }
        }
        if closed && chosen.len() + chain.len() <= max_ops {
            chosen.extend(chain);
        }
    }
    chosen.into_iter().collect()
}

/// Fold at most `MAX_FENCE_OPS` live operations into a base snapshot for an existing ledger whose
/// live set is already over the core fence cap. The selection is parent-closed and prefers applied
/// operations; if folding the bounded subset rejects or leaves pending an operation whose outcome
/// depended on an excluded concurrent peer (for example an unparented revoke whose mint fell
/// outside the bound), that operation is dropped and the subset is re-folded until every selected
/// operation resolves.
fn bounded_fold_base(
    ledger: &Ledger,
    live: &Live,
    prev: &FenceRecord,
    now: u64,
) -> Result<(Snapshot, Vec<String>), HostlessError> {
    let records: BTreeMap<String, OpRecord> = ledger
        .ops()
        .into_iter()
        .map(|op| (op.id.clone(), op))
        .collect();
    let mut ids = bounded_live_ops(ledger, live, MAX_FENCE_OPS);
    loop {
        let selected: Vec<OpRecord> = ids
            .iter()
            .filter_map(|id| records.get(id).cloned())
            .collect();
        let folded = fold_operations(&prev.snapshot, &selected, now, None)?;
        if folded.pending.is_empty() && folded.rejected.is_empty() {
            let snapshot = Snapshot {
                name: folded.name,
                members: folded.members,
                admins: prev.snapshot.admins.clone(),
                epoch: prev.snapshot.epoch,
                anchor_pubkey: prev.snapshot.anchor_pubkey.clone(),
                policy: prev.snapshot.policy.clone(),
                tokens: folded.tokens,
                revocations: folded.revocations,
            };
            return Ok((snapshot, ids));
        }
        let bad: BTreeSet<String> = folded
            .rejected
            .keys()
            .chain(folded.pending.iter())
            .cloned()
            .collect();
        let before = ids.len();
        ids.retain(|id| !bad.contains(id));
        if ids.len() == before || ids.is_empty() {
            return Err(HostlessError::new(
                "cap_exceeded",
                "too many live operations to fold into one fence; anchor recovery is required",
            ));
        }
    }
}

/// Build the unsigned candidate for `change` on top of the canonical head.
///
/// Every formula below mirrors the core's fence analysis: admin removal/leave, policy and epoch
/// fences bump the epoch and drop live tokens (keeping unexpired tombstones); compaction prunes
/// expired tokens and tombstones; `admin_remove`/`admin_leave` may omit the target from `members`
/// (R1, the no-operation form, which is what this builder uses); `admin_add` promotes only a
/// current member and needs that member's admin acceptance. The caller attaches its signature
/// and merges the copy; the core decides validity and quorum.
pub fn build_fence_proposal(
    ledger: &Ledger,
    key: &SigningKey,
    now_ms: u64,
    change: &FenceChange,
) -> Result<FenceRecord, HostlessError> {
    let now = now_ms.max(1);
    // B1: a fence's snapshot is reconstructed by the core as `reduce(prev.snapshot, fence.ops)` plus
    // the fence change. Base the new snapshot on the *live* state (prev.snapshot + the operations
    // applied/ignored since prev) and carry those operations in `fence.ops`, otherwise every admin
    // fence would silently revert renames, joins, mints and revocations that landed after prev.
    let live = ledger.live(now)?;
    let prev = live.head.clone();
    let mut fence_ops: Vec<String> = live.applied_ops.clone();
    fence_ops.extend(live.ignored_ops.iter().cloned());
    fence_ops.sort();
    fence_ops.dedup();
    // B1-cap: the core accepts at most MAX_FENCE_OPS operations in one fence. The node's live-op
    // admission cap keeps ordinary operation sets below the limit; if a pre-existing/legacy ledger
    // already carries more live operations, fold a bounded parent-closed subset (never more than
    // the core cap) so compact and admin fences stay possible instead of wedging the group.
    let base = if fence_ops.len() <= MAX_FENCE_OPS {
        live.snapshot.clone()
    } else {
        let (base, bounded) = bounded_fold_base(ledger, &live, &prev, now)?;
        fence_ops = bounded;
        base
    };
    let self_id = device_id_of(key);
    if !base.admins.iter().any(|admin| admin == &self_id) {
        return Err(HostlessError::new(
            "admin_required",
            "only a current admin can build a fence proposal",
        ));
    }

    let (snapshot, reason) = match change {
        FenceChange::AdminAdd { target } => {
            if !is_hex_id(target) || decode_key(target).is_none() {
                return Err(HostlessError::new(
                    "unknown_device",
                    "the promote target is not a device id",
                ));
            }
            if !base.members.iter().any(|member| member == target) {
                return Err(HostlessError::new(
                    "unknown_device",
                    "only a current member can be promoted",
                ));
            }
            if base.admins.iter().any(|admin| admin == target) {
                return Err(HostlessError::new(
                    "already_admin",
                    "this machine is already an admin",
                ));
            }
            if base.members.len() >= MAX_MEMBERS {
                return Err(HostlessError::new(
                    "state_cap_reached",
                    "the member cap is reached",
                ));
            }
            let mut members = base.members.clone();
            members.push(target.clone());
            let mut admins = base.admins.clone();
            admins.push(target.clone());
            let snapshot = Snapshot {
                name: base.name.clone(),
                members: sorted_unique(members),
                admins: sorted_unique(admins),
                epoch: base.epoch,
                anchor_pubkey: base.anchor_pubkey.clone(),
                policy: base.policy.clone(),
                tokens: base.tokens.clone(),
                revocations: base.revocations.clone(),
            };
            (snapshot, FenceReason::AdminAdd)
        }
        FenceChange::AdminRemove {
            target,
            remove_member,
        } => {
            if target == &self_id {
                return Err(HostlessError::new(
                    "cannot_remove_self",
                    "use leave to remove this machine",
                ));
            }
            if !base.admins.iter().any(|admin| admin == target) {
                return Err(HostlessError::new(
                    "unknown_device",
                    "the target is not a current admin",
                ));
            }
            let eligible: Vec<String> = base
                .admins
                .iter()
                .filter(|admin| *admin != target)
                .cloned()
                .collect();
            if eligible.len() < quorum(base.admins.len()) || eligible.is_empty() {
                return Err(HostlessError::new(
                    "anchor_recovery_required",
                    "with one or two admins, removing an admin requires an anchor recovery fence",
                ));
            }
            let mut admins = base.admins.clone();
            admins.retain(|admin| admin != target);
            let mut members = base.members.clone();
            if *remove_member {
                members.retain(|member| member != target);
            }
            let snapshot = Snapshot {
                name: base.name.clone(),
                members: sorted_unique(members),
                admins: sorted_unique(admins),
                epoch: base.epoch.saturating_add(1),
                anchor_pubkey: base.anchor_pubkey.clone(),
                policy: base.policy.clone(),
                tokens: Vec::new(),
                revocations: retained_revocations(&base.revocations, now),
            };
            (snapshot, FenceReason::AdminRemove)
        }
        FenceChange::AdminLeave { target } => {
            if target != &self_id {
                return Err(HostlessError::new(
                    "invalid_request",
                    "an admin-leave proposal is signed by the leaving admin itself",
                ));
            }
            if !base.admins.iter().any(|admin| admin == target) {
                return Err(HostlessError::new(
                    "not_admin",
                    "this machine is not an admin",
                ));
            }
            if base.admins.len() < 2 {
                return Err(HostlessError::new(
                    "last_admin",
                    "a sole admin cannot leave; promote another admin or use anchor recovery",
                ));
            }
            let mut admins = base.admins.clone();
            admins.retain(|admin| admin != target);
            let mut members = base.members.clone();
            members.retain(|member| member != target);
            let snapshot = Snapshot {
                name: base.name.clone(),
                members: sorted_unique(members),
                admins: sorted_unique(admins),
                epoch: base.epoch.saturating_add(1),
                anchor_pubkey: base.anchor_pubkey.clone(),
                policy: base.policy.clone(),
                tokens: Vec::new(),
                revocations: retained_revocations(&base.revocations, now),
            };
            (snapshot, FenceReason::AdminLeave)
        }
        FenceChange::Policy { policy } => {
            if *policy == base.policy {
                return Err(HostlessError::new(
                    "policy_unchanged",
                    "the policy is already in effect",
                ));
            }
            policy.validate()?;
            let snapshot = Snapshot {
                name: base.name.clone(),
                members: base.members.clone(),
                admins: base.admins.clone(),
                epoch: base.epoch.saturating_add(1),
                anchor_pubkey: base.anchor_pubkey.clone(),
                policy: policy.clone(),
                tokens: Vec::new(),
                revocations: retained_revocations(&base.revocations, now),
            };
            (snapshot, FenceReason::Policy)
        }
        FenceChange::EpochBump => {
            let snapshot = Snapshot {
                name: base.name.clone(),
                members: base.members.clone(),
                admins: base.admins.clone(),
                epoch: base.epoch.saturating_add(1),
                anchor_pubkey: base.anchor_pubkey.clone(),
                policy: base.policy.clone(),
                tokens: Vec::new(),
                revocations: retained_revocations(&base.revocations, now),
            };
            (snapshot, FenceReason::EpochBump)
        }
        FenceChange::Compact => {
            let tokens: Vec<_> = base
                .tokens
                .iter()
                .filter(|token| token.expires_at_ms.is_none_or(|expiry| expiry > now))
                .cloned()
                .collect();
            let snapshot = Snapshot {
                name: base.name.clone(),
                members: base.members.clone(),
                admins: base.admins.clone(),
                epoch: base.epoch,
                anchor_pubkey: base.anchor_pubkey.clone(),
                policy: base.policy.clone(),
                tokens,
                revocations: retained_revocations(&base.revocations, now),
            };
            (snapshot, FenceReason::Compact)
        }
    };
    snapshot.validate_shape()?;
    let mut fence = FenceRecord {
        v: RECORD_VERSION,
        kind: FenceKind::Fence,
        group_id: prev.group_id.clone(),
        generation: prev.generation.saturating_add(1),
        prev_fence: Some(prev.id.clone()),
        reason,
        as_of_ms: now,
        genesis_nonce: None,
        snapshot,
        ops: fence_ops,
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    fence.id = fence.compute_id()?;
    fence.verify_envelope()?;
    Ok(fence)
}

/// Attach an admin-quorum signature (idempotent).
pub fn sign_fence_admin(fence: &mut FenceRecord, key: &SigningKey) -> Result<(), HostlessError> {
    let entry = SignatureEntry::sign(key, DOMAIN_FENCE, &fence.signing_payload()?);
    if !fence
        .signatures
        .iter()
        .any(|existing| existing.signer == entry.signer)
    {
        fence.signatures.push(entry);
        fence
            .signatures
            .sort_by(|left, right| left.signer.cmp(&right.signer));
        fence
            .signatures
            .dedup_by(|left, right| left.signer == right.signer);
    }
    Ok(())
}

/// Attach an admin acceptance (a promoted admin accepting the promotion; R8).
pub fn sign_fence_admin_acceptance(
    fence: &mut FenceRecord,
    key: &SigningKey,
) -> Result<(), HostlessError> {
    let entry = SignatureEntry::sign(key, DOMAIN_ADMIN_ACCEPT, &fence.signing_payload()?);
    if !fence
        .admin_acceptances
        .iter()
        .any(|existing| existing.signer == entry.signer)
    {
        fence.admin_acceptances.push(entry);
        fence
            .admin_acceptances
            .sort_by(|left, right| left.signer.cmp(&right.signer));
        fence
            .admin_acceptances
            .dedup_by(|left, right| left.signer == right.signer);
    }
    Ok(())
}

/// Attach a member acceptance (new/re-admitted member accepting a recovery fence; R9).
pub fn sign_fence_member_acceptance(
    fence: &mut FenceRecord,
    key: &SigningKey,
) -> Result<(), HostlessError> {
    let entry = SignatureEntry::sign(key, DOMAIN_MEMBER_ACCEPT, &fence.signing_payload()?);
    if !fence
        .member_acceptances
        .iter()
        .any(|existing| existing.signer == entry.signer)
    {
        fence.member_acceptances.push(entry);
        fence
            .member_acceptances
            .sort_by(|left, right| left.signer.cmp(&right.signer));
        fence
            .member_acceptances
            .dedup_by(|left, right| left.signer == right.signer);
    }
    Ok(())
}

/// Sign whichever recovery acceptances this device owes under R9: newly added/re-admitted members
/// sign member acceptance; an added admin that was not already a member also signs admin
/// acceptance. Returns `Ok(false)` when this device owes no acceptance.
pub fn sign_recovery_body(
    key: &SigningKey,
    fence: &mut FenceRecord,
    prev_admins: &[String],
    prev_members: &[String],
) -> Result<bool, HostlessError> {
    if fence.reason != FenceReason::Recovery {
        return Err(HostlessError::new(
            "invalid_recovery_blob",
            "only a recovery fence collects acceptance signatures",
        ));
    }
    let self_id = device_id_of(key);
    let added_member = fence
        .snapshot
        .members
        .iter()
        .any(|member| member == &self_id)
        && !prev_members.iter().any(|member| member == &self_id);
    let added_admin = fence.snapshot.admins.iter().any(|admin| admin == &self_id)
        && !prev_admins.iter().any(|admin| admin == &self_id)
        && !prev_members.iter().any(|member| member == &self_id);
    if added_member {
        sign_fence_member_acceptance(fence, key)?;
    }
    if added_admin {
        sign_fence_admin_acceptance(fence, key)?;
    }
    Ok(added_member || added_admin)
}

// ── Copy union / comparison / digests ──────────────────────────────────────────────────────

/// Whether two fence copies carry the same signatures/acceptances (same unsigned record id).
pub fn same_fence_copy(left: &FenceRecord, right: &FenceRecord) -> bool {
    left.id == right.id
        && left.signatures == right.signatures
        && left.admin_acceptances == right.admin_acceptances
        && left.member_acceptances == right.member_acceptances
        && left.anchor_sig == right.anchor_sig
}

/// Deterministic digest of one full copy (including its signatures), for sync requests that
/// already hold enough copies of a fence id.
pub fn fence_copy_digest(fence: &FenceRecord) -> String {
    serde_json::to_value(fence)
        .ok()
        .and_then(|value| canonical_json(&value).ok())
        .map(|bytes| sha256_hex(&bytes))
        .unwrap_or_else(|| fence.id.clone())
}

/// Union two copies of the same fence id: keep every signature/acceptance that verifies against
/// the unsigned payload and every valid anchor signature, sorted and unique. Invalid entries are
/// dropped (they are never needed and could otherwise poison an inspection); the core still
/// decides whether the surviving set reaches quorum.
pub fn union_fence_copies(left: &FenceRecord, right: &FenceRecord) -> FenceRecord {
    if left.id != right.id {
        return left.clone();
    }
    let Ok(payload) = left.signing_payload() else {
        return left.clone();
    };
    let mut merged = left.clone();
    merged.signatures = merged_entries(
        &left.signatures,
        &right.signatures,
        DOMAIN_FENCE,
        &payload,
        &left.snapshot,
    );
    merged.admin_acceptances = merged_entries(
        &left.admin_acceptances,
        &right.admin_acceptances,
        DOMAIN_ADMIN_ACCEPT,
        &payload,
        &left.snapshot,
    );
    merged.member_acceptances = merged_entries(
        &left.member_acceptances,
        &right.member_acceptances,
        DOMAIN_MEMBER_ACCEPT,
        &payload,
        &left.snapshot,
    );
    let anchor_candidates = [left.anchor_sig.as_ref(), right.anchor_sig.as_ref()];
    merged.anchor_sig = None;
    for candidate in anchor_candidates.into_iter().flatten() {
        let mut probe = left.clone();
        probe.anchor_sig = Some(candidate.clone());
        if verify_recovery_anchor(&left.snapshot.anchor_pubkey, &probe) {
            merged.anchor_sig = Some(candidate.clone());
            break;
        }
    }
    merged
}

fn merged_entries(
    left: &[SignatureEntry],
    right: &[SignatureEntry],
    domain: &str,
    payload: &[u8],
    _snapshot: &Snapshot,
) -> Vec<SignatureEntry> {
    let mut out: Vec<SignatureEntry> = Vec::new();
    for entry in left.iter().chain(right.iter()) {
        if out.iter().any(|existing| existing.signer == entry.signer) {
            continue;
        }
        if verify_domain(&entry.signer, &entry.sig, domain, payload) {
            out.push(entry.clone());
        }
    }
    out.sort_by(|a, b| a.signer.cmp(&b.signer));
    out
}

// ── Candidate inspection (co-signing) ──────────────────────────────────────────────────────

/// Co-signing view of a candidate fence body. `valid_body` mirrors the core's inspection (body,
/// snapshot reconstruction and preconditions, all attached signatures verifying); `ready` means
/// the candidate could be published as-is; `applied` means the fence is already canonical.
#[derive(Clone, Debug, Default)]
pub struct CandidateState {
    pub valid_body: bool,
    pub ready: bool,
    pub applied: bool,
    pub eligible: Vec<String>,
    pub required_signers: usize,
    pub collected_signers: Vec<String>,
    pub missing_signers: Vec<String>,
    pub required_acceptances: Vec<String>,
    pub collected_acceptances: Vec<String>,
    pub missing_acceptances: Vec<String>,
    pub required_admin_acceptances: Vec<String>,
    pub required_member_acceptances: Vec<String>,
    pub anchor_signed: bool,
    pub blocked_reason: Option<String>,
    pub reason: Option<String>,
}

/// Ask the slice-1 core for the candidate inspection and project it into the page-facing shape.
pub fn inspect_candidate(
    ledger: &Ledger,
    fence: &FenceRecord,
    _now_ms: u64,
) -> Result<CandidateState, HostlessError> {
    let report = inspect_fence_candidate(ledger, fence);
    let applied = ledger
        .resolve()
        .map(|resolved| resolved.chain.contains(&fence.id))
        .unwrap_or(false);
    let mut required_acceptances: Vec<String> = report
        .required_admin_acceptances
        .iter()
        .chain(report.required_member_acceptances.iter())
        .cloned()
        .collect();
    required_acceptances.sort();
    required_acceptances.dedup();
    let mut collected_acceptances: Vec<String> = report
        .present_admin_acceptances
        .iter()
        .chain(report.present_member_acceptances.iter())
        .cloned()
        .collect();
    collected_acceptances.sort();
    collected_acceptances.dedup();
    let mut missing_acceptances: Vec<String> = report
        .missing_admin_acceptances
        .iter()
        .chain(report.missing_member_acceptances.iter())
        .cloned()
        .collect();
    missing_acceptances.sort();
    missing_acceptances.dedup();
    let anchor_signed = report.anchor_signature_present && report.anchor_signature_valid;
    let recovery = fence.reason == FenceReason::Recovery;
    let acceptances_complete = missing_acceptances.is_empty();
    let anchor_complete = !report.anchor_signature_required || anchor_signed;
    let ready = report.valid
        && report.missing_signers.is_empty()
        && acceptances_complete
        && anchor_complete
        && !applied;
    let reason_code = report.reason.as_ref().map(|error| error.code.to_string());
    let blocked_reason = if applied {
        None
    } else if !report.valid {
        reason_code.clone()
    } else if recovery && !anchor_complete {
        Some("anchor_required".to_owned())
    } else {
        None
    };
    let _ = recovery;
    Ok(CandidateState {
        valid_body: report.valid || applied,
        ready,
        applied,
        eligible: report.eligible_signers,
        required_signers: report.required_signatures,
        collected_signers: report.present_signers,
        missing_signers: report.missing_signers,
        required_acceptances,
        collected_acceptances,
        missing_acceptances,
        required_admin_acceptances: report.required_admin_acceptances,
        required_member_acceptances: report.required_member_acceptances,
        anchor_signed,
        blocked_reason,
        reason: reason_code,
    })
}

/// Eligible signers for a candidate fence on the current canonical head.
pub fn eligible_signers(ledger: &Ledger, fence: &FenceRecord) -> Vec<String> {
    inspect_candidate(ledger, fence, 0)
        .map(|candidate| candidate.eligible)
        .unwrap_or_default()
}
