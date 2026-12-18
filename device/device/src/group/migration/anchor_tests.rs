//! Anchor recovery tests for slice-5 P1-1, P1-3, P2-4, P2-9 and P2-10.
//!
//! Every fixture is synthetic and local: deterministic test keys, temporary data directories and
//! an in-process hostless node with no peers. The module is separate from `tests.rs` so the
//! migration suite can grow without touching the shared migration test file; only the minimal
//! fixtures needed by the anchor flow are duplicated here.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};

use crate::group::fence::{
    build_genesis, FenceRecord, GroupPolicy, HostlessStore, Ledger, TokenRecord,
};
use crate::group::hostless::{fencebuild, HostlessError, HostlessFuture, HostlessNode, Transport};
use crate::test_support::TempDir;

use super::super::anchor;
use super::super::error::{MigrationError, Result};
use super::super::util;

const NOW: u64 = 1_800_000_000_000;
const AS_OF: u64 = NOW + 5_000;
const NONCE: &str = "abababababababababababababababababababababababababababababababab";

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn id_of(key: &SigningKey) -> String {
    util::key_id(key)
}

fn sorted_ids(keys: &[&SigningKey]) -> Vec<String> {
    let mut ids: Vec<String> = keys.iter().map(|key| id_of(key)).collect();
    ids.sort();
    ids
}

fn write_private(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture directory");
    }
    fs::write(path, bytes).expect("fixture file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).expect("chmod 0600");
    }
}

fn write_seed(path: &Path, key: &SigningKey) {
    write_private(
        path,
        format!("{}\n", util::encode_hex(&key.to_bytes())).as_bytes(),
    );
}

fn write_json(path: &Path, value: &Value) {
    write_private(
        path,
        format!("{}\n", serde_json::to_string_pretty(value).expect("json")).as_bytes(),
    );
}

fn expect_err<T: std::fmt::Debug>(result: Result<T>, code: &str) -> MigrationError {
    match result {
        Ok(value) => panic!("expected refusal {code}, got Ok({value:?})"),
        Err(error) => {
            assert_eq!(error.code, code, "unexpected refusal: {error}");
            error
        }
    }
}

fn token_id(name: &str) -> String {
    util::sha256_hex(format!("anchor-test-token-id:{name}").as_bytes())
}

fn token_hash(name: &str) -> String {
    util::sha256_hex(format!("anchor-test-token-hash:{name}").as_bytes())
}

fn fleet_token(
    name: &str,
    device_ids: &[String],
    expires_at_ms: Option<u64>,
    epoch: u64,
) -> TokenRecord {
    TokenRecord {
        id: token_id(name),
        name: name.to_owned(),
        token_hash: token_hash(name),
        device_ids: device_ids.to_vec(),
        tools: vec!["state.get".to_owned()],
        allow_destructive: false,
        expires_at_ms,
        issuer: id_of(&key(0x21)),
        epoch,
    }
}

/// No peers: every mesh call is unreachable, which also makes the node's push a no-op.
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
                "no peer in the anchor test harness",
            ))
        })
    }
}

/// A small hostless group with deterministic keys and an offline anchor seed.
struct Fixture {
    dir: TempDir,
    hub: SigningKey,
    nine: SigningKey,
    eight: SigningKey,
    anchor: SigningKey,
    anchor_seed: PathBuf,
    genesis: FenceRecord,
}

impl Fixture {
    #[allow(clippy::too_many_arguments)]
    fn assemble(
        label: &str,
        hub: &SigningKey,
        nine: &SigningKey,
        eight: &SigningKey,
        anchor: &SigningKey,
        admin_keys: &[&SigningKey],
        member_keys: &[&SigningKey],
        tokens: Vec<TokenRecord>,
    ) -> Self {
        let dir = TempDir::new(label);
        let offline = dir.join("offline");
        fs::create_dir_all(&offline).expect("offline directory");
        let anchor_seed = offline.join(anchor::ANCHOR_SEED_FILE);
        write_seed(&anchor_seed, anchor);
        let genesis = build_genesis(
            admin_keys,
            "AnchorTest",
            &sorted_ids(member_keys),
            1,
            NOW,
            &id_of(anchor),
            GroupPolicy::default(),
            tokens,
            NONCE,
        )
        .expect("genesis");
        Self {
            dir,
            hub: hub.clone(),
            nine: nine.clone(),
            eight: eight.clone(),
            anchor: anchor.clone(),
            anchor_seed,
            genesis,
        }
    }

    /// Three admins (hub, nine, eight), one active fleet token scoped to all three, expired at
    /// NOW + 100 s.
    fn three_admins(label: &str) -> Self {
        let hub = key(0x21);
        let nine = key(0x22);
        let eight = key(0x23);
        let anchor = key(0x31);
        let members = sorted_ids(&[&hub, &nine, &eight]);
        let token = fleet_token("work-dsh-mcp", &members, Some(NOW + 100_000), 1);
        Self::assemble(
            label,
            &hub,
            &nine,
            &eight,
            &anchor,
            &[&hub, &nine, &eight],
            &[&hub, &nine, &eight],
            vec![token],
        )
    }

    /// Two admins (hub, nine) and three members (hub, nine, eight): eight is a plain existing
    /// member who can be promoted by a recovery without an admin acceptance.
    fn member_promotion(label: &str) -> Self {
        let hub = key(0x21);
        let nine = key(0x22);
        let eight = key(0x23);
        let anchor = key(0x31);
        Self::assemble(
            label,
            &hub,
            &nine,
            &eight,
            &anchor,
            &[&hub, &nine],
            &[&hub, &nine, &eight],
            Vec::new(),
        )
    }

