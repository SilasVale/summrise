//! The hostless node: one member machine's replica, membership actions, peer exchange and page
//! read model.
//!
//! Authority is the slice-1 [`Ledger`]: every record enters through `Ledger::insert_fence` /
//! `insert_op` and every decision is recomputed by `Ledger::resolve` / `Ledger::live` (plus the
//! [`super::fencebuild`] candidate inspection for co-signing). This module owns transport,
//! persistence, rate limits and the page contract; it never invents a quorum, invite or epoch rule.
//!
//! Concurrency: one `action` mutex serializes local user actions across their network round trips
//! (so two clicks cannot create two invites/proposals from the same head); one `inner` mutex guards
//! the in-memory ledger/node documents for short, non-network critical sections. Inbound mesh ops
//! only take `inner` (and never call out synchronously), so a peer cannot deadlock a local action.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::group::fence::{
    FenceKind, FenceReason, FenceRecord, GroupPolicy, HostlessStore, InviteView, Ledger, Live,
    OpRecord, Snapshot,
};

use super::client::Transport;
use super::fencebuild::{self, CandidateState, FenceChange};
use super::protocol::{
    self, build_invite_token, build_invite_uri, decode_blob, encode_blob, frame_meta, is_hex_id,
    parse_join_fields, parse_request, InviteHints, PeerHint, OP_AUDIT_READ, OP_DECLINE,
    OP_JOIN_FETCH, OP_JOIN_SUBMIT, OP_JOIN_WITNESS, OP_MCP_CALL, OP_PING, OP_PROPOSE, OP_PUSH,
    OP_SYNC, OP_WITHDRAW, PRESENCE_WINDOW_MS, PROPOSAL_TTL_MS, PUSH_BUDGET_MS,
    RATE_DECLINE_PER_MIN, RATE_JOIN_FETCH_PER_INVITE_PER_MIN, RATE_JOIN_FETCH_PER_MIN,
    RATE_JOIN_SUBMIT_PER_MIN, RATE_PING_PER_MIN, RATE_PROPOSE_PER_MIN, RATE_PUSH_PER_MIN,
    RATE_SYNC_PER_MIN, RATE_WITHDRAW_PER_MIN, SYNC_PAGE_MAX_WAIT_MS,
};
use super::store::{
    LocalInvite, NodeDocument, NodeStore, PendingRecovery, PresenceDocument, ProposalMeta,
    RecoveryRecord,
};
use super::{audit_hook, installed, mcp_hook, HostlessError};

/// One peer result of a bounded sync/presence round.
#[derive(Clone, Debug)]
pub struct PeerOutcome {
    pub peer: String,
    pub reachable: bool,
    pub error: Option<String>,
    pub ms: u64,
}

/// Read-only canonical state for slice 3's target checks and direct-MCP hooks. Cloned fields only;
/// holding this view never blocks the node.
#[derive(Clone, Debug)]
pub struct CanonicalView {
    pub this_device_id: String,
    pub group_id: String,
    pub genesis_id: String,
    pub fence_id: String,
    pub generation: u64,
    pub epoch: u64,
    pub snapshot: Snapshot,
    pub chain: Vec<String>,
    #[allow(dead_code)]
    // read-model field consumed by hostless tests; slice 3's direct view does not read it
    pub invites: BTreeMap<String, InviteView>,
    pub applied_ops: Vec<String>,
    #[allow(dead_code)]
    // read-model field consumed by hostless tests; slice 3's direct view does not read it
    pub pending_ops: Vec<String>,
    pub rejected_ops: BTreeMap<String, String>,
    pub admin_conflict: bool,
}

/// A clock source (production: wall clock; tests may advance it deterministically).
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

struct RateLimiter {
    windows: BTreeMap<(String, &'static str), (u64, u32)>,
}

impl RateLimiter {
    fn new() -> Self {
        Self {
            windows: BTreeMap::new(),
        }
    }

    fn check(
        &mut self,
        now_ms: u64,
        peer: &str,
        bucket: &'static str,
        limit: u32,
    ) -> Result<(), HostlessError> {
        if self.windows.len() > 1024 {
            self.windows
                .retain(|(_, _), (start, _)| now_ms.saturating_sub(*start) < 60_000);
        }
        let entry = self
            .windows
            .entry((peer.to_owned(), bucket))
            .or_insert((now_ms, 0));
        if now_ms.saturating_sub(entry.0) >= 60_000 {
            *entry = (now_ms, 0);
        }
        if entry.1 >= limit {
            let retry = 60_000u64
                .saturating_sub(now_ms.saturating_sub(entry.0))
                .max(1_000);
            return Err(HostlessError::new(
                "rate_limited",
                "too many requests from this peer; retry after the indicated wait",
            )
            .with_retry_after_ms(retry));
        }
        entry.1 = entry.1.saturating_add(1);
        Ok(())
    }
}

struct Inner {
    ledger: Option<Ledger>,
    node: NodeDocument,
    presence: PresenceDocument,
    rates: RateLimiter,
    last_synced_ms: u64,
    syncing: bool,
    /// Read-only sync proof nonces already spent (nonce -> expiry ms), bounded.
    sync_nonces: BTreeMap<String, u64>,
}

/// One member's hostless group node.
pub struct HostlessNode {
    data_path: PathBuf,
    device_id: String,
    signing_key: SigningKey,
    store: HostlessStore,
    node_store: NodeStore,
    transport: Arc<dyn Transport>,
    port: u16,
    clock: Clock,
    inner: tokio::sync::Mutex<Inner>,
    action: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for HostlessNode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HostlessNode")
            .field("device_id", &self.device_id)
            .field("data", &self.data_path)
            .finish_non_exhaustive()
    }
}

impl HostlessNode {
    /// Open (or initialise) one device's hostless node from `<data>/group-hostless/v1/`.
    ///
    /// A corrupt/foreign/oversized store, or a ledger that cannot resolve, is a closed error: the
    /// caller must not fall back to a fresh not-joined state.
    pub fn new(
        data: &Path,
        signing_key: SigningKey,
        transport: Arc<dyn Transport>,
        port: u16,
    ) -> Result<Self, HostlessError> {
        Self::new_with_clock(
            data,
            signing_key,
            transport,
            port,
            Arc::new(protocol::now_ms),
        )
    }

    /// [`HostlessNode::new`] with an explicit clock (tests).
    pub fn new_with_clock(
        data: &Path,
        signing_key: SigningKey,
        transport: Arc<dyn Transport>,
        port: u16,
        clock: Clock,
    ) -> Result<Self, HostlessError> {
        let store = HostlessStore::new(data);
        let node_store = NodeStore::new(data);
        let ledger = store.load()?;
        if let Some(ledger) = &ledger {
            // Fail closed on a record set the core cannot resolve; never reset to not-joined.
            ledger.resolve()?;
        }
        let mut node = node_store.load_node()?;
        if node.self_name.is_none() {
            node.self_name = local_device_name();
        }
        let presence = node_store.load_presence()?;
        let device_id = fencebuild::device_id_of(&signing_key);
        transport.seed_hints(&node.hints);
        Ok(Self {
            data_path: data.to_path_buf(),
            device_id,
            signing_key,
            store,
            node_store,
            transport,
            port,
            clock,
            inner: tokio::sync::Mutex::new(Inner {
                ledger,
                node,
                presence,
                rates: RateLimiter::new(),
                last_synced_ms: 0,
                syncing: false,
                sync_nonces: BTreeMap::new(),
            }),
            action: tokio::sync::Mutex::new(()),
        })
    }

    /// The data directory this node roots its state in.
    pub fn data_dir(&self) -> &Path {
        &self.data_path
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    // ── Persistence helpers ────────────────────────────────────────────────────────────────

    fn persist_ledger_and_node(
        &self,
        ledger: &Ledger,
        node: &NodeDocument,
    ) -> Result<(), HostlessError> {
        self.store.save(ledger)?;
        self.node_store.save_node(node)?;
        Ok(())
    }

    async fn check_rate(
        &self,
        peer: &str,
        bucket: &'static str,
        limit: u32,
    ) -> Result<(), HostlessError> {
        let now = self.now();
        let mut guard = self.inner.lock().await;
        guard.rates.check(now, peer, bucket, limit)
    }

    // ── Read-only canonical view (slice 3) ─────────────────────────────────────────────────

    /// The canonical state for target checks and hooks, or `None` when this machine has no group.
    pub async fn canonical_view(&self) -> Option<CanonicalView> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let ledger = guard.ledger.as_ref()?;
        let resolved = ledger.resolve().ok()?;
        let live = ledger.live(now).ok()?;
        Some(CanonicalView {
            this_device_id: self.device_id.clone(),
            group_id: ledger.group_id().to_owned(),
            genesis_id: ledger.genesis_id().to_owned(),
            fence_id: live.head.id.clone(),
            generation: live.head.generation,
            epoch: live.snapshot.epoch,
            snapshot: live.snapshot.clone(),
            chain: resolved.chain,
            invites: live.invites,
            applied_ops: live.applied_ops,
            pending_ops: live.pending_ops,
            rejected_ops: live.rejected_ops,
            admin_conflict: !resolved.consumed_ops.is_empty(),
        })
    }

    /// Whether `device_id` is in the canonical member set.
    pub async fn is_member(&self, device_id: &str) -> bool {
        self.canonical_view().await.is_some_and(|view| {
            view.snapshot
                .members
                .iter()
                .any(|member| member == device_id)
        })
    }

    /// Merge epoch-proof fence copies into the ledger (slice 3 caller proof). Returns the canonical
    /// view when the proof advanced/confirmed the canonical chain or was already merged; refuses
    /// with `stale_epoch`/`invalid_epoch_proof` otherwise.
    pub async fn merge_epoch_proof(
        &self,
        copies: Vec<FenceRecord>,
    ) -> Result<CanonicalView, HostlessError> {
        let _action = self.action.lock().await;
        if copies.is_empty() {
            return self.canonical_view().await.ok_or_else(|| {
                HostlessError::new("not_joined", "this machine has no group state")
            });
        }
        let before = self
            .canonical_view()
            .await
            .ok_or_else(|| HostlessError::new("not_joined", "this machine has no group state"))?;
        let proof_ids: Vec<String> = copies.iter().map(|fence| fence.id.clone()).collect();
        let _ = self.merge_records(copies, Vec::new()).await?;
        let after = self
            .canonical_view()
            .await
            .ok_or_else(|| HostlessError::new("not_joined", "this machine has no group state"))?;
        if after.fence_id != before.fence_id
            || proof_ids.iter().any(|id| after.chain.contains(id))
            || proof_ids.iter().all(|id| before.chain.contains(id))
        {
            Ok(after)
        } else {
            Err(HostlessError::new(
                "stale_epoch",
                "the epoch proof does not extend this machine's canonical fence chain",
            ))
        }
    }

