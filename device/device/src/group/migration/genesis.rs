//! Genesis preparation, co-signing, verification and import into the hostless store.
//!
//! The genesis fence is built from the signed migration bundle and validated by the slice-1
//! state core exactly as slice 2 will load it: `group_id` is derived from the bundle hash and a
//! recorded genesis nonce (never invented by a machine later), the snapshot is
//! `bundle::snapshot_from_bundle`, every genesis admin signs the unsigned fence body under the
//! core's fence domain, and import writes `<data>/group-hostless/v1/ledger.json` through
//! [`crate::group::fence::HostlessStore`] as a genesis-only ledger (empty `fences`, empty `ops`).
//!
//! The state core's genesis fence signature covers only the snapshot (plus nonce and derived
//! group id). It does not cover the bundle's [`bundle::BundleBody::bundle_hash`] or the
//! `pre_cutover_tokens`/`excluded_tokens` rows that rollback option (b) consumes. Every genesis
//! admin therefore also signs a [`GenesisBundleBinding`] under its own domain
//! ([`DOMAIN_GENESIS_BUNDLE_BINDING`]): it commits the bundle hash and
//! [`bundle::rollback_metadata_digest`] to the fence id, group id and nonce. Verification checks
//! that binding against the embedded bundle and requires one valid binding signature per genesis
//! admin, so swapping the bundle (even for one validly signed by the pinned old host) or altering
//! pre-cutover/excluded metadata fails closed. Every bundle/genesis API also takes the pinned
//! old-host device id (`expected_host_signer`) and refuses a bundle signed by any other key.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::group::fence::{
    build_genesis as core_build_genesis, canonical_json, verify_fence_signature, FenceKind,
    FenceReason, FenceRecord, HostlessStore, Ledger, SignatureEntry,
};

use super::bundle::{
    read_bundle, rollback_metadata_digest, snapshot_from_bundle, verify_bundle, Bundle,
    BundleReport, MAX_BUNDLE_FILE_BYTES,
};
use super::error::{err, MigrationError, Result};
use super::hoststore::{read_identity_key, IDENTITY_FILE};
use super::legacy::{self, LegacyFacts};
use super::util::{
    self, decode_hex_exact, encode_hex, key_id, now_ms as wall_now, read_seed_key, DOMAIN_FENCE,
};

/// Format marker for a hostless genesis bundle (bundle + nonce + fence + signatures).
pub const GENESIS_FORMAT: &str = "summrise-hostless-genesis";
/// Genesis schema version. Version 2 adds the admin-signed [`GenesisBundleBinding`]; version 1
/// documents (which did not bind the bundle) are refused.
pub const GENESIS_VERSION: u32 = 2;
/// Domain for the genesis admin attestation that binds the migration bundle and rollback
/// accounting to the genesis document (distinct from the state core's fence domain).
pub const DOMAIN_GENESIS_BUNDLE_BINDING: &str = "summrise-hostless-genesis-bundle-binding-v1";
/// Format marker for the admin-signed bundle binding.
pub const GENESIS_BUNDLE_BINDING_FORMAT: &str = "summrise-hostless-genesis-bundle-binding";
/// Bundle binding schema version.
pub const GENESIS_BUNDLE_BINDING_VERSION: u32 = 1;
/// Hard cap on a genesis JSON file read from disk (embedded bundle + fence + binding).
pub const MAX_GENESIS_FILE_BYTES: usize = 2 * MAX_BUNDLE_FILE_BYTES;

/// Admin-quorum attestation binding a migration bundle to the genesis that imports it.
///
/// The state core's genesis fence signature covers only the snapshot, so the fence alone does
/// not cover `bundle_hash`, `excluded_tokens` or `pre_cutover_tokens`. Rollback option (b)
/// derives its revocation list from those rows, so every genesis admin also signs this canonical
/// record over `group_id`, `genesis_nonce`, `fence_id`, `bundle_hash` and
/// `rollback_metadata_digest` (see [`binding_payload`]). A swapped bundle or altered
/// pre-cutover/excluded metadata therefore fails verification even when the replacement bundle
/// carries a valid old-host signature.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenesisBundleBinding {
    /// [`GENESIS_BUNDLE_BINDING_FORMAT`].
    pub format: String,
    /// [`GENESIS_BUNDLE_BINDING_VERSION`].
    pub version: u32,
    /// New hostless group id (ties the binding to the genesis fence derivation).
    pub group_id: String,
    /// Recorded genesis nonce.
    pub genesis_nonce: String,
    /// Genesis fence record id.
    pub fence_id: String,
    /// SHA-256 of the migration bundle's canonical body (the bundle identity).
    pub bundle_hash: String,
    /// SHA-256 of the canonical pre-cutover + excluded token accounting (see
    /// [`bundle::rollback_metadata_digest`]).
    pub rollback_metadata_digest: String,
    /// One signature per genesis admin over [`binding_payload`], sorted by signer and unique.
    pub signatures: Vec<SignatureEntry>,
}

