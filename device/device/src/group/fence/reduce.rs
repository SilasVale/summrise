//! Deterministic operation reduction over one fence context.
//!
//! Every operation references the current fence. Operations form a causal DAG (`parents`);
//! ready operations are applied in ascending `record_id` order. Concurrent effects follow
//! the approved rules: revokes win over concurrent adds/mints, invite/member races have
//! one deterministic winner, renames use causal last-writer with lowest-id tie-break, and
//! two ops of the same kind apply in `(causal order, record_id)` order.

use std::collections::{BTreeMap, BTreeSet};

use super::codec::is_id;
use super::model::{
    inspect_op_body, normalize_group_name, normalize_token_name, validate_token_mint_body,
    verify_invite_witness, InviteView, OpBody, OpRecord, Snapshot, TokenRecord, TokenRevocation,
    MAX_LIVE_INVITES, MAX_MEMBERS, MAX_TOKENS, MAX_TOKEN_LIFETIME_MS,
};

#[derive(Clone)]
struct InviteState {
    id: String,
    issuer: String,
    code_hash: String,
    expires_at_ms: u64,
    target_device_id: Option<String>,
    used_by: Option<String>,
    consumed_by: Option<String>,
    consumed_reason: Option<String>,
    revoked: bool,
    ancestors: BTreeSet<String>,
}

struct Rename {
    id: String,
    name: String,
}

struct Work {
    members: BTreeSet<String>,
    tokens: BTreeMap<String, TokenRecord>,
    revocations: BTreeMap<String, TokenRevocation>,
    invites: BTreeMap<String, InviteState>,
    removals: BTreeMap<String, String>,
    renames: Vec<Rename>,
}

/// Which admin's membership may be removed inside the fence that removes that admin from
/// the admin set: `member_remove(target)` only in an `admin_remove` fence, `leave` signed
/// by the target only in an `admin_leave` fence.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AdminRemovalAllowance<'a> {
    pub member_remove: Option<&'a str>,
    pub leave: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RevokeKind {
    Invite,
    Token,
}

/// Admin revoke operations whose entire ancestry is present. Whether each is eligible to
/// veto a concurrent create/add/mint is decided from the no-veto pre-pass statuses.
#[derive(Default)]
struct RevokeCandidates {
    /// revoke op id -> (target kind, target id)
    targets: BTreeMap<String, (RevokeKind, String)>,
}

impl RevokeCandidates {
    fn collect(
        base: &Snapshot,
        ops: &BTreeMap<String, &OpRecord>,
        ancestors: &BTreeMap<String, BTreeSet<String>>,
    ) -> Self {
        let mut candidates = Self::default();
        for (id, op) in ops {
            // A revoke with a missing/cyclic ancestry can never apply; it must not veto.
            if !ancestors.contains_key(id) {
                continue;
            }
            if !base.admins.iter().any(|admin| admin == &op.author) {
                continue;
            }
            match inspect_op_body(&op.payload) {
                Ok(OpBody::InviteRevoke(body)) => {
                    candidates
                        .targets
                        .insert(id.clone(), (RevokeKind::Invite, body.invite_id));
                }
                Ok(OpBody::TokenRevoke(body)) => {
                    candidates
                        .targets
                        .insert(id.clone(), (RevokeKind::Token, body.token_id));
                }
                _ => {}
            }
        }
        candidates
    }

