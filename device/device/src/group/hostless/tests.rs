//! Slice-2 hostless regression tests (B1/B2/P1/P5/P6/P7/R3/W1) over an in-process transport.
//!
//! Derived from the stage-2 review PoCs (originally asserting the buggy behaviour of 25ae0993);
//! each test now asserts the corrected outcome so the fixes stay pinned in the ordinary suite.

use super::client::{HostlessFuture, Transport};
use super::fence_response::tokens_revoked_notice;
use super::node::{CanonicalView, Clock, HostlessNode};
use super::{fencebuild, protocol, HostlessError};
use crate::group::fence::{
    derive_group_id, fold_operations, sign_recovery_anchor, FenceKind, FenceReason, FenceRecord,
    Ledger, OpRecord, Snapshot, RECORD_VERSION,
};
use crate::group::migration::anchor as migration_anchor;
use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const NOW: u64 = 1_900_000_000_000;

fn device_key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn data_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("s2rev-{tag}-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).expect("temp data dir");
    path
}

fn clock() -> Clock {
    Arc::new(|| NOW)
}

/// A transport with no peers: every call is `unreachable` (also makes `spawn_push` a no-op).
struct NoPeer;

impl Transport for NoPeer {
    fn call<'a>(
        &'a self,
        _peer: &'a str,
        _op: &'a str,
        _params: Value,
        _budget_ms: u64,
    ) -> HostlessFuture<'a> {
        Box::pin(async {
            Err(HostlessError::new(
                "unreachable",
                "no peer in the review harness",
            ))
        })
    }
}

#[derive(Default)]
struct Net {
    nodes: Mutex<HashMap<String, Arc<HostlessNode>>>,
    delays: Mutex<HashMap<String, u64>>,
}

impl Net {
    fn set_delay(&self, peer: &str, ms: u64) {
        self.delays.lock().unwrap().insert(peer.to_owned(), ms);
    }
}

/// In-process mesh: a call to a registered peer runs `handle_op` with the caller's proven id.
/// An unknown peer answers `unreachable`, except `sync` which answers a deterministic empty page
/// so the per-peer budget can be measured without a second node (R3).
struct FakeTransport {
    net: Arc<Net>,
    caller: String,
}

impl Transport for FakeTransport {
    fn call<'a>(
        &'a self,
        peer: &'a str,
        op: &'a str,
        params: Value,
        budget_ms: u64,
    ) -> HostlessFuture<'a> {
        let net = Arc::clone(&self.net);
        let caller = self.caller.clone();
        let peer = peer.to_owned();
        let op = op.to_owned();
        Box::pin(async move {
            let delay = net.delays.lock().unwrap().get(&peer).copied().unwrap_or(0);
            if delay > 0 {
                if delay > budget_ms {
                    tokio::time::sleep(Duration::from_millis(budget_ms)).await;
                    return Err(HostlessError::new(
                        "timeout",
                        "the peer did not answer within the call budget",
                    )
                    .with_retry_after_ms(2_000));
                }
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            let node = net.nodes.lock().unwrap().get(&peer).cloned();
            if let Some(node) = node {
                return node.handle_op(&caller, &op, &params).await;
            }
            if op == protocol::OP_SYNC {
                let group_id = params.get("group_id").and_then(Value::as_str).unwrap_or("");
                return Ok(json!({
                    "group_id": group_id,
                    "fences": [],
                    "ops": [],
                    "missing_fences": [],
                    "missing_ops": [],
                    "more": false,
                    "head": { "fence_id": "0".repeat(64), "generation": 0, "epoch": 1 },
                    "hints": [],
                    "self_name": null,
                }));
            }
            Err(HostlessError::new(
                "unreachable",
                "no such peer in the review harness",
            ))
        })
    }
}

fn make_single(tag: &str, key: SigningKey) -> Arc<HostlessNode> {
    let data = data_dir(tag);
    Arc::new(
        HostlessNode::new_with_clock(&data, key, Arc::new(NoPeer), 0, clock())
            .expect("open hostless node"),
    )
}

fn make_node(net: &Arc<Net>, tag: &str, key: SigningKey) -> Arc<HostlessNode> {
    let data = data_dir(tag);
    let caller = fencebuild::device_id_of(&key);
    let transport: Arc<dyn Transport> = Arc::new(FakeTransport {
        net: Arc::clone(net),
        caller: caller.clone(),
    });
    let node = Arc::new(
        HostlessNode::new_with_clock(&data, key, transport, 0, clock())
            .expect("open hostless node"),
    );
    net.nodes.lock().unwrap().insert(caller, Arc::clone(&node));
    node
}

async fn view(node: &HostlessNode) -> CanonicalView {
    node.canonical_view().await.expect("canonical view")
}

/// Push records as this node's own member peer (the production receive path).
async fn push(node: &HostlessNode, fences: Vec<Value>, ops: Vec<Value>) -> Value {
    let v = view(node).await;
    let group_id = v.group_id.clone();
    node.handle_op(
        &v.this_device_id,
        "push",
        &json!({ "group_id": group_id, "fences": fences, "ops": ops }),
    )
    .await
    .expect("push accepted")
}

fn recovery_fence(
    group_id: &str,
    prev_fence: &str,
    anchor_key: &SigningKey,
    snapshot: Snapshot,
    generation: u64,
) -> FenceRecord {
    let mut fence = FenceRecord {
        v: RECORD_VERSION,
        kind: FenceKind::Fence,
        group_id: group_id.to_owned(),
        generation,
        prev_fence: Some(prev_fence.to_owned()),
        reason: FenceReason::Recovery,
        as_of_ms: NOW + 5_000,
        genesis_nonce: None,
        snapshot,
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    fence.id = fence.compute_id().expect("fence id");
    fence.anchor_sig = Some(sign_recovery_anchor(anchor_key, &fence).expect("anchor signature"));
    fence
}

/// Regression for B1: `build_fence_proposal` used to base the new snapshot on `prev.snapshot`
/// with `ops: []`, so a member who joined since the last fence could not be promoted
/// (`unknown_device`) and a `compact` fence reverted a live rename and dropped a live
/// `member.add`. The builder now folds live operations into the snapshot and carries them in the
/// fence, so promotion builds a valid proposal and compaction keeps the rename and the member.
#[tokio::test]
async fn b1_fence_preserves_live_ops_and_promotes_post_fence_member() {
    let admin_key = device_key(0x11);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let join_key = device_key(0x22);
    let join_id = fencebuild::device_id_of(&join_key);
    let node = make_single("b1-live", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa0)), None)
        .await
        .expect("create");
    let v0 = view(&node).await;
    node.rename("Beta").await.expect("rename");
    assert_eq!(view(&node).await.snapshot.name, "Beta");

    // Equivalent of a joining device: admin-signed invite op + witnessed member.add op.
    let code = "a".repeat(32);
    let invite = fencebuild::build_invite_op(
        &admin_key,
        &v0.group_id,
        &v0.genesis_id,
        &[],
        &code,
        NOW + 600_000,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&invite).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "invite rejected: {r}"
    );
    let witness = fencebuild::build_invite_witness(
        &admin_key,
        &v0.group_id,
        &v0.genesis_id,
        &invite.id,
        &code,
        &join_id,
    )
    .unwrap();
    let add = fencebuild::build_member_add_op(
        &join_key,
        &v0.group_id,
        &v0.genesis_id,
        &invite.id,
        &witness,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&add).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "member.add rejected: {r}"
    );
    let v1 = view(&node).await;
    assert!(
        v1.snapshot.members.contains(&join_id),
        "join did not apply: {:?}",
        v1.snapshot.members
    );
    assert_eq!(v1.snapshot.name, "Beta");

    // B1: promote a member who joined after the previous fence succeeds as a proposal awaiting
    // the target's acceptance.
    let promoted = node
        .promote(&json!({ "device_id": join_id.clone() }), false)
        .await
        .expect("promote of a post-fence member");
    assert_eq!(
        promoted["applied"], false,
        "promote applied without target acceptance: {promoted}"
    );
    assert_eq!(
        promoted["proposal"]["state"], "pending_acceptance",
        "unexpected state: {promoted}"
    );
    let proposal_id = promoted["proposal"]["proposal_id"]
        .as_str()
        .expect("proposal id")
        .to_owned();
    node.withdraw_proposal(&proposal_id)
        .await
        .expect("withdraw promotion");

    // B1: an admin fence keeps the live rename and the post-fence member.
    node.compact().await.expect("compact");
    let v2 = view(&node).await;
    assert_eq!(v2.snapshot.name, "Beta", "compact reverted the live rename");
    assert!(
        v2.snapshot.members.contains(&join_id),
        "compact dropped the post-fence member"
    );
    // Members are stored sorted (the newly joined id sorts before the creator's id here).
    let mut expected_members = vec![admin_id.clone(), join_id.clone()];
    expected_members.sort();
    assert_eq!(v2.snapshot.members, expected_members);
}

/// Regression for B1/R5: a `token_revoke` tombstone is a live op, and a following `compact` fence
/// built from `prev.snapshot` used to drop it, letting the same `(token_id, token_hash)` mint
/// again. Compaction now carries the revocation tombstone and the revoked bearer stays refused
/// `token_revoked`.
#[tokio::test]
async fn b1_compact_keeps_token_revocation_tombstone() {
    let admin_key = device_key(0x31);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let node = make_single("b1-token", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa1)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let token_id = "0a".repeat(32);
    let token_hash = protocol::sha256_hex_str(b"review-revoked-bearer");
    let mint = fencebuild::build_token_mint_op(
        &admin_key,
        &v.group_id,
        &v.genesis_id,
        &[],
        &token_id,
        &token_hash,
        "t1",
        std::slice::from_ref(&admin_id),
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&mint).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "mint rejected: {r}"
    );
    assert_eq!(view(&node).await.snapshot.tokens.len(), 1);
    // The core-correct revoke cites the mint op; without the parent the revoke races the mint
    // (see poc_b2_revoke_without_causal_parent_... and Build B evidence).
    let revoke = fencebuild::build_token_revoke_op(
        &admin_key,
        &v.group_id,
        &v.genesis_id,
        std::slice::from_ref(&mint.id),
        &token_id,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&revoke).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "revoke rejected: {r}"
    );
    let v1 = view(&node).await;
    assert!(v1.snapshot.tokens.is_empty());
    assert_eq!(v1.snapshot.revocations.len(), 1);

    // While the tombstone is live, re-minting the same bearer is refused `token_revoked`.
    let remint = fencebuild::build_token_mint_op(
        &admin_key,
        &v1.group_id,
        &v1.fence_id,
        std::slice::from_ref(&revoke.id),
        &token_id,
        &token_hash,
        "t1",
        std::slice::from_ref(&admin_id),
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&remint).unwrap()]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert_eq!(rejected.len(), 1, "expected token_revoked rejection: {r}");
    assert_eq!(rejected[0]["code"], "token_revoked");

    // B1: compact keeps the live revocation tombstone.
    node.compact().await.expect("compact");
    let v2 = view(&node).await;
    assert!(v2.snapshot.tokens.is_empty());
    assert_eq!(
        v2.snapshot.revocations.len(),
        1,
        "compact dropped the revocation tombstone"
    );

    // The tombstone survives the fence, so the revoked bearer cannot be re-minted (R5).
    let remint2 = fencebuild::build_token_mint_op(
        &admin_key,
        &v2.group_id,
        &v2.fence_id,
        &[],
        &token_id,
        &token_hash,
        "t1",
        std::slice::from_ref(&admin_id),
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&remint2).unwrap()]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert_eq!(
        rejected.len(),
        1,
        "re-mint after compact was not rejected: {r}"
    );
    assert_eq!(rejected[0]["code"], "token_revoked", "unexpected: {r}");
    assert_eq!(
        view(&node).await.snapshot.tokens.len(),
        0,
        "revoked bearer revived after compact"
    );
}

