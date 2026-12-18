//! Slice 5 P1-2 / P2-3 / P2-7 / P2-8 regression tests: the admin-signed genesis binds the
//! migration bundle, expected old-host signers are mandatory, rollback uses only the
//! admin-attested bundle, and rollback-check fails closed on missing data paths.
//!
//! Wired from `genesis.rs` via `#[cfg(test)] #[path = "binding_tests.rs"] mod binding_tests;`.
//! Fixtures are shared with `tests.rs`; every key is a deterministic test seed.

use std::ffi::OsString;
use std::fs;
use std::net::TcpListener;
use std::process::ExitCode;

use ed25519_dalek::SigningKey;
use serde_json::json;

use crate::group::fence::{HostlessStore, OpRecord};
use crate::group::migration::bundle::{
    self, Bundle, BundleSignature, MAX_BUNDLE_EXCLUDED_TOKENS, MAX_BUNDLE_FILE_BYTES,
    MAX_BUNDLE_PRE_CUTOVER_TOKENS, MAX_LEGACY_SCOPE_DEVICES,
};
use crate::group::migration::cli;
use crate::group::migration::genesis::{
    self, DOMAIN_GENESIS_BUNDLE_BINDING, GENESIS_BUNDLE_BINDING_FORMAT,
    GENESIS_BUNDLE_BINDING_VERSION, GENESIS_VERSION, MAX_GENESIS_FILE_BYTES,
};
use crate::group::migration::rollback;
use crate::group::migration::tests::{
    expect_err, id_of, import_options, key, member_data, read_ledger, token_id, write_private,
    HostFixture, NOW,
};
use crate::group::migration::util;
use crate::test_support::TempDir;

/// Re-sign a mutated bundle body with `signer`, updating `source.host_device_id` to that key so
/// `verify_bundle` shape checks (`signer == source.host_device_id`) can be exercised. Used both
/// with the real old host key (a validly signed alternate bundle) and with an impostor key.
fn resign_bundle_with(
    fixture: &HostFixture,
    signer: &SigningKey,
    mutate: impl FnOnce(&mut bundle::BundleBody),
) -> Bundle {
    let base = fixture.export_default();
    let mut body = base.body.clone();
    mutate(&mut body);
    let signer_id = id_of(signer);
    body.source.host_device_id = signer_id.clone();
    let bytes = bundle::canonical_body_bytes(&body).expect("canonical body");
    let bundle_hash = util::sha256_hex(&bytes);
    let sig = util::sign_domain(signer, util::DOMAIN_MIGRATION_BUNDLE, &bytes);
    Bundle {
        format: base.format,
        version: base.version,
        body,
        signature: BundleSignature {
            signer: signer_id,
            domain: util::DOMAIN_MIGRATION_BUNDLE.to_owned(),
            sig,
        },
        bundle_hash,
    }
}

/// A host-signed alternate bundle that keeps the genesis snapshot identical but drops the active
/// `device`-kind `local-84t` token from the excluded/pre-cutover accounting (the review PoC).
fn bundle_without_local_84t(fixture: &HostFixture, signer: &SigningKey) -> Bundle {
    let dropped = token_id("local-84t");
    resign_bundle_with(fixture, signer, |body| {
        body.excluded_tokens.retain(|token| token.id != dropped);
        body.pre_cutover_tokens.retain(|token| token.id != dropped);
    })
}

/// The bundle embedded in a built genesis and its hex/string facts.
fn fixture_genesis(fixture: &HostFixture) -> (Bundle, super::GenesisFile, String) {
    let bundle = fixture.export_default();
    let genesis = fixture.build(&bundle);
    (bundle, genesis, fixture.hub_id())
}

fn cli_exit(args: &[&str]) -> Option<ExitCode> {
    let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
    cli::one_shot(&argv)
}