    fn anchor_pub(&self) -> String {
        id_of(&self.anchor)
    }

    fn save_ledger(&self, ledger: &Ledger, label: &str) -> PathBuf {
        let data = self.dir.join(label);
        HostlessStore::new(&data).save(ledger).expect("save ledger");
        data
    }

    fn member_node(&self, data: &Path, clock_ms: u64) -> HostlessNode {
        HostlessNode::new_with_clock(
            data,
            self.hub.clone(),
            Arc::new(NoPeer),
            0,
            Arc::new(move || clock_ms),
        )
        .expect("open hostless node")
    }
}

fn open_fresh_node(dir: &Path, key: SigningKey, clock_ms: u64) -> HostlessNode {
    HostlessNode::new_with_clock(dir, key, Arc::new(NoPeer), 0, Arc::new(move || clock_ms))
        .expect("open fresh hostless node")
}

/// Commit a `token_revoke` op and then an epoch-bump admin fence carrying its tombstone.
fn commit_revoke_and_epoch_bump(
    fx: &Fixture,
    ledger: &mut Ledger,
    token_name: &str,
) -> FenceRecord {
    let head = ledger.resolve().expect("resolve genesis").head;
    let revoke = fencebuild::build_token_revoke_op(
        &fx.hub,
        &head.group_id,
        &head.id,
        &[],
        &token_id(token_name),
    )
    .expect("revoke op");
    ledger.insert_op(revoke).expect("insert revoke op");
    let mut fence = fencebuild::build_fence_proposal(
        ledger,
        &fx.hub,
        NOW + 1_000,
        &fencebuild::FenceChange::EpochBump,
    )
    .expect("epoch bump proposal");
    fencebuild::sign_fence_admin(&mut fence, &fx.hub).expect("hub sign");
    fencebuild::sign_fence_admin(&mut fence, &fx.nine).expect("nine sign");
    ledger
        .insert_fence(fence.clone())
        .expect("insert epoch bump");
    let resolved = ledger.resolve().expect("resolve epoch bump");
    assert_eq!(
        resolved.head.id, fence.id,
        "admin fence is the canonical head"
    );
    resolved.head
}

/// Commit an epoch-bump admin fence (no token operation).
fn commit_epoch_bump(fx: &Fixture, ledger: &mut Ledger) -> FenceRecord {
    let mut fence = fencebuild::build_fence_proposal(
        ledger,
        &fx.hub,
        NOW + 1_000,
        &fencebuild::FenceChange::EpochBump,
    )
    .expect("epoch bump proposal");
    fencebuild::sign_fence_admin(&mut fence, &fx.hub).expect("hub sign");
    fencebuild::sign_fence_admin(&mut fence, &fx.nine).expect("nine sign");
    ledger
        .insert_fence(fence.clone())
        .expect("insert epoch bump");
    let resolved = ledger.resolve().expect("resolve epoch bump");
    assert_eq!(
        resolved.head.id, fence.id,
        "admin fence is the canonical head"
    );
    resolved.head
}