    /// Dial one raw hostless payload to `peer` on this node's transport (slice 3 caller side).
    pub async fn call_peer_raw(
        &self,
        peer: &str,
        payload: Value,
        budget_ms: u64,
    ) -> Result<Value, HostlessError> {
        if !super::client::payload_fits_frame(&payload) {
            return Err(HostlessError::new(
                "payload_too_large",
                "the request is larger than the 1 MiB mesh frame limit",
            ));
        }
        let op = payload
            .get(protocol::HOSTLESS_KEY)
            .and_then(|value| value.get("op"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let params = payload
            .get(protocol::HOSTLESS_KEY)
            .and_then(|value| value.get("params"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        self.transport.call(peer, &op, params, budget_ms).await
    }

    /// Open one long-lived raw hostless stream to `peer`: the caller side of `observe.follow`.
    /// Answers the open mesh channel; frames (or a pre-open `Kind::Res` refusal) are read from it.
    pub async fn open_stream_raw(
        &self,
        peer: &str,
        payload: Value,
        budget_ms: u64,
    ) -> Result<summrise_mesh::Channel, HostlessError> {
        if !super::client::payload_fits_frame(&payload) {
            return Err(HostlessError::new(
                "payload_too_large",
                "the request is larger than the 1 MiB mesh frame limit",
            ));
        }
        let op = payload
            .get(protocol::HOSTLESS_KEY)
            .and_then(|value| value.get("op"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let params = payload
            .get(protocol::HOSTLESS_KEY)
            .and_then(|value| value.get("params"))
            .cloned()
            .unwrap_or_else(|| json!({}));
        self.transport
            .open_stream(peer, &op, params, budget_ms)
            .await
    }

    // ── Read model: status / fleet / epoch / invites / tokens / proposals / recovery ───────

    fn mcp_view(&self) -> Value {
        json!({
            "local": format!("http://127.0.0.1:{}/mcp", self.port),
            "group": format!("http://127.0.0.1:{}/mcp/all", self.port),
        })
    }

    fn anchor_view(&self, pubkey: &str) -> Value {
        json!({
            "configured": true,
            "pubkey": pubkey,
            "fingerprint": anchor_fingerprint(pubkey),
        })
    }

    fn policy_view(policy: &GroupPolicy) -> Value {
        json!({
            "member_page_destructive": policy.allow_member_destructive,
            "invite_ttl_s": policy.invite_ttl_ms / 1000,
            "page_grant_ttl_s": 300,
            "max_members": crate::group::fence::MAX_MEMBERS,
            "max_invites": crate::group::fence::MAX_LIVE_INVITES,
            "max_tokens": crate::group::fence::MAX_TOKENS,
        })
    }

    fn member_name(node: &NodeDocument, device: &str) -> Option<String> {
        node.names.get(device).cloned().or_else(|| {
            node.hints
                .iter()
                .find(|hint| hint.id == device)
                .and_then(|hint| hint.name.clone())
        })
    }

    fn live_presence(
        &self,
        guard: &Inner,
        peer: &str,
        now: u64,
    ) -> (bool, Option<u64>, Option<String>) {
        if peer == self.device_id {
            return (true, Some(now), None);
        }
        match guard.presence.peers.get(peer) {
            None => (false, None, None),
            Some(obs) => {
                let online = obs.last_ok
                    && obs.last_seen_ms != 0
                    && now.saturating_sub(obs.last_seen_ms) <= PRESENCE_WINDOW_MS;
                let error = if online {
                    None
                } else {
                    obs.last_error.clone().or_else(|| {
                        if obs.last_attempt_ms != 0 {
                            Some("unreachable".to_owned())
                        } else {
                            None
                        }
                    })
                };
                (
                    online,
                    (obs.last_seen_ms != 0).then_some(obs.last_seen_ms),
                    error,
                )
            }
        }
    }

    /// `GET /api/group/status` in hostless mode (the local canonical read model).
    pub async fn status(&self) -> Result<Value, HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Ok(json!({
                "joined": false,
                "removed": false,
                "left": false,
                "this_device_id": self.device_id,
                "legacy": {
                    "host_config_present": self.legacy_host_config_present(),
                    "host_authority": "retired",
                },
                "mcp": self.mcp_view(),
                "updated_at_ms": now,
            }));
        };
        let live = ledger.live(now)?;
        let resolved = ledger.resolve()?;
        let joined = live
            .snapshot
            .members
            .iter()
            .any(|member| member == &self.device_id);
        let is_admin = live
            .snapshot
            .admins
            .iter()
            .any(|admin| admin == &self.device_id);
        let left = guard.node.left_ms.is_some() && !joined;
        let removed = !joined && !left;
        let total_peers = live
            .snapshot
            .members
            .iter()
            .filter(|member| *member != &self.device_id)
            .count();
        let reachable_peers = live
            .snapshot
            .members
            .iter()
            .filter(|member| *member != &self.device_id)
            .filter(|member| self.live_presence(&guard, member, now).0)
            .count();
        let admin_conflict = !resolved.consumed_ops.is_empty();
        let proposals = self.build_proposals(&guard, ledger, &live, &resolved, now);
        let pending_proposal_count = proposals
            .iter()
            .filter(|row| row.get("state").and_then(Value::as_str) != Some("applied"))
            .count();
        let sync_state = if admin_conflict {
            "stale"
        } else if guard.syncing {
            "syncing"
        } else if total_peers == 0 {
            "fresh"
        } else if reachable_peers == 0 {
            "waiting_for_peers"
        } else if guard.last_synced_ms != 0
            && now.saturating_sub(guard.last_synced_ms) <= protocol::STALE_WINDOW_MS
        {
            "fresh"
        } else {
            "stale"
        };
        let conflict = if admin_conflict {
            Some(self.admin_conflict_view(&guard, ledger, &live, &resolved, now))
        } else {
            None
        };
        let recovery = self.recovery_view(&guard, ledger, &live, &resolved, now);
        let pending_acceptance = self.pending_acceptance(&proposals, &guard.node, now);
        let members: Vec<Value> = live
            .snapshot
            .members
            .iter()
            .map(|member| {
                json!({
                    "id": member,
                    "name": Self::member_name(&guard.node, member),
                    "role": if live.snapshot.admins.contains(member) { "admin" } else { "member" },
                    "is_self": member == &self.device_id,
                })
            })
            .collect();
        let live_invites = live
            .invites
            .values()
            .filter(|invite| {
                !invite.revoked && invite.used_by.is_none() && invite.expires_at_ms > now
            })
            .count();
        let mut base = json!({
            "joined": joined,
            "removed": removed,
            "left": left,
            "this_device_id": self.device_id,
            "fence_id": live.head.id,
            "generation": live.head.generation,
            "admins": live.snapshot.admins,
            "policy": Self::policy_view(&live.snapshot.policy),
            "token_epoch": live.snapshot.epoch,
            "members": members,
            "sync": {
                "state": sync_state,
                "last_merged_fence": live.head.id,
                "last_synced_ms": guard.last_synced_ms,
                "reachable_peers": reachable_peers,
                "total_peers": total_peers,
                "pending_proposals": pending_proposal_count,
                "pending_ops": live.pending_ops.len(),
                "admin_conflict": conflict,
            },
            "invite_reissue_required": guard.node.invite_reissue_required,
            "invites": {
                "live": live_invites,
                "cap": crate::group::fence::MAX_LIVE_INVITES,
                "cleared_at_ms": guard.node.cleared_at_ms,
                "cleared_by_fence_id": guard.node.cleared_by_fence_id,
                "cleared_reason": guard.node.cleared_reason,
            },
            "anchor": self.anchor_view(&live.snapshot.anchor_pubkey),
            "recovery": recovery,
            "pending_acceptance": pending_acceptance,
            "migration": guard.node.migration,
            "legacy": null,
            "mcp": self.mcp_view(),
            "updated_at_ms": now,
        });
        if joined {
            base["group"] = json!({ "id": ledger.group_id(), "name": live.snapshot.name });
            base["role"] = json!(if is_admin { "admin" } else { "member" });
        } else {
            base["group"] = json!({ "id": ledger.group_id(), "name": live.snapshot.name });
            base["removed_at_ms"] = guard.node.removed_ms.or(guard.node.left_ms).into();
        }
        Ok(base)
    }

    fn legacy_host_config_present(&self) -> bool {
        self.data_path.join("group-client.json").is_file()
            || self.data_path.join("group.json").is_file()
            || self.data_path.join("control/group.json").is_file()
    }

    fn admin_conflict_view(
        &self,
        guard: &Inner,
        ledger: &Ledger,
        live: &Live,
        resolved: &crate::group::fence::Resolved,
        now: u64,
    ) -> Value {
        let base = &live.head;
        let next_generation = base.generation.saturating_add(1);
        let mut candidates: Vec<Value> = Vec::new();
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for fence in ledger.fences() {
            if fence.generation == next_generation
                && fence.prev_fence.as_deref() == Some(base.id.as_str())
                && ids.insert(fence.id.clone())
            {
                let merged = ledger
                    .fences()
                    .into_iter()
                    .filter(|copy| copy.id == fence.id)
                    .fold(fence.clone(), |acc, copy| {
                        fencebuild::union_fence_copies(&acc, &copy)
                    });
                let reason = match merged.reason {
                    FenceReason::AdminAdd => "admin_add",
                    FenceReason::AdminRemove => "admin_remove",
                    FenceReason::AdminLeave => "admin_leave",
                    FenceReason::Policy => "policy",
                    FenceReason::EpochBump => "epoch_bump",
                    FenceReason::Compact => "compact",
                    FenceReason::Recovery => "recovery",
                    FenceReason::Genesis => "genesis",
                };
                let target = target_device(&merged, &live.snapshot);
                candidates.push(json!({
                    "record_id": merged.id,
                    "reason": reason,
                    "target_device_id": target,
                    "eligible_signers": fencebuild::eligible_signers(ledger, &merged),
                    "observed_ms": guard.presence.peers.get(&merged.id).map(|obs| obs.last_seen_ms).unwrap_or(now),
                }));
            }
        }
        let _ = resolved;
        json!({
            "generation": next_generation,
            "base_fence_id": base.id,
            "observed_ms": now,
            "resolution": "anchor_recovery",
            "candidates": candidates,
        })
    }

    /// `GET /api/group/fleet`: canonical members + this machine's own presence observations.
    pub async fn fleet(&self) -> Result<Value, HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live
            .snapshot
            .members
            .iter()
            .any(|member| member == &self.device_id)
        {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        }
        let mut machines = Vec::new();
        let mut online = 0usize;
        let mut unreachable = Vec::new();
        let mut partial = false;
        for member in &live.snapshot.members {
            let (is_online, last_seen, error) = self.live_presence(&guard, member, now);
            if is_online {
                online += 1;
            } else {
                partial = true;
                unreachable.push(json!({
                    "id": member,
                    "name": Self::member_name(&guard.node, member),
                    "error": error.clone().unwrap_or_else(|| "unreachable".to_owned()),
                    "observed_ms": now,
                }));
            }
            let presence = if member == &self.device_id || is_online {
                "online"
            } else if last_seen.is_some() || guard.presence.peers.contains_key(member) {
                "offline"
            } else {
                "unknown"
            };
            machines.push(json!({
                "id": member,
                "name": Self::member_name(&guard.node, member),
                "role": if live.snapshot.admins.contains(member) { "admin" } else { "member" },
                "is_self": member == &self.device_id,
                "presence": presence,
                "last_seen_ms": last_seen,
                "observed_ms": guard.presence.observed_ms,
                "version": null,
                "error": if presence == "online" { None } else { error.or_else(|| Some("unreachable".to_owned())) },
            }));
        }
        let total = live.snapshot.members.len();
        Ok(json!({
            "machines": machines,
            "online": online,
            "peer_online": online.saturating_sub(1),
            "total": total,
            "this_device_id": self.device_id,
            "observed_ms": guard.presence.observed_ms,
            "partial": partial,
            "unreachable": unreachable,
        }))
    }

    /// `GET /api/group/epoch` compat alias (local facts only).
    pub async fn epoch(&self) -> Result<Value, HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Ok(json!({
                "epoch": null,
                "state": "not_joined",
                "anchor_pubkey": null,
                "anchor_configured": false,
                "fence_id": null,
                "generation": null,
                "updated_at_ms": now,
                "custody": "anchor",
                "migration": guard.node.migration,
            }));
        };
        let live = ledger.live(now)?;
        Ok(json!({
            "epoch": live.snapshot.epoch,
            "state": if live.snapshot.members.iter().any(|m| m == &self.device_id) { "joined" } else { "not_joined" },
            "anchor_pubkey": live.snapshot.anchor_pubkey,
            "anchor_configured": true,
            "fence_id": live.head.id,
            "generation": live.head.generation,
            "updated_at_ms": now,
            "custody": "anchor",
            "migration": guard.node.migration,
        }))
    }

    async fn require_admin_live(&self) -> Result<(Ledger, Live), HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.members.iter().any(|m| m == &self.device_id) {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not a member of the group",
            ));
        }
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can do this",
            ));
        }
        Ok((ledger.clone(), live))
    }

    /// `GET /api/group/invites` (admin only).
    pub async fn invites(&self) -> Result<Value, HostlessError> {
        let (ledger, live) = self.require_admin_live().await?;
        let now = self.now();
        let guard = self.inner.lock().await;
        let mut rows = Vec::new();
        for invite in live.invites.values() {
            let local = guard.node.invite_codes.get(&invite.id);
            let state = if invite.revoked {
                "revoked"
            } else if invite.used_by.is_some() {
                "redeemed"
            } else if invite.expires_at_ms <= now {
                "expired"
            } else {
                "live"
            };
            rows.push(json!({
                "id": invite.id,
                "state": state,
                "created_ms": local.map(|local| local.created_ms).unwrap_or(0),
                "expires_ms": invite.expires_at_ms,
                "created_by": invite.issuer,
                "expected_device_id": invite.target_device_id,
                "bound": invite.target_device_id.is_some(),
                "code": if invite.issuer == self.device_id { local.filter(|local| local.issued_here).map(|local| local.code.clone()) } else { None },
                "note": local.and_then(|local| local.note.clone()),
            }));
        }
        let live_count = rows.iter().filter(|row| row["state"] == "live").count();
        let cleared = match (&guard.node.cleared_at_ms, &guard.node.cleared_by_fence_id) {
            (Some(at_ms), Some(fence_id)) => Some(json!({
                "at_ms": at_ms,
                "at_fence_id": fence_id,
                "reason": guard.node.cleared_reason,
            })),
            _ => None,
        };
        let hints = self.effective_hints(&guard, &live);
        let _ = ledger;
        Ok(json!({
            "invites": rows,
            "live": live_count,
            "cap": crate::group::fence::MAX_LIVE_INVITES,
            "cleared": cleared,
            "reissue_required": guard.node.invite_reissue_required,
            "epoch": live.snapshot.epoch,
            "invite_hints": hints,
        }))
    }

    /// `GET /api/group/tokens` (admin only; metadata only, no plaintext, no last-used).
    pub async fn tokens(&self) -> Result<Value, HostlessError> {
        let (_ledger, live) = self.require_admin_live().await?;
        let now = self.now();
        let guard = self.inner.lock().await;
        let mut rows: Vec<Value> = Vec::new();
        for token in &live.snapshot.tokens {
            rows.push(json!({
                "id": token.id,
                "name": token.name,
                "kind": "fleet",
                "device_ids": token.device_ids,
                "tools": token.tools,
                "allow_destructive": token.allow_destructive,
                "created_ms": 0,
                "expires_ms": token.expires_at_ms,
                "issuer": token.issuer,
                "epoch": token.epoch,
                "revoked": false,
                "revoked_ms": null,
                "last_used": null,
                "last_used_note": "not tracked; see Activity",
            }));
        }
        for revocation in &live.snapshot.revocations {
            rows.push(json!({
                "id": revocation.token_id,
                "name": null,
                "kind": "fleet",
                "device_ids": [],
                "tools": [],
                "allow_destructive": false,
                "created_ms": 0,
                "expires_ms": null,
                "issuer": null,
                "epoch": null,
                "revoked": true,
                "revoked_ms": null,
                "last_used": null,
                "last_used_note": "not tracked; see Activity",
            }));
        }
        Ok(json!({
            "tokens": rows,
            "token_epoch": live.snapshot.epoch,
            "synced_ms": guard.last_synced_ms,
            "pending_ops": live.pending_ops.len(),
            "observed_ms": now,
        }))
    }

    // ── Proposal views and state helpers ───────────────────────────────────────────────────

    fn build_proposals(
        &self,
        guard: &Inner,
        ledger: &Ledger,
        live: &Live,
        resolved: &crate::group::fence::Resolved,
        now: u64,
    ) -> Vec<Value> {
        let head = &live.head;
        let mut by_id: BTreeMap<String, FenceRecord> = BTreeMap::new();
        for fence in ledger.fences() {
            if resolved.chain.contains(&fence.id) {
                if live.head.id == fence.id && guard.node.proposals.contains_key(&fence.id) {
                    by_id.entry(fence.id.clone()).or_insert(fence);
                }
                continue;
            }
            if fence.prev_fence.as_deref() != Some(head.id.as_str())
                || fence.generation != head.generation.saturating_add(1)
            {
                continue;
            }
            if guard.node.withdrawn.contains_key(&fence.id) {
                continue;
            }
            by_id
                .entry(fence.id.clone())
                .and_modify(|existing| *existing = fencebuild::union_fence_copies(existing, &fence))
                .or_insert(fence);
        }
        let conflict = !resolved.consumed_ops.is_empty();
        let mut rows = Vec::new();
        for (id, fence) in by_id {
            let Ok(candidate) = fencebuild::inspect_candidate(ledger, &fence, now) else {
                continue;
            };
            let blocked_reason = if conflict {
                Some("admin_conflict".to_owned())
            } else {
                candidate.blocked_reason.clone()
            };
            let meta = guard.node.proposals.get(&id).cloned().unwrap_or_default();
            let expires_at_ms = if meta.expires_at_ms > 0 {
                meta.expires_at_ms
            } else {
                fence.as_of_ms.saturating_add(PROPOSAL_TTL_MS)
            };
            let expired = now > expires_at_ms;
            let target = target_device(&fence, &live.snapshot);
            let kind = reason_name(fence.reason);
            let is_admin = live
                .snapshot
                .admins
                .iter()
                .any(|admin| admin == &self.device_id);
            let needs_my_signature = is_admin
                && !conflict
                && candidate.valid_body
                && candidate
                    .eligible
                    .iter()
                    .any(|signer| signer == &self.device_id)
                && candidate
                    .missing_signers
                    .iter()
                    .any(|signer| signer == &self.device_id);
            let needs_my_acceptance = candidate
                .missing_acceptances
                .iter()
                .any(|device| device == &self.device_id)
                && !meta.declined;
            let target_accepted = kind == "admin_add" && candidate.missing_acceptances.is_empty();
            let state = if candidate.applied {
                "applied"
            } else if expired {
                "expired"
            } else if meta.withdrawn {
                "withdrawn"
            } else if candidate.ready {
                "ready_to_publish"
            } else if !candidate.missing_acceptances.is_empty()
                && candidate.missing_signers.is_empty()
            {
                "pending_acceptance"
            } else {
                "pending_signatures"
            };
            let proposed_by = if !meta.proposed_by.is_empty() {
                meta.proposed_by.clone()
            } else {
                candidate
                    .collected_signers
                    .first()
                    .cloned()
                    .unwrap_or_default()
            };
            let target_name = target
                .as_deref()
                .and_then(|device| Self::member_name(&guard.node, device));
            let summary = proposal_summary(&fence, target_name.as_deref());
            let signable = candidate.valid_body
                && !expired
                && !meta.withdrawn
                && needs_my_signature
                && blocked_reason.is_none();
            rows.push(json!({
                "proposal_id": id,
                "kind": kind,
                "fence_id": id,
                "generation": fence.generation,
                "base_fence_id": head.id,
                "summary": summary,
                "target_device_id": target,
                "target_name": target_name,
                "proposed_by": proposed_by,
                "created_ms": if meta.created_ms > 0 { meta.created_ms } else { fence.as_of_ms },
                "expires_ms": expires_at_ms,
                "state": state,
                "required_signers": candidate.eligible,
                "required_signatures": candidate.required_signers,
                "collected_signers": candidate.collected_signers,
                "missing_signers": candidate.missing_signers,
                "target_accepted": target_accepted,
                "needs_my_signature": needs_my_signature && !expired && !meta.withdrawn,
                "needs_my_acceptance": needs_my_acceptance && !expired,
                "signable": signable,
                "blocked_reason": blocked_reason,
                "declined": meta.declined,
                "pairing_code": meta.pairing_code,
            }));
        }
        rows.sort_by(|left, right| {
            let l = left.get("created_ms").and_then(Value::as_u64).unwrap_or(0);
            let r = right.get("created_ms").and_then(Value::as_u64).unwrap_or(0);
            l.cmp(&r).then_with(|| {
                left.get("proposal_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .cmp(
                        right
                            .get("proposal_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                    )
            })
        });
        rows
    }

    fn pending_acceptance(&self, rows: &[Value], node: &NodeDocument, now: u64) -> Vec<Value> {
        rows.iter()
            .filter(|row| row["needs_my_acceptance"].as_bool() == Some(true))
            .map(|row| {
                let fence_id = row["fence_id"].as_str().unwrap_or("").to_owned();
                let from = row["proposed_by"].as_str().unwrap_or("").to_owned();
                let expires_at_ms = row["expires_ms"].as_u64();
                let face = if expires_at_ms.is_some_and(|expires| now > expires) {
                    "expired"
                } else {
                    "awaiting_acceptance"
                };
                json!({
                    "kind": row["kind"],
                    "proposal_id": fence_id,
                    "fence_id": row["fence_id"],
                    "from_device_id": from,
                    "from_name": Self::member_name(node, &from),
                    "target_device_id": self.device_id,
                    "expires_at_ms": expires_at_ms,
                    "summary": row["summary"],
                    "state": face,
                })
            })
            .collect()
    }

    fn recovery_view(
        &self,
        guard: &Inner,
        ledger: &Ledger,
        live: &Live,
        resolved: &crate::group::fence::Resolved,
        now: u64,
    ) -> Value {
        let conflict = if !resolved.consumed_ops.is_empty() {
            Some(self.admin_conflict_view(guard, ledger, live, resolved, now))
        } else {
            None
        };
        let pending = guard.node.pending_recovery.as_ref().map(|pending| {
            let fence: Option<FenceRecord> = serde_json::from_value(pending.fence.clone()).ok();
            let inspection = fence
                .as_ref()
                .and_then(|fence| fencebuild::inspect_candidate(ledger, fence, now).ok());
            let needs_my_acceptance = inspection
                .as_ref()
                .is_some_and(|candidate| candidate.missing_acceptances.iter().any(|d| d == &self.device_id));
            let missing: Vec<Value> = inspection
                .as_ref()
                .map(|candidate| {
                    candidate
                        .missing_acceptances
                        .iter()
                        .map(|device| {
                            json!({
                                "id": device,
                                "name": Self::member_name(&guard.node, device),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!({
                "fence_id": fence.as_ref().map(|fence| fence.id.clone()).unwrap_or_default(),
                "state": if inspection.as_ref().is_some_and(|candidate| candidate.ready) { "ready_to_publish" } else { "awaiting_acceptance" },
                "needs_my_acceptance": needs_my_acceptance,
                "missing_acceptance": missing,
                "imported_ms": pending.imported_ms,
            })
        });
        let needed = conflict.is_some() || pending.is_some();
        let reason = if conflict.is_some() {
            Some("admin_conflict")
        } else if pending.is_some() {
            Some("anchor_required")
        } else {
            None
        };
        json!({
            "needed": needed,
            "reason": reason,
            "anchor": self.anchor_view(&live.snapshot.anchor_pubkey),
            "head": {
                "fence_id": live.head.id,
                "generation": live.head.generation,
                "epoch": live.snapshot.epoch,
                "group_id": ledger.group_id(),
                "group_name": live.snapshot.name,
                "verified": live.snapshot.members.iter().any(|member| member == &self.device_id),
            },
            "conflict": conflict,
            "pending": pending,
            "last_recovery": guard.node.last_recovery,
        })
    }

    /// `GET /api/group/proposals`.
    pub async fn proposals(&self) -> Result<Value, HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Ok(
                json!({ "proposals": [], "incoming": [], "pending_proposals": 0, "observed_ms": now }),
            );
        };
        let live = ledger.live(now)?;
        let resolved = ledger.resolve()?;
        let rows = self.build_proposals(&guard, ledger, &live, &resolved, now);
        let is_admin = live
            .snapshot
            .admins
            .iter()
            .any(|admin| admin == &self.device_id);
        let visible: Vec<Value> = if is_admin {
            rows.clone()
        } else {
            rows.iter()
                .filter(|row| row["needs_my_acceptance"].as_bool() == Some(true))
                .cloned()
                .collect()
        };
        let incoming: Vec<Value> = rows
            .iter()
            .filter(|row| row["needs_my_acceptance"].as_bool() == Some(true))
            .cloned()
            .collect();
        let pending = visible
            .iter()
            .filter(|row| {
                matches!(
                    row["state"].as_str(),
                    Some("pending_signatures" | "pending_acceptance" | "ready_to_publish")
                )
            })
            .count();
        Ok(json!({
            "proposals": visible,
            "incoming": incoming,
            "pending_proposals": pending,
            "observed_ms": now,
        }))
    }

    /// `GET /api/group/recovery`.
    pub async fn recovery_status(&self) -> Result<Value, HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Ok(json!({
                "needed": false,
                "reason": null,
                "anchor": null,
                "head": null,
                "conflict": null,
                "pending": null,
                "last_recovery": null,
            }));
        };
        let live = ledger.live(now)?;
        let resolved = ledger.resolve()?;
        Ok(self.recovery_view(&guard, ledger, &live, &resolved, now))
    }

    // ── Local actions ─────────────────────────────────────────────────────────────────────

    fn effective_hints(&self, guard: &Inner, live: &Live) -> Value {
        let hints = hints_for(&self.device_id, &guard.node, live);
        json!({ "peers": hints.peers, "broker": hints.broker })
    }

    /// Learn untrusted bootstrap addresses from a peer's response hints: seed the transport
    /// candidate cache and store bounded display/address hints locally. Never authority; invalid
    /// entries are dropped and nothing here changes membership.
    async fn learn_hints(&self, hints: &InviteHints) {
        if hints.peers.is_empty() {
            return;
        }
        self.transport.seed_hints(&hints.peers);
        let mut guard = self.inner.lock().await;
        let mut changed = false;
        for hint in &hints.peers {
            if let Some(existing) = guard
                .node
                .hints
                .iter_mut()
                .find(|stored| stored.id == hint.id)
            {
                for address in &hint.addresses {
                    if existing.addresses.len() >= protocol::MAX_ADDRESSES_PER_PEER {
                        break;
                    }
                    if !existing.addresses.contains(address) {
                        existing.addresses.push(address.clone());
                        changed = true;
                    }
                }
                if existing.name.is_none() && hint.name.is_some() {
                    existing.name = hint.name.clone();
                    changed = true;
                }
                if existing.broker.is_none() && hint.broker.is_some() {
                    existing.broker = hint.broker.clone();
                    changed = true;
                }
            } else if guard.node.hints.len() < 64 {
                guard.node.hints.push(hint.clone());
                changed = true;
            }
            if let Some(name) = &hint.name {
                if guard.node.names.get(&hint.id) != Some(name) {
                    guard.node.names.insert(hint.id.clone(), name.clone());
                    changed = true;
                }
            }
        }
        if changed {
            let _ = self.node_store.save_node(&guard.node);
        }
    }

    async fn persist_after_action(
        &self,
        guard: &mut Inner,
        ledger: &Ledger,
    ) -> Result<(), HostlessError> {
        self.store.save(ledger)?;
        self.node_store.save_node(&guard.node)?;
        Ok(())
    }

    /// `POST /api/group/create`: build and persist a fresh genesis. Requires the offline anchor
    /// public key (64-hex Ed25519); the runtime never generates or stores the anchor seed.
    pub async fn create(
        &self,
        name: &str,
        anchor_pubkey: &str,
        hints: Option<Value>,
    ) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        if guard.ledger.is_some() {
            let live = guard
                .ledger
                .as_ref()
                .map(|ledger| ledger.live(now))
                .transpose()?;
            let (group_id, group_name) = live
                .map(|live| (live.head.group_id.clone(), live.snapshot.name.clone()))
                .unwrap_or_default();
            return Err(HostlessError::new(
                "already_in_group",
                format!("this machine already belongs to group {group_name} ({group_id}); leave it first"),
            ));
        }
        let (genesis, nonce) =
            fencebuild::build_genesis(&self.signing_key, name, anchor_pubkey, now)?;
        let ledger = Ledger::new(genesis)?;
        let mut doc = guard.node.clone();
        doc.genesis_nonce = Some(crate::group::fence::encode_hex(&nonce));
        doc.left_ms = None;
        doc.removed_ms = None;
        doc.last_sync_ms = now;
        doc.names.insert(
            self.device_id.clone(),
            doc.self_name
                .clone()
                .unwrap_or_else(|| "this machine".to_owned()),
        );
        if let Some(hints) = hints {
            if let Ok(incoming) = serde_json::from_value::<InviteHints>(hints) {
                let incoming = incoming.sanitize();
                for peer in incoming.peers {
                    doc.hints.retain(|hint| hint.id != peer.id);
                    if let Some(existing) = doc.hints.iter_mut().find(|hint| hint.id == peer.id) {
                        existing.addresses = peer.addresses;
                    } else {
                        doc.hints.push(peer);
                    }
                    doc.hints.truncate(protocol::MAX_HINTS);
                }
                doc.invite_hints.broker = incoming.broker.or(doc.invite_hints.broker);
            }
        }
        let live_now = ledger.live(now)?;
        doc.invite_hints = hints_for(&self.device_id, &doc, &live_now);
        self.persist_ledger_and_node(&ledger, &doc)?;
        guard.node = doc;
        guard.ledger = Some(ledger);
        guard.last_synced_ms = now;
        drop(guard);
        self.status().await
    }

    // `POST /api/group/anchor` is intentionally absent: the runtime never holds the anchor seed.
    /// `POST /api/group/invite` (alias `/enroll`): mint a single-use member-only invite.
    pub async fn invite(&self, body: &Value) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.members.iter().any(|m| m == &self.device_id) {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not a member of the group",
            ));
        }
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can create an invite",
            ));
        }
        if !ledger.resolve()?.consumed_ops.is_empty() {
            return Err(HostlessError::new(
                "admin_conflict",
                "admin changes are paused while conflicting admin fences exist; anchor recovery resolves it",
            ));
        }
        let policy = live.snapshot.policy.clone();
        let expires_in_s = body
            .get("expires_in_s")
            .and_then(Value::as_u64)
            .unwrap_or(policy.invite_ttl_ms / 1000);
        let ttl_ms = expires_in_s
            .saturating_mul(1000)
            .clamp(crate::group::fence::MIN_INVITE_TTL_MS, policy.invite_ttl_ms);
        let expires_at_ms = now.saturating_add(ttl_ms);
        let target = body
            .get("expected_device_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(target) = target {
            if !is_hex_id(target) {
                return Err(HostlessError::new(
                    "invalid_request",
                    "expected_device_id must be a 64-hex device id",
                ));
            }
        }
        let note = body
            .get("note")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|note| {
                !note.is_empty()
                    && note.chars().count() <= 80
                    && !note.chars().any(char::is_control)
            })
            .map(str::to_owned);
        // A re-joining device's invite must be causally after its latest removal/leave.
        let parents = match target {
            Some(target) => removal_parents_for(&ledger, &live, target),
            None => Vec::new(),
        };
        let live_invites = live
            .invites
            .values()
            .filter(|invite| {
                !invite.revoked && invite.used_by.is_none() && invite.expires_at_ms > now
            })
            .count();
        if live_invites >= crate::group::fence::MAX_LIVE_INVITES {
            return Err(HostlessError::new(
                "state_cap_reached",
                "the group already has the maximum 16 live invites",
            ));
        }
        ensure_live_op_room(&live)?;
        let code = fencebuild::random_invite_code();
        let op = fencebuild::build_invite_op(
            &self.signing_key,
            ledger.group_id(),
            &live.head.id,
            &parents,
            &code,
            expires_at_ms,
            target,
        )?;
        let mut next = ledger.clone();
        next.insert_op(op.clone())?;
        let next_live = next.live(now)?;
        if next_live.rejected_ops.contains_key(&op.id) {
            let reason = next_live
                .rejected_ops
                .get(&op.id)
                .cloned()
                .unwrap_or_else(|| "invite_rejected".to_owned());
            return Err(map_reducer_reason(&reason));
        }
        let invite_id = op.id.clone();
        guard
            .node
            .invite_codes
            .retain(|_, local| local.expires_at_ms > now && local.issued_here);
        guard.node.invite_codes.insert(
            invite_id.clone(),
            LocalInvite {
                code: code.clone(),
                created_ms: now,
                expires_at_ms,
                expected_device_id: target.map(str::to_owned),
                note,
                issued_here: true,
            },
        );
        guard.node.last_invite_created_ms = now;
        guard.node.invite_reissue_required = false;
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let hints = hints_for(&self.device_id, &guard.node, &next_live);
        self.transport.seed_hints(&hints.peers);
        let uri = build_invite_uri(ledger.group_id(), &invite_id, &code, &hints);
        let token = build_invite_token(ledger.group_id(), &invite_id, &code, &hints);
        let live_snapshot = next_live.snapshot;
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, Vec::new(), vec![op]);
        drop(guard);
        Ok(json!({
            "invite_id": invite_id,
            "code": code,
            "invite_uri": uri,
            "invite_token": token,
            "group_id": ledger.group_id(),
            "group_name": live_snapshot.name,
            "expected_device_id": target,
            "created_ms": now,
            "expires_at_ms": expires_at_ms,
            "epoch": live_snapshot.epoch,
            "created_by": self.device_id,
            "hints": hints,
        }))
    }

    /// `POST /api/group/invites/:id/revoke`.
    pub async fn revoke_invite(&self, invite_id: &str) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can revoke an invite",
            ));
        }
        let Some(invite) = live.invites.get(invite_id) else {
            return Err(HostlessError::new(
                "no_such_invite",
                "no such live invite in the current fence context",
            ));
        };
        if invite.used_by.is_some() {
            return Err(HostlessError::new(
                "already_used",
                "the invite was already redeemed",
            ));
        }
        if invite.revoked {
            return Ok(json!({ "revoked": true, "id": invite_id, "already": true }));
        }
        ensure_live_op_room(&live)?;
        // B2: the invite operation is the revoke's causal parent, so the revoke always applies
        // after the creation it targets (tombstone/consumed state), independent of record-id order.
        let parents = vec![invite_id.to_owned()];
        let op = fencebuild::build_invite_revoke_op(
            &self.signing_key,
            ledger.group_id(),
            &live.head.id,
            &parents,
            invite_id,
        )?;
        let mut next = ledger.clone();
        next.insert_op(op.clone())?;
        let next_live = next.live(now)?;
        if next_live.rejected_ops.contains_key(&op.id) {
            let reason = next_live
                .rejected_ops
                .get(&op.id)
                .cloned()
                .unwrap_or_default();
            return Err(map_reducer_reason(&reason));
        }
        guard.node.invite_codes.remove(invite_id);
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, Vec::new(), vec![op]);
        drop(guard);
        Ok(json!({ "revoked": true, "id": invite_id, "revoked_ms": now, "already": false }))
    }

    /// `POST /api/group/join`: fetch state/pre-membership data from a bootstrap hint, verify it,
    /// obtain an admin invite witness, submit the self-signed `member.add`, and converge.
    pub async fn join(&self, body: &Value) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        {
            let guard = self.inner.lock().await;
            if let Some(ledger) = &guard.ledger {
                let live = ledger.live(now)?;
                if live.snapshot.members.iter().any(|m| m == &self.device_id) {
                    return Err(HostlessError::new(
                        "already_member",
                        "this machine is already a member of a group; leave it first",
                    ));
                }
            }
        }
        let parsed = parse_join_fields(body)?;
        // R8: the invite's signed bootstrap hints are seeded before the first fetch dial, so a
        // joiner with direct addresses never pays a broker lookup for the chain fetch.
        self.transport.seed_hints(&parsed.hints.peers);
        let expected_device_id = body
            .get("expected_device_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(expected) = expected_device_id {
            if expected != self.device_id {
                return Err(HostlessError::new(
                    "invite_binding_mismatch",
                    "this invite is bound to a different device id",
                ));
            }
        }
        let mut peer_ids: Vec<String> = parsed
            .hints
            .peers
            .iter()
            .map(|hint| hint.id.clone())
            .filter(|id| id != &self.device_id)
            .collect();
        // Explicit bootstrap peer ids (optional) are tried after the hint order.
        if let Some(extra) = body.get("peers").and_then(Value::as_array) {
            for value in extra {
                if let Some(id) = value.as_str() {
                    if is_hex_id(id) && id != self.device_id && !peer_ids.contains(&id.to_owned()) {
                        peer_ids.push(id.to_owned());
                    }
                }
            }
        }
        if peer_ids.is_empty() {
            return Err(HostlessError::new(
                "join_unreachable",
                "the invite link carries no bootstrap peer; add an admin machine's hint and retry",
            )
            .with_retry_after_ms(2_000));
        }
        // 1. Fetch the chain from a peer that has merged the invite.
        let mut fetched: Option<ChainBatch> = None;
        let mut last_error: Option<HostlessError> = None;
        // The fetch is paginated by generation; a chain that needs more than 16 batches is
        // refused rather than silently truncated.
        'peers: for peer in &peer_ids {
            let mut after_generation = 0u64;
            let mut batch_genesis: Option<FenceRecord> = None;
            let mut batch_fences: Vec<FenceRecord> = Vec::new();
            let mut batch_ops: Vec<OpRecord> = Vec::new();
            let mut batch_hints = InviteHints::default();
            let mut pages = 0u32;
            loop {
                pages += 1;
                if pages > 16 {
                    last_error = Some(HostlessError::new(
                        "verification_failed",
                        "the chain needed more than 16 batches to fetch; retry",
                    ));
                    continue 'peers;
                }
                match self
                    .transport
                    .call(
                        peer,
                        OP_JOIN_FETCH,
                        json!({
                            "group_id": parsed.group_id,
                            "invite_id": parsed.invite_id,
                            "code": parsed.code,
                            "after_generation": after_generation,
                        }),
                        protocol::JOIN_BUDGET_MS,
                    )
                    .await
                {
                    Ok(result) => match parse_chain_batch(&result) {
                        Ok((genesis, fences, ops, hints, more)) => {
                            if batch_genesis.is_none() {
                                batch_genesis = Some(genesis);
                            }
                            batch_fences.extend(fences);
                            batch_ops.extend(ops);
                            for hint in hints.peers {
                                if !batch_hints
                                    .peers
                                    .iter()
                                    .any(|existing| existing.id == hint.id)
                                {
                                    batch_hints.peers.push(hint);
                                }
                            }
                            if batch_hints.broker.is_none() {
                                batch_hints.broker = hints.broker;
                            }
                            let next = result
                                .get("next_after_generation")
                                .and_then(Value::as_u64)
                                .unwrap_or(after_generation);
                            if !more || next <= after_generation {
                                break;
                            }
                            after_generation = next;
                        }
                        Err(error) => {
                            last_error = Some(error);
                            continue 'peers;
                        }
                    },
                    Err(error) => {
                        if matches!(
                            error.code.as_str(),
                            "invite_expired"
                                | "invite_already_used"
                                | "invite_revoked"
                                | "invite_cleared"
                                | "invite_invalid"
                                | "invite_binding_mismatch"
                                | "invite_not_found"
                                | "rate_limited"
                        ) {
                            return Err(error);
                        }
                        last_error = Some(error);
                        continue 'peers;
                    }
                }
            }
            if let Some(genesis) = batch_genesis {
                fetched = Some((genesis, batch_fences, batch_ops, batch_hints, false));
                break;
            }
        }
        let Some((genesis, fences, ops, fetched_hints, fetched_more)) = fetched else {
            let mut error = last_error.unwrap_or_else(|| {
                HostlessError::new("join_unreachable", "no bootstrap peer answered the invite")
            });
            if error.code == "invite_not_synced" {
                error = error.with_retry_after_ms(2_000);
            } else if error.code == "unreachable"
                || error.code == "timeout"
                || error.code == "no_mesh"
            {
                error = HostlessError::new(
                    "join_unreachable",
                    "no bootstrap peer is reachable from this machine; try another hint or Retry",
                )
                .with_retry_after_ms(2_000);
            }
            return Err(error);
        };
        if genesis.group_id != parsed.group_id {
            return Err(HostlessError::new(
                "verification_failed",
                "the fetched genesis belongs to a different group than the invite names",
            ));
        }
        fencebuild::verify_genesis(&genesis)?;
        let mut candidate = Ledger::new(genesis.clone())?;
        for fence in fences {
            if fence.id == genesis.id {
                continue;
            }
            candidate.insert_fence(fence)?;
        }
        for op in ops {
            candidate.insert_op(op)?;
        }
        let mut live = candidate.live(now)?;
        verify_join_invite(&candidate, &live, &parsed, &self.device_id, now)?;
        // Merge hints from the fetched response.
        let mut hints = parsed.hints.clone();
        for hint in fetched_hints.peers {
            if !hints.peers.iter().any(|existing| existing.id == hint.id) {
                hints.peers.push(hint);
            }
        }
        hints = hints.sanitize();
        self.transport.seed_hints(&hints.peers);
        let mut known_peers: Vec<String> = peer_ids.clone();
        for hint in &hints.peers {
            if !known_peers.contains(&hint.id) {
                known_peers.push(hint.id.clone());
            }
        }
        // 2. If the chain was truncated, pull the rest via sync with the candidate ledger.
        if fetched_more || !live.pending_ops.is_empty() {
            let _ = self
                .sync_candidate_with_peers(&mut candidate, &known_peers, now)
                .await;
            live = candidate.live(now)?;
            verify_join_invite(&candidate, &live, &parsed, &self.device_id, now)?;
        }
        // 3. Obtain an admin witness for this device + invite + code.
        let fence_id = live.head.id.clone();
        let group_id = candidate.group_id().to_owned();
        let mut witness: Option<Value> = None;
        let mut witness_error: Option<HostlessError> = None;
        for peer in &known_peers {
            match self
                .transport
                .call(
                    peer,
                    OP_JOIN_WITNESS,
                    json!({
                        "group_id": group_id,
                        "invite_id": parsed.invite_id,
                        "code": parsed.code,
                        "device_id": self.device_id,
                    }),
                    protocol::JOIN_BUDGET_MS,
                )
                .await
            {
                Ok(result) => {
                    let Some(value) = result.get("witness").cloned() else {
                        witness_error = Some(HostlessError::new(
                            "verification_failed",
                            "the admin did not return an invite witness",
                        ));
                        continue;
                    };
                    if let Some(returned_fence) = result.get("fence_id").and_then(Value::as_str) {
                        if returned_fence != fence_id {
                            witness_error = Some(HostlessError::new(
                                "invite_not_synced",
                                "the admin is on a newer fence; retrying will fetch it",
                            ));
                            continue;
                        }
                    }
                    witness = Some(value);
                    break;
                }
                Err(error) => {
                    if !matches!(
                        error.code.as_str(),
                        "not_admin"
                            | "admin_required"
                            | "unreachable"
                            | "timeout"
                            | "no_mesh"
                            | "not_synced"
                    ) {
                        return Err(error);
                    }
                    witness_error = Some(error);
                }
            }
        }
        let Some(witness) = witness else {
            let mut error = witness_error.unwrap_or_else(|| {
                HostlessError::new(
                    "join_unreachable",
                    "no admin machine was reachable to witness the invite; add an admin machine as a bootstrap hint",
                )
            });
            if matches!(
                error.code.as_str(),
                "not_admin"
                    | "admin_required"
                    | "unreachable"
                    | "timeout"
                    | "no_mesh"
                    | "not_synced"
            ) {
                error = HostlessError::new(
                    "join_unreachable",
                    "no admin machine was reachable to witness the invite; add an admin machine as a bootstrap hint",
                )
                .with_retry_after_ms(2_000);
            }
            return Err(error);
        };
        // 4. Sign member.add with the witness and submit it; the witness admin (or any member)
        // validates and applies it.
        let member_add = fencebuild::build_member_add_op(
            &self.signing_key,
            &group_id,
            &fence_id,
            &parsed.invite_id,
            &witness,
        )?;
        let mut submit_peers: Vec<String> = Vec::new();
        if let Some(first) = known_peers.first() {
            submit_peers.push(first.clone());
        }
        for peer in &known_peers {
            if !submit_peers.contains(peer) {
                submit_peers.push(peer.clone());
            }
        }
        let mut submitted = false;
        let mut submit_error: Option<HostlessError> = None;
        for peer in &submit_peers {
            match self
                .transport
                .call(
                    peer,
                    OP_JOIN_SUBMIT,
                    json!({
                        "group_id": group_id,
                        "op": member_add,
                    }),
                    protocol::JOIN_BUDGET_MS,
                )
                .await
            {
                Ok(result) => {
                    let accepted = result
                        .get("applied")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                        || result
                            .get("accepted")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                    if accepted {
                        submitted = true;
                        break;
                    }
                    let code = result
                        .get("code")
                        .and_then(Value::as_str)
                        .unwrap_or("join_rejected");
                    submit_error = Some(HostlessError::new(code, "the peer refused the join"));
                    if matches!(
                        code,
                        "invite_already_used"
                            | "invite_expired"
                            | "invite_revoked"
                            | "invite_consumed"
                            | "stale_invite"
                            | "invite_invalid"
                    ) {
                        return Err(submit_error.take().unwrap());
                    }
                }
                Err(error) => {
                    if matches!(
                        error.code.as_str(),
                        "invite_already_used"
                            | "invite_expired"
                            | "invite_revoked"
                            | "invite_consumed"
                            | "stale_invite"
                            | "invite_invalid"
                            | "invalid_witness"
                            | "rate_limited"
                    ) {
                        return Err(error);
                    }
                    submit_error = Some(error);
                }
            }
        }
        if !submitted {
            let mut error = submit_error.unwrap_or_else(|| {
                HostlessError::new("join_unreachable", "no member answered the join submission")
            });
            if matches!(
                error.code.as_str(),
                "unreachable" | "timeout" | "no_mesh" | "not_synced"
            ) {
                error = HostlessError::new(
                    "join_unreachable",
                    "no member was reachable to accept the join; try another hint or Retry",
                )
                .with_retry_after_ms(2_000);
            }
            return Err(error);
        }
        // 5. Apply our own op locally and converge; only now persist group state.
        candidate.insert_op(member_add.clone())?;
        let _ = self
            .sync_candidate_with_peers(&mut candidate, &known_peers, now)
            .await;
        let final_live = candidate.live(now)?;
        if !final_live
            .snapshot
            .members
            .iter()
            .any(|m| m == &self.device_id)
        {
            if final_live.head.id != fence_id {
                return Err(HostlessError::new(
                    "invite_cleared",
                    "an admin change cleared this invite before the join completed; ask an admin for a fresh invite",
                ));
            }
            if let Some(reason) = final_live.rejected_ops.get(&member_add.id) {
                return Err(map_reducer_reason(reason));
            }
            return Err(HostlessError::new(
                "invite_already_used",
                "another device redeemed this invite first; ask an admin for a fresh invite",
            ));
        }
        // Persist ledger + node doc atomically (group state starts here).
        let mut guard = self.inner.lock().await;
        let mut doc = guard.node.clone();
        doc.left_ms = None;
        doc.removed_ms = None;
        doc.last_sync_ms = now;
        for hint in &hints.peers {
            doc.hints.retain(|existing| existing.id != hint.id);
            doc.hints.push(hint.clone());
            if let Some(name) = &hint.name {
                doc.names.insert(hint.id.clone(), name.clone());
            }
            if doc.hints.len() >= protocol::MAX_HINTS {
                break;
            }
        }
        if doc.self_name.is_some() {
            doc.names.insert(
                self.device_id.clone(),
                doc.self_name.clone().unwrap_or_default(),
            );
        }
        doc.invite_hints = hints.clone();
        self.persist_ledger_and_node(&candidate, &doc)?;
        guard.node = doc;
        guard.ledger = Some(candidate);
        guard.last_synced_ms = now;
        drop(guard);
        self.status().await
    }

    async fn sync_candidate_with_peers(
        &self,
        candidate: &mut Ledger,
        peers: &[String],
        _now: u64,
    ) -> bool {
        let mut changed = false;
        for peer in peers {
            for _round in 0..3 {
                let params = match candidate_sync_params(candidate, &self.signing_key, self.now()) {
                    Some(params) => params,
                    None => break,
                };
                let Ok(result) = self
                    .transport
                    .call(peer, OP_SYNC, params, protocol::JOIN_BUDGET_MS)
                    .await
                else {
                    break;
                };
                let Ok((fences, ops, missing_fences, missing_ops, more)) =
                    parse_sync_response(&result)
                else {
                    break;
                };
                let mut round_changed = false;
                for fence in fences {
                    if fence.group_id != candidate.group_id() {
                        continue;
                    }
                    let existing: Vec<FenceRecord> = candidate
                        .fences()
                        .into_iter()
                        .filter(|copy| copy.id == fence.id)
                        .collect();
                    let mut merged = fence.clone();
                    for copy in &existing {
                        merged = fencebuild::union_fence_copies(&merged, copy);
                    }
                    if existing
                        .iter()
                        .all(|copy| !fencebuild::same_fence_copy(copy, &merged))
                        && candidate.insert_fence(merged).is_ok()
                    {
                        round_changed = true;
                    }
                }
                let existing_ops: BTreeSet<String> =
                    candidate.ops().into_iter().map(|op| op.id).collect();
                for op in ops {
                    if op.group_id == candidate.group_id()
                        && !existing_ops.contains(&op.id)
                        && candidate.insert_op(op.clone()).is_ok()
                    {
                        round_changed = true;
                    }
                }
                // Push what the peer lacks.
                if !missing_fences.is_empty() || !missing_ops.is_empty() {
                    let fences: Vec<FenceRecord> = candidate
                        .fences()
                        .into_iter()
                        .filter(|fence| missing_fences.contains(&fence.id))
                        .collect();
                    let ops: Vec<OpRecord> = candidate
                        .ops()
                        .into_iter()
                        .filter(|op| missing_ops.contains(&op.id))
                        .collect();
                    if !fences.is_empty() || !ops.is_empty() {
                        let _ = self
                            .transport
                            .call(
                                peer,
                                OP_PUSH,
                                json!({ "group_id": candidate.group_id(), "fences": fences, "ops": ops }),
                                protocol::JOIN_BUDGET_MS,
                            )
                            .await;
                    }
                }
                changed |= round_changed;
                if !round_changed && !more && missing_fences.is_empty() && missing_ops.is_empty() {
                    break;
                }
            }
        }
        changed
    }

    /// `POST /api/group/leave`: non-admin self-signed op; admin `admin.leave` fence proposal.
    pub async fn leave(&self) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.members.iter().any(|m| m == &self.device_id) {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not a member of the group",
            ));
        }
        let group = json!({ "id": ledger.group_id(), "name": live.snapshot.name });
        if live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            let change = FenceChange::AdminLeave {
                target: self.device_id.clone(),
            };
            return self
                .propose_change_locked(&mut guard, &ledger, &live, change, now, None)
                .await
                .map(|proposal| {
                    json!({
                        "left": false,
                        "kind": "admin",
                        "state": proposal["proposal"]["state"],
                        "proposal": proposal["proposal"],
                        "group": group,
                    })
                });
        }
        ensure_live_op_room(&live)?;
        // B7: cite the live `member_add` that admitted this device so leaving right after joining
        // applies after the add regardless of record-id order.
        let parents = member_add_parents_for(&ledger, &live, [self.device_id.as_str()]);
        let op = fencebuild::build_leave_op(
            &self.signing_key,
            ledger.group_id(),
            &live.head.id,
            &parents,
        )?;
        let mut next = ledger.clone();
        next.insert_op(op.clone())?;
        let next_live = next.live(now)?;
        if next_live.rejected_ops.contains_key(&op.id) {
            let reason = next_live
                .rejected_ops
                .get(&op.id)
                .cloned()
                .unwrap_or_default();
            return Err(map_reducer_reason(&reason));
        }
        guard.node.left_ms = Some(now);
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, Vec::new(), vec![op]);
        drop(guard);
        let pending_sync = live.snapshot.members.len() > 1;
        Ok(json!({
            "left": true,
            "kind": "member",
            "state": "applied",
            "pending_sync": pending_sync,
            "group": group,
        }))
    }

    /// `POST /api/group/machines/:id/remove`: member op or admin-removal fence proposal.
    pub async fn remove_machine(&self, target: &str, body: &Value) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.members.iter().any(|m| m == &self.device_id) {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not a member of the group",
            ));
        }
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can remove a machine",
            ));
        }
        if target == self.device_id {
            return Err(HostlessError::new(
                "cannot_remove_self",
                "use leave to remove this machine",
            ));
        }
        if !live.snapshot.members.iter().any(|m| m == target) {
            return Err(HostlessError::new(
                "unknown_device",
                "no such member in the group",
            ));
        }
        if live.snapshot.admins.iter().any(|a| a == target) {
            let remove_member = body
                .get("remove_member")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let change = FenceChange::AdminRemove {
                target: target.to_owned(),
                remove_member,
            };
            return self
                .propose_change_locked(&mut guard, &ledger, &live, change, now, None)
                .await
                .map(|proposal| {
                    json!({
                        "removed": target,
                        "kind": "admin",
                        "state": proposal["proposal"]["state"],
                        "proposal": proposal["proposal"],
                        "token_revocations": [],
                    })
                });
        }
        ensure_live_op_room(&live)?;
        // B7: cite the target's live `member_add` so removing a member right after they joined
        // applies after the add regardless of record-id order; a member already folded into the
        // fence snapshot needs no parent.
        let parents = member_add_parents_for(&ledger, &live, [target]);
        let op = fencebuild::build_member_remove_op(
            &self.signing_key,
            ledger.group_id(),
            &live.head.id,
            &parents,
            target,
        )?;
        let scoped: Vec<String> = live
            .snapshot
            .tokens
            .iter()
            .filter(|token| token.device_ids.iter().any(|device| device == target))
            .map(|token| token.id.clone())
            .collect();
        let mut next = ledger.clone();
        next.insert_op(op.clone())?;
        let next_live = next.live(now)?;
        if next_live.rejected_ops.contains_key(&op.id) {
            let reason = next_live
                .rejected_ops
                .get(&op.id)
                .cloned()
                .unwrap_or_default();
            return Err(map_reducer_reason(&reason));
        }
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, Vec::new(), vec![op]);
        drop(guard);
        let pending_sync = live.snapshot.members.len() > 2;
        Ok(json!({
            "removed": target,
            "kind": "member",
            "state": "applied",
            "pending_sync": pending_sync,
            "token_revocations": scoped,
            "sync": { "pending_ops": 1 },
        }))
    }

    /// `POST /api/group/promote` / `pair`: propose promoting a current member to admin.
    pub async fn promote(&self, body: &Value, with_pairing: bool) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.members.iter().any(|m| m == &self.device_id) {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not a member of the group",
            ));
        }
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can promote a machine",
            ));
        }
        let target = body
            .get("device_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                HostlessError::new("invalid_request", "the promote body needs `device_id`")
            })?;
        if !is_hex_id(target) {
            return Err(HostlessError::new(
                "unknown_device",
                "the target is not a member device id",
            ));
        }
        if target == self.device_id || live.snapshot.admins.iter().any(|a| a == target) {
            return Err(HostlessError::new(
                "already_admin",
                "this machine is already an admin",
            ));
        }
        if !live.snapshot.members.iter().any(|m| m == target) {
            return Err(HostlessError::new(
                "unknown_device",
                "only a current member can be promoted",
            ));
        }
        let pairing = with_pairing.then(|| pairing_code(ledger.group_id(), target, now));
        let change = FenceChange::AdminAdd {
            target: target.to_owned(),
        };
        let meta = pairing
            .as_ref()
            .map(|(code, expires)| (code.clone(), *expires));
        let mut result = self
            .propose_change_locked(&mut guard, &ledger, &live, change, now, meta)
            .await?;
        if let Some((code, expires)) = pairing {
            result["pairing_code"] = json!(code);
            result["pairing_expires_at_ms"] = json!(expires);
        }
        Ok(result)
    }

    async fn propose_change_locked(
        &self,
        guard: &mut Inner,
        ledger: &Ledger,
        live: &Live,
        change: FenceChange,
        now: u64,
        pairing: Option<(String, u64)>,
    ) -> Result<Value, HostlessError> {
        // One admin change at a time (finish or withdraw a pending proposal first).
        let resolved = ledger.resolve()?;
        if !resolved.consumed_ops.is_empty() {
            return Err(HostlessError::new(
                "admin_conflict",
                "admin changes are paused while conflicting admin fences exist; anchor recovery resolves it",
            ));
        }
        let existing = self.build_proposals(guard, ledger, live, &resolved, now);
        if existing.iter().any(|row| {
            matches!(
                row["state"].as_str(),
                Some("pending_signatures" | "pending_acceptance" | "ready_to_publish")
            ) && row.get("declined").and_then(Value::as_bool) != Some(true)
        }) {
            return Err(HostlessError::new(
                "admin_change_in_progress",
                "another admin change is pending; finish or withdraw it before starting another",
            ));
        }
        let mut fence = fencebuild::build_fence_proposal(ledger, &self.signing_key, now, &change)?;
        // B1: the builder folds the live state and carries the live operations in `fence.ops`; for
        // an admin removal/leave the snapshot uses the R1 omission form, which the core accepts
        // with or without an included `member_remove`/`leave` operation.
        fencebuild::sign_fence_admin(&mut fence, &self.signing_key)?;
        let target = change.target().map(str::to_owned);
        let kind = change.kind().to_owned();
        let expires_at_ms = now.saturating_add(PROPOSAL_TTL_MS);
        let mut meta = ProposalMeta {
            proposed_by: self.device_id.clone(),
            created_ms: now,
            expires_at_ms,
            kind,
            target_device_id: target,
            pairing_code: pairing.as_ref().map(|(code, _)| code.clone()),
            declined: false,
            withdrawn: false,
        };
        if let Some((_, expires)) = &pairing {
            meta.expires_at_ms = *expires;
        }
        let mut next = ledger.clone();
        next.insert_fence(fence.clone())?;
        guard.node.proposals.insert(fence.id.clone(), meta);
        self.persist_after_action(guard, &next).await?;
        guard.ledger = Some(next.clone());
        let live2 = next.live(now)?;
        let resolved2 = next.resolve()?;
        let rows = self.build_proposals(guard, &next, &live2, &resolved2, now);
        let proposal_row = rows
            .into_iter()
            .find(|row| row["proposal_id"].as_str() == Some(fence.id.as_str()))
            .ok_or_else(|| HostlessError::internal("the new proposal was not visible"))?;
        let applied = proposal_row["state"].as_str() == Some("applied");
        let peers = self.peers_to_sync_locked(guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, vec![fence], Vec::new());
        Ok(json!({
            "proposal": proposal_row,
            "applied": applied,
        }))
    }

    /// `POST /api/group/proposals/:id/sign` (admin co-sign) or `/accept` (target acceptance).
    pub async fn sign_proposal(&self, fence_id: &str) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        self.co_sign(fence_id, CoSignKind::AdminSignature).await
    }

    pub async fn accept_proposal(&self, fence_id: &str) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        self.co_sign(fence_id, CoSignKind::Acceptance).await
    }

    async fn co_sign(&self, fence_id: &str, kind: CoSignKind) -> Result<Value, HostlessError> {
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        let is_member = live.snapshot.members.iter().any(|m| m == &self.device_id);
        let is_admin = live.snapshot.admins.iter().any(|a| a == &self.device_id);
        if !is_member {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not a member of the group",
            ));
        }
        if guard.node.withdrawn.contains_key(fence_id) {
            return Err(HostlessError::new(
                "withdrawn",
                "this proposal was withdrawn",
            ));
        }
        if guard
            .node
            .proposals
            .get(fence_id)
            .is_some_and(|meta| meta.withdrawn)
        {
            return Err(HostlessError::new(
                "withdrawn",
                "this proposal was withdrawn",
            ));
        }
        let copies: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|f| f.id == fence_id)
            .collect();
        if copies.is_empty() {
            return Err(HostlessError::new(
                "no_such_proposal",
                "no such fence proposal",
            ));
        }
        let merged = copies.iter().skip(1).fold(copies[0].clone(), |acc, copy| {
            fencebuild::union_fence_copies(&acc, copy)
        });
        if !ledger.resolve()?.consumed_ops.is_empty() {
            return Err(HostlessError::new(
                "admin_conflict",
                "admin changes are paused while conflicting admin fences exist; anchor recovery resolves it",
            ));
        }
        let candidate = fencebuild::inspect_candidate(&ledger, &merged, now)?;
        if candidate.applied {
            return Ok(co_sign_response(fence_id, &merged, &candidate, true, true));
        }
        if !candidate.valid_body {
            let code = candidate
                .blocked_reason
                .clone()
                .or_else(|| candidate.reason.clone())
                .unwrap_or_else(|| "snapshot_mismatch".to_owned());
            return Err(map_candidate_error(&code));
        }
        let meta = guard
            .node
            .proposals
            .get(fence_id)
            .cloned()
            .unwrap_or_default();
        if meta.expires_at_ms > 0 && now > meta.expires_at_ms {
            return Err(HostlessError::new(
                "expired",
                "this proposal has expired; re-propose it",
            ));
        }
        match kind {
            CoSignKind::AdminSignature => {
                if !is_admin {
                    return Err(HostlessError::new(
                        "admin_required",
                        "only a group admin can sign a fence proposal",
                    ));
                }
                if !candidate.eligible.contains(&self.device_id) {
                    return Err(HostlessError::new(
                        "not_eligible",
                        "this machine is not an eligible signer",
                    ));
                }
                if !candidate.missing_signers.contains(&self.device_id) {
                    // Already signed (or quorum already met); idempotent answer.
                    let mut response = co_sign_response(fence_id, &merged, &candidate, false, true);
                    response["already_signed"] = json!(true);
                    return Ok(response);
                }
                let mut signed = merged.clone();
                fencebuild::sign_fence_admin(&mut signed, &self.signing_key)?;
                let merged_copy = fencebuild::union_fence_copies(&signed, &merged);
                self.apply_proposal_copy(&mut guard, &merged_copy, now)
                    .await?;
                let peers = self.peers_to_sync_locked(&guard);
                let group_id = ledger.group_id().to_owned();
                self.spawn_push(peers, group_id, vec![merged_copy], Vec::new());
            }
            CoSignKind::Acceptance => {
                if !candidate.required_acceptances.contains(&self.device_id) {
                    if candidate.collected_acceptances.contains(&self.device_id) {
                        let mut response =
                            co_sign_response(fence_id, &merged, &candidate, false, true);
                        response["already_accepted"] = json!(true);
                        return Ok(response);
                    }
                    return Err(HostlessError::new(
                        "not_target",
                        "this proposal does not ask this machine to accept",
                    ));
                }
                if !candidate.missing_acceptances.contains(&self.device_id) {
                    let mut response = co_sign_response(fence_id, &merged, &candidate, false, true);
                    response["already_accepted"] = json!(true);
                    return Ok(response);
                }
                let mut signed = merged.clone();
                if candidate
                    .required_admin_acceptances
                    .contains(&self.device_id)
                {
                    fencebuild::sign_fence_admin_acceptance(&mut signed, &self.signing_key)?;
                }
                if candidate
                    .required_member_acceptances
                    .contains(&self.device_id)
                {
                    fencebuild::sign_fence_member_acceptance(&mut signed, &self.signing_key)?;
                }
                let merged_copy = fencebuild::union_fence_copies(&signed, &merged);
                self.apply_proposal_copy(&mut guard, &merged_copy, now)
                    .await?;
                let peers = self.peers_to_sync_locked(&guard);
                let group_id = ledger.group_id().to_owned();
                self.spawn_push(peers, group_id, vec![merged_copy], Vec::new());
            }
        }
        // Refresh the candidate after merging.
        let next_ledger = guard.ledger.clone().unwrap_or(ledger);
        let copies: Vec<FenceRecord> = next_ledger
            .fences()
            .into_iter()
            .filter(|f| f.id == fence_id)
            .collect();
        let merged = copies.iter().skip(1).fold(copies[0].clone(), |acc, copy| {
            fencebuild::union_fence_copies(&acc, copy)
        });
        let candidate = fencebuild::inspect_candidate(&next_ledger, &merged, now)?;
        let applied = candidate.applied;
        Ok(co_sign_response(
            fence_id, &merged, &candidate, true, applied,
        ))
    }

    async fn apply_proposal_copy(
        &self,
        guard: &mut Inner,
        copy: &FenceRecord,
        now: u64,
    ) -> Result<(), HostlessError> {
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let mut next = ledger.clone();
        let existing: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|f| f.id == copy.id)
            .collect();
        let mut merged = copy.clone();
        for old in &existing {
            merged = fencebuild::union_fence_copies(&merged, old);
        }
        if existing
            .iter()
            .all(|old| !fencebuild::same_fence_copy(old, &merged))
        {
            next.insert_fence(merged)?;
        }
        self.persist_after_action(guard, &next).await?;
        guard.ledger = Some(next);
        let _ = now;
        Ok(())
    }

    /// `POST /api/group/proposals/:id/withdraw` (admin, proposer/eligible).
    pub async fn withdraw_proposal(&self, fence_id: &str) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can withdraw a proposal",
            ));
        }
        let copies: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|f| f.id == fence_id)
            .collect();
        if copies.is_empty() {
            return Err(HostlessError::new(
                "no_such_proposal",
                "no such fence proposal",
            ));
        }
        let resolved = ledger.resolve()?;
        if resolved.chain.contains(&fence_id.to_owned()) {
            return Err(HostlessError::new(
                "already_published",
                "the fence is already canonical",
            ));
        }
        let merged = copies.iter().skip(1).fold(copies[0].clone(), |acc, copy| {
            fencebuild::union_fence_copies(&acc, copy)
        });
        let candidate = fencebuild::inspect_candidate(&ledger, &merged, now)?;
        let meta = guard
            .node
            .proposals
            .get(fence_id)
            .cloned()
            .unwrap_or_default();
        if !candidate.eligible.contains(&self.device_id) && meta.proposed_by != self.device_id {
            return Err(HostlessError::new(
                "not_eligible",
                "this machine cannot withdraw the proposal",
            ));
        }
        guard.node.withdrawn.insert(fence_id.to_owned(), now);
        if let Some(meta) = guard.node.proposals.get_mut(fence_id) {
            meta.withdrawn = true;
        }
        let ledger_now = guard.ledger.clone().unwrap_or(ledger);
        self.store.save(&ledger_now)?;
        self.node_store.save_node(&guard.node)?;
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger_now.group_id().to_owned();
        drop(guard);
        self.spawn_withdraw(peers, group_id, fence_id);
        Ok(json!({ "withdrawn": true, "proposal_id": fence_id }))
    }

    /// `POST /api/group/proposals/:id/decline` (target-local).
    pub async fn decline_proposal(&self, fence_id: &str) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.members.iter().any(|m| m == &self.device_id) {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not a member of the group",
            ));
        }
        let copies: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|f| f.id == fence_id)
            .collect();
        if copies.is_empty() {
            return Err(HostlessError::new(
                "no_such_proposal",
                "no such fence proposal",
            ));
        }
        let merged = copies.iter().skip(1).fold(copies[0].clone(), |acc, copy| {
            fencebuild::union_fence_copies(&acc, copy)
        });
        let candidate = fencebuild::inspect_candidate(&ledger, &merged, now)?;
        if !candidate.required_acceptances.contains(&self.device_id) {
            return Err(HostlessError::new(
                "not_target",
                "this proposal does not ask this machine to accept",
            ));
        }
        guard
            .node
            .proposals
            .entry(fence_id.to_owned())
            .or_default()
            .declined = true;
        let ledger_now = guard.ledger.clone().unwrap_or(ledger);
        self.store.save(&ledger_now)?;
        self.node_store.save_node(&guard.node)?;
        Ok(json!({ "declined": true, "proposal_id": fence_id }))
    }

    /// `POST /api/group/pair/redeem`: accept the pending promotion bound to a one-time pairing
    /// code. The code is correlation/delivery UX only (never authority): the proposal must still
    /// name this device as its target and pass the normal acceptance checks.
    pub async fn pair_redeem(&self, code: &str) -> Result<Value, HostlessError> {
        let code = code.trim();
        if code.is_empty() || code.chars().count() > 32 {
            return Err(HostlessError::new(
                "invalid_code",
                "the pairing code is malformed",
            ));
        }
        let action = self.action.lock().await;
        let now = self.now();
        let (fence_id, live, ledger) = {
            let guard = self.inner.lock().await;
            let Some(ledger) = guard.ledger.clone() else {
                return Err(HostlessError::new(
                    "not_joined",
                    "this machine is not in a group",
                ));
            };
            let live = ledger.live(now)?;
            let resolved = ledger.resolve()?;
            if !resolved.consumed_ops.is_empty() {
                return Err(HostlessError::new(
                    "admin_conflict",
                    "admin changes are paused while conflicting admin fences exist; anchor recovery resolves it",
                ));
            }
            let mut matched: Option<(String, u64)> = None;
            for (meta_id, meta) in &guard.node.proposals {
                if meta.pairing_code.as_deref() != Some(code) {
                    continue;
                }
                if meta.expires_at_ms > 0 && now > meta.expires_at_ms {
                    continue;
                }
                let copies: Vec<FenceRecord> = ledger
                    .fences()
                    .into_iter()
                    .filter(|fence| &fence.id == meta_id)
                    .collect();
                if copies.is_empty() {
                    continue;
                }
                let merged = copies.iter().skip(1).fold(copies[0].clone(), |acc, copy| {
                    fencebuild::union_fence_copies(&acc, copy)
                });
                let Ok(candidate) = fencebuild::inspect_candidate(&ledger, &merged, now) else {
                    continue;
                };
                if candidate
                    .required_acceptances
                    .iter()
                    .any(|device| device == &self.device_id)
                {
                    matched = Some((meta_id.clone(), meta.expires_at_ms));
                    break;
                }
            }
            let Some((fence_id, _)) = matched else {
                return Err(HostlessError::new(
                    "invalid_code",
                    "no pending promotion matches this pairing code for this machine",
                ));
            };
            (fence_id, live, ledger)
        };
        let _ = (live, ledger);
        drop(action);
        self.accept_proposal(&fence_id).await
    }

    /// `POST /api/group/proposals/export`: one proposal blob for offline admin exchange.
    pub async fn export_proposal(&self, fence_id: &str) -> Result<Value, HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can export a proposal",
            ));
        }
        let copies: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|f| f.id == fence_id)
            .collect();
        if copies.is_empty() {
            return Err(HostlessError::new(
                "no_such_proposal",
                "no such fence proposal",
            ));
        }
        let merged = copies.iter().skip(1).fold(copies[0].clone(), |acc, copy| {
            fencebuild::union_fence_copies(&acc, copy)
        });
        let candidate = fencebuild::inspect_candidate(ledger, &merged, now)?;
        let meta = guard
            .node
            .proposals
            .get(fence_id)
            .cloned()
            .unwrap_or_default();
        let expires_ms = if meta.expires_at_ms > 0 {
            meta.expires_at_ms
        } else {
            merged.as_of_ms.saturating_add(PROPOSAL_TTL_MS)
        };
        let envelope = json!({
            "v": 1,
            "kind": "fence_proposal",
            "group_id": ledger.group_id(),
            "fence": merged,
        });
        Ok(json!({
            "proposal_id": fence_id,
            "kind": "fence_proposal",
            "blob": encode_blob(&envelope),
            "collected_signers": candidate.collected_signers,
            "missing_signers": candidate.missing_signers,
            "expires_ms": expires_ms,
        }))
    }

    /// `POST /api/group/proposals/import`: merge an offline proposal/signature blob.
    pub async fn import_proposal(&self, body: &Value) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let Some(blob) = body.get("blob").and_then(Value::as_str) else {
            return Err(HostlessError::new(
                "invalid_blob",
                "the import body needs a `blob` string",
            ));
        };
        let value = decode_blob(blob).map_err(|_| {
            HostlessError::new("invalid_blob", "the blob is not a proposal envelope")
        })?;
        let fence_value = value.get("fence").cloned().unwrap_or(value);
        let fence: FenceRecord = serde_json::from_value(fence_value).map_err(|_| {
            HostlessError::new("invalid_blob", "the blob carries no valid fence proposal")
        })?;
        fence.verify_envelope()?;
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        if fence.group_id != ledger.group_id() {
            return Err(HostlessError::new(
                "wrong_group",
                "the proposal belongs to another group",
            ));
        }
        if !ledger.resolve()?.consumed_ops.is_empty() {
            return Err(HostlessError::new(
                "admin_conflict",
                "admin changes are paused while conflicting admin fences exist; anchor recovery resolves it",
            ));
        }
        let existing: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|f| f.id == fence.id)
            .collect();
        let mut merged = fence.clone();
        for old in &existing {
            merged = fencebuild::union_fence_copies(&merged, old);
        }
        if let Err(error) = merged.verify_envelope() {
            return Err(HostlessError::new("invalid_blob", error.detail));
        }
        let mut next = ledger.clone();
        if existing
            .iter()
            .all(|old| !fencebuild::same_fence_copy(old, &merged))
        {
            next.insert_fence(merged.clone())?;
        }
        let candidate = fencebuild::inspect_candidate(&next, &merged, now)?;
        if !candidate.valid_body {
            let code = candidate
                .blocked_reason
                .clone()
                .or_else(|| candidate.reason.clone())
                .unwrap_or_else(|| "snapshot_mismatch".to_owned());
            return Err(map_candidate_error(&code));
        }
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        drop(guard);
        self.spawn_push(peers, group_id, vec![merged.clone()], Vec::new());
        let candidate = fencebuild::inspect_candidate(
            &self.inner.lock().await.ledger.clone().unwrap_or(ledger),
            &merged,
            now,
        )?;
        let target_accepted =
            candidate.required_acceptances.is_empty() || candidate.missing_acceptances.is_empty();
        Ok(json!({
            "proposal_id": merged.id,
            "kind": "fence_proposal",
            "state": candidate_state_name(&candidate, now, merged.as_of_ms.saturating_add(PROPOSAL_TTL_MS)),
            "collected_signers": candidate.collected_signers,
            "missing_signers": candidate.missing_signers,
            "target_accepted": target_accepted,
            "applied": candidate.applied,
            "needs_my_signature": candidate.missing_signers.contains(&self.device_id),
        }))
    }

    // ── Recovery ───────────────────────────────────────────────────────────────────────────

    /// `POST /api/group/recovery/export`: canonical head + chain proof (fences and stored
    /// operations) for the offline anchor tool.
    pub async fn recovery_export(&self) -> Result<Value, HostlessError> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state to export",
            ));
        };
        let live = ledger.live(now)?;
        let resolved = ledger.resolve()?;
        let joined = live.snapshot.members.iter().any(|m| m == &self.device_id);
        let envelope = json!({
            "v": 1,
            "kind": "recovery_head",
            "group_id": ledger.group_id(),
            "group_name": live.snapshot.name,
            "anchor_pubkey": live.snapshot.anchor_pubkey,
            "fence": live.head,
            "genesis": ledger.genesis(),
            "fences": ledger.fences(),
            // P1-3: a head fence may carry operations (for example a token_revoke folded by an
            // epoch-bump fence). The anchor tool re-validates the head from the proof, so the
            // page blob must carry the stored operations too; otherwise it resolves to genesis.
            "ops": ledger.ops(),
            "chain": resolved.chain,
            "created_ms": now,
        });
        Ok(json!({
            "blob": encode_blob(&envelope),
            "kind": "recovery_head",
            "created_ms": now,
            "head": {
                "fence_id": live.head.id,
                "generation": live.head.generation,
                "epoch": live.snapshot.epoch,
                "group_id": ledger.group_id(),
                "group_name": live.snapshot.name,
                "verified": joined,
            },
            "anchor_pubkey": live.snapshot.anchor_pubkey,
            "group": { "id": ledger.group_id(), "name": live.snapshot.name },
        }))
    }

    /// Bounded canonical-chain fence records for caller-side direct-MCP epoch proofs (R5).
    ///
    /// Returns the canonical chain's fence records (genesis excluded), newest last, at most 64,
    /// with all stored signatures/acceptances merged into each copy. `upto_epoch` is the caller's
    /// current epoch; fences with a larger snapshot epoch are not offered (0 means "no upper
    /// bound"). A lagging target merges these as an epoch proof before admission; targets that
    /// are too far behind to validate a fence fall back to ordinary sync.
    pub async fn epoch_proof_records(
        &self,
        upto_epoch: u64,
    ) -> Result<Vec<FenceRecord>, HostlessError> {
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        let resolved = ledger.resolve()?;
        let copies = ledger.fences();
        let mut out: Vec<FenceRecord> = Vec::new();
        for id in resolved.chain.iter().skip(1) {
            let Some(record) = copies
                .iter()
                .filter(|copy| &copy.id == id)
                .cloned()
                .reduce(|left, right| fencebuild::union_fence_copies(&left, &right))
            else {
                continue;
            };
            if upto_epoch > 0 && record.snapshot.epoch > upto_epoch {
                continue;
            }
            out.push(record);
        }
        if out.len() > 64 {
            out.drain(..out.len() - 64);
        }
        Ok(out)
    }

    /// `POST /api/group/recovery/import`: import an anchor recovery fence (or body awaiting
    /// acceptances/anchor signature). Any local page may import, including a removed device.
    pub async fn recovery_import(&self, body: &Value) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let envelope = match body.get("blob").and_then(Value::as_str) {
            Some(blob) => decode_blob(blob).map_err(|_| {
                HostlessError::new(
                    "invalid_recovery_blob",
                    "the blob is not valid base64url JSON",
                )
            })?,
            None => body.clone(),
        };
        let (fence_value, proof_value) = if let Some(fence) = envelope.get("fence") {
            (fence.clone(), envelope.get("proof").cloned())
        } else if envelope.get("snapshot").is_some() {
            (envelope.clone(), None)
        } else {
            return Err(HostlessError::new(
                "invalid_recovery_blob",
                "the blob carries no recovery fence",
            ));
        };
        let fence: FenceRecord = serde_json::from_value(fence_value).map_err(|_| {
            HostlessError::new("invalid_recovery_blob", "the recovery fence is malformed")
        })?;
        if fence.reason != FenceReason::Recovery || fence.kind != FenceKind::Fence {
            return Err(HostlessError::new(
                "invalid_recovery_blob",
                "the fence is not an anchor recovery fence",
            ));
        }
        let mut guard = self.inner.lock().await;
        // A recovery export blob carries genesis + fences as proof; a removed device that kept its
        // ledger can verify the chain directly, and a fresh device can rebuild it from the proof.
        let proof_genesis: Option<FenceRecord> = envelope
            .get("genesis")
            .cloned()
            .or_else(|| proof_value.as_ref().and_then(|p| p.get("genesis").cloned()))
            .and_then(|value| serde_json::from_value(value).ok());
        let proof_fences: Vec<FenceRecord> = envelope
            .get("fences")
            .cloned()
            .or_else(|| proof_value.as_ref().and_then(|p| p.get("fences").cloned()))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        // P1-3: ops-bearing heads (for example token_revoke + epoch bump) cannot be re-validated
        // without the operations their fences reference. `anchor-verify --import-out` wrappers and
        // page recovery exports carry them as `ops`; older op-free blobs omit the field.
        let proof_ops: Vec<OpRecord> = match envelope
            .get("ops")
            .cloned()
            .or_else(|| proof_value.as_ref().and_then(|p| p.get("ops").cloned()))
        {
            None | Some(Value::Null) => Vec::new(),
            Some(value) => serde_json::from_value(value).map_err(|_| {
                HostlessError::new(
                    "invalid_recovery_blob",
                    "the recovery proof operations are malformed",
                )
            })?,
        };
        let base_ledger = match (&guard.ledger, &proof_genesis, &fence) {
            (Some(ledger), _, _) => ledger.clone(),
            (None, Some(genesis), _) => {
                if genesis.group_id != fence.group_id {
                    return Err(HostlessError::new(
                        "wrong_group",
                        "the recovery proof names another group",
                    ));
                }
                let mut restored = Ledger::new(genesis.clone())?;
                for copy in &proof_fences {
                    if copy.id != genesis.id && copy.group_id == genesis.group_id {
                        let _ = restored.insert_fence(copy.clone());
                    }
                }
                restored
            }
            (None, None, _) => {
                return Err(HostlessError::new(
                    "invalid_recovery_blob",
                    "this machine has no group state and the blob carries no chain proof",
                ))
            }
        };
        if fence.group_id != base_ledger.group_id() {
            return Err(HostlessError::new(
                "wrong_group",
                "the recovery fence belongs to another group",
            ));
        }
        // Insert proof fences so a stale/removed device can verify prev_fence.
        let mut base = base_ledger.clone();
        for op in &proof_ops {
            base.insert_op(op.clone()).map_err(|error| {
                HostlessError::new(
                    "invalid_recovery_blob",
                    format!("the recovery proof operations are invalid: {error}"),
                )
            })?;
        }
        for copy in &proof_fences {
            if copy.id == base_ledger.genesis_id() || copy.group_id != base.group_id() {
                continue;
            }
            let _ = base.insert_fence(copy.clone());
        }
        // A fresh device keeps the signed chain proof with the pending body: `recovery_accept`
        // must be able to rebuild the base chain before it can sign its own acceptance (P5).
        let proof_records: Vec<Value> = if guard.ledger.is_none() {
            let mut values: Vec<Value> = Vec::new();
            if let Some(genesis) = &proof_genesis {
                if genesis.reason == FenceReason::Genesis && genesis.kind == FenceKind::Genesis {
                    if let Ok(value) = serde_json::to_value(genesis) {
                        values.push(value);
                    }
                }
            }
            for copy in &proof_fences {
                if copy.id == proof_genesis.as_ref().map(|g| g.id.as_str()).unwrap_or("") {
                    continue;
                }
                if let Ok(value) = serde_json::to_value(copy) {
                    values.push(value);
                }
            }
            values
        } else {
            Vec::new()
        };
        if guard.ledger.is_none() && proof_genesis.is_some() {
            // The proof rebuilt the chain; keep it as the base only if the recovery fence extends it.
        }
        let resolved = base.resolve()?;
        if resolved.chain.contains(&fence.id) {
            return Err(HostlessError::new(
                "already_applied",
                "this recovery fence is already canonical",
            ));
        }
        // Design §6.2: a valid anchor recovery fence wins over concurrent admin fences at the same
        // generation and re-folds an applied conflicting branch; it may name the canonical head or
        // any fence on this machine's canonical chain as `prev_fence`. A fence naming a losing or
        // unknown branch is invalid (the anchor runbook imports the honest head first), which the
        // canonical resolve below enforces: the fence must become part of the chain.
        let prev_known = fence
            .prev_fence
            .as_deref()
            .is_some_and(|prev| resolved.chain.iter().any(|id| id == prev));
        if !prev_known {
            return Err(HostlessError::new(
                "stale_prev_fence",
                "the recovery fence names a previous fence that is not on this machine's canonical chain; sync or import the honest head first",
            ));
        }
        // A recovery fence older than the canonical head can only win if it is at the head's
        // generation or the next one and anchor-preferred; the insert+resolve check below decides.
        let newer_recovery_pending = fence.generation.saturating_add(1) < resolved.head.generation;
        // Pending recovery replace/merge rules.
        let pending_fence: Option<FenceRecord> = guard
            .node
            .pending_recovery
            .as_ref()
            .and_then(|pending| serde_json::from_value(pending.fence.clone()).ok());
        let merged_fence = match pending_fence {
            Some(existing) if existing.id == fence.id => {
                fencebuild::union_fence_copies(&fence, &existing)
            }
            Some(existing) if existing.id != fence.id => {
                return Err(HostlessError::new(
                    "recovery_already_pending",
                    "a different recovery fence is already pending",
                ));
            }
            _ => fence.clone(),
        };
        // Inspect against the fence the recovery names (a same-generation branch or an ancestor),
        // not against the current head, which may be past it or on the conflicting branch.
        let inspect_base =
            recovery_inspect_base(&base, &merged_fence).unwrap_or_else(|_| base.clone());
        let candidate = fencebuild::inspect_candidate(&inspect_base, &merged_fence, now)?;
        if !candidate.valid_body {
            let code = candidate
                .blocked_reason
                .clone()
                .or_else(|| candidate.reason.clone())
                .unwrap_or_else(|| "invalid_recovery_blob".to_owned());
            return Err(map_candidate_error(&code));
        }
        // P1-3: keep the proof's operations with the pending body so a later `recovery_accept`
        // can rebuild an ops-bearing base chain and re-import with the same proof.
        let pending_ops: Vec<Value> = proof_ops
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(HostlessError::internal)?;
        let pending = PendingRecovery {
            fence: serde_json::to_value(&merged_fence).map_err(HostlessError::internal)?,
            proof: proof_records,
            ops: pending_ops,
            imported_ms: now,
        };
        let ready = candidate.ready;
        if ready {
            if newer_recovery_pending {
                return Err(HostlessError::new(
                    "stale_prev_fence",
                    "the recovery fence is older than this machine's canonical chain; sync the honest head and re-sign",
                ));
            }
            // Apply: insert recovery fence into the base ledger, confirm canonical (anchor wins
            // over concurrent admin fences at the same generation; an applied conflicting branch
            // is retracted by the resolve), persist.
            let mut next = base.clone();
            next.insert_fence(merged_fence.clone())?;
            let next_resolved = next.resolve()?;
            if !next_resolved.chain.contains(&merged_fence.id) {
                return Err(HostlessError::new(
                    "stale_prev_fence",
                    "the recovery fence did not become canonical (a competing anchor recovery wins or the chain moved past it); sync the honest head and re-sign",
                ));
            }
            let next_live = next.live(now)?;
            let mut doc = guard.node.clone();
            doc.pending_recovery = None;
            doc.last_recovery = Some(RecoveryRecord {
                fence_id: merged_fence.id.clone(),
                epoch: merged_fence.snapshot.epoch,
                applied_ms: now,
            });
            let joined = next_live
                .snapshot
                .members
                .iter()
                .any(|m| m == &self.device_id);
            if joined {
                doc.left_ms = None;
                doc.removed_ms = None;
            } else if doc.left_ms.is_none() && doc.removed_ms.is_none() {
                doc.removed_ms = Some(now);
            }
            doc.withdrawn.remove(&merged_fence.id);
            let group_id = next.group_id().to_owned();
            self.persist_ledger_and_node(&next, &doc)?;
            guard.node = doc;
            guard.ledger = Some(next);
            let total_peers = next_live
                .snapshot
                .members
                .iter()
                .filter(|m| *m != &self.device_id)
                .count();
            let peers = self.peers_to_sync_locked(&guard);
            drop(guard);
            self.spawn_push(peers, group_id, vec![merged_fence.clone()], Vec::new());
            let state = if joined { "applied" } else { "not_included" };
            return Ok(json!({
                "applied": true,
                "state": state,
                "fence_id": merged_fence.id,
                "generation": merged_fence.generation,
                "epoch": merged_fence.snapshot.epoch,
                "group": { "id": merged_fence.group_id, "name": merged_fence.snapshot.name },
                "joined": joined,
                "removed": !joined,
                "needs_acceptance_from": [],
                "sync": { "state": "stale", "reachable_peers": 0, "total_peers": total_peers },
                "message": if joined { Value::Null } else { json!("This machine is not in the recovered member set.") },
            }));
        }
        // Not ready: keep the body pending for acceptances/anchor signature.
        let mut doc = guard.node.clone();
        doc.pending_recovery = Some(pending);
        self.node_store.save_node(&doc)?;
        guard.node = doc;
        if proof_genesis.is_some() && guard.ledger.is_none() {
            // Do not persist a rebuilt chain before the recovery fence applies; the pending body
            // keeps the proof for the accept/import round.
        }
        let needs: Vec<Value> = candidate
            .missing_acceptances
            .iter()
            .map(|device| json!({ "id": device, "name": Self::member_name(&guard.node, device) }))
            .collect();
        let state = if candidate.missing_acceptances.is_empty() {
            "awaiting_anchor"
        } else {
            "awaiting_acceptance"
        };
        Ok(json!({
            "applied": false,
            "state": state,
            "fence_id": merged_fence.id,
            "generation": merged_fence.generation,
            "epoch": merged_fence.snapshot.epoch,
            "needs_acceptance_from": needs,
            "anchor_signed": candidate.anchor_signed,
            "joined": false,
        }))
    }

    /// `POST /api/group/recovery/accept`: sign this device's acceptance for a pending recovery.
    pub async fn recovery_accept(&self, fence_id: &str) -> Result<Value, HostlessError> {
        let action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(pending) = guard.node.pending_recovery.clone() else {
            return Err(HostlessError::new(
                "no_such_fence",
                "no recovery fence is pending on this machine",
            ));
        };
        let mut fence: FenceRecord =
            serde_json::from_value(pending.fence.clone()).map_err(|_| {
                HostlessError::new(
                    "invalid_recovery_blob",
                    "the pending recovery fence is malformed",
                )
            })?;
        if fence.id != fence_id {
            return Err(HostlessError::new(
                "no_such_fence",
                "no such pending recovery fence",
            ));
        }
        // P5: a fresh device that imported a recovery naming it holds no ledger yet, only the
        // pending body and the signed chain proof. Rebuild the base chain from the proof so the
        // device can verify `prev_fence`, inspect the body and sign its acceptance.
        let proof_records = pending.proof.clone();
        let pending_ops_values = pending.ops.clone();
        let pending_ops: Vec<OpRecord> = pending
            .ops
            .iter()
            .cloned()
            .map(serde_json::from_value)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| {
                HostlessError::new(
                    "invalid_recovery_blob",
                    "the pending recovery proof operations are malformed",
                )
            })?;
        let ledger = match guard.ledger.clone() {
            Some(mut ledger) => {
                // Keep the pending wrapper's operations available for `prev_fence` verification
                // and for the re-import below; duplicate insertions are idempotent.
                for op in &pending_ops {
                    ledger.insert_op(op.clone()).map_err(|error| {
                        HostlessError::new(
                            "invalid_recovery_blob",
                            format!("the pending recovery proof operations are invalid: {error}"),
                        )
                    })?;
                }
                ledger
            }
            None => {
                let records: Vec<FenceRecord> = proof_records
                    .iter()
                    .filter_map(|value| serde_json::from_value::<FenceRecord>(value.clone()).ok())
                    .collect();
                let genesis = records
                    .iter()
                    .find(|record| {
                        record.reason == FenceReason::Genesis && record.kind == FenceKind::Genesis
                    })
                    .cloned();
                let Some(genesis) = genesis else {
                    return Err(HostlessError::new(
                        "invalid_recovery_blob",
                        "this machine has no verified chain head and the pending recovery carries no chain proof",
                    ));
                };
                let mut rebuilt = Ledger::new(genesis.clone()).map_err(|_| {
                    HostlessError::new(
                        "invalid_recovery_blob",
                        "the recovery chain proof genesis is invalid",
                    )
                })?;
                for op in &pending_ops {
                    rebuilt.insert_op(op.clone()).map_err(|error| {
                        HostlessError::new(
                            "invalid_recovery_blob",
                            format!("the pending recovery proof operations are invalid: {error}"),
                        )
                    })?;
                }
                for copy in records {
                    if copy.id != genesis.id {
                        let _ = rebuilt.insert_fence(copy);
                    }
                }
                if rebuilt.group_id() != fence.group_id {
                    return Err(HostlessError::new(
                        "wrong_group",
                        "the recovery proof names another group than the recovery fence",
                    ));
                }
                rebuilt
            }
        };
        let resolved_now = ledger.resolve()?;
        let prev_known = fence
            .prev_fence
            .as_deref()
            .is_some_and(|prev| resolved_now.chain.iter().any(|id| id == prev));
        if !prev_known {
            return Err(HostlessError::new(
                "stale_prev_fence",
                "the pending recovery fence names a previous fence that is not on this machine's canonical chain; import the honest head first",
            ));
        }
        // Inspect/sign against the fence the recovery names (P5 re-fold), not the current head.
        let inspect_base =
            recovery_inspect_base(&ledger, &fence).unwrap_or_else(|_| ledger.clone());
        let prev_head = inspect_base.resolve()?.head;
        let candidate = fencebuild::inspect_candidate(&inspect_base, &fence, now)?;
        if !candidate.valid_body {
            let code = candidate
                .blocked_reason
                .clone()
                .or(candidate.reason.clone())
                .unwrap_or_else(|| "invalid_recovery_blob".to_owned());
            return Err(map_candidate_error(&code));
        }
        if candidate.applied {
            return Ok(
                json!({ "accepted": true, "already": true, "fence_id": fence.id, "state": "applied", "applied": true }),
            );
        }
        if !candidate
            .required_acceptances
            .contains(&self.device_id.to_owned())
        {
            return Err(HostlessError::new(
                "not_in_recovery",
                "this machine is not required to accept this recovery fence",
            ));
        }
        if candidate.collected_acceptances.contains(&self.device_id) {
            return Ok(
                json!({ "accepted": true, "already": true, "fence_id": fence.id, "state": "awaiting_acceptance", "applied": false }),
            );
        }
        let changed = fencebuild::sign_recovery_body(
            &self.signing_key,
            &mut fence,
            &prev_head.snapshot.admins,
            &prev_head.snapshot.members,
        )?;
        if !changed {
            return Err(HostlessError::new(
                "not_in_recovery",
                "this machine is not named in the recovery fence",
            ));
        }
        let mut doc = guard.node.clone();
        doc.pending_recovery = Some(PendingRecovery {
            fence: serde_json::to_value(&fence).map_err(HostlessError::internal)?,
            proof: pending.proof,
            ops: pending.ops,
            imported_ms: pending.imported_ms,
        });
        self.node_store.save_node(&doc)?;
        guard.node = doc;
        let candidate = fencebuild::inspect_candidate(&inspect_base, &fence, now)?;
        let needs: Vec<Value> = candidate
            .missing_acceptances
            .iter()
            .map(|device| json!({ "id": device, "name": Self::member_name(&guard.node, device) }))
            .collect();
        if candidate.ready {
            drop(guard);
            drop(action);
            let mut import_body = json!({ "fence": fence });
            if let Some(first) = proof_records.first() {
                let rest: Vec<Value> = proof_records.iter().skip(1).cloned().collect();
                import_body["proof"] = json!({ "genesis": first, "fences": rest });
            }
            if !pending_ops_values.is_empty() {
                import_body["ops"] = json!(pending_ops_values);
            }
            let applied = self.recovery_import(&import_body).await?;
            return Ok(json!({
                "accepted": true,
                "fence_id": fence_id,
                "state": applied["state"],
                "joined": applied["joined"],
                "applied": applied["applied"],
                "sync": applied["sync"],
                "needs_acceptance_from": needs,
            }));
        }
        Ok(json!({
            "accepted": true,
            "fence_id": fence_id,
            "state": if candidate.missing_acceptances.is_empty() { "awaiting_anchor" } else { "awaiting_acceptance" },
            "applied": false,
            "missing_acceptance": needs,
            "anchor_signed": candidate.anchor_signed,
        }))
    }

    // ── Rename / epoch / compact / policy / tokens ────────────────────────────────────────

    /// `POST /api/group/rename`: `settings.rename` operation.
    pub async fn rename(&self, name: &str) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can rename the group",
            ));
        }
        ensure_live_op_room(&live)?;
        let op = fencebuild::build_rename_op(
            &self.signing_key,
            ledger.group_id(),
            &live.head.id,
            &[],
            name,
        )?;
        let mut next = ledger.clone();
        next.insert_op(op.clone())?;
        let next_live = next.live(now)?;
        if next_live.rejected_ops.contains_key(&op.id) {
            let reason = next_live
                .rejected_ops
                .get(&op.id)
                .cloned()
                .unwrap_or_default();
            return Err(map_reducer_reason(&reason));
        }
        let renamed = next_live.snapshot.name.clone();
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, Vec::new(), vec![op]);
        drop(guard);
        Ok(json!({
            "ok": true,
            "name": renamed,
            "state": "applied",
            "pending_sync": live.snapshot.members.len() > 1,
        }))
    }

    /// `POST /api/group/epoch/bump`.
    pub async fn epoch_bump(&self) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can advance the token epoch",
            ));
        }
        let result = self
            .propose_change_locked(
                &mut guard,
                &ledger,
                &live,
                FenceChange::EpochBump,
                now,
                None,
            )
            .await?;
        Ok(epoch_bump_response(result))
    }

    /// `POST /api/group/compact`.
    pub async fn compact(&self) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can compact the group state",
            ));
        }
        let result = self
            .propose_change_locked(&mut guard, &ledger, &live, FenceChange::Compact, now, None)
            .await?;
        Ok(epoch_bump_response(result))
    }

    /// `POST /api/group/policy` (reserved; policy fence, bumps epoch).
    pub async fn policy(&self, body: &Value) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can change policy",
            ));
        }
        let policy_value = body.get("policy").cloned().unwrap_or(body.clone());
        let mut policy = live.snapshot.policy.clone();
        if let Some(allowed) = policy_value
            .get("member_page_destructive")
            .and_then(Value::as_bool)
        {
            policy.allow_member_destructive = allowed;
        }
        if let Some(ttl_s) = policy_value.get("invite_ttl_s").and_then(Value::as_u64) {
            policy.invite_ttl_ms = ttl_s.saturating_mul(1000);
        }
        policy.validate()?;
        let result = self
            .propose_change_locked(
                &mut guard,
                &ledger,
                &live,
                FenceChange::Policy { policy },
                now,
                None,
            )
            .await?;
        Ok(epoch_bump_response(result))
    }

    /// `POST /api/group/tokens`: mint one fleet token (explicit non-empty `device_ids`).
    pub async fn mint_token(&self, body: &Value) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can mint tokens",
            ));
        }
        ensure_live_op_room(&live)?;
        let name = body
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let name = crate::group::fence::normalize_token_name(name).ok_or_else(|| {
            HostlessError::new(
                "invalid_name",
                "the token name must be 1-80 printable characters",
            )
        })?;
        let device_ids_raw = body
            .get("device_ids")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if device_ids_raw.is_empty() {
            return Err(HostlessError::new(
                "explicit_scope_required",
                "choose at least one machine; the all-machines scope is retired",
            ));
        }
        let mut device_ids: Vec<String> = Vec::new();
        for value in device_ids_raw {
            let Some(id) = value.as_str() else {
                return Err(HostlessError::new(
                    "invalid_request",
                    "device_ids must be 64-hex strings",
                ));
            };
            if !is_hex_id(id) || !live.snapshot.members.iter().any(|m| m == id) {
                return Err(HostlessError::new(
                    "unknown_device",
                    "a token may scope only current members",
                ));
            }
            if !device_ids.iter().any(|existing| existing == id) {
                device_ids.push(id.to_owned());
            }
        }
        device_ids.sort();
        let allow_destructive = body
            .get("allow_destructive")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let tools: Vec<String> = match body.get("tools").and_then(Value::as_array) {
            Some(values) if !values.is_empty() => {
                let mut tools: Vec<String> = values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|tool| !tool.is_empty())
                    .map(str::to_owned)
                    .collect();
                tools.sort();
                tools.dedup();
                tools
            }
            _ => {
                let mut tools: Vec<String> = summrise_core::registry::CAPABILITIES
                    .iter()
                    .flat_map(|capability| capability.tools.iter())
                    .map(|tool| tool.name.to_owned())
                    .collect();
                tools.sort();
                tools.dedup();
                tools
            }
        };
        if tools.is_empty() {
            return Err(HostlessError::new(
                "invalid_request",
                "the token tool scope must not be empty",
            ));
        }
        let expires_at_ms = match body.get("expires_in_s").and_then(Value::as_u64) {
            Some(seconds) => {
                if seconds == 0 {
                    return Err(HostlessError::new(
                        "invalid_request",
                        "expires_in_s must be positive",
                    ));
                }
                Some(now.saturating_add(seconds.min(365 * 24 * 60 * 60).saturating_mul(1000)))
            }
            None => None,
        };
        let token = format!("srm_{}", fencebuild::random_hex_32());
        let token_hash = protocol::sha256_hex_str(token.as_bytes());
        let token_id = fencebuild::random_hex_32();
        // The reducer validates `token_mint` device_ids against `work.members`, so a mint scoped to
        // a member who joined in the current fence context must be causally after that member's
        // `member_add`. Without the parent, the random mint record id can sort before the add and
        // the mint is refused `token_scope_not_member` (mapped to `invalid_token`).
        let parents = member_add_parents_for(&ledger, &live, device_ids.iter().map(String::as_str));
        let op = fencebuild::build_token_mint_op(
            &self.signing_key,
            ledger.group_id(),
            &live.head.id,
            &parents,
            &token_id,
            &token_hash,
            &name,
            &device_ids,
            &tools,
            allow_destructive,
            expires_at_ms,
        )?;
        let mut next = ledger.clone();
        next.insert_op(op.clone())?;
        let next_live = next.live(now)?;
        if next_live.rejected_ops.contains_key(&op.id) {
            let reason = next_live
                .rejected_ops
                .get(&op.id)
                .cloned()
                .unwrap_or_default();
            return Err(map_reducer_reason(&reason));
        }
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, Vec::new(), vec![op]);
        drop(guard);
        Ok(json!({
            "token": token,
            "token_record": {
                "id": token_id,
                "name": name,
                "kind": "fleet",
                "device_ids": device_ids,
                "allow_destructive": allow_destructive,
                "tools": tools,
                "expires_at_ms": expires_at_ms,
                "epoch": live.snapshot.epoch,
                "created_ms": now,
            },
            "state": "applied",
            "pending_sync": live.snapshot.members.len() > 1,
        }))
    }

    /// `DELETE /api/group/tokens/:id`.
    pub async fn revoke_token(&self, token_id: &str) -> Result<Value, HostlessError> {
        let _action = self.action.lock().await;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine is not in a group",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.admins.iter().any(|a| a == &self.device_id) {
            return Err(HostlessError::new(
                "admin_required",
                "only a group admin can revoke tokens",
            ));
        }
        if live
            .snapshot
            .revocations
            .iter()
            .any(|rev| rev.token_id == token_id)
        {
            return Ok(json!({ "revoked": true, "id": token_id, "already": true }));
        }
        if !live
            .snapshot
            .tokens
            .iter()
            .any(|token| token.id == token_id)
        {
            return Err(HostlessError::new(
                "no_such_token",
                "no such token in the current state",
            ));
        }
        ensure_live_op_room(&live)?;
        // B2/B4: cite the mint as the revoke's causal parent only while that mint is a live
        // applied operation at the current head. A fence (compact/admin change) folds the mint
        // into the base snapshot: the token is then part of the snapshot and the revoke must apply
        // directly over it with no parent, otherwise the reducer marks the revoke pending (its
        // parent is outside the head's operation set) and the token stays live.
        let applied: BTreeSet<&str> = live.applied_ops.iter().map(String::as_str).collect();
        let mint_parent = ledger
            .ops()
            .into_iter()
            .find(|op| {
                applied.contains(op.id.as_str())
                    && op.payload.get("kind").and_then(Value::as_str) == Some("token_mint")
                    && op.payload.get("token_id").and_then(Value::as_str) == Some(token_id)
            })
            .map(|op| op.id);
        let parents: Vec<String> = mint_parent.into_iter().collect();
        let op = fencebuild::build_token_revoke_op(
            &self.signing_key,
            ledger.group_id(),
            &live.head.id,
            &parents,
            token_id,
        )?;
        let mut next = ledger.clone();
        next.insert_op(op.clone())?;
        let next_live = next.live(now)?;
        if next_live.rejected_ops.contains_key(&op.id) {
            let reason = next_live
                .rejected_ops
                .get(&op.id)
                .cloned()
                .unwrap_or_default();
            return Err(map_reducer_reason(&reason));
        }
        if next_live.pending_ops.iter().any(|id| id == &op.id) {
            return Err(HostlessError::new(
                "pending_sync",
                "the token revocation is waiting for a causal parent; sync and retry",
            )
            .with_retry_after_ms(2_000));
        }
        // Never report `applied` unless the token is really gone and its tombstone was written.
        if next_live
            .snapshot
            .tokens
            .iter()
            .any(|token| token.id == token_id)
            || !next_live
                .snapshot
                .revocations
                .iter()
                .any(|revocation| revocation.token_id == token_id)
        {
            return Err(HostlessError::internal(
                "the token revocation did not take effect",
            ));
        }
        self.persist_after_action(&mut guard, &next).await?;
        guard.ledger = Some(next);
        let peers = self.peers_to_sync_locked(&guard);
        let group_id = ledger.group_id().to_owned();
        self.spawn_push(peers, group_id, Vec::new(), vec![op]);
        drop(guard);
        Ok(json!({
            "revoked": true,
            "id": token_id,
            "revoked_ms": now,
            "already": false,
            "state": "applied",
            "pending_sync": live.snapshot.members.len() > 1,
        }))
    }

    // ── Sync / presence ────────────────────────────────────────────────────────────────────

    async fn sync_params(&self) -> Option<(String, Value)> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let ledger = guard.ledger.as_ref()?;
        let params = candidate_sync_params(ledger, &self.signing_key, now)?;
        Some((ledger.group_id().to_owned(), params))
    }

    async fn records_for_ids(
        &self,
        fence_ids: &[String],
        op_ids: &[String],
    ) -> (Vec<FenceRecord>, Vec<OpRecord>) {
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return (Vec::new(), Vec::new());
        };
        let fences: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|fence| fence_ids.iter().any(|id| id == &fence.id))
            .collect();
        let ops: Vec<OpRecord> = ledger
            .ops()
            .into_iter()
            .filter(|op| op_ids.iter().any(|id| id == &op.id))
            .collect();
        (fences, ops)
    }

    async fn record_presence(&self, peer: &str, ok: bool, error: Option<String>) {
        let now = self.now();
        let mut guard = self.inner.lock().await;
        let observation = guard.presence.peers.entry(peer.to_owned()).or_default();
        observation.last_attempt_ms = now;
        observation.last_ok = ok;
        if ok {
            observation.last_seen_ms = now;
            observation.last_error = None;
            guard.last_synced_ms = now;
        } else {
            observation.last_error = Some(error.unwrap_or_else(|| "unreachable".to_owned()));
        }
        guard.presence.observed_ms = now;
        let presence = guard.presence.clone();
        let node = guard.node.clone();
        drop(guard);
        let _ = self.node_store.save_presence(&presence);
        let _ = self.node_store.save_node(&node);
    }

    /// One bounded anti-entropy round with one peer.
    pub async fn sync_with_peer(
        &self,
        peer: &str,
        budget_ms: u64,
        deadline: Option<Instant>,
    ) -> PeerOutcome {
        let started = Instant::now();
        let mut last_error: Option<String> = None;
        let mut ok = false;
        for _round in 0..4 {
            let remaining =
                deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            if remaining.is_some_and(|remaining| remaining < Duration::from_millis(50)) {
                last_error = Some("timeout".to_owned());
                break;
            }
            let call_budget = match remaining {
                Some(remaining) => budget_ms.min(remaining.as_millis().max(100) as u64),
                None => budget_ms,
            };
            let Some((_group_id, params)) = self.sync_params().await else {
                last_error = Some("not_joined".to_owned());
                break;
            };
            let result = match self
                .transport
                .call(peer, OP_SYNC, params, call_budget)
                .await
            {
                Ok(result) => result,
                Err(error) => {
                    last_error = Some(error.code.clone());
                    break;
                }
            };
            let Ok((fences, ops, missing_fences, missing_ops, more)) = parse_sync_response(&result)
            else {
                last_error = Some("protocol_error".to_owned());
                break;
            };
            let learned = protocol::parse_hints_value(result.get("hints"));
            if !learned.peers.is_empty() {
                self.learn_hints(&learned).await;
            }
            ok = true;
            let merge = self.merge_records(fences, ops).await;
            let round_changed = match merge {
                Ok(outcome) => outcome.changed,
                Err(error) => {
                    last_error = Some(error.code.clone());
                    false
                }
            };
            if !missing_fences.is_empty() || !missing_ops.is_empty() {
                let (fences, ops) = self.records_for_ids(&missing_fences, &missing_ops).await;
                if !fences.is_empty() || !ops.is_empty() {
                    let group_id = self
                        .sync_params()
                        .await
                        .map(|(group_id, _)| group_id)
                        .unwrap_or_default();
                    let push = json!({ "group_id": group_id, "fences": fences, "ops": ops });
                    if let Err(error) = self.transport.call(peer, OP_PUSH, push, call_budget).await
                    {
                        last_error = Some(error.code.clone());
                    }
                }
            }
            if !round_changed && !more && missing_fences.is_empty() && missing_ops.is_empty() {
                break;
            }
        }
        let ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        self.record_presence(peer, ok, last_error.clone()).await;
        PeerOutcome {
            peer: peer.to_owned(),
            reachable: ok,
            error: if ok { None } else { last_error },
            ms,
        }
    }

    async fn peers_to_sync(&self) -> Vec<String> {
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Vec::new();
        };
        let Ok(live) = ledger.live(now) else {
            return Vec::new();
        };
        live.snapshot
            .members
            .iter()
            .filter(|member| *member != &self.device_id)
            .cloned()
            .collect()
    }

    /// Background presence + anti-entropy loop: every `PRESENCE_INTERVAL_MS` sync all current
    /// peers concurrently (also warms the transport candidate cache so Activity fanout and direct
    /// MCP calls do not pay a broker lookup). Started once by `http::serve`.
    pub fn spawn_background(self: Arc<Self>) {
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                // Let the listener and mesh session come up before the first outbound round.
                tokio::time::sleep(Duration::from_millis(1_500)).await;
                loop {
                    let _ = self.clone().sync_all_concurrent(Some(12_000), 5_000).await;
                    tokio::time::sleep(Duration::from_millis(protocol::PRESENCE_INTERVAL_MS)).await;
                }
            });
        }
    }

    /// Sync/presence with every current member concurrently (one task per peer, bounded by the
    /// transport's session pool), optionally within `wait_ms` overall.
    pub async fn sync_all_concurrent(
        self: Arc<Self>,
        wait_ms: Option<u64>,
        budget_ms: u64,
    ) -> Vec<PeerOutcome> {
        let deadline = wait_ms.map(|wait| Instant::now() + Duration::from_millis(wait.max(1)));
        let peers = self.peers_to_sync().await;
        let mut set = tokio::task::JoinSet::new();
        for peer in peers {
            let node = Arc::clone(&self);
            set.spawn(async move { node.sync_with_peer(&peer, budget_ms, deadline).await });
        }
        let mut outcomes = Vec::new();
        while let Some(result) = set.join_next().await {
            if let Ok(outcome) = result {
                outcomes.push(outcome);
            }
        }
        outcomes
    }

    /// `POST /api/group/sync`: bounded refresh for Retry/manual refresh (and removal discovery).
    /// Peers are dialed concurrently so one slow/unreachable peer cannot eat the whole wait.
    pub async fn sync_now(self: Arc<Self>, body: &Value) -> Result<Value, HostlessError> {
        let wait_ms = body
            .get("wait_ms")
            .and_then(Value::as_u64)
            .unwrap_or(1_500)
            .min(SYNC_PAGE_MAX_WAIT_MS);
        let now = self.now();
        {
            let guard = self.inner.lock().await;
            if guard.ledger.is_none() {
                return Err(HostlessError::new(
                    "not_joined",
                    "this machine has no group state to sync",
                ));
            }
        }
        {
            let mut guard = self.inner.lock().await;
            guard.syncing = true;
        }
        // R3: every peer may use the whole bounded wait (the caller's 3 s cap); direct candidates
        // and the concurrent pool keep a 2.5 s peer answer inside the wait instead of a fixed
        // 1.5 s per-peer cliff. Unreachable peers are bounded by the same deadline.
        let budget = wait_ms.max(1);
        let outcomes = self.clone().sync_all_concurrent(Some(budget), budget).await;
        let names: BTreeMap<String, String>;
        {
            let mut guard = self.inner.lock().await;
            guard.syncing = false;
            guard.presence.observed_ms = self.now();
            names = guard.node.names.clone();
        }
        let _ = now;
        let status = self.status().await?;
        let peers: Vec<Value> = outcomes
            .iter()
            .map(|outcome| {
                json!({
                    "id": outcome.peer,
                    "name": names.get(&outcome.peer),
                    "reachable": outcome.reachable,
                    "error": outcome.error,
                    "ms": outcome.ms,
                })
            })
            .collect();
        Ok(json!({
            "ok": true,
            "sync": status["sync"],
            "peers": peers,
            "observed_ms": self.now(),
        }))
    }

    // ── Broadcasts (best effort; sync repairs) ────────────────────────────────────────────

    /// Spawn one best-effort push per peer; never awaited and never holds `inner`.
    fn spawn_push(
        &self,
        peers: Vec<String>,
        group_id: String,
        fences: Vec<FenceRecord>,
        ops: Vec<OpRecord>,
    ) {
        if peers.is_empty() || (fences.is_empty() && ops.is_empty()) {
            return;
        }
        let transport = Arc::clone(&self.transport);
        let fences = Arc::new(fences);
        let ops = Arc::new(ops);
        for peer in peers {
            let transport = Arc::clone(&transport);
            let fences = Arc::clone(&fences);
            let ops = Arc::clone(&ops);
            let group_id = group_id.clone();
            let params = json!({
                "group_id": group_id,
                "fences": &*fences,
                "ops": &*ops,
            });
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = transport.call(&peer, OP_PUSH, params, PUSH_BUDGET_MS).await;
                });
            }
        }
    }

    fn spawn_withdraw(&self, peers: Vec<String>, group_id: String, fence_id: &str) {
        if peers.is_empty() {
            return;
        }
        let transport = Arc::clone(&self.transport);
        let fence_id = fence_id.to_owned();
        for peer in peers {
            let transport = Arc::clone(&transport);
            let params = json!({ "group_id": group_id, "fence_id": fence_id });
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = transport
                        .call(&peer, OP_WITHDRAW, params, PUSH_BUDGET_MS)
                        .await;
                });
            }
        }
    }

    fn peers_to_sync_locked(&self, guard: &Inner) -> Vec<String> {
        let now = self.now();
        let Some(ledger) = guard.ledger.as_ref() else {
            return Vec::new();
        };
        let Ok(live) = ledger.live(now) else {
            return Vec::new();
        };
        live.snapshot
            .members
            .iter()
            .filter(|member| *member != &self.device_id)
            .cloned()
            .collect()
    }

    // ── Mesh inbound ops ──────────────────────────────────────────────────────────────────

    /// Handle one hostless op from an authenticated mesh `peer`. The peer id is the channel's
    /// proven identity; no field in `params` can claim another device.
    pub async fn handle_op(
        &self,
        peer: &str,
        op: &str,
        params: &Value,
    ) -> Result<Value, HostlessError> {
        match op {
            OP_PING => self.op_ping(peer, params).await,
            OP_SYNC => self.op_sync(peer, params).await,
            OP_PUSH => self.op_push(peer, params).await,
            OP_JOIN_FETCH => self.op_join_fetch(peer, params).await,
            OP_JOIN_WITNESS => self.op_join_witness(peer, params).await,
            OP_JOIN_SUBMIT => self.op_join_submit(peer, params).await,
            OP_PROPOSE => self.op_propose(peer, params).await,
            OP_WITHDRAW => self.op_withdraw(peer, params).await,
            OP_DECLINE => self.op_decline(peer, params).await,
            other => Err(HostlessError::new(
                "unknown_op",
                format!("unknown hostless op `{other}`"),
            )),
        }
    }

    async fn op_ping(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "ping", RATE_PING_PER_MIN).await?;
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        let live = ledger.live(now)?;
        if params
            .get("group_id")
            .and_then(Value::as_str)
            .is_some_and(|group| group != ledger.group_id())
        {
            return Err(HostlessError::new(
                "wrong_group",
                "the ping names another group",
            ));
        }
        if !live.snapshot.members.iter().any(|m| m == peer) {
            return Err(HostlessError::new(
                "not_member",
                "this peer is not a current member",
            ));
        }
        Ok(json!({
            "joined": true,
            "group_id": ledger.group_id(),
            "head_fence_id": live.head.id,
            "generation": live.head.generation,
            "epoch": live.snapshot.epoch,
            "member_count": live.snapshot.members.len(),
            "name": guard.node.self_name,
            "time_ms": now,
        }))
    }

    async fn op_sync(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "sync", RATE_SYNC_PER_MIN).await?;
        let group_id = params.get("group_id").and_then(Value::as_str).unwrap_or("");
        let genesis_id = params.get("genesis").and_then(Value::as_str).unwrap_or("");
        let have_fences = id_list(params.get("fences"))?;
        let have_copy_digests = id_list(params.get("fence_copies"))?;
        let have_ops = id_list(params.get("ops"))?;
        let now = self.now();
        let mut guard = self.inner.lock().await;
        // Clone the (immutable, Arc-free) ledger so the replay cache on `guard` can be updated
        // while the sync answer is built from a consistent snapshot.
        let Some(ledger) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        if group_id != ledger.group_id() {
            return Err(HostlessError::new(
                "wrong_group",
                "the sync names another group",
            ));
        }
        if genesis_id != ledger.genesis_id() {
            return Err(HostlessError::new(
                "wrong_group",
                "the sync does not know this group's genesis",
            ));
        }
        let live = ledger.live(now)?;
        let is_member = live.snapshot.members.iter().any(|member| member == peer);
        let mut read_only = false;
        if !is_member {
            // P6: current members sync with their normal anti-entropy params. A device that is no
            // longer a member (removed/left) must prove it was in this group with a fresh signed
            // read-only proof bound to group_id+genesis+nonce; the answer is restricted to the
            // canonical chain, its operations and this device's own removal evidence, so a removed
            // device can discover its removal without receiving pending ops, invites, tokens or
            // other members' hints. Unknown peers get the same refusal as a removed-but-unproven
            // peer (no membership oracle).
            let proof = params.get("proof").cloned().ok_or_else(|| {
                HostlessError::new(
                    "not_a_member",
                    "only current members may sync; a removed device must present a signed read-only proof",
                )
            })?;
            let signer =
                protocol::verify_sync_proof(&proof, ledger.group_id(), ledger.genesis_id(), now)
                    .map_err(|_| {
                        HostlessError::new(
                            "not_a_member",
                            "the read-only sync proof is invalid or outside its clock window",
                        )
                    })?;
            if signer != peer {
                return Err(HostlessError::new(
                    "not_a_member",
                    "the read-only sync proof was signed by another device than the requesting peer",
                ));
            }
            let nonce = proof
                .get("nonce")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            guard.sync_nonces.retain(|_, expiry| *expiry > now);
            if guard.sync_nonces.contains_key(&nonce) {
                return Err(HostlessError::new(
                    "invalid_request",
                    "the read-only sync proof nonce was already used; sign a fresh proof and retry",
                ));
            }
            if guard.sync_nonces.len() >= 4096 {
                // Bounded replay cache: drain the oldest half rather than growing without limit.
                let drain: Vec<String> = guard.sync_nonces.keys().take(2048).cloned().collect();
                for key in drain {
                    guard.sync_nonces.remove(&key);
                }
            }
            guard.sync_nonces.insert(nonce, now.saturating_add(300_000));
            // Former-member evidence: appeared in a signed snapshot, authored an op, or was the
            // target of a member_remove/leave operation. Anything else is refused alike.
            let was_member = ledger.genesis().snapshot.members.iter().any(|m| m == peer)
                || ledger
                    .fences()
                    .iter()
                    .any(|fence| fence.snapshot.members.iter().any(|m| m == peer))
                || ledger.ops().iter().any(|op| {
                    op.author == peer
                        || (op.payload.get("kind").and_then(Value::as_str) == Some("member_remove")
                            && op.payload.get("device_id").and_then(Value::as_str) == Some(peer))
                });
            if !was_member {
                return Err(HostlessError::new(
                    "not_a_member",
                    "only current or former group members may sync",
                ));
            }
            read_only = true;
        }
        let copies = ledger.fences();
        let ops = ledger.ops();
        let withdrawn = &guard.node.withdrawn;
        // Read-only answers are restricted: canonical chain copies, operations referenced by those
        // fences plus this device's own operations/removal evidence. Members receive the normal
        // anti-entropy diff.
        let chain_ids: BTreeSet<&str> = live.chain.iter().map(String::as_str).collect();
        let chain_op_ids: BTreeSet<String> = if read_only {
            let mut ids = BTreeSet::new();
            for fence in &copies {
                if chain_ids.contains(fence.id.as_str()) {
                    for op_id in &fence.ops {
                        ids.insert(op_id.clone());
                    }
                }
            }
            // The head fence context is folded from operations referencing the head, not only the
            // operations listed in fence envelopes; include the applied/ignored head ops so the
            // removed device can replay the state (invites/removals) that its proof refers to.
            for id in live.applied_ops.iter().chain(live.ignored_ops.iter()) {
                ids.insert(id.clone());
            }
            for op in &ops {
                let own = op.author == peer
                    || (op.payload.get("kind").and_then(Value::as_str) == Some("member_remove")
                        && op.payload.get("device_id").and_then(Value::as_str) == Some(peer));
                if own {
                    ids.insert(op.id.clone());
                }
            }
            ids
        } else {
            BTreeSet::new()
        };
        let my_fence_ids: BTreeSet<&str> = copies.iter().map(|fence| fence.id.as_str()).collect();
        let my_op_ids: BTreeSet<&str> = ops.iter().map(|op| op.id.as_str()).collect();
        let missing_fences: Vec<String> = if read_only {
            Vec::new()
        } else {
            have_fences
                .iter()
                .filter(|id| !my_fence_ids.contains(id.as_str()))
                .cloned()
                .collect()
        };
        let missing_ops: Vec<String> = if read_only {
            Vec::new()
        } else {
            have_ops
                .iter()
                .filter(|id| !my_op_ids.contains(id.as_str()))
                .cloned()
                .collect()
        };
        let have_digests: BTreeSet<&str> = have_copy_digests.iter().map(String::as_str).collect();
        let mut out_fences: Vec<FenceRecord> = Vec::new();
        let mut out_ops: Vec<OpRecord> = Vec::new();
        let mut bytes = 0usize;
        let mut more = false;
        for fence in copies {
            if withdrawn.contains_key(&fence.id) {
                continue;
            }
            if read_only && !chain_ids.contains(fence.id.as_str()) {
                continue;
            }
            let digest = fencebuild::fence_copy_digest(&fence);
            if have_digests.contains(digest.as_str()) {
                continue;
            }
            let size = serde_json::to_vec(&fence)
                .map(|v| v.len())
                .unwrap_or(usize::MAX);
            if out_fences.len() + out_ops.len() >= protocol::MAX_SYNC_RECORDS
                || bytes.saturating_add(size) > protocol::MAX_SYNC_PAYLOAD_BYTES
            {
                more = true;
                break;
            }
            bytes = bytes.saturating_add(size);
            out_fences.push(fence);
        }
        if !more {
            for op in ops {
                if have_ops.iter().any(|id| id == &op.id) {
                    continue;
                }
                if read_only && !chain_op_ids.contains(&op.id) {
                    continue;
                }
                let size = serde_json::to_vec(&op)
                    .map(|v| v.len())
                    .unwrap_or(usize::MAX);
                if out_fences.len() + out_ops.len() >= protocol::MAX_SYNC_RECORDS
                    || bytes.saturating_add(size) > protocol::MAX_SYNC_PAYLOAD_BYTES
                {
                    more = true;
                    break;
                }
                bytes = bytes.saturating_add(size);
                out_ops.push(op);
            }
        }
        let hints = if read_only {
            json!({ "peers": [] })
        } else {
            self.effective_hints(&guard, &live)
        };
        Ok(json!({
            "group_id": ledger.group_id(),
            "fences": out_fences,
            "ops": out_ops,
            "missing_fences": missing_fences,
            "missing_ops": missing_ops,
            "more": more,
            "read_only": read_only,
            "head": {
                "fence_id": live.head.id,
                "generation": live.head.generation,
                "epoch": live.snapshot.epoch,
            },
            "hints": hints["peers"],
            "self_name": if read_only { Value::Null } else { json!(guard.node.self_name) },
        }))
    }

    async fn op_push(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "push", RATE_PUSH_PER_MIN).await?;
        let group_id = params.get("group_id").and_then(Value::as_str).unwrap_or("");
        let fence_values = parse_record_values(params.get("fences"), "fences")?;
        let op_values = parse_record_values(params.get("ops"), "ops")?;
        let mut pre_rejected: Vec<(String, String)> = Vec::new();
        let mut fences: Vec<FenceRecord> = Vec::with_capacity(fence_values.len());
        for (index, value) in fence_values.into_iter().enumerate() {
            match serde_json::from_value::<FenceRecord>(value) {
                Ok(fence) => fences.push(fence),
                Err(_) => {
                    pre_rejected.push((format!("fence[{index}]"), "invalid_record".to_owned()))
                }
            }
        }
        let mut ops: Vec<OpRecord> = Vec::with_capacity(op_values.len());
        for (index, value) in op_values.into_iter().enumerate() {
            match serde_json::from_value::<OpRecord>(value) {
                Ok(op) => ops.push(op),
                Err(_) => pre_rejected.push((format!("op[{index}]"), "invalid_record".to_owned())),
            }
        }
        {
            let now = self.now();
            let guard = self.inner.lock().await;
            let Some(ledger) = guard.ledger.as_ref() else {
                return Err(HostlessError::new(
                    "not_joined",
                    "this machine has no group state",
                ));
            };
            if group_id != ledger.group_id() {
                return Err(HostlessError::new(
                    "wrong_group",
                    "the push names another group",
                ));
            }
            let live = ledger.live(now)?;
            if !live.snapshot.members.iter().any(|m| m == peer) {
                return Err(HostlessError::new(
                    "not_member",
                    "only a current member may push records",
                ));
            }
        }
        let mut outcome = self.merge_records(fences, ops).await?;
        pre_rejected.append(&mut outcome.rejected);
        Ok(json!({
            "accepted": { "fences": outcome.accepted_fences, "ops": outcome.accepted_ops },
            "rejected": pre_rejected.iter().map(|(id, reason)| json!({ "id": id, "code": reason })).collect::<Vec<_>>(),
            "missing_parents": outcome.missing_parents,
            "changed": outcome.changed,
        }))
    }

    async fn invite_view_for(
        &self,
        invite_id: &str,
        code: Option<&str>,
        device_id: &str,
        now: u64,
    ) -> Result<InviteInfo, HostlessError> {
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        let live = ledger.live(now)?;
        let invite = live.invites.get(invite_id);
        match invite {
            Some(invite) => {
                // P7: the one-time code is checked first. Without the correct code every existing
                // invite (live, expired, revoked, used, bound to another device) answers the same
                // `invite_invalid`; state is only revealed to someone who already holds the code.
                if let Some(code) = code {
                    if invite.code_hash != protocol::invite_hash(code) {
                        return Err(HostlessError::new(
                            "invite_invalid",
                            "the invite code does not match this invite",
                        ));
                    }
                }
                if invite.revoked {
                    return Err(HostlessError::new(
                        "invite_revoked",
                        "this invite was revoked",
                    ));
                }
                if invite.used_by.is_some() {
                    return Err(HostlessError::new(
                        "invite_already_used",
                        "this invite was already redeemed",
                    ));
                }
                if invite.expires_at_ms <= now {
                    return Err(HostlessError::new(
                        "invite_expired",
                        "this invite has expired; ask for a fresh one",
                    )
                    .with_retry_after_ms(2_000));
                }
                if let Some(target) = &invite.target_device_id {
                    if target != device_id {
                        return Err(HostlessError::new(
                            "invite_binding_mismatch",
                            "this invite is bound to another device",
                        ));
                    }
                }
                Ok(InviteInfo {
                    issuer: invite.issuer.clone(),
                    expires_at_ms: invite.expires_at_ms,
                })
            }
            None => {
                // Distinguish old-fence (cleared) vs used vs unknown without leaking much: the
                // invite op may still be in the record set.
                let op = ledger.ops().into_iter().find(|op| op.id == invite_id);
                match op {
                    Some(op) if op.fence_id != live.head.id => Err(HostlessError::new(
                        "invite_cleared",
                        "this invite was cleared by an admin fence; ask an admin to reissue it",
                    )
                    .with_retry_after_ms(2_000)),
                    Some(_) => {
                        let used = ledger.ops().iter().any(|candidate| {
                            candidate.payload.get("kind").and_then(Value::as_str)
                                == Some("member_add")
                                && candidate.payload.get("invite_id").and_then(Value::as_str)
                                    == Some(invite_id)
                        });
                        if used {
                            Err(HostlessError::new(
                                "invite_already_used",
                                "this invite was already redeemed",
                            ))
                        } else {
                            Err(HostlessError::new(
                                "invite_not_synced",
                                "the invite is not live in this fence context yet",
                            )
                            .with_retry_after_ms(2_000))
                        }
                    }
                    None => Err(HostlessError::new(
                        "invite_not_synced",
                        "this machine has not merged the invite yet; try another hint or retry",
                    )
                    .with_retry_after_ms(2_000)),
                }
            }
        }
    }

    async fn op_join_fetch(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "join.fetch", RATE_JOIN_FETCH_PER_MIN)
            .await?;
        let group_id = params.get("group_id").and_then(Value::as_str).unwrap_or("");
        let invite_id = params
            .get("invite_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let code = params.get("code").and_then(Value::as_str).unwrap_or("");
        let after_generation = params
            .get("after_generation")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if !is_hex_id(group_id) || !is_hex_id(invite_id) || !protocol::is_invite_code_hex(code) {
            return Err(HostlessError::new(
                "invalid_invite",
                "the join request is malformed",
            ));
        }
        {
            let guard = self.inner.lock().await;
            let Some(ledger) = guard.ledger.as_ref() else {
                return Err(HostlessError::new(
                    "not_joined",
                    "this machine has no group state",
                ));
            };
            if group_id != ledger.group_id() {
                return Err(HostlessError::new(
                    "wrong_group",
                    "the invite names another group",
                ));
            }
        }
        let _invite = self
            .invite_view_for(invite_id, Some(code), peer, self.now())
            .await?;
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        let live = ledger.live(now)?;
        let genesis = ledger.genesis().clone();
        let withdrawn = &guard.node.withdrawn;
        // P6 exposure: a joining device gets ONLY the genesis, the canonical chain's fence copies
        // (paginated by generation), and the operations those canonical fences reference (which
        // includes the invite operation and whatever ancestors the canonical state folded). Never
        // pending ops, other invites' operations, tokens, offline proposals, hints, or self names.
        let chain_ids: BTreeSet<&str> = live.chain.iter().map(String::as_str).collect();
        let mut chain_fences: Vec<FenceRecord> = ledger
            .fences()
            .into_iter()
            .filter(|fence| {
                chain_ids.contains(fence.id.as_str())
                    && fence.generation > after_generation
                    && !withdrawn.contains_key(&fence.id)
            })
            .collect();
        chain_fences.sort_by_key(|fence| (fence.generation, fence.id.clone()));
        let ops_by_id: BTreeMap<String, OpRecord> = ledger
            .ops()
            .into_iter()
            .map(|op| (op.id.clone(), op))
            .collect();
        let mut fences: Vec<FenceRecord> = Vec::new();
        let mut ops: Vec<OpRecord> = Vec::new();
        let mut bytes = 0usize;
        let mut next_after = after_generation;
        let mut more = false;
        for fence in &chain_fences {
            let copies: Vec<FenceRecord> = ledger
                .fences()
                .into_iter()
                .filter(|copy| copy.id == fence.id)
                .collect();
            // Operations needed to replay this fence: the operations its envelope folds, plus for
            // the head page the applied/ignored operations folded at the head context (on a
            // genesis head these are free ops such as the invite creation the joining device must
            // verify; they are not listed in any fence envelope).
            let mut fence_ops: Vec<OpRecord> = Vec::new();
            let mut seen_ops: BTreeSet<String> = BTreeSet::new();
            for id in &fence.ops {
                if seen_ops.insert(id.clone()) {
                    if let Some(op) = ops_by_id.get(id) {
                        fence_ops.push(op.clone());
                    }
                }
            }
            if fence.generation == live.head.generation {
                for id in live.applied_ops.iter().chain(live.ignored_ops.iter()) {
                    if seen_ops.insert(id.clone()) {
                        if let Some(op) = ops_by_id.get(id) {
                            fence_ops.push(op.clone());
                        }
                    }
                }
            }
            let mut page_bytes = 0usize;
            for copy in &copies {
                page_bytes = page_bytes.saturating_add(
                    serde_json::to_vec(copy)
                        .map(|v| v.len())
                        .unwrap_or(usize::MAX),
                );
            }
            for op in &fence_ops {
                page_bytes = page_bytes.saturating_add(
                    serde_json::to_vec(op)
                        .map(|v| v.len())
                        .unwrap_or(usize::MAX),
                );
            }
            if !fences.is_empty()
                && (fences.len() + ops.len() + copies.len() + fence_ops.len()
                    > protocol::MAX_SYNC_RECORDS
                    || bytes.saturating_add(page_bytes) > protocol::MAX_SYNC_PAYLOAD_BYTES)
            {
                more = true;
                break;
            }
            fences.extend(copies);
            ops.extend(fence_ops);
            bytes = bytes.saturating_add(page_bytes);
            next_after = fence.generation;
        }
        // On a genesis head the head operations are not referenced by any fence envelope; include
        // the applied/ignored head ops so a joiner can replay the state (e.g. the invite it must
        // verify). A non-genesis head carries them on its head page.
        if live.head.id == ledger.genesis_id() && after_generation == 0 {
            let mut seen_ids: BTreeSet<String> = ops.iter().map(|op| op.id.clone()).collect();
            for id in live.applied_ops.iter().chain(live.ignored_ops.iter()) {
                if seen_ids.insert(id.clone()) {
                    if let Some(op) = ops_by_id.get(id) {
                        ops.push(op.clone());
                    }
                }
            }
        }
        Ok(json!({
            "group_id": group_id,
            "genesis": genesis,
            "fences": fences,
            "ops": ops,
            "more": more,
            "next_after_generation": next_after,
            "head": { "fence_id": live.head.id, "generation": live.head.generation, "epoch": live.snapshot.epoch },
            "self_name": Value::Null,
        }))
    }

    async fn op_join_witness(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "join.witness", RATE_JOIN_FETCH_PER_MIN)
            .await?;
        let group_id = params.get("group_id").and_then(Value::as_str).unwrap_or("");
        let invite_id = params
            .get("invite_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let code = params.get("code").and_then(Value::as_str).unwrap_or("");
        let device_id = params
            .get("device_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !is_hex_id(group_id)
            || !is_hex_id(invite_id)
            || !protocol::is_invite_code_hex(code)
            || !is_hex_id(device_id)
        {
            return Err(HostlessError::new(
                "invalid_invite",
                "the witness request is malformed",
            ));
        }
        if device_id != peer {
            return Err(HostlessError::new(
                "invalid_request",
                "a witness is issued only for the authenticated requesting device",
            ));
        }
        let now = self.now();
        let guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        if group_id != ledger.group_id() {
            return Err(HostlessError::new(
                "wrong_group",
                "the invite names another group",
            ));
        }
        let live = ledger.live(now)?;
        if !live
            .snapshot
            .admins
            .iter()
            .any(|admin| admin == &self.device_id)
        {
            return Err(HostlessError::new(
                "not_admin",
                "only a group admin can witness an invite",
            ));
        }
        drop(guard);
        // Per-invite attempt cap (in addition to the per-peer bucket).
        {
            let mut guard = self.inner.lock().await;
            guard.rates.check(
                now,
                &format!("invite:{invite_id}"),
                "join.witness",
                RATE_JOIN_FETCH_PER_INVITE_PER_MIN,
            )?;
        }
        let invite = self
            .invite_view_for(invite_id, Some(code), device_id, now)
            .await?;
        if invite.issuer != self.device_id {
            // Any current admin may witness; the invite issuer is not required.
        }
        let witness = fencebuild::build_invite_witness(
            &self.signing_key,
            group_id,
            &live.head.id,
            invite_id,
            code,
            device_id,
        )?;
        Ok(json!({
            "group_id": group_id,
            "fence_id": live.head.id,
            "invite_id": invite_id,
            "device_id": device_id,
            "witness": witness,
            "expires_at_ms": invite.expires_at_ms,
        }))
    }

    async fn op_join_submit(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "join.submit", RATE_JOIN_SUBMIT_PER_MIN)
            .await?;
        let group_id = params.get("group_id").and_then(Value::as_str).unwrap_or("");
        let op_value = params
            .get("op")
            .cloned()
            .ok_or_else(|| HostlessError::new("invalid_request", "the submit body needs `op`"))?;
        let op: OpRecord = serde_json::from_value(op_value).map_err(|_| {
            HostlessError::new("invalid_request", "the submitted operation is malformed")
        })?;
        op.verify_envelope()?;
        if op.author != peer {
            return Err(HostlessError::new(
                "invalid_request",
                "a join submission must be signed by the submitting device",
            ));
        }
        if op.payload.get("kind").and_then(Value::as_str) != Some("member_add") {
            return Err(HostlessError::new(
                "invalid_request",
                "the join submission must carry a member.add operation",
            ));
        }
        let now = self.now();
        let invite_id = op
            .payload
            .get("invite_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        {
            let guard = self.inner.lock().await;
            let Some(ledger) = guard.ledger.as_ref() else {
                return Err(HostlessError::new(
                    "not_joined",
                    "this machine has no group state",
                ));
            };
            if group_id != ledger.group_id() {
                return Err(HostlessError::new(
                    "wrong_group",
                    "the submission names another group",
                ));
            }
            let live = ledger.live(now)?;
            // Verify the invite is live/valid before consuming anything; the reducer checks the
            // witness and consumes on rejection.
            if !live.invites.contains_key(&invite_id) {
                // Let the reducer decide old-fence/used/unknown, but avoid the pre-membership
                // caller creating garbage: a valid-witness rejection consumes the invite, so the
                // op must persist in that case. Merge below handles that.
            }
        }
        let outcome = self.merge_records(Vec::new(), vec![op.clone()]).await?;
        let after = self.canonical_view().await;
        let applied = after
            .as_ref()
            .is_some_and(|view| view.applied_ops.iter().any(|id| id == &op.id));
        if applied {
            let live_head = after
                .as_ref()
                .map(|view| view.fence_id.clone())
                .unwrap_or_default();
            let peers = self.peers_to_sync().await;
            let group_id = after
                .as_ref()
                .map(|view| view.group_id.clone())
                .unwrap_or_default();
            self.spawn_push(peers, group_id, Vec::new(), vec![op.clone()]);
            return Ok(json!({
                "accepted": true,
                "applied": true,
                "fence_id": live_head,
                "op_id": op.id,
            }));
        }
        // Not applied: rejected (consumed or refused) or ignored (lost the invite race).
        if let Some(view) = after.as_ref() {
            if view.fence_id != op.fence_id {
                return Ok(json!({
                    "accepted": false,
                    "applied": false,
                    "code": "invite_cleared",
                    "message": "an admin change cleared this invite before the join completed",
                }));
            }
        }
        let reason = after
            .as_ref()
            .and_then(|view| view.rejected_ops.get(&op.id).cloned())
            .or_else(|| {
                outcome
                    .rejected
                    .iter()
                    .find(|(id, _)| id == &op.id)
                    .map(|(_, reason)| reason.clone())
            });
        match reason {
            Some(reason) => {
                let error = map_reducer_reason(&reason);
                let consumed = matches!(
                    error.code.as_str(),
                    "invite_already_used"
                        | "invite_consumed"
                        | "invite_invalid"
                        | "stale_invite"
                        | "invalid_witness"
                );
                if consumed {
                    // R3: a valid-witness member.add that is rejected consumes the invite; the
                    // record is kept so every member observes the consumption.
                    Ok(json!({
                        "accepted": false,
                        "applied": false,
                        "code": error.code,
                        "message": error.message,
                    }))
                } else {
                    Err(error)
                }
            }
            None => Ok(json!({
                "accepted": false,
                "applied": false,
                "code": "invite_already_used",
                "message": "another device redeemed this invite first; ask an admin for a fresh invite",
            })),
        }
    }

    async fn op_propose(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "propose", RATE_PROPOSE_PER_MIN)
            .await?;
        let group_id = params.get("group_id").and_then(Value::as_str).unwrap_or("");
        let fence_value = params.get("fence").cloned().ok_or_else(|| {
            HostlessError::new("invalid_request", "the propose body needs `fence`")
        })?;
        let fence: FenceRecord = serde_json::from_value(fence_value).map_err(|_| {
            HostlessError::new("invalid_request", "the proposed fence is malformed")
        })?;
        fence.verify_envelope()?;
        let now = self.now();
        {
            let guard = self.inner.lock().await;
            let Some(ledger) = guard.ledger.as_ref() else {
                return Err(HostlessError::new(
                    "not_joined",
                    "this machine has no group state",
                ));
            };
            if group_id != ledger.group_id() || fence.group_id != ledger.group_id() {
                return Err(HostlessError::new(
                    "wrong_group",
                    "the proposal belongs to another group",
                ));
            }
            let live = ledger.live(now)?;
            if !live.snapshot.members.iter().any(|m| m == peer) {
                return Err(HostlessError::new(
                    "not_member",
                    "only a current member may propose a fence",
                ));
            }
            if guard.node.withdrawn.contains_key(&fence.id) {
                return Ok(
                    json!({ "pending": false, "applied": false, "withdrawn": true, "fence_id": fence.id }),
                );
            }
        }
        // Merge the copy (union with existing). A fence that admission rejects (unsigned, no
        // eligible signature, stale base, ...) is not stored: refuse it cleanly here and write no
        // proposal metadata for it (B8). Re-inspecting an unadmitted id used to index an empty
        // copy list and panic the request.
        let merge = self.merge_records(vec![fence.clone()], Vec::new()).await?;
        if let Some((_, code)) = merge.rejected.iter().find(|(id, _)| id == &fence.id) {
            return Err(map_candidate_error(code));
        }
        let candidate = {
            let mut guard = self.inner.lock().await;
            let copies: Vec<FenceRecord> = {
                let Some(ledger) = guard.ledger.as_ref() else {
                    return Err(HostlessError::new(
                        "not_joined",
                        "this machine has no group state",
                    ));
                };
                ledger
                    .fences()
                    .into_iter()
                    .filter(|f| f.id == fence.id)
                    .collect()
            };
            let Some(first) = copies.first() else {
                return Err(HostlessError::new(
                    "not_admitted",
                    "the fence proposal was not admitted into the group ledger",
                ));
            };
            let merged = copies.iter().skip(1).fold(first.clone(), |acc, copy| {
                fencebuild::union_fence_copies(&acc, copy)
            });
            // Store meta (proposed_by, pairing code) for page display only for an admitted fence.
            let pairing_code = params
                .get("pairing_code")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let meta_changed =
                pairing_code.is_some() || !guard.node.proposals.contains_key(&fence.id);
            if meta_changed {
                let entry = guard.node.proposals.entry(fence.id.clone()).or_default();
                if entry.created_ms == 0 {
                    entry.created_ms = fence.as_of_ms.max(now);
                    entry.expires_at_ms = entry.created_ms.saturating_add(PROPOSAL_TTL_MS);
                }
                if entry.proposed_by.is_empty() {
                    entry.proposed_by = params
                        .get("proposed_by")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .or_else(|| fence.signatures.first().map(|entry| entry.signer.clone()))
                        .unwrap_or_default();
                }
                if entry.kind.is_empty() {
                    entry.kind = reason_name(fence.reason).to_owned();
                }
                if let Some(code) = pairing_code {
                    entry.pairing_code = Some(code);
                }
                // `merge_records` already persisted the ledger change; only the metadata is new.
                self.node_store.save_node(&guard.node)?;
            }
            let Some(ledger) = guard.ledger.as_ref() else {
                return Err(HostlessError::new(
                    "not_joined",
                    "this machine has no group state",
                ));
            };
            fencebuild::inspect_candidate(ledger, &merged, now)
        }?;
        let view = self.canonical_view().await;
        let applied = view
            .as_ref()
            .is_some_and(|view| view.chain.contains(&fence.id));
        {
            let peers = self.peers_to_sync().await;
            let group_id = view
                .as_ref()
                .map(|view| view.group_id.clone())
                .unwrap_or_default();
            self.spawn_push(peers, group_id, vec![fence.clone()], Vec::new());
        }
        Ok(json!({
            "pending": !applied,
            "applied": applied,
            "fence_id": fence.id,
            "missing_signers": candidate.missing_signers,
            "missing_acceptances": candidate.missing_acceptances,
            "state": candidate_state_name(&candidate, now, fence.as_of_ms.saturating_add(PROPOSAL_TTL_MS)),
        }))
    }

    async fn op_withdraw(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "withdraw", RATE_WITHDRAW_PER_MIN)
            .await?;
        let now = self.now();
        let fence_id = params
            .get("fence_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !is_hex_id(&fence_id) {
            return Err(HostlessError::new(
                "invalid_request",
                "the withdraw body needs a fence_id",
            ));
        }
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        let live = ledger.live(now)?;
        if !live.snapshot.members.iter().any(|m| m == peer) {
            return Err(HostlessError::new(
                "not_member",
                "only a current member may withdraw a proposal",
            ));
        }
        let resolved = ledger.resolve()?;
        if resolved.chain.contains(&fence_id) {
            return Ok(
                json!({ "withdrawn": false, "already_published": true, "fence_id": fence_id }),
            );
        }
        guard.node.withdrawn.insert(fence_id.clone(), now);
        if let Some(meta) = guard.node.proposals.get_mut(&fence_id) {
            meta.withdrawn = true;
        }
        self.node_store.save_node(&guard.node)?;
        Ok(json!({ "withdrawn": true, "fence_id": fence_id }))
    }

    async fn op_decline(&self, peer: &str, params: &Value) -> Result<Value, HostlessError> {
        self.check_rate(peer, "decline", RATE_DECLINE_PER_MIN)
            .await?;
        let fence_id = params
            .get("fence_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if !is_hex_id(&fence_id) {
            return Err(HostlessError::new(
                "invalid_request",
                "the decline body needs a fence_id",
            ));
        }
        let mut guard = self.inner.lock().await;
        let Some(ledger) = guard.ledger.as_ref() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        let live = ledger.live(self.now())?;
        if !live.snapshot.members.iter().any(|m| m == peer) {
            return Err(HostlessError::new(
                "not_member",
                "only a current member may decline a proposal",
            ));
        }
        guard
            .node
            .proposals
            .entry(fence_id.clone())
            .or_default()
            .declined = true;
        self.node_store.save_node(&guard.node)?;
        Ok(json!({ "declined": true, "fence_id": fence_id }))
    }

    // ── Merge engine ──────────────────────────────────────────────────────────────────────

    /// Insert received/hand-built records through the slice-1 ledger, persist what is accepted and
    /// drop rejected non-member-add operations (never persist a failed code attempt except the
    /// valid-witness member.add whose rejection consumes the invite under slice-1's R3 rule).
    async fn merge_records(
        &self,
        fences: Vec<FenceRecord>,
        ops: Vec<OpRecord>,
    ) -> Result<MergeOutcome, HostlessError> {
        // Admission (P1): the canonical record set only ever gains
        //  * canonical fence copies / valid near-head fence proposals (core-inspected, at least one
        //    eligible signature or a valid anchor signature; bounded proposal slots), and
        //  * operations that apply/ignore under the live state (or a valid-witness rejected
        //    member.add that consumes its invite under R3).
        // Unauthenticated/incomplete records and missing-parent operations are never persisted into
        // ledger.json and never consume the stored fence/op caps; pending operations are isolated
        // in the local node.json buffer with byte bounds and re-evaluated on every merge.
        let now = (self.clock)();
        let mut guard = self.inner.lock().await;
        let Some(current) = guard.ledger.clone() else {
            return Err(HostlessError::new(
                "not_joined",
                "this machine has no group state",
            ));
        };
        let old_resolved = current.resolve()?;
        let old_head = old_resolved.head.id.clone();
        let old_live = current.live(now)?;
        let group_id = current.group_id().to_owned();
        let withdrawn = guard.node.withdrawn.clone();

        let mut rejected: Vec<(String, String)> = Vec::new();
        let mut inserted_fences: Vec<FenceRecord> = Vec::new();
        let mut accepted_fences = 0usize;

        // ── Fences ────────────────────────────────────────────────────────────────────────
        let mut working = current.clone();
        let mut proposal_ids: BTreeSet<String> = current
            .fences()
            .iter()
            .filter(|fence| {
                !old_resolved.chain.contains(&fence.id) && !withdrawn.contains_key(&fence.id)
            })
            .map(|fence| fence.id.clone())
            .collect();
        for fence in fences {
            if let Err(error) = fence.verify_envelope() {
                rejected.push((fence.id.clone(), error.code.to_string()));
                continue;
            }
            if fence.group_id != group_id || fence.kind != FenceKind::Fence {
                rejected.push((fence.id.clone(), "wrong_group".to_owned()));
                continue;
            }
            let canonical = old_resolved.chain.contains(&fence.id);
            if !canonical && withdrawn.contains_key(&fence.id) {
                continue;
            }
            let existing: Vec<FenceRecord> = working
                .fences()
                .into_iter()
                .filter(|copy| copy.id == fence.id)
                .collect();
            let mut merged = fence.clone();
            for old in &existing {
                merged = fencebuild::union_fence_copies(&merged, old);
            }
            if existing
                .iter()
                .any(|old| fencebuild::same_fence_copy(old, &merged))
            {
                continue;
            }
            if existing.len() >= protocol::MAX_COPIES_PER_FENCE {
                continue;
            }
            if !canonical {
                // Only a near-head proposal (or an anchor recovery branch the core can re-fold) is
                // admissible; anything else is a junk/old-branch record and is dropped.
                let prev_in_chain = merged
                    .prev_fence
                    .as_deref()
                    .is_some_and(|prev| old_resolved.chain.iter().any(|id| id == prev));
                let near_head = merged.prev_fence.as_deref() == Some(old_head.as_str())
                    && merged.generation == old_resolved.head.generation.saturating_add(1);
                if merged.reason == FenceReason::Recovery {
                    if !prev_in_chain {
                        rejected.push((fence.id.clone(), "stale_prev_fence".to_owned()));
                        continue;
                    }
                    // The anchor key is the one in the named previous fence's snapshot.
                    let anchor_key = if merged.prev_fence.as_deref() == Some(old_head.as_str()) {
                        old_resolved.head.snapshot.anchor_pubkey.clone()
                    } else if merged.prev_fence.as_deref() == Some(current.genesis_id()) {
                        current.genesis().snapshot.anchor_pubkey.clone()
                    } else {
                        match current
                            .fences()
                            .into_iter()
                            .find(|copy| Some(copy.id.as_str()) == merged.prev_fence.as_deref())
                        {
                            Some(prev) => prev.snapshot.anchor_pubkey.clone(),
                            None => {
                                rejected.push((fence.id.clone(), "stale_prev_fence".to_owned()));
                                continue;
                            }
                        }
                    };
                    if !crate::group::fence::verify_recovery_anchor(&anchor_key, &merged) {
                        rejected.push((fence.id.clone(), "anchor_signature_invalid".to_owned()));
                        continue;
                    }
                } else {
                    if !near_head {
                        rejected.push((fence.id.clone(), "stale_prev_fence".to_owned()));
                        continue;
                    }
                    // Core candidate inspection: body, snapshot reconstruction and attached
                    // signatures must be valid, and at least one eligible admin must have signed
                    // (an unsigned or non-admin body is never persisted).
                    let inspection = match fencebuild::inspect_candidate(&current, &merged, now) {
                        Ok(inspection) => inspection,
                        Err(error) => {
                            rejected.push((fence.id.clone(), error.code));
                            continue;
                        }
                    };
                    if !inspection.valid_body {
                        let code = inspection
                            .reason
                            .clone()
                            .or_else(|| inspection.blocked_reason.clone())
                            .unwrap_or_else(|| "invalid_fence".to_owned());
                        rejected.push((fence.id.clone(), code));
                        continue;
                    }
                    if inspection.collected_signers.is_empty() {
                        rejected.push((fence.id.clone(), "not_eligible".to_owned()));
                        continue;
                    }
                }
                if existing.is_empty() {
                    if proposal_ids.len() >= MAX_PENDING_PROPOSALS {
                        rejected.push((fence.id.clone(), "state_cap_reached".to_owned()));
                        continue;
                    }
                    proposal_ids.insert(merged.id.clone());
                }
                let non_canonical_copies = working
                    .fences()
                    .into_iter()
                    .filter(|copy| {
                        !old_resolved.chain.contains(&copy.id) && !withdrawn.contains_key(&copy.id)
                    })
                    .count();
                if non_canonical_copies >= MAX_PENDING_PROPOSALS * protocol::MAX_COPIES_PER_FENCE {
                    rejected.push((fence.id.clone(), "state_cap_reached".to_owned()));
                    continue;
                }
            }
            if working.fences().len() >= crate::group::fence::MAX_FENCE_RECORDS {
                rejected.push((fence.id.clone(), "cap_exceeded".to_owned()));
                continue;
            }
            match working.insert_fence(merged.clone()) {
                Ok(()) => {
                    inserted_fences.push(merged);
                    accepted_fences += 1;
                }
                Err(error) => rejected.push((fence.id.clone(), error.code.to_string())),
            }
        }

        // ── Operations: candidate set = incoming + local pending buffer ───────────────────
        let existing_ops: BTreeSet<String> = current.ops().into_iter().map(|op| op.id).collect();
        let mut incoming_ops: Vec<OpRecord> = Vec::new();
        let mut seen: BTreeSet<String> = existing_ops.clone();
        for op in ops {
            if seen.contains(&op.id) {
                continue;
            }
            if let Err(error) = op.verify_envelope() {
                rejected.push((op.id.clone(), error.code.to_string()));
                continue;
            }
            if op.group_id != group_id {
                rejected.push((op.id.clone(), "wrong_group".to_owned()));
                continue;
            }
            seen.insert(op.id.clone());
            incoming_ops.push(op);
        }
        let mut local_pending: Vec<OpRecord> = Vec::new();
        for value in guard.node.pending_ops.iter() {
            if let Ok(op) = serde_json::from_value::<OpRecord>(value.clone()) {
                if op.group_id == group_id
                    && op.fence_id == old_head
                    && !seen.contains(&op.id)
                    && !existing_ops.contains(&op.id)
                {
                    seen.insert(op.id.clone());
                    local_pending.push(op);
                }
            }
        }
        let mut candidate_ops: Vec<OpRecord> = local_pending;
        candidate_ops.extend(incoming_ops.iter().cloned());
        // Operations an admitted/held fence folds are kept even though they reference the previous
        // head; any other operation naming a fence that is no longer the head is stale and must
        // not consume stored-op caps.
        let fence_owned_ops: BTreeSet<String> = working
            .fences()
            .into_iter()
            .flat_map(|fence| fence.ops.into_iter())
            .collect();

        // Probe: working (with admissible fences) + candidate ops, evaluated by the core reducer.
        let mut probe = working.clone();
        for op in &candidate_ops {
            if probe.ops().len() >= crate::group::fence::MAX_STORED_OPS + MAX_PENDING_OPS {
                break;
            }
            let _ = probe.insert_op(op.clone());
        }
        let probe_live = probe.live(now)?;

        let mut persist_ops: Vec<OpRecord> = Vec::new();
        let mut new_pending: Vec<OpRecord> = Vec::new();
        let mut pending_bytes = 0usize;
        let head_after_fences = probe_live.head.id.clone();
        for op in &candidate_ops {
            if op.fence_id != head_after_fences && !fence_owned_ops.contains(&op.id) {
                rejected.push((op.id.clone(), "stale_prev_fence".to_owned()));
                continue;
            }
            let kind = op.payload.get("kind").and_then(Value::as_str);
            let is_member_author = old_live.snapshot.members.iter().any(|m| m == &op.author);
            let witness_ok = kind == Some("member_add")
                && fencebuild::member_add_has_valid_witness(&current, &old_live, op);
            if let Some(reason) = probe_live.rejected_ops.get(&op.id) {
                if witness_ok {
                    // R3: a valid-witness member.add that is rejected consumes its invite; keep the
                    // record so every member observes the consumption (never a forged-witness op).
                    if existing_ops.contains(&op.id) {
                        continue;
                    }
                    persist_ops.push(op.clone());
                } else {
                    rejected.push((op.id.clone(), reason.clone()));
                }
                continue;
            }
            if probe_live.pending_ops.iter().any(|id| id == &op.id) {
                // Missing parent: isolate locally (only from current members; never caps/ledger).
                if op.fence_id != head_after_fences {
                    rejected.push((op.id.clone(), "stale_prev_fence".to_owned()));
                    continue;
                }
                if is_member_author {
                    let size = serde_json::to_vec(op)
                        .map(|bytes| bytes.len())
                        .unwrap_or(usize::MAX);
                    if new_pending.len() < MAX_PENDING_OPS
                        && size <= crate::group::fence::MAX_OP_RECORD_BYTES
                        && pending_bytes.saturating_add(size) <= MAX_PENDING_BYTES
                    {
                        pending_bytes = pending_bytes.saturating_add(size);
                        new_pending.push(op.clone());
                    } else {
                        rejected.push((op.id.clone(), "cap_exceeded".to_owned()));
                    }
                } else {
                    rejected.push((op.id.clone(), "missing_parent".to_owned()));
                }
                continue;
            }
            if existing_ops.contains(&op.id) {
                continue;
            }
            // Applied or ignored under the final head: keep in the canonical record set.
            persist_ops.push(op.clone());
        }

        // Live-op admission cap (B1-cap). Every admin fence carries the live applied/ignored
        // operations, and the core accepts at most MAX_FENCE_OPS in one fence. Keep a deterministic,
        // parent-closed subset of the live candidates that fits the remaining budget; excess
        // operations are refused `cap_exceeded` so an admin can compact first.
        let probe_live_ids: BTreeSet<&str> = probe_live
            .applied_ops
            .iter()
            .chain(probe_live.ignored_ops.iter())
            .map(String::as_str)
            .collect();
        let existing_live_ids: BTreeSet<&str> = probe_live_ids
            .iter()
            .copied()
            .filter(|id| existing_ops.contains(*id))
            .collect();
        let live_candidate_count = persist_ops
            .iter()
            .filter(|op| probe_live_ids.contains(op.id.as_str()))
            .count();
        let live_budget = MAX_LIVE_OPS.saturating_sub(existing_live_ids.len());
        if live_candidate_count > live_budget {
            let mut ordered: Vec<&OpRecord> = persist_ops
                .iter()
                .filter(|op| probe_live_ids.contains(op.id.as_str()))
                .collect();
            ordered.sort_by(|left, right| left.id.cmp(&right.id));
            let mut kept: BTreeSet<String> = BTreeSet::new();
            let mut dropped: BTreeSet<String> = BTreeSet::new();
            loop {
                let mut progress = false;
                for op in &ordered {
                    if kept.contains(&op.id) || dropped.contains(&op.id) {
                        continue;
                    }
                    let parents_ready = op.parents.iter().all(|parent| {
                        existing_live_ids.contains(parent.as_str()) || kept.contains(parent)
                    });
                    if !parents_ready {
                        continue;
                    }
                    if kept.len() < live_budget {
                        kept.insert(op.id.clone());
                    } else {
                        dropped.insert(op.id.clone());
                    }
                    progress = true;
                }
                if !progress {
                    break;
                }
            }
            // A candidate whose parent was dropped (or never resolvable) cannot stay live; refuse
            // it too so no unprobed operation enters the canonical ledger.
            for op in &ordered {
                if !kept.contains(&op.id) {
                    dropped.insert(op.id.clone());
                }
            }
            // A witness-verified rejected op (R3 invite consumption) whose parent was dropped
            // would become pending in the canonical ledger; refuse it with the same named cap.
            let mut dropped_by_parent: Vec<String> = Vec::new();
            persist_ops.retain(|op| {
                if dropped.contains(&op.id) {
                    return false;
                }
                if !probe_live_ids.contains(op.id.as_str())
                    && op.parents.iter().any(|parent| dropped.contains(parent))
                {
                    dropped_by_parent.push(op.id.clone());
                    return false;
                }
                true
            });
            for id in &dropped {
                rejected.push((id.clone(), "cap_exceeded".to_owned()));
            }
            for id in dropped_by_parent {
                rejected.push((id, "cap_exceeded".to_owned()));
            }
        }

        // Build the final record set (caps enforced before insert; persistence only on success).
        let mut final_ledger = current.clone();
        let mut final_inserted_fences: Vec<FenceRecord> = Vec::new();
        for fence in &inserted_fences {
            if final_ledger.fences().len() >= crate::group::fence::MAX_FENCE_RECORDS {
                rejected.push((fence.id.clone(), "cap_exceeded".to_owned()));
                continue;
            }
            match final_ledger.insert_fence(fence.clone()) {
                Ok(()) => final_inserted_fences.push(fence.clone()),
                Err(error) => rejected.push((fence.id.clone(), error.code.to_string())),
            }
        }
        let mut stored_ops = final_ledger.ops().len();
        let mut final_inserted_ops: Vec<OpRecord> = Vec::new();
        for op in &persist_ops {
            if stored_ops >= crate::group::fence::MAX_STORED_OPS {
                rejected.push((op.id.clone(), "cap_exceeded".to_owned()));
                continue;
            }
            match final_ledger.insert_op(op.clone()) {
                Ok(()) => {
                    stored_ops += 1;
                    final_inserted_ops.push(op.clone());
                }
                Err(error) => rejected.push((op.id.clone(), error.code.to_string())),
            }
        }
        let final_live = final_ledger.live(now)?;

        // Persist the pending buffer while the head is unchanged; a fence change makes every
        // old-head pending operation stale. `new_pending` is exactly the set the probe classified
        // pending at the final head; it is never inserted into the canonical ledger, so the buffer
        // must be derived from `new_pending` rather than from `final_live.pending_ops` (which is
        // always empty because `final_ledger` never holds buffered operations).
        let pending_values: Vec<Value> = if final_live.head.id == old_head {
            new_pending
                .iter()
                .filter_map(|op| serde_json::to_value(op).ok())
                .collect()
        } else {
            Vec::new()
        };
        let pending_changed = pending_values != guard.node.pending_ops;
        let pending_ids: Vec<String> = pending_values
            .iter()
            .filter_map(|value| value.get("id").and_then(Value::as_str).map(str::to_owned))
            .collect();

        let records_changed = !final_inserted_fences.is_empty() || !final_inserted_ops.is_empty();
        if records_changed {
            // Persist atomically before adopting the in-memory state; on failure nothing changes.
            self.store.save(&final_ledger)?;
        }

        // Node-document transitions (never authority).
        let new_head = final_live.head.id.clone();
        let mut doc = guard.node.clone();
        let mut node_changed = pending_changed;
        doc.pending_ops = pending_values;
        if new_head != old_head {
            if !old_live.invites.is_empty() {
                doc.invite_reissue_required = true;
                doc.cleared_at_ms = Some(now);
                doc.cleared_by_fence_id = Some(new_head.clone());
                doc.cleared_reason = Some(reason_name(final_live.head.reason).to_owned());
                node_changed = true;
            }
            let live_ids: BTreeSet<&str> = final_live.invites.keys().map(String::as_str).collect();
            let before = doc.invite_codes.len();
            doc.invite_codes
                .retain(|id, _| live_ids.contains(id.as_str()));
            if doc.invite_codes.len() != before {
                node_changed = true;
            }
            if let Some(meta) = doc.proposals.get_mut(&new_head) {
                meta.withdrawn = false;
            }
            doc.withdrawn.remove(&new_head);
            if final_live.head.reason == FenceReason::Recovery
                && !old_resolved.chain.contains(&new_head)
            {
                doc.last_recovery = Some(RecoveryRecord {
                    fence_id: new_head.clone(),
                    epoch: final_live.snapshot.epoch,
                    applied_ms: now,
                });
                if doc.pending_recovery.is_some() {
                    doc.pending_recovery = None;
                }
                node_changed = true;
            }
            let old_self_member = old_live
                .snapshot
                .members
                .iter()
                .any(|m| m == &self.device_id);
            let new_self_member = final_live
                .snapshot
                .members
                .iter()
                .any(|m| m == &self.device_id);
            if old_self_member && !new_self_member {
                let self_left = final_live.head.reason == FenceReason::AdminLeave
                    && !final_live
                        .head
                        .snapshot
                        .admins
                        .iter()
                        .any(|a| a == &self.device_id);
                if doc.left_ms.is_none() && doc.removed_ms.is_none() {
                    if self_left {
                        doc.left_ms = Some(now);
                    } else {
                        doc.removed_ms = Some(now);
                    }
                    node_changed = true;
                }
            } else if !old_self_member && new_self_member {
                doc.left_ms = None;
                doc.removed_ms = None;
                node_changed = true;
            }
        }
        // A member.remove/leave operation can drop this machine without a fence head change.
        {
            let old_self_member = old_live
                .snapshot
                .members
                .iter()
                .any(|m| m == &self.device_id);
            let new_self_member = final_live
                .snapshot
                .members
                .iter()
                .any(|m| m == &self.device_id);
            if old_self_member
                && !new_self_member
                && doc.removed_ms.is_none()
                && doc.left_ms.is_none()
            {
                doc.removed_ms = Some(now);
                node_changed = true;
            }
        }
        if node_changed {
            self.node_store.save_node(&doc)?;
        }
        guard.node = doc;
        if records_changed {
            guard.ledger = Some(final_ledger);
        }
        Ok(MergeOutcome {
            changed: records_changed,
            accepted_fences: accepted_fences.min(final_inserted_fences.len()),
            accepted_ops: final_inserted_ops.len(),
            rejected,
            missing_parents: pending_ids,
        })
    }
}

