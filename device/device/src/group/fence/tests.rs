//! Slice-1 state-core tests. Every approved safety rule has a direct regression here;
//! the independent security review reads this file together with the reducer.

use ed25519_dalek::SigningKey;
use serde_json::json;

use super::chain::{check_candidate_error, fold_operations, inspect_fence_candidate, Ledger};
use super::codec::{
    encode_hex, sign_domain, DOMAIN_ADMIN_ACCEPT, DOMAIN_FENCE, DOMAIN_MEMBER_ACCEPT,
};
use super::model::{
    build_genesis, derive_group_id, invite_code_hash, sign_invite_witness, sign_recovery_anchor,
    verify_invite_witness, FenceKind, FenceReason, FenceRecord, GroupPolicy, InviteWitness,
    OpRecord, SignatureEntry, Snapshot, TokenRecord, TokenRevocation, MAX_FENCE_COPIES_PER_ID,
    MAX_FENCE_RECORDS, MAX_FENCE_RECORD_BYTES, MAX_FENCE_SIGNATURES, MAX_LEDGER_BYTES,
    MAX_OP_BODY_BYTES, MAX_OP_RECORD_BYTES, MAX_STORED_OPS,
};

const T0: u64 = 1_700_000_000_000;
const TEST_NONCE: &str = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a";

fn key(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

fn dev(seed: u8) -> String {
    encode_hex(&key(seed).verifying_key().to_bytes())
}

fn anchor() -> SigningKey {
    key(0xa0)
}

fn alt_anchor() -> SigningKey {
    key(0xa1)
}

fn anchor_pub() -> String {
    encode_hex(&anchor().verifying_key().to_bytes())
}

fn gid() -> String {
    "99".repeat(32)
}

fn hid(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

fn code(n: u32) -> String {
    format!("{n:032x}")
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids.dedup();
    ids
}

fn ids(keys: &[&SigningKey]) -> Vec<String> {
    sorted(
        keys.iter()
            .map(|key| encode_hex(&key.verifying_key().to_bytes()))
            .collect(),
    )
}

#[allow(clippy::too_many_arguments)]
fn snapshot(
    name: &str,
    members: &[String],
    admins: &[String],
    epoch: u64,
    anchor_pubkey: &str,
    policy: GroupPolicy,
    mut tokens: Vec<TokenRecord>,
    mut revocations: Vec<TokenRevocation>,
) -> Snapshot {
    tokens.sort_by(|left, right| left.id.cmp(&right.id));
    revocations.sort_by(|left, right| left.token_id.cmp(&right.token_id));
    Snapshot {
        name: name.to_owned(),
        members: sorted(members.to_vec()),
        admins: sorted(admins.to_vec()),
        epoch,
        anchor_pubkey: anchor_pubkey.to_owned(),
        policy,
        tokens,
        revocations,
    }
}

fn default_policy() -> GroupPolicy {
    GroupPolicy::default()
}

/// The pre-v2.2.16 default (`allow_member_destructive = true`), named explicitly by tests that
/// exercise a policy change away from it. New groups default to false.
fn legacy_policy() -> GroupPolicy {
    GroupPolicy {
        allow_member_destructive: true,
        invite_ttl_ms: 600_000,
    }
}

#[allow(clippy::too_many_arguments)]
fn tok(
    epoch: u64,
    id: u8,
    hash: u8,
    name: &str,
    devices: &[String],
    tools: &[&str],
    expires_at_ms: Option<u64>,
    issuer: &str,
) -> TokenRecord {
    TokenRecord {
        id: hid(id),
        name: name.to_owned(),
        token_hash: hid(hash),
        device_ids: sorted(devices.to_vec()),
        tools: sorted(tools.iter().map(|tool| (*tool).to_owned()).collect()),
        allow_destructive: false,
        expires_at_ms,
        issuer: issuer.to_owned(),
        epoch,
    }
}

fn sign_entries(domain: &str, keys: &[&SigningKey], payload: &[u8]) -> Vec<SignatureEntry> {
    let mut entries: Vec<SignatureEntry> = keys
        .iter()
        .map(|key| SignatureEntry::sign(key, domain, payload))
        .collect();
    entries.sort_by(|left, right| left.signer.cmp(&right.signer));
    entries
}

fn sign_admin_entries(fence: &mut FenceRecord, keys: &[&SigningKey]) {
    let payload = fence.signing_payload().expect("fence payload");
    fence.signatures = sign_entries(DOMAIN_FENCE, keys, &payload);
    fence
        .signatures
        .sort_by(|left, right| left.signer.cmp(&right.signer));
}

fn sign_admin_acceptances(fence: &mut FenceRecord, keys: &[&SigningKey]) {
    let payload = fence.signing_payload().expect("fence payload");
    fence.admin_acceptances = sign_entries(DOMAIN_ADMIN_ACCEPT, keys, &payload);
}

fn sign_member_acceptances(fence: &mut FenceRecord, keys: &[&SigningKey]) {
    let payload = fence.signing_payload().expect("fence payload");
    fence.member_acceptances = sign_entries(DOMAIN_MEMBER_ACCEPT, keys, &payload);
}

fn sign_anchor(fence: &mut FenceRecord, key: &SigningKey) {
    fence.anchor_sig = Some(sign_recovery_anchor(key, fence).expect("anchor signature"));
}

fn genesis_with(
    name: &str,
    members: &[&SigningKey],
    admins: &[&SigningKey],
    epoch: u64,
    as_of_ms: u64,
    anchor_public: &str,
    tokens: Vec<TokenRecord>,
) -> FenceRecord {
    genesis_with_policy(
        name,
        members,
        admins,
        epoch,
        as_of_ms,
        anchor_public,
        default_policy(),
        tokens,
    )
}

/// A genesis with an explicit policy (the pre-v2.2.16 tests that exercise a policy change from
/// the old `allow_member_destructive = true` default name it here instead of relying on the
/// default, which is now `false`).
#[allow(clippy::too_many_arguments)]
fn genesis_with_policy(
    name: &str,
    members: &[&SigningKey],
    admins: &[&SigningKey],
    epoch: u64,
    as_of_ms: u64,
    anchor_public: &str,
    policy: GroupPolicy,
    tokens: Vec<TokenRecord>,
) -> FenceRecord {
    let member_ids = ids(members);
    let admin_ids = ids(admins);
    let mut fence = FenceRecord {
        v: 1,
        kind: FenceKind::Genesis,
        group_id: String::new(),
        generation: 0,
        prev_fence: None,
        reason: FenceReason::Genesis,
        as_of_ms,
        genesis_nonce: Some(TEST_NONCE.to_owned()),
        snapshot: snapshot(
            name,
            &member_ids,
            &admin_ids,
            epoch,
            anchor_public,
            policy,
            tokens,
            Vec::new(),
        ),
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    fence.group_id = fence.derive_group_id().expect("genesis group id");
    fence.id = fence.compute_id().expect("genesis id");
    sign_admin_entries(&mut fence, admins);
    fence
}

fn genesis(name: &str, members: &[&SigningKey], admins: &[&SigningKey]) -> FenceRecord {
    genesis_with(name, members, admins, 1, T0, &anchor_pub(), Vec::new())
}

fn ledger(genesis: FenceRecord) -> Ledger {
    Ledger::new(genesis).expect("valid genesis")
}

#[allow(clippy::too_many_arguments)]
fn fence(
    prev: &FenceRecord,
    reason: FenceReason,
    as_of_ms: u64,
    snapshot: Snapshot,
    mut ops: Vec<String>,
    signers: &[&SigningKey],
) -> FenceRecord {
    ops.sort();
    ops.dedup();
    let mut record = FenceRecord {
        v: 1,
        kind: FenceKind::Fence,
        group_id: prev.group_id.clone(),
        generation: prev.generation + 1,
        prev_fence: Some(prev.id.clone()),
        reason,
        as_of_ms,
        genesis_nonce: None,
        snapshot,
        ops,
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    record.id = record.compute_id().expect("fence id");
    sign_admin_entries(&mut record, signers);
    record
}

fn op(
    key: &SigningKey,
    prev: &FenceRecord,
    parents: &[String],
    payload: serde_json::Value,
) -> OpRecord {
    OpRecord::sign(key, &prev.group_id, &prev.id, parents, payload).expect("signed op")
}

fn invite(
    admin: &SigningKey,
    prev: &FenceRecord,
    parents: &[String],
    code_number: u32,
    expires_at_ms: u64,
    target: Option<&str>,
) -> OpRecord {
    op(
        admin,
        prev,
        parents,
        json!({
            "kind": "invite",
            "code_hash": invite_code_hash(&code(code_number)),
            "expires_at_ms": expires_at_ms,
            "target_device_id": target,
        }),
    )
}

/// An admin-verified invite witness for `joiner`, as the join flow would obtain it.
fn witness(
    admin: &SigningKey,
    prev: &FenceRecord,
    invite_id: &str,
    code_number: u32,
    joiner: &SigningKey,
) -> super::model::InviteWitness {
    let joiner_id = encode_hex(&joiner.verifying_key().to_bytes());
    let code_hash = invite_code_hash(&code(code_number));
    sign_invite_witness(
        admin,
        &prev.group_id,
        &prev.id,
        invite_id,
        &code_hash,
        &joiner_id,
    )
    .expect("invite witness")
}

fn add_member(
    admin: &SigningKey,
    joiner: &SigningKey,
    prev: &FenceRecord,
    invite: &OpRecord,
    code_number: u32,
) -> OpRecord {
    let witness = witness(admin, prev, &invite.id, code_number, joiner);
    op(
        joiner,
        prev,
        std::slice::from_ref(&invite.id),
        json!({
            "kind": "member_add",
            "invite_id": invite.id,
            "witness": witness,
        }),
    )
}

fn token_mint(
    admin: &SigningKey,
    prev: &FenceRecord,
    id_byte: u8,
    hash_byte: u8,
    devices: &[String],
    expires_at_ms: Option<u64>,
) -> OpRecord {
    op(
        admin,
        prev,
        &[],
        json!({
            "kind": "token_mint",
            "token_id": hid(id_byte),
            "name": "test-token",
            "token_hash": hid(hash_byte),
            "device_ids": devices,
            "tools": ["files.read"],
            "allow_destructive": false,
            "expires_at_ms": expires_at_ms,
        }),
    )
}

fn token_revoke(
    admin: &SigningKey,
    prev: &FenceRecord,
    token_id: &str,
    parents: &[String],
) -> OpRecord {
    op(
        admin,
        prev,
        parents,
        json!({"kind": "token_revoke", "token_id": token_id}),
    )
}

fn remove_member(admin: &SigningKey, prev: &FenceRecord, device: &str) -> OpRecord {
    op(
        admin,
        prev,
        &[],
        json!({"kind": "member_remove", "device_id": device}),
    )
}

fn rename_op(key: &SigningKey, prev: &FenceRecord, parents: &[String], name: &str) -> OpRecord {
    op(key, prev, parents, json!({"kind": "rename", "name": name}))
}

fn resolve(ledger: &Ledger) -> Snapshot {
    ledger.resolve().expect("resolve").snapshot
}

fn live(ledger: &Ledger, now_ms: u64) -> super::chain::Live {
    ledger.live(now_ms).expect("live")
}

fn insert_all(ledger: &mut Ledger, ops: &[OpRecord]) {
    for record in ops {
        ledger.insert_op(record.clone()).expect("insert op");
    }
}

#[test]
fn genesis_requires_every_admin_signature_and_a_valid_snapshot() {
    let (a, b) = (key(1), key(2));
    let (c, d) = (key(3), key(4));
    let valid = genesis("Local", &[&a, &b], &[&a, &b]);
    assert!(Ledger::new(valid.clone()).is_ok());

    // A genesis missing one admin signature is refused.
    let mut partial = valid.clone();
    partial.signatures.retain(|entry| entry.signer == dev(1));
    assert_eq!(
        Ledger::new(partial).expect_err("must refuse").code,
        "bad_quorum"
    );

    // A non-member admin is invalid shape.
    let bad = genesis("Local", &[&a, &b], &[&a, &c]);
    assert_eq!(
        Ledger::new(bad).expect_err("must refuse").code,
        "admin_not_member"
    );

    // Extra signature at genesis is refused (every genesis admin signs and no one else).
    let mut extra = valid.clone();
    let payload = extra.signing_payload().expect("payload");
    extra
        .signatures
        .push(SignatureEntry::sign(&d, DOMAIN_FENCE, &payload));
    extra.signatures.sort_by(|l, r| l.signer.cmp(&r.signer));
    assert_eq!(
        Ledger::new(extra).expect_err("must refuse").code,
        "bad_quorum"
    );
}

#[test]
fn admin_add_needs_quorum_acceptance_and_member_target() {
    let a = key(1);
    let b = key(2);
    let c = key(3);
    let d = key(4);
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b]);
    let mut led = ledger(g.clone());

    // A=2: adding c needs both a and b, plus c's acceptance.
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b, &c]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut missing_acceptance = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        snap.clone(),
        vec![],
        &[&a, &b],
    );
    let head = led.resolve().expect("resolve");
    ledger_insert(&mut led, missing_acceptance.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, head.head.id);

    sign_admin_acceptances(&mut missing_acceptance, &[&c]);
    ledger_insert(&mut led, missing_acceptance.clone());
    assert_eq!(
        led.resolve().expect("resolve").head.id,
        missing_acceptance.id
    );

    // Only one of two current admins: refused.
    let mut led = ledger(g.clone());
    let mut partial = missing_acceptance.clone();
    sign_admin_entries(&mut partial, &[&a]);
    ledger_insert(&mut led, partial.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // Target must be a member: promoting a non-member is refused by snapshot shape.
    let bad = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &b, &c, &d]),
            1,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    let mut led = ledger(g);
    ledger_insert(&mut led, bad);
    assert_eq!(led.resolve().expect("resolve").head.generation, 0);
}

fn ledger_insert(ledger: &mut Ledger, record: FenceRecord) {
    // A structurally invalid record is refused at insertion; the tests that expect it to
    // be ignored insert only envelope-valid records.
    let _ = ledger.insert_fence(record);
}

#[test]
fn admin_remove_quorum_rules_three_and_four_admins() {
    let (a, b, c, d) = (key(1), key(2), key(3), key(4));
    let g = genesis("Local", &[&a, &b, &c, &d], &[&a, &b, &c]);
    // A=3: remove c needs both a and b; epoch must bump; target signature is not counted.
    let snap_remove_c = snapshot(
        "Local",
        &ids(&[&a, &b, &c, &d]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let valid = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        snap_remove_c.clone(),
        vec![],
        &[&a, &b],
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, valid.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, valid.id);

    let mut one_only = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        snap_remove_c.clone(),
        vec![],
        &[&a],
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, one_only.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // Signatures from the target do not count.
    one_only.signatures = sign_entries(
        DOMAIN_FENCE,
        &[&a, &c],
        &one_only.signing_payload().expect("payload"),
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, one_only);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // Without an epoch bump the removal fence is invalid.
    let no_bump = snapshot(
        "Local",
        &ids(&[&a, &b, &c, &d]),
        &ids(&[&a, &b]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let bad = fence(&g, FenceReason::AdminRemove, T0, no_bump, vec![], &[&a, &b]);
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, bad.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // A=4 with admins a,b,c,d: removing d needs a,b,c (q=3).
    let g4 = genesis("Local", &[&a, &b, &c, &d], &[&a, &b, &c, &d]);
    let snap4 = snapshot(
        "Local",
        &ids(&[&a, &b, &c, &d]),
        &ids(&[&a, &b, &c]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g4.clone());
    ledger_insert(
        &mut led,
        fence(
            &g4,
            FenceReason::AdminRemove,
            T0,
            snap4.clone(),
            vec![],
            &[&a, &b],
        ),
    );
    assert_eq!(led.resolve().expect("resolve").head.id, g4.id);
    let ok = fence(
        &g4,
        FenceReason::AdminRemove,
        T0,
        snap4,
        vec![],
        &[&a, &b, &c],
    );
    ledger_insert(&mut led, ok.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, ok.id);
}

#[test]
fn batched_admin_removal_is_impossible_and_two_admins_cannot_remove_each_other() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);

    // One admin removing the other two in one fence is invalid: |T| <= 1 and quorum is q(A).
    let batch = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    // Signers a+c are quorum-valid for removing two admins under an "only empty removal
    // is rejected" mutant (eligible A\{b} = {a,c}, q(3)=2); only the |T|<=1 rule refuses it.
    let batch_fence = fence(&g, FenceReason::AdminRemove, T0, batch, vec![], &[&a, &c]);
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, batch_fence);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // The same batch with member_remove ops for both targets is also refused: the
    // single-removal rule is checked before folding, and only the one target may be
    // removed as a member.
    let remove_b = remove_member(&a, &g, &dev(2));
    let remove_c = remove_member(&a, &g, &dev(3));
    let batch_members = snapshot(
        "Local",
        &ids(&[&a]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let batch_with_ops = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        batch_members,
        vec![remove_b.id.clone(), remove_c.id.clone()],
        &[&a, &c],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[remove_b, remove_c]);
    ledger_insert(&mut led, batch_with_ops);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // A=2: removing either admin is anchor-only.
    let g2 = genesis("Local", &[&a, &b], &[&a, &b]);
    let remove_b = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g2.clone());
    for signers in [&[&a][..], &[&a, &b][..]] {
        ledger_insert(
            &mut led,
            fence(
                &g2,
                FenceReason::AdminRemove,
                T0,
                remove_b.clone(),
                vec![],
                signers,
            ),
        );
        assert_eq!(led.resolve().expect("resolve").head.id, g2.id);
    }
}

#[test]
fn conflicting_admin_fences_deadlock_and_anchor_recovery_resolves() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let remove_c = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let remove_b = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &c]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let f_c = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        remove_c,
        vec![],
        &[&a, &b],
    );
    let f_b = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        remove_b,
        vec![],
        &[&a, &c],
    );

    let mut led = ledger(g.clone());
    ledger_insert(&mut led, f_c.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, f_c.id);
    ledger_insert(&mut led, f_b.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(
        resolved.head.id, g.id,
        "different eligible sets must deadlock"
    );

    // An anchor recovery fence at the same generation wins and resolves the deadlock.
    let recovered = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &c]),
        3,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut recovery = fence(&g, FenceReason::Recovery, T0, recovered, vec![], &[]);
    sign_anchor(&mut recovery, &anchor());
    ledger_insert(&mut led, recovery.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, recovery.id);
    assert_eq!(resolved.snapshot.admins, ids(&[&a, &c]));
    assert_eq!(resolved.chain.len(), 2);
}