fn recovery_spec(
    members: Vec<String>,
    admins: Vec<String>,
    epoch: u64,
    anchor_pubkey: String,
    as_of_ms: u64,
) -> anchor::RecoverySpec {
    anchor::RecoverySpec {
        members,
        admins,
        epoch,
        anchor_pubkey,
        as_of_ms,
    }
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// P1-1: recovery after a committed token revocation / epoch bump; R9 acceptance rules
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn recovery_after_token_revocation_carries_tombstone_and_core_accepts() {
    let fx = Fixture::three_admins("anchor-recovery-revoke");
    let mut ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let prev = commit_revoke_and_epoch_bump(&fx, &mut ledger, "work-dsh-mcp");
    assert_eq!(prev.snapshot.epoch, 2);
    assert!(
        prev.snapshot.tokens.is_empty(),
        "epoch bump clears live tokens"
    );
    let tombstone = prev.snapshot.revocations.clone();
    assert_eq!(tombstone.len(), 1, "tombstone is folded into the snapshot");
    assert_eq!(tombstone[0].token_id, token_id("work-dsh-mcp"));

    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let proof_path = fx.dir.join("canonical-head-proof.json");
    anchor::write_head_proof(&proof_path, &proof).expect("write canonical-head proof");
    let proof = anchor::read_head_proof(&proof_path).expect("read canonical-head proof");
    assert_eq!(proof.head.id, prev.id);
    assert!(
        !proof.ops.is_empty(),
        "the proof for a revocation head carries the revoke operation"
    );
    let data = fx.save_ledger(&ledger, "member-revoke");
    let spec = recovery_spec(
        prev.snapshot.members.clone(),
        prev.snapshot.admins.clone(),
        prev.snapshot.epoch + 1,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared = anchor::prepare_recovery(&prev, Some(&proof), &spec, None).expect("prepare");
    assert_eq!(
        prepared.report.retained_revocations, tombstone,
        "anchor-prepare carries the unexpired prior tombstone"
    );
    assert!(prepared
        .report
        .acceptance_spec
        .required_admin_acceptances
        .is_empty());
    assert!(prepared
        .report
        .acceptance_spec
        .required_member_acceptances
        .is_empty());
    assert!(prepared.report.ledger_validated);

    // The proposal round-trips through the file reader the CLI uses and signs against the
    // verified chain context.
    let proposal_path = fx.dir.join("recovery-proposal.json");
    write_json(
        &proposal_path,
        &serde_json::to_value(&prepared.proposal).expect("proposal json"),
    );
    let file =
        anchor::read_recovery_proposal_full(&proposal_path, None, None).expect("read proposal");
    assert_eq!(file.prev.id, prev.id);
    let context = anchor::resolve_prev_context(&file.prev, file.proof.as_ref(), Some(&data))
        .expect("resolve context");
    let (signed, report) =
        anchor::sign_recovery_with_context(&file.prev, &file.fence, &fx.anchor_seed, &context)
            .expect("sign recovery after revoke");
    assert!(report.ledger_validated);
    assert!(report.missing_admin_acceptances.is_empty());
    assert!(report.missing_member_acceptances.is_empty());
    assert_eq!(signed.snapshot.revocations, tombstone);

    // The state core accepts the recovery and keeps the tombstone: it becomes the canonical head.
    let candidate = fencebuild::inspect_candidate(&ledger, &signed, NOW + 2_000).expect("inspect");
    assert!(
        candidate.valid_body && candidate.ready,
        "core candidate: {candidate:?}"
    );
    let mut after = ledger.clone();
    after.insert_fence(signed.clone()).expect("insert recovery");
    let resolved = after.resolve().expect("resolve recovery");
    assert_eq!(resolved.head.id, signed.id);
    assert_eq!(resolved.snapshot.epoch, 3);
    assert_eq!(resolved.snapshot.revocations, tombstone);
    let verified = anchor::verify_recovery_with_context(&file.prev, &signed, &context)
        .expect("verify recovery after revoke");
    assert!(verified.ledger_validated);
    assert_eq!(verified.recovery_fence_id, signed.id);

    // The old empty-revocation shape is refused with a named recovery_invalid.
    let mut empty = prepared.proposal.fence.clone();
    empty.snapshot.revocations.clear();
    empty.id = empty.compute_id().expect("recompute id");
    let error = expect_err(
        anchor::sign_recovery_with_context(&prev, &empty, &fx.anchor_seed, &context),
        "recovery_invalid",
    );
    assert!(
        error.detail.contains("revocations"),
        "unexpected detail: {}",
        error.detail
    );

    // A recovery prepared after the tombstone expired prunes it, mirroring the core rule.
    let mut pruned_spec = spec.clone();
    pruned_spec.as_of_ms = NOW + 200_000;
    let pruned =
        anchor::prepare_recovery(&prev, Some(&proof), &pruned_spec, None).expect("prepare pruned");
    assert!(pruned.report.retained_revocations.is_empty());
    let (pruned_signed, _) = anchor::sign_recovery_with_context(
        &prev,
        &pruned.proposal.fence,
        &fx.anchor_seed,
        &context,
    )
    .expect("sign pruned");
    let mut after_pruned = ledger.clone();
    after_pruned
        .insert_fence(pruned_signed.clone())
        .expect("insert pruned");
    let resolved_pruned = after_pruned.resolve().expect("resolve pruned");
    assert_eq!(resolved_pruned.head.id, pruned_signed.id);
    assert!(resolved_pruned.snapshot.revocations.is_empty());
}

#[test]
fn recovery_after_epoch_bump_becomes_canonical_head() {
    let fx = Fixture::three_admins("anchor-recovery-epoch-bump");
    let mut ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let prev = commit_epoch_bump(&fx, &mut ledger);
    assert_eq!(prev.snapshot.epoch, 2);
    assert!(
        prev.snapshot.tokens.is_empty(),
        "epoch bump clears live tokens"
    );
    assert!(prev.snapshot.revocations.is_empty());

    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let data = fx.save_ledger(&ledger, "member-epoch-bump");
    let spec = recovery_spec(
        prev.snapshot.members.clone(),
        prev.snapshot.admins.clone(),
        3,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared = anchor::prepare_recovery(&prev, Some(&proof), &spec, None).expect("prepare");
    let context = anchor::resolve_prev_context(&prev, Some(&proof), Some(&data)).expect("context");
    let (signed, report) = anchor::sign_recovery_with_context(
        &prev,
        &prepared.proposal.fence,
        &fx.anchor_seed,
        &context,
    )
    .expect("sign recovery after epoch bump");
    assert_eq!(report.previous_epoch, 2);
    assert_eq!(report.new_epoch, 3);
    assert!(report.ledger_validated);

    let candidate = fencebuild::inspect_candidate(&ledger, &signed, NOW + 2_000).expect("inspect");
    assert!(candidate.valid_body && candidate.ready);
    let mut after = ledger.clone();
    after.insert_fence(signed.clone()).expect("insert recovery");
    let resolved = after.resolve().expect("resolve recovery");
    assert_eq!(resolved.head.id, signed.id);
    assert_eq!(resolved.head.generation, 2);
    assert_eq!(resolved.snapshot.epoch, 3);
}

#[test]
fn promoted_existing_member_needs_no_admin_acceptance() {
    let fx = Fixture::member_promotion("anchor-promote-member");
    let mut ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let prev = fx.genesis.clone();
    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let spec = recovery_spec(
        sorted_ids(&[&fx.hub, &fx.nine, &fx.eight]),
        sorted_ids(&[&fx.hub, &fx.nine, &fx.eight]),
        2,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared =
        anchor::prepare_recovery(&prev, Some(&proof), &spec, None).expect("prepare promotion");
    assert!(
        prepared
            .report
            .acceptance_spec
            .required_admin_acceptances
            .is_empty(),
        "promoting an existing member to admin needs no admin acceptance"
    );
    assert!(prepared
        .report
        .acceptance_spec
        .required_member_acceptances
        .is_empty());

    let context = anchor::resolve_prev_context(&prev, Some(&proof), None).expect("context");
    let (signed, report) = anchor::sign_recovery_with_context(
        &prev,
        &prepared.proposal.fence,
        &fx.anchor_seed,
        &context,
    )
    .expect("sign promotion without admin acceptance");
    assert!(report.accepted_admins.is_empty());
    assert!(report.accepted_members.is_empty());
    assert!(signed.admin_acceptances.is_empty());
    assert!(signed.member_acceptances.is_empty());

    ledger
        .insert_fence(signed.clone())
        .expect("insert promotion");
    let resolved = ledger.resolve().expect("resolve promotion");
    assert_eq!(resolved.head.id, signed.id);
    assert!(resolved.snapshot.admins.contains(&id_of(&fx.eight)));

    let report = anchor::validate_recovery(&prev, &signed, true).expect("public validation");
    assert!(report.accepted_admins.is_empty());
    assert!(!report.rotated);
}

#[test]
fn new_non_member_admin_without_acceptance_is_refused() {
    let fx = Fixture::member_promotion("anchor-new-admin");
    let ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let context = anchor::resolve_prev_context(&fx.genesis, Some(&proof), None).expect("context");
    let new_member = key(0x26);
    let new_admin = key(0x27);
    let members = sorted_ids(&[&fx.hub, &fx.nine, &fx.eight, &new_member, &new_admin]);
    let admins = sorted_ids(&[&fx.hub, &fx.nine, &new_admin]);
    let spec = recovery_spec(members, admins, 2, fx.anchor_pub(), AS_OF);
    let prepared = anchor::prepare_recovery(&fx.genesis, Some(&proof), &spec, None)
        .expect("prepare new admin");
    assert_eq!(
        prepared.report.acceptance_spec.required_admin_acceptances,
        vec![id_of(&new_admin)],
        "only a non-member added admin needs an admin acceptance"
    );
    let mut expected_members = vec![id_of(&new_member), id_of(&new_admin)];
    expected_members.sort();
    assert_eq!(
        prepared.report.acceptance_spec.required_member_acceptances,
        expected_members
    );

    // No acceptance at all: the missing admin acceptance is refused with `admin_acceptance`.
    let error = expect_err(
        anchor::sign_recovery_with_context(
            &fx.genesis,
            &prepared.proposal.fence,
            &fx.anchor_seed,
            &context,
        ),
        "admin_acceptance",
    );
    assert!(
        error.detail.contains(&id_of(&new_admin)),
        "unexpected detail: {}",
        error.detail
    );

    // Member acceptances but no admin acceptance: still `admin_acceptance`.
    let mut members_only = prepared.proposal.fence.clone();
    fencebuild::sign_fence_member_acceptance(&mut members_only, &new_member)
        .expect("new member acceptance");
    fencebuild::sign_fence_member_acceptance(&mut members_only, &new_admin)
        .expect("new admin member acceptance");
    let error = expect_err(
        anchor::sign_recovery_with_context(&fx.genesis, &members_only, &fx.anchor_seed, &context),
        "admin_acceptance",
    );
    assert!(error.detail.contains(&id_of(&new_admin)));

    // Admin acceptance but no member acceptance: the missing member acceptance is refused.
    let mut admin_only = prepared.proposal.fence.clone();
    fencebuild::sign_fence_admin_acceptance(&mut admin_only, &new_admin)
        .expect("new admin acceptance");
    let error = expect_err(
        anchor::sign_recovery_with_context(&fx.genesis, &admin_only, &fx.anchor_seed, &context),
        "missing_acceptance",
    );
    assert!(
        error.detail.contains(&id_of(&new_member)) || error.detail.contains(&id_of(&new_admin))
    );

    // Both acceptances: the recovery signs and becomes the canonical head.
    let mut complete = prepared.proposal.fence.clone();
    fencebuild::sign_fence_member_acceptance(&mut complete, &new_member).expect("member accept");
    fencebuild::sign_fence_member_acceptance(&mut complete, &new_admin).expect("member accept");
    fencebuild::sign_fence_admin_acceptance(&mut complete, &new_admin).expect("admin accept");
    let (signed, report) =
        anchor::sign_recovery_with_context(&fx.genesis, &complete, &fx.anchor_seed, &context)
            .expect("sign complete new admin recovery");
    assert_eq!(report.accepted_admins, vec![id_of(&new_admin)]);
    assert!(report.missing_admin_acceptances.is_empty());
    assert!(report.missing_member_acceptances.is_empty());
    let mut after = ledger;
    after
        .insert_fence(signed.clone())
        .expect("insert new admin recovery");
    assert_eq!(after.resolve().expect("resolve").head.id, signed.id);

    // Public validation of a hand-anchored fence without the admin acceptance names it.
    let mut anchored = prepared.proposal.fence.clone();
    let payload = anchored.signing_payload().expect("payload");
    anchored.anchor_sig = Some(util::sign_domain(
        &fx.anchor,
        util::DOMAIN_RECOVERY,
        &payload,
    ));
    let error = expect_err(
        anchor::validate_recovery(&fx.genesis, &anchored, true),
        "admin_acceptance",
    );
    assert!(error.detail.contains(&id_of(&new_admin)));
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// P1-1 / P2-9: a non-genesis prev is only trusted with a chain proof or a synced ledger
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn non_genesis_prev_without_chain_proof_or_ledger_is_refused() {
    let fx = Fixture::three_admins("anchor-prev-proof");
    let mut ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let prev = commit_epoch_bump(&fx, &mut ledger);
    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let data = fx.save_ledger(&ledger, "member-prev-proof");
    let spec = recovery_spec(
        prev.snapshot.members.clone(),
        prev.snapshot.admins.clone(),
        prev.snapshot.epoch + 1,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared = anchor::prepare_recovery(&prev, Some(&proof), &spec, None).expect("prepare");

    // A bare non-genesis head file is a display, not a chain proof.
    let bare_prev = fx.dir.join("canonical-head.json");
    anchor::write_fence(&bare_prev, &prev).expect("write bare head");
    expect_err(anchor::read_head_proof(&bare_prev), "prev_fence_unverified");

    // A proposal wrapper with only a bare prev_fence has no proof: resolve refuses it.
    let bare_proposal = fx.dir.join("bare-proposal.json");
    write_json(
        &bare_proposal,
        &json!({
            "format": anchor::RECOVERY_PROPOSAL_FORMAT,
            "version": anchor::RECOVERY_PROPOSAL_VERSION,
            "prev_fence": serde_json::to_value(&prev).expect("prev fence"),
            "fence": serde_json::to_value(&prepared.proposal.fence).expect("fence"),
        }),
    );
    let file = anchor::read_recovery_proposal_full(&bare_proposal, Some(&bare_prev), None)
        .expect("read bare proposal");
    assert!(file.proof.is_none(), "a bare head is not a chain proof");
    expect_err(
        anchor::resolve_prev_context(&file.prev, file.proof.as_ref(), None),
        "prev_fence_unverified",
    );
    expect_err(
        anchor::resolve_prev_context(&prev, None, None),
        "prev_fence_unverified",
    );
    expect_err(
        anchor::prepare_recovery(&prev, None, &spec, None),
        "prev_fence_unverified",
    );

    // `anchor-head --proof-out` is accepted as a proof source.
    let proof_path = fx.dir.join("canonical-head-proof.json");
    anchor::write_head_proof(&proof_path, &proof).expect("write proof");
    let loaded = anchor::read_head_proof(&proof_path).expect("read proof");
    assert_eq!(loaded.head.id, prev.id);
    let with_proof = anchor::read_recovery_proposal_full(&bare_proposal, Some(&proof_path), None)
        .expect("read proposal with proof");
    assert!(with_proof.proof.is_some());
    anchor::resolve_prev_context(&with_proof.prev, with_proof.proof.as_ref(), None)
        .expect("resolve with proof");

    // A valid proof for a different (losing) head is refused: the proof resolves to another head.
    let mut other_ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let other = {
        let mut fence = fencebuild::build_fence_proposal(
            &other_ledger,
            &fx.hub,
            NOW + 50_000,
            &fencebuild::FenceChange::EpochBump,
        )
        .expect("other epoch bump");
        fencebuild::sign_fence_admin(&mut fence, &fx.hub).expect("hub sign");
        fencebuild::sign_fence_admin(&mut fence, &fx.nine).expect("nine sign");
        other_ledger
            .insert_fence(fence.clone())
            .expect("insert other");
        assert_eq!(
            other_ledger.resolve().expect("resolve other").head.id,
            fence.id
        );
        fence
    };
    assert_ne!(other.id, prev.id, "the losing branch has a distinct id");
    expect_err(
        anchor::resolve_prev_context(&other, Some(&proof), None),
        "prev_fence_invalid",
    );
    expect_err(
        anchor::prepare_recovery(&other, Some(&proof), &spec, None),
        "prev_fence_invalid",
    );

    // A synced ledger whose canonical head is not the proposal's prev is refused too.
    expect_err(
        anchor::resolve_prev_context(&other, None, Some(&data)),
        "prev_fence_not_canonical",
    );
    let other_data = fx.save_ledger(&other_ledger, "member-other");
    expect_err(
        anchor::resolve_prev_context(&prev, Some(&proof), Some(&other_data)),
        "prev_fence_not_canonical",
    );
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// P1-3: prepare → sign → verify, proof wrapper/blob, and the node import paths
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[tokio::test]
async fn prepare_sign_verify_blob_and_node_import_roundtrip() {
    let fx = Fixture::three_admins("anchor-roundtrip");
    let mut ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let prev = commit_epoch_bump(&fx, &mut ledger);
    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let data = fx.save_ledger(&ledger, "member-roundtrip");
    let fresh_key = key(0x41);
    let fresh_id = id_of(&fresh_key);
    let mut members = prev.snapshot.members.clone();
    members.push(fresh_id.clone());
    members.sort();
    let spec = recovery_spec(
        members,
        prev.snapshot.admins.clone(),
        3,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared = anchor::prepare_recovery(&prev, Some(&proof), &spec, None).expect("prepare");
    assert_eq!(
        prepared.report.acceptance_spec.required_member_acceptances,
        vec![fresh_id.clone()]
    );
    assert!(prepared
        .report
        .acceptance_spec
        .required_admin_acceptances
        .is_empty());

    // Attach the new device's member acceptance to the prepared proposal and round-trip it
    // through the file reader the CLI uses.
    let mut proposal = prepared.proposal.clone();
    fencebuild::sign_fence_member_acceptance(&mut proposal.fence, &fresh_key)
        .expect("new member acceptance");
    let proposal_path = fx.dir.join("recovery-proposal.json");
    write_json(
        &proposal_path,
        &serde_json::to_value(&proposal).expect("proposal json"),
    );
    let file =
        anchor::read_recovery_proposal_full(&proposal_path, None, None).expect("read proposal");

    // The page's `recovery/export` blob is also a valid head proof source.
    let member_node = fx.member_node(&data, NOW + 2_000);
    let export = member_node
        .recovery_export()
        .await
        .expect("recovery export");
    let page_blob = export["blob"].as_str().expect("export blob").to_owned();
    let page_blob_path = fx.dir.join("recovery-head.blob");
    write_private(&page_blob_path, format!("{page_blob}\n").as_bytes());
    let page_proof = anchor::read_head_proof(&page_blob_path).expect("page blob as head proof");
    assert_eq!(page_proof.head.id, prev.id);
    anchor::resolve_prev_context(&page_proof.head, Some(&page_proof), None)
        .expect("page blob proof resolves");

    let context = anchor::resolve_prev_context(&file.prev, file.proof.as_ref(), Some(&data))
        .expect("resolve context");
    let (signed, report) =
        anchor::sign_recovery_with_context(&file.prev, &file.fence, &fx.anchor_seed, &context)
            .expect("sign prepared proposal");
    assert!(report.ledger_validated);
    assert_eq!(report.accepted_members, vec![fresh_id.clone()]);
    assert!(report.missing_admin_acceptances.is_empty());
    assert!(report.missing_member_acceptances.is_empty());

    // Raw signed fence JSON round-trips as the file anchor-sign writes.
    let signed_path = fx.dir.join("signed-recovery-fence.json");
    anchor::write_fence(&signed_path, &signed).expect("write signed fence");
    let read_back = anchor::read_fence(&signed_path, "signed recovery").expect("read signed fence");
    assert_eq!(read_back.id, signed.id);
    assert_eq!(read_back.anchor_sig, signed.anchor_sig);

    // anchor-verify checks the signed fence against the chain.
    let verified = anchor::verify_recovery_with_context(&file.prev, &signed, &context)
        .expect("verify signed recovery");
    assert!(verified.ledger_validated);
    assert_eq!(verified.recovery_fence_id, signed.id);
    assert_eq!(verified.accepted_members, vec![fresh_id.clone()]);

    // The proof wrapper and base64url blob the page accepts for a fresh/removed machine.
    let wrapper = anchor::recovery_import_wrapper(&signed, &context.proof).expect("wrapper");
    let blob = anchor::blob_encode_value(&wrapper).expect("blob");
    let decoded = anchor::blob_decode_value(&blob).expect("decode blob");
    assert_eq!(decoded, wrapper, "blob round-trips the wrapper");
    assert!(wrapper.get("fence").is_some());
    assert!(wrapper.get("genesis").is_some());
    assert!(wrapper.get("fences").is_some());

    // Existing-ledger member: raw signed fence JSON applies directly.
    let import_raw = member_node
        .recovery_import(&serde_json::to_value(&signed).expect("signed json"))
        .await
        .expect("raw signed fence import on existing ledger");
    assert_eq!(
        import_raw["applied"].as_bool(),
        Some(true),
        "unexpected: {import_raw}"
    );
    assert_eq!(
        import_raw["state"].as_str(),
        Some("applied"),
        "unexpected: {import_raw}"
    );
    assert_eq!(
        import_raw["joined"].as_bool(),
        Some(true),
        "unexpected: {import_raw}"
    );
    let view = member_node.canonical_view().await.expect("member view");
    assert_eq!(view.fence_id, signed.id);
    assert_eq!(view.epoch, 3);
    assert!(view.snapshot.members.contains(&fresh_id));
    let stored = HostlessStore::new(&data)
        .load()
        .expect("stored ledger readable")
        .expect("stored ledger present");
    assert_eq!(stored.resolve().expect("stored resolve").head.id, signed.id);

    // Fresh device: `{fence, genesis, fences}` wrapper applies and joins.
    let fresh_raw_data = fx.dir.join("fresh-wrapper");
    let fresh_node = open_fresh_node(&fresh_raw_data, fresh_key.clone(), NOW + 2_000);
    let import_wrapper = fresh_node
        .recovery_import(&wrapper)
        .await
        .expect("wrapper import on fresh device");
    assert_eq!(
        import_wrapper["applied"].as_bool(),
        Some(true),
        "unexpected: {import_wrapper}"
    );
    assert_eq!(
        import_wrapper["joined"].as_bool(),
        Some(true),
        "unexpected: {import_wrapper}"
    );
    let fresh_view = fresh_node.canonical_view().await.expect("fresh view");
    assert_eq!(fresh_view.fence_id, signed.id);
    assert_eq!(fresh_view.epoch, 3);
    assert!(fresh_view.snapshot.members.contains(&fresh_id));

    // Fresh device: base64url `{blob}` applies and joins too.
    let fresh_blob_data = fx.dir.join("fresh-blob");
    let blob_node = open_fresh_node(&fresh_blob_data, fresh_key.clone(), NOW + 2_000);
    let import_blob = blob_node
        .recovery_import(&json!({ "blob": blob }))
        .await
        .expect("blob import on fresh device");
    assert_eq!(
        import_blob["applied"].as_bool(),
        Some(true),
        "unexpected: {import_blob}"
    );
    assert_eq!(
        import_blob["joined"].as_bool(),
        Some(true),
        "unexpected: {import_blob}"
    );

    // Fresh device: a raw signed fence alone carries no chain proof and is refused.
    let bare_data = fx.dir.join("fresh-no-proof");
    let bare_node = open_fresh_node(&bare_data, fresh_key, NOW + 2_000);
    let error = bare_node
        .recovery_import(&serde_json::to_value(&signed).expect("signed json"))
        .await
        .expect_err("raw signed fence on a fresh device must need the chain proof");
    assert_eq!(error.code, "invalid_recovery_blob", "unexpected: {error:?}");
}

#[tokio::test]
async fn pending_acceptances_sign_import_and_page_accept_applies() {
    let fx = Fixture::three_admins("anchor-pending");
    let mut ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let prev = commit_epoch_bump(&fx, &mut ledger);
    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let fresh_key = key(0x42);
    let fresh_id = id_of(&fresh_key);
    let mut members = prev.snapshot.members.clone();
    members.push(fresh_id.clone());
    members.sort();
    let spec = recovery_spec(
        members,
        prev.snapshot.admins.clone(),
        3,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared = anchor::prepare_recovery(&prev, Some(&proof), &spec, None).expect("prepare");
    let context = anchor::resolve_prev_context(&prev, Some(&proof), None).expect("context");

    // Default strict policy refuses the missing member acceptance.
    expect_err(
        anchor::sign_recovery_with_context(
            &prev,
            &prepared.proposal.fence,
            &fx.anchor_seed,
            &context,
        ),
        "missing_acceptance",
    );

    // Explicit pending policy signs the recovery for the page's acceptance round.
    let (signed, report) = anchor::sign_recovery_with_context_opts(
        &prev,
        &prepared.proposal.fence,
        &fx.anchor_seed,
        &context,
        true,
    )
    .expect("sign pending recovery");
    assert_eq!(report.missing_member_acceptances, vec![fresh_id.clone()]);
    assert!(report.missing_admin_acceptances.is_empty());
    assert!(report.ledger_validated);
    let verified = anchor::verify_recovery_with_context_opts(&prev, &signed, &context, true)
        .expect("verify pending recovery");
    assert_eq!(verified.missing_member_acceptances, vec![fresh_id.clone()]);
    expect_err(
        anchor::verify_recovery_with_context(&prev, &signed, &context),
        "missing_acceptance",
    );

    // Fresh device: import the proof wrapper as pending, then accept on its own page.
    let wrapper = anchor::recovery_import_wrapper(&signed, &context.proof).expect("wrapper");
    let fresh_data = fx.dir.join("fresh-pending");
    let node = open_fresh_node(&fresh_data, fresh_key.clone(), NOW + 2_000);
    let pending = node
        .recovery_import(&wrapper)
        .await
        .expect("pending import");
    assert_eq!(
        pending["applied"].as_bool(),
        Some(false),
        "unexpected: {pending}"
    );
    assert_eq!(
        pending["state"].as_str(),
        Some("awaiting_acceptance"),
        "unexpected: {pending}"
    );
    assert_eq!(
        pending["fence_id"].as_str(),
        Some(signed.id.as_str()),
        "unexpected: {pending}"
    );
    assert!(
        pending["needs_acceptance_from"]
            .as_array()
            .expect("needs_acceptance_from")
            .iter()
            .any(|row| row["id"].as_str() == Some(fresh_id.as_str())),
        "fresh device is not asked to accept: {pending}"
    );

    let accepted = node
        .recovery_accept(&signed.id)
        .await
        .expect("accept pending recovery");
    assert_eq!(
        accepted["accepted"].as_bool(),
        Some(true),
        "unexpected: {accepted}"
    );
    assert_eq!(
        accepted["applied"].as_bool(),
        Some(true),
        "unexpected: {accepted}"
    );
    let view = node.canonical_view().await.expect("fresh view");
    assert_eq!(view.fence_id, signed.id);
    assert_eq!(view.epoch, 3);
    assert!(view.snapshot.members.contains(&fresh_id));
}

// ─────────────────────────────────────────────────────────────────────────────────────────────
// P2-4 / P2-9 / P2-10: custody guards, rotation guards and output-path aliasing
// ─────────────────────────────────────────────────────────────────────────────────────────────

#[test]
fn anchor_keygen_refuses_runtime_data_dir_and_subdirectories() {
    let fx = Fixture::three_admins("anchor-keygen-guard");
    let ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let data = fx.save_ledger(&ledger, "runtime-data");

    // The data directory itself and non-existent/deep subdirectories are refused.
    expect_err(anchor::keygen(&data), "anchor_in_runtime_dir");
    expect_err(
        anchor::keygen(&data.join("offline-anchor")),
        "anchor_in_runtime_dir",
    );
    expect_err(
        anchor::keygen(&data.join("nested").join("deeper")),
        "anchor_in_runtime_dir",
    );
    fs::create_dir_all(data.join("nested")).expect("nested dir");
    expect_err(
        anchor::keygen(&data.join("nested").join("..").join("offline-anchor")),
        "anchor_in_runtime_dir",
    );

    // A sibling directory beside the data dir is fine and never overwritten.
    let offline = fx.dir.join("offline-new");
    let report = anchor::keygen(&offline).expect("keygen beside the data dir");
    assert_eq!(report.pubkey.len(), 64);
    assert!(offline.join(anchor::ANCHOR_SEED_FILE).is_file());
    assert!(offline.join(anchor::ANCHOR_PUB_FILE).is_file());
    expect_err(anchor::keygen(&offline), "anchor_exists");

    // An `identity.key` marker makes a directory runtime data even without a ledger.
    let marked = fx.dir.join("marked-data");
    fs::create_dir_all(&marked).expect("marked dir");
    write_seed(&marked.join("identity.key"), &key(0x51));
    expect_err(anchor::keygen(&marked.join("sub")), "anchor_in_runtime_dir");
}

#[test]
fn rotation_cannot_pick_removed_member_or_old_host_key() {
    let fx = Fixture::three_admins("anchor-rotation-guard");
    let mut ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let proof = anchor::proof_from_ledger(&ledger).expect("proof");
    let context = anchor::resolve_prev_context(&fx.genesis, Some(&proof), None).expect("context");

    // Recovery 1 removes `eight` from members and admins (still a valid two-admin group).
    let remove_eight = recovery_spec(
        sorted_ids(&[&fx.hub, &fx.nine]),
        sorted_ids(&[&fx.hub, &fx.nine]),
        2,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared = anchor::prepare_recovery(&fx.genesis, Some(&proof), &remove_eight, None)
        .expect("prepare remove eight");
    let (head, _) = anchor::sign_recovery_with_context(
        &fx.genesis,
        &prepared.proposal.fence,
        &fx.anchor_seed,
        &context,
    )
    .expect("sign remove eight");
    ledger
        .insert_fence(head.clone())
        .expect("insert remove eight");
    assert_eq!(ledger.resolve().expect("resolve").head.id, head.id);
    let proof_after = anchor::proof_from_ledger(&ledger).expect("proof after remove eight");

    // A rotation to the removed member's key is refused (the chain history still knows it).
    let rotate_removed = recovery_spec(
        head.snapshot.members.clone(),
        head.snapshot.admins.clone(),
        3,
        id_of(&fx.eight),
        AS_OF,
    );
    let error = expect_err(
        anchor::prepare_recovery(&head, Some(&proof_after), &rotate_removed, None),
        "anchor_is_member",
    );
    assert!(
        error.detail.contains("removed member"),
        "unexpected detail: {}",
        error.detail
    );

    // A rotation to a current member's key (hub, the old 2.2.0 host identity in migration) is
    // refused as well.
    let rotate_current = recovery_spec(
        head.snapshot.members.clone(),
        head.snapshot.admins.clone(),
        3,
        id_of(&fx.hub),
        AS_OF,
    );
    expect_err(
        anchor::prepare_recovery(&head, Some(&proof_after), &rotate_current, None),
        "anchor_is_member",
    );

    // A rotation to a device added by the same recovery is refused too.
    let new_member = key(0x44);
    let mut members = head.snapshot.members.clone();
    members.push(id_of(&new_member));
    members.sort();
    let rotate_new = recovery_spec(
        members,
        head.snapshot.admins.clone(),
        3,
        id_of(&new_member),
        AS_OF,
    );
    expect_err(
        anchor::prepare_recovery(&head, Some(&proof_after), &rotate_new, None),
        "anchor_is_member",
    );

    // Recovery that removes the old host identity entirely, then rotates the anchor to that
    // removed key: the ledger history refuses it.
    let mut hostless_ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let remove_host = recovery_spec(
        sorted_ids(&[&fx.nine, &fx.eight]),
        sorted_ids(&[&fx.nine, &fx.eight]),
        2,
        fx.anchor_pub(),
        AS_OF,
    );
    let prepared = anchor::prepare_recovery(&fx.genesis, Some(&proof), &remove_host, None)
        .expect("prepare remove old host identity");
    let (without_host, _) = anchor::sign_recovery_with_context(
        &fx.genesis,
        &prepared.proposal.fence,
        &fx.anchor_seed,
        &context,
    )
    .expect("sign remove old host identity");
    hostless_ledger
        .insert_fence(without_host.clone())
        .expect("insert remove host");
    assert_eq!(
        hostless_ledger.resolve().expect("resolve").head.id,
        without_host.id
    );
    let proof_without_host = anchor::proof_from_ledger(&hostless_ledger).expect("proof");
    let rotate_old_host = recovery_spec(
        without_host.snapshot.members.clone(),
        without_host.snapshot.admins.clone(),
        3,
        id_of(&fx.hub),
        AS_OF,
    );
    expect_err(
        anchor::prepare_recovery(
            &without_host,
            Some(&proof_without_host),
            &rotate_old_host,
            None,
        ),
        "anchor_is_member",
    );
}

#[test]
fn protected_outputs_refuse_identity_anchor_and_old_control_paths() {
    let fx = Fixture::three_admins("anchor-output-guard");
    let ledger = Ledger::new(fx.genesis.clone()).expect("genesis ledger");
    let data = fx.save_ledger(&ledger, "runtime-output");

    // Identity, role, anchor and custody file names are refused everywhere.
    for name in [
        "identity.key",
        "anchor.seed",
        "anchor.pub",
        "role.json",
        "group-client.json",
        "audit.db",
    ] {
        let target = fx.dir.join("out").join(name);
        let error = expect_err(util::ensure_safe_output(&target), "output_protected");
        assert!(
            error.detail.contains("protected"),
            "unexpected detail: {}",
            error.detail
        );
        expect_err(
            anchor::write_fence(&target, &fx.genesis),
            "output_protected",
        );
    }

    // Old host authority/custody and the hostless store inside a runtime data dir are refused.
    for relative in [
        "control/group.json",
        "control/tokens.json",
        "control/genesis.json",
        "secrets/epoch-1.seed",
        "group-hostless/v1/ledger.json",
    ] {
        let target = data.join(relative);
        let error = expect_err(util::ensure_safe_output(&target), "output_protected");
        if matches!(relative, "control/group.json" | "control/tokens.json") {
            assert!(
                error
                    .detail
                    .contains("protected identity/authority/anchor file"),
                "expected protected-file refusal for {relative}: {}",
                error.detail
            );
        } else {
            assert!(
                error.detail.contains("runtime data"),
                "expected runtime-data refusal for {relative}: {}",
                error.detail
            );
        }
        expect_err(
            anchor::write_fence(&target, &fx.genesis),
            "output_protected",
        );
    }

    // Benign operator outputs beside the data directory (and a non-authority file in its root)
    // remain allowed.
    let evidence = fx.dir.join("evidence");
    util::ensure_safe_output(&evidence.join("signed-recovery-fence.json")).expect("benign output");
    util::ensure_safe_output(&data.join("rollback-plan.json")).expect("benign data-root file");
    anchor::write_fence(&evidence.join("signed-recovery-fence.json"), &fx.genesis)
        .expect("write benign fence");
    assert!(evidence.join("signed-recovery-fence.json").is_file());
}