struct InviteInfo {
    issuer: String,
    expires_at_ms: u64,
}

/// Isolation bounds for non-canonical fence proposals and locally-buffered pending operations.
/// Neither consumes the canonical ledger's stored-record caps.
const MAX_PENDING_PROPOSALS: usize = 32;
const MAX_PENDING_OPS: usize = 64;
const MAX_PENDING_BYTES: usize = 512 * 1024;

/// Maximum number of live (`applied` + `ignored`) operations admitted at one canonical head.
///
/// Every admin fence carries the live operations so a fence never silently drops live state (B1),
/// and the core accepts at most `MAX_FENCE_OPS` operations in one fence. Keep enough headroom for
/// an admin-change operation a fence may need, and refuse further live operations with
/// `cap_exceeded` ("compact first") until an admin folds the live set into a fence.
pub(crate) const MAX_LIVE_OPS: usize = crate::group::fence::MAX_FENCE_OPS - 8;

fn live_ops_len(live: &Live) -> usize {
    live.applied_ops
        .len()
        .saturating_add(live.ignored_ops.len())
}

fn live_op_cap_error() -> HostlessError {
    HostlessError::new(
        "cap_exceeded",
        "too many live operations in this fence context; compact the group state before adding more",
    )
}

fn ensure_live_op_room(live: &Live) -> Result<(), HostlessError> {
    if live_ops_len(live) >= MAX_LIVE_OPS {
        Err(live_op_cap_error())
    } else {
        Ok(())
    }
}