/// The genesis document: the signed migration bundle, the recorded nonce and the signed fence.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GenesisFile {
    /// [`GENESIS_FORMAT`].
    pub format: String,
    /// [`GENESIS_VERSION`].
    pub version: u32,
    /// The signed migration bundle this genesis is derived from.
    pub bundle: Bundle,
    /// The recorded 32-byte nonce (64 lowercase hex) the new group id is derived from.
    pub genesis_nonce: String,
    /// The new 64-hex hostless group id, derived from the bundle hash and nonce.
    pub group_id: String,
    /// Genesis timestamp (Unix ms), covered by the fence id and signatures.
    pub as_of_ms: u64,
    /// The genesis fence; `signatures` carries one admin signature per genesis admin when complete.
    pub fence: FenceRecord,
    /// Admin-quorum attestation binding the embedded migration bundle and its rollback
    /// accounting to this genesis; `signatures` carries one binding signature per admin when
    /// complete.
    pub bundle_binding: GenesisBundleBinding,
}

/// The outcome of verifying a genesis document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GenesisReport {
    /// Format/version accepted.
    pub format: String,
    /// New hostless group id.
    pub group_id: String,
    /// Genesis record id (the ledger's root fence).
    pub genesis_id: String,
    /// Bundle hash the group id was derived from.
    pub bundle_hash: String,
    /// Old host id the bundle signature was verified against (the operator-pinned signer).
    pub bundle_signer: String,
    /// Digest of the bundle's pre-cutover/excluded accounting committed by the admin binding.
    pub rollback_metadata_digest: String,
    /// Recorded genesis nonce.
    pub genesis_nonce: String,
    /// Genesis timestamp.
    pub as_of_ms: u64,
    /// Epoch E carried into the snapshot.
    pub epoch: u64,
    /// Members, sorted by id.
    pub members: Vec<String>,
    /// Admins, sorted by id.
    pub admins: Vec<String>,
    /// Admin signers present, sorted by id.
    pub signers: Vec<String>,
    /// Admin signers on the bundle binding, sorted by id.
    pub binding_signers: Vec<String>,
    /// Whether every admin signed both the genesis fence and the bundle binding (`Ledger::new`
    /// validated the fence).
    pub complete: bool,
    /// Number of migrated fleet tokens.
    pub tokens: usize,
}

/// Options for importing a genesis into one device's data directory.
#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// The device's data directory (`<data>`); the ledger lands under `group-hostless/v1/`.
    pub data_dir: PathBuf,
    /// Optional explicit identity key file (defaults to `<data>/identity.key`).
    pub identity_key_file: Option<PathBuf>,
    /// Optional offline backup directory for old 2.2.0 authority files; when set, the old
    /// authority files are moved there before the ledger is written.
    pub retire_legacy: Option<PathBuf>,
    /// Import instant for the retirement manifest.
    pub now_ms: u64,
}

/// What an import did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportReport {
    /// `"imported"` for a fresh ledger or `"already_imported"` for an identical existing one.
    pub status: String,
    /// The data directory the ledger was written under.
    pub data_dir: String,
    /// The committed ledger path (`<data>/group-hostless/v1/ledger.json`).
    pub ledger_path: String,
    /// This device's id, verified to be a genesis member.
    pub device_id: String,
    /// New hostless group id.
    pub group_id: String,
    /// Genesis record id.
    pub genesis_id: String,
    /// Bundle hash.
    pub bundle_hash: String,
    /// Epoch E.
    pub epoch: u64,
    /// Members, sorted.
    pub members: Vec<String>,
    /// Admins, sorted.
    pub admins: Vec<String>,
    /// Migrated token count.
    pub tokens: usize,
    /// Old authority files moved to the offline backup, when `--retire-legacy` was used.
    pub retired: Option<legacy::RetireReport>,
    /// Advisory legacy files left in place (not authority; noted for the operator).
    pub legacy_advisories: Vec<legacy::LegacyFile>,
}

/// The state core's group-id derivation for a genesis fence (SHA-256 over the canonical unsigned
/// genesis body and nonce, domain `summrise-group-id-v1`). Delegates to the core so the migration
/// tool can never derive a different id than slice 1/2.
pub fn derive_group_id(fence: &FenceRecord) -> Result<String> {
    fence
        .derive_group_id()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))
}

impl GenesisBundleBinding {
    /// Build the unsigned binding body for a genesis document and its verified bundle.
    fn unsigned_for(
        bundle: &Bundle,
        group_id: &str,
        genesis_nonce: &str,
        fence_id: &str,
    ) -> Result<Self> {
        Ok(Self {
            format: GENESIS_BUNDLE_BINDING_FORMAT.to_owned(),
            version: GENESIS_BUNDLE_BINDING_VERSION,
            group_id: group_id.to_owned(),
            genesis_nonce: genesis_nonce.to_owned(),
            fence_id: fence_id.to_owned(),
            bundle_hash: bundle.bundle_hash.clone(),
            rollback_metadata_digest: rollback_metadata_digest(&bundle.body)?,
            signatures: Vec::new(),
        })
    }
}