#[test]
fn same_target_fences_resolve_by_lowest_id_and_applied_fence_re_folds() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis_with_policy(
        "Local",
        &[&a, &b, &c],
        &[&a, &b, &c],
        1,
        T0,
        &anchor_pub(),
        legacy_policy(),
        Vec::new(),
    );
    let remove_c_epoch2 = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        legacy_policy(),
        Vec::new(),
        Vec::new(),
    );
    let remove_c_epoch3 = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        3,
        &anchor_pub(),
        legacy_policy(),
        Vec::new(),
        Vec::new(),
    );
    let f1 = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        remove_c_epoch2,
        vec![],
        &[&a, &b],
    );
    let f2 = fence(
        &g,
        FenceReason::AdminRemove,
        T0 + 1,
        remove_c_epoch3,
        vec![],
        &[&a, &b],
    );
    let winner_is_f1 = f1.id < f2.id;
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, f1.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, f1.id);
    ledger_insert(&mut led, f2.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, if winner_is_f1 { f1.id } else { f2.id });
    assert_eq!(resolved.snapshot.epoch, if winner_is_f1 { 2 } else { 3 });

    // A policy fence at the same generation has a different eligible set: deadlock and
    // re-fold, so the previously applied removal fence is retracted.
    let mut policy_snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b, &c]),
        2,
        &anchor_pub(),
        GroupPolicy {
            allow_member_destructive: false,
            invite_ttl_ms: 600_000,
        },
        Vec::new(),
        Vec::new(),
    );
    policy_snap.policy.allow_member_destructive = false;
    let policy_fence = fence(&g, FenceReason::Policy, T0, policy_snap, vec![], &[&a, &b]);
    ledger_insert(&mut led, policy_fence.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, g.id, "policy vs removal must deadlock");
    assert!(resolved.snapshot.policy.allow_member_destructive);
}

#[test]
fn admin_leave_rules_and_sole_admin_cannot_leave() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let leave_c = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g.clone());
    // Leave without the leaver's signature is invalid (q=2 with A=3).
    ledger_insert(
        &mut led,
        fence(
            &g,
            FenceReason::AdminLeave,
            T0,
            leave_c.clone(),
            vec![],
            &[&a, &b],
        ),
    );
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
    // Leaver plus one other suffices once the leaver signs.
    let valid = fence(
        &g,
        FenceReason::AdminLeave,
        T0,
        leave_c.clone(),
        vec![],
        &[&a, &c],
    );
    ledger_insert(&mut led, valid.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, valid.id);

    // A=2 leave needs both.
    let g2 = genesis("Local", &[&a, &b], &[&a, &b]);
    let leave_b = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g2.clone());
    ledger_insert(
        &mut led,
        fence(
            &g2,
            FenceReason::AdminLeave,
            T0,
            leave_b.clone(),
            vec![],
            &[&b],
        ),
    );
    assert_eq!(led.resolve().expect("resolve").head.id, g2.id);
    let ok = fence(&g2, FenceReason::AdminLeave, T0, leave_b, vec![], &[&a, &b]);
    ledger_insert(&mut led, ok.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, ok.id);

    // A sole admin cannot leave even while adding another admin: anchor only.
    let g1 = genesis("Local", &[&a, &b], &[&a]);
    let mut handover = fence(
        &g1,
        FenceReason::AdminLeave,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&b]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    sign_admin_acceptances(&mut handover, &[&b]);
    let mut led = ledger(g1.clone());
    ledger_insert(&mut led, handover);
    assert_eq!(led.resolve().expect("resolve").head.id, g1.id);
}

#[test]
fn anchor_is_the_only_key_that_can_rotate_itself() {
    let a = key(1);
    let g = genesis("Local", &[&a], &[&a]);
    let rotated = snapshot(
        "Local",
        &ids(&[&a]),
        &ids(&[&a]),
        2,
        &encode_hex(&alt_anchor().verifying_key().to_bytes()),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let admin_fence = fence(&g, FenceReason::EpochBump, T0, rotated, vec![], &[&a]);
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, admin_fence);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
}

#[test]
fn anchor_recovery_accepts_new_devices_and_restores_removed_ones() {
    let (a, b, c, d) = (key(1), key(2), key(3), key(4));
    let g = genesis("Local", &[&a, &b, &c, &d], &[&a, &b, &c]);

    // Rogue quorum {a,b} removes admin c and member d in one valid admin fence.
    let remove_member_d = remove_member(&a, &g, &dev(4));
    let rogue_snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let rogue = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        rogue_snap,
        vec![remove_member_d.id.clone()],
        &[&a, &b],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, std::slice::from_ref(&remove_member_d));
    ledger_insert(&mut led, rogue.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, rogue.id);
    assert!(!resolved.snapshot.members.contains(&dev(4)));

    // Anchor recovery restores c as admin and re-admits d as a member; both sign.
    let requested_members = ids(&[&a, &b, &c, &d]);
    let requested_admins = ids(&[&a, &c]);
    let recovered = snapshot(
        "Local",
        &requested_members,
        &requested_admins,
        3,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut recovery = fence(
        &rogue,
        FenceReason::Recovery,
        T0 + 10,
        recovered,
        vec![],
        &[],
    );
    sign_member_acceptances(&mut recovery, &[&d]);
    sign_admin_acceptances(&mut recovery, &[&c]);
    sign_anchor(&mut recovery, &anchor());
    ledger_insert(&mut led, recovery.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, recovery.id);
    assert!(resolved.snapshot.members.contains(&dev(4)));
    assert!(resolved.snapshot.admins.contains(&dev(3)));
    assert_eq!(resolved.snapshot.epoch, 3);

    // Missing the re-admitted member's acceptance refuses the recovery.
    let mut missing = recovery.clone();
    missing.member_acceptances.clear();
    let mut led = ledger(g);
    insert_all(&mut led, &[remove_member_d]);
    ledger_insert(&mut led, rogue);
    ledger_insert(&mut led, missing);
    assert_eq!(led.resolve().expect("resolve").head.generation, 1);
}

#[test]
fn recovery_requires_anchor_signature_stale_head_and_epoch_bump() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a, &b]);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut wrong_anchor = fence(&g, FenceReason::Recovery, T0, snap.clone(), vec![], &[]);
    sign_anchor(&mut wrong_anchor, &alt_anchor());
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, wrong_anchor);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // No epoch bump: refused.
    let same_epoch = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut no_bump = fence(&g, FenceReason::Recovery, T0, same_epoch, vec![], &[]);
    sign_anchor(&mut no_bump, &anchor());
    ledger_insert(&mut led, no_bump);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // A recovery fence naming a stale prev_fence / wrong generation is refused.
    let mut stale = fence(&g, FenceReason::Recovery, T0, snap, vec![], &[]);
    sign_anchor(&mut stale, &anchor());
    stale.generation = 2;
    stale.id = stale.compute_id().expect("id");
    // Re-sign anchor over the modified payload (still not the canonical next generation).
    sign_anchor(&mut stale, &anchor());
    ledger_insert(&mut led, stale);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
}

#[test]
fn recovery_wins_over_a_concurrent_admin_fence_and_clears_old_tokens() {
    let a = key(1);
    let b = key(2);
    let g = genesis_with_policy(
        "Local",
        &[&a, &b],
        &[&a],
        1,
        T0,
        &anchor_pub(),
        legacy_policy(),
        Vec::new(),
    );
    let mut led = ledger(g.clone());
    let mint = token_mint(&a, &g, 0x31, 0x32, &[dev(1)], None);
    insert_all(&mut led, std::slice::from_ref(&mint));
    let live_before = live(&led, T0);
    assert_eq!(live_before.snapshot.tokens.len(), 1);

    let policy = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        GroupPolicy {
            allow_member_destructive: false,
            invite_ttl_ms: 600_000,
        },
        Vec::new(),
        Vec::new(),
    );
    let admin_fence = fence(&g, FenceReason::Policy, T0, policy, vec![], &[&a]);
    ledger_insert(&mut led, admin_fence.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, admin_fence.id);

    let recovered = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        3,
        &anchor_pub(),
        legacy_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut recovery = fence(&g, FenceReason::Recovery, T0, recovered, vec![], &[]);
    sign_anchor(&mut recovery, &anchor());
    ledger_insert(&mut led, recovery.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, recovery.id);
    assert_eq!(resolved.snapshot.epoch, 3);
    // The policy fence at generation 1 lost; its policy change was retracted.
    assert!(resolved.snapshot.policy.allow_member_destructive);
    assert!(resolved.snapshot.tokens.is_empty());
}

#[test]
fn token_mint_revoke_and_concurrent_revoke_wins() {
    let a = key(1);
    let b = key(2);
    let g = genesis("Local", &[&a, &b], &[&a]);
    let mut led = ledger(g.clone());
    let mint = token_mint(&a, &g, 0x31, 0x32, &[dev(2)], None);
    insert_all(&mut led, std::slice::from_ref(&mint));
    assert_eq!(live(&led, T0).snapshot.tokens.len(), 1);

    // Causal revoke after the mint revokes it.
    let revoke = token_revoke(&a, &g, &hid(0x31), std::slice::from_ref(&mint.id));
    insert_all(&mut led, std::slice::from_ref(&revoke));
    let after = live(&led, T0);
    assert!(after.snapshot.tokens.is_empty());
    assert_eq!(after.snapshot.revocations.len(), 1);
    assert_eq!(after.snapshot.revocations[0].token_hash, hid(0x32));

    // Concurrent mint + revoke of the same token id: the revoke wins; no token becomes active.
    // Both apply in the no-veto pre-pass and the revoke that already applied must not veto its
    // own target (B2), so the tombstone is retained and a re-mint is refused.
    let g2 = genesis("Local", &[&a, &b], &[&a]);
    let mint2 = token_mint(&a, &g2, 0x41, 0x42, &[dev(2)], None);
    let revoke2 = token_revoke(&a, &g2, &hid(0x41), &[]);
    let mut led2 = ledger(g2.clone());
    insert_all(&mut led2, &[mint2, revoke2.clone()]);
    let state = live(&led2, T0);
    assert!(state.snapshot.tokens.is_empty());
    assert_eq!(
        state.snapshot.revocations,
        vec![TokenRevocation {
            token_id: hid(0x41),
            token_hash: hid(0x42),
            expires_at_ms: None,
        }]
    );
    // A distinct re-mint op with the same id/hash, causally after the revoke (a different
    // expiry gives it a different record id; an identical op would be deduplicated by
    // insert_op, and a concurrent one could race the revoke). It is refused token_revoked.
    let remint = op(
        &a,
        &g2,
        std::slice::from_ref(&revoke2.id),
        json!({
            "kind": "token_mint",
            "token_id": hid(0x41),
            "name": "test-token",
            "token_hash": hid(0x42),
            "device_ids": [dev(2)],
            "tools": ["files.read"],
            "allow_destructive": false,
            "expires_at_ms": Some(T0 + 900_000u64),
        }),
    );
    insert_all(&mut led2, std::slice::from_ref(&remint));
    let state = live(&led2, T0);
    assert_eq!(
        state.rejected_ops.get(&remint.id).map(String::as_str),
        Some("token_revoked")
    );
    assert!(state.snapshot.tokens.is_empty());
}

#[test]
fn member_removal_tombstones_scoped_tokens_without_epoch_bump() {
    let a = key(1);
    let b = key(2);
    let c = key(3);
    let g = genesis("Local", &[&a, &b, &c], &[&a]);
    let mut led = ledger(g.clone());
    let t1 = token_mint(&a, &g, 0x51, 0x52, &[dev(2)], None);
    let t2 = token_mint(&a, &g, 0x53, 0x54, &[dev(3)], None);
    // Causal parents keep the mints before the removal regardless of record-id ordering.
    let remove_b = op(
        &a,
        &g,
        &[t1.id.clone(), t2.id.clone()],
        json!({"kind": "member_remove", "device_id": dev(2)}),
    );
    insert_all(&mut led, &[t1, t2, remove_b.clone()]);
    let state = live(&led, T0);
    assert!(!state.snapshot.members.contains(&dev(2)));
    assert_eq!(state.snapshot.epoch, 1);
    assert_eq!(state.snapshot.tokens.len(), 1);
    assert_eq!(state.snapshot.tokens[0].id, hid(0x53));
    assert_eq!(state.snapshot.revocations.len(), 1);
    assert_eq!(state.snapshot.revocations[0].token_id, hid(0x51));

    // A token mint scoped to the removed device is refused (or tombstoned if it races).
    let late = token_mint(&a, &g, 0x55, 0x56, &[dev(2)], None);
    let remove_b_plain = remove_member(&a, &g, &dev(2));
    let mut led = ledger(g);
    insert_all(&mut led, &[remove_b_plain, late]);
    assert!(live(&led, T0).snapshot.tokens.is_empty());
}

#[test]
fn admin_removal_and_policy_change_bump_epoch_and_clear_tokens() {
    let (a, b, c) = (key(1), key(2), key(3));
    let token = tok(
        1,
        0x61,
        0x62,
        "migrated",
        &[dev(1)],
        &["files.read"],
        None,
        &dev(1),
    );
    let g = genesis_with_policy(
        "Local",
        &[&a, &b, &c],
        &[&a, &b, &c],
        1,
        T0,
        &anchor_pub(),
        legacy_policy(),
        vec![token.clone()],
    );
    let remove_c = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        legacy_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g.clone());
    ledger_insert(
        &mut led,
        fence(
            &g,
            FenceReason::AdminRemove,
            T0,
            remove_c,
            vec![],
            &[&a, &b],
        ),
    );
    let state = resolve(&led);
    assert_eq!(state.epoch, 2);
    assert!(state.tokens.is_empty(), "old-epoch tokens must be cleared");

    // Same tree with a policy fence: epoch bump required and tokens clear.
    let g = genesis_with_policy(
        "Local",
        &[&a, &b, &c],
        &[&a],
        1,
        T0,
        &anchor_pub(),
        legacy_policy(),
        vec![token],
    );
    let policy = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        GroupPolicy {
            allow_member_destructive: false,
            invite_ttl_ms: 600_000,
        },
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g.clone());
    ledger_insert(
        &mut led,
        fence(&g, FenceReason::Policy, T0, policy.clone(), vec![], &[&a]),
    );
    assert!(resolve(&led).tokens.is_empty());
    assert_eq!(resolve(&led).epoch, 2);

    // Policy fence without bump / admin add carrying old token is refused.
    let same_epoch = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a]),
        1,
        &anchor_pub(),
        GroupPolicy {
            allow_member_destructive: false,
            invite_ttl_ms: 600_000,
        },
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g.clone());
    ledger_insert(
        &mut led,
        fence(&g, FenceReason::Policy, T0, same_epoch, vec![], &[&a]),
    );
    assert_eq!(resolve(&led).epoch, 1);
}

#[test]
fn compact_prunes_expired_tokens_and_expired_tombstones() {
    let a = key(1);
    let b = key(2);
    let expired = tok(
        1,
        0x71,
        0x72,
        "expired",
        &[dev(1)],
        &["files.read"],
        Some(T0 + 10),
        &dev(1),
    );
    let active = tok(
        1,
        0x73,
        0x74,
        "active",
        &[dev(1)],
        &["files.read"],
        Some(T0 + 10_000),
        &dev(1),
    );
    let g = genesis_with(
        "Local",
        &[&a, &b],
        &[&a],
        1,
        T0,
        &anchor_pub(),
        vec![expired, active.clone()],
    );
    let compacted = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        1,
        &anchor_pub(),
        default_policy(),
        vec![active.clone()],
        Vec::new(),
    );
    let mut led = ledger(g.clone());
    let record = fence(
        &g,
        FenceReason::Compact,
        T0 + 100,
        compacted.clone(),
        vec![],
        &[&a],
    );
    ledger_insert(&mut led, record.clone());
    let state = resolve(&led);
    assert_eq!(state.tokens, vec![active.clone()]);
    assert!(state.revocations.is_empty());
    assert_eq!(state.epoch, 1);

    // Compact that keeps an expired token is refused.
    let mut bad = ledger(g.clone());
    let keep_expired = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        1,
        &anchor_pub(),
        default_policy(),
        vec![
            tok(
                1,
                0x71,
                0x72,
                "expired",
                &[dev(1)],
                &["files.read"],
                Some(T0 + 10),
                &dev(1),
            ),
            active.clone(),
        ],
        Vec::new(),
    );
    ledger_insert(
        &mut bad,
        fence(
            &g,
            FenceReason::Compact,
            T0 + 100,
            keep_expired,
            vec![],
            &[&a],
        ),
    );
    assert_eq!(bad.resolve().expect("resolve").head.id, g.id);
}

