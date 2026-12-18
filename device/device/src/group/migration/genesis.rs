//! Genesis preparation, co-signing, verification and import into the hostless store.
//!
//! The genesis fence is built from the signed migration bundle and validated by the slice-1
//! state core exactly as slice 2 will load it: `group_id` is derived from the bundle hash and a
//! recorded genesis nonce (never invented by a machine later), the snapshot is
//! `bundle::snapshot_from_bundle`, every genesis admin signs the unsigned fence body under the
//! core's fence domain, and import writes `<data>/group-hostless/v1/ledger.json` through
//! [`crate::group::fence::HostlessStore`] as a genesis-only ledger (empty `fences`, empty `ops`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};

use crate::group::fence::{
    build_genesis as core_build_genesis, verify_fence_signature, FenceKind, FenceReason,
    FenceRecord, HostlessStore, Ledger, SignatureEntry,
};

use super::bundle::{
    read_bundle, snapshot_from_bundle, verify_bundle, write_bundle, Bundle, BundleReport,
};
use super::error::{err, MigrationError, Result};
use super::hoststore::{read_identity_key, IDENTITY_FILE};
use super::legacy::{self, LegacyFacts};
use super::util::{
    self, decode_hex_exact, encode_hex, is_id, key_id, now_ms as wall_now, read_seed_key,
    DOMAIN_FENCE,
};

/// Format marker for a hostless genesis bundle (bundle + nonce + fence + signatures).
pub const GENESIS_FORMAT: &str = "summrise-hostless-genesis";
/// Genesis schema version.
pub const GENESIS_VERSION: u32 = 1;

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
    /// Whether every admin has signed (`Ledger::new` validated).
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
pub fn prepare_genesis(
    bundle: &Bundle,
    nonce: Option<&str>,
    as_of_ms: Option<u64>,
    now_ms: u64,
) -> Result<GenesisFile> {
    verify_bundle(bundle, None)?;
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
    let genesis = GenesisFile {
        format: GENESIS_FORMAT.to_owned(),
        version: GENESIS_VERSION,
        bundle: bundle.clone(),
        genesis_nonce: nonce,
        group_id,
        as_of_ms,
        fence,
    };
    verify_genesis(&genesis, false)?;
    Ok(genesis)
}

/// Merge genesis inputs and add signatures from `keys`; validate the ledger when complete.
///
/// Every input must describe the same unsigned genesis (same bundle hash, nonce, group id,
/// timestamp and fence body). Signatures from all inputs are unioned by signer; a conflicting
/// signature for one signer is refused rather than first-wins. Non-admin keys are refused.
pub fn sign_genesis(
    inputs: &[GenesisFile],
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
    let mut admins: Vec<String> = Vec::new();
    let admins_set: std::collections::BTreeSet<String>;

    for input in inputs {
        let report = verify_genesis(input, false)?;
        let payload = input
            .fence
            .signing_payload()
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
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
    }
    let base = base.expect("inputs is non-empty");
    admins_set = admins.iter().cloned().collect();

    let payload = base
        .fence
        .signing_payload()
        .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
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
    }

    let mut merged = base;
    merged.fence.signatures = signatures.into_values().collect();
    let signed: Vec<String> = merged
        .fence
        .signatures
        .iter()
        .map(|entry| entry.signer.clone())
        .collect();
    let complete = signed == admins;
    if complete {
        let ledger = Ledger::new(merged.fence.clone())
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
        let resolved = ledger
            .resolve()
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
        if resolved.head.id != merged.fence.id || resolved.snapshot != merged.fence.snapshot {
            return err(
                "genesis_invalid",
                "the state core resolved a different snapshot than the genesis fence carries",
            );
        }
    } else {
        merged
            .fence
            .verify_envelope()
            .map_err(|error| MigrationError::new("genesis_invalid", error.to_string()))?;
        if require_complete {
            return err(
                "incomplete_genesis",
                format!(
                    "genesis needs {} admin signature(s) but has {}: {}",
                    admins.len(),
                    signed.len(),
                    admins
                        .iter()
                        .filter(|admin| !signed.contains(admin))
                        .cloned()
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            );
        }
    }
    Ok(merged)
}

/// Prepare and fully sign a genesis in one step (used by the pilot/test-group dry run and by a
/// single-operator ceremony where the admin keys are present on the signing medium).
pub fn build_genesis(
    bundle: &Bundle,
    keys: &[SigningKey],
    nonce: Option<&str>,
    as_of_ms: Option<u64>,
    now_ms: u64,
) -> Result<GenesisFile> {
    let unsigned = prepare_genesis(bundle, nonce, as_of_ms, now_ms)?;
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
    verify_genesis(&built, true)?;
    Ok(built)
}

/// Verify a genesis document's bundle, derivation, mapping, signatures and (when complete)
/// the state core's own `Ledger::new` validation.
pub fn verify_genesis(genesis: &GenesisFile, require_complete: bool) -> Result<GenesisReport> {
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
    let bundle_report: BundleReport = verify_bundle(&genesis.bundle, None)?;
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
    let complete = signers == admins;
    if require_complete && !complete {
        return err(
            "incomplete_genesis",
            format!(
                "genesis needs signatures from every admin ({}); it has {}",
                admins.join(", "),
                if signers.is_empty() {
                    "none".to_owned()
                } else {
                    signers.join(", ")
                }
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
        genesis_nonce: genesis.genesis_nonce.clone(),
        as_of_ms: genesis.as_of_ms,
        epoch: bundle_report.epoch,
        members: bundle_report.members,
        admins,
        signers,
        complete,
        tokens: bundle_report.migrated_tokens,
    })
}

/// Read a genesis document (shape only; call [`verify_genesis`] before trusting it).
pub fn read_genesis(path: &Path) -> Result<GenesisFile> {
    util::read_json(path, "genesis_unreadable", "genesis document")
}

/// Write a genesis document owner-only.
pub fn write_genesis(path: &Path, genesis: &GenesisFile) -> Result<()> {
    let bytes = util::pretty_json(genesis)?;
    util::write_private_file(path, &bytes)
}

/// Verify the bundle file against an expected old host id.
pub fn verify_bundle_file(path: &Path, expected_signer: Option<&str>) -> Result<BundleReport> {
    let bundle = read_bundle(path)?;
    verify_bundle(&bundle, expected_signer)
}

/// Write a bundle file owner-only (re-exported for the CLI).
pub fn write_bundle_file(path: &Path, bundle: &Bundle) -> Result<()> {
    write_bundle(path, bundle)
}

fn hostless_store_error(error: crate::group::fence::StoreError) -> MigrationError {
    MigrationError::new("hostless_store_error", error.to_string())
}

/// Import a complete genesis into one device's data directory.
///
/// Preconditions enforced here, in order:
/// 1. the genesis is complete and valid (`verify_genesis(..., true)` + state-core `Ledger::new`);
/// 2. the device has an owner-only identity key and that device id is a genesis member;
/// 3. old 2.2.0 group authority files are absent from the live data directory — either already
///    retired or moved to the offline backup directory by `--retire-legacy`;
/// 4. no different hostless ledger already exists (an identical one is idempotent).
pub fn import_genesis(genesis: &GenesisFile, options: &ImportOptions) -> Result<ImportReport> {
    let report = verify_genesis(genesis, true)?;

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