struct MergeOutcome {
    changed: bool,
    accepted_fences: usize,
    accepted_ops: usize,
    rejected: Vec<(String, String)>,
    missing_parents: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoSignKind {
    AdminSignature,
    Acceptance,
}

/// Handle one hostless mesh frame (`{"hostless":{op,params,id}}`) for the installed node at the
/// mesh dispatch point. The caller has already authenticated `peer` and checked the namespace.
#[allow(dead_code)]
pub async fn handle_mesh_frame(peer: &str, payload: &Value) -> Value {
    handle_mesh_frame_controlled(peer, payload, None).await
}

/// [`handle_mesh_frame`] with the mesh channel's caller-disconnect control: an in-flight
/// `mcp.call` observes it (the target call cancels and drains instead of running on unowned).
pub async fn handle_mesh_frame_controlled(
    peer: &str,
    payload: &Value,
    control: Option<crate::remote::CallControl>,
) -> Value {
    let (op, id) = frame_meta(payload);
    let request = match parse_request(payload) {
        Ok(request) => request,
        Err(error) => return protocol::error_envelope_for(&op, id, &error),
    };
    let result: Result<Value, HostlessError> = if request.op == OP_MCP_CALL {
        match mcp_hook() {
            Some(hook) => {
                hook.handle_mcp_call_controlled(peer, &request.params, control)
                    .await
            }
            None => Err(HostlessError::new(
                "mcp_not_available",
                "direct group MCP is not available on this device",
            )),
        }
    } else if request.op == "observe.tasks" {
        crate::observe::group::handle_tasks_op(peer, &request.params).await
    } else if request.op == OP_AUDIT_READ {
        match installed() {
            Some(node) => {
                if !node.is_member(peer).await {
                    Err(HostlessError::new(
                        "not_member",
                        "only a current member may read group audit rows",
                    ))
                } else {
                    match audit_hook() {
                        Some(hook) => hook.handle_audit_read(peer, &request.params).await,
                        None => Err(HostlessError::new(
                            "audit_not_available",
                            "group audit fanout is not available on this device",
                        )),
                    }
                }
            }
            None => Err(HostlessError::new(
                "not_joined",
                "this device serves no hostless group",
            )),
        }
    } else {
        match installed() {
            Some(node) => node.handle_op(peer, &request.op, &request.params).await,
            None => Err(HostlessError::new(
                "hostless_unavailable",
                "this device serves no hostless group",
            )),
        }
    };
    match result {
        Ok(value) => protocol::success_envelope(&request.op, request.id, value),
        Err(error) => protocol::error_envelope_for(&request.op, request.id, &error),
    }
}

// ── Small free helpers ──────────────────────────────────────────────────────────────────────

/// Bootstrap hints for an invite: self first (with any stored addresses), then other current
/// members, merged with stored peer hints, bounded by `MAX_HINTS`. Hints are untrusted
/// navigation data; they never authorize a join.
fn hints_for(device_id: &str, node: &NodeDocument, live: &Live) -> InviteHints {
    let mut peers: Vec<PeerHint> = Vec::new();
    let ordered: Vec<String> = std::iter::once(device_id.to_owned())
        .chain(
            live.snapshot
                .members
                .iter()
                .filter(|member| member.as_str() != device_id)
                .cloned(),
        )
        .collect();
    for id in ordered {
        let stored = node.hints.iter().find(|hint| hint.id == id);
        let name = node
            .names
            .get(&id)
            .cloned()
            .or_else(|| stored.and_then(|hint| hint.name.clone()));
        peers.push(PeerHint {
            name,
            addresses: stored
                .map(|hint| hint.addresses.clone())
                .unwrap_or_default(),
            broker: stored.and_then(|hint| hint.broker.clone()),
            id,
        });
        if peers.len() >= protocol::MAX_HINTS {
            break;
        }
    }
    InviteHints {
        peers,
        broker: node.invite_hints.broker.clone(),
    }
    .sanitize()
}

fn reason_name(reason: FenceReason) -> &'static str {
    match reason {
        FenceReason::Genesis => "genesis",
        FenceReason::AdminAdd => "admin_add",
        FenceReason::AdminRemove => "admin_remove",
        FenceReason::AdminLeave => "admin_leave",
        FenceReason::Policy => "policy",
        FenceReason::EpochBump => "epoch_bump",
        FenceReason::Compact => "compact",
        FenceReason::Recovery => "recovery",
    }
}