#[test]
fn invite_race_has_one_lowest_id_winner_even_when_inserted_out_of_order() {
    let a = key(1);
    let b = key(2);
    let c = key(3);
    let g = genesis("Local", &[&a], &[&a]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 1, T0 + 600_000, None);
    insert_all(&mut led, std::slice::from_ref(&inv));
    let add_b = add_member(&a, &b, &g, &inv, 1);
    let add_c = add_member(&a, &c, &g, &inv, 1);
    let (winner, loser, winner_key, loser_key) = if add_b.id < add_c.id {
        (add_b.clone(), add_c.clone(), &b, &c)
    } else {
        (add_c.clone(), add_b.clone(), &c, &b)
    };
    // Insert the loser first: it applies tentatively, then re-folds when the lower id arrives.
    insert_all(&mut led, std::slice::from_ref(&loser));
    assert!(live(&led, T0 + 1_000)
        .snapshot
        .members
        .contains(&dev(if winner_key == &b { 3 } else { 2 })));
    insert_all(&mut led, std::slice::from_ref(&winner));
    let state = live(&led, T0 + 1_000);
    assert!(state
        .snapshot
        .members
        .contains(&encode_hex(&winner_key.verifying_key().to_bytes())));
    assert!(!state
        .snapshot
        .members
        .contains(&encode_hex(&loser_key.verifying_key().to_bytes())));
    assert!(state.ignored_ops.contains(&loser.id));
    assert!(state.applied_ops.contains(&winner.id));
}

#[test]
fn invite_revoke_wins_over_concurrent_member_add() {
    let a = key(1);
    let b = key(2);
    let g = genesis("Local", &[&a], &[&a]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 2, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 2);
    let revoke = op(
        &a,
        &g,
        &[],
        json!({"kind": "invite_revoke", "invite_id": inv.id}),
    );
    insert_all(&mut led, &[inv.clone(), add, revoke]);
    let state = live(&led, T0 + 1_000);
    assert!(!state.snapshot.members.contains(&dev(2)));
    // The concurrent revoke cancels the invite outright: neither an invite nor a member
    // survives, regardless of which record id sorts first.
    assert!(state.invites.is_empty());
    assert!(state
        .rejected_ops
        .values()
        .any(|reason| reason == "invite_revoked"));

    // A revoke causally after the invite applies as a tombstone on the live invite, and
    // still blocks a concurrent member.add for that invite.
    let g = genesis("Local", &[&a], &[&a]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 3, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 3);
    let revoke = op(
        &a,
        &g,
        std::slice::from_ref(&inv.id),
        json!({"kind": "invite_revoke", "invite_id": inv.id}),
    );
    insert_all(&mut led, &[inv.clone(), add, revoke]);
    let state = live(&led, T0 + 1_000);
    assert!(!state.snapshot.members.contains(&dev(2)));
    assert!(state.invites.get(&inv.id).expect("invite view").revoked);
}

#[test]
fn removed_device_needs_a_fresh_invite_and_a_fence_clears_invites() {
    let a = key(1);
    let b = key(2);
    let c = key(3);
    let g = genesis("Local", &[&a, &b], &[&a]);
    let mut led = ledger(g.clone());
    let remove_b = remove_member(&a, &g, &dev(2));
    // Find an invite signed before the removal whose id sorts after the removal, so the
    // removal is applied first and the stale-invite check is exercised deterministically.
    let mut old_invite = None;
    let mut old_code = 0;
    for candidate in 10..200u32 {
        let inv = invite(&a, &g, &[], candidate, T0 + 600_000, None);
        if inv.id > remove_b.id {
            old_code = candidate;
            old_invite = Some(inv);
            break;
        }
    }
    let old_invite = old_invite.expect("a pre-removal invite id after the removal");
    let old_add = add_member(&a, &b, &g, &old_invite, old_code);
    insert_all(&mut led, &[remove_b.clone(), old_invite, old_add.clone()]);
    let state = live(&led, T0 + 1_000);
    assert!(!state.snapshot.members.contains(&dev(2)));
    assert!(state
        .rejected_ops
        .get(&old_add.id)
        .is_some_and(|reason| reason.contains("stale_invite")));

    // A fresh invite causally after the removal re-admits b.
    let fresh = invite(
        &a,
        &g,
        std::slice::from_ref(&remove_b.id),
        500,
        T0 + 600_000,
        None,
    );
    let fresh_add = add_member(&a, &b, &g, &fresh, 500);
    insert_all(&mut led, &[fresh, fresh_add]);
    assert!(live(&led, T0 + 1_000).snapshot.members.contains(&dev(2)));

    // A fence clears outstanding invites: an invite referencing the old head/epoch cannot
    // be redeemed after the admin fence advances the head.
    let inv = invite(&a, &g, &[], 600, T0 + 600_000, None);
    let add_c = add_member(&a, &c, &g, &inv, 600);
    let g2 = genesis("Local", &[&a, &b], &[&a]);
    let mut led2 = ledger(g2.clone());
    insert_all(&mut led2, &[inv]);
    let bump = fence(
        &g2,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    ledger_insert(&mut led2, bump);
    insert_all(&mut led2, &[add_c]);
    assert!(!live(&led2, T0 + 1_000).snapshot.members.contains(&dev(3)));
}

#[test]
fn invite_binding_expiry_and_live_cap_are_enforced() {
    let a = key(1);
    let b = key(2);
    let c = key(3);
    let g = genesis("Local", &[&a], &[&a]);
    let mut led = ledger(g.clone());
    let bound = invite(&a, &g, &[], 3, T0 + 600_000, Some(&dev(2)));
    let wrong = add_member(&a, &c, &g, &bound, 3);
    insert_all(&mut led, &[bound.clone(), wrong.clone()]);
    let state = live(&led, T0 + 1_000);
    assert!(!state.snapshot.members.contains(&dev(3)));
    assert!(state.rejected_ops.contains_key(&wrong.id));
    // A rejected witness-verified attempt consumes the target-bound invite (R3), so the
    // expected device needs a fresh invite.
    let bound_view = state.invites.get(&bound.id).expect("invite view");
    assert_eq!(bound_view.consumed_reason.as_deref(), Some("invite_target"));
    assert!(!bound_view.is_live(T0 + 1_000));
    let fresh_bound = invite(&a, &g, &[], 4, T0 + 600_000, Some(&dev(2)));
    let right = add_member(&a, &b, &g, &fresh_bound, 4);
    let mut led2 = ledger(g.clone());
    insert_all(&mut led2, &[fresh_bound, right]);
    let state = live(&led2, T0 + 1_000);
    assert!(state.snapshot.members.contains(&dev(2)));

    // 17th live invite is refused (cap 16).
    let mut many = ledger(g.clone());
    for n in 0..17u32 {
        many.insert_op(invite(&a, &g, &[], 100 + n, T0 + 600_000, None))
            .expect("insert invite");
    }
    let state = live(&many, T0 + 1_000);
    assert_eq!(state.invites.len(), 16);
    assert_eq!(state.rejected_ops.len(), 1);

    // Expired invites are not live and cannot admit.
    let mut expired = ledger(g.clone());
    let inv = invite(&a, &g, &[], 7, T0 + 10, None);
    insert_all(&mut expired, &[inv]);
    let state = live(&expired, T0 + 100);
    assert!(state.invites.is_empty());
    let mut expired_add = ledger(g.clone());
    let inv = invite(&a, &g, &[], 7, T0 + 10, None);
    let add = add_member(&a, &b, &g, &inv, 7);
    insert_all(&mut expired_add, &[inv, add]);
    assert!(!live(&expired_add, T0 + 100)
        .snapshot
        .members
        .contains(&dev(2)));
}

#[test]
fn fence_snapshot_must_match_folded_operations_and_pending_fence_waits() {
    let a = key(1);
    let b = key(2);
    let g = genesis("Local", &[&a], &[&a]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 8, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 8);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let epoch_bump = fence(
        &g,
        FenceReason::EpochBump,
        T0 + 1_000,
        snap,
        vec![inv.id.clone(), add.id.clone()],
        &[&a],
    );
    // The fence cites operations not yet stored: it is pending and does not become head.
    ledger_insert(&mut led, epoch_bump.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, g.id);
    assert!(resolved.pending_fences.contains(&epoch_bump.id));

    insert_all(&mut led, &[inv, add]);
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, epoch_bump.id);
    assert!(resolved.snapshot.members.contains(&dev(2)));

    // A fence whose snapshot claims members the operations did not add is invalid.
    let g = genesis("Local", &[&a], &[&a]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 9, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 9);
    let wrong = fence(
        &g,
        FenceReason::EpochBump,
        T0 + 1_000,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![inv.id.clone()],
        &[&a],
    );
    insert_all(&mut led, &[inv, add]);
    ledger_insert(&mut led, wrong.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
}

#[test]
fn admin_fence_accepts_copies_with_assembled_signatures() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b]);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b, &c]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut full = fence(&g, FenceReason::AdminAdd, T0, snap, vec![], &[&a, &b]);
    sign_admin_acceptances(&mut full, &[&c]);
    let mut partial = full.clone();
    sign_admin_entries(&mut partial, &[&a]);
    assert_eq!(partial.id, full.id);
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, partial.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
    ledger_insert(&mut led, full.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, full.id);
}

#[test]
fn rename_is_causal_last_writer_with_lowest_id_tie_break() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a, &b]);
    let mut led = ledger(g.clone());
    let r1 = rename_op(&a, &g, &[], "Alpha");
    let r2 = rename_op(&b, &g, &[], "Beta");
    let winner = if r1.id < r2.id { &r1 } else { &r2 };
    let expected = if winner.id == r1.id { "Alpha" } else { "Beta" };
    insert_all(&mut led, &[r1.clone(), r2.clone()]);
    let state = live(&led, T0);
    assert_eq!(state.snapshot.name, expected);

    // A rename causally after both concurrent maximal renames is the unambiguously last
    // writer and wins regardless of record-id order.
    let later = rename_op(&a, &g, &[r1.id.clone(), r2.id.clone()], "Later");
    insert_all(&mut led, &[later]);
    assert_eq!(live(&led, T0).snapshot.name, "Later");
}

#[test]
fn non_admin_or_removed_admin_operations_are_refused() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a]);
    let mut led = ledger(g.clone());
    // Non-admin invite is a valid signed record but is rejected by the reducer.
    let bad_invite = invite(&b, &g, &[], 11, T0 + 600_000, None);
    insert_all(&mut led, &[bad_invite]);
    assert!(live(&led, T0 + 1_000).invites.is_empty());
    assert!(!live(&led, T0 + 1_000).rejected_ops.is_empty());

    // Removed admin authority is not recognized even in the same epoch; after an epoch
    // bump old-fence ops are ignored entirely.
    let mint = token_mint(&a, &g, 0x81, 0x82, &[dev(1)], None);
    let bump = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, std::slice::from_ref(&mint));
    ledger_insert(&mut led, bump.clone());
    let state = live(&led, T0);
    assert_eq!(state.head.id, bump.id);
    assert!(state.snapshot.tokens.is_empty());

    // A forged operation (payload changed after signing) is refused at insertion.
    let mut forged = mint;
    forged.payload = json!({"kind": "token_mint", "token_id": hid(0x83), "name": "forged",
        "token_hash": hid(0x84), "device_ids": [dev(1)], "tools": ["files.read"],
        "allow_destructive": false, "expires_at_ms": null});
    assert!(led.insert_op(forged).is_err());
}

#[test]
fn caps_and_shape_limits_are_enforced() {
    let a = key(1);
    // 17 members is refused by snapshot shape.
    let members: Vec<String> = (0..17u8).map(|n| dev(100 + n)).collect();
    let mut bad = genesis("Local", &[&a], &[&a]);
    bad.snapshot.members = members;
    bad.group_id = bad.derive_group_id().expect("group id");
    bad.id = bad.compute_id().expect("id");
    assert!(Ledger::new(bad).is_err());

    // 65 tokens is refused by snapshot shape.
    let tokens: Vec<TokenRecord> = (0..65u8)
        .map(|n| {
            tok(
                1,
                0x10 + n,
                0x80 + n,
                "t",
                &[dev(1)],
                &["files.read"],
                None,
                &dev(1),
            )
        })
        .collect();
    let g = genesis("Local", &[&a], &[&a]);
    let over = snapshot(
        "Local",
        &[dev(1)],
        &[dev(1)],
        1,
        &anchor_pub(),
        default_policy(),
        tokens,
        Vec::new(),
    );
    let mut bad = g.clone();
    bad.snapshot = over;
    bad.group_id = bad.derive_group_id().expect("group id");
    bad.id = bad.compute_id().expect("id");
    assert!(Ledger::new(bad).is_err());

    // 65th token mint op is refused.
    let mut led = ledger(g.clone());
    for n in 0..64u8 {
        let mint = token_mint(&a, &g, 0x20 + n, 0x60 + n, &[dev(1)], None);
        insert_all(&mut led, &[mint]);
    }
    let state = live(&led, T0);
    assert_eq!(state.snapshot.tokens.len(), 64);
    let extra = token_mint(&a, &g, 0xa0, 0xa1, &[dev(1)], None);
    insert_all(&mut led, &[extra]);
    let state = live(&led, T0);
    assert_eq!(state.snapshot.tokens.len(), 64);
    assert!(!state.rejected_ops.is_empty());
}

#[test]
fn recovery_anchor_can_rotate_and_the_new_anchor_takes_over() {
    let a = key(1);
    let b = key(2);
    let g = genesis("Local", &[&a, &b], &[&a]);
    let mut led = ledger(g.clone());
    let alt = alt_anchor();
    let alt_pub = encode_hex(&alt.verifying_key().to_bytes());

    // Recovery signed by the current anchor rotates the anchor public key.
    let rotated = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &alt_pub,
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut recovery = fence(&g, FenceReason::Recovery, T0, rotated, vec![], &[]);
    sign_anchor(&mut recovery, &anchor());
    ledger_insert(&mut led, recovery.clone());
    let state = resolve(&led);
    assert_eq!(state.anchor_pubkey, alt_pub);
    assert_eq!(state.epoch, 2);

    // A later recovery signed by the retired anchor is refused; the new one succeeds.
    let next = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a, &b]),
        3,
        &alt_pub,
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut old_anchor = fence(
        &recovery,
        FenceReason::Recovery,
        T0 + 1,
        next.clone(),
        vec![],
        &[],
    );
    sign_admin_acceptances(&mut old_anchor, &[&b]);
    sign_anchor(&mut old_anchor, &anchor());
    ledger_insert(&mut led, old_anchor);
    assert_eq!(led.resolve().expect("resolve").head.id, recovery.id);

    let mut new_anchor = fence(&recovery, FenceReason::Recovery, T0 + 1, next, vec![], &[]);
    sign_admin_acceptances(&mut new_anchor, &[&b]);
    sign_anchor(&mut new_anchor, &alt);
    ledger_insert(&mut led, new_anchor.clone());
    let state = resolve(&led);
    assert_eq!(state.admins, ids(&[&a, &b]));
    assert_eq!(led.resolve().expect("resolve").head.id, new_anchor.id);
}

#[test]
fn recovery_ties_by_lowest_id_and_refuses_admin_signatures() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a, &b]);
    let keep_b = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let remove_b = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut first = fence(&g, FenceReason::Recovery, T0, keep_b.clone(), vec![], &[]);
    sign_anchor(&mut first, &anchor());
    let mut second = fence(&g, FenceReason::Recovery, T0 + 1, remove_b, vec![], &[]);
    sign_anchor(&mut second, &anchor());
    let winner = if first.id < second.id {
        first.clone()
    } else {
        second.clone()
    };
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, first);
    ledger_insert(&mut led, second);
    assert_eq!(led.resolve().expect("resolve").head.id, winner.id);

    // A recovery carrying admin signatures is refused (anchor-signed only).
    let mut with_signatures = winner;
    with_signatures.signatures = sign_entries(
        DOMAIN_FENCE,
        &[&a, &b],
        &with_signatures.signing_payload().expect("payload"),
    );
    let mut led = ledger(g);
    ledger_insert(&mut led, with_signatures);
    assert_eq!(led.resolve().expect("resolve").head.generation, 0);
}

#[test]
fn admin_add_with_epoch_bump_clears_tokens_and_requires_acceptance() {
    let (a, b) = (key(1), key(2));
    let token = tok(
        1,
        0x21,
        0x22,
        "old",
        &[dev(1)],
        &["files.read"],
        None,
        &dev(1),
    );
    let g = genesis_with("Local", &[&a, &b], &[&a], 1, T0, &anchor_pub(), vec![token]);
    let promoted = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut valid = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        promoted.clone(),
        vec![],
        &[&a],
    );
    sign_admin_acceptances(&mut valid, &[&b]);
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, valid.clone());
    let state = resolve(&led);
    assert_eq!(state.epoch, 2);
    assert!(state.tokens.is_empty(), "epoch bump must clear old tokens");
    assert_eq!(led.resolve().expect("resolve").head.id, valid.id);

    // Same promotion at the old epoch would carry the old token; that is valid only if the
    // snapshot carries it, and here the snapshot drops it, so it is refused.
    let same_epoch = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a, &b]),
            1,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, same_epoch);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // Without the added admin's acceptance the epoch-bump promotion is refused.
    // Acceptances are outside the id and unsigned payload, so omitting the required
    // acceptance yields the same fence body without consent.
    let unaccepted = fence(&g, FenceReason::AdminAdd, T0, promoted, vec![], &[&a]);
    let mut led = ledger(g);
    ledger_insert(&mut led, unaccepted);
    assert_eq!(led.resolve().expect("resolve").head.generation, 0);
}