/// Regression for P5: a same-generation anchor recovery over genesis used to be rejected as
/// `stale_prev_fence` after F1 was locally applied, although the core re-folds to the recovery
/// fence at that generation. Import now inspects against `prev_fence` and the core re-fold makes
/// the recovery canonical.
#[tokio::test]
async fn p5_same_generation_recovery_refolds_over_admin_fence() {
    let admin_key = device_key(0x41);
    let anchor_key = device_key(0xa4);
    let anchor_id = fencebuild::device_id_of(&anchor_key);
    let node = make_single("p5-refold", admin_key.clone());
    node.create("Alpha", &anchor_id, None)
        .await
        .expect("create");
    node.epoch_bump().await.expect("epoch_bump");
    let v = view(&node).await;
    assert_eq!(v.generation, 1);
    let mut snapshot = v.snapshot.clone();
    snapshot.epoch += 1;
    snapshot.tokens.clear();
    snapshot.revocations.clear();
    let recovery = recovery_fence(&v.group_id, &v.genesis_id, &anchor_key, snapshot, 1);
    // P5: a same-generation anchor recovery naming genesis re-folds over the applied F1.
    let imported = node
        .recovery_import(&json!({ "fence": serde_json::to_value(&recovery).unwrap() }))
        .await
        .expect("same-generation recovery import over F1");
    assert_eq!(
        imported["applied"], true,
        "same-generation recovery not applied: {imported}"
    );
    assert_eq!(
        imported["state"], "applied",
        "unexpected recovery state: {imported}"
    );
    let v_after = view(&node).await;
    assert_eq!(
        v_after.fence_id, recovery.id,
        "recovery did not become canonical"
    );
    assert_eq!(v_after.snapshot.epoch, 3, "unexpected epoch: {v_after:?}");

    // Core re-fold: F1 at generation 1 was tentatively applied; the anchor recovery at the same
    // generation (prev = genesis) wins and becomes canonical.
    let (genesis, _) = fencebuild::build_genesis(&admin_key, "Alpha", &anchor_id, NOW).unwrap();
    let mut ledger = Ledger::new(genesis.clone()).unwrap();
    let mut f1 = fencebuild::build_fence_proposal(
        &ledger,
        &admin_key,
        NOW,
        &fencebuild::FenceChange::EpochBump,
    )
    .unwrap();
    fencebuild::sign_fence_admin(&mut f1, &admin_key).unwrap();
    ledger.insert_fence(f1.clone()).unwrap();
    assert_eq!(ledger.resolve().unwrap().head.id, f1.id);
    let mut rsnap = genesis.snapshot.clone();
    rsnap.epoch = 3; // F1 is epoch 2; a recovery must bump the epoch
    let core_recovery = recovery_fence(&genesis.group_id, &genesis.id, &anchor_key, rsnap, 1);
    ledger.insert_fence(core_recovery.clone()).unwrap();
    let resolved = ledger.resolve().unwrap();
    assert_eq!(
        resolved.head.id, core_recovery.id,
        "core did not re-fold to the anchor recovery"
    );
    assert_eq!(resolved.head.reason, FenceReason::Recovery);
}

/// Regression for P5: a fresh device importing a recovery that adds it used to be asked to
/// accept, but `recovery_accept` required a verified ledger head (`not_joined`), so the
/// acceptance could never be produced. The pending body now keeps the signed chain proof, so
/// acceptance rebuilds the base chain and applies the recovery.
#[tokio::test]
async fn p5_fresh_device_accepts_pending_recovery() {
    let admin_key = device_key(0x51);
    let anchor_key = device_key(0xa5);
    let anchor_id = fencebuild::device_id_of(&anchor_key);
    let fresh_key = device_key(0x52);
    let fresh_id = fencebuild::device_id_of(&fresh_key);
    let admin = make_single("p5-fresh-admin", admin_key);
    admin
        .create("Alpha", &anchor_id, None)
        .await
        .expect("create");
    let v = view(&admin).await;
    let mut snapshot = v.snapshot.clone();
    snapshot.epoch += 1;
    let mut members = snapshot.members.clone();
    members.push(fresh_id.clone());
    members.sort();
    members.dedup();
    snapshot.members = members;
    let recovery = recovery_fence(&v.group_id, &v.genesis_id, &anchor_key, snapshot, 1);
    let export = admin.recovery_export().await.expect("recovery_export");
    let envelope =
        protocol::decode_blob(export["blob"].as_str().expect("blob")).expect("decode blob");

    let (fresh, fresh_data) = make_single_dir("p5-fresh-device", fresh_key.clone());
    let imported = fresh
        .recovery_import(&json!({
            "fence": serde_json::to_value(&recovery).unwrap(),
            "genesis": envelope["genesis"].clone(),
            "fences": envelope["fences"].clone(),
        }))
        .await
        .expect("recovery import on fresh device");
    assert_eq!(imported["applied"], false, "unexpected import: {imported}");
    assert_eq!(
        imported["state"], "awaiting_acceptance",
        "unexpected state: {imported}"
    );
    let fence_id = imported["fence_id"].as_str().expect("fence id").to_owned();
    let needs = imported["needs_acceptance_from"].as_array().expect("needs");
    assert!(
        needs
            .iter()
            .any(|row| row["id"].as_str() == Some(fresh_id.as_str())),
        "fresh device is not asked to accept: {imported}"
    );

    // The pending node.json is the first hostless state file this fresh device wrote (no ledger
    // exists yet); restart it and confirm the owner-only namespace left behind can be reopened.
    drop(fresh);
    let fresh = Arc::new(
        HostlessNode::new_with_clock(&fresh_data, fresh_key, Arc::new(NoPeer), 0, clock())
            .expect("reopen fresh device with pending recovery"),
    );

    // P5: the fresh device rebuilds the chain from the pending proof, signs its acceptance and
    // applies the recovery fence (it is added as a member and admin-accepted as a member).
    let accepted = fresh
        .recovery_accept(&fence_id)
        .await
        .expect("fresh device accepts pending recovery");
    assert_eq!(
        accepted["accepted"], true,
        "unexpected accept response: {accepted}"
    );
    assert_eq!(
        accepted["applied"], true,
        "fresh recovery not applied: {accepted}"
    );
    let fv = view(&fresh).await;
    assert!(
        fv.snapshot.members.contains(&fresh_id),
        "fresh device not a member: {fv:?}"
    );
    assert_eq!(
        fv.fence_id, fence_id,
        "recovery fence not canonical on fresh device"
    );
}

/// Regression for P6: `op_sync` used to gate only on `group_id` + `genesis_id`, so a non-member
/// could pull the whole record set (token metadata and the invite record) while `ping`/`push`
/// from the same peer were refused. Non-member sync is now refused `not_a_member` unless the
/// device proves former membership with a fresh signed read-only proof, and then only the
/// canonical chain, chain ops and its own removal evidence are returned.
#[tokio::test]
async fn p6_nonmember_sync_is_refused() {
    let admin_key = device_key(0x61);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let node = make_single("p6-sync", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa6)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let mint = fencebuild::build_token_mint_op(
        &admin_key,
        &v.group_id,
        &v.genesis_id,
        &[],
        &"0b".repeat(32),
        &protocol::sha256_hex_str(b"p6-token"),
        "t1",
        &[admin_id],
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&mint).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "mint rejected: {r}"
    );

    let attacker_id = fencebuild::device_id_of(&device_key(0x62));
    // P6: a non-member without a signed read-only proof (and former-member evidence) is refused.
    let err = node
        .handle_op(
            &attacker_id,
            "sync",
            &json!({
                "group_id": v.group_id.clone(),
                "genesis": v.genesis_id.clone(),
                "fences": [],
                "fence_copies": [],
                "ops": [],
            }),
        )
        .await
        .expect_err("non-member sync unexpectedly answered");
    assert_eq!(err.code, "not_a_member", "unexpected refusal: {err:?}");
    // Even with a self-signed proof the attacker is refused (no former-member evidence).
    let proof = protocol::sign_sync_proof(
        &device_key(0x62),
        &v.group_id,
        &v.genesis_id,
        NOW,
        &fencebuild::random_hex_32(),
    )
    .unwrap();
    let err = node
        .handle_op(
            &attacker_id,
            "sync",
            &json!({
                "group_id": v.group_id.clone(),
                "genesis": v.genesis_id.clone(),
                "fences": [],
                "fence_copies": [],
                "ops": [],
                "proof": proof,
            }),
        )
        .await
        .expect_err("unknown peer with proof unexpectedly answered");
    assert_eq!(err.code, "not_a_member", "unexpected refusal: {err:?}");

    // Control: the same non-member is refused on the member-gated ops.
    assert_eq!(
        node.handle_op(
            &attacker_id,
            "ping",
            &json!({ "group_id": v.group_id.clone() })
        )
        .await
        .unwrap_err()
        .code,
        "not_member"
    );
    assert_eq!(
        node.handle_op(
            &attacker_id,
            "push",
            &json!({ "group_id": v.group_id.clone(), "fences": [], "ops": [] })
        )
        .await
        .unwrap_err()
        .code,
        "not_member"
    );
}

/// Regression for P7: `invite_view_for` used to check revoked/used/expired/target before the
/// code hash, so a caller who knew only `invite_id` (which P6 used to leak) learned the invite
/// state without the code. The code is now verified first: a wrong code answers `invite_invalid`
/// for live and revoked invites alike, and state is only revealed to a caller holding the code.
#[tokio::test]
async fn p7_invite_state_is_not_revealed_before_code_check() {
    let admin_key = device_key(0x71);
    let node = make_single("p7-oracle", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa7)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let invite = node.invite(&json!({})).await.expect("invite");
    let invite_id = invite["invite_id"].as_str().expect("invite_id").to_owned();
    let attacker = fencebuild::device_id_of(&device_key(0x72));
    let wrong = "f".repeat(32);
    let fetch =
        |id: String| json!({ "group_id": v.group_id.clone(), "invite_id": id, "code": wrong });

    let e_unknown = node
        .handle_op(&attacker, "join.fetch", &fetch("ab".repeat(32)))
        .await
        .unwrap_err();
    assert_eq!(e_unknown.code, "invite_not_synced");
    let e_live = node
        .handle_op(&attacker, "join.fetch", &fetch(invite_id.clone()))
        .await
        .unwrap_err();
    assert_eq!(e_live.code, "invite_invalid");
    // P7: without the correct code a revoked invite answers exactly like a live one
    // (`invite_invalid`); state is only revealed to a caller that presents the one-time code.
    let revoke = fencebuild::build_invite_revoke_op(
        &admin_key,
        &v.group_id,
        &v.genesis_id,
        std::slice::from_ref(&invite_id),
        &invite_id,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&revoke).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "invite revoke rejected: {r}"
    );
    let e_revoked = node
        .handle_op(&attacker, "join.fetch", &fetch(invite_id))
        .await
        .unwrap_err();
    assert_eq!(
        e_revoked.code, "invite_invalid",
        "revoked state leaked before code verification: {e_revoked:?}"
    );
    assert_eq!(
        e_live.code, e_revoked.code,
        "state oracle before code check"
    );
    assert_ne!(e_unknown.code, e_live.code);
}