/// The device a fence proposal targets, inferred from the previous snapshot's sets.
fn target_device(fence: &FenceRecord, prev: &Snapshot) -> Option<String> {
    let added: Vec<&String> = fence
        .snapshot
        .admins
        .iter()
        .filter(|admin| !prev.admins.iter().any(|other| other == *admin))
        .collect();
    let removed: Vec<&String> = prev
        .admins
        .iter()
        .filter(|admin| !fence.snapshot.admins.iter().any(|other| other == *admin))
        .collect();
    match fence.reason {
        FenceReason::AdminAdd => added.first().map(|device| (*device).clone()),
        FenceReason::AdminRemove | FenceReason::AdminLeave => {
            removed.first().map(|device| (*device).clone())
        }
        _ => None,
    }
}

fn proposal_summary(fence: &FenceRecord, target_name: Option<&str>) -> String {
    let target = target_name.unwrap_or("the target machine");
    match fence.reason {
        FenceReason::AdminAdd => format!("Promote {target} to admin"),
        FenceReason::AdminRemove => format!("Remove {target} from the admins"),
        FenceReason::AdminLeave => format!("{target} asked to leave the admin role"),
        FenceReason::Policy => "Change the group policy".to_owned(),
        FenceReason::EpochBump => "Advance the token epoch".to_owned(),
        FenceReason::Compact => "Compact expired tokens".to_owned(),
        FenceReason::Recovery => "Anchor recovery".to_owned(),
        FenceReason::Genesis => "Genesis".to_owned(),
    }
}