    fn veto_set(&self, statuses: &BTreeMap<String, Status>) -> VetoSet {
        let mut veto = VetoSet::default();
        for (id, (kind, target)) in &self.targets {
            let eligible = match statuses.get(id) {
                // A revoke that already applied in the pre-pass ran after its target (the reducer
                // waits for concurrent creates before applying a revoke). Vetoing that target in
                // the second pass would reject the create and leave the revoke with nothing to
                // revoke (no tombstone): keep the pre-pass outcome.
                Some(Status::Applied) | Some(Status::Ignored) => false,
                // A revoke that lost the pre-pass race to a concurrent create/add is still
                // an applicable revoke and must win over that concurrent create. A revoke
                // rejected because its own ancestry is invalid (parent_rejected, ...) or
                // still pending is not applicable and must not veto.
                Some(Status::Rejected(reason)) => match kind {
                    RevokeKind::Invite => matches!(
                        reason.as_str(),
                        "unknown_invite" | "invite_used" | "invite_revoked" | "invite_consumed"
                    ),
                    RevokeKind::Token => {
                        matches!(reason.as_str(), "unknown_token" | "token_revoked")
                    }
                },
                _ => false,
            };
            if !eligible {
                continue;
            }
            match kind {
                RevokeKind::Invite => veto
                    .invite_revokes
                    .entry(target.clone())
                    .or_default()
                    .push(id.clone()),
                RevokeKind::Token => veto
                    .token_revokes
                    .entry(target.clone())
                    .or_default()
                    .push(id.clone()),
            }
        }
        veto
    }
}

#[derive(Default, Clone)]
struct VetoSet {
    invite_revokes: BTreeMap<String, Vec<String>>,
    token_revokes: BTreeMap<String, Vec<String>>,
}

struct Context<'a> {
    base: &'a Snapshot,
    ancestors: &'a BTreeMap<String, BTreeSet<String>>,
    veto: &'a VetoSet,
    invite_creates: BTreeSet<String>,
    token_mints: BTreeMap<String, Vec<String>>,
    allowed_admin_removal: AdminRemovalAllowance<'a>,
    /// invite id -> (poisoning attempt op id, its rejection reason). A witness-verified
    /// attempt that is already doomed (author already a member, wrong target, expired)
    /// consumes its invite regardless of record-id ordering (R3).
    invite_poison: BTreeMap<String, (String, String)>,
}