#[test]
fn genesis_bundle_binding_commits_bundle_and_rollback_metadata() {
    let fixture = HostFixture::new("binding-shape");
    let (bundle, genesis, hub) = fixture_genesis(&fixture);
    assert_eq!(genesis.version, GENESIS_VERSION);
    assert_eq!(GENESIS_VERSION, 2);

    let binding = &genesis.bundle_binding;
    assert_eq!(binding.format, GENESIS_BUNDLE_BINDING_FORMAT);
    assert_eq!(binding.version, GENESIS_BUNDLE_BINDING_VERSION);
    assert_eq!(binding.group_id, genesis.group_id);
    assert_eq!(binding.genesis_nonce, genesis.genesis_nonce);
    assert_eq!(binding.fence_id, genesis.fence.id);
    assert_eq!(binding.bundle_hash, bundle.bundle_hash);
    let expected_digest = bundle::rollback_metadata_digest(&bundle.body).expect("digest");
    assert_eq!(binding.rollback_metadata_digest, expected_digest);
    assert_eq!(binding.signatures.len(), 3);

    let report = genesis::verify_genesis(&genesis, &hub, true).expect("complete genesis verifies");
    assert!(report.complete);
    assert_eq!(report.bundle_signer, hub);
    assert_eq!(report.bundle_hash, bundle.bundle_hash);
    assert_eq!(report.rollback_metadata_digest, expected_digest);
    assert_eq!(report.signers, report.admins);
    assert_eq!(report.binding_signers, report.admins);
    assert_eq!(report.tokens, 3);

    // Every binding signature is under the binding domain over the canonical binding payload, and
    // is distinct from the state-core fence signature for the same admin.
    let payload = super::binding_payload(binding).expect("binding payload");
    for entry in &binding.signatures {
        assert!(util::verify_domain(
            &entry.signer,
            &entry.sig,
            DOMAIN_GENESIS_BUNDLE_BINDING,
            &payload
        ));
        let fence_entry = genesis
            .fence
            .signatures
            .iter()
            .find(|fence| fence.signer == entry.signer)
            .expect("same admin signed the fence");
        assert_ne!(fence_entry.sig, entry.sig, "domains must be separated");
    }

    // Unsigned prepare carries the binding body but no signatures; partial signing needs every
    // admin on both the fence and the binding.
    let nonce = "ab".repeat(32);
    let unsigned = genesis::prepare_genesis(
        &bundle,
        &hub,
        Some(&nonce),
        Some(fixture.now_ms + 5_000),
        fixture.now_ms,
    )
    .expect("prepare");
    assert!(unsigned.bundle_binding.signatures.is_empty());
    assert!(
        !genesis::verify_genesis(&unsigned, &hub, false)
            .expect("unsigned verifies as partial")
            .complete
    );
    expect_err(
        genesis::verify_genesis(&unsigned, &hub, true),
        "incomplete_genesis",
    );

    // A fence that carries every admin signature but no binding signature is not complete.
    let mut fence_only = genesis.clone();
    fence_only.bundle_binding.signatures.clear();
    assert!(
        !genesis::verify_genesis(&fence_only, &hub, false)
            .expect("fence-only verifies as partial")
            .complete
    );
    expect_err(
        genesis::verify_genesis(&fence_only, &hub, true),
        "incomplete_genesis",
    );
    expect_err(
        genesis::sign_genesis(&[fence_only.clone()], &hub, &[], true),
        "incomplete_genesis",
    );
    let hub_only = genesis::sign_genesis(
        &[fence_only],
        &hub,
        std::slice::from_ref(&fixture.hub),
        false,
    )
    .expect("hub signs the missing binding");
    assert_eq!(hub_only.fence.signatures.len(), 3);
    assert_eq!(hub_only.bundle_binding.signatures.len(), 1);
    expect_err(
        genesis::verify_genesis(&hub_only, &hub, true),
        "incomplete_genesis",
    );
}