/// Regression for P1: receive-side caps (512 fences, 1024 ops) used to be filled by
/// envelope-valid records that never became canonical, so legitimate signed fences/ops were then
/// refused `cap_exceeded` and the ledger persisted the debris. Unsigned junk fences and
/// stale/missing-parent ops are now refused or isolated before the caps; valid governance and
/// token mints still apply.
#[tokio::test]
async fn p1_junk_records_do_not_consume_caps() {
    let admin_key = device_key(0x81);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let node = make_single("p1-caps", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa8)), None)
        .await
        .expect("create");
    let v = view(&node).await;

    // 512 envelope-valid unsigned generation-1 fences fill MAX_STORED_FENCES.
    let mut total_fences = 0usize;
    for batch in 0..2u64 {
        let fences: Vec<Value> = (0..256u64)
            .map(|i| {
                let idx = batch * 256 + i;
                let mut fence = FenceRecord {
                    v: RECORD_VERSION,
                    kind: FenceKind::Fence,
                    group_id: v.group_id.clone(),
                    generation: 1,
                    prev_fence: Some(v.genesis_id.clone()),
                    reason: FenceReason::EpochBump,
                    as_of_ms: NOW + 1 + idx,
                    genesis_nonce: None,
                    snapshot: v.snapshot.clone(),
                    ops: Vec::new(),
                    signatures: Vec::new(),
                    admin_acceptances: Vec::new(),
                    member_acceptances: Vec::new(),
                    anchor_sig: None,
                    id: String::new(),
                };
                fence.id = fence.compute_id().unwrap();
                serde_json::to_value(&fence).unwrap()
            })
            .collect();
        let r = push(&node, fences, vec![]).await;
        // P1: unsigned junk fences are refused before they reach the ledger/caps.
        assert!(
            !r["rejected"].as_array().unwrap().is_empty(),
            "flood fences were not rejected: {r}"
        );
        assert_eq!(
            r["accepted"]["fences"].as_u64().unwrap(),
            0,
            "junk fences accepted: {r}"
        );
        total_fences += r["accepted"]["fences"].as_u64().unwrap() as usize;
    }
    assert_eq!(total_fences, 0);

    // A valid signed admin epoch bump is refused by the receive-side cap.
    let mut valid = FenceRecord {
        v: RECORD_VERSION,
        kind: FenceKind::Fence,
        group_id: v.group_id.clone(),
        generation: 1,
        prev_fence: Some(v.genesis_id.clone()),
        reason: FenceReason::EpochBump,
        as_of_ms: NOW + 10_000,
        genesis_nonce: None,
        snapshot: {
            let mut s = v.snapshot.clone();
            s.epoch += 1;
            s.tokens.clear();
            s.revocations.clear();
            s
        },
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    valid.id = valid.compute_id().unwrap();
    fencebuild::sign_fence_admin(&mut valid, &admin_key).unwrap();
    valid.verify_envelope().expect("valid fence envelope");
    let r = push(&node, vec![serde_json::to_value(&valid).unwrap()], vec![]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert!(rejected.is_empty(), "valid epoch-bump fence rejected: {r}");
    assert_eq!(
        r["accepted"]["fences"].as_u64().unwrap(),
        1,
        "valid fence not accepted: {r}"
    );
    assert_eq!(
        view(&node).await.fence_id,
        valid.id,
        "valid fence not canonical: {r}"
    );

    // 1024 envelope-valid pending member.add ops (missing invite parent) fill MAX_STORED_OPS.
    let attacker_key = device_key(0x82);
    let mut total_ops = 0usize;
    for batch in 0..4u64 {
        let ops: Vec<Value> = (0..256u64)
            .map(|i| {
                let idx = batch * 256 + i;
                let parent = protocol::sha256_hex_str(format!("missing-invite-{idx}").as_bytes());
                let payload = json!({
                    "kind": "member_add",
                    "invite_id": parent,
                    "witness": { "signer": admin_id.clone(), "sig": "ab".repeat(64) },
                });
                let op = OpRecord::sign(
                    &attacker_key,
                    &v.group_id,
                    &v.genesis_id,
                    &[parent],
                    payload,
                )
                .unwrap();
                serde_json::to_value(&op).unwrap()
            })
            .collect();
        let r = push(&node, vec![], ops).await;
        // P1: missing-parent member.add ops from a non-member are isolated/rejected, never stored.
        assert!(
            !r["rejected"].as_array().unwrap().is_empty(),
            "flood ops were not rejected: {r}"
        );
        assert_eq!(
            r["accepted"]["ops"].as_u64().unwrap(),
            0,
            "junk ops accepted: {r}"
        );
        total_ops += r["accepted"]["ops"].as_u64().unwrap() as usize;
    }
    assert_eq!(total_ops, 0);
    // The canonical ledger holds only genesis + the valid epoch-bump fence and no junk ops.
    let ledger_ops = view(&node).await;
    assert_eq!(ledger_ops.snapshot.members.len(), 1);

    // A valid admin-signed token mint on the new canonical head is accepted (no cap poison).
    let vh = view(&node).await;
    let mint = fencebuild::build_token_mint_op(
        &admin_key,
        &vh.group_id,
        &vh.fence_id,
        &[],
        &"0c".repeat(32),
        &protocol::sha256_hex_str(b"p1-token"),
        "p1",
        &[admin_id],
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&mint).unwrap()]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert!(rejected.is_empty(), "valid token mint rejected: {r}");
    assert_eq!(
        r["accepted"]["ops"].as_u64().unwrap(),
        1,
        "valid op not accepted: {r}"
    );
    assert_eq!(
        view(&node).await.snapshot.tokens.len(),
        1,
        "valid token not live: {r}"
    );
}

/// Regression for R3: `sync_now` used to cap each peer call at 1500 ms while the mesh's own
/// lookup can take 2.3–3.2 s, so a peer answering in 2.5 s timed out at ~1.5 s. Each peer now
/// gets the full bounded wait and peers are dialed concurrently, so a 2.5 s answer succeeds
/// inside a 3 s wait while a 600 ms answer still succeeds.
#[tokio::test]
async fn r3_sync_budget_covers_slow_peer() {
    let admin_key = device_key(0x91);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let join_key = device_key(0x92);
    let join_id = fencebuild::device_id_of(&join_key);
    let net = Arc::new(Net::default());
    let admin = make_node(&net, "r3-admin", admin_key.clone());
    admin
        .create("Alpha", &fencebuild::device_id_of(&device_key(0xa9)), None)
        .await
        .expect("create");
    let v = view(&admin).await;
    // Add a second member over the crafted-op path so sync has one peer to call.
    let code = "b".repeat(32);
    let invite = fencebuild::build_invite_op(
        &admin_key,
        &v.group_id,
        &v.genesis_id,
        &[],
        &code,
        NOW + 600_000,
        None,
    )
    .unwrap();
    let r = push(&admin, vec![], vec![serde_json::to_value(&invite).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "invite rejected: {r}"
    );
    let witness = fencebuild::build_invite_witness(
        &admin_key,
        &v.group_id,
        &v.genesis_id,
        &invite.id,
        &code,
        &join_id,
    )
    .unwrap();
    let add = fencebuild::build_member_add_op(
        &join_key,
        &v.group_id,
        &v.genesis_id,
        &invite.id,
        &witness,
    )
    .unwrap();
    let r = push(&admin, vec![], vec![serde_json::to_value(&add).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "member.add rejected: {r}"
    );
    assert!(view(&admin).await.snapshot.members.contains(&join_id));

    // 2.5 s peer answer: the bounded wait covers it (no 1.5 s per-peer cap) and the peer is dialed
    // concurrently with the rest of the round.
    net.set_delay(&join_id, 2_500);
    let started = Instant::now();
    let out = admin
        .clone()
        .sync_now(&json!({ "wait_ms": 3000 }))
        .await
        .expect("sync_now");
    let elapsed = started.elapsed();
    let peers = out["peers"].as_array().unwrap();
    assert_eq!(peers.len(), 1);
    // R3: a 2.5 s peer answer fits inside the 3 s bounded wait; no 1.5 s per-peer cliff.
    assert_eq!(
        peers[0]["reachable"], true,
        "2.5 s peer answer failed inside a 3 s wait: {out}"
    );
    assert!(peers[0]["error"].is_null(), "unexpected error: {out}");
    assert!(
        elapsed >= Duration::from_millis(2_400) && elapsed < Duration::from_millis(3_500),
        "sync_now waited {elapsed:?}, expected ~2.5 s"
    );

    // Same peer answering in 600 ms succeeds.
    net.set_delay(&join_id, 600);
    let out = admin
        .clone()
        .sync_now(&json!({ "wait_ms": 3000 }))
        .await
        .expect("sync_now");
    let peers = out["peers"].as_array().unwrap();
    assert_eq!(peers[0]["reachable"], true, "unexpected failure: {out}");
    assert!(peers[0]["error"].is_null());
    assert_eq!(admin_id.len(), 64);
}

/// W1/W9: genesis is built and validated by the core (derivation + envelope), and the anchor key
/// may not be a member device key (both the builder and `Snapshot::validate_shape`).
#[tokio::test]
async fn w1_w9_genesis_and_anchor_boundary() {
    let admin_key = device_key(0x21);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let anchor_id = fencebuild::device_id_of(&device_key(0xaa));
    let node = make_single("w1-genesis", admin_key.clone());
    node.create("Alpha", &anchor_id, None)
        .await
        .expect("create");
    let v = view(&node).await;
    assert_eq!(v.generation, 0);
    assert_eq!(v.snapshot.members, vec![admin_id.clone()]);
    let export = node.recovery_export().await.expect("recovery_export");
    let envelope =
        protocol::decode_blob(export["blob"].as_str().expect("blob")).expect("decode blob");
    let genesis: FenceRecord =
        serde_json::from_value(envelope["genesis"].clone()).expect("genesis");
    genesis.verify_envelope().expect("genesis envelope");
    fencebuild::verify_genesis(&genesis).expect("verify_genesis");
    assert_eq!(derive_group_id(&genesis).unwrap(), v.group_id);

    // The builder refuses an anchor equal to the creating device key.
    let other = make_single("w1-anchor-self", device_key(0x22));
    let err = other
        .create("Alpha", &fencebuild::device_id_of(&device_key(0x22)), None)
        .await
        .expect_err("anchor == self accepted");
    assert_eq!(err.code, "invalid_anchor", "unexpected error: {err:?}");

    // The core snapshot shape also refuses an anchor colliding with a member key.
    let mut snapshot = v.snapshot.clone();
    snapshot.anchor_pubkey = admin_id;
    let err = snapshot
        .validate_shape()
        .expect_err("anchor collision accepted");
    assert_eq!(err.code, "anchor_key_collision");
}

/// Regression for B2: `revoke_token`/`revoke_invite` used to build the revoke without its
/// creation op as a causal parent. When the empty-parent revoke's record id sorted before the
/// mint's, the reducer rejected both (revoke `unknown_token`, mint vetoed `token_revoked`): the
/// token was gone from live state but **no revocation tombstone was recorded**, so the same
/// bearer could mint again (R5). Creation ops are now causal parents and a pre-pass-applied
/// revoke no longer vetoes its target, so the mint and revoke both apply and the tombstone
/// refuses a fresh re-mint `token_revoked`.
#[tokio::test]
async fn b2_concurrent_mint_and_revoke_leave_tombstone() {
    let admin_key = device_key(0x7b);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let node = make_single("b2-revoke", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xac)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let token_hash = protocol::sha256_hex_str(b"b2-revoked-bearer");
    let tools = vec!["runs.exec".to_owned()];
    // Find a token id whose empty-parent revoke sorts before its mint, so the outcome does not
    // depend on the random genesis nonce (both ids are derived from the group id).
    let mut chosen: Option<(String, OpRecord, OpRecord)> = None;
    for i in 0..4096u64 {
        let token_id = format!("{i:064x}");
        let mint = fencebuild::build_token_mint_op(
            &admin_key,
            &v.group_id,
            &v.genesis_id,
            &[],
            &token_id,
            &token_hash,
            "b2",
            std::slice::from_ref(&admin_id),
            &tools,
            false,
            None,
        )
        .unwrap();
        let revoke = fencebuild::build_token_revoke_op(
            &admin_key,
            &v.group_id,
            &v.genesis_id,
            &[],
            &token_id,
        )
        .unwrap();
        if revoke.id < mint.id {
            chosen = Some((token_id, mint, revoke));
            break;
        }
    }
    let (token_id, mint, revoke) =
        chosen.expect("no token id found where empty-parent revoke sorts before mint");

    // B2: the reducer waits for the concurrent mint before the revoke; both apply and the
    // revoke leaves a tombstone, independent of record-id order.
    let r = push(
        &node,
        vec![],
        vec![
            serde_json::to_value(&mint).unwrap(),
            serde_json::to_value(&revoke).unwrap(),
        ],
    )
    .await;
    let rejected = r["rejected"].as_array().unwrap();
    assert!(rejected.is_empty(), "mint+revoke rejected: {r}");
    let v1 = view(&node).await;
    assert!(v1.snapshot.tokens.is_empty(), "token still live: {r}");
    assert_eq!(
        v1.snapshot.revocations.len(),
        1,
        "B2: no tombstone appeared for the concurrent revoke"
    );

    // A *fresh* mint op (different payload/op id; re-sending the identical earlier mint op is an
    // idempotent replay) is refused by the tombstone. Cite the applied revoke as its causal parent
    // so the refusal is deterministic (`token_revoked`), as in the core tests. A concurrent,
    // unparented crafted re-mint can instead apply in the pre-pass and then be revoked (the
    // designed revoke-wins outcome, tombstone intact); that ordering is only reachable through
    // crafted/peer records, not the public mint API, which generates a fresh random id/hash.
    let remint = fencebuild::build_token_mint_op(
        &admin_key,
        &v1.group_id,
        &v1.fence_id,
        std::slice::from_ref(&revoke.id),
        &token_id,
        &token_hash,
        "b2-remint",
        &[admin_id],
        &tools,
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&remint).unwrap()]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert_eq!(
        rejected.len(),
        1,
        "re-mint after revoke was not rejected: {r}"
    );
    assert_eq!(
        rejected[0]["code"], "token_revoked",
        "unexpected rejection: {r}"
    );
    assert_eq!(
        view(&node).await.snapshot.tokens.len(),
        0,
        "B2: bearer revived after the revoke tombstone"
    );
}

/// W1 end-to-end: a real two-node join over the in-process transport followed by admin promotion
/// and compaction. Regression for B1: promotion of the joined member used to fail
/// (`unknown_device`) and compact used to drop them; now the target accepts and the promotion
/// applies, and compaction keeps the member and the promoted admin.
#[tokio::test]
async fn w1_join_then_promote_and_compact_keep_member() {
    let net = Arc::new(Net::default());
    let admin_key = device_key(0x23);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let admin = make_node(&net, "join-admin", admin_key);
    admin
        .create("Alpha", &fencebuild::device_id_of(&device_key(0xab)), None)
        .await
        .expect("create");
    let invite = admin.invite(&json!({})).await.expect("invite");
    let token = invite["invite_token"]
        .as_str()
        .expect("invite token")
        .to_owned();

    let join_key = device_key(0x24);
    let join_id = fencebuild::device_id_of(&join_key);
    let joiner = make_node(&net, "join-member", join_key);
    let joined = joiner
        .join(&json!({ "invite": token, "peers": [admin_id.clone()] }))
        .await
        .expect("join over fake transport");
    assert_eq!(joined["joined"], true, "join status: {joined}");

    let v = view(&admin).await;
    assert!(
        v.snapshot.members.contains(&join_id),
        "admin did not apply the join: {:?}",
        v.snapshot.members
    );
    let jv = view(&joiner).await;
    assert!(
        jv.snapshot.members.contains(&join_id),
        "joiner view: {:?}",
        jv.snapshot.members
    );

    // B1: promote the member who joined after genesis; the target accepts and the fence applies.
    let promoted = admin
        .promote(&json!({ "device_id": join_id.clone() }), false)
        .await
        .expect("promote of joined member");
    assert_eq!(
        promoted["proposal"]["state"], "pending_acceptance",
        "unexpected promote: {promoted}"
    );
    let proposal_id = promoted["proposal"]["proposal_id"]
        .as_str()
        .expect("proposal id")
        .to_owned();
    // Let the admin's push reach the joiner, then accept locally.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let accepted = joiner
        .accept_proposal(&proposal_id)
        .await
        .expect("joiner accepts promotion");
    assert_eq!(
        accepted["applied"], true,
        "promotion not applied on joiner: {accepted}"
    );
    let _ = admin
        .clone()
        .sync_now(&json!({ "wait_ms": 3000 }))
        .await
        .expect("admin sync");
    let v_admin = view(&admin).await;
    assert!(
        v_admin.snapshot.admins.contains(&join_id),
        "admin did not apply promotion: {v_admin:?}"
    );

    // B1: compact keeps the member who joined after genesis.
    admin.compact().await.expect("compact");
    let v2 = view(&admin).await;
    assert!(
        v2.snapshot.members.contains(&join_id),
        "compact dropped the member added since genesis"
    );
    assert_eq!(
        v2.snapshot.admins.len(),
        2,
        "compact dropped the promoted admin: {v2:?}"
    );
}

// ── Stage-3 fix regressions (B4, B7 remove/leave, B8, P1 pending, B1-cap, B9) ───────────────

fn make_single_dir(tag: &str, key: SigningKey) -> (Arc<HostlessNode>, PathBuf) {
    let data = data_dir(tag);
    let node = Arc::new(
        HostlessNode::new_with_clock(&data, key, Arc::new(NoPeer), 0, clock())
            .expect("open hostless node"),
    );
    (node, data)
}

fn read_json(path: &std::path::Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).expect("read json")).expect("parse json")
}