/// Result of folding one fence context's operations.
#[derive(Clone, Debug)]
pub(crate) struct Reduction {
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

enum Outcome {
    Applied,
    Ignored,
}

#[derive(Clone)]
enum Status {
    Applied,
    Ignored,
    Pending,
    Rejected(String),
}

fn resolved(status: &Status) -> bool {
    matches!(status, Status::Applied | Status::Ignored)
}

/// Structural ancestor closure; an operation missing a parent (or in a cycle) has no
/// entry and is treated conservatively by concurrency checks.
fn compute_ancestors(ops: &BTreeMap<String, &OpRecord>) -> BTreeMap<String, BTreeSet<String>> {
    let mut ancestors: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    loop {
        let mut changed = false;
        for (id, op) in ops {
            if ancestors.contains_key(id) {
                continue;
            }
            let mut acc = BTreeSet::new();
            let mut complete = true;
            for parent in &op.parents {
                if parent == id {
                    complete = false;
                    break;
                }
                match ancestors.get(parent) {
                    Some(parent_ancestors) => {
                        acc.insert(parent.clone());
                        acc.extend(parent_ancestors.iter().cloned());
                    }
                    None => {
                        if !ops.contains_key(parent) || !ancestors.contains_key(parent) {
                            complete = false;
                            break;
                        }
                    }
                }
            }
            if complete {
                ancestors.insert(id.clone(), acc);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    ancestors
}

/// Fold `ops` (all referencing one fence) over `base`.
///
/// `strict` is used when validating a fence snapshot: missing parents, cycles and any
/// rejected operation return an error. Non-strict (live) mode reports pending/rejected
/// operations and applies everything that is valid.
///
/// Revoke applicability (R2): a first pass runs without revoke vetoes. Only revokes whose
/// own ancestry resolved and which were not rejected for an ancestry/authorization reason
/// may veto a concurrent create/add/mint. Pending or rejected orphan revokes therefore
/// never retract valid state, while a concurrent applicable revoke still wins over an
/// invite, `member.add` or `token.mint`.
pub(crate) fn reduce_ops(
    base: &Snapshot,
    ops: BTreeMap<String, &OpRecord>,
    now_ms: u64,
    strict: bool,
    allowed_admin_removal: AdminRemovalAllowance<'_>,
) -> std::result::Result<Reduction, String> {
    let ancestors = compute_ancestors(&ops);
    let candidates = RevokeCandidates::collect(base, &ops, &ancestors);
    let empty = VetoSet::default();
    let (pre, pre_statuses) = reduce_once(
        base,
        &ops,
        now_ms,
        strict,
        allowed_admin_removal,
        &empty,
        &ancestors,
    )?;
    if candidates.targets.is_empty() {
        return Ok(pre);
    }
    let veto = candidates.veto_set(&pre_statuses);
    if veto.invite_revokes.is_empty() && veto.token_revokes.is_empty() {
        return Ok(pre);
    }
    let (reduction, _statuses) = reduce_once(
        base,
        &ops,
        now_ms,
        strict,
        allowed_admin_removal,
        &veto,
        &ancestors,
    )?;
    Ok(reduction)
}

#[allow(clippy::too_many_arguments)]
fn reduce_once(
    base: &Snapshot,
    ops: &BTreeMap<String, &OpRecord>,
    now_ms: u64,
    strict: bool,
    allowed_admin_removal: AdminRemovalAllowance<'_>,
    veto: &VetoSet,
    ancestors: &BTreeMap<String, BTreeSet<String>>,
) -> std::result::Result<(Reduction, BTreeMap<String, Status>), String> {
    let mut invite_creates: BTreeSet<String> = BTreeSet::new();
    let mut token_mints: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, op) in ops {
        let Ok(body) = inspect_op_body(&op.payload) else {
            continue;
        };
        match &body {
            OpBody::Invite(_) => {
                invite_creates.insert(id.clone());
            }
            OpBody::TokenMint(body) => {
                token_mints
                    .entry(body.token_id.clone())
                    .or_default()
                    .push(id.clone());
            }
            _ => {}
        }
    }
    let invite_poison = poisoned_invites(base, ops, now_ms);
    let ctx = Context {
        base,
        ancestors,
        veto,
        invite_creates,
        token_mints,
        allowed_admin_removal,
        invite_poison,
    };
    let mut work = Work {
        members: base.members.iter().cloned().collect(),
        tokens: base
            .tokens
            .iter()
            .map(|token| (token.id.clone(), token.clone()))
            .collect(),
        revocations: base
            .revocations
            .iter()
            .map(|revocation| (revocation.token_id.clone(), revocation.clone()))
            .collect(),
        invites: BTreeMap::new(),
        removals: BTreeMap::new(),
        renames: Vec::new(),
    };

    let mut statuses: BTreeMap<String, Status> = BTreeMap::new();
    let mut unresolved: BTreeSet<String> = ops.keys().cloned().collect();

    loop {
        // Propagate structural failures, pending parents and rejected parents.
        let mut changed = true;
        while changed {
            changed = false;
            let snapshot_unresolved: Vec<String> = unresolved.iter().cloned().collect();
            for id in snapshot_unresolved {
                let op = ops[&id];
                let mut pending = false;
                let mut rejected: Option<String> = None;
                for parent in &op.parents {
                    if parent == &id {
                        rejected = Some("parent_cycle".to_owned());
                        break;
                    }
                    if !ops.contains_key(parent) {
                        pending = true;
                        break;
                    }
                    match statuses.get(parent) {
                        Some(Status::Applied) | Some(Status::Ignored) => {}
                        Some(Status::Pending) => pending = true,
                        Some(Status::Rejected(reason)) => {
                            rejected = Some(format!("parent_rejected:{reason}"));
                        }
                        None => {}
                    }
                    if pending || rejected.is_some() {
                        break;
                    }
                }
                if let Some(reason) = rejected {
                    if strict {
                        return Err(reason);
                    }
                    statuses.insert(id.clone(), Status::Rejected(reason));
                    unresolved.remove(&id);
                    changed = true;
                } else if pending {
                    if strict {
                        return Err("missing_parent".to_owned());
                    }
                    statuses.insert(id.clone(), Status::Pending);
                    unresolved.remove(&id);
                    changed = true;
                }
            }
        }

        let ready: Option<String> = unresolved
            .iter()
            .find(|id| {
                ops[*id]
                    .parents
                    .iter()
                    .all(|parent| statuses.get(parent).is_some_and(resolved))
                    && !waiting_for_create(ops[*id], &statuses, &work, &ctx)
            })
            .cloned();
        let Some(id) = ready else {
            if unresolved.is_empty() {
                break;
            }
            // No ready operation remains: the rest form (or depend on) a cycle.
            if strict {
                return Err("parent_cycle".to_owned());
            }
            for id in std::mem::take(&mut unresolved) {
                statuses.insert(id, Status::Rejected("parent_cycle".to_owned()));
            }
            break;
        };

        let op = ops[&id];
        let body = match inspect_op_body(&op.payload) {
            Ok(body) => body,
            Err(error) => {
                if strict {
                    return Err(error.to_string());
                }
                statuses.insert(id.clone(), Status::Rejected(error.to_string()));
                unresolved.remove(&id);
                continue;
            }
        };
        match apply_op(op, &body, &mut work, &ctx, now_ms) {
            Ok(Outcome::Applied) => {
                statuses.insert(id.clone(), Status::Applied);
            }
            Ok(Outcome::Ignored) => {
                statuses.insert(id.clone(), Status::Ignored);
            }
            Err(reason) => {
                if strict {
                    return Err(format!("{}: {reason}", op.id));
                }
                statuses.insert(id.clone(), Status::Rejected(reason));
            }
        }
        unresolved.remove(&id);
    }

    let name = resolve_name(&base.name, &work.renames, ancestors);
    let mut applied = Vec::new();
    let mut ignored = Vec::new();
    let mut pending = Vec::new();
    let mut rejected = BTreeMap::new();
    for (id, status) in &statuses {
        match status {
            Status::Applied => applied.push(id.clone()),
            Status::Ignored => ignored.push(id.clone()),
            Status::Pending => pending.push(id.clone()),
            Status::Rejected(reason) => {
                rejected.insert(id.clone(), reason.clone());
            }
        }
    }
    let invites = work
        .invites
        .into_values()
        .map(|invite| {
            (
                invite.id.clone(),
                InviteView {
                    id: invite.id,
                    issuer: invite.issuer,
                    code_hash: invite.code_hash,
                    expires_at_ms: invite.expires_at_ms,
                    target_device_id: invite.target_device_id,
                    used_by: invite.used_by,
                    consumed_by: invite.consumed_by,
                    consumed_reason: invite.consumed_reason,
                    revoked: invite.revoked,
                },
            )
        })
        .collect();
    Ok((
        Reduction {
            name,
            members: work.members.into_iter().collect(),
            tokens: work.tokens.into_values().collect(),
            revocations: work.revocations.into_values().collect(),
            invites,
            applied,
            ignored,
            pending,
            rejected,
        },
        statuses,
    ))
}

/// Witness-verified `member.add` attempts that are doomed for reasons independent of the
/// single-use race (the author is already a member, the invite is target-bound to another
/// device, or the invite has expired) consume their invite in every arrival/order case.
/// The poisoned invite is attached at creation with the lowest-id poisoning attempt as
/// its consumer; that attempt itself still reports the concrete reason, while every other
/// add for the invite is refused as `invite_consumed`.
fn poisoned_invites(
    base: &Snapshot,
    ops: &BTreeMap<String, &OpRecord>,
    now_ms: u64,
) -> BTreeMap<String, (String, String)> {
    let mut invites: BTreeMap<String, (String, Option<String>, u64)> = BTreeMap::new();
    for (id, op) in ops {
        if inspect_op_body(&op.payload)
            .ok()
            .is_some_and(|body| matches!(body, OpBody::Invite(_)))
        {
            if let Ok(OpBody::Invite(body)) = inspect_op_body(&op.payload) {
                invites.insert(
                    id.clone(),
                    (body.code_hash, body.target_device_id, body.expires_at_ms),
                );
            }
        }
    }
    if invites.is_empty() {
        return BTreeMap::new();
    }
    let mut poison: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (id, op) in ops {
        let Ok(OpBody::MemberAdd(body)) = inspect_op_body(&op.payload) else {
            continue;
        };
        let Some((code_hash, target, expires_at_ms)) = invites.get(&body.invite_id) else {
            continue;
        };
        let invite_op = ops[&body.invite_id];
        if invite_op.group_id != op.group_id || invite_op.fence_id != op.fence_id {
            continue;
        }
        let witness_valid = base
            .admins
            .iter()
            .any(|admin| admin == &body.witness.signer)
            && verify_invite_witness(
                &body.witness,
                &op.group_id,
                &op.fence_id,
                &body.invite_id,
                code_hash,
                &op.author,
            );
        if !witness_valid {
            continue;
        }
        let reason = if base.members.iter().any(|member| member == &op.author) {
            Some("already_member")
        } else if target.as_deref().is_some_and(|target| target != op.author) {
            Some("invite_target")
        } else if *expires_at_ms <= now_ms {
            Some("invite_expired")
        } else {
            None
        };
        let Some(reason) = reason else {
            continue;
        };
        // Lowest record id is the deterministic consumer; other doomed attempts still
        // report invite_consumed once the invite is dead.
        match poison.get(&body.invite_id) {
            Some((existing, _)) if existing.as_str() < id.as_str() => {}
            _ => {
                poison.insert(body.invite_id.clone(), (id.clone(), reason.to_owned()));
            }
        }
    }
    poison
}

fn resolve_name(
    base_name: &str,
    renames: &[Rename],
    ancestors: &BTreeMap<String, BTreeSet<String>>,
) -> String {
    if renames.is_empty() {
        return base_name.to_owned();
    }
    let mut maximal: Vec<&Rename> = Vec::new();
    for candidate in renames {
        let superseded = renames.iter().any(|other| {
            other.id != candidate.id
                && ancestors
                    .get(&other.id)
                    .is_some_and(|set| set.contains(&candidate.id))
        });
        if !superseded {
            maximal.push(candidate);
        }
    }
    maximal.sort_by(|left, right| left.id.cmp(&right.id));
    maximal
        .first()
        .map(|rename| rename.name.clone())
        .unwrap_or_else(|| base_name.to_owned())
}

/// Whether `later` is a causal descendant of `earlier` (strictly after it).
fn causally_after(later: &str, earlier: &str, ctx: &Context<'_>) -> bool {
    ctx.ancestors
        .get(later)
        .is_some_and(|ancestors| ancestors.contains(earlier))
}

/// A revoke wins over a concurrent mint/add: if any admin-revoke candidate for the same
/// target is not causally after `current`, `current` must not take effect. If the revoke
/// is causally after it, the current op may apply and the later revoke removes/refuses.
fn revoke_wins(current: &str, candidates: &[String], ctx: &Context<'_>) -> bool {
    candidates
        .iter()
        .any(|revoke| !causally_after(revoke, current, ctx))
}

fn is_admin(author: &str, ctx: &Context<'_>) -> bool {
    ctx.base.admins.iter().any(|admin| admin == author)
}

fn live_invite_count(work: &Work, now_ms: u64) -> usize {
    work.invites
        .values()
        .filter(|invite| {
            invite.used_by.is_none()
                && invite.consumed_by.is_none()
                && !invite.revoked
                && invite.expires_at_ms > now_ms
        })
        .count()
}

/// A revoke waits for a concurrent create of the same target so that "revokes win over
/// concurrent adds/mints" is independent of record-id order. A create causally after the
/// revoke is not waited for (the revoke then rejects, and the create must be fresh).
fn waiting_for_create(
    op: &OpRecord,
    statuses: &BTreeMap<String, Status>,
    work: &Work,
    ctx: &Context<'_>,
) -> bool {
    let Ok(body) = inspect_op_body(&op.payload) else {
        return false;
    };
    match body {
        OpBody::InviteRevoke(body) => {
            let target = &body.invite_id;
            if work.invites.contains_key(target) || statuses.contains_key(target) {
                return false;
            }
            if !ctx.invite_creates.contains(target) {
                return false;
            }
            if ctx
                .ancestors
                .get(target)
                .is_some_and(|ancestors| ancestors.contains(&op.id))
            {
                return false;
            }
            true
        }
        OpBody::TokenRevoke(body) => {
            if work.tokens.contains_key(&body.token_id) {
                return false;
            }
            let Some(candidates) = ctx.token_mints.get(&body.token_id) else {
                return false;
            };
            candidates.iter().any(|mint| {
                !statuses.contains_key(mint)
                    && !ctx
                        .ancestors
                        .get(mint)
                        .is_some_and(|ancestors| ancestors.contains(&op.id))
            })
        }
        _ => false,
    }
}

fn tombstone_scoped(work: &mut Work, device: &str) {
    let ids: Vec<String> = work
        .tokens
        .values()
        .filter(|token| token.device_ids.iter().any(|scoped| scoped == device))
        .map(|token| token.id.clone())
        .collect();
    for id in ids {
        if let Some(token) = work.tokens.remove(&id) {
            work.revocations.insert(
                id.clone(),
                TokenRevocation {
                    token_id: id,
                    token_hash: token.token_hash,
                    expires_at_ms: token.expires_at_ms,
                },
            );
        }
    }
}

fn apply_op(
    op: &OpRecord,
    body: &OpBody,
    work: &mut Work,
    ctx: &Context<'_>,
    now_ms: u64,
) -> std::result::Result<Outcome, String> {
    let author = op.author.as_str();
    match body {
        OpBody::Invite(body) => {
            if !is_admin(author, ctx) {
                return Err("admin_required".to_owned());
            }
            if !is_id(&body.code_hash) {
                return Err("invalid_invite".to_owned());
            }
            if let Some(target) = &body.target_device_id {
                if !is_id(target) {
                    return Err("invalid_invite".to_owned());
                }
            }
            if body.expires_at_ms <= now_ms {
                return Err("invite_expired".to_owned());
            }
            let Some(limit) = now_ms.checked_add(ctx.base.policy.invite_ttl_ms) else {
                return Err("invalid_invite".to_owned());
            };
            if body.expires_at_ms > limit {
                return Err("invite_ttl".to_owned());
            }
            if live_invite_count(work, now_ms) >= MAX_LIVE_INVITES {
                return Err("cap_exceeded".to_owned());
            }
            if let Some(candidates) = ctx.veto.invite_revokes.get(&op.id) {
                if revoke_wins(&op.id, candidates, ctx) {
                    return Err("invite_revoked".to_owned());
                }
            }
            let (consumed_by, consumed_reason) = match ctx.invite_poison.get(&op.id) {
                Some((consumer, reason)) => (Some(consumer.clone()), Some(reason.clone())),
                None => (None, None),
            };
            work.invites.insert(
                op.id.clone(),
                InviteState {
                    id: op.id.clone(),
                    issuer: op.author.clone(),
                    code_hash: body.code_hash.clone(),
                    expires_at_ms: body.expires_at_ms,
                    target_device_id: body.target_device_id.clone(),
                    used_by: None,
                    consumed_by,
                    consumed_reason,
                    revoked: false,
                    ancestors: ctx.ancestors.get(&op.id).cloned().unwrap_or_default(),
                },
            );
            Ok(Outcome::Applied)
        }
        OpBody::InviteRevoke(body) => {
            if !is_admin(author, ctx) {
                return Err("admin_required".to_owned());
            }
            if !is_id(&body.invite_id) {
                return Err("invalid_invite".to_owned());
            }
            let Some(invite) = work.invites.get_mut(&body.invite_id) else {
                return Err("unknown_invite".to_owned());
            };
            if invite.used_by.is_some() {
                return Err("invite_used".to_owned());
            }
            if invite.revoked {
                return Err("invite_revoked".to_owned());
            }
            // A consumed-but-unused invite is already dead; marking it revoked keeps an
            // explicit revoke idempotent and visible.
            invite.revoked = true;
            Ok(Outcome::Applied)
        }
        OpBody::MemberAdd(body) => {
            // Unknown, used or already-dead invites cannot verify a witness binding.
            let (code_hash, expires_at_ms, target_device_id, invite_ancestors) = {
                let Some(invite) = work.invites.get(&body.invite_id) else {
                    return Err("unknown_invite".to_owned());
                };
                if invite.used_by.is_some() {
                    // Replay of the winning add, or a loser of the single-use race:
                    // ignored, as the approved single-use rule specifies.
                    return Ok(Outcome::Ignored);
                }
                if invite.revoked {
                    return Err("invite_revoked".to_owned());
                }
                if let Some(consumer) = &invite.consumed_by {
                    if consumer != &op.id {
                        return Err("invite_consumed".to_owned());
                    }
                    // The poisoning attempt itself runs the normal checks below and
                    // records its concrete rejection reason; it can never succeed because
                    // the poison condition is independent of operation ordering.
                }
                (
                    invite.code_hash.clone(),
                    invite.expires_at_ms,
                    invite.target_device_id.clone(),
                    invite.ancestors.clone(),
                )
            };
            // The witness is the code-matching proof: a current admin attests that it
            // verified the presented one-time code against the replicated hash, bound to
            // this invite, fence and joining device. No raw code is replicated.
            let witness_valid = is_admin(&body.witness.signer, ctx)
                && verify_invite_witness(
                    &body.witness,
                    &op.group_id,
                    &op.fence_id,
                    &body.invite_id,
                    &code_hash,
                    &op.author,
                );
            if !witness_valid {
                return Err("invalid_witness".to_owned());
            }
            // From here on the code was matched. Every rejection consumes the invite so a
            // rejected attempt can never leave it live for a fresh key to redeem (R3).
            let reject =
                |work: &mut Work, reason: &'static str| -> std::result::Result<Outcome, String> {
                    if let Some(invite) = work.invites.get_mut(&body.invite_id) {
                        invite.consumed_by = Some(op.id.clone());
                        invite.consumed_reason = Some(reason.to_owned());
                    }
                    Err(reason.to_owned())
                };
            // The invite is the sole parent: every valid `member.add` for one invite
            // becomes ready together, so ascending record_id is the lowest-id winner.
            if op.parents.as_slice() != [body.invite_id.as_str()] {
                return reject(work, "invalid_parent");
            }
            if let Some(candidates) = ctx.veto.invite_revokes.get(&body.invite_id) {
                if revoke_wins(&op.id, candidates, ctx) {
                    return reject(work, "invite_revoked");
                }
            }
            if expires_at_ms <= now_ms {
                return reject(work, "invite_expired");
            }
            if let Some(target) = &target_device_id {
                if target != author {
                    return reject(work, "invite_target");
                }
            }
            if work.members.contains(author) {
                return reject(work, "already_member");
            }
            if let Some(removal) = work.removals.get(author) {
                if !invite_ancestors.contains(removal) {
                    return reject(work, "stale_invite");
                }
            }
            if work.members.len() >= MAX_MEMBERS {
                return reject(work, "cap_exceeded");
            }
            work.members.insert(author.to_owned());
            if let Some(invite) = work.invites.get_mut(&body.invite_id) {
                invite.used_by = Some(op.id.clone());
            }
            Ok(Outcome::Applied)
        }
        OpBody::MemberRemove(body) => {
            if !is_admin(author, ctx) {
                return Err("admin_required".to_owned());
            }
            if !is_id(&body.device_id) {
                return Err("invalid_device".to_owned());
            }
            if ctx.base.admins.iter().any(|admin| admin == &body.device_id)
                && ctx.allowed_admin_removal.member_remove != Some(body.device_id.as_str())
            {
                return Err("admin_removal_requires_fence".to_owned());
            }
            if !work.members.contains(&body.device_id) {
                return Err("not_member".to_owned());
            }
            work.members.remove(&body.device_id);
            tombstone_scoped(work, &body.device_id);
            work.removals.insert(body.device_id.clone(), op.id.clone());
            Ok(Outcome::Applied)
        }
        OpBody::Leave(_) => {
            if ctx.base.admins.iter().any(|admin| admin == author)
                && ctx.allowed_admin_removal.leave != Some(author)
            {
                return Err("admin_leave_requires_fence".to_owned());
            }
            if !work.members.contains(author) {
                return Err("not_member".to_owned());
            }
            work.members.remove(author);
            tombstone_scoped(work, author);
            work.removals.insert(author.to_owned(), op.id.clone());
            Ok(Outcome::Applied)
        }
        OpBody::TokenMint(body) => {
            if !is_admin(author, ctx) {
                return Err("admin_required".to_owned());
            }
            validate_token_mint_body(body).map_err(|error| error.to_string())?;
            for device in &body.device_ids {
                if !work.members.contains(device) {
                    return Err("token_scope_not_member".to_owned());
                }
            }
            if let Some(expiry) = body.expires_at_ms {
                if expiry <= now_ms {
                    return Err("invalid_token_expiry".to_owned());
                }
                let Some(limit) = now_ms.checked_add(MAX_TOKEN_LIFETIME_MS) else {
                    return Err("invalid_token_expiry".to_owned());
                };
                if expiry > limit {
                    return Err("invalid_token_expiry".to_owned());
                }
            }
            if work.tokens.contains_key(&body.token_id)
                || work
                    .tokens
                    .values()
                    .any(|token| token.token_hash == body.token_hash)
            {
                return Err("duplicate_token".to_owned());
            }
            // Monotonic revocation (R5): an unexpired/never-expiring tombstone for the
            // same id or hash refuses a re-mint, so an old bearer can never be revived.
            if work.revocations.contains_key(&body.token_id)
                || work
                    .revocations
                    .values()
                    .any(|revocation| revocation.token_hash == body.token_hash)
            {
                return Err("token_revoked".to_owned());
            }
            if let Some(candidates) = ctx.veto.token_revokes.get(&body.token_id) {
                if revoke_wins(&op.id, candidates, ctx) {
                    return Err("token_revoked".to_owned());
                }
            }
            if work.tokens.len().saturating_add(work.revocations.len()) >= MAX_TOKENS {
                return Err("cap_exceeded".to_owned());
            }
            work.tokens.insert(
                body.token_id.clone(),
                TokenRecord {
                    id: body.token_id.clone(),
                    name: normalize_token_name(&body.name)
                        .ok_or_else(|| "invalid_token_name".to_owned())?,
                    token_hash: body.token_hash.clone(),
                    device_ids: body.device_ids.clone(),
                    tools: body.tools.clone(),
                    allow_destructive: body.allow_destructive,
                    expires_at_ms: body.expires_at_ms,
                    issuer: op.author.clone(),
                    epoch: ctx.base.epoch,
                },
            );
            Ok(Outcome::Applied)
        }
        OpBody::TokenRevoke(body) => {
            if !is_admin(author, ctx) {
                return Err("admin_required".to_owned());
            }
            if !is_id(&body.token_id) {
                return Err("invalid_token".to_owned());
            }
            let Some(token) = work.tokens.remove(&body.token_id) else {
                return Err("unknown_token".to_owned());
            };
            work.revocations.insert(
                body.token_id.clone(),
                TokenRevocation {
                    token_id: body.token_id.clone(),
                    token_hash: token.token_hash,
                    expires_at_ms: token.expires_at_ms,
                },
            );
            Ok(Outcome::Applied)
        }
        OpBody::Rename(body) => {
            if !is_admin(author, ctx) {
                return Err("admin_required".to_owned());
            }
            let Some(name) = normalize_group_name(&body.name) else {
                return Err("invalid_group_name".to_owned());
            };
            work.renames.push(Rename {
                id: op.id.clone(),
                name,
            });
            Ok(Outcome::Applied)
        }
        // Unknown future kinds are retained/ignored (design §6.1), never applied.
        OpBody::Unknown => Ok(Outcome::Ignored),
    }
}