/// Canonical bytes every genesis admin signs for the bundle binding.
///
/// Built from a private body struct so only the named fields are covered: never `signatures` and
/// never an unknown side field.
fn binding_payload(binding: &GenesisBundleBinding) -> Result<Vec<u8>> {
    #[derive(Serialize)]
    struct BindingBody<'a> {
        format: &'a str,
        version: u32,
        group_id: &'a str,
        genesis_nonce: &'a str,
        fence_id: &'a str,
        bundle_hash: &'a str,
        rollback_metadata_digest: &'a str,
    }
    let value = serde_json::to_value(BindingBody {
        format: binding.format.as_str(),
        version: binding.version,
        group_id: binding.group_id.as_str(),
        genesis_nonce: binding.genesis_nonce.as_str(),
        fence_id: binding.fence_id.as_str(),
        bundle_hash: binding.bundle_hash.as_str(),
        rollback_metadata_digest: binding.rollback_metadata_digest.as_str(),
    })
    .map_err(|error| MigrationError::new("encode_failed", error.to_string()))?;
    canonical_json(&value)
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))
}

/// Verify the bundle binding against the verified genesis fields and bundle, and return its
/// admin signers. Shape/field disagreements are `genesis_bundle_mismatch`; a bad admin signature
/// is `bad_binding_signature`; a non-admin signer is `signer_not_admin`.
fn verify_bundle_binding(
    genesis: &GenesisFile,
    admins: &[String],
    require_complete: bool,
) -> Result<Vec<String>> {
    let binding = &genesis.bundle_binding;
    if binding.format != GENESIS_BUNDLE_BINDING_FORMAT {
        return err(
            "genesis_binding_format",
            format!("unknown genesis bundle binding format {:?}", binding.format),
        );
    }
    if binding.version != GENESIS_BUNDLE_BINDING_VERSION {
        return err(
            "genesis_binding_version",
            format!(
                "unsupported genesis bundle binding version {}",
                binding.version
            ),
        );
    }
    let expected_digest = rollback_metadata_digest(&genesis.bundle.body)?;
    let mut mismatched: Vec<&str> = Vec::new();
    if binding.group_id != genesis.group_id {
        mismatched.push("group_id");
    }
    if binding.genesis_nonce != genesis.genesis_nonce {
        mismatched.push("genesis_nonce");
    }
    if binding.fence_id != genesis.fence.id {
        mismatched.push("fence_id");
    }
    if binding.bundle_hash != genesis.bundle.bundle_hash {
        mismatched.push("bundle_hash");
    }
    if binding.rollback_metadata_digest != expected_digest {
        mismatched.push("rollback_metadata_digest");
    }
    if !mismatched.is_empty() {
        return err(
            "genesis_bundle_mismatch",
            format!(
                "the admin-signed bundle binding disagrees with the genesis document and embedded bundle on: {}; refusing a swapped bundle or altered pre-cutover/excluded metadata",
                mismatched.join(", ")
            ),
        );
    }

    let payload = binding_payload(binding)?;
    let mut previous: Option<&str> = None;
    for entry in &binding.signatures {
        if !admins.iter().any(|admin| admin == &entry.signer) {
            return err(
                "signer_not_admin",
                format!(
                    "genesis bundle-binding signature by {} is not a genesis admin; every genesis admin signs and no one else",
                    entry.signer
                ),
            );
        }
        if previous.is_some_and(|prev| prev >= entry.signer.as_str()) {
            return err(
                "unsorted_list",
                "genesis bundle-binding signatures must be sorted by signer and unique",
            );
        }
        previous = Some(&entry.signer);
        if !util::verify_domain(
            &entry.signer,
            &entry.sig,
            DOMAIN_GENESIS_BUNDLE_BINDING,
            &payload,
        ) {
            return err(
                "bad_binding_signature",
                format!(
                    "the genesis bundle-binding signature by {} does not verify",
                    entry.signer
                ),
            );
        }
    }
    let signers: Vec<String> = binding
        .signatures
        .iter()
        .map(|entry| entry.signer.clone())
        .collect();
    if require_complete && signers != admins {
        return err(
            "incomplete_genesis",
            format!(
                "the bundle binding needs signatures from every genesis admin ({}); it has {}",
                admins.join(", "),
                if signers.is_empty() {
                    "none".to_owned()
                } else {
                    signers.join(", ")
                }
            ),
        );
    }
    Ok(signers)
}