fn node_json_path(data: &std::path::Path) -> PathBuf {
    data.join("group-hostless").join("v1").join("node.json")
}

fn ledger_json_path(data: &std::path::Path) -> PathBuf {
    data.join("group-hostless").join("v1").join("ledger.json")
}

fn unsigned_epoch_fence(v: &CanonicalView, as_of_ms: u64) -> FenceRecord {
    let mut snapshot = v.snapshot.clone();
    snapshot.epoch += 1;
    snapshot.tokens.clear();
    snapshot.revocations.clear();
    let mut fence = FenceRecord {
        v: RECORD_VERSION,
        kind: FenceKind::Fence,
        group_id: v.group_id.clone(),
        generation: v.generation + 1,
        prev_fence: Some(v.fence_id.clone()),
        reason: FenceReason::EpochBump,
        as_of_ms,
        genesis_nonce: None,
        snapshot,
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    fence.id = fence.compute_id().unwrap();
    fence
}

fn signed_epoch_fence(v: &CanonicalView, key: &SigningKey, as_of_ms: u64) -> FenceRecord {
    let mut fence = unsigned_epoch_fence(v, as_of_ms);
    fencebuild::sign_fence_admin(&mut fence, key).unwrap();
    fence.verify_envelope().expect("valid fence envelope");
    fence
}

/// Admin-signed invite plus a witnessed, member-signed `member_add`, both in the fence context
/// named by `group_id`/`fence_id` (not pushed).
fn invite_and_add_ops(
    admin_key: &SigningKey,
    group_id: &str,
    fence_id: &str,
    member_key: &SigningKey,
    code: &str,
) -> (OpRecord, OpRecord) {
    let member_id = fencebuild::device_id_of(member_key);
    let invite = fencebuild::build_invite_op(
        admin_key,
        group_id,
        fence_id,
        &[],
        code,
        NOW + 600_000,
        None,
    )
    .unwrap();
    let witness = fencebuild::build_invite_witness(
        admin_key, group_id, fence_id, &invite.id, code, &member_id,
    )
    .unwrap();
    let add = fencebuild::build_member_add_op(member_key, group_id, fence_id, &invite.id, &witness)
        .unwrap();
    (invite, add)
}

#[tokio::test]
async fn default_fleet_token_scope_is_the_current_68_tool_ai_surface() {
    let admin_key = device_key(0x46);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let node = make_single("default-fleet-scope", admin_key);
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa3)), None)
        .await
        .expect("create");
    let minted = node
        .mint_token(&json!({
            "name": "default-scope",
            "device_ids": [admin_id.clone()],
        }))
        .await
        .expect("mint default-scope token");
    let tools: Vec<String> = minted["token_record"]["tools"]
        .as_array()
        .expect("token tools in mint response")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        tools.len(),
        68,
        "default scope is the 68-tool AI surface: {tools:?}"
    );
    assert!(
        tools.iter().any(|tool| tool == "task.begin"),
        "task.* is in the new-token default: {tools:?}"
    );
    assert!(
        tools.iter().any(|tool| tool == "browser.click"),
        "browser.click is in the new-token default"
    );
    for kept in ["plugins.list", "plugins.inspect", "plugins.logs"] {
        assert!(
            tools.iter().any(|tool| tool == kept),
            "{kept} stays in the new-token default: {tools:?}"
        );
    }
    for internal in [
        "txn.begin",
        "txn.commit",
        "txn.abort",
        "browser.cast",
        "plugins.add",
        "plugins.remove",
        "plugins.restart",
        "records.manage",
    ] {
        assert!(
            !tools.iter().any(|tool| tool == internal),
            "{internal} must not enter a default fleet token"
        );
    }
    // The persisted snapshot carries the same normalized scope.
    let v = view(&node).await;
    assert_eq!(v.snapshot.tokens[0].tools, tools);
}

/// Regression for B4: public `mint_token` → `compact` (the mint folds into F1) → public
/// `revoke_token`. The revoke used to cite the folded mint as parent, so the reducer marked it
/// pending while the API reported `state: "applied"` and the token stayed live. The revoke now
/// applies over the snapshot when the mint is folded, writes the tombstone, the next compact keeps
/// the tombstone, and a fresh mint of the same id/hash is refused `token_revoked`.
#[tokio::test]
async fn b4_revoke_after_compact_applies_and_keeps_tombstone() {
    let admin_key = device_key(0x35);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let node = make_single("b4-revoke-compact", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa2)), None)
        .await
        .expect("create");
    let minted = node
        .mint_token(&json!({
            "name": "b4",
            "device_ids": [admin_id.clone()],
            "tools": ["runs.exec"],
        }))
        .await
        .expect("mint");
    let token_id = minted["token_record"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    let token_plain = minted["token"].as_str().expect("token bearer").to_owned();
    let token_hash = protocol::sha256_hex_str(token_plain.as_bytes());
    assert_eq!(view(&node).await.snapshot.tokens.len(), 1);

    let first = node.compact().await.expect("compact folds the mint");
    assert_eq!(first["applied"], true, "first compact: {first}");
    assert_eq!(
        view(&node).await.snapshot.tokens.len(),
        1,
        "compact dropped the live token"
    );

    let revoked = node
        .revoke_token(&token_id)
        .await
        .expect("revoke token after compact");
    assert_eq!(revoked["state"], "applied", "revoke response: {revoked}");
    let v = view(&node).await;
    assert!(
        v.snapshot.tokens.is_empty(),
        "B4: revoke reported applied but the token is still live: {:?}",
        v.snapshot.tokens
    );
    assert_eq!(
        v.snapshot.revocations.len(),
        1,
        "B4: revoke wrote no tombstone: {:?}",
        v.snapshot.revocations
    );

    let second = node
        .compact()
        .await
        .expect("compact after post-compact revoke");
    assert_eq!(second["applied"], true, "second compact: {second}");
    let v2 = view(&node).await;
    assert!(v2.snapshot.tokens.is_empty());
    assert_eq!(
        v2.snapshot.revocations.len(),
        1,
        "B4: compact lost the tombstone: {v2:?}"
    );

    let remint = fencebuild::build_token_mint_op(
        &admin_key,
        &v2.group_id,
        &v2.fence_id,
        &[],
        &token_id,
        &token_hash,
        "b4-remint",
        &[admin_id],
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&remint).unwrap()]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert_eq!(
        rejected.len(),
        1,
        "re-mint after tombstone was not refused: {r}"
    );
    assert_eq!(
        rejected[0]["code"], "token_revoked",
        "unexpected re-mint refusal: {r}"
    );
}