fn anchor_fingerprint(pubkey: &str) -> String {
    let digest = protocol::sha256_hex_str(pubkey.as_bytes());
    format!("sha256:{}", &digest[..8])
}

fn local_device_name() -> Option<String> {
    for key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty()
                && trimmed.chars().count() <= 64
                && !trimmed.chars().any(char::is_control)
            {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn removal_parents_for(ledger: &Ledger, live: &Live, target: &str) -> Vec<String> {
    let applied: BTreeSet<&str> = live.applied_ops.iter().map(String::as_str).collect();
    let mut parents: Vec<String> = Vec::new();
    for op in ledger.ops() {
        if !applied.contains(op.id.as_str()) {
            continue;
        }
        let kind = op.payload.get("kind").and_then(Value::as_str);
        let matches = match kind {
            Some("member_remove") => {
                op.payload.get("device_id").and_then(Value::as_str) == Some(target)
            }
            Some("leave") => op.author == target,
            _ => false,
        };
        if matches {
            parents.push(op.id);
        }
    }
    parents.sort();
    parents.dedup();
    if parents.len() > crate::group::fence::MAX_PARENTS {
        parents = parents[parents.len() - crate::group::fence::MAX_PARENTS..].to_vec();
    }
    parents
}

/// Causal parents for operations validated against current membership (member removal/leave and
/// token minting): every live `member_add` that admitted one of `targets` in the current fence
/// context. Citing them orders the dependent operation after the join regardless of record-id
/// order (B7 and token-scope minting); a device already present in the fence snapshot needs no
/// parent.
fn member_add_parents_for<'a>(
    ledger: &Ledger,
    live: &Live,
    targets: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let targets: BTreeSet<&str> = targets.into_iter().collect();
    if targets.is_empty() {
        return Vec::new();
    }
    let applied: BTreeSet<&str> = live.applied_ops.iter().map(String::as_str).collect();
    let mut parents: Vec<String> = ledger
        .ops()
        .into_iter()
        .filter(|op| {
            applied.contains(op.id.as_str())
                && targets.contains(op.author.as_str())
                && op.payload.get("kind").and_then(Value::as_str) == Some("member_add")
        })
        .map(|op| op.id)
        .collect();
    parents.sort();
    parents.dedup();
    if parents.len() > crate::group::fence::MAX_PARENTS {
        parents = parents[parents.len() - crate::group::fence::MAX_PARENTS..].to_vec();
    }
    parents
}

fn pairing_code(group_id: &str, target: &str, now: u64) -> (String, u64) {
    let seed =
        protocol::sha256_hex_str(format!("summrise-pairing|{group_id}|{target}|{now}").as_bytes());
    let alphabet = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut code = String::new();
    let bytes = seed.as_bytes();
    for (index, byte) in bytes.iter().take(8).enumerate() {
        if index == 4 {
            code.push('-');
        }
        code.push(alphabet[(*byte as usize) % alphabet.len()] as char);
    }
    let expires_at_ms = now.saturating_add(10 * 60 * 1000);
    (code, expires_at_ms)
}

fn id_list(value: Option<&Value>) -> Result<Vec<String>, HostlessError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(array) = value.as_array() else {
        return Err(HostlessError::new(
            "invalid_request",
            "an id list must be an array",
        ));
    };
    if array.len() > protocol::MAX_SYNC_IDS {
        return Err(HostlessError::new(
            "payload_too_large",
            "the id list exceeds the bounded size",
        ));
    }
    let mut ids = Vec::with_capacity(array.len());
    for item in array {
        let Some(id) = item.as_str() else {
            return Err(HostlessError::new(
                "invalid_request",
                "an id list must hold strings",
            ));
        };
        if !is_hex_id(id) {
            return Err(HostlessError::new(
                "invalid_request",
                "an id list must hold 64-hex ids",
            ));
        }
        ids.push(id.to_owned());
    }
    Ok(ids)
}