#[test]
fn a_five_admin_removal_needs_three_of_four_others() {
    let (a, b, c, d, e) = (key(1), key(2), key(3), key(4), key(5));
    let g = genesis("Local", &[&a, &b, &c, &d, &e], &[&a, &b, &c, &d, &e]);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c, &d, &e]),
        &ids(&[&a, &b, &c, &d]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut led = ledger(g.clone());
    ledger_insert(
        &mut led,
        fence(
            &g,
            FenceReason::AdminRemove,
            T0,
            snap.clone(),
            vec![],
            &[&a, &b],
        ),
    );
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
    let valid = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        snap,
        vec![],
        &[&a, &b, &c],
    );
    ledger_insert(&mut led, valid.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, valid.id);
}

#[test]
fn leave_vs_nonconsensual_removal_deadlocks_and_removed_admin_ops_are_refused() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    // Removing c needs a,b; leaving c needs c plus one of a,b. Same resulting admins,
    // different eligible signer sets (A\{c} vs A): the pair deadlocks at the previous fence.
    let remove_c = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        snap.clone(),
        vec![],
        &[&a, &b],
    );
    let leave_c = fence(
        &g,
        FenceReason::AdminLeave,
        T0,
        snap.clone(),
        vec![],
        &[&a, &c],
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, remove_c.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, remove_c.id);
    ledger_insert(&mut led, leave_c);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // With only the removal fence, c's new-head operation is refused as non-admin and an
    // old-head operation is ignored; neither changes state.
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, remove_c.clone());
    let old_head_mint = token_mint(&a, &g, 0x31, 0x32, &[dev(2)], None);
    let new_head_mint_by_removed = token_mint(&c, &remove_c, 0x33, 0x34, &[dev(2)], None);
    insert_all(&mut led, &[old_head_mint, new_head_mint_by_removed]);
    let state = live(&led, T0);
    assert!(state.snapshot.tokens.is_empty());
    assert!(state
        .rejected_ops
        .values()
        .any(|reason| reason == "admin_required"));
}

#[test]
fn duplicate_and_wrong_group_records_are_handled() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a], &[&a]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 5, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 5);
    insert_all(
        &mut led,
        &[inv.clone(), inv.clone(), add.clone(), add.clone()],
    );
    let state = live(&led, T0 + 100);
    assert_eq!(state.invites.len(), 1);
    assert_eq!(state.applied_ops.len(), 2);
    assert!(state.snapshot.members.contains(&dev(2)));

    // Replaying a valid fence copy is idempotent.
    let bump = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    ledger_insert(&mut led, bump.clone());
    ledger_insert(&mut led, bump.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, bump.id);

    // Unknown future operation kinds are retained/ignored (design §6.1), not applied:
    // they are valid records but change no state.
    let unknown_kind = OpRecord::sign(&a, &g.group_id, &bump.id, &[], json!({"kind": "future_op"}))
        .expect("unknown future op kind is retained");
    led.insert_op(unknown_kind.clone())
        .expect("insert unknown kind");
    let state = live(&led, T0 + 100);
    assert!(state.ignored_ops.contains(&unknown_kind.id));

    // A record from another group is refused at insertion rather than stored.
    let other_group = "77".repeat(32);
    let wrong_op = OpRecord::sign(
        &a,
        &other_group,
        &g.id,
        &[],
        json!({"kind": "rename", "name": "Other"}),
    )
    .expect("signed");
    assert_eq!(
        led.insert_op(wrong_op).expect_err("wrong group").code,
        "wrong_group"
    );
    let mut wrong_fence = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    wrong_fence.group_id = other_group;
    wrong_fence.id = wrong_fence.compute_id().expect("id");
    sign_admin_entries(&mut wrong_fence, &[&a]);
    assert_eq!(
        led.insert_fence(wrong_fence).expect_err("wrong group").code,
        "wrong_group"
    );
}

#[test]
fn concurrent_two_admin_leaves_cannot_produce_zero_admins() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a, &b]);
    let leave_a = fence(
        &g,
        FenceReason::AdminLeave,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&b]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    let leave_b = fence(
        &g,
        FenceReason::AdminLeave,
        T0 + 1,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    let winner = if leave_a.id < leave_b.id {
        leave_a.clone()
    } else {
        leave_b.clone()
    };
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, leave_a);
    ledger_insert(&mut led, leave_b);
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, winner.id);
    assert_eq!(resolved.snapshot.admins.len(), 1);
    assert!(!resolved.snapshot.admins.is_empty());

    // The sole remaining admin cannot leave at the next generation.
    let sole = resolved.head.clone();
    let remaining = resolved.snapshot.admins[0].clone();
    let mut led = ledger(g);
    ledger_insert(&mut led, winner.clone());
    let next = fence(
        &sole,
        FenceReason::AdminLeave,
        T0 + 2,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a, &b]),
            3,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    ledger_insert(&mut led, next);
    assert_eq!(led.resolve().expect("resolve").head.id, winner.id);
    assert!(resolved.snapshot.admins.contains(&remaining));
}

fn rng_next(state: &mut u64) -> u64 {
    let mut value = *state;
    value ^= value << 13;
    value ^= value >> 7;
    value ^= value << 17;
    *state = value;
    value
}

type JsonMutation = Box<dyn Fn(&mut serde_json::Value)>;

fn shuffled<T: Clone>(items: &[T], seed: u64) -> Vec<T> {
    let mut out = items.to_vec();
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut index = out.len();
    while index > 1 {
        index -= 1;
        let pick = (rng_next(&mut state) % (index as u64 + 1)) as usize;
        out.swap(index, pick);
    }
    out
}

#[test]
fn insertion_order_does_not_change_live_state_or_chain_resolution() {
    let (a, b, c, d, e) = (key(1), key(2), key(3), key(4), key(5));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let inv = invite(&a, &g, &[], 77, T0 + 600_000, None);
    let add_d = add_member(&a, &d, &g, &inv, 77);
    let add_e = add_member(&a, &e, &g, &inv, 77);
    let mint = token_mint(&a, &g, 0x41, 0x42, &[dev(4)], None);
    let rename_one = rename_op(&a, &g, &[], "One");
    let rename_two = rename_op(&a, &g, &[], "Two");
    let rename_final = rename_op(
        &a,
        &g,
        &[rename_one.id.clone(), rename_two.id.clone()],
        "Final",
    );
    let ops = vec![
        inv,
        add_d,
        add_e,
        mint,
        rename_one,
        rename_two,
        rename_final,
    ];
    let baseline = {
        let mut led = ledger(g.clone());
        insert_all(&mut led, &ops);
        format!("{:?}", live(&led, T0 + 500))
    };
    // Sorted, reversed and 30 deterministic shuffles must produce byte-identical live state.
    let mut orders: Vec<Vec<OpRecord>> = vec![ops.clone(), ops.iter().rev().cloned().collect()];
    for seed in 1..=30 {
        orders.push(shuffled(&ops, seed));
    }
    for order in orders {
        let mut led = ledger(g.clone());
        insert_all(&mut led, &order);
        assert_eq!(format!("{:?}", live(&led, T0 + 500)), baseline);
    }

    // Chain resolution is also independent of arrival order, including competing fences at
    // generation 1, a descendant of one branch, and an anchor recovery fence.
    let f1 = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &b, &c]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    let f2 = fence(
        &f1,
        FenceReason::EpochBump,
        T0 + 1,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &b, &c]),
            3,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    let f3 = fence(
        &g,
        FenceReason::EpochBump,
        T0 + 2,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &b, &c]),
            4,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    let mut recovery = fence(
        &g,
        FenceReason::Recovery,
        T0 + 3,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &c]),
            5,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[],
    );
    sign_anchor(&mut recovery, &anchor());

    let admin_only = [f1.clone(), f2.clone(), f3.clone()];
    let mut expected_admin: Option<String> = None;
    for seed in 0..16u64 {
        let order = if seed == 0 {
            admin_only.to_vec()
        } else {
            shuffled(&admin_only, seed)
        };
        let mut led = ledger(g.clone());
        for record in order {
            ledger_insert(&mut led, record);
        }
        let head = led.resolve().expect("resolve").head.id;
        match &expected_admin {
            Some(expected) => assert_eq!(&head, expected),
            None => expected_admin = Some(head),
        }
    }

    let with_recovery = [f1, f2, f3, recovery.clone()];
    for seed in 0..24u64 {
        let order = if seed == 0 {
            with_recovery.to_vec()
        } else {
            shuffled(&with_recovery, seed)
        };
        let mut led = ledger(g.clone());
        for record in order {
            ledger_insert(&mut led, record);
        }
        let resolved = led.resolve().expect("resolve");
        assert_eq!(resolved.head.id, recovery.id);
        assert_eq!(resolved.snapshot.admins, ids(&[&a, &c]));
        assert_eq!(resolved.chain.len(), 2);
    }
}

#[test]
fn random_operation_sequences_preserve_invariants_and_replay_identically() {
    let pool = [key(1), key(2), key(3), key(4), key(5), key(6)];
    let now = T0 + 10_000;
    for seed in 1..=8u64 {
        let g = genesis(
            "Local",
            &[&pool[0], &pool[1], &pool[2], &pool[3]],
            &[&pool[0], &pool[1], &pool[2]],
        );
        let mut rng = seed.wrapping_mul(0x2545_f491_4f6c_dd1d) | 1;
        let mut ops: Vec<OpRecord> = Vec::new();
        let mut known_invites: Vec<(String, u32)> = Vec::new();
        let mut known_tokens: Vec<String> = Vec::new();
        let mut ledger_under_test = ledger(g.clone());
        for step in 0..60u64 {
            let pick = rng_next(&mut rng);
            let author = &pool[(pick % pool.len() as u64) as usize];
            let token_id = format!("{:02x}", (step % 200) + 1).repeat(32);
            let token_hash = format!("{:02x}", (step % 200) + 101).repeat(32);
            let record = match pick % 9 {
                0 => {
                    let expires = now + 60_000 + (rng_next(&mut rng) % 300_000);
                    let code_number = step as u32 + 1;
                    let op = invite(author, &g, &[], code_number, expires, None);
                    known_invites.push((op.id.clone(), code_number));
                    op
                }
                1 => {
                    let (invite_id, code_number) = known_invites
                        .get((rng_next(&mut rng) as usize) % known_invites.len().max(1))
                        .cloned()
                        .unwrap_or_else(|| (hid(0xaa), 0));
                    let witness = witness(&pool[0], &g, &invite_id, code_number, author);
                    OpRecord::sign(
                        author,
                        &g.group_id,
                        &g.id,
                        std::slice::from_ref(&invite_id),
                        json!({
                            "kind": "member_add",
                            "invite_id": invite_id,
                            "witness": witness,
                        }),
                    )
                    .expect("member add")
                }
                2 | 3 => {
                    let mut devices = vec![dev(((rng_next(&mut rng) % 6) + 1) as u8)];
                    if rng_next(&mut rng).is_multiple_of(2) {
                        devices.push(dev(((rng_next(&mut rng) % 6) + 1) as u8));
                    }
                    devices.sort();
                    devices.dedup();
                    known_tokens.push(token_id.clone());
                    op(
                        author,
                        &g,
                        &[],
                        json!({
                            "kind": "token_mint",
                            "token_id": token_id,
                            "name": format!("T{step}"),
                            "token_hash": token_hash,
                            "device_ids": devices,
                            "tools": ["files.read"],
                            "allow_destructive": false,
                            "expires_at_ms": null,
                        }),
                    )
                }
                4 => {
                    let target = known_tokens
                        .get((rng_next(&mut rng) as usize) % known_tokens.len().max(1))
                        .cloned()
                        .unwrap_or_else(|| hid(0xee));
                    token_revoke(author, &g, &target, &[])
                }
                5 => remove_member(author, &g, &dev(((rng_next(&mut rng) % 6) + 1) as u8)),
                6 => op(author, &g, &[], json!({"kind": "leave"})),
                7 => rename_op(author, &g, &[], &format!("Name{step}")),
                _ => {
                    let target = known_invites
                        .get((rng_next(&mut rng) as usize) % known_invites.len().max(1))
                        .map(|(id, _)| id.clone())
                        .unwrap_or_else(|| hid(0xdd));
                    op(
                        author,
                        &g,
                        &[],
                        json!({"kind": "invite_revoke", "invite_id": target}),
                    )
                }
            };
            ops.push(record.clone());
            ledger_under_test
                .insert_op(record)
                .expect("insert random op");
            if step % 10 == 9 {
                let state = live(&ledger_under_test, now);
                state
                    .snapshot
                    .validate_shape()
                    .expect("live shape invariant");
                assert!(state.snapshot.members.len() <= 16);
                assert!(state.snapshot.tokens.len() + state.snapshot.revocations.len() <= 64);
                assert!(state
                    .snapshot
                    .admins
                    .iter()
                    .all(|admin| state.snapshot.members.contains(admin)));
                let live_invites = state
                    .invites
                    .values()
                    .filter(|invite| {
                        invite.used_by.is_none()
                            && invite.consumed_by.is_none()
                            && !invite.revoked
                            && invite.expires_at_ms > now
                    })
                    .count();
                assert!(live_invites <= 16);
            }
        }
        let baseline = format!("{:?}", live(&ledger_under_test, now));
        let mut reversed = ledger(g.clone());
        for record in ops.iter().rev() {
            reversed.insert_op(record.clone()).expect("replay op");
        }
        assert_eq!(format!("{:?}", live(&reversed, now)), baseline);
    }
}

#[test]
fn malformed_records_are_refused_without_panicking() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a]);
    let valid_op = invite(&a, &g, &[], 1, T0 + 600_000, None);
    let mut led = ledger(g.clone());
    insert_all(&mut led, std::slice::from_ref(&valid_op));

    // Byte-level truncations and bit flips of serialized records never panic a parser.
    let fence_bytes = serde_json::to_vec(&g).expect("fence json");
    let op_bytes = serde_json::to_vec(&valid_op).expect("op json");
    for length in 0..fence_bytes.len() {
        if let Ok(parsed) = serde_json::from_slice::<FenceRecord>(&fence_bytes[..length]) {
            let _ = parsed.verify_envelope();
        }
    }
    for length in 0..op_bytes.len() {
        if let Ok(parsed) = serde_json::from_slice::<OpRecord>(&op_bytes[..length]) {
            let _ = parsed.verify_envelope();
        }
    }
    for position in 0..fence_bytes.len() {
        let mut mutated = fence_bytes.clone();
        mutated[position] ^= 0x5a;
        let parsed = serde_json::from_slice::<FenceRecord>(&mutated);
        if let Ok(parsed) = parsed {
            if parsed.verify_envelope().is_ok() {
                let _ = Ledger::new(parsed);
            }
        }
    }
    for position in 0..op_bytes.len() {
        let mut mutated = op_bytes.clone();
        mutated[position] ^= 0x5a;
        if let Ok(parsed) = serde_json::from_slice::<OpRecord>(&mutated) {
            if parsed.verify_envelope().is_ok() {
                let _ = led.insert_op(parsed);
            }
        }
    }

    // Field-level attacks: wrong kind/version/ids, bad snapshot, stripped signatures, and
    // unknown fields are all refused by deny_unknown_fields or envelope validation.
    let value = serde_json::to_value(&g).expect("genesis value");
    let mutations: Vec<JsonMutation> = vec![
        Box::new(|value| value["v"] = json!(2)),
        Box::new(|value| value["generation"] = json!(1)),
        Box::new(|value| value["group_id"] = json!("zz")),
        Box::new(|value| value["snapshot"]["admins"] = json!([])),
        Box::new(|value| value["snapshot"]["members"] = json!([dev(2)])),
        Box::new(|value| value["signatures"] = json!([])),
        Box::new(|value| value["signatures"][0]["sig"] = json!("00")),
        Box::new(|value| value["extra"] = json!(true)),
        Box::new(|value| value["reason"] = json!("recovery")),
    ];
    for mutate in &mutations {
        let mut changed = value.clone();
        mutate(&mut changed);
        let parsed = serde_json::from_value::<FenceRecord>(changed);
        if let Ok(parsed) = parsed {
            assert!(
                Ledger::new(parsed).is_err(),
                "mutated genesis must not validate"
            );
        }
    }
    let value = serde_json::to_value(&valid_op).expect("op value");
    let op_mutations: Vec<JsonMutation> = vec![
        Box::new(|value| value["payload"]["kind"] = json!("unknown")),
        Box::new(|value| value["payload"]["extra"] = json!(1)),
        Box::new(|value| value["payload"]["expires_at_ms"] = json!(1.5)),
        Box::new(|value| value["author"] = json!("zz")),
        Box::new(|value| value["parents"] = json!([hid(0x44)])),
        Box::new(|value| value["sig"] = json!("00")),
        Box::new(|value| value["id"] = json!(hid(0x55))),
    ];
    for mutate in &op_mutations {
        let mut changed = value.clone();
        mutate(&mut changed);
        let parsed = serde_json::from_value::<OpRecord>(changed);
        if let Ok(parsed) = parsed {
            assert!(
                parsed.verify_envelope().is_err(),
                "mutated operation must not verify"
            );
        }
    }
}