/// Regression for B4 on the other admin-fence path that folds a mint while keeping the token: an
/// `admin_add` (promote) fence preserves active tokens when the epoch does not change. The public
/// revoke after that fence must again apply over the snapshot (not cite the folded mint) and write
/// the tombstone; the live tombstone refuses a re-mint.
#[tokio::test]
async fn b4_revoke_after_admin_add_fence_applies() {
    let admin_key = device_key(0x38);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let member_key = device_key(0x39);
    let member_id = fencebuild::device_id_of(&member_key);
    let (node, data) = make_single_dir("b4-admin-add", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa5)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let (invite, add) = invite_and_add_ops(
        &admin_key,
        &v.group_id,
        &v.fence_id,
        &member_key,
        &"7".repeat(32),
    );
    let r = push(
        &node,
        vec![],
        vec![
            serde_json::to_value(&invite).unwrap(),
            serde_json::to_value(&add).unwrap(),
        ],
    )
    .await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "invite/member_add rejected: {r}"
    );
    assert!(view(&node).await.snapshot.members.contains(&member_id));

    let minted = node
        .mint_token(&json!({
            "name": "b4f",
            "device_ids": [admin_id.clone()],
            "tools": ["runs.exec"],
        }))
        .await
        .expect("mint");
    let token_id = minted["token_record"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    let token_plain = minted["token"].as_str().expect("token bearer").to_owned();
    let token_hash = protocol::sha256_hex_str(token_plain.as_bytes());

    // Promoting the member folds invite + member_add + token_mint into the fence snapshot; the
    // token survives because the epoch does not change. Fulfil the target's admin acceptance with
    // the member key and push the completed copy.
    let promoted = node
        .promote(&json!({ "device_id": member_id.clone() }), false)
        .await
        .expect("promote");
    assert_eq!(
        promoted["proposal"]["state"], "pending_acceptance",
        "promote response: {promoted}"
    );
    let fence_id = promoted["proposal"]["proposal_id"]
        .as_str()
        .expect("proposal id")
        .to_owned();
    let ledger_doc = read_json(&ledger_json_path(&data));
    let mut fence: FenceRecord = serde_json::from_value(
        ledger_doc["fences"]
            .as_array()
            .unwrap()
            .iter()
            .find(|fence| fence["id"].as_str() == Some(fence_id.as_str()))
            .expect("promotion fence in ledger")
            .clone(),
    )
    .expect("parse promotion fence");
    fencebuild::sign_fence_admin_acceptance(&mut fence, &member_key).unwrap();
    let r = push(&node, vec![serde_json::to_value(&fence).unwrap()], vec![]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "accepted promotion rejected: {r}"
    );
    let v1 = view(&node).await;
    assert_eq!(
        v1.fence_id, fence_id,
        "promotion did not become canonical: {r}"
    );
    assert!(v1.snapshot.admins.contains(&member_id));
    assert_eq!(
        v1.snapshot.tokens.len(),
        1,
        "admin_add fence dropped the live token"
    );
    assert!(
        v1.applied_ops.is_empty(),
        "admin_add fence left live operations: {:?}",
        v1.applied_ops
    );

    let revoked = node
        .revoke_token(&token_id)
        .await
        .expect("revoke token after admin_add fence");
    assert_eq!(revoked["state"], "applied", "revoke response: {revoked}");
    let v2 = view(&node).await;
    assert!(
        v2.snapshot.tokens.is_empty(),
        "B4: token still live after revoke: {:?}",
        v2.snapshot.tokens
    );
    assert_eq!(
        v2.snapshot.revocations.len(),
        1,
        "B4: revoke after admin_add wrote no tombstone"
    );
    // The revoke is a live operation at the admin_add head; cite it as the re-mint's causal parent
    // so the refusal is deterministically `token_revoked`. Without the parent the re-mint races
    // the tombstone-creating revoke and can instead be refused `duplicate_token` (the token is
    // still in the base snapshot at the pre-pass); the final state is the tombstone either way.
    let ledger_doc = read_json(&ledger_json_path(&data));
    let revoke_id = ledger_doc["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| {
            op["payload"]["kind"].as_str() == Some("token_revoke")
                && op["payload"]["token_id"].as_str() == Some(token_id.as_str())
        })
        .and_then(|op| op["id"].as_str())
        .expect("token_revoke op in ledger")
        .to_owned();
    let remint = fencebuild::build_token_mint_op(
        &admin_key,
        &v2.group_id,
        &v2.fence_id,
        &[revoke_id],
        &token_id,
        &token_hash,
        "b4-admin-add-remint",
        &[admin_id],
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&remint).unwrap()]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert_eq!(rejected.len(), 1, "re-mint not refused: {r}");
    assert_eq!(rejected[0]["code"], "token_revoked", "unexpected: {r}");
}

/// Regression for B7 (remove): removing a member immediately after they joined used to build
/// `member_remove` with no parent, so when the removal's record id sorted before the `member_add`
/// the reducer rejected it `not_member`. The removal now cites the target's live `member_add`.
/// Group ids are random per `create`, so the test searches member keys for one whose parentless
/// removal would sort before its add; the failure is therefore deterministic, not a ~50% race.
#[tokio::test]
async fn b7_remove_after_join_same_context_is_ordered() {
    let admin_key = device_key(0x61);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let (node, data) = make_single_dir("b7-remove", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa6)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let anchor_id = fencebuild::device_id_of(&device_key(0xa6));

    let mut chosen = None;
    for seed in 1u8..=250 {
        if seed == 0x61 {
            continue;
        }
        let member_key = device_key(seed);
        let member_id = fencebuild::device_id_of(&member_key);
        if member_id == admin_id || member_id == anchor_id {
            continue;
        }
        let parentless = fencebuild::build_member_remove_op(
            &admin_key,
            &v.group_id,
            &v.fence_id,
            &[],
            &member_id,
        )
        .unwrap();
        let code = format!("{:032x}", u32::from(seed) + 1);
        let (invite, add) =
            invite_and_add_ops(&admin_key, &v.group_id, &v.fence_id, &member_key, &code);
        if parentless.id < add.id {
            chosen = Some((member_id, invite, add, parentless));
            break;
        }
    }
    let (member_id, invite, add, parentless) = chosen.expect("no adversarial ordering found");
    assert!(
        parentless.id < add.id,
        "test setup did not pick an adversarial ordering"
    );

    let r = push(
        &node,
        vec![],
        vec![
            serde_json::to_value(&invite).unwrap(),
            serde_json::to_value(&add).unwrap(),
        ],
    )
    .await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "invite/member_add rejected: {r}"
    );
    assert!(
        view(&node).await.snapshot.members.contains(&member_id),
        "join did not apply"
    );

    let removed = node
        .remove_machine(&member_id, &json!({}))
        .await
        .expect("B7: remove immediately after join");
    assert_eq!(removed["state"], "applied", "remove response: {removed}");
    assert!(
        !view(&node).await.snapshot.members.contains(&member_id),
        "member still present after removal"
    );
    let ledger = read_json(&ledger_json_path(&data));
    let removal = ledger["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["payload"]["kind"].as_str() == Some("member_remove"))
        .expect("member_remove op in ledger");
    assert!(
        removal["parents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|parent| parent.as_str() == Some(add.id.as_str())),
        "member_remove did not cite the live member_add: {removal}"
    );
}

/// Regression for B7 (leave): a member leaving immediately after joining used to build `leave`
/// with no parent, racing their own `member_add`. The ledger is seeded directly and the invite
/// code chosen so the parentless `leave` would sort before the `member_add`; the test therefore
/// failed deterministically before the fix. `leave` now cites the member's live `member_add`.
#[tokio::test]
async fn b7_leave_after_join_same_context_is_ordered() {
    let admin_key = device_key(0x63);
    let member_key = device_key(0x64);
    let member_id = fencebuild::device_id_of(&member_key);
    let anchor = fencebuild::device_id_of(&device_key(0xaf));
    let (genesis, _) = fencebuild::build_genesis(&admin_key, "Alpha", &anchor, NOW).unwrap();
    let group_id = genesis.group_id.clone();
    let mut seeded = None;
    for attempt in 1u32..=1024 {
        let code = format!("{attempt:032x}");
        let (invite, add) =
            invite_and_add_ops(&admin_key, &group_id, &genesis.id, &member_key, &code);
        let parentless =
            fencebuild::build_leave_op(&member_key, &group_id, &genesis.id, &[]).unwrap();
        if parentless.id < add.id {
            seeded = Some((invite, add, parentless));
            break;
        }
    }
    let (invite, add, parentless) = seeded.expect("no adversarial leave ordering found");
    assert!(
        parentless.id < add.id,
        "test setup did not pick an adversarial ordering"
    );

    let data = data_dir("b7-leave");
    let mut ledger = Ledger::new(genesis).unwrap();
    ledger.insert_op(invite).unwrap();
    ledger.insert_op(add.clone()).unwrap();
    let seeded_live = ledger.live(NOW).expect("seeded live state");
    assert!(
        seeded_live.snapshot.members.contains(&member_id),
        "seeded member not live: {:?}",
        seeded_live.snapshot.members
    );
    crate::group::fence::HostlessStore::new(&data)
        .save(&ledger)
        .expect("seed ledger");
    let node = Arc::new(
        HostlessNode::new_with_clock(&data, member_key, Arc::new(NoPeer), 0, clock())
            .expect("open seeded node"),
    );

    let left = node
        .leave()
        .await
        .expect("B7: leave immediately after join");
    assert_eq!(left["state"], "applied", "leave response: {left}");
    assert!(
        !view(&node).await.snapshot.members.contains(&member_id),
        "member still present after leave"
    );
    let ledger_doc = read_json(&ledger_json_path(&data));
    let leave = ledger_doc["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| op["payload"]["kind"].as_str() == Some("leave"))
        .expect("leave op in ledger");
    assert!(
        leave["parents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|parent| parent.as_str() == Some(add.id.as_str())),
        "leave did not cite the live member_add: {leave}"
    );
}

/// Regression for B8: `op_propose` with a fence that admission rejects (here an unsigned
/// near-head fence) used to re-read `ledger.fences()` for the id and index `copies[0]`, panicking
/// with an index-out-of-bounds and storing proposal metadata first. It now refuses the fence
/// cleanly and stores nothing for it; an admitted signed proposal still stores its metadata.
#[tokio::test]
async fn b8_propose_rejected_fence_is_a_clean_refusal() {
    let admin_key = device_key(0x7e);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let (node, data) = make_single_dir("b8-propose", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xae)), None)
        .await
        .expect("create");
    let v = view(&node).await;

    let unsigned = unsigned_epoch_fence(&v, NOW + 1);
    let result = node
        .handle_op(
            &admin_id,
            "propose",
            &json!({
                "group_id": v.group_id,
                "fence": serde_json::to_value(&unsigned).unwrap(),
                "proposed_by": "ab".repeat(32),
                "pairing_code": "AAAA-BBBB",
            }),
        )
        .await;
    let error = match result {
        Err(error) => error,
        Ok(value) => panic!("unsigned proposal was admitted unexpectedly: {value}"),
    };
    assert_ne!(
        error.code, "internal_error",
        "unsigned proposal must be refused cleanly: {error:?}"
    );
    let doc = read_json(&node_json_path(&data));
    assert!(
        doc["proposals"]
            .as_object()
            .is_some_and(|proposals| !proposals.contains_key(unsigned.id.as_str())),
        "metadata stored for a rejected fence: {}",
        doc["proposals"]
    );
    let ledger_doc = read_json(&ledger_json_path(&data));
    assert!(
        ledger_doc["fences"].as_array().is_some_and(|fences| fences
            .iter()
            .all(|fence| fence["id"].as_str() != Some(unsigned.id.as_str()))),
        "rejected fence stored in the ledger: {ledger_doc}"
    );
    assert_eq!(
        view(&node).await.fence_id,
        v.fence_id,
        "rejected proposal changed the canonical head"
    );

    // An admitted signed proposal still stores metadata and applies (P8 behavior preserved).
    let signed = signed_epoch_fence(&v, &admin_key, NOW + 2);
    let result = node
        .handle_op(
            &admin_id,
            "propose",
            &json!({
                "group_id": v.group_id,
                "fence": serde_json::to_value(&signed).unwrap(),
            }),
        )
        .await
        .expect("signed proposal admitted");
    assert_eq!(result["applied"], true, "proposal response: {result}");
    let doc = read_json(&node_json_path(&data));
    assert!(
        doc["proposals"]
            .as_object()
            .is_some_and(|proposals| proposals.contains_key(signed.id.as_str())),
        "admitted proposal metadata missing: {}",
        doc["proposals"]
    );
}

/// Regression for P1-pending: the 64-op member pending buffer used to be silently dropped because
/// `pending_values` filtered `new_pending` by the ledger's pending set (always empty). Member orphan
/// ops are now persisted in `node.json.pending_ops` (bounded at 64, the 65th refused
/// `cap_exceeded`, non-member orphans refused `missing_parent`) and never enter `ledger.json`.
#[tokio::test]
async fn p1_pending_buffer_persists_and_is_bounded() {
    let admin_key = device_key(0x84);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let (node, data) = make_single_dir("p1-pending", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa9)), None)
        .await
        .expect("create");
    let v = view(&node).await;

    let mut orphan_ops = Vec::new();
    for i in 0..64u64 {
        let parent = protocol::sha256_hex_str(format!("p1-missing-{i}").as_bytes());
        let payload = json!({
            "kind": "member_add",
            "invite_id": parent,
            "witness": { "signer": admin_id.clone(), "sig": "ab".repeat(64) },
        });
        let op = OpRecord::sign(&admin_key, &v.group_id, &v.fence_id, &[parent], payload).unwrap();
        orphan_ops.push(serde_json::to_value(&op).unwrap());
    }
    let r = push(&node, vec![], orphan_ops).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "pending batch rejected: {r}"
    );
    assert_eq!(r["accepted"]["ops"], 0, "pending ops counted accepted: {r}");
    assert_eq!(
        r["missing_parents"].as_array().unwrap().len(),
        64,
        "missing_parents: {r}"
    );
    let doc = read_json(&node_json_path(&data));
    assert_eq!(
        doc["pending_ops"].as_array().unwrap().len(),
        64,
        "P1: member orphan ops were not kept in node.json pending_ops: {r}"
    );
    let ledger_doc = read_json(&ledger_json_path(&data));
    assert_eq!(
        ledger_doc["ops"].as_array().unwrap().len(),
        0,
        "P1: pending ops leaked into ledger.json"
    );

    // The 65th member orphan is refused `cap_exceeded`; the buffer stays at 64.
    let parent = protocol::sha256_hex_str(b"p1-missing-64");
    let extra = OpRecord::sign(
        &admin_key,
        &v.group_id,
        &v.fence_id,
        std::slice::from_ref(&parent),
        json!({
            "kind": "member_add",
            "invite_id": parent,
            "witness": { "signer": admin_id.clone(), "sig": "ab".repeat(64) },
        }),
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&extra).unwrap()]).await;
    assert!(
        r["rejected"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["code"] == "cap_exceeded"),
        "P1: 65th pending op was not bounded: {r}"
    );
    assert_eq!(
        read_json(&node_json_path(&data))["pending_ops"]
            .as_array()
            .unwrap()
            .len(),
        64
    );

    // A non-member orphan is refused `missing_parent` and never buffered.
    let attacker_key = device_key(0x85);
    let parent = protocol::sha256_hex_str(b"p1-attacker-parent");
    let attacker_op = OpRecord::sign(
        &attacker_key,
        &v.group_id,
        &v.fence_id,
        std::slice::from_ref(&parent),
        json!({
            "kind": "member_add",
            "invite_id": parent,
            "witness": { "signer": admin_id.clone(), "sig": "ab".repeat(64) },
        }),
    )
    .unwrap();
    let r = push(
        &node,
        vec![],
        vec![serde_json::to_value(&attacker_op).unwrap()],
    )
    .await;
    assert!(
        r["rejected"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["code"] == "missing_parent"),
        "P1: non-member orphan accepted: {r}"
    );
    assert_eq!(
        read_json(&node_json_path(&data))["pending_ops"]
            .as_array()
            .unwrap()
            .len(),
        64
    );

    // A valid token mint on the current head still applies; buffer and ledger stay separate.
    let mint = fencebuild::build_token_mint_op(
        &admin_key,
        &v.group_id,
        &v.fence_id,
        &[],
        &"0c".repeat(32),
        &protocol::sha256_hex_str(b"p1-token"),
        "p1",
        &[admin_id],
        &["runs.exec".to_owned()],
        false,
        None,
    )
    .unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&mint).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "valid mint rejected: {r}"
    );
    assert_eq!(r["accepted"]["ops"], 1, "valid mint not accepted: {r}");
    assert_eq!(view(&node).await.snapshot.tokens.len(), 1);
    assert_eq!(
        read_json(&ledger_json_path(&data))["ops"]
            .as_array()
            .unwrap()
            .len(),
        1,
        "P1: pending ops leaked into ledger.json"
    );
    assert_eq!(
        read_json(&node_json_path(&data))["pending_ops"]
            .as_array()
            .unwrap()
            .len(),
        64,
        "P1: pending buffer not preserved across another merge"
    );
}