/// Build the unsigned genesis fence from a bundle, nonce and timestamp.
pub fn build_unsigned_fence(
    bundle: &Bundle,
    nonce: &str,
    as_of_ms: u64,
) -> Result<(String, FenceRecord)> {
    if as_of_ms == 0 {
        return err(
            "invalid_timestamp",
            "the genesis timestamp must be positive",
        );
    }
    if decode_hex_exact::<32>(nonce).is_none() {
        return err(
            "invalid_genesis_nonce",
            "the genesis nonce must be 64 lowercase hex (32 bytes)",
        );
    }
    let snapshot = snapshot_from_bundle(&bundle.body)?;
    let mut fence = FenceRecord {
        v: 1,
        kind: FenceKind::Genesis,
        group_id: String::new(),
        generation: 0,
        prev_fence: None,
        reason: FenceReason::Genesis,
        as_of_ms,
        genesis_nonce: Some(nonce.to_owned()),
        snapshot,
        ops: Vec::new(),
        signatures: Vec::new(),
        admin_acceptances: Vec::new(),
        member_acceptances: Vec::new(),
        anchor_sig: None,
        id: String::new(),
    };
    // The group id is derived from the canonical unsigned genesis body and nonce; the record id
    // then covers the derived group id, the nonce and the snapshot.
    fence.group_id = fence
        .derive_group_id()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
    fence.id = fence
        .compute_id()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
    fence
        .verify_envelope()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
    Ok((fence.group_id.clone(), fence))
}

/// Prepare an unsigned genesis document from a signed migration bundle.
///
/// The nonce is either the operator's recorded 64-hex value (reproducible cutover) or generated
/// from the OS CSPRNG and written into the genesis document, so verification and re-derivation
/// never depend on the clock or on hidden state.
///
/// `expected_host_signer` is the old host device id pinned out of band; the bundle must be signed
/// by it. The returned document carries the unsigned [`GenesisBundleBinding`] that admins sign
/// alongside the fence.
pub fn prepare_genesis(
    bundle: &Bundle,
    expected_host_signer: &str,
    nonce: Option<&str>,
    as_of_ms: Option<u64>,
    now_ms: u64,
) -> Result<GenesisFile> {
    verify_bundle(bundle, expected_host_signer)?;
    let nonce = match nonce {
        Some(explicit) => {
            if decode_hex_exact::<32>(explicit).is_none() {
                return err(
                    "invalid_genesis_nonce",
                    "the genesis nonce must be 64 lowercase hex (32 bytes)",
                );
            }
            explicit.to_owned()
        }
        None => {
            let mut bytes = [0u8; 32];
            OsRng.fill_bytes(&mut bytes);
            encode_hex(&bytes)
        }
    };
    let as_of_ms = match as_of_ms {
        Some(explicit) => explicit,
        None => {
            let now = if now_ms == 0 { wall_now() } else { now_ms };
            now.max(1)
        }
    };
    let (group_id, fence) = build_unsigned_fence(bundle, &nonce, as_of_ms)?;
    let bundle_binding = GenesisBundleBinding::unsigned_for(bundle, &group_id, &nonce, &fence.id)?;
    let genesis = GenesisFile {
        format: GENESIS_FORMAT.to_owned(),
        version: GENESIS_VERSION,
        bundle: bundle.clone(),
        genesis_nonce: nonce,
        group_id,
        as_of_ms,
        fence,
        bundle_binding,
    };
    verify_genesis(&genesis, expected_host_signer, false)?;
    Ok(genesis)
}