#[test]
fn ops_included_in_retracted_fences_are_not_replayed_live() {
    let (a, b, c, d) = (key(1), key(2), key(3), key(4));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let inv = invite(&a, &g, &[], 31, T0 + 600_000, None);
    let add = add_member(&a, &d, &g, &inv, 31);

    // F1 is a valid epoch_bump fence that includes (and consumes) the invite and join.
    let f1 = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c, &d]),
            &ids(&[&a, &b, &c]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![inv.id.clone(), add.id.clone()],
        &[&a, &b],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv.clone(), add.clone()]);
    ledger_insert(&mut led, f1.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, f1.id);
    assert!(live(&led, T0 + 100).snapshot.members.contains(&dev(4)));

    // A mint derived from F1 applies live while F1 is canonical.
    let derived = token_mint(&a, &f1, 0x51, 0x52, &[dev(4)], None);
    insert_all(&mut led, std::slice::from_ref(&derived));
    assert_eq!(live(&led, T0 + 100).snapshot.tokens.len(), 1);

    // F2 conflicts at generation 1 (different eligible set: A\{c} vs A): the chain stays
    // at the previous fence. F1's included ops and F1-derived ops must not be replayed live.
    let f2 = fence(
        &g,
        FenceReason::AdminRemove,
        T0 + 1,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &b]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a, &b],
    );
    ledger_insert(&mut led, f2);
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, g.id);
    let mut expected_consumed = vec![inv.id.clone(), add.id.clone()];
    expected_consumed.sort();
    assert_eq!(resolved.consumed_ops, expected_consumed);
    let state = live(&led, T0 + 100);
    assert!(!state.snapshot.members.contains(&dev(4)));
    assert!(state.invites.is_empty());
    assert!(state.snapshot.tokens.is_empty());
    assert!(state.applied_ops.is_empty());
    assert_eq!(state.consumed_ops, expected_consumed);

    // An invalid fence citing the same ops does not consume them: only valid fences do.
    let invalid = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c, &d]),
            &ids(&[&a, &b, &c]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![inv.id.clone(), add.id.clone()],
        &[&a],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv.clone(), add.clone()]);
    ledger_insert(&mut led, invalid);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
    assert!(live(&led, T0 + 100).snapshot.members.contains(&dev(4)));

    // Anchor recovery at the same generation wins and still leaves the old operations
    // behind: d is not re-admitted unless the anchor says so.
    let mut recovery = fence(
        &g,
        FenceReason::Recovery,
        T0 + 2,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &b]),
            3,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[],
    );
    sign_anchor(&mut recovery, &anchor());
    let mut led = ledger(g);
    insert_all(&mut led, &[inv, add]);
    ledger_insert(&mut led, f1);
    ledger_insert(&mut led, recovery.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, recovery.id);
    assert!(!live(&led, T0 + 100).snapshot.members.contains(&dev(4)));
}

#[test]
fn pending_operation_parent_and_invite_code_shape_are_enforced() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a], &[&a]);
    let inv = invite(&a, &g, &[], 41, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 41);
    let mut led = ledger(g.clone());
    led.insert_op(add.clone()).expect("insert child first");
    let state = live(&led, T0 + 100);
    assert!(state.pending_ops.contains(&add.id));
    assert!(!state.snapshot.members.contains(&dev(2)));
    led.insert_op(inv).expect("insert parent");
    let state = live(&led, T0 + 100);
    assert!(state.snapshot.members.contains(&dev(2)));
    assert!(state.pending_ops.is_empty());

    // A witness must be signed by a current admin (non-admin/forged witnesses are refused
    // and do not consume the invite).
    let real_invite = invite(&a, &g, &[], 41, T0 + 600_000, None);
    let non_admin_witness = sign_invite_witness(
        &b,
        &g.group_id,
        &g.id,
        &real_invite.id,
        &invite_code_hash(&code(41)),
        &dev(3),
    )
    .expect("witness");
    let forged = op(
        &c,
        &g,
        std::slice::from_ref(&real_invite.id),
        json!({
            "kind": "member_add",
            "invite_id": real_invite.id,
            "witness": non_admin_witness,
        }),
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[real_invite.clone(), forged.clone()]);
    let state = live(&led, T0 + 100);
    assert!(!state.snapshot.members.contains(&dev(3)));
    assert_eq!(
        state.rejected_ops.get(&forged.id).map(String::as_str),
        Some("invalid_witness")
    );
    assert!(state
        .invites
        .get(&real_invite.id)
        .expect("invite")
        .is_live(T0 + 100));

    // A valid witness signature with a mismatched device binding is refused as well.
    let c_witness = super::model::sign_invite_witness(
        &a,
        &g.group_id,
        &g.id,
        &real_invite.id,
        &invite_code_hash(&code(41)),
        &dev(2),
    )
    .expect("witness for b");
    let wrong_device = op(
        &c,
        &g,
        std::slice::from_ref(&real_invite.id),
        json!({
            "kind": "member_add",
            "invite_id": real_invite.id,
            "witness": c_witness,
        }),
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[real_invite.clone(), wrong_device.clone()]);
    let state = live(&led, T0 + 100);
    assert!(!state.snapshot.members.contains(&dev(3)));
    assert_eq!(
        state.rejected_ops.get(&wrong_device.id).map(String::as_str),
        Some("invalid_witness")
    );
    assert!(state
        .invites
        .get(&real_invite.id)
        .expect("invite")
        .is_live(T0 + 100));

    // The right witness admits b and uses the invite.
    let add_b = add_member(&a, &b, &g, &real_invite, 41);
    insert_all(&mut led, &[add_b]);
    assert!(live(&led, T0 + 100).snapshot.members.contains(&dev(2)));
}

#[test]
fn snapshot_shape_refuses_duplicate_revocation_hashes() {
    let a = key(1);
    let g = genesis("Local", &[&a], &[&a]);
    let mut bad = g;
    bad.snapshot = snapshot(
        "Local",
        &ids(&[&a]),
        &ids(&[&a]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        vec![
            TokenRevocation {
                token_id: hid(0x11),
                token_hash: hid(0x99),
                expires_at_ms: None,
            },
            TokenRevocation {
                token_id: hid(0x12),
                token_hash: hid(0x99),
                expires_at_ms: None,
            },
        ],
    );
    bad.group_id = bad.derive_group_id().expect("group id");
    bad.id = bad.compute_id().expect("id");
    let error = Ledger::new(bad).expect_err("duplicate revocation hashes are refused");
    assert_eq!(error.code, "duplicate_token_hash");
}

// ---------------------------------------------------------------------------
// R1 — admin removal/leave can remove membership in the same fence
// ---------------------------------------------------------------------------

#[test]
fn admin_remove_can_drop_membership_in_the_same_fence() {
    let (a, b, c, d) = (key(1), key(2), key(3), key(4));
    // A=3: remove c from admins and omit c from members (no op).
    let g = genesis("Local", &[&a, &b, &c, &d], &[&a, &b, &c]);
    let removed_snap = snapshot(
        "Local",
        &ids(&[&a, &b, &d]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let omit = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        removed_snap.clone(),
        vec![],
        &[&a, &b],
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, omit.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, omit.id, "omission is accepted");
    assert_eq!(resolved.snapshot.members, ids(&[&a, &b, &d]));
    assert!(!resolved.snapshot.admins.contains(&dev(3)));

    // A=3 with an included member_remove(c) op.
    let remove_c = remove_member(&a, &g, &dev(3));
    let with_op = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        removed_snap.clone(),
        vec![remove_c.id.clone()],
        &[&a, &b],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[remove_c]);
    ledger_insert(&mut led, with_op.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(
        resolved.head.id, with_op.id,
        "member_remove(target) is accepted"
    );
    assert!(!resolved.snapshot.members.contains(&dev(3)));
    assert!(!resolved.snapshot.admins.contains(&dev(3)));

    // Target c's signature does not count: a alone is refused, even with the op.
    let remove_c = remove_member(&a, &g, &dev(3));
    let one_only = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        removed_snap.clone(),
        vec![remove_c.id.clone()],
        &[&a],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[remove_c]);
    ledger_insert(&mut led, one_only);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // Snapshot mutation: omitting another member (d) without an op is caught.
    let extra_omitted = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let bad = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        extra_omitted,
        vec![],
        &[&a, &b],
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, bad);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // Snapshot mutation: adding a member via a member_add op but omitting it is caught.
    let inv = invite(&a, &g, &[], 0x1a, T0 + 600_000, None);
    let add_d = add_member(&a, &d, &g, &inv, 0x1a);
    let bad_add = fence(
        &g,
        FenceReason::AdminRemove,
        T0,
        removed_snap.clone(),
        vec![inv.id.clone(), add_d.id.clone()],
        &[&a, &b],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv, add_d]);
    ledger_insert(&mut led, bad_add);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // A=4: removing d (admin+member) needs a,b,c; a+b is refused.
    let g4 = genesis("Local", &[&a, &b, &c, &d], &[&a, &b, &c, &d]);
    let snap4 = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b, &c]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let ok4 = fence(
        &g4,
        FenceReason::AdminRemove,
        T0,
        snap4.clone(),
        vec![],
        &[&a, &b, &c],
    );
    let mut led = ledger(g4.clone());
    ledger_insert(&mut led, ok4.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, ok4.id);
    let bad4 = fence(&g4, FenceReason::AdminRemove, T0, snap4, vec![], &[&a, &b]);
    let mut led = ledger(g4.clone());
    ledger_insert(&mut led, bad4);
    assert_eq!(led.resolve().expect("resolve").head.id, g4.id);

    // A=2: removing an admin is anchor-only, with or without member removal.
    let g2 = genesis("Local", &[&a, &b], &[&a, &b]);
    let snap2 = snapshot(
        "Local",
        &ids(&[&a]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    for with_member_op in [false, true] {
        let mut led = ledger(g2.clone());
        let mut ops = Vec::new();
        if with_member_op {
            let remove_b = remove_member(&a, &g2, &dev(2));
            ops.push(remove_b.id.clone());
            insert_all(&mut led, &[remove_b]);
        }
        let f = fence(&g2, FenceReason::AdminRemove, T0, snap2.clone(), ops, &[&a]);
        ledger_insert(&mut led, f);
        assert_eq!(
            led.resolve().expect("resolve").head.id,
            g2.id,
            "A=2 admin removal is anchor-only (member op: {with_member_op})"
        );
    }
}

#[test]
fn admin_leave_can_drop_membership_and_rejects_coercive_removal() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let leaving = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    // c leaves from admins and members, target omitted, leaver + one other sign.
    let omit = fence(
        &g,
        FenceReason::AdminLeave,
        T0,
        leaving.clone(),
        vec![],
        &[&a, &c],
    );
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, omit.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, omit.id);
    assert!(!resolved.snapshot.members.contains(&dev(3)));
    assert_eq!(resolved.snapshot.admins, ids(&[&a, &b]));

    // Same with the leaver's own `leave` op included.
    let leave = op(&c, &g, &[], json!({"kind": "leave"}));
    let with_op = fence(
        &g,
        FenceReason::AdminLeave,
        T0,
        leaving.clone(),
        vec![leave.id.clone()],
        &[&a, &c],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[leave]);
    ledger_insert(&mut led, with_op.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, with_op.id);
    assert!(!led
        .resolve()
        .expect("resolve")
        .snapshot
        .members
        .contains(&dev(3)));

    // A coercive member_remove(target) cannot express admin leave.
    let remove_c = remove_member(&a, &g, &dev(3));
    let coercive = fence(
        &g,
        FenceReason::AdminLeave,
        T0,
        leaving.clone(),
        vec![remove_c.id.clone()],
        &[&a, &c],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[remove_c]);
    ledger_insert(&mut led, coercive);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // The leaver's signature is required for admin_leave.
    let unsigned_leave = fence(&g, FenceReason::AdminLeave, T0, leaving, vec![], &[&a]);
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, unsigned_leave);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
}

#[test]
fn admin_remove_without_member_removal_still_demotes_and_keeps_quorum() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let demoted = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let f = fence(&g, FenceReason::AdminRemove, T0, demoted, vec![], &[&a, &b]);
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, f.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, f.id);
    assert!(
        resolved.snapshot.members.contains(&dev(3)),
        "demotion keeps membership"
    );
    assert!(!resolved.snapshot.admins.contains(&dev(3)));
}

// ---------------------------------------------------------------------------
// R2 — pending/rejected revokes never veto; applied concurrent revokes win
// ---------------------------------------------------------------------------

#[test]
fn pending_invite_and_token_revokes_do_not_veto_valid_operations() {
    let (a, b) = (key(1), key(2));
    // Applied invite + member.add, then an orphan (missing-parent) invite_revoke.
    let g = genesis("Local", &[&a], &[&a]);
    let inv = invite(&a, &g, &[], 0x51, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 0x51);
    let orphan_revoke = op(
        &a,
        &g,
        &[hid(0xee)],
        json!({"kind": "invite_revoke", "invite_id": inv.id}),
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv.clone(), add.clone()]);
    assert!(live(&led, T0 + 100).snapshot.members.contains(&dev(2)));
    insert_all(&mut led, std::slice::from_ref(&orphan_revoke));
    let state = live(&led, T0 + 100);
    assert!(
        state.snapshot.members.contains(&dev(2)),
        "a pending orphan revoke must not retract an applied member"
    );
    assert!(state.pending_ops.contains(&orphan_revoke.id));
    assert!(state
        .invites
        .get(&inv.id)
        .expect("invite")
        .used_by
        .is_some());

    // Arrival order does not matter: orphan inserted before the invite+add.
    let mut led = ledger(g.clone());
    insert_all(&mut led, std::slice::from_ref(&orphan_revoke));
    insert_all(&mut led, &[inv.clone(), add.clone()]);
    let state = live(&led, T0 + 100);
    assert!(state.snapshot.members.contains(&dev(2)));
    assert!(state
        .invites
        .get(&inv.id)
        .expect("invite")
        .used_by
        .is_some());
    assert!(state.pending_ops.contains(&orphan_revoke.id));

    // Pending orphan token_revoke does not veto a minted token.
    let g3 = genesis("Local", &[&a], &[&a]);
    let mint = token_mint(&a, &g3, 0x61, 0x62, &[dev(1)], None);
    let orphan_token_revoke = op(
        &a,
        &g3,
        &[hid(0xef)],
        json!({"kind": "token_revoke", "token_id": hid(0x61)}),
    );
    let mut led = ledger(g3.clone());
    insert_all(&mut led, &[mint.clone(), orphan_token_revoke.clone()]);
    let state = live(&led, T0 + 100);
    assert_eq!(
        state.snapshot.tokens.len(),
        1,
        "pending token revoke must not retract"
    );
    assert!(state.pending_ops.contains(&orphan_token_revoke.id));
    assert!(state.rejected_ops.is_empty());
}

#[test]
fn rejected_revokes_do_not_veto_valid_operations() {
    let (a, b) = (key(1), key(2));
    // Rejected revoke whose parent is a rejected non-admin invite.
    let g = genesis("Local", &[&a], &[&a]);
    let bad_parent = invite(&b, &g, &[], 0x52, T0 + 600_000, None); // non-admin -> rejected
    let inv = invite(&a, &g, &[], 0x53, T0 + 600_000, None);
    let add_b = add_member(&a, &b, &g, &inv, 0x53);
    let rejected_revoke = op(
        &a,
        &g,
        std::slice::from_ref(&bad_parent.id),
        json!({"kind": "invite_revoke", "invite_id": inv.id}),
    );
    let mut led = ledger(g.clone());
    insert_all(
        &mut led,
        &[bad_parent, rejected_revoke.clone(), inv.clone(), add_b],
    );
    let state = live(&led, T0 + 100);
    assert!(
        state.snapshot.members.contains(&dev(2)),
        "a rejected revoke must not retract the invite or member.add"
    );
    assert!(state
        .invites
        .get(&inv.id)
        .expect("invite")
        .used_by
        .is_some());
    assert!(state
        .rejected_ops
        .get(&rejected_revoke.id)
        .is_some_and(|reason| reason.starts_with("parent_rejected")));

    // Rejected token_revoke: parent rejected, mint still applies.
    let g2 = genesis("Local", &[&a], &[&a]);
    let bad_parent = invite(&b, &g2, &[], 0x54, T0 + 600_000, None);
    let mint = token_mint(&a, &g2, 0x63, 0x64, &[dev(1)], None);
    let rejected_token_revoke = op(
        &a,
        &g2,
        std::slice::from_ref(&bad_parent.id),
        json!({"kind": "token_revoke", "token_id": hid(0x63)}),
    );
    let mut led = ledger(g2.clone());
    insert_all(
        &mut led,
        &[bad_parent, rejected_token_revoke.clone(), mint.clone()],
    );
    let state = live(&led, T0 + 100);
    assert_eq!(state.snapshot.tokens.len(), 1);
    assert!(state
        .rejected_ops
        .get(&rejected_token_revoke.id)
        .is_some_and(|reason| reason.starts_with("parent_rejected")));

    // A rejected orphan revoke (parent missing -> pending) plus a valid concurrent
    // revoke: the valid revoke still wins, the orphan is merely pending.
    let g3 = genesis("Local", &[&a], &[&a]);
    let inv3 = invite(&a, &g3, &[], 0x55, T0 + 600_000, None);
    let add3 = add_member(&a, &b, &g3, &inv3, 0x55);
    let orphan = op(
        &a,
        &g3,
        &[hid(0xed)],
        json!({"kind": "invite_revoke", "invite_id": inv3.id}),
    );
    let concurrent = op(
        &a,
        &g3,
        &[],
        json!({"kind": "invite_revoke", "invite_id": inv3.id}),
    );
    let mut led = ledger(g3);
    insert_all(
        &mut led,
        &[inv3.clone(), add3, orphan.clone(), concurrent.clone()],
    );
    let state = live(&led, T0 + 100);
    assert!(!state.snapshot.members.contains(&dev(2)));
    assert!(state.pending_ops.contains(&orphan.id));
    assert!(state.invites.is_empty() || state.invites.values().all(|i| !i.is_live(T0 + 100)));
}