#[test]
fn binding_tamper_is_rejected() {
    let fixture = HostFixture::new("binding-tamper");
    let (_, genesis, hub) = fixture_genesis(&fixture);

    for (field, mutate) in [
        (
            "bundle_hash",
            (|genesis: &mut super::GenesisFile| {
                genesis.bundle_binding.bundle_hash = "00".repeat(32);
            }) as fn(&mut super::GenesisFile),
        ),
        ("rollback_metadata_digest", |genesis| {
            genesis.bundle_binding.rollback_metadata_digest = "00".repeat(32);
        }),
        ("fence_id", |genesis| {
            genesis.bundle_binding.fence_id = "00".repeat(32);
        }),
        ("group_id", |genesis| {
            genesis.bundle_binding.group_id = "00".repeat(32);
        }),
        ("genesis_nonce", |genesis| {
            genesis.bundle_binding.genesis_nonce = "00".repeat(32);
        }),
    ] {
        let mut tampered = genesis.clone();
        mutate(&mut tampered);
        let error = expect_err(
            genesis::verify_genesis(&tampered, &hub, true),
            "genesis_bundle_mismatch",
        );
        assert!(
            error.detail.contains(field),
            "detail should name {field}: {}",
            error.detail
        );
    }

    let mut bad_format = genesis.clone();
    bad_format.bundle_binding.format = "other".to_owned();
    expect_err(
        genesis::verify_genesis(&bad_format, &hub, true),
        "genesis_binding_format",
    );

    let mut bad_version = genesis.clone();
    bad_version.bundle_binding.version = 99;
    expect_err(
        genesis::verify_genesis(&bad_version, &hub, true),
        "genesis_binding_version",
    );

    // A flipped binding signature fails under the binding domain.
    let mut bad_sig = genesis.clone();
    bad_sig.bundle_binding.signatures[0].sig = "00".repeat(64);
    expect_err(
        genesis::verify_genesis(&bad_sig, &hub, true),
        "bad_binding_signature",
    );

    // Fence signatures replayed as binding signatures are the wrong domain/payload.
    let mut replayed = genesis.clone();
    replayed.bundle_binding.signatures = genesis.fence.signatures.clone();
    expect_err(
        genesis::verify_genesis(&replayed, &hub, true),
        "bad_binding_signature",
    );

    // A non-admin signer and a duplicate signer are refused in the binding list.
    let payload = super::binding_payload(&genesis.bundle_binding).expect("payload");
    let mut extra = genesis.clone();
    extra
        .bundle_binding
        .signatures
        .push(crate::group::fence::SignatureEntry::sign(
            &key(0x77),
            DOMAIN_GENESIS_BUNDLE_BINDING,
            &payload,
        ));
    extra
        .bundle_binding
        .signatures
        .sort_by(|left, right| left.signer.cmp(&right.signer));
    expect_err(
        genesis::verify_genesis(&extra, &hub, true),
        "signer_not_admin",
    );
    let mut duplicate = genesis.clone();
    let copy = duplicate.bundle_binding.signatures[0].clone();
    duplicate.bundle_binding.signatures.push(copy);
    duplicate
        .bundle_binding
        .signatures
        .sort_by(|left, right| left.signer.cmp(&right.signer));
    expect_err(
        genesis::verify_genesis(&duplicate, &hub, true),
        "unsorted_list",
    );

    // Removing one admin binding signature leaves an incomplete genesis.
    let mut missing = genesis.clone();
    missing.bundle_binding.signatures.pop();
    expect_err(
        genesis::verify_genesis(&missing, &hub, true),
        "incomplete_genesis",
    );
}