/// Merge genesis inputs and add signatures from `keys`; validate the ledger when complete.
///
/// Every input must describe the same unsigned genesis (same bundle hash, nonce, group id,
/// timestamp, fence body and bundle binding). Fence signatures and bundle-binding signatures
/// from all inputs are unioned by signer; a conflicting signature for one signer is refused
/// rather than first-wins. Non-admin keys are refused.
pub fn sign_genesis(
    inputs: &[GenesisFile],
    expected_host_signer: &str,
    keys: &[SigningKey],
    require_complete: bool,
) -> Result<GenesisFile> {
    if inputs.is_empty() {
        return err(
            "no_genesis_inputs",
            "at least one --in genesis file is required",
        );
    }
    let mut base: Option<GenesisFile> = None;
    let mut signatures: BTreeMap<String, SignatureEntry> = BTreeMap::new();
    let mut binding_signatures: BTreeMap<String, SignatureEntry> = BTreeMap::new();
    let mut admins: Vec<String> = Vec::new();

    for input in inputs {
        let report = verify_genesis(input, expected_host_signer, false)?;
        let payload = input
            .fence
            .signing_payload()
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
        let input_binding_payload = binding_payload(&input.bundle_binding)?;
        match &base {
            None => {
                admins = report.admins.clone();
                base = Some(input.clone());
            }
            Some(first) => {
                if first.bundle.bundle_hash != input.bundle.bundle_hash
                    || first.genesis_nonce != input.genesis_nonce
                    || first.group_id != input.group_id
                    || first.as_of_ms != input.as_of_ms
                    || first.fence.id != input.fence.id
                {
                    return err(
                        "genesis_mismatch",
                        "the genesis inputs disagree on the bundle hash, nonce, group id, timestamp or fence id",
                    );
                }
                let first_payload = first
                    .fence
                    .signing_payload()
                    .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
                if first_payload != payload {
                    return err(
                        "genesis_mismatch",
                        "the genesis inputs carry different unsigned fence bodies",
                    );
                }
                let first_binding_payload = binding_payload(&first.bundle_binding)?;
                if first_binding_payload != input_binding_payload {
                    return err(
                        "genesis_mismatch",
                        "the genesis inputs carry different bundle-binding bodies",
                    );
                }
            }
        }
        for entry in &input.fence.signatures {
            match signatures.get(&entry.signer) {
                Some(existing) if existing.sig != entry.sig => {
                    return err(
                        "conflicting_signature",
                        format!("signer {} supplied two different signatures", entry.signer),
                    );
                }
                Some(_) => {}
                None => {
                    signatures.insert(entry.signer.clone(), entry.clone());
                }
            }
        }
        for entry in &input.bundle_binding.signatures {
            match binding_signatures.get(&entry.signer) {
                Some(existing) if existing.sig != entry.sig => {
                    return err(
                        "conflicting_signature",
                        format!(
                            "signer {} supplied two different bundle-binding signatures",
                            entry.signer
                        ),
                    );
                }
                Some(_) => {}
                None => {
                    binding_signatures.insert(entry.signer.clone(), entry.clone());
                }
            }
        }
    }
    let base = base.expect("inputs is non-empty");
    let admins_set: BTreeSet<String> = admins.iter().cloned().collect();

    let payload = base
        .fence
        .signing_payload()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
    let binding_payload = binding_payload(&base.bundle_binding)?;
    for key in keys {
        let signer = key_id(key);
        if !admins_set.contains(&signer) {
            return err(
                "signer_not_admin",
                format!(
                    "the supplied key {signer} is not a genesis admin; every genesis admin signs and no one else"
                ),
            );
        }
        let entry = SignatureEntry::sign(key, DOMAIN_FENCE, &payload);
        match signatures.get(&signer) {
            Some(existing) if existing.sig != entry.sig => {
                return err(
                    "conflicting_signature",
                    format!("signer {signer} supplied two different signatures"),
                );
            }
            Some(_) => {}
            None => {
                signatures.insert(signer.clone(), entry);
            }
        }
        let binding_entry =
            SignatureEntry::sign(key, DOMAIN_GENESIS_BUNDLE_BINDING, &binding_payload);
        match binding_signatures.get(&signer) {
            Some(existing) if existing.sig != binding_entry.sig => {
                return err(
                    "conflicting_signature",
                    format!("signer {signer} supplied two different bundle-binding signatures"),
                );
            }
            Some(_) => {}
            None => {
                binding_signatures.insert(signer.clone(), binding_entry);
            }
        }
    }

    let mut merged = base;
    merged.fence.signatures = signatures.into_values().collect();
    merged.bundle_binding.signatures = binding_signatures.into_values().collect();
    // Re-verify the merged result: complete when both the fence and the bundle binding carry
    // every admin signature; `Ledger::new` validates the fence when complete.
    verify_genesis(&merged, expected_host_signer, require_complete)?;
    Ok(merged)
}