#[test]
fn applied_concurrent_revoke_still_wins_over_create_and_add() {
    let (a, b) = (key(1), key(2));
    // Invite + add + concurrent revoke: revoke wins, no member and no live invite.
    let g = genesis("Local", &[&a], &[&a]);
    let inv = invite(&a, &g, &[], 0x56, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 0x56);
    let revoke = op(
        &a,
        &g,
        &[],
        json!({"kind": "invite_revoke", "invite_id": inv.id}),
    );
    let mut led = ledger(g);
    insert_all(&mut led, &[inv, add, revoke]);
    let state = live(&led, T0 + 100);
    assert!(!state.snapshot.members.contains(&dev(2)));
    assert!(state.invites.values().all(|i| !i.is_live(T0 + 100)));

    // Concurrent token mint + token_revoke: revoke wins, no token becomes active. The mint
    // applies in the no-veto pre-pass and the revoke removes it, leaving its tombstone; the
    // already-applied revoke must not veto its own target (B2). A re-mint is refused.
    let g2 = genesis("Local", &[&a, &b], &[&a]);
    let mint = token_mint(&a, &g2, 0x57, 0x58, &[dev(2)], None);
    let revoke = token_revoke(&a, &g2, &hid(0x57), &[]);
    let mut led = ledger(g2.clone());
    insert_all(&mut led, &[mint, revoke.clone()]);
    let state = live(&led, T0 + 100);
    assert!(state.snapshot.tokens.is_empty());
    assert_eq!(
        state.snapshot.revocations,
        vec![TokenRevocation {
            token_id: hid(0x57),
            token_hash: hid(0x58),
            expires_at_ms: None,
        }]
    );
    // A distinct re-mint op with the same id/hash, causally after the revoke (a different
    // expiry gives it a different record id; an identical op would be deduplicated by
    // insert_op, and a concurrent one could race the revoke). It is refused token_revoked.
    let remint = op(
        &a,
        &g2,
        std::slice::from_ref(&revoke.id),
        json!({
            "kind": "token_mint",
            "token_id": hid(0x57),
            "name": "test-token",
            "token_hash": hid(0x58),
            "device_ids": [dev(2)],
            "tools": ["files.read"],
            "allow_destructive": false,
            "expires_at_ms": Some(T0 + 900_000u64),
        }),
    );
    insert_all(&mut led, std::slice::from_ref(&remint));
    let state = live(&led, T0 + 100);
    assert_eq!(
        state.rejected_ops.get(&remint.id).map(String::as_str),
        Some("token_revoked")
    );
    assert!(state.snapshot.tokens.is_empty());
}

// ---------------------------------------------------------------------------
// R3 — invite witness, rejected attempt consumes, replay/forgery refusal
// ---------------------------------------------------------------------------

#[test]
fn rejected_member_add_consumes_the_invite_and_blocks_fresh_redemption() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b], &[&a]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 0x2a, T0 + 600_000, None);
    // Existing member b presents a valid witness; the add is rejected already_member.
    let bad = add_member(&a, &b, &g, &inv, 0x2a);
    insert_all(&mut led, &[inv.clone(), bad.clone()]);
    let state = live(&led, T0 + 1_000);
    assert!(!state.snapshot.members.contains(&dev(3)));
    assert_eq!(
        state.rejected_ops.get(&bad.id).map(String::as_str),
        Some("already_member")
    );
    let view = state.invites.get(&inv.id).expect("invite view");
    assert_eq!(view.used_by, None);
    assert_eq!(view.consumed_by.as_deref(), Some(bad.id.as_str()));
    assert_eq!(view.consumed_reason.as_deref(), Some("already_member"));
    assert!(!view.is_live(T0 + 1_000));

    // A fresh device c with a valid witness cannot redeem the consumed invite.
    let fresh = add_member(&a, &c, &g, &inv, 0x2a);
    insert_all(&mut led, std::slice::from_ref(&fresh));
    let state = live(&led, T0 + 1_000);
    assert!(!state.snapshot.members.contains(&dev(3)));
    assert_eq!(
        state.rejected_ops.get(&fresh.id).map(String::as_str),
        Some("invite_consumed")
    );
    assert_eq!(
        state.invites.get(&inv.id).and_then(|v| v.used_by.clone()),
        None
    );

    // Replaying the rejected attempt cannot admit b or revive the invite.
    let mut replay = ledger(g.clone());
    insert_all(&mut replay, &[inv.clone(), bad.clone(), bad.clone(), fresh]);
    let state = live(&replay, T0 + 1_000);
    assert!(!state.snapshot.members.contains(&dev(3)));
    assert_eq!(state.applied_ops, vec![inv.id.clone()]);

    // No raw invite code ever appears in a replicated record: only the hash (invite)
    // and the admin witness (member.add).
    let code_string = code(0x2a);
    let serialized = serde_json::to_string(&led.ops()).expect("ops json");
    assert!(!serialized.contains(&code_string));
    assert!(!serialized.contains("\"code\":"));
    assert!(serialized.contains("witness"));
    assert!(serialized.contains(&invite_code_hash(&code_string)));
}

#[test]
fn witness_forgery_and_binding_are_refused() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b], &[&a]);
    let inv = invite(&a, &g, &[], 0x2b, T0 + 600_000, None);
    let code_hash = invite_code_hash(&code(0x2b));

    // Valid witness verifies and binds all fields.
    let good = witness(&a, &g, &inv.id, 0x2b, &c);
    assert!(verify_invite_witness(
        &good,
        &g.group_id,
        &g.id,
        &inv.id,
        &code_hash,
        &dev(3)
    ));
    assert!(!verify_invite_witness(
        &good,
        &g.group_id,
        &g.id,
        &inv.id,
        &code_hash,
        &dev(2)
    ));
    assert!(!verify_invite_witness(
        &good,
        &g.group_id,
        &hid(0x77),
        &inv.id,
        &code_hash,
        &dev(3)
    ));

    // Non-admin witness is refused and leaves the invite live.
    let non_admin =
        sign_invite_witness(&b, &g.group_id, &g.id, &inv.id, &code_hash, &dev(3)).expect("witness");
    let add_non_admin = op(
        &c,
        &g,
        std::slice::from_ref(&inv.id),
        json!({"kind": "member_add", "invite_id": inv.id, "witness": non_admin}),
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv.clone(), add_non_admin.clone()]);
    let state = live(&led, T0 + 100);
    assert_eq!(
        state
            .rejected_ops
            .get(&add_non_admin.id)
            .map(String::as_str),
        Some("invalid_witness")
    );
    assert!(state
        .invites
        .get(&inv.id)
        .expect("invite")
        .is_live(T0 + 100));

    // Forged signature bytes.
    let mut forged = good.clone();
    forged.sig = "00".repeat(64);
    let add_forged = op(
        &c,
        &g,
        std::slice::from_ref(&inv.id),
        json!({"kind": "member_add", "invite_id": inv.id, "witness": forged}),
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv.clone(), add_forged.clone()]);
    let state = live(&led, T0 + 100);
    assert_eq!(
        state.rejected_ops.get(&add_forged.id).map(String::as_str),
        Some("invalid_witness")
    );
    assert!(state
        .invites
        .get(&inv.id)
        .expect("invite")
        .is_live(T0 + 100));

    // A witness for another invite / code hash does not match this invite.
    let other = invite(&a, &g, &[], 0x2c, T0 + 600_000, None);
    let other_hash = invite_code_hash(&code(0x2c));
    let other_witness = sign_invite_witness(&a, &g.group_id, &g.id, &inv.id, &other_hash, &dev(3))
        .expect("witness");
    let add_wrong_hash = op(
        &c,
        &g,
        std::slice::from_ref(&inv.id),
        json!({"kind": "member_add", "invite_id": inv.id, "witness": other_witness}),
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv.clone(), other, add_wrong_hash.clone()]);
    let state = live(&led, T0 + 100);
    assert_eq!(
        state
            .rejected_ops
            .get(&add_wrong_hash.id)
            .map(String::as_str),
        Some("invalid_witness")
    );
    assert!(state
        .invites
        .get(&inv.id)
        .expect("invite")
        .is_live(T0 + 100));

    // The genuine witness still admits c afterwards.
    let add_good = add_member(&a, &c, &g, &inv, 0x2b);
    insert_all(&mut led, &[add_good]);
    assert!(live(&led, T0 + 100).snapshot.members.contains(&dev(3)));
}

// ---------------------------------------------------------------------------
// R5 — compact/tombstone monotonicity and expiry
// ---------------------------------------------------------------------------

#[test]
fn compact_keeps_unexpired_tombstones_and_refuses_remint() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a]);
    // Never-expiring token minted and revoked, then carried by an epoch bump fence.
    let mint = token_mint(&a, &g, 0x31, 0x32, &[dev(2)], None);
    let revoke = token_revoke(&a, &g, &hid(0x31), std::slice::from_ref(&mint.id));
    let tombstone = TokenRevocation {
        token_id: hid(0x31),
        token_hash: hid(0x32),
        expires_at_ms: None,
    };
    let bump_snap = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        vec![tombstone.clone()],
    );
    let bump = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        bump_snap,
        vec![mint.id.clone(), revoke.id.clone()],
        &[&a],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[mint.clone(), revoke.clone()]);
    ledger_insert(&mut led, bump.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, bump.id);
    assert_eq!(
        led.resolve().expect("resolve").snapshot.revocations,
        vec![tombstone.clone()]
    );

    // A compact fence at any later time must keep the never-expiring tombstone.
    let compact_snap = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        vec![tombstone.clone()],
    );
    let compact = fence(
        &bump,
        FenceReason::Compact,
        T0 + 5_000_000,
        compact_snap,
        vec![],
        &[&a],
    );
    ledger_insert(&mut led, compact.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, compact.id, "compact keeps the tombstone");
    assert_eq!(resolved.snapshot.revocations, vec![tombstone.clone()]);
    assert!(resolved.snapshot.tokens.is_empty());

    // Re-minting the same (token_id, token_hash) after compact is refused.
    let remint = token_mint(&a, &compact, 0x31, 0x32, &[dev(2)], None);
    insert_all(&mut led, std::slice::from_ref(&remint));
    let state = live(&led, T0 + 5_000_000);
    assert!(state.snapshot.tokens.is_empty());
    assert_eq!(
        state.rejected_ops.get(&remint.id).map(String::as_str),
        Some("token_revoked")
    );

    // A compact fence that drops the unexpired tombstone is refused.
    let mut bad = ledger(g.clone());
    insert_all(&mut bad, &[mint.clone(), revoke.clone()]);
    ledger_insert(&mut bad, bump.clone());
    let dropper = fence(
        &bump,
        FenceReason::Compact,
        T0 + 5_000_000,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    ledger_insert(&mut bad, dropper);
    assert_eq!(bad.resolve().expect("resolve").head.id, bump.id);
}

#[test]
fn compact_prunes_expired_tombstones_but_keeps_unexpired_ones() {
    let (a, b) = (key(1), key(2));
    let g = genesis("Local", &[&a, &b], &[&a]);
    let expiry = T0 + 100_000;
    let mint = token_mint(&a, &g, 0x41, 0x42, &[dev(2)], Some(expiry));
    let revoke = token_revoke(&a, &g, &hid(0x41), std::slice::from_ref(&mint.id));
    let tombstone = TokenRevocation {
        token_id: hid(0x41),
        token_hash: hid(0x42),
        expires_at_ms: Some(expiry),
    };
    let bump = fence(
        &g,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            vec![tombstone.clone()],
        ),
        vec![mint.id.clone(), revoke.id.clone()],
        &[&a],
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[mint.clone(), revoke.clone()]);
    ledger_insert(&mut led, bump.clone());
    assert_eq!(
        led.resolve().expect("resolve").snapshot.revocations,
        vec![tombstone.clone()]
    );

    // Before expiry: compact keeps the tombstone.
    let keep = fence(
        &bump,
        FenceReason::Compact,
        expiry - 1,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            vec![tombstone.clone()],
        ),
        vec![],
        &[&a],
    );
    let mut before = ledger(g.clone());
    insert_all(&mut before, &[mint.clone(), revoke.clone()]);
    ledger_insert(&mut before, bump.clone());
    ledger_insert(&mut before, keep.clone());
    assert_eq!(before.resolve().expect("resolve").head.id, keep.id);
    assert_eq!(
        before.resolve().expect("resolve").snapshot.revocations,
        vec![tombstone]
    );

    // At/after expiry: compact prunes the tombstone.
    let prune = fence(
        &bump,
        FenceReason::Compact,
        expiry,
        snapshot(
            "Local",
            &ids(&[&a, &b]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    let mut after = ledger(g);
    insert_all(&mut after, &[mint, revoke]);
    ledger_insert(&mut after, bump);
    ledger_insert(&mut after, prune.clone());
    let resolved = after.resolve().expect("resolve");
    assert_eq!(resolved.head.id, prune.id);
    assert!(
        resolved.snapshot.revocations.is_empty(),
        "expired tombstone is pruned"
    );
}

// ---------------------------------------------------------------------------
// R7 — genesis nonce and derived group id
// ---------------------------------------------------------------------------

#[test]
fn genesis_nonce_derives_group_id_and_rejects_caller_chosen_ids() {
    let a = key(1);
    let nonce1 = "11".repeat(32);
    let nonce2 = "22".repeat(32);
    let g1 = build_genesis(
        &[&a],
        "Local",
        &[dev(1)],
        1,
        T0,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        &nonce1,
    )
    .expect("genesis 1");
    let g2 = build_genesis(
        &[&a],
        "Local",
        &[dev(1)],
        1,
        T0,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        &nonce2,
    )
    .expect("genesis 2");
    assert_eq!(derive_group_id(&g1).expect("derive"), g1.group_id);
    assert_eq!(g1.genesis_nonce.as_deref(), Some(nonce1.as_str()));
    assert_ne!(g1.group_id, g2.group_id, "nonce changes group identity");
    assert_ne!(g1.id, g2.id);
    assert!(Ledger::new(g1.clone()).is_ok());

    // Deterministic: same body + nonce yields the same group id and record id.
    let again = build_genesis(
        &[&a],
        "Local",
        &[dev(1)],
        1,
        T0,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        &nonce1,
    )
    .expect("genesis again");
    assert_eq!(again.group_id, g1.group_id);
    assert_eq!(again.id, g1.id);

    // A caller-chosen group id is refused.
    let mut wrong = g1.clone();
    wrong.group_id = gid();
    wrong.id = wrong.compute_id().expect("id");
    sign_admin_entries(&mut wrong, &[&a]);
    assert_eq!(
        Ledger::new(wrong).expect_err("caller-chosen group id").code,
        "bad_group_id"
    );

    // Missing genesis nonce is refused.
    let mut no_nonce = g1.clone();
    no_nonce.genesis_nonce = None;
    no_nonce.group_id = no_nonce.derive_group_id().expect("derive");
    no_nonce.id = no_nonce.compute_id().expect("id");
    sign_admin_entries(&mut no_nonce, &[&a]);
    assert_eq!(
        Ledger::new(no_nonce).expect_err("missing nonce").code,
        "invalid_genesis_nonce"
    );

    // A non-genesis fence must not carry a nonce.
    let mut child = fence(
        &g1,
        FenceReason::EpochBump,
        T0,
        snapshot(
            "Local",
            &ids(&[&a]),
            &ids(&[&a]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[&a],
    );
    child.genesis_nonce = Some(nonce1);
    child.id = child.compute_id().expect("id");
    sign_admin_entries(&mut child, &[&a]);
    let mut led = ledger(g1.clone());
    assert_eq!(
        led.insert_fence(child).expect_err("nonce on child").code,
        "unexpected_genesis_nonce"
    );

    // A genesis without the derived group id cannot be inserted or resolved.
    let mut other = g1.clone();
    other.group_id = gid();
    other.id = other.compute_id().expect("id");
    sign_admin_entries(&mut other, &[&a]);
    assert!(Ledger::new(other).is_err());
}

// ---------------------------------------------------------------------------
// R8 — AdminAdd promotion (Lead-approved ruling A: join-aware promotion)
// ---------------------------------------------------------------------------
//
// A non-recovery admin fence may promote a device that is a current member in the state
// folded from this fence's included operations. Requirements: admin quorum over the
// previous admins, a valid invite/witness plus author-signed `member_add` for the promoted
// device (the member's consent), and the promoted device's `admin_acceptance`. No separate
// `member_acceptances` entry is used by `AdminAdd`; anchor recovery is the only path that
// can add a non-member admin. See slice1-fixes/deviations.md (R8 amendment).

#[test]
fn admin_add_can_promote_a_member_admitted_in_the_same_fence() {
    let (a, d) = (key(1), key(4));
    let g = genesis("Local", &[&a], &[&a]);
    let inv = invite(&a, &g, &[], 0x71, T0 + 600_000, None);
    let add_d = add_member(&a, &d, &g, &inv, 0x71);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &d]),
        &ids(&[&a, &d]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut f = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        snap,
        vec![inv.id.clone(), add_d.id.clone()],
        &[&a],
    );
    sign_admin_acceptances(&mut f, &[&d]);
    assert!(
        f.verify_envelope().is_ok(),
        "the candidate is envelope-valid"
    );
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv.clone(), add_d.clone()]);

    // The member's consent is the invite/witness + author-signed member_add op; the
    // target's admin_acceptance is reported separately. No member_acceptances entry is
    // attached or required for an AdminAdd fence.
    let report = inspect_fence_candidate(&led, &f);
    assert!(report.valid, "join+promote candidate: {:?}", report.reason);
    assert_eq!(report.eligible_signers, ids(&[&a]));
    assert_eq!(report.required_signatures, 1);
    assert_eq!(report.present_signers, ids(&[&a]));
    assert_eq!(report.required_admin_acceptances, vec![dev(4)]);
    assert_eq!(report.present_admin_acceptances, vec![dev(4)]);
    assert!(report.missing_admin_acceptances.is_empty());
    assert!(report.missing_signers.is_empty());
    assert!(check_candidate_error(&led, &f).is_none());

    ledger_insert(&mut led, f.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, f.id);
    assert!(resolved.snapshot.members.contains(&dev(4)));
    assert!(resolved.snapshot.admins.contains(&dev(4)));

    // Promoting an existing member while admitting another member in the same fence is
    // allowed too: only the promoted admin needs to be a member after folding.
    let (b, c) = (key(2), key(3));
    let g2 = genesis("Local", &[&a, &b], &[&a]);
    let inv = invite(&a, &g2, &[], 0x72, T0 + 600_000, None);
    let add_c = add_member(&a, &c, &g2, &inv, 0x72);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut ok = fence(
        &g2,
        FenceReason::AdminAdd,
        T0,
        snap,
        vec![inv.id.clone(), add_c.id.clone()],
        &[&a],
    );
    sign_admin_acceptances(&mut ok, &[&b]);
    let mut led = ledger(g2.clone());
    insert_all(&mut led, &[inv, add_c]);
    ledger_insert(&mut led, ok.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, ok.id);
    assert!(led
        .resolve()
        .expect("resolve")
        .snapshot
        .admins
        .contains(&dev(2)));
}