/// Regression for P1-pending: buffered operations are re-evaluated on every merge, so a member op
/// that arrived before its parent applies on the later merge that delivers the parent.
#[tokio::test]
async fn p1_buffered_pending_op_applies_when_parent_arrives() {
    let admin_key = device_key(0x86);
    let (node, data) = make_single_dir("p1-resolve", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xaa)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let code = "e".repeat(32);
    let invite = fencebuild::build_invite_op(
        &admin_key,
        &v.group_id,
        &v.fence_id,
        &[],
        &code,
        NOW + 600_000,
        None,
    )
    .unwrap();
    let revoke = fencebuild::build_invite_revoke_op(
        &admin_key,
        &v.group_id,
        &v.fence_id,
        std::slice::from_ref(&invite.id),
        &invite.id,
    )
    .unwrap();

    // The revoke arrives first: it waits in the member pending buffer for its invite parent.
    let r = push(&node, vec![], vec![serde_json::to_value(&revoke).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "pending revoke rejected: {r}"
    );
    assert_eq!(
        r["accepted"]["ops"], 0,
        "revoke applied without parent: {r}"
    );
    assert_eq!(
        r["missing_parents"],
        json!([revoke.id.clone()]),
        "missing_parents: {r}"
    );
    assert_eq!(
        read_json(&node_json_path(&data))["pending_ops"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    // Delivering the invite parent resolves both operations in one merge.
    let r = push(&node, vec![], vec![serde_json::to_value(&invite).unwrap()]).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "invite rejected: {r}"
    );
    assert_eq!(
        r["accepted"]["ops"], 2,
        "invite + buffered revoke not both applied: {r}"
    );
    let v1 = view(&node).await;
    assert!(
        v1.invites.get(&invite.id).is_some_and(|view| view.revoked),
        "invite not revoked after parent arrived: {:?}",
        v1.invites
    );
    assert_eq!(
        read_json(&node_json_path(&data))["pending_ops"]
            .as_array()
            .unwrap()
            .len(),
        0,
        "pending buffer not cleared after resolution"
    );
    assert_eq!(
        read_json(&ledger_json_path(&data))["ops"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

/// Regression for B1-cap: once the live operation set reaches `MAX_LIVE_OPS` (chosen below the
/// core's `MAX_FENCE_OPS` with headroom), further operations are refused `cap_exceeded` ("compact
/// first") instead of admitting a live set that no admin fence can carry. At the threshold an
/// admin can still compact and then run further admin fences.
#[tokio::test]
async fn b1_cap_refuses_ops_at_threshold_and_compact_works() {
    let admin_key = device_key(0x36);
    let node = make_single("b1-cap", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa3)), None)
        .await
        .expect("create");
    let v0 = view(&node).await;
    let limit = super::node::MAX_LIVE_OPS;
    assert!(
        limit < crate::group::fence::MAX_FENCE_OPS,
        "live-op threshold must leave fence headroom"
    );

    let mut ops: Vec<Value> = Vec::new();
    for i in 0..limit {
        let op = fencebuild::build_rename_op(
            &admin_key,
            &v0.group_id,
            &v0.fence_id,
            &[],
            &format!("N{i}"),
        )
        .unwrap();
        ops.push(serde_json::to_value(&op).unwrap());
    }
    let r = push(&node, vec![], ops).await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "operations up to the threshold were rejected: {r}"
    );
    assert_eq!(
        r["accepted"]["ops"].as_u64().unwrap() as usize,
        limit,
        "accepted count: {r}"
    );
    assert!(
        view(&node).await.snapshot.name.starts_with('N'),
        "rename chain did not apply"
    );

    // Over-threshold operations are refused clearly, both from a peer push and locally.
    let over =
        fencebuild::build_rename_op(&admin_key, &v0.group_id, &v0.fence_id, &[], "Over").unwrap();
    let r = push(&node, vec![], vec![serde_json::to_value(&over).unwrap()]).await;
    let rejected = r["rejected"].as_array().unwrap();
    assert_eq!(rejected.len(), 1, "over-threshold push not refused: {r}");
    assert_eq!(
        rejected[0]["code"], "cap_exceeded",
        "unexpected over-threshold refusal: {r}"
    );
    assert_eq!(r["accepted"]["ops"], 0, "over-threshold op accepted: {r}");
    let local = node.rename("OverLocal").await.unwrap_err();
    assert_eq!(local.code, "cap_exceeded", "local refusal: {local:?}");
    assert!(
        local.message.contains("compact"),
        "refusal must name compact: {local:?}"
    );

    // Compacting at the threshold still builds a valid fence (all live ops fit under the core cap).
    let compacted = node.compact().await.expect("compact at threshold");
    assert_eq!(
        compacted["applied"], true,
        "compact at threshold: {compacted}"
    );
    let v1 = view(&node).await;
    assert_eq!(
        Some(v1.fence_id.as_str()),
        compacted["proposal_id"].as_str(),
        "compact fence is not canonical: {compacted}"
    );
    assert!(
        v1.applied_ops.is_empty(),
        "compact left live operations: {:?}",
        v1.applied_ops
    );
    assert!(
        v1.snapshot.name.starts_with('N'),
        "compact dropped the live rename: {:?}",
        v1.snapshot.name
    );

    // An admin fence works again after compacting.
    node.rename("AfterCompact")
        .await
        .expect("rename after compact");
    assert_eq!(view(&node).await.snapshot.name, "AfterCompact");
}

/// Regression for B1-cap (legacy/oversize ledger): if a stored ledger already carries more live
/// operations than the core accepts in one fence (`MAX_FENCE_OPS`), the builder folds a bounded
/// parent-closed subset instead of failing every admin fence; compact succeeds and the next admin
/// fence applies normally.
#[tokio::test]
async fn b1_cap_compacts_legacy_oversize_live_set() {
    let admin_key = device_key(0x37);
    let (node, data) = make_single_dir("b1-cap-legacy", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xa4)), None)
        .await
        .expect("create");
    let v0 = view(&node).await;

    // Bypass admission to model a ledger written before the live-op cap: 270 live renames.
    let store = crate::group::fence::HostlessStore::new(&data);
    let mut ledger = store.load().expect("load ledger").expect("ledger exists");
    for i in 0..270u64 {
        let op = fencebuild::build_rename_op(
            &admin_key,
            &v0.group_id,
            &v0.fence_id,
            &[],
            &format!("L{i}"),
        )
        .unwrap();
        ledger.insert_op(op).expect("seed live rename");
    }
    assert_eq!(
        ledger.live(NOW).expect("seeded live").applied_ops.len(),
        270
    );
    store.save(&ledger).expect("save seeded ledger");
    drop(node);

    let node = Arc::new(
        HostlessNode::new_with_clock(&data, admin_key.clone(), Arc::new(NoPeer), 0, clock())
            .expect("reopen oversized ledger"),
    );
    let compacted = node.compact().await.expect("compact oversized live set");
    assert_eq!(compacted["applied"], true, "compact fallback: {compacted}");
    let v1 = view(&node).await;
    assert!(
        v1.applied_ops.is_empty(),
        "compact fallback left live ops: {:?}",
        v1.applied_ops
    );
    assert!(
        v1.snapshot.name.starts_with('L'),
        "compact fallback lost the folded renames: {:?}",
        v1.snapshot.name
    );
    let ledger_doc = read_json(&ledger_json_path(&data));
    let compact_fence = ledger_doc["fences"]
        .as_array()
        .unwrap()
        .iter()
        .find(|fence| fence["id"].as_str() == Some(v1.fence_id.as_str()))
        .expect("compact fence in ledger");
    let fence_ops = compact_fence["ops"].as_array().unwrap().len();
    assert!(
        fence_ops <= crate::group::fence::MAX_FENCE_OPS,
        "oversize compact fence has {fence_ops} ops"
    );

    node.rename("AfterLegacyCompact")
        .await
        .expect("admin fence after legacy compact");
    assert_eq!(view(&node).await.snapshot.name, "AfterLegacyCompact");
}