fn parse_record_values(value: Option<&Value>, field: &str) -> Result<Vec<Value>, HostlessError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Some(array) = value.as_array() else {
        return Err(HostlessError::new(
            "invalid_request",
            format!("`{field}` must be an array"),
        ));
    };
    if array.len() > protocol::MAX_SYNC_RECORDS {
        return Err(HostlessError::new(
            "payload_too_large",
            format!("too many records in `{field}`"),
        ));
    }
    Ok(array.clone())
}

/// One fetched chain page: genesis, canonical fences, their operations, hints, and whether more
/// pages follow.
type ChainBatch = (
    FenceRecord,
    Vec<FenceRecord>,
    Vec<OpRecord>,
    InviteHints,
    bool,
);

fn parse_chain_batch(result: &Value) -> Result<ChainBatch, HostlessError> {
    let genesis: FenceRecord = result
        .get("genesis")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .ok_or_else(|| {
            HostlessError::new("verification_failed", "the peer returned no genesis record")
        })?;
    let fences: Vec<FenceRecord> = result
        .get("fences")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let ops: Vec<OpRecord> = result
        .get("ops")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let hints: InviteHints = result
        .get("hints")
        .cloned()
        .and_then(|value| {
            if value.is_array() {
                serde_json::from_value::<Vec<PeerHint>>(value)
                    .ok()
                    .map(|peers| InviteHints {
                        peers,
                        broker: None,
                    })
            } else {
                serde_json::from_value::<InviteHints>(value).ok()
            }
        })
        .unwrap_or_default()
        .sanitize();
    let more = result.get("more").and_then(Value::as_bool).unwrap_or(false);
    Ok((genesis, fences, ops, hints, more))
}