#[test]
fn swapped_bundle_is_rejected_even_when_signed_by_the_real_old_host() {
    let fixture = HostFixture::new("binding-swap");
    let (bundle, genesis, hub) = fixture_genesis(&fixture);
    let impostor = key(0x66);
    let impostor_id = id_of(&impostor);

    // Sanity: the alternate bundle (same snapshot, `local-84t` dropped from excluded/pre-cutover)
    // is a valid bundle when the real old host signs it.
    let host_signed_alt = bundle_without_local_84t(&fixture, &fixture.hub);
    assert_ne!(host_signed_alt.bundle_hash, bundle.bundle_hash);
    assert!(!host_signed_alt
        .body
        .pre_cutover_tokens
        .iter()
        .any(|token| token.name == "local-84t"));
    bundle::verify_bundle(&host_signed_alt, &hub).expect("validly host-signed alternate bundle");

    // Swapping it behind the unchanged admin-signed genesis fails the binding check.
    let mut swapped = genesis.clone();
    swapped.bundle = host_signed_alt.clone();
    let error = expect_err(
        genesis::verify_genesis(&swapped, &hub, true),
        "genesis_bundle_mismatch",
    );
    assert!(error.detail.contains("rollback_metadata_digest"));

    // The same holds for direct bundle tampering without re-signing (hash check first).
    let mut tampered = genesis.clone();
    let dropped = token_id("local-84t");
    tampered
        .bundle
        .body
        .excluded_tokens
        .retain(|token| token.id != dropped);
    tampered
        .bundle
        .body
        .pre_cutover_tokens
        .retain(|token| token.id != dropped);
    expect_err(
        genesis::verify_genesis(&tampered, &hub, true),
        "bundle_hash_mismatch",
    );

    // An impostor-signed swapped bundle is refused at the pinned old-host check.
    let impostor_signed_alt = bundle_without_local_84t(&fixture, &impostor);
    let mut swapped_impostor = genesis.clone();
    swapped_impostor.bundle = impostor_signed_alt;
    expect_err(
        genesis::verify_genesis(&swapped_impostor, &hub, true),
        "bundle_signer_mismatch",
    );

    // Even pointing --host-pubkey at the impostor's own key cannot pass: the binding signatures
    // are by the real admins over the original attested metadata.
    let mut forged = genesis.clone();
    let alt = bundle_without_local_84t(&fixture, &impostor);
    forged.bundle = alt.clone();
    forged.bundle_binding.bundle_hash = alt.bundle_hash.clone();
    forged.bundle_binding.rollback_metadata_digest =
        bundle::rollback_metadata_digest(&alt.body).expect("alt digest");
    expect_err(
        genesis::verify_genesis(&forged, &impostor_id, true),
        "bad_binding_signature",
    );
    expect_err(
        genesis::verify_genesis(&forged, &hub, true),
        "bundle_signer_mismatch",
    );

    // Import and both rollback commands reject the swapped bundle/genesis too.
    let temp = TempDir::new("binding-swap-data");
    let data = member_data(&temp, "hub", &fixture.hub, false);

    let mut swapped_for_import = genesis.clone();
    swapped_for_import.bundle = host_signed_alt.clone();
    let import_data = TempDir::new("binding-swap-import");
    let import_dir = member_data(&import_data, "hub", &fixture.hub, false);
    expect_err(
        genesis::import_genesis(
            &swapped_for_import,
            &hub,
            &import_options(&import_dir, None),
        ),
        "genesis_bundle_mismatch",
    );
    assert!(!genesis::has_hostless_ledger(&import_dir));

    // rollback-plan: supplied bundle differs from the admin-attested embedded bundle.
    expect_err(
        rollback::build_rollback_plan(&host_signed_alt, &genesis, &hub, &data, NOW),
        "rollback_mismatch",
    );
    // rollback-plan: genesis itself carries the swapped bundle.
    expect_err(
        rollback::build_rollback_plan(&host_signed_alt, &swapped, &hub, &data, NOW),
        "genesis_bundle_mismatch",
    );
    // rollback-plan: supplied impostor-signed bundle fails the pinned host check.
    let impostor_signed_alt = bundle_without_local_84t(&fixture, &impostor);
    expect_err(
        rollback::build_rollback_plan(&impostor_signed_alt, &genesis, &hub, &data, NOW),
        "bundle_signer_mismatch",
    );
    // rollback-check: same three refusals.
    expect_err(
        rollback::rollback_check(
            std::slice::from_ref(&data),
            &host_signed_alt,
            &genesis,
            &hub,
        ),
        "rollback_mismatch",
    );
    expect_err(
        rollback::rollback_check(
            std::slice::from_ref(&data),
            &host_signed_alt,
            &swapped,
            &hub,
        ),
        "genesis_bundle_mismatch",
    );
    expect_err(
        rollback::rollback_check(&[data], &impostor_signed_alt, &genesis, &hub),
        "bundle_signer_mismatch",
    );
}

#[test]
fn wrong_or_malformed_expected_old_host_is_rejected_everywhere() {
    let fixture = HostFixture::new("binding-host-pin");
    let (bundle, genesis, hub) = fixture_genesis(&fixture);
    let wrong_host = fixture.nine_id();
    let temp = TempDir::new("binding-host-pin-data");
    let data = member_data(&temp, "hub", &fixture.hub, false);

    // Bundle verification requires a well-formed pinned signer and fails closed on mismatch.
    expect_err(
        bundle::verify_bundle(&bundle, "not-a-key"),
        "invalid_host_pubkey",
    );
    expect_err(
        bundle::verify_bundle(&bundle, &wrong_host),
        "bundle_signer_mismatch",
    );
    bundle::verify_bundle(&bundle, &hub).expect("pinned host verifies");

    // Genesis verification, prepare/build, import and both rollback commands.
    expect_err(
        genesis::verify_genesis(&genesis, &wrong_host, true),
        "bundle_signer_mismatch",
    );
    expect_err(
        genesis::verify_genesis(&genesis, &wrong_host, false),
        "bundle_signer_mismatch",
    );
    expect_err(
        genesis::prepare_genesis(
            &bundle,
            &wrong_host,
            Some(&"ab".repeat(32)),
            Some(fixture.now_ms + 5_000),
            fixture.now_ms,
        ),
        "bundle_signer_mismatch",
    );
    expect_err(
        genesis::build_genesis(
            &bundle,
            &wrong_host,
            &[
                fixture.hub.clone(),
                fixture.nine.clone(),
                fixture.eight.clone(),
            ],
            Some(&"ab".repeat(32)),
            Some(fixture.now_ms + 5_000),
            fixture.now_ms,
        ),
        "bundle_signer_mismatch",
    );
    let import_temp = TempDir::new("binding-host-pin-import");
    let import_dir = member_data(&import_temp, "hub", &fixture.hub, false);
    expect_err(
        genesis::import_genesis(&genesis, &wrong_host, &import_options(&import_dir, None)),
        "bundle_signer_mismatch",
    );
    expect_err(
        rollback::build_rollback_plan(&bundle, &genesis, &wrong_host, &data, NOW),
        "bundle_signer_mismatch",
    );
    expect_err(
        rollback::rollback_check(&[data], &bundle, &genesis, &wrong_host),
        "bundle_signer_mismatch",
    );
}