// ── T1b fix regression: token mint to a freshly joined member (causal parent) ───────────────

/// Regression for the real-process e2e fleet-token flake: a token minted for a member who joined
/// in the current fence context used to carry no causal parents, so when the mint's random record
/// id sorted before the member's `member_add`, the reducer saw the scoped device as absent and
/// refused the mint `token_scope_not_member` (mapped to `invalid_token`). `mint_token` now cites
/// every scoped device's live `member_add`, so the mint folds after the join(s).
#[tokio::test]
async fn mint_to_freshly_joined_member_cites_member_add_parents() {
    let admin_key = device_key(0x8a);
    let admin_id = fencebuild::device_id_of(&admin_key);
    let first_key = device_key(0x8b);
    let first_id = fencebuild::device_id_of(&first_key);
    let second_key = device_key(0x8c);
    let second_id = fencebuild::device_id_of(&second_key);
    let (node, data) = make_single_dir("mint-fresh-members", admin_key.clone());
    node.create("Alpha", &fencebuild::device_id_of(&device_key(0xb1)), None)
        .await
        .expect("create");
    let v = view(&node).await;
    let (first_invite, first_add) = invite_and_add_ops(
        &admin_key,
        &v.group_id,
        &v.fence_id,
        &first_key,
        &"1".repeat(32),
    );
    let (second_invite, second_add) = invite_and_add_ops(
        &admin_key,
        &v.group_id,
        &v.fence_id,
        &second_key,
        &"2".repeat(32),
    );
    let r = push(
        &node,
        vec![],
        vec![
            serde_json::to_value(&first_invite).unwrap(),
            serde_json::to_value(&second_invite).unwrap(),
            serde_json::to_value(&first_add).unwrap(),
            serde_json::to_value(&second_add).unwrap(),
        ],
    )
    .await;
    assert!(
        r["rejected"].as_array().unwrap().is_empty(),
        "joins rejected: {r}"
    );
    let joined = view(&node).await;
    assert!(joined.snapshot.members.contains(&first_id));
    assert!(joined.snapshot.members.contains(&second_id));

    // Both freshly joined devices are scoped: the mint must cite both member_add ops.
    let minted = node
        .mint_token(&json!({
            "name": "fresh-pair",
            "device_ids": [first_id.clone(), second_id.clone()],
            "tools": ["runs.exec"],
        }))
        .await
        .expect("mint to freshly joined members");
    let token_id = minted["token_record"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    assert_eq!(view(&node).await.snapshot.tokens.len(), 1);
    let ledger_doc = read_json(&ledger_json_path(&data));
    let mint_op = ledger_doc["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| {
            op["payload"]["kind"].as_str() == Some("token_mint")
                && op["payload"]["token_id"].as_str() == Some(token_id.as_str())
        })
        .expect("token_mint op in ledger");
    let parents: Vec<&str> = mint_op["parents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        parents.contains(&first_add.id.as_str()),
        "mint missing first member_add parent: {mint_op}"
    );
    assert!(
        parents.contains(&second_add.id.as_str()),
        "mint missing second member_add parent: {mint_op}"
    );
    assert_eq!(parents.len(), 2, "unexpected extra mint parents: {mint_op}");

    // A scope of only devices already in the fence snapshot (the creator) cites no parent.
    let snapshot_minted = node
        .mint_token(&json!({
            "name": "creator-only",
            "device_ids": [admin_id],
            "tools": ["runs.exec"],
        }))
        .await
        .expect("mint to snapshot member");
    let snapshot_token_id = snapshot_minted["token_record"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    let ledger_doc = read_json(&ledger_json_path(&data));
    let mint_op = ledger_doc["ops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|op| {
            op["payload"]["kind"].as_str() == Some("token_mint")
                && op["payload"]["token_id"].as_str() == Some(snapshot_token_id.as_str())
        })
        .expect("creator token_mint op in ledger");
    assert_eq!(
        mint_op["parents"].as_array().unwrap().len(),
        0,
        "snapshot-only mint should have no parents: {mint_op}"
    );
}

/// Regression for the same reorder hazard at the fence fold level: a `token_mint` scoped to a
/// freshly joined member is applied by the core (and survives a compact fence carrying both ops)
/// regardless of record-id order only when the mint cites the member's `member_add`. Because the
/// group id is random per genesis, the test searches member keys for an add id in the upper half
/// and then token ids so that both the parentless and the parented mint id sort before the add id;
/// it then shows the parentless mint is refused `token_scope_not_member` while the parented mint
/// applies and the compact fence validates in strict fold order.
#[test]
fn mint_scoped_to_fresh_member_is_order_independent() {
    let admin_key = device_key(0x8d);
    let anchor = fencebuild::device_id_of(&device_key(0xb2));
    let (genesis, _) = fencebuild::build_genesis(&admin_key, "Alpha", &anchor, NOW).unwrap();
    let group_id = genesis.group_id.clone();
    let tools = vec!["runs.exec".to_owned()];
    let mut chosen = None;
    for seed in 1u8..=250 {
        if seed == 0x8d || seed == 0xb2 {
            continue;
        }
        let member_key = device_key(seed);
        let member_id = fencebuild::device_id_of(&member_key);
        let (invite, add) = invite_and_add_ops(
            &admin_key,
            &group_id,
            &genesis.id,
            &member_key,
            &"3".repeat(32),
        );
        // Keep only add ids in the upper half, so each mint has probability at least 1/2 of
        // sorting before it and a 4096-try miss is negligible.
        if add.id.as_bytes()[0] < b'8' {
            continue;
        }
        for i in 1u64..=4096 {
            let token_id = format!("{i:064x}");
            let token_hash = protocol::sha256_hex_str(format!("mint-order-{i}").as_bytes());
            let parentless = fencebuild::build_token_mint_op(
                &admin_key,
                &group_id,
                &genesis.id,
                &[],
                &token_id,
                &token_hash,
                "order-test",
                std::slice::from_ref(&member_id),
                &tools,
                false,
                None,
            )
            .unwrap();
            let parented = fencebuild::build_token_mint_op(
                &admin_key,
                &group_id,
                &genesis.id,
                std::slice::from_ref(&add.id),
                &token_id,
                &token_hash,
                "order-test",
                std::slice::from_ref(&member_id),
                &tools,
                false,
                None,
            )
            .unwrap();
            if parentless.id < add.id && parented.id < add.id {
                chosen = Some((invite, add, token_id, token_hash, parentless, parented));
                break;
            }
        }
        if chosen.is_some() {
            break;
        }
    }
    let (invite, add, token_id, token_hash, parentless, parented) =
        chosen.expect("no adversarial token id found");
    assert!(
        parentless.id < add.id,
        "setup: parentless mint must sort before member_add"
    );
    assert!(
        parented.id < add.id,
        "setup: parented mint must sort before member_add"
    );

    // Without the causal parent the reducer applies record-id order and sees the scoped device
    // before its join: the mint is rejected `token_scope_not_member`.
    let folded = fold_operations(
        &genesis.snapshot,
        &[invite.clone(), add.clone(), parentless.clone()],
        NOW,
        None,
    )
    .expect("fold parentless mint");
    assert_eq!(
        folded.rejected.get(&parentless.id).map(String::as_str),
        Some("token_scope_not_member"),
        "parentless mint unexpectedly resolved: rejected={:?} applied={:?}",
        folded.rejected,
        folded.applied
    );
    assert!(
        folded.tokens.is_empty(),
        "parentless mint created a token: {:?}",
        folded.tokens
    );

    // With the `member_add` parent the mint folds after the join regardless of its record id.
    let folded = fold_operations(
        &genesis.snapshot,
        &[invite.clone(), add.clone(), parented.clone()],
        NOW,
        None,
    )
    .expect("fold parented mint");
    assert!(
        folded.rejected.is_empty(),
        "parented mint rejected: {:?}",
        folded.rejected
    );
    assert!(
        folded.applied.contains(&parented.id),
        "parented mint not applied: {:?}",
        folded.applied
    );
    assert!(
        folded
            .tokens
            .iter()
            .any(|token| token.id == token_id && token.token_hash == token_hash),
        "parented mint did not create the scoped token: {:?}",
        folded.tokens
    );

    // A compact fence carrying the same operations validates in strict fold order and keeps the
    // token; the parented mint folds after the join even though its id sorts first.
    let mut ledger = Ledger::new(genesis).unwrap();
    ledger.insert_op(invite).unwrap();
    ledger.insert_op(add).unwrap();
    ledger.insert_op(parented).unwrap();
    let mut fence = fencebuild::build_fence_proposal(
        &ledger,
        &admin_key,
        NOW,
        &fencebuild::FenceChange::Compact,
    )
    .expect("compact fence over joined member token");
    fencebuild::sign_fence_admin(&mut fence, &admin_key).unwrap();
    ledger.insert_fence(fence.clone()).unwrap();
    let resolved = ledger.resolve().expect("resolve compact fence");
    assert_eq!(
        resolved.head.id, fence.id,
        "compact fence was not applied: {:?}",
        resolved.head.reason
    );
    assert!(
        resolved
            .head
            .snapshot
            .tokens
            .iter()
            .any(|token| token.id == token_id),
        "compact fence dropped the fresh member's token: {:?}",
        resolved.head.snapshot.tokens
    );
}

// ── P1-3 regression: recovery export/import around an operation-carrying head ──────────────

/// Create a hostless admin node whose canonical head carries operations: mint a token, revoke it
/// and fold the revocation into an epoch-bump admin fence. The resulting head fence has non-empty
/// `ops` and the snapshot keeps the revocation tombstone, so a chain proof without the stored
/// operations cannot re-validate it.
async fn ops_head_node(
    tag: &str,
    admin_key: SigningKey,
    anchor_key: &SigningKey,
) -> (Arc<HostlessNode>, PathBuf, CanonicalView) {
    let admin_id = fencebuild::device_id_of(&admin_key);
    let anchor_id = fencebuild::device_id_of(anchor_key);
    let (node, data) = make_single_dir(tag, admin_key);
    node.create("Alpha", &anchor_id, None)
        .await
        .expect("create");
    let minted = node
        .mint_token(&json!({
            "name": "ops-head-token",
            "device_ids": [admin_id.clone()],
            "tools": ["runs.exec"],
        }))
        .await
        .expect("mint ops-head token");
    let token_id = minted["token_record"]["id"]
        .as_str()
        .expect("token id")
        .to_owned();
    node.revoke_token(&token_id)
        .await
        .expect("revoke ops-head token");
    node.epoch_bump().await.expect("epoch bump");
    let v = view(&node).await;
    assert_eq!(v.snapshot.admins, vec![admin_id]);
    assert!(
        v.snapshot.tokens.is_empty(),
        "epoch bump left live tokens: {v:?}"
    );
    assert_eq!(
        v.snapshot.revocations.len(),
        1,
        "epoch bump lost the revocation tombstone: {v:?}"
    );
    (node, data, v)
}