/// One sync response: fences, operations, missing fence/op ids, and whether more pages follow.
type SyncResponse = (
    Vec<FenceRecord>,
    Vec<OpRecord>,
    Vec<String>,
    Vec<String>,
    bool,
);

fn parse_sync_response(result: &Value) -> Result<SyncResponse, HostlessError> {
    let fences: Vec<FenceRecord> = result
        .get("fences")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let ops: Vec<OpRecord> = result
        .get("ops")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let missing_fences: Vec<String> = result
        .get("missing_fences")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let missing_ops: Vec<String> = result
        .get("missing_ops")
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
        .unwrap_or_default();
    let more = result.get("more").and_then(Value::as_bool).unwrap_or(false);
    Ok((fences, ops, missing_fences, missing_ops, more))
}

/// Build the ledger view whose canonical head is the fence named by a recovery fence's
/// `prev_fence` (all fences at or before that generation, plus the stored operations whose
/// fences may reference them). A recovery that re-folds a same-generation branch or names an
/// ancestor must be inspected against the fence it names, not against the current canonical head
/// (whose generation may already be past it or on the losing branch); the core `resolve` on the
/// full ledger then decides whether the recovery becomes canonical (P5).
fn recovery_inspect_base(base: &Ledger, fence: &FenceRecord) -> Result<Ledger, HostlessError> {
    let Some(prev_id) = fence.prev_fence.as_deref() else {
        return Err(HostlessError::new(
            "invalid_recovery_blob",
            "the recovery fence names no previous fence",
        ));
    };
    // `Ledger::fences()` lists persisted non-genesis copies; the genesis is the base case.
    let cap_generation = if prev_id == base.genesis_id() {
        0
    } else {
        match base
            .fences()
            .into_iter()
            .find(|copy| copy.id == prev_id && copy.group_id == base.group_id())
        {
            Some(prev_copy) => prev_copy.generation,
            None => {
                return Err(HostlessError::new(
                    "stale_prev_fence",
                    "the recovery fence names a fence this machine does not hold",
                ));
            }
        }
    };
    let mut trimmed = Ledger::new(base.genesis().clone())?;
    // P1-3: an ops-bearing fence cannot be re-validated without its operations; include them in
    // the trimmed base too (operations for fences past the cap are simply unreferenced).
    for op in base.ops() {
        let _ = trimmed.insert_op(op);
    }
    for copy in base.fences() {
        if copy.generation > cap_generation {
            continue;
        }
        let _ = trimmed.insert_fence(copy);
    }
    let resolved = trimmed.resolve()?;
    if resolved.head.id != prev_id {
        return Err(HostlessError::new(
            "stale_prev_fence",
            "the recovery fence names a previous fence that is not canonical on this machine's chain",
        ));
    }
    Ok(trimmed)
}

fn candidate_sync_params(ledger: &Ledger, key: &SigningKey, now: u64) -> Option<Value> {
    let fences: Vec<String> = ledger.fences().into_iter().map(|fence| fence.id).collect();
    let fence_copies: Vec<String> = ledger
        .fences()
        .into_iter()
        .map(|fence| fencebuild::fence_copy_digest(&fence))
        .collect();
    let ops: Vec<String> = ledger.ops().into_iter().map(|op| op.id).collect();
    // Every sync carries a fresh signed read-only proof bound to this group/genesis/time/nonce.
    // Current members are identified by the mesh-authenticated peer id and ignore it; a device
    // that was removed uses it to receive the restricted removal-evidence answer (P6).
    let proof = protocol::sign_sync_proof(
        key,
        ledger.group_id(),
        ledger.genesis_id(),
        now,
        &fencebuild::random_hex_32(),
    )
    .ok()?;
    Some(json!({
        "group_id": ledger.group_id(),
        "genesis": ledger.genesis_id(),
        "fences": fences,
        "fence_copies": fence_copies,
        "ops": ops,
        "proof": proof,
    }))
}

fn verify_join_invite(
    ledger: &Ledger,
    live: &Live,
    parsed: &protocol::ParsedInvite,
    device_id: &str,
    now: u64,
) -> Result<(), HostlessError> {
    if ledger.group_id() != parsed.group_id {
        return Err(HostlessError::new(
            "group_mismatch",
            "the fetched chain belongs to another group than the invite names",
        ));
    }
    let Some(invite) = live.invites.get(&parsed.invite_id) else {
        let op_exists = ledger.ops().into_iter().any(|op| op.id == parsed.invite_id);
        if op_exists {
            return Err(HostlessError::new(
                "invite_cleared",
                "the invite was cleared by an admin fence; ask an admin to reissue it",
            ));
        }
        return Err(HostlessError::new(
            "invite_not_synced",
            "the peer has not merged the invite in its current fence context",
        )
        .with_retry_after_ms(2_000));
    };
    if invite.revoked {
        return Err(HostlessError::new(
            "invite_revoked",
            "this invite was revoked",
        ));
    }
    if invite.used_by.is_some() {
        return Err(HostlessError::new(
            "invite_already_used",
            "this invite was already redeemed",
        ));
    }
    if invite.expires_at_ms <= now {
        return Err(HostlessError::new(
            "invite_expired",
            "this invite has expired; ask for a fresh one",
        ));
    }
    if let Some(target) = &invite.target_device_id {
        if target != device_id {
            return Err(HostlessError::new(
                "invite_binding_mismatch",
                "this invite is bound to a different device",
            ));
        }
    }
    if invite.code_hash != protocol::invite_hash(&parsed.code) {
        return Err(HostlessError::new(
            "invite_invalid",
            "the invite code does not match this invite",
        ));
    }
    if live
        .snapshot
        .members
        .iter()
        .any(|member| member == device_id)
    {
        return Err(HostlessError::new(
            "already_member",
            "this machine is already a member",
        ));
    }
    Ok(())
}

fn map_reducer_reason(reason: &str) -> HostlessError {
    let reason = reason.strip_prefix("parent_rejected:").unwrap_or(reason);
    let (code, message) = match reason {
        "invite_expired" => (
            "invite_expired",
            "the invite has expired; ask an admin for a fresh one",
        ),
        "invite_revoked" => ("invite_revoked", "the invite was revoked"),
        "invite_used" | "invite_consumed" | "invite_already_used" => {
            ("invite_already_used", "this invite was already redeemed")
        }
        "already_member" => ("already_member", "this machine is already a member"),
        "stale_invite" => (
            "invite_cleared",
            "the invite predates a membership change; ask an admin for a fresh invite",
        ),
        "invite_binding_mismatch" | "invite_target" => (
            "invite_binding_mismatch",
            "this invite is bound to another device",
        ),
        "invalid_code" | "invalid_invite" | "invalid_parent" => (
            "verification_failed",
            "the join request is not valid for this invite",
        ),
        "unknown_invite" => (
            "invite_cleared",
            "the invite was cleared by an admin change; ask for a fresh invite",
        ),
        "invalid_witness" => ("verification_failed", "the invite witness did not verify"),
        "cap_exceeded" => (
            "state_cap_reached",
            "the group state reached a configured cap",
        ),
        "admin_removal_requires_fence" => (
            "admin_removal_requires_fence",
            "removing an admin requires an admin-removal fence",
        ),
        "admin_leave_requires_fence" => (
            "admin_leave_requires_fence",
            "an admin must leave through an admin-leave fence",
        ),
        "not_member" => ("not_member", "this device is not a member"),
        "admin_required" => ("admin_required", "an admin signature is required"),
        "invite_ttl" => (
            "verification_failed",
            "the invite lifetime is not valid for this group policy",
        ),
        "duplicate_token"
        | "token_revoked"
        | "invalid_token"
        | "invalid_token_name"
        | "invalid_token_expiry"
        | "token_scope_not_member" => (
            "invalid_token",
            "the token operation was refused by the group rules",
        ),
        "unknown_token" => ("no_such_token", "no such token in the current state"),
        "invalid_group_name" => ("invalid_name", "the group name is not valid"),
        "invalid_device" => ("invalid_request", "the device id is not valid"),
        "invalid_operation" => (
            "invalid_operation",
            "the operation was refused by the group rules",
        ),
        other => ("refused", other),
    };
    HostlessError::new(code, message)
}

fn map_candidate_error(code: &str) -> HostlessError {
    let message = match code {
        "fence_advanced" => "the proposal was built on an older fence; sync and re-propose it",
        "admin_conflict" => "admin changes are paused while conflicting admin fences exist; anchor recovery resolves it",
        "snapshot_mismatch" | "not_synced" => "the proposal's state does not match this machine's canonical head; sync and retry",
        "stale_prev_fence" => "the recovery fence names a previous fence that is not this machine's canonical head; sync or import the honest head first",
        "anchor_signature_invalid" => "the anchor signature does not verify against the current anchor public key",
        "last_admin" | "sole_admin_anchor_required" => "the last admin cannot leave; promote another admin or use anchor recovery",
        "anchor_recovery_required" => "with one or two admins, removing an admin requires an anchor recovery fence",
        "zero_admins" => "the admin set cannot be empty",
        "epoch_bump" | "epoch_regression" => "the fence epoch is not valid for this change",
        "cap_exceeded" => "the group state reached a configured cap",
        "not_eligible" => "this machine is not an eligible signer",
        "invalid_recovery_blob" | "invalid_recovery" => "the recovery fence is not valid",
        other => return HostlessError::new(other, "the proposal is not valid against this machine's canonical head"),
    };
    HostlessError::new(code, message)
}

fn candidate_state_name(candidate: &CandidateState, now: u64, expires_at_ms: u64) -> &'static str {
    if candidate.applied {
        "applied"
    } else if now > expires_at_ms {
        "expired"
    } else if candidate.ready {
        "ready_to_publish"
    } else if !candidate.missing_acceptances.is_empty() && candidate.missing_signers.is_empty() {
        "pending_acceptance"
    } else {
        "pending_signatures"
    }
}

fn co_sign_response(
    fence_id: &str,
    fence: &FenceRecord,
    candidate: &CandidateState,
    accepted: bool,
    applied: bool,
) -> Value {
    let kind = reason_name(fence.reason);
    let target_accepted = kind == "admin_add" && candidate.missing_acceptances.is_empty();
    let state = if applied || candidate.applied {
        "applied"
    } else if candidate.ready {
        "ready_to_publish"
    } else if !candidate.missing_acceptances.is_empty() && candidate.missing_signers.is_empty() {
        "pending_acceptance"
    } else {
        "pending_signatures"
    };
    json!({
        "signed": accepted,
        "accepted": accepted,
        "proposal_id": fence_id,
        "fence_id": fence_id,
        "state": state,
        "required_signers": candidate.eligible,
        "required_signatures": candidate.required_signers,
        "collected_signers": candidate.collected_signers,
        "missing_signers": candidate.missing_signers,
        "target_accepted": target_accepted,
        "applied": applied,
    })
}

fn epoch_bump_response(result: Value) -> Value {
    let proposal = result.get("proposal").cloned().unwrap_or(Value::Null);
    let applied = result
        .get("applied")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    json!({
        "proposal_id": proposal.get("proposal_id"),
        "kind": proposal.get("kind"),
        "state": if applied { "applied" } else { proposal.get("state").and_then(Value::as_str).unwrap_or("pending_signatures") },
        "required_signers": proposal.get("required_signers"),
        "collected_signers": proposal.get("collected_signers"),
        "missing_signers": proposal.get("missing_signers"),
        "token_epoch": proposal.get("token_epoch"),
        "proposal": proposal,
        "applied": applied,
    })
}