#[test]
fn rollback_plan_and_check_use_the_admin_attested_bundle_list() {
    let fixture = HostFixture::new("rollback-attested");
    let (bundle, genesis, hub) = fixture_genesis(&fixture);

    let temp = TempDir::new("rollback-attested-data");
    let data = member_data(&temp, "hub", &fixture.hub, false);
    genesis::import_genesis(&genesis, &hub, &import_options(&data, None)).expect("import");

    // One hostless admin write (revoke `work-dsh-mcp`) makes this an option-(b) rollback.
    let work_id = token_id("work-dsh-mcp");
    let revoke = OpRecord::sign(
        &fixture.hub,
        &genesis.group_id,
        &genesis.fence.id,
        &[],
        json!({"kind": "token_revoke", "token_id": work_id}),
    )
    .expect("revoke op");
    let mut ledger = read_ledger(&data);
    ledger.insert_op(revoke).expect("insert revoke");
    HostlessStore::new(&data)
        .save(&ledger)
        .expect("save ledger");

    let plan = rollback::build_rollback_plan(&bundle, &genesis, &hub, &data, NOW + 2_000)
        .expect("rollback plan");
    assert_eq!(plan.rollback_class, "lossy");
    assert_eq!(plan.rollback_option, "b");
    assert_eq!(plan.host_signer, hub);
    assert_eq!(plan.bundle_hash, genesis.bundle.bundle_hash);
    assert_eq!(
        plan.rollback_metadata_digest,
        genesis.bundle_binding.rollback_metadata_digest
    );
    assert_eq!(
        plan.rollback_metadata_digest,
        bundle::rollback_metadata_digest(&bundle.body).expect("digest")
    );

    // The option-(b) revocation list equals the admin-signed pre-cutover list, sorted by id, and
    // includes every active pre-cutover token: the healthy `device`-kind `local-84t` token too.
    assert_eq!(
        plan.revoke_on_restored_host,
        genesis.bundle.body.pre_cutover_tokens
    );
    let names: Vec<&str> = plan
        .revoke_on_restored_host
        .iter()
        .map(|token| token.name.as_str())
        .collect();
    assert_eq!(names.len(), 5);
    assert!(
        names.contains(&"local-84t"),
        "missing active device token: {names:?}"
    );
    let local = plan
        .revoke_on_restored_host
        .iter()
        .find(|token| token.name == "local-84t")
        .expect("local-84t present");
    assert_eq!(local.kind, "device");
    assert!(!local.migrated);
    assert_eq!(
        plan.device_kind_replacement_required
            .iter()
            .map(|token| token.name.as_str())
            .collect::<Vec<_>>(),
        vec!["local-84t"]
    );
    assert_eq!(
        plan.revoked_during_hostless
            .iter()
            .map(|token| token.name.as_str())
            .collect::<Vec<_>>(),
        vec!["work-dsh-mcp"]
    );

    // rollback-check authenticates the same inputs, reports the same signed list, and is clean
    // only for an existing member directory with a readable identity and no host-mode authority.
    let check = rollback::rollback_check(std::slice::from_ref(&data), &bundle, &genesis, &hub)
        .expect("rollback check");
    assert!(check.clean);
    assert_eq!(check.host_signer, hub);
    assert_eq!(check.bundle_hash, genesis.bundle.bundle_hash);
    assert_eq!(
        check.rollback_metadata_digest,
        genesis.bundle_binding.rollback_metadata_digest
    );
    assert_eq!(
        check.revoke_on_restored_host,
        genesis.bundle.body.pre_cutover_tokens
    );
    assert!(check
        .revoke_on_restored_host
        .iter()
        .any(|token| token.name == "local-84t"));
    assert_eq!(
        check
            .device_kind_replacement_required
            .iter()
            .map(|token| token.name.as_str())
            .collect::<Vec<_>>(),
        vec!["local-84t"]
    );
    assert_eq!(check.dirs[0].identity_id.as_deref(), Some(hub.as_str()));
    assert!(check.dirs[0].exists);
    assert!(check.dirs[0].problems.is_empty());
}