#[test]
fn admin_add_promotion_requires_the_targets_admin_acceptance() {
    let (a, d) = (key(1), key(4));
    let g = genesis("Local", &[&a], &[&a]);
    let inv = invite(&a, &g, &[], 0x73, T0 + 600_000, None);
    let add_d = add_member(&a, &d, &g, &inv, 0x73);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &d]),
        &ids(&[&a, &d]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let missing = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        snap,
        vec![inv.id.clone(), add_d.id.clone()],
        &[&a],
    );
    assert!(missing.verify_envelope().is_ok());
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv, add_d]);

    let report = inspect_fence_candidate(&led, &missing);
    assert!(
        report.valid,
        "the body is valid; only the acceptance is missing: {:?}",
        report.reason
    );
    assert_eq!(report.required_admin_acceptances, vec![dev(4)]);
    assert!(report.present_admin_acceptances.is_empty());
    assert_eq!(report.missing_admin_acceptances, vec![dev(4)]);
    assert_eq!(
        check_candidate_error(&led, &missing).map(|error| error.code),
        Some("admin_acceptance")
    );
    ledger_insert(&mut led, missing.clone());
    assert_eq!(
        led.resolve().expect("resolve").head.id,
        g.id,
        "a promoted admin's missing admin_acceptance refuses the fence"
    );

    // Attaching the target's admin_acceptance makes the same fence canonical (the
    // acceptance is outside the record id).
    let mut accepted = missing.clone();
    sign_admin_acceptances(&mut accepted, &[&d]);
    assert_eq!(accepted.id, missing.id);
    assert!(check_candidate_error(&led, &accepted).is_none());
    ledger_insert(&mut led, accepted);
    assert_eq!(led.resolve().expect("resolve").head.id, missing.id);
    assert!(led
        .resolve()
        .expect("resolve")
        .snapshot
        .admins
        .contains(&dev(4)));
}

#[test]
fn admin_add_promotion_requires_membership_after_folding_operations() {
    let (a, d) = (key(1), key(4));
    let g = genesis("Local", &[&a], &[&a]);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &d]),
        &ids(&[&a, &d]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );

    // Never admitted by the fence's operations: the snapshot claims d as member+admin, but
    // there is no member_add and the admin_acceptance does not manufacture membership.
    let mut no_add = fence(&g, FenceReason::AdminAdd, T0, snap.clone(), vec![], &[&a]);
    sign_admin_acceptances(&mut no_add, &[&d]);
    let mut led = ledger(g.clone());
    let report = inspect_fence_candidate(&led, &no_add);
    assert!(!report.valid);
    assert_eq!(
        report.reason.as_ref().map(|error| error.code),
        Some("admin_add")
    );
    assert_eq!(
        check_candidate_error(&led, &no_add).map(|error| error.code),
        Some("admin_add")
    );
    ledger_insert(&mut led, no_add);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // Admitted and removed again inside the same fence: after folding, d is not a member.
    let inv = invite(&a, &g, &[], 0x74, T0 + 600_000, None);
    let add_d = add_member(&a, &d, &g, &inv, 0x74);
    let rm_d = op(
        &a,
        &g,
        std::slice::from_ref(&add_d.id),
        json!({"kind": "member_remove", "device_id": dev(4)}),
    );
    let mut gone = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        snap,
        vec![inv.id.clone(), add_d.id.clone(), rm_d.id.clone()],
        &[&a],
    );
    sign_admin_acceptances(&mut gone, &[&d]);
    let mut led = ledger(g.clone());
    insert_all(&mut led, &[inv, add_d, rm_d]);
    let report = inspect_fence_candidate(&led, &gone);
    assert!(!report.valid);
    assert_eq!(
        report.reason.as_ref().map(|error| error.code),
        Some("admin_add")
    );
    assert_eq!(
        check_candidate_error(&led, &gone).map(|error| error.code),
        Some("admin_add")
    );
    ledger_insert(&mut led, gone);
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);
}

#[test]
fn admin_add_promotion_requires_valid_member_consent() {
    let (a, b, c, d) = (key(1), key(2), key(3), key(4));
    let g = genesis("Local", &[&a], &[&a]);
    let inv = invite(&a, &g, &[], 0x75, T0 + 600_000, None);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &d]),
        &ids(&[&a, &d]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );

    // Structurally valid member_add ops with a bad witness: one signed by non-admin b, one
    // bound to another device c but submitted by d. Both are rejected invalid_witness, the
    // invite is not consumed and stays live, and a fence citing either is refused.
    let non_admin_witness = op(
        &d,
        &g,
        std::slice::from_ref(&inv.id),
        json!({
            "kind": "member_add",
            "invite_id": inv.id,
            "witness": witness(&b, &g, &inv.id, 0x75, &d),
        }),
    );
    let wrong_binding = op(
        &d,
        &g,
        std::slice::from_ref(&inv.id),
        json!({
            "kind": "member_add",
            "invite_id": inv.id,
            "witness": witness(&a, &g, &inv.id, 0x75, &c),
        }),
    );
    let mut led = ledger(g.clone());
    insert_all(
        &mut led,
        &[
            inv.clone(),
            non_admin_witness.clone(),
            wrong_binding.clone(),
        ],
    );
    let state = live(&led, T0 + 100);
    assert_eq!(
        state
            .rejected_ops
            .get(&non_admin_witness.id)
            .map(String::as_str),
        Some("invalid_witness")
    );
    assert_eq!(
        state
            .rejected_ops
            .get(&wrong_binding.id)
            .map(String::as_str),
        Some("invalid_witness")
    );
    let view = state.invites.get(&inv.id).expect("invite view");
    assert!(view.used_by.is_none());
    assert!(view.consumed_by.is_none());
    assert!(view.is_live(T0 + 100));

    for (label, bad_op) in [
        ("non-admin witness", &non_admin_witness),
        ("wrong-device witness", &wrong_binding),
    ] {
        let mut bad = fence(
            &g,
            FenceReason::AdminAdd,
            T0,
            snap.clone(),
            vec![inv.id.clone(), bad_op.id.clone()],
            &[&a],
        );
        sign_admin_acceptances(&mut bad, &[&d]);
        assert!(
            bad.verify_envelope().is_ok(),
            "{label}: candidate raises no envelope error"
        );
        let error = check_candidate_error(&led, &bad).expect("bad member consent must be refused");
        assert_eq!(error.code, "invalid_operation", "{label}: {error:?}");
        assert!(
            error.detail.contains("invalid_witness"),
            "{label}: {error:?}"
        );
        let report = inspect_fence_candidate(&led, &bad);
        assert!(!report.valid, "{label}");
        assert_eq!(
            report.reason.as_ref().map(|error| error.code),
            Some("invalid_operation"),
            "{label}"
        );
        ledger_insert(&mut led, bad);
        assert_eq!(
            led.resolve().expect("resolve").head.id,
            g.id,
            "{label}: fence is not accepted"
        );
    }

    // A member_add payload missing its witness, or carrying a malformed witness, cannot be
    // signed into a storable op at all (author signature alone is not consent).
    let missing_witness = OpRecord::sign(
        &d,
        &g.group_id,
        &g.id,
        std::slice::from_ref(&inv.id),
        json!({"kind": "member_add", "invite_id": inv.id}),
    );
    assert_eq!(
        missing_witness.expect_err("missing witness").code,
        "invalid_op_body"
    );
    let malformed_witness = OpRecord::sign(
        &d,
        &g.group_id,
        &g.id,
        std::slice::from_ref(&inv.id),
        json!({
            "kind": "member_add",
            "invite_id": inv.id,
            "witness": {"signer": "zz", "sig": "00"},
        }),
    );
    assert_eq!(
        malformed_witness.expect_err("malformed witness").code,
        "invalid_witness"
    );

    // Bad member_add author signature: insert_op refuses it, so a fence citing that op is
    // pending (not accepted) until the genuine author-signed op arrives, then re-folds.
    let add_d = add_member(&a, &d, &g, &inv, 0x75);
    let mut bad_sig = add_d.clone();
    bad_sig.sig = "00".repeat(64);
    let mut led = ledger(g.clone());
    insert_all(&mut led, std::slice::from_ref(&inv));
    assert_eq!(
        led.insert_op(bad_sig)
            .expect_err("bad author signature")
            .code,
        "bad_signature"
    );
    assert!(!led.ops().iter().any(|stored| stored.id == add_d.id));
    let mut pending = fence(
        &g,
        FenceReason::AdminAdd,
        T0,
        snap.clone(),
        vec![inv.id.clone(), add_d.id.clone()],
        &[&a],
    );
    sign_admin_acceptances(&mut pending, &[&d]);
    let report = inspect_fence_candidate(&led, &pending);
    assert!(!report.valid);
    assert_eq!(
        report.reason.as_ref().map(|error| error.code),
        Some("pending_operations")
    );
    assert_eq!(
        check_candidate_error(&led, &pending).map(|error| error.code),
        Some("pending_operations")
    );
    ledger_insert(&mut led, pending.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, g.id);
    assert!(resolved.pending_fences.contains(&pending.id));

    // The genuine author-signed member_add arrives: the pending fence re-folds and wins.
    insert_all(&mut led, &[add_d]);
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, pending.id);
    assert!(resolved.snapshot.members.contains(&dev(4)));
    assert!(resolved.snapshot.admins.contains(&dev(4)));
}

// ---------------------------------------------------------------------------
// R9 — recovery acceptance: newly added/re-admitted devices only
// ---------------------------------------------------------------------------

#[test]
fn recovery_promotes_existing_members_without_admin_acceptance() {
    let (a, b, c) = (key(1), key(2), key(3));
    // Existing member b promoted to admin by anchor recovery: no b signature required.
    let g = genesis("Local", &[&a, &b], &[&a]);
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut recover = fence(&g, FenceReason::Recovery, T0, snap, vec![], &[]);
    sign_anchor(&mut recover, &anchor());
    let mut led = ledger(g.clone());
    ledger_insert(&mut led, recover.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, recover.id);
    assert_eq!(resolved.snapshot.admins, ids(&[&a, &b]));

    // A brand-new device c added as member+admin needs member AND admin acceptance.
    let g2 = genesis("Local", &[&a, &b], &[&a, &b]);
    let snap2 = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &c]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut partial = fence(&g2, FenceReason::Recovery, T0, snap2.clone(), vec![], &[]);
    sign_member_acceptances(&mut partial, &[&c]);
    sign_anchor(&mut partial, &anchor());
    let mut led = ledger(g2.clone());
    ledger_insert(&mut led, partial.clone());
    assert_eq!(
        led.resolve().expect("resolve").head.id,
        g2.id,
        "new admin c must sign admin acceptance"
    );

    // Both acceptances: accepted.
    let mut full = partial.clone();
    sign_admin_acceptances(&mut full, &[&c]);
    let mut led = ledger(g2.clone());
    ledger_insert(&mut led, full.clone());
    let resolved = led.resolve().expect("resolve");
    assert_eq!(resolved.head.id, full.id);
    assert_eq!(resolved.snapshot.admins, ids(&[&a, &c]));

    // New member c added only as a member still needs member acceptance.
    let mut only_member = full.clone();
    only_member.member_acceptances.clear();
    only_member.admin_acceptances.clear();
    let mut led = ledger(g2.clone());
    ledger_insert(&mut led, only_member);
    assert_eq!(led.resolve().expect("resolve").head.id, g2.id);

    // An existing member promoted to admin by recovery needs no admin acceptance even
    // when other new members are admitted.
    let g3 = genesis("Local", &[&a, &b], &[&a]);
    let mut rec3 = fence(
        &g3,
        FenceReason::Recovery,
        T0,
        snapshot(
            "Local",
            &ids(&[&a, &b, &c]),
            &ids(&[&a, &b]),
            2,
            &anchor_pub(),
            default_policy(),
            Vec::new(),
            Vec::new(),
        ),
        vec![],
        &[],
    );
    sign_member_acceptances(&mut rec3, &[&c]);
    sign_anchor(&mut rec3, &anchor());
    let mut led = ledger(g3.clone());
    ledger_insert(&mut led, rec3.clone());
    assert_eq!(led.resolve().expect("resolve").head.id, rec3.id);
    assert_eq!(
        led.resolve().expect("resolve").snapshot.admins,
        ids(&[&a, &b])
    );
}

// ---------------------------------------------------------------------------
// Co-sign inspection and fold helper
// ---------------------------------------------------------------------------

#[test]
fn inspect_fence_candidate_reports_missing_signers_and_acceptances() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b]);
    let led = ledger(g.clone());
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b, &c]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let mut candidate = fence(&g, FenceReason::AdminAdd, T0, snap, vec![], &[]);
    let report = inspect_fence_candidate(&led, &candidate);
    assert!(
        report.valid,
        "unsigned candidate body is valid: {:?}",
        report.reason
    );
    assert!(!report.recovery);
    assert_eq!(report.eligible_signers, ids(&[&a, &b]));
    assert_eq!(report.required_signatures, 2);
    assert!(report.present_signers.is_empty());
    assert_eq!(report.missing_signers, ids(&[&a, &b]));
    assert_eq!(report.required_admin_acceptances, vec![dev(3)]);
    assert!(report.present_admin_acceptances.is_empty());
    assert_eq!(report.missing_admin_acceptances, vec![dev(3)]);
    assert!(report.missing_member_acceptances.is_empty());

    // Partial signature set: a present, b missing, acceptance still missing.
    sign_admin_entries(&mut candidate, &[&a]);
    let report = inspect_fence_candidate(&led, &candidate);
    assert!(report.valid);
    assert_eq!(report.present_signers, vec![dev(1)]);
    assert_eq!(report.missing_signers, vec![dev(2)]);
    assert_eq!(report.missing_admin_acceptances, vec![dev(3)]);

    // Completed candidate: nothing missing and it inserts/resolves.
    sign_admin_entries(&mut candidate, &[&a, &b]);
    sign_admin_acceptances(&mut candidate, &[&c]);
    let report = inspect_fence_candidate(&led, &candidate);
    assert!(report.valid);
    assert!(report.missing_signers.is_empty());
    assert!(report.missing_admin_acceptances.is_empty());
    let mut led2 = led.clone();
    led2.insert_fence(candidate.clone())
        .expect("insert candidate");
    assert_eq!(led2.resolve().expect("resolve").head.id, candidate.id);

    // Wrong prev_fence is invalid without touching the ledger.
    let mut stale = candidate.clone();
    stale.prev_fence = Some(hid(0x12));
    stale.id = stale.compute_id().expect("id");
    sign_admin_entries(&mut stale, &[&a, &b]);
    sign_admin_acceptances(&mut stale, &[&c]);
    let report = inspect_fence_candidate(&led, &stale);
    assert!(!report.valid);
    assert_eq!(
        report.reason.as_ref().map(|e| e.code),
        Some("stale_prev_fence")
    );

    // Snapshot mismatch (claims an extra admin without ops) is invalid.
    let mut mismatch = candidate.clone();
    mismatch.snapshot = snapshot(
        "Other",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b, &c]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    mismatch.id = mismatch.compute_id().expect("id");
    sign_admin_entries(&mut mismatch, &[&a, &b]);
    sign_admin_acceptances(&mut mismatch, &[&c]);
    let report = inspect_fence_candidate(&led, &mismatch);
    assert!(!report.valid);

    // Wrong signer signature attached is reported and invalidates the candidate.
    let mut bad_sig = candidate.clone();
    let broken_signer = bad_sig.signatures[0].signer.clone();
    bad_sig.signatures[0].sig = "00".repeat(64);
    let report = inspect_fence_candidate(&led, &bad_sig);
    assert!(!report.valid);
    assert_eq!(report.invalid_signers, vec![broken_signer]);
}

#[test]
fn inspect_fence_candidate_handles_recovery_without_anchor() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b], &[&a]);
    let led = ledger(g.clone());
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    // Recovery body: existing member b promoted (no signature needed), new member c
    // added (member acceptance needed), anchor signature absent.
    let candidate = fence(&g, FenceReason::Recovery, T0, snap, vec![], &[]);
    let report = inspect_fence_candidate(&led, &candidate);
    assert!(
        report.valid,
        "recovery without anchor is a valid candidate body: {:?}",
        report.reason
    );
    assert!(report.recovery);
    assert_eq!(report.required_signatures, 0);
    assert!(report.eligible_signers.is_empty());
    assert!(report.anchor_signature_required);
    assert!(!report.anchor_signature_present);
    assert!(!report.anchor_signature_valid);
    assert_eq!(report.required_member_acceptances, vec![dev(3)]);
    assert_eq!(report.missing_member_acceptances, vec![dev(3)]);
    assert!(
        report.required_admin_acceptances.is_empty(),
        "existing member promoted by recovery needs no admin acceptance"
    );

    // Valid anchor signature is reported; wrong anchor is invalid.
    let mut signed = candidate.clone();
    sign_anchor(&mut signed, &anchor());
    let report = inspect_fence_candidate(&led, &signed);
    assert!(report.valid);
    assert!(report.anchor_signature_present);
    assert!(report.anchor_signature_valid);
    assert_eq!(report.missing_member_acceptances, vec![dev(3)]);

    let mut wrong_anchor = candidate.clone();
    let payload = wrong_anchor.signing_payload().expect("payload");
    wrong_anchor.anchor_sig = Some(sign_domain(
        &alt_anchor(),
        super::codec::DOMAIN_RECOVERY,
        &payload,
    ));
    let report = inspect_fence_candidate(&led, &wrong_anchor);
    assert!(!report.valid);
    assert_eq!(
        report.reason.as_ref().map(|e| e.code),
        Some("bad_anchor_signature")
    );
}