/// Build a valid recovery fence that extends the op-bearing `v` head, bumps the epoch, keeps the
/// tombstone and adds `added_members` (whose acceptances the caller attaches).
fn recovery_after_ops_head(
    v: &CanonicalView,
    anchor_key: &SigningKey,
    added_members: &[String],
) -> FenceRecord {
    let mut snapshot = v.snapshot.clone();
    snapshot.epoch += 1;
    snapshot.tokens.clear();
    for member in added_members {
        if !snapshot.members.contains(member) {
            snapshot.members.push(member.clone());
        }
    }
    snapshot.members.sort();
    snapshot.members.dedup();
    recovery_fence(
        &v.group_id,
        &v.fence_id,
        anchor_key,
        snapshot,
        v.generation + 1,
    )
}

/// Canonical-head proof from the admin's persisted ledger (the `anchor-head --proof-out` source).
fn proof_for_ops_head(
    data: &std::path::Path,
    fence_id: &str,
) -> migration_anchor::CanonicalHeadProof {
    let (head, proof) = migration_anchor::canonical_head_proof_from_ledger(data, Some(fence_id))
        .expect("canonical head proof from admin data");
    assert_eq!(head.id, fence_id);
    assert!(
        !proof.ops.is_empty(),
        "ops-bearing canonical-head proof lost its operations"
    );
    proof
}

/// Regression (P1-3, page export): after a `token_revoke` + epoch-bump head, the page
/// `recovery_export` blob must carry the stored operations so it is a complete canonical-head
/// proof usable as `--prev-fence`. Before the fix the blob resolved to genesis
/// (`prev_fence_invalid`).
#[tokio::test]
async fn p1_recovery_export_blob_serves_as_prev_fence_after_ops_head() {
    let anchor_key = device_key(0xad);
    let admin_key = device_key(0x7c);
    let (admin, data, v) = ops_head_node("p1-page-prev-fence", admin_key, &anchor_key).await;
    assert!(
        !v.snapshot.revocations.is_empty(),
        "setup: head snapshot must keep the tombstone"
    );
    let export = admin.recovery_export().await.expect("recovery export");
    let blob = export["blob"].as_str().expect("export blob").to_owned();
    let envelope = protocol::decode_blob(&blob).expect("decode export blob");
    let ops = envelope["ops"]
        .as_array()
        .expect("page recovery export carries ops");
    assert!(
        ops.iter()
            .any(|op| op["payload"]["kind"].as_str() == Some("token_revoke")),
        "page recovery export lost the revoke operation: {envelope}"
    );
    assert_eq!(
        export["head"]["fence_id"].as_str(),
        Some(v.fence_id.as_str())
    );
    // The operator saves the page blob and passes it as `anchor-prepare ... --prev-fence`; the
    // anchor tool reads it as a canonical-head proof and resolves it to the declared op head.
    let blob_path = data.join("recovery-head-ops.blob");
    std::fs::write(&blob_path, format!("{blob}\n")).expect("write page blob");
    let proof = migration_anchor::read_head_proof(&blob_path)
        .expect("page recovery blob parses as a head proof");
    assert_eq!(proof.head.id, v.fence_id);
    assert!(
        !proof.ops.is_empty(),
        "page recovery proof carries no operations for the op head"
    );
    let context = migration_anchor::resolve_prev_context(&proof.head, Some(&proof), None)
        .expect("page recovery blob resolves as --prev-fence proof");
    assert_eq!(context.head.id, v.fence_id);
    assert_eq!(context.head.snapshot, v.snapshot);
    assert!(
        !context.proof.ops.is_empty(),
        "resolved --prev-fence context lost the proof operations"
    );
}

/// Regression (P1-3, fresh device): a fresh/wiped device importing the anchor's recovery wrapper
/// (or its page `{blob}` form) after an ops-bearing head must rebuild the chain from the wrapper's
/// `ops` and apply the recovery. Before the fix both raw and blob imports failed `stale_prev_fence`
/// because the wrapper operations were ignored.
#[tokio::test]
async fn p1_fresh_recovery_wrapper_and_blob_after_ops_head_apply() {
    let anchor_key = device_key(0xab);
    let admin_key = device_key(0x77);
    let first_key = device_key(0x78);
    let second_key = device_key(0x79);
    let first_id = fencebuild::device_id_of(&first_key);
    let second_id = fencebuild::device_id_of(&second_key);
    let (_admin, data, v) = ops_head_node("p1-fresh-ops-wrapper", admin_key, &anchor_key).await;
    let proof = proof_for_ops_head(&data, &v.fence_id);
    let mut recovery =
        recovery_after_ops_head(&v, &anchor_key, &[first_id.clone(), second_id.clone()]);
    fencebuild::sign_fence_member_acceptance(&mut recovery, &first_key)
        .expect("first fresh member acceptance");
    fencebuild::sign_fence_member_acceptance(&mut recovery, &second_key)
        .expect("second fresh member acceptance");
    let wrapper =
        migration_anchor::recovery_import_wrapper(&recovery, &proof).expect("recovery wrapper");
    assert!(
        !wrapper["ops"].as_array().expect("wrapper ops").is_empty(),
        "recovery wrapper carries no operations: {wrapper}"
    );
    assert_eq!(wrapper["fence"]["id"].as_str(), Some(recovery.id.as_str()));

    // (1) Raw wrapper JSON, as `anchor-verify --import-out` writes it.
    let (fresh_raw, _raw_data) = make_single_dir("p1-fresh-ops-raw", first_key);
    let imported = fresh_raw
        .recovery_import(&wrapper)
        .await
        .expect("fresh raw wrapper import");
    assert_eq!(
        imported["applied"], true,
        "raw wrapper import not applied: {imported}"
    );
    assert_eq!(imported["state"], "applied", "unexpected state: {imported}");
    let raw_view = view(&fresh_raw).await;
    assert_eq!(raw_view.fence_id, recovery.id);
    assert_eq!(raw_view.snapshot.epoch, v.snapshot.epoch + 1);
    assert_eq!(
        raw_view.snapshot.revocations, v.snapshot.revocations,
        "fresh import lost the head tombstone"
    );
    assert!(raw_view.snapshot.members.contains(&first_id));
    assert!(raw_view.snapshot.members.contains(&second_id));

    // (2) The same wrapper through the page's `{blob}` request body.
    let (fresh_blob, _blob_data) = make_single_dir("p1-fresh-ops-blob", second_key);
    let imported = fresh_blob
        .recovery_import(&json!({ "blob": protocol::encode_blob(&wrapper) }))
        .await
        .expect("fresh blob wrapper import");
    assert_eq!(
        imported["applied"], true,
        "blob wrapper import not applied: {imported}"
    );
    assert_eq!(imported["state"], "applied", "unexpected state: {imported}");
    assert_eq!(view(&fresh_blob).await.fence_id, recovery.id);
}

/// Regression (P1-3, pending acceptance path): a fresh device importing an op-carrying wrapper
/// that still needs its own acceptance must keep the wrapper `ops` in the stored pending proof,
/// survive a reopen, and rebuild the ops-bearing base chain in `recovery_accept` before
/// re-importing. Before the fix the pending accept could not resolve `prev_fence`.
#[tokio::test]
async fn p1_recovery_pending_acceptance_preserves_ops_after_ops_head() {
    let anchor_key = device_key(0xac);
    let admin_key = device_key(0x7a);
    let fresh_key = device_key(0x7b);
    let fresh_id = fencebuild::device_id_of(&fresh_key);
    let (_admin, data, v) = ops_head_node("p1-pending-ops", admin_key, &anchor_key).await;
    let proof = proof_for_ops_head(&data, &v.fence_id);
    // No fresh member acceptance yet: the fresh device must accept before the recovery can apply.
    let recovery = recovery_after_ops_head(&v, &anchor_key, std::slice::from_ref(&fresh_id));
    let wrapper =
        migration_anchor::recovery_import_wrapper(&recovery, &proof).expect("recovery wrapper");
    assert!(
        !wrapper["ops"].as_array().expect("wrapper ops").is_empty(),
        "recovery wrapper carries no operations: {wrapper}"
    );
    // Plain fresh data dir (no pre-created hostless namespace): the pending save itself must leave
    // an owner-only namespace so the restart below works.
    let fresh_data = data_dir("p1-pending-ops-fresh");
    let fresh = Arc::new(
        HostlessNode::new_with_clock(&fresh_data, fresh_key.clone(), Arc::new(NoPeer), 0, clock())
            .expect("open fresh node"),
    );
    let imported = fresh
        .recovery_import(&json!({ "blob": protocol::encode_blob(&wrapper) }))
        .await
        .expect("fresh pending import");
    assert_eq!(
        imported["applied"], false,
        "pending import unexpectedly applied: {imported}"
    );
    assert_eq!(
        imported["state"], "awaiting_acceptance",
        "unexpected pending state: {imported}"
    );
    let fence_id = imported["fence_id"].as_str().expect("fence id").to_owned();
    assert_eq!(fence_id, recovery.id);
    assert!(
        imported["needs_acceptance_from"]
            .as_array()
            .expect("needs")
            .iter()
            .any(|row| row["id"].as_str() == Some(fresh_id.as_str())),
        "fresh device is not asked to accept: {imported}"
    );

    // The pending proof keeps the wrapper operations, and they survive a node restart.
    let doc = read_json(&node_json_path(&fresh_data));
    let pending_ops = doc["pending_recovery"]["ops"]
        .as_array()
        .expect("pending recovery ops in node.json");
    assert!(
        !pending_ops.is_empty(),
        "pending recovery lost the wrapper operations: {doc}"
    );
    drop(fresh);
    let fresh = Arc::new(
        HostlessNode::new_with_clock(&fresh_data, fresh_key, Arc::new(NoPeer), 0, clock())
            .expect("reopen fresh node"),
    );
    let accepted = fresh
        .recovery_accept(&fence_id)
        .await
        .expect("fresh device accepts pending ops-head recovery");
    assert_eq!(accepted["accepted"], true, "unexpected accept: {accepted}");
    assert_eq!(
        accepted["applied"], true,
        "accepted recovery not applied: {accepted}"
    );
    let fv = view(&fresh).await;
    assert_eq!(fv.fence_id, fence_id, "recovery fence not canonical");
    assert_eq!(fv.snapshot.epoch, v.snapshot.epoch + 1);
    assert_eq!(
        fv.snapshot.revocations, v.snapshot.revocations,
        "accepted recovery lost the head tombstone"
    );
    assert!(fv.snapshot.members.contains(&fresh_id));
}

/// A policy/epoch fence advances `token_epoch` and drops every live fleet token (and QR invite
/// token). The response must say so, both while the proposal is pending and once it is applied.
#[test]
fn policy_and_epoch_fence_responses_warn_that_fleet_tokens_are_revoked() {
    let pending = tokens_revoked_notice(json!({
        "applied": false,
        "proposal": {
            "proposal_id": "p1",
            "kind": "policy",
            "state": "pending_signatures",
            "token_epoch": 3,
        }
    }));
    assert_eq!(pending["tokens_revoked"], false, "{pending}");
    assert_eq!(pending["revokes_fleet_tokens"], true, "{pending}");
    assert_eq!(pending["token_epoch"], 3, "{pending}");
    let warning = pending["warning"].as_str().unwrap_or_default();
    assert!(
        warning.contains("re-issue an invite/QR or reconnect DSH"),
        "pending warning names the re-onboarding step: {warning}"
    );

    let applied = tokens_revoked_notice(json!({
        "applied": true,
        "proposal": {
            "proposal_id": "p1",
            "kind": "policy",
            "state": "applied",
            "token_epoch": 3,
        }
    }));
    assert_eq!(applied["tokens_revoked"], true, "{applied}");
    assert_eq!(applied["state"], "applied", "{applied}");
    assert_eq!(applied["token_epoch"], 3, "{applied}");
    assert_eq!(
        applied["warning"], pending["warning"],
        "the same re-onboarding warning survives the applied transition"
    );
}