#[test]
fn rollback_check_rejects_missing_or_identity_less_data_paths() {
    let fixture = HostFixture::new("rollback-check-paths");
    let (bundle, genesis, hub) = fixture_genesis(&fixture);
    let temp = TempDir::new("rollback-check-paths-data");

    // A typo/nonexistent path must not report clean.
    let missing = temp.join("typo-data");
    let report = rollback::rollback_check(std::slice::from_ref(&missing), &bundle, &genesis, &hub)
        .expect("report for missing path");
    assert!(!report.clean);
    let dir = &report.dirs[0];
    assert!(!dir.exists);
    assert!(!dir.clean);
    assert!(dir
        .problems
        .iter()
        .any(|problem| problem.contains("does not exist")));
    assert!(dir.identity_id.is_none());

    // An existing directory with no identity is not a usable member data directory.
    let no_identity = temp.join("empty-dir");
    fs::create_dir_all(&no_identity).expect("create dir");
    let report =
        rollback::rollback_check(std::slice::from_ref(&no_identity), &bundle, &genesis, &hub)
            .expect("report for identity-less dir");
    assert!(!report.clean);
    assert!(report.dirs[0].exists);
    assert!(!report.dirs[0].clean);
    assert!(report.dirs[0]
        .problems
        .iter()
        .any(|problem| problem.contains("identity.key")));

    // A member data directory with a readable identity but old host-mode authority is not clean.
    let host_mode = member_data(&temp, "host-mode", &fixture.nine, true);
    let report = rollback::rollback_check(&[host_mode], &bundle, &genesis, &hub).expect("report");
    assert!(!report.clean);
    assert!(report.dirs[0].exists);
    assert_eq!(
        report.dirs[0].hard_files,
        vec!["group-client.json".to_owned()]
    );
    assert!(report.dirs[0].problems.is_empty());
    assert!(report.dirs[0].host_mode);

    // One bad path in a multi-member check makes the whole gate not clean.
    let clean = member_data(&temp, "clean", &fixture.hub, false);
    let report = rollback::rollback_check(&[clean, missing], &bundle, &genesis, &hub)
        .expect("report for mixed dirs");
    assert!(!report.clean);
    assert!(report.dirs[0].clean);
    assert!(!report.dirs[1].clean);
}

#[test]
fn bundle_pre_cutover_and_excluded_consistency_is_enforced() {
    let fixture = HostFixture::new("pre-cutover-consistency");
    let hub = fixture.hub_id();
    let base = fixture.export_default();
    bundle::verify_bundle(&base, &hub).expect("baseline bundle verifies");

    // Pre-cutover name/kind/scope/expiry must agree with the migrated token row.
    let work_id = token_id("work-dsh-mcp");
    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let pre = body
            .pre_cutover_tokens
            .iter_mut()
            .find(|token| token.id == work_id)
            .expect("work pre row");
        pre.name = "renamed".to_owned();
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );

    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let pre = body
            .pre_cutover_tokens
            .iter_mut()
            .find(|token| token.id == work_id)
            .expect("work pre row");
        pre.kind = "device".to_owned();
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );

    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let pre = body
            .pre_cutover_tokens
            .iter_mut()
            .find(|token| token.id == work_id)
            .expect("work pre row");
        pre.scope = vec![hub.clone()];
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );

    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let pre = body
            .pre_cutover_tokens
            .iter_mut()
            .find(|token| token.id == work_id)
            .expect("work pre row");
        pre.expires_at_ms = Some(NOW + 1);
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );

    // Excluded metadata (name/scope/kind) must agree with the excluded row and the pre row.
    let local_id = token_id("local-84t");
    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let excluded = body
            .excluded_tokens
            .iter_mut()
            .find(|token| token.id == local_id)
            .expect("local excluded row");
        excluded.name = "renamed".to_owned();
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );

    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let excluded = body
            .excluded_tokens
            .iter_mut()
            .find(|token| token.id == local_id)
            .expect("local excluded row");
        excluded.scope = vec![hub.clone()];
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );

    // A device-kind exclusion whose rows claim fleet kind contradicts the reason semantics.
    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let pre = body
            .pre_cutover_tokens
            .iter_mut()
            .find(|token| token.id == local_id)
            .expect("local pre row");
        pre.kind = "fleet".to_owned();
        let excluded = body
            .excluded_tokens
            .iter_mut()
            .find(|token| token.id == local_id)
            .expect("local excluded row");
        excluded.kind = "fleet".to_owned();
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );

    // An "expired" exclusion must carry a pre-cutover expiry at or before the export instant.
    let expired_id = token_id("expired-fleet");
    let mutated = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let pre = body
            .pre_cutover_tokens
            .iter_mut()
            .find(|token| token.id == expired_id)
            .expect("expired pre row");
        pre.expires_at_ms = Some(NOW + 100_000);
    });
    expect_err(
        bundle::verify_bundle(&mutated, &hub),
        "pre_cutover_mismatch",
    );
}

