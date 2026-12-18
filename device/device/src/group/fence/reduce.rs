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
    inspect_op_body, invite_code_hash, is_invite_code, normalize_group_name, normalize_token_name,
    validate_token_mint_body, InviteView, OpBody, OpRecord, Snapshot, TokenRecord, TokenRevocation,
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

struct Context<'a> {
    base: &'a Snapshot,
    ancestors: &'a BTreeMap<String, BTreeSet<String>>,
    invite_revokes: BTreeMap<String, Vec<String>>,
    token_revokes: BTreeMap<String, Vec<String>>,
    invite_creates: BTreeSet<String>,
    token_mints: BTreeMap<String, Vec<String>>,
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
pub(crate) fn reduce_ops(
    base: &Snapshot,
    ops: BTreeMap<String, &OpRecord>,
    now_ms: u64,
    strict: bool,
) -> std::result::Result<Reduction, String> {
    let ancestors = compute_ancestors(&ops);
    let mut invite_revokes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut token_revokes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut invite_creates: BTreeSet<String> = BTreeSet::new();
    let mut token_mints: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (id, op) in &ops {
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
        if !base.admins.iter().any(|admin| admin == &op.author) {
            continue;
        }
        match body {
            OpBody::InviteRevoke(body) => {
                invite_revokes
                    .entry(body.invite_id)
                    .or_default()
                    .push(id.clone());
            }
            OpBody::TokenRevoke(body) => {
                token_revokes
                    .entry(body.token_id)
                    .or_default()
                    .push(id.clone());
            }
            _ => {}
        }
    }
    let ctx = Context {
        base,
        ancestors: &ancestors,
        invite_revokes,
        token_revokes,
        invite_creates,
        token_mints,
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

    let name = resolve_name(&base.name, &work.renames, &ancestors);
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
                    revoked: invite.revoked,
                },
            )
        })
        .collect();
    Ok(Reduction {
        name,
        members: work.members.into_iter().collect(),
        tokens: work.tokens.into_values().collect(),
        revocations: work.revocations.into_values().collect(),
        invites,
        applied,
        ignored,
        pending,
        rejected,
    })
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
            invite.used_by.is_none() && !invite.revoked && invite.expires_at_ms > now_ms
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
            if let Some(candidates) = ctx.invite_revokes.get(&op.id) {
                if revoke_wins(&op.id, candidates, ctx) {
                    return Err("invite_revoked".to_owned());
                }
            }
            work.invites.insert(
                op.id.clone(),
                InviteState {
                    id: op.id.clone(),
                    issuer: op.author.clone(),
                    code_hash: body.code_hash.clone(),
                    expires_at_ms: body.expires_at_ms,
                    target_device_id: body.target_device_id.clone(),
                    used_by: None,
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
            invite.revoked = true;
            Ok(Outcome::Applied)
        }
        OpBody::MemberAdd(body) => {
            if !is_id(&body.invite_id) {
                return Err("invalid_invite".to_owned());
            }
            // The invite is the sole parent: every valid `member.add` for one invite
            // becomes ready together, so ascending record_id is the lowest-id winner.
            if op.parents.as_slice() != [body.invite_id.as_str()] {
                return Err("invalid_parent".to_owned());
            }
            let Some(invite) = work.invites.get(&body.invite_id) else {
                return Err("unknown_invite".to_owned());
            };
            if invite.used_by.is_some() {
                return Ok(Outcome::Ignored);
            }
            if invite.revoked {
                return Err("invite_revoked".to_owned());
            }
            if invite.expires_at_ms <= now_ms {
                return Err("invite_expired".to_owned());
            }
            if let Some(target) = &invite.target_device_id {
                if target != author {
                    return Err("invite_target".to_owned());
                }
            }
            if work.members.contains(author) {
                return Err("already_member".to_owned());
            }
            if !is_invite_code(&body.code) {
                return Err("invalid_code".to_owned());
            }
            if invite.code_hash != invite_code_hash(&body.code) {
                return Err("invalid_code".to_owned());
            }
            if let Some(removal) = work.removals.get(author) {
                if !invite.ancestors.contains(removal) {
                    return Err("stale_invite".to_owned());
                }
            }
            if let Some(candidates) = ctx.invite_revokes.get(&body.invite_id) {
                if revoke_wins(&op.id, candidates, ctx) {
                    return Err("invite_revoked".to_owned());
                }
            }
            if work.members.len() >= MAX_MEMBERS {
                return Err("cap_exceeded".to_owned());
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
            if ctx.base.admins.iter().any(|admin| admin == &body.device_id) {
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
            if ctx.base.admins.iter().any(|admin| admin == author) {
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
                || work.revocations.contains_key(&body.token_id)
                || work
                    .tokens
                    .values()
                    .any(|token| token.token_hash == body.token_hash)
                || work
                    .revocations
                    .values()
                    .any(|revocation| revocation.token_hash == body.token_hash)
            {
                return Err("duplicate_token".to_owned());
            }
            if let Some(candidates) = ctx.token_revokes.get(&body.token_id) {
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
    }
}