#[test]
fn fold_operations_builds_post_state_and_allows_admin_removal_target() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b], &[&a]);
    let inv = invite(&a, &g, &[], 0x81, T0 + 600_000, None);
    let add = add_member(&a, &c, &g, &inv, 0x81);
    let mint = token_mint(&a, &g, 0x91, 0x92, &[dev(2)], None);
    let folded = fold_operations(
        &g.snapshot,
        &[inv.clone(), add.clone(), mint.clone()],
        T0 + 100,
        None,
    )
    .expect("fold");
    assert_eq!(folded.members, ids(&[&a, &b, &c]));
    assert_eq!(folded.tokens.len(), 1);
    assert_eq!(folded.applied.len(), 3);
    assert!(folded.rejected.is_empty());
    assert!(folded.pending.is_empty());

    // Removing the admin 'a' from membership requires the admin-removal allowance.
    let remove_a = remove_member(&a, &g, &dev(1));
    let rejected = fold_operations(&g.snapshot, std::slice::from_ref(&remove_a), T0 + 100, None)
        .expect("fold");
    assert!(rejected.members.contains(&dev(1)));
    assert!(!rejected.rejected.is_empty());
    let allowed = fold_operations(
        &g.snapshot,
        std::slice::from_ref(&remove_a),
        T0 + 100,
        Some(&dev(1)),
    )
    .expect("fold");
    assert!(!allowed.members.contains(&dev(1)));
    assert!(allowed.rejected.is_empty());

    // The reconstructed snapshot can be inspected as an admin-remove candidate.
    let g2 = genesis("Local", &[&a, &b, &c], &[&a, &b, &c]);
    let remove_c = remove_member(&a, &g2, &dev(3));
    let folded = fold_operations(
        &g2.snapshot,
        std::slice::from_ref(&remove_c),
        T0,
        Some(&dev(3)),
    )
    .expect("fold");
    let candidate_snap = snapshot(
        "Local",
        &folded.members,
        &ids(&[&a, &b]),
        2,
        &anchor_pub(),
        default_policy(),
        folded.tokens,
        folded.revocations,
    );
    let candidate = fence(
        &g2,
        FenceReason::AdminRemove,
        T0,
        candidate_snap,
        vec![remove_c.id.clone()],
        &[&a, &b],
    );
    let mut led = ledger(g2.clone());
    insert_all(&mut led, std::slice::from_ref(&remove_c));
    let report = inspect_fence_candidate(&led, &candidate);
    assert!(report.valid, "folded R1 candidate: {:?}", report.reason);
}

// ---------------------------------------------------------------------------
// R4 — record/frame caps, field checks, authenticated insertion and growth caps
// ---------------------------------------------------------------------------

#[test]
fn insert_fence_requires_authentication_and_bounded_signature_lists() {
    let a = key(1);
    let g = genesis("Local", &[&a], &[&a]);
    let snap = snapshot(
        "Local",
        &ids(&[&a]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let valid = fence(&g, FenceReason::EpochBump, T0, snap, vec![], &[&a]);

    // Envelope-valid unsigned fence: refused, not stored, never scanned.
    let mut unsigned = valid.clone();
    unsigned.signatures.clear();
    assert!(unsigned.verify_envelope().is_ok(), "shape alone is valid");
    let mut led = ledger(g.clone());
    assert_eq!(
        led.insert_fence(unsigned).expect_err("unsigned").code,
        "unauthenticated_fence"
    );
    assert!(led.fences().is_empty());
    assert_eq!(led.resolve().expect("resolve").head.id, g.id);

    // A signature that does not verify is refused at insertion.
    let mut bogus = valid.clone();
    bogus.signatures[0].sig = "00".repeat(64);
    assert_eq!(
        led.insert_fence(bogus).expect_err("bogus sig").code,
        "bad_signature"
    );
    assert!(led.fences().is_empty());

    // A non-admin signature alone does not authenticate a fence.
    let mut non_admin = valid.clone();
    sign_admin_entries(&mut non_admin, &[&key(9)]);
    assert_eq!(
        led.insert_fence(non_admin).expect_err("non-admin").code,
        "unauthenticated_fence"
    );

    // A bloated signature list (same record id!) is refused by the count cap.
    let mut bloated = valid.clone();
    bloated.signatures = (0..2000u32)
        .map(|n| SignatureEntry {
            signer: format!("{n:064x}"),
            sig: "00".repeat(64),
        })
        .collect();
    assert_eq!(
        bloated.verify_envelope().expect_err("sig cap").code,
        "cap_exceeded"
    );
    assert_eq!(
        led.insert_fence(bloated).expect_err("bloated").code,
        "cap_exceeded"
    );
    assert!(led.fences().is_empty());

    // Exactly MAX_FENCE_SIGNATURES ineligible entries are still capped/bounded and
    // verified: attaching them cannot poison or bloat a valid copy.
    let mut maxed = valid.clone();
    maxed.signatures = (1..=MAX_FENCE_SIGNATURES as u32)
        .map(|n| SignatureEntry {
            signer: format!("{n:064x}"),
            sig: "00".repeat(64),
        })
        .collect();
    assert!(
        maxed.verify_envelope().is_ok(),
        "envelope checks shape only"
    );
    assert_eq!(
        led.insert_fence(maxed).expect_err("bad sigs").code,
        "bad_signature"
    );

    // 17 admin or member acceptances are over the cap.
    let mut acceptances = valid.clone();
    for n in 0..=MAX_FENCE_SIGNATURES {
        acceptances.admin_acceptances.push(SignatureEntry {
            signer: format!("{n:064x}"),
            sig: "00".repeat(64),
        });
    }
    acceptances
        .admin_acceptances
        .sort_by(|l, r| l.signer.cmp(&r.signer));
    assert_eq!(
        acceptances
            .verify_envelope()
            .expect_err("acceptance cap")
            .code,
        "cap_exceeded"
    );

    // Oversized record: a valid fence copy with a multi-megabyte signature string is
    // refused by the record byte cap before parsing/signature work.
    let mut huge = valid.clone();
    huge.signatures[0].sig = "aa".repeat(MAX_FENCE_RECORD_BYTES / 2 + 16);
    assert_eq!(
        huge.verify_envelope().expect_err("record cap").code,
        "cap_exceeded"
    );

    // The valid fence still inserts normally.
    assert!(led.insert_fence(valid).is_ok());
}

#[test]
fn operation_envelopes_enforce_field_lengths_and_record_caps() {
    let a = key(1);
    let g = genesis("Local", &[&a], &[&a]);

    // Oversized unknown-kind payload: refused at signing/insertion by the record caps.
    let huge = OpRecord::sign(
        &a,
        &g.group_id,
        &g.id,
        &[],
        json!({"kind": "future_op", "blob": "x".repeat(MAX_OP_BODY_BYTES + 1024)}),
    );
    assert_eq!(huge.expect_err("payload cap").code, "cap_exceeded");

    // A 10 MiB invalid rename/token name is refused before it can be signed or stored.
    let huge_rename = OpRecord::sign(
        &a,
        &g.group_id,
        &g.id,
        &[],
        json!({"kind": "rename", "name": "x".repeat(10 * 1024 * 1024)}),
    );
    assert_eq!(
        huge_rename.expect_err("huge name").code,
        "invalid_group_name"
    );
    let huge_token = OpRecord::sign(
        &a,
        &g.group_id,
        &g.id,
        &[],
        json!({
            "kind": "token_mint",
            "token_id": hid(0x11),
            "name": "x".repeat(10 * 1024 * 1024),
            "token_hash": hid(0x12),
            "device_ids": [dev(1)],
            "tools": ["files.read"],
            "allow_destructive": false,
            "expires_at_ms": null,
        }),
    );
    assert_eq!(
        huge_token.expect_err("huge token name").code,
        "invalid_token_name"
    );

    // Field-length/format checks in the envelope.
    let bad_invite = OpRecord::sign(
        &a,
        &g.group_id,
        &g.id,
        &[],
        json!({"kind": "invite", "code_hash": "zz", "expires_at_ms": 1, "target_device_id": null}),
    );
    assert_eq!(bad_invite.expect_err("bad invite").code, "invalid_invite");
    let bad_rename = OpRecord::sign(
        &a,
        &g.group_id,
        &g.id,
        &[],
        json!({"kind": "rename", "name": "x".repeat(65)}),
    );
    assert_eq!(
        bad_rename.expect_err("long name").code,
        "invalid_group_name"
    );
    let bad_witness = OpRecord::sign(
        &a,
        &g.group_id,
        &g.id,
        &[],
        json!({"kind": "member_add", "invite_id": hid(0x21), "witness": {"signer": "zz", "sig": "00"}}),
    );
    assert_eq!(
        bad_witness.expect_err("bad witness").code,
        "invalid_witness"
    );
    let bad_tools = OpRecord::sign(
        &a,
        &g.group_id,
        &g.id,
        &[],
        json!({
            "kind": "token_mint",
            "token_id": hid(0x11),
            "name": "t",
            "token_hash": hid(0x12),
            "device_ids": [dev(1)],
            "tools": ["files.read", "runs.exec", "files.write"],
            "allow_destructive": false,
            "expires_at_ms": null,
        }),
    );
    assert_eq!(bad_tools.expect_err("unsorted tools").code, "unsorted_list");

    // A manually mutated huge payload is refused by insertion and never stored.
    let mut op = invite(&a, &g, &[], 0x31, T0 + 600_000, None);
    op.payload = json!({"kind": "future_op", "blob": "x".repeat(MAX_OP_RECORD_BYTES)});
    let mut led = ledger(g);
    assert_eq!(
        led.insert_op(op).expect_err("oversized payload").code,
        "cap_exceeded"
    );
    assert!(led.ops().is_empty());
}

#[test]
fn ledger_growth_caps_bound_ops_copies_records_and_bytes() {
    let a = key(1);
    let g = genesis("Local", &[&a], &[&a]);

    // Operation count cap.
    let mut led = ledger(g.clone());
    for n in 0..MAX_STORED_OPS {
        let record = op(
            &a,
            &g,
            &[],
            json!({"kind": "rename", "name": format!("n{n}")}),
        );
        led.insert_op(record).expect("insert under cap");
    }
    assert_eq!(led.ops().len(), MAX_STORED_OPS);
    let extra = op(&a, &g, &[], json!({"kind": "rename", "name": "over"}));
    assert_eq!(
        led.insert_op(extra).expect_err("op cap").code,
        "cap_exceeded"
    );
    assert_eq!(led.ops().len(), MAX_STORED_OPS);
    // Idempotent replay of an existing op does not count against the cap.
    let existing = led.ops()[0].clone();
    assert!(led.insert_op(existing).is_ok());

    // Fence signature-copy cap per record id.
    let snap = snapshot(
        "Local",
        &ids(&[&a]),
        &ids(&[&a]),
        2,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let base = fence(&g, FenceReason::EpochBump, T0, snap.clone(), vec![], &[&a]);
    let mut led = ledger(g.clone());
    for n in 0..MAX_FENCE_COPIES_PER_ID {
        let mut copy = base.clone();
        if n == 0 {
            sign_admin_entries(&mut copy, &[&a]);
        } else {
            sign_admin_entries(&mut copy, &[&a, &key(0x30 + n as u8)]);
        }
        led.insert_fence(copy).expect("copy under cap");
    }
    assert_eq!(led.fences().len(), MAX_FENCE_COPIES_PER_ID);
    let mut over = base.clone();
    sign_admin_entries(&mut over, &[&a, &key(0x3f)]);
    assert_eq!(
        led.insert_fence(over).expect_err("copy cap").code,
        "cap_exceeded"
    );

    // Fence record (all copies) cap.
    let mut led = ledger(g.clone());
    let mut stored = 0usize;
    for f in 0..(MAX_FENCE_RECORDS / MAX_FENCE_COPIES_PER_ID) {
        let fixture = fence(
            &g,
            FenceReason::EpochBump,
            T0 + f as u64 + 1,
            snap.clone(),
            vec![],
            &[&a],
        );
        for n in 0..MAX_FENCE_COPIES_PER_ID {
            let mut copy = fixture.clone();
            if n == 0 {
                sign_admin_entries(&mut copy, &[&a]);
            } else {
                sign_admin_entries(&mut copy, &[&a, &key(0x40 + n as u8)]);
            }
            led.insert_fence(copy).expect("record under cap");
            stored += 1;
        }
    }
    assert_eq!(stored, MAX_FENCE_RECORDS);
    let last = fence(&g, FenceReason::EpochBump, T0 + 10_000, snap, vec![], &[&a]);
    assert_eq!(
        led.insert_fence(last).expect_err("record cap").code,
        "cap_exceeded"
    );

    // Total stored-bytes cap with valid large records.
    let mut led = ledger(g.clone());
    let mut inserted = 0usize;
    let mut hit_cap = false;
    for n in 0..400u32 {
        let record = op(
            &a,
            &g,
            &[],
            json!({"kind": "future_op", "n": n, "blob": "x".repeat(30_000)}),
        );
        match led.insert_op(record) {
            Ok(()) => inserted += 1,
            Err(error) => {
                assert_eq!(error.code, "cap_exceeded");
                hit_cap = true;
                break;
            }
        }
    }
    assert!(
        hit_cap,
        "stored-bytes cap must be reached before 400 large ops"
    );
    assert!(inserted < 400);
    assert_eq!(led.ops().len(), inserted);
    assert!(led.ops().len() * 30_000 <= MAX_LEDGER_BYTES);
    const {
        assert!(MAX_LEDGER_BYTES > 0 && MAX_OP_RECORD_BYTES > MAX_OP_BODY_BYTES);
    }
}

// ---------------------------------------------------------------------------
// R11 — key validation, anchor collision, ledger accessors
// ---------------------------------------------------------------------------

#[test]
fn keys_are_decoded_and_anchor_key_collision_is_refused() {
    let a = key(1);
    // Anchor pubkey equal to a member device key is refused.
    let g = genesis("Local", &[&a], &[&a]);
    let mut collision = g.clone();
    collision.snapshot.anchor_pubkey = dev(1);
    collision.group_id = collision.derive_group_id().expect("group id");
    collision.id = collision.compute_id().expect("id");
    sign_admin_entries(&mut collision, &[&a]);
    assert_eq!(
        Ledger::new(collision).expect_err("anchor collision").code,
        "anchor_key_collision"
    );

    // A 64-hex weak/small-order key (the identity point) is not a device key.
    let identity = {
        let mut bytes = [0u8; 32];
        bytes[0] = 1;
        encode_hex(&bytes)
    };
    assert!(super::codec::decode_key(&identity).is_none());
    assert!(super::codec::decode_key(&dev(1)).is_some());
    let mut non_key = g.clone();
    non_key.snapshot.members = sorted(vec![dev(1), identity]);
    non_key.snapshot.admins = vec![dev(1)];
    non_key.group_id = non_key.derive_group_id().expect("group id");
    non_key.id = non_key.compute_id().expect("id");
    sign_admin_entries(&mut non_key, &[&a]);
    assert_eq!(
        Ledger::new(non_key).expect_err("non-key member").code,
        "invalid_id"
    );
}

#[test]
fn ledger_accessors_expose_stored_records_for_sync() {
    let (a, b, c) = (key(1), key(2), key(3));
    let g = genesis("Local", &[&a, &b, &c], &[&a, &b]);
    let mut led = ledger(g.clone());
    let inv = invite(&a, &g, &[], 0x91, T0 + 600_000, None);
    let add = add_member(&a, &b, &g, &inv, 0x91);
    insert_all(&mut led, &[add.clone(), inv.clone()]);
    assert_eq!(led.genesis().id, g.id);
    assert_eq!(led.genesis().group_id, g.group_id);
    let ops = led.ops();
    assert_eq!(ops.len(), 2);
    assert!(ops.windows(2).all(|pair| pair[0].id < pair[1].id));
    assert!(ops.iter().any(|op| op.id == inv.id));

    // Two signature copies of one admin fence are both exposed; genesis is separate.
    let snap = snapshot(
        "Local",
        &ids(&[&a, &b, &c]),
        &ids(&[&a, &b, &c]),
        1,
        &anchor_pub(),
        default_policy(),
        Vec::new(),
        Vec::new(),
    );
    let full = {
        let mut f = fence(&g, FenceReason::AdminAdd, T0, snap, vec![], &[&a]);
        sign_admin_acceptances(&mut f, &[&c]);
        // b also signs so the fence is quorum-valid for A=2.
        let payload = f.signing_payload().expect("payload");
        f.signatures = sign_entries(DOMAIN_FENCE, &[&a, &b], &payload);
        f
    };
    let mut partial = full.clone();
    sign_admin_entries(&mut partial, &[&a]);
    led.insert_fence(partial.clone()).expect("partial");
    led.insert_fence(full.clone()).expect("full");
    let fences = led.fences();
    assert_eq!(fences.len(), 2);
    assert!(fences.iter().all(|f| f.id == full.id));
    assert_eq!(led.resolve().expect("resolve").head.id, full.id);
    assert_eq!(fences[0].generation, 1);
}