#[test]
fn bundle_and_genesis_reads_and_arrays_are_capped() {
    let fixture = HostFixture::new("bundle-caps");
    let hub = fixture.hub_id();

    // Excluded / pre-cutover counts and legacy scope lengths are capped before scanning.
    let excluded_cap = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let base = body.excluded_tokens[0].clone();
        body.excluded_tokens = (0..=MAX_BUNDLE_EXCLUDED_TOKENS)
            .map(|index| {
                let mut token = base.clone();
                token.id = util::sha256_hex(format!("excluded-cap-{index}").as_bytes());
                token
            })
            .collect();
    });
    expect_err(bundle::verify_bundle(&excluded_cap, &hub), "cap_exceeded");

    let pre_cap = resign_bundle_with(&fixture, &fixture.hub, |body| {
        let base = body.pre_cutover_tokens[0].clone();
        body.pre_cutover_tokens = (0..=MAX_BUNDLE_PRE_CUTOVER_TOKENS)
            .map(|index| {
                let mut token = base.clone();
                token.id = util::sha256_hex(format!("pre-cap-{index}").as_bytes());
                token
            })
            .collect();
    });
    expect_err(bundle::verify_bundle(&pre_cap, &hub), "cap_exceeded");

    let scope_cap = resign_bundle_with(&fixture, &fixture.hub, |body| {
        body.excluded_tokens[0].scope = (0..=MAX_LEGACY_SCOPE_DEVICES)
            .map(|index| util::sha256_hex(format!("scope-device-{index}").as_bytes()))
            .collect();
    });
    expect_err(bundle::verify_bundle(&scope_cap, &hub), "cap_exceeded");

    let pre_scope_cap = resign_bundle_with(&fixture, &fixture.hub, |body| {
        body.pre_cutover_tokens[0].scope = (0..=MAX_LEGACY_SCOPE_DEVICES)
            .map(|index| util::sha256_hex(format!("pre-scope-device-{index}").as_bytes()))
            .collect();
    });
    expect_err(bundle::verify_bundle(&pre_scope_cap, &hub), "cap_exceeded");

    // Oversized bundle/genesis files are refused before parsing.
    let temp = TempDir::new("bundle-caps-files");
    let big_bundle = temp.join("big-bundle.json");
    fs::write(&big_bundle, vec![b' '; MAX_BUNDLE_FILE_BYTES + 1]).expect("write big bundle");
    expect_err(bundle::read_bundle(&big_bundle), "bundle_too_large");
    let big_genesis = temp.join("big-genesis.json");
    fs::write(&big_genesis, vec![b' '; MAX_GENESIS_FILE_BYTES + 1]).expect("write big genesis");
    expect_err(genesis::read_genesis(&big_genesis), "genesis_too_large");
}

#[test]
fn export_and_import_refuse_while_the_recorded_old_host_port_is_live() {
    let fixture = HostFixture::new("old-host-guard");
    let options = fixture.options(&[&fixture.hub, &fixture.nine, &fixture.eight]);
    let port_file = fixture.data.join("device.port");

    // A live listener on the recorded 2.2.0 device port refuses export.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind old host probe");
    let live_port = listener.local_addr().expect("probe addr").port();
    write_private(&port_file, format!("{live_port}\n").as_bytes());
    let error = expect_err(bundle::export_bundle(&options), "old_host_running");
    assert!(error.detail.contains(&live_port.to_string()));
    drop(listener);

    // A recorded port with no listener (stopped host) passes.
    let closed_port = {
        let probe = TcpListener::bind("127.0.0.1:0").expect("bind closed port probe");
        probe.local_addr().expect("probe addr").port()
    };
    write_private(&port_file, format!("{closed_port}\n").as_bytes());
    let bundle = bundle::export_bundle(&options).expect("export after old host stop");
    let genesis = fixture.build(&bundle);
    let hub = fixture.hub_id();

    // Import refuses while the old host port is live again, before touching `control/`/`secrets/`.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind old host probe");
    let live_port = listener.local_addr().expect("probe addr").port();
    write_private(&port_file, format!("{live_port}\n").as_bytes());
    let backup = fixture.dir.join("offline-backup");
    expect_err(
        genesis::import_genesis(
            &genesis,
            &hub,
            &import_options(&fixture.data, Some(backup.clone())),
        ),
        "old_host_running",
    );
    assert!(!genesis::has_hostless_ledger(&fixture.data));
    assert!(fixture.data.join("control/group.json").is_file());
    drop(listener);

    write_private(&port_file, format!("{closed_port}\n").as_bytes());
    let imported =
        genesis::import_genesis(&genesis, &hub, &import_options(&fixture.data, Some(backup)))
            .expect("import after old host stop");
    assert_eq!(imported.status, "imported");
}