/// Prepare and fully sign a genesis in one step (used by the pilot/test-group dry run and by a
/// single-operator ceremony where the admin keys are present on the signing medium).
pub fn build_genesis(
    bundle: &Bundle,
    expected_host_signer: &str,
    keys: &[SigningKey],
    nonce: Option<&str>,
    as_of_ms: Option<u64>,
    now_ms: u64,
) -> Result<GenesisFile> {
    let unsigned = prepare_genesis(bundle, expected_host_signer, nonce, as_of_ms, now_ms)?;
    let admins = unsigned.fence.snapshot.admins.clone();
    let mut keys_by_id: BTreeMap<String, &SigningKey> = BTreeMap::new();
    for key in keys {
        keys_by_id.insert(key_id(key), key);
    }
    let missing: Vec<&String> = admins
        .iter()
        .filter(|admin| !keys_by_id.contains_key(admin.as_str()))
        .collect();
    let extra: Vec<&String> = keys_by_id
        .keys()
        .filter(|signer| !admins.contains(signer))
        .collect();
    if !extra.is_empty() {
        return err(
            "signer_not_admin",
            format!(
                "the supplied key(s) {} are not genesis admins; every genesis admin signs and no one else",
                extra
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    if !missing.is_empty() {
        return err(
            "incomplete_genesis",
            format!(
                "genesis needs every admin key; missing {}",
                missing
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    // Use the state core's own genesis builder (nonce-derived group id, sorted snapshot, admin
    // signatures under the fence domain), then assert it is the same fence the prepared document
    // described before replacing it.
    let ordered: Vec<&SigningKey> = admins
        .iter()
        .map(|admin| *keys_by_id.get(admin).expect("checked above"))
        .collect();
    let snapshot = unsigned.fence.snapshot.clone();
    let core_fence = core_build_genesis(
        &ordered,
        &snapshot.name,
        &snapshot.members,
        snapshot.epoch,
        unsigned.as_of_ms,
        &snapshot.anchor_pubkey,
        snapshot.policy.clone(),
        snapshot.tokens.clone(),
        &unsigned.genesis_nonce,
    )
    .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
    if core_fence.id != unsigned.fence.id
        || core_fence.group_id != unsigned.group_id
        || core_fence.genesis_nonce != unsigned.fence.genesis_nonce
    {
        return err(
            "genesis_invalid",
            "the state core built a different genesis than the prepared fence; refusing",
        );
    }
    let mut built = unsigned;
    built.fence = core_fence;
    // The core fence signatures cover only the snapshot; every admin also signs the bundle
    // binding that commits the bundle hash and pre-cutover/excluded accounting.
    let binding_bytes = binding_payload(&built.bundle_binding)?;
    built.bundle_binding.signatures = ordered
        .iter()
        .map(|key| SignatureEntry::sign(key, DOMAIN_GENESIS_BUNDLE_BINDING, &binding_bytes))
        .collect();
    built
        .bundle_binding
        .signatures
        .sort_by(|left, right| left.signer.cmp(&right.signer));
    verify_genesis(&built, expected_host_signer, true)?;
    Ok(built)
}

/// Verify a genesis document's bundle, derivation, mapping, signatures and (when complete)
/// the state core's own `Ledger::new` validation.
///
/// `expected_host_signer` is the old host device id pinned out of band; both the embedded bundle
/// signature and the admin-signed [`GenesisBundleBinding`] are checked against it. A swapped
/// bundle, wrong old-host key, or pre-cutover/excluded metadata that differs from the
/// admin-signed digest is refused.
pub fn verify_genesis(
    genesis: &GenesisFile,
    expected_host_signer: &str,
    require_complete: bool,
) -> Result<GenesisReport> {
    if genesis.format != GENESIS_FORMAT {
        return err(
            "genesis_format",
            format!("unknown genesis format {:?}", genesis.format),
        );
    }
    if genesis.version != GENESIS_VERSION {
        return err(
            "genesis_version",
            format!("unsupported genesis version {}", genesis.version),
        );
    }
    let bundle_report: BundleReport = verify_bundle(&genesis.bundle, expected_host_signer)?;
    if decode_hex_exact::<32>(&genesis.genesis_nonce).is_none() {
        return err(
            "invalid_genesis_nonce",
            "the genesis nonce must be 64 lowercase hex (32 bytes)",
        );
    }
    if genesis.as_of_ms == 0 {
        return err("invalid_timestamp", "as_of_ms must be positive");
    }

    // The fence must carry exactly the snapshot the bundle maps to.
    let expected = snapshot_from_bundle(&genesis.bundle.body)?;
    let fence = &genesis.fence;
    fence
        .verify_envelope()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
    if fence.kind != FenceKind::Genesis || fence.reason != FenceReason::Genesis {
        return err("genesis_invalid", "the fence is not a genesis record");
    }
    if fence.generation != 0 || fence.prev_fence.is_some() {
        return err(
            "genesis_invalid",
            "genesis must be generation 0 with no prev_fence",
        );
    }
    if fence.genesis_nonce.as_deref() != Some(genesis.genesis_nonce.as_str()) {
        return err(
            "genesis_mismatch",
            "the fence genesis_nonce does not equal the recorded genesis nonce",
        );
    }
    let derived = derive_group_id(fence)?;
    if derived != genesis.group_id {
        return err(
            "group_id_mismatch",
            format!(
                "the derived group id {derived} does not equal the recorded {}",
                genesis.group_id
            ),
        );
    }
    if !fence.ops.is_empty() {
        return err("genesis_invalid", "genesis carries no operations");
    }
    if fence.anchor_sig.is_some()
        || !fence.admin_acceptances.is_empty()
        || !fence.member_acceptances.is_empty()
    {
        return err(
            "genesis_invalid",
            "genesis carries no anchor signature or acceptances",
        );
    }
    if !fence.snapshot.revocations.is_empty() {
        return err("genesis_invalid", "genesis carries no revocations");
    }
    if fence.group_id != genesis.group_id {
        return err(
            "group_id_mismatch",
            "the fence group_id does not equal the genesis group id",
        );
    }
    if fence.as_of_ms != genesis.as_of_ms {
        return err(
            "genesis_mismatch",
            "the fence as_of_ms does not equal the genesis timestamp",
        );
    }
    if fence.snapshot != expected {
        return err(
            "snapshot_mismatch",
            "the genesis snapshot does not equal the snapshot derived from the bundle",
        );
    }
    let computed_id = fence
        .compute_id()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
    if fence.id != computed_id {
        return err(
            "bad_record_id",
            "the genesis id does not match its unsigned content",
        );
    }

    let admins = fence.snapshot.admins.clone();
    let mut previous: Option<&str> = None;
    for entry in &fence.signatures {
        if !admins.iter().any(|admin| admin == &entry.signer) {
            return err(
                "signer_not_admin",
                format!(
                    "genesis signature by {} is not a genesis admin; every genesis admin signs and no one else",
                    entry.signer
                ),
            );
        }
        if previous.is_some_and(|prev| prev >= entry.signer.as_str()) {
            return err(
                "unsorted_list",
                "genesis signatures must be sorted by signer and unique",
            );
        }
        previous = Some(&entry.signer);
        if !verify_fence_signature(entry, fence) {
            return err(
                "bad_signature",
                format!("the genesis signature by {} does not verify", entry.signer),
            );
        }
    }
    let signers: Vec<String> = fence
        .signatures
        .iter()
        .map(|entry| entry.signer.clone())
        .collect();
    let binding_signers = verify_bundle_binding(genesis, &admins, false)?;
    let complete = signers == admins && binding_signers == admins;
    if require_complete && !complete {
        let missing_fence: Vec<&str> = admins
            .iter()
            .filter(|admin| !signers.contains(admin))
            .map(String::as_str)
            .collect();
        let missing_binding: Vec<&str> = admins
            .iter()
            .filter(|admin| !binding_signers.contains(admin))
            .map(String::as_str)
            .collect();
        return err(
            "incomplete_genesis",
            format!(
                "genesis needs signatures from every admin ({}) on both the fence and the bundle binding; missing fence signature(s): [{}]; missing binding signature(s): [{}]",
                admins.join(", "),
                missing_fence.join(", "),
                missing_binding.join(", ")
            ),
        );
    }
    if complete {
        let ledger = Ledger::new(fence.clone())
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
        let resolved = ledger
            .resolve()
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
        if resolved.head.id != fence.id || resolved.snapshot != fence.snapshot {
            return err(
                "genesis_invalid",
                "the state core resolved a different snapshot than the genesis fence carries",
            );
        }
        let live = ledger
            .live(genesis.as_of_ms)
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
        if live.snapshot != fence.snapshot {
            return err(
                "genesis_invalid",
                "the state core's live reduction differs from the genesis snapshot",
            );
        }
    }

    Ok(GenesisReport {
        format: genesis.format.clone(),
        group_id: genesis.group_id.clone(),
        genesis_id: fence.id.clone(),
        bundle_hash: genesis.bundle.bundle_hash.clone(),
        bundle_signer: bundle_report.signer.clone(),
        rollback_metadata_digest: bundle_report.rollback_metadata_digest.clone(),
        genesis_nonce: genesis.genesis_nonce.clone(),
        as_of_ms: genesis.as_of_ms,
        epoch: bundle_report.epoch,
        members: bundle_report.members,
        admins,
        signers,
        binding_signers,
        complete,
        tokens: bundle_report.migrated_tokens,
    })
}

/// Read a genesis document (shape only; call [`verify_genesis`] before trusting it).
pub fn read_genesis(path: &Path) -> Result<GenesisFile> {
    super::bundle::read_capped_json(
        path,
        MAX_GENESIS_FILE_BYTES,
        "genesis_unreadable",
        "genesis_too_large",
        "genesis document",
    )
}

/// Write a genesis document owner-only.
pub fn write_genesis(path: &Path, genesis: &GenesisFile) -> Result<()> {
    let bytes = util::pretty_json(genesis)?;
    util::write_private_file(path, &bytes)
}

/// Verify the bundle file against an expected old host id.
pub fn verify_bundle_file(path: &Path, expected_host_signer: &str) -> Result<BundleReport> {
    let bundle = read_bundle(path)?;
    verify_bundle(&bundle, expected_host_signer)
}

fn hostless_store_error(error: crate::group::fence::StoreError) -> MigrationError {
    MigrationError::new("hostless_store_error", error.to_string())
}

/// Import a complete genesis into one device's data directory.
///
/// Preconditions enforced here, in order:
/// 1. the genesis is complete and valid (`verify_genesis(..., expected_host_signer, true)` +
///    state-core `Ledger::new`), including the admin-signed bundle binding;
/// 2. the old host is not still listening on its recorded `device.port` (a live old host could
///    race the retirement move of `control/`/`secrets/`);
/// 3. the device has an owner-only identity key and that device id is a genesis member;
/// 4. old 2.2.0 group authority files are absent from the live data directory — either already
///    retired or moved to the offline backup directory by `--retire-legacy`;
/// 5. no different hostless ledger already exists (an identical one is idempotent).
pub fn import_genesis(
    genesis: &GenesisFile,
    expected_host_signer: &str,
    options: &ImportOptions,
) -> Result<ImportReport> {
    let report = verify_genesis(genesis, expected_host_signer, true)?;
    super::bundle::ensure_old_host_stopped(&options.data_dir)?;

    // ---- identity: this machine must be a member of the genesis ----
    let identity_path = options
        .identity_key_file
        .clone()
        .unwrap_or_else(|| options.data_dir.join(IDENTITY_FILE));
    let device_id = if !identity_path.exists() {
        return err(
            "identity_missing",
            format!(
                "no device identity at {}; import runs on each genesis member (ensure the device identity exists or pass --identity-key)",
                identity_path.display()
            ),
        );
    } else {
        read_identity_key(&identity_path)?.1
    };
    if !report.members.iter().any(|member| member == &device_id) {
        return err(
            "import_device_not_member",
            format!(
                "this device ({device_id}) is not a genesis member; import the genesis on the member machines only"
            ),
        );
    }

    // ---- legacy authority: refuse or retire before hostless state is written ----
    let before: LegacyFacts = legacy::inspect_legacy_facts(&options.data_dir);
    let retired = if before.hard_files.is_empty() {
        None
    } else if let Some(backup_dir) = &options.retire_legacy {
        let retired =
            legacy::retire_legacy_authority(&options.data_dir, backup_dir, options.now_ms)?;
        let after = legacy::inspect_legacy_facts(&options.data_dir);
        if !after.hard_files.is_empty() {
            return err(
                "legacy_authority_present",
                format!(
                    "old 2.2.0 group authority files remain after retirement: {}",
                    after
                        .hard_files
                        .iter()
                        .map(|file| file.relative_path.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
        Some(retired)
    } else {
        return err(
            "legacy_authority_present",
            format!(
                "live 2.2.0 group authority files are present in {}: {}; archive them to the offline rollback backup and re-run with --retire-legacy <backup-dir> (the move is recorded in a manifest; identity.key, console.json and audit.db stay)",
                options.data_dir.display(),
                before
                    .hard_files
                    .iter()
                    .map(|file| file.relative_path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    };

    // ---- write the genesis-only ledger through the slice-1 store ----
    let store = HostlessStore::new(&options.data_dir);
    let ledger_path = store.ledger_path();
    let existing = store.load().map_err(hostless_store_error)?;
    let status = match existing {
        Some(ledger) => {
            if ledger.genesis_id() == genesis.fence.id && ledger.group_id() == report.group_id {
                let resolved = ledger.resolve().map_err(|error| {
                    MigrationError::new("hostless_store_error", error.to_string())
                })?;
                if resolved.snapshot != genesis.fence.snapshot {
                    return err(
                        "hostless_state_exists",
                        "an existing hostless ledger has the same genesis id but a different snapshot",
                    );
                }
                "already_imported"
            } else {
                return err(
                    "hostless_state_exists",
                    format!(
                        "{} already holds hostless group {} (genesis {}); refusing to replace it with group {} (genesis {})",
                        ledger_path.display(),
                        ledger.group_id(),
                        ledger.genesis_id(),
                        report.group_id,
                        report.genesis_id
                    ),
                );
            }
        }
        None => {
            let ledger = Ledger::new(genesis.fence.clone())
                .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
            store.save(&ledger).map_err(hostless_store_error)?;
            // Read it back through the same store path slice 2 uses and compare the state.
            let reloaded = store.load().map_err(hostless_store_error)?.ok_or_else(|| {
                MigrationError::new(
                    "hostless_store_error",
                    "the imported ledger is not readable after save",
                )
            })?;
            let resolved = reloaded
                .resolve()
                .map_err(|error| MigrationError::new("hostless_store_error", error.to_string()))?;
            if reloaded.genesis_id() != genesis.fence.id
                || reloaded.group_id() != report.group_id
                || resolved.snapshot != genesis.fence.snapshot
            {
                return err(
                    "hostless_store_error",
                    "the imported ledger does not reload to the genesis snapshot",
                );
            }
            "imported"
        }
    };

    // A retired read-only backup copy does not need to be in the live data directory.
    let after = legacy::inspect_legacy_facts(&options.data_dir);
    Ok(ImportReport {
        status: status.to_owned(),
        data_dir: options.data_dir.display().to_string(),
        ledger_path: ledger_path.display().to_string(),
        device_id,
        group_id: report.group_id,
        genesis_id: report.genesis_id,
        bundle_hash: report.bundle_hash,
        epoch: report.epoch,
        members: report.members,
        admins: report.admins,
        tokens: report.tokens,
        retired,
        legacy_advisories: after.advisory_files,
    })
}

/// The hostless ledger path for a data directory (diagnostics).
pub fn ledger_path_for(data_dir: &Path) -> PathBuf {
    HostlessStore::new(data_dir).ledger_path()
}

/// Whether a device's data directory carries a hostless ledger.
pub fn has_hostless_ledger(data_dir: &Path) -> bool {
    fs::metadata(ledger_path_for(data_dir)).is_ok_and(|metadata| metadata.is_file())
}

/// Read a key file for the CLI (admin signing keys are the devices' `identity.key` seeds).
pub fn read_admin_key(path: &Path) -> Result<SigningKey> {
    read_seed_key(path)
}

#[cfg(test)]
#[path = "binding_tests.rs"]
mod binding_tests;