#[test]
fn cli_requires_host_pubkey_and_rollback_check_fails_closed() {
    let fixture = HostFixture::new("cli-binding");
    let (bundle, genesis, hub) = fixture_genesis(&fixture);
    let temp = TempDir::new("cli-binding-files");
    let bundle_path = temp.join("bundle.json");
    let genesis_path = temp.join("genesis.json");
    bundle::write_bundle(&bundle_path, &bundle).expect("write bundle");
    genesis::write_genesis(&genesis_path, &genesis).expect("write genesis");
    let swapped_path = temp.join("bundle-swapped.json");
    bundle::write_bundle(
        &swapped_path,
        &bundle_without_local_84t(&fixture, &fixture.hub),
    )
    .expect("write swapped bundle");
    let data = member_data(&temp, "member", &fixture.hub, false);
    let missing = temp.join("typo-data");
    let unsigned_path = temp.join("unsigned.json");

    let bundle_s = bundle_path.to_str().expect("utf8 path");
    let genesis_s = genesis_path.to_str().expect("utf8 path");
    let swapped_s = swapped_path.to_str().expect("utf8 path");
    let data_s = data.to_str().expect("utf8 path");
    let missing_s = missing.to_str().expect("utf8 path");
    let unsigned_s = unsigned_path.to_str().expect("utf8 path");
    let wrong_host = fixture.nine_id();

    // verify-bundle: required, well-formed, pinned old-host signer.
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "verify-bundle",
            "--bundle",
            bundle_s,
            "--host-pubkey",
            &hub,
        ]),
        Some(ExitCode::from(0))
    );
    assert_eq!(
        cli_exit(&["hostless-genesis", "verify-bundle", "--bundle", bundle_s,]),
        Some(ExitCode::from(2))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "verify-bundle",
            "--bundle",
            bundle_s,
            "--host-pubkey",
            "not-a-key",
        ]),
        Some(ExitCode::from(2))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "verify-bundle",
            "--bundle",
            bundle_s,
            "--host-pubkey",
            &wrong_host,
        ]),
        Some(ExitCode::from(1))
    );

    // prepare/import/rollback-plan refuse without the pinned signer (usage exit 2).
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "prepare",
            "--bundle",
            bundle_s,
            "--out",
            unsigned_s,
        ]),
        Some(ExitCode::from(2))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "prepare",
            "--bundle",
            bundle_s,
            "--host-pubkey",
            &hub,
            "--out",
            unsigned_s,
        ]),
        Some(ExitCode::from(0))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "import",
            "--genesis",
            genesis_s,
            "--data",
            data_s,
        ]),
        Some(ExitCode::from(2))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "rollback-plan",
            "--bundle",
            bundle_s,
            "--genesis",
            genesis_s,
            "--data",
            data_s,
        ]),
        Some(ExitCode::from(2))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "rollback-plan",
            "--bundle",
            bundle_s,
            "--genesis",
            genesis_s,
            "--host-pubkey",
            &hub,
            "--data",
            data_s,
        ]),
        Some(ExitCode::from(0))
    );

    // rollback-check: clean only for an existing data dir with identity; missing path exits 1;
    // swapped bundle is a refusal (exit 1), not a clean report.
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "rollback-check",
            "--bundle",
            bundle_s,
            "--genesis",
            genesis_s,
            "--host-pubkey",
            &hub,
            "--data",
            data_s,
        ]),
        Some(ExitCode::from(0))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "rollback-check",
            "--bundle",
            bundle_s,
            "--genesis",
            genesis_s,
            "--host-pubkey",
            &hub,
            "--data",
            missing_s,
        ]),
        Some(ExitCode::from(1))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "rollback-check",
            "--bundle",
            swapped_s,
            "--genesis",
            genesis_s,
            "--host-pubkey",
            &hub,
            "--data",
            data_s,
        ]),
        Some(ExitCode::from(1))
    );
    assert_eq!(
        cli_exit(&[
            "hostless-genesis",
            "rollback-check",
            "--bundle",
            bundle_s,
            "--genesis",
            genesis_s,
            "--data",
            data_s,
        ]),
        Some(ExitCode::from(2))
    );
}
