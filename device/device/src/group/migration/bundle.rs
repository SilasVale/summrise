//! The signed migration bundle: the 2.2.0 host's authoritative export for the flag-day
//! cutover (design §10.1).
//!
//! The bundle carries the group name, the allowlisted members with their names, the
//! post-migration admin set, the offline recovery anchor public key, the policy, the workspace
//! epoch E and the token mapping valid at E. The old host identity signs the canonical body;
//! the bundle hash is the SHA-256 of those canonical bytes. Nothing here reads or writes a token
//! plaintext: the 2.2.0 store holds only hashes and metadata, and the bundle carries metadata
//! only (no `last_used_ms`, no bearer).

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Read;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use summrise_control::store::tokens::TokenKind;

use crate::group::fence::{
    canonical_json, normalize_group_name, normalize_token_name, GroupPolicy, Snapshot, TokenRecord,
    MAX_MEMBERS, MAX_TOKENS, MAX_TOOLS,
};

use super::error::{err, fail, MigrationError, Result};
use super::hoststore::{self, HostStore, IDENTITY_FILE};
use super::util::{
    self, device_name, is_id, is_signature, is_valid_tool_name, is_workspace_id, key_id,
    parse_pubkey, read_seed_key, sha256_hex, sign_domain, verify_domain, DOMAIN_MIGRATION_BUNDLE,
};

/// Format marker for a migration bundle.
pub const BUNDLE_FORMAT: &str = "summrise-hostless-migration-bundle";
/// Bundle schema version.
pub const BUNDLE_VERSION: u32 = 1;

// The state core owns the caps ([`MAX_MEMBERS`], [`MAX_TOKENS`], [`MAX_TOOLS`]); checking them
// here gives the operator a named refusal before the snapshot validator is reached (the snapshot
// validator remains the authority on the final shape) and keeps the bundle/import inside the
// fence-record and ledger size caps (`MAX_FENCE_RECORD_BYTES`, `MAX_LEDGER_BYTES`).

/// Why a 2.2.0 token is excluded from the hostless genesis snapshot.
pub const EXCLUDED_DEVICE_KIND: &str = "device_kind";
/// The token's `grant_epoch` is lower than the bundle epoch E.
pub const EXCLUDED_STALE_EPOCH: &str = "stale_epoch";
/// A legacy token with no `grant_epoch` at an epoch other than 1 (mapped to 1 only at E == 1).
pub const EXCLUDED_LEGACY_EPOCH_NONE: &str = "legacy_epoch_none";
/// The token's expiry is at or before the export instant.
pub const EXCLUDED_EXPIRED: &str = "expired";

/// Every exclusion reason the verifier accepts.
pub const EXCLUSION_REASONS: [&str; 4] = [
    EXCLUDED_DEVICE_KIND,
    EXCLUDED_STALE_EPOCH,
    EXCLUDED_LEGACY_EPOCH_NONE,
    EXCLUDED_EXPIRED,
];

/// Hard cap on the canonical bundle body bytes (the signed and hashed representation).
///
/// The state core's snapshot cap is 1 MiB; the bundle adds pre-cutover accounting and source
/// provenance, so 2 MiB leaves room while bounding hashing, parsing and verification work.
pub const MAX_BUNDLE_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Hard cap on a bundle JSON file read from disk (pretty-printed form).
pub const MAX_BUNDLE_FILE_BYTES: usize = 4 * 1024 * 1024;
/// Cap on excluded 2.2.0 tokens recorded for accounting and re-minting.
pub const MAX_BUNDLE_EXCLUDED_TOKENS: usize = 128;
/// Cap on the pre-cutover accounting list (every migrated + excluded token).
pub const MAX_BUNDLE_PRE_CUTOVER_TOKENS: usize = MAX_TOKENS + MAX_BUNDLE_EXCLUDED_TOKENS;
/// Cap on a legacy token scope recorded in `excluded_tokens`/`pre_cutover_tokens`. The state
/// core caps migrated scopes at 16 members; 2.2.0 scopes may name stale non-members too.
pub const MAX_LEGACY_SCOPE_DEVICES: usize = 64;

/// Timeout for the recorded-port old-host probe.
const OLD_HOST_PROBE_TIMEOUT: Duration = Duration::from_millis(250);

/// The host identity's signature over the canonical bundle body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleSignature {
    /// The old host device id (64-hex Ed25519 public key).
    pub signer: String,
    /// The domain string the signature covers; must equal [`DOMAIN_MIGRATION_BUNDLE`].
    pub domain: String,
    /// 128-hex Ed25519 signature over `domain || 0x00 || canonical_body`.
    pub sig: String,
}

/// Provenance of the exported bundle: which 2.2.0 files it was derived from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleSource {
    /// Group display name (normalized).
    pub group_name: String,
    /// The old host device id (`group.json.hub_device_id`), which must also be the signer.
    pub host_device_id: String,
    /// The old workspace id (32-hex), for provenance only.
    pub workspace_id: String,
    /// The workspace epoch E the bundle was exported at.
    pub workspace_epoch: u64,
    /// SHA-256 of the raw `control/group.json` bytes.
    pub group_json_sha256: String,
    /// SHA-256 of the raw `control/workspace.json` bytes.
    pub workspace_json_sha256: String,
    /// SHA-256 of the raw `control/devices.json` bytes.
    pub devices_json_sha256: String,
    /// SHA-256 of the raw `control/tokens.json` bytes.
    pub tokens_json_sha256: String,
    /// Read-only digest of the old audit index when present.
    pub audit_db: Option<hoststore::AuditDigest>,
}

/// One migrated member device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
pub struct BundleMember {
    /// 64-hex device id.
    pub id: String,
    /// Optional printable device name from `control/devices.json`.
    pub name: Option<String>,
}

/// One token that is valid at epoch E and migrates as a hostless fleet token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleToken {
    /// Preserved 2.2.0 token id (64-hex).
    pub id: String,
    /// Preserved 2.2.0 token hash (SHA-256 of the bearer), 64-hex.
    pub token_hash: String,
    /// Normalized token name.
    pub name: String,
    /// Always `"fleet"`: hostless v1 has fleet tokens only, and legacy `device` tokens are excluded.
    pub kind: String,
    /// Explicit, non-empty, sorted unique device scope (a subset of [`BundleBody::members`]).
    pub device_ids: Vec<String>,
    /// Sorted unique tool names, including plugin tool names (never filtered by a build registry).
    pub tools: Vec<String>,
    /// Operator consent to destructive tools.
    pub allow_destructive: bool,
    /// Creation time from the 2.2.0 row (accounting only; not part of the fence snapshot).
    pub created_at_ms: u64,
    /// Expiry, absent for a non-expiring token.
    pub expires_at_ms: Option<u64>,
    /// The epoch carried into the fence token record; always equals the bundle epoch E.
    pub grant_epoch: u64,
    /// Whether the old row had no `grant_epoch` and was mapped to epoch 1 at E == 1.
    pub legacy_epoch_none: bool,
    /// The old host device id recorded as the issuer in the fence token record.
    pub issuer: String,
}

/// A 2.2.0 token excluded from genesis, kept for operator accounting and re-minting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExcludedToken {
    /// 2.2.0 token id.
    pub id: String,
    /// 2.2.0 token hash.
    pub token_hash: String,
    /// 2.2.0 token name.
    pub name: String,
    /// `device` or `fleet`.
    pub kind: String,
    /// The 2.2.0 scope list as recorded.
    pub scope: Vec<String>,
    /// One of [`EXCLUSION_REASONS`].
    pub reason: String,
}

/// Every token active in the 2.2.0 store at export time, for rollback accounting (design §10.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreCutoverToken {
    /// 2.2.0 token id.
    pub id: String,
    /// 2.2.0 token hash.
    pub token_hash: String,
    /// 2.2.0 token name.
    pub name: String,
    /// `device` or `fleet`.
    pub kind: String,
    /// 2.2.0 scope list, sorted.
    pub scope: Vec<String>,
    /// Expiry, if any.
    pub expires_at_ms: Option<u64>,
    /// Whether this row is present in the hostless genesis token snapshot.
    pub migrated: bool,
}

/// A token whose legacy scope was narrowed to the allowlisted members with the explicit
/// `--materialize-legacy-scope` choice (design §13.6).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterializedScope {
    /// The token id whose scope was narrowed.
    pub token_id: String,
    /// The 2.2.0 scope list (sorted).
    pub old_scope: Vec<String>,
    /// The hostless scope (sorted, a non-empty subset of the members).
    pub new_scope: Vec<String>,
}

/// The signed body of a migration bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BundleBody {
    /// Export instant (Unix ms); token expiry exclusion is evaluated against it.
    pub exported_at_ms: u64,
    /// Provenance and 2.2.0 file digests.
    pub source: BundleSource,
    /// The operator's first-migration allowlist (sorted unique 64-hex ids).
    pub allowlist: Vec<String>,
    /// The hostless members (exactly the allowlist, sorted by id).
    pub members: Vec<BundleMember>,
    /// The post-migration admins (sorted unique ids, a non-empty subset of `members`).
    pub admins: Vec<String>,
    /// The offline recovery anchor public key (64-hex Ed25519 key).
    pub anchor_pubkey: String,
    /// Hostless group policy.
    pub policy: GroupPolicy,
    /// The workspace epoch E; genesis uses E, never a hard-coded 1.
    pub epoch: u64,
    /// The issuer recorded on the migrated fence token records (the old host device id).
    pub issuer: String,
    /// Migrated fleet tokens, sorted by id.
    pub tokens: Vec<BundleToken>,
    /// Excluded 2.2.0 tokens, sorted by id.
    pub excluded_tokens: Vec<ExcludedToken>,
    /// Every pre-cutover token, sorted by id, for rollback accounting and option (b).
    pub pre_cutover_tokens: Vec<PreCutoverToken>,
    /// Tokens whose scope was explicitly materialized to the allowlist.
    pub materialized_legacy_scopes: Vec<MaterializedScope>,
}

/// A complete signed migration bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    /// [`BUNDLE_FORMAT`].
    pub format: String,
    /// [`BUNDLE_VERSION`].
    pub version: u32,
    /// The signed body.
    pub body: BundleBody,
    /// The old host identity's signature over the canonical body.
    pub signature: BundleSignature,
    /// SHA-256 of the canonical body bytes, lowercase hex.
    pub bundle_hash: String,
}

/// What the operator supplies to build a bundle from an existing 2.2.0 host store.
#[derive(Clone, Debug)]
pub struct ExportOptions {
    /// The 2.2.0 host data directory (`<hub data>`).
    pub data_dir: PathBuf,
    /// The explicit migration member allowlist (the OPS-1 allowlist for the canary).
    pub allowlist: Vec<String>,
    /// Explicit post-migration admin set; `None` uses the old `group.json` admin roles.
    pub admins: Option<Vec<String>>,
    /// The offline recovery anchor public key (64-hex); the seed never enters the tool.
    pub anchor_pubkey: String,
    /// Hostless group policy (defaults to `GroupPolicy::default()`).
    pub policy: GroupPolicy,
    /// Minimum admins required at genesis (design §13.2: 3 for the canary; pilot may lower).
    pub min_admins: usize,
    /// Explicit operator choice to narrow legacy fleet scopes that name non-members to the
    /// allowlist (otherwise such a token is refused for operator decision).
    pub materialize_legacy_scope: bool,
    /// Optional issuer override for migrated token records (defaults to the old host id).
    pub issuer: Option<String>,
    /// Export instant (Unix ms); `--now-ms` in the CLI for reproducible tests.
    pub now_ms: u64,
    /// Optional explicit old-host identity key file (defaults to `<data>/identity.key`).
    pub host_key_file: Option<PathBuf>,
    /// Optional explicit audit index path (defaults to `<data>/audit.db`).
    pub audit_db: Option<PathBuf>,
    /// Refuse when no audit index is present to digest as evidence.
    pub require_audit: bool,
}

/// What a verified bundle reports (CLI and evidence output).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BundleReport {
    /// SHA-256 of the canonical body (the bundle identity).
    pub bundle_hash: String,
    /// The old host identity that signed the bundle.
    pub signer: String,
    /// Group display name.
    pub group_name: String,
    /// The workspace epoch E carried into genesis.
    pub epoch: u64,
    /// Members, sorted by id.
    pub members: Vec<String>,
    /// Admins, sorted by id.
    pub admins: Vec<String>,
    /// Number of migrated fleet tokens.
    pub migrated_tokens: usize,
    /// Number of excluded 2.2.0 tokens.
    pub excluded_tokens: usize,
    /// Number of pre-cutover tokens recorded for rollback accounting.
    pub pre_cutover_tokens: usize,
    /// Number of tokens whose scope was materialized.
    pub materialized_scopes: usize,
    /// Digest of the rollback-relevant pre-cutover/excluded token accounting, committed into the
    /// admin-signed genesis bundle binding.
    pub rollback_metadata_digest: String,
}

fn encode_error(error: crate::group::fence::FenceError) -> MigrationError {
    MigrationError::new("encode_failed", error.to_string())
}

/// Canonical bytes of a bundle body: the exact bytes the host signs and the bundle hash covers.
pub fn canonical_body_bytes(body: &BundleBody) -> Result<Vec<u8>> {
    let value =
        serde_json::to_value(body).map_err(|error| fail("encode_failed", error.to_string()))?;
    canonical_json(&value).map_err(encode_error)
}

/// Digest of the rollback-relevant token accounting in a bundle body: the canonical JSON of
/// `pre_cutover_tokens` and `excluded_tokens`.
///
/// This is committed into the admin-signed genesis bundle binding, so the option-(b) revocation
/// list and the `device`-kind replacement list are authenticated by the genesis admins, not only
/// by the old host signature. `bundle_hash` already covers the whole body; the explicit digest
/// names the exact rows rollback consumes and fails closed if those rows ever drift from it.
pub fn rollback_metadata_digest(body: &BundleBody) -> Result<String> {
    #[derive(Serialize)]
    struct RollbackMetadata<'a> {
        pre_cutover_tokens: &'a [PreCutoverToken],
        excluded_tokens: &'a [ExcludedToken],
    }
    let value = serde_json::to_value(RollbackMetadata {
        pre_cutover_tokens: &body.pre_cutover_tokens,
        excluded_tokens: &body.excluded_tokens,
    })
    .map_err(|error| fail("encode_failed", error.to_string()))?;
    let bytes = canonical_json(&value).map_err(encode_error)?;
    Ok(sha256_hex(&bytes))
}

/// Read a JSON document from a regular file with a hard byte cap before parsing.
///
/// Offline bundle/genesis/plan files are operator input: a huge or non-regular file must be named
/// as a refusal without being read into memory first. `too_large_code` is returned when the file
/// exceeds `max_bytes`.
pub(super) fn read_capped_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    max_bytes: usize,
    code: &'static str,
    too_large_code: &'static str,
    label: &str,
) -> Result<T> {
    let file = File::open(path).map_err(|error| {
        fail(
            code,
            format!("cannot read the {label} {}: {error}", path.display()),
        )
    })?;
    let metadata = file.metadata().map_err(|error| {
        fail(
            code,
            format!("cannot inspect the {label} {}: {error}", path.display()),
        )
    })?;
    if !metadata.is_file() {
        return err(
            code,
            format!("the {label} {} is not a regular file", path.display()),
        );
    }
    if metadata.len() > max_bytes as u64 {
        return err(
            too_large_code,
            format!(
                "the {label} {} is {} bytes, over the {max_bytes}-byte cap",
                path.display(),
                metadata.len()
            ),
        );
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            fail(
                code,
                format!("cannot read the {label} {}: {error}", path.display()),
            )
        })?;
    if bytes.len() > max_bytes {
        return err(
            too_large_code,
            format!(
                "the {label} {} exceeds the {max_bytes}-byte cap",
                path.display()
            ),
        );
    }
    serde_json::from_slice(&bytes).map_err(|error| {
        fail(
            code,
            format!("the {label} {} is not valid JSON: {error}", path.display()),
        )
    })
}

/// Read a bundle file (shape only; call [`verify_bundle`] before trusting it).
pub fn read_bundle(path: &Path) -> Result<Bundle> {
    read_capped_json(
        path,
        MAX_BUNDLE_FILE_BYTES,
        "bundle_unreadable",
        "bundle_too_large",
        "migration bundle",
    )
}

/// Refuse to read or retire a 2.2.0 host data directory while the old host's recorded
/// `device.port` still accepts local connections.
///
/// The migration tool holds no lock on the 2.2.0 control store: exporting while the host serves
/// can capture a torn snapshot, and `import --retire-legacy` would move `control/` out from under
/// it. A recorded port that answers a loopback connect is a hard refusal (`old_host_running`); a
/// stopped host or an offline copy without a recorded port passes. When the tool runs on another
/// machine, the operator's "stop the old host" flag-day barrier remains the control.
pub fn ensure_old_host_stopped(data_dir: &Path) -> Result<()> {
    let Some(port) = util::recorded_device_port(data_dir) else {
        return Ok(());
    };
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    match TcpStream::connect_timeout(&address, OLD_HOST_PROBE_TIMEOUT) {
        Ok(stream) => {
            drop(stream);
            err(
                "old_host_running",
                format!(
                    "the recorded 2.2.0 device port {port} in {} is accepting connections; stop the old host service and verify it is down before exporting or retiring its authority",
                    data_dir.display()
                ),
            )
        }
        Err(_) => Ok(()),
    }
}

/// Write a bundle file owner-only.
pub fn write_bundle(path: &Path, bundle: &Bundle) -> Result<()> {
    let bytes = util::pretty_json(bundle)?;
    util::write_private_file(path, &bytes)
}

/// Cross-check a pre-cutover row's expiry against the exclusion reason recorded for its excluded
/// token row, so rollback accounting cannot carry an expiry that contradicts why the token was
/// left out of the hostless snapshot.
fn check_exclusion_semantics(
    reason: &str,
    kind: &str,
    expires_at_ms: Option<u64>,
    exported_at_ms: u64,
    token_id: &str,
) -> Result<()> {
    match reason {
        EXCLUDED_DEVICE_KIND => {
            if kind != "device" {
                return err(
                    "pre_cutover_mismatch",
                    format!(
                        "pre-cutover token {token_id} is excluded for {EXCLUDED_DEVICE_KIND} but its kind is {kind:?}, not \"device\""
                    ),
                );
            }
        }
        EXCLUDED_EXPIRED => {
            if kind != "fleet" {
                return err(
                    "pre_cutover_mismatch",
                    format!(
                        "pre-cutover token {token_id} is excluded for {EXCLUDED_EXPIRED} but its kind is {kind:?}, not \"fleet\""
                    ),
                );
            }
            if !matches!(expires_at_ms, Some(expiry) if expiry <= exported_at_ms) {
                return err(
                    "pre_cutover_mismatch",
                    format!(
                        "pre-cutover token {token_id} is excluded as expired but its expiry {expires_at_ms:?} is not at or before the export instant {exported_at_ms}"
                    ),
                );
            }
        }
        EXCLUDED_STALE_EPOCH | EXCLUDED_LEGACY_EPOCH_NONE => {
            if kind != "fleet" {
                return err(
                    "pre_cutover_mismatch",
                    format!(
                        "pre-cutover token {token_id} is excluded for {reason} but its kind is {kind:?}, not \"fleet\""
                    ),
                );
            }
        }
        other => {
            return err(
                "invalid_exclusion_reason",
                format!("unknown exclusion reason {other:?}"),
            );
        }
    }
    Ok(())
}

fn normalize_id_list(field: &str, raw: &[String], code_dup: &'static str) -> Result<Vec<String>> {
    let mut ids = Vec::with_capacity(raw.len());
    let mut seen = BTreeSet::new();
    for entry in raw {
        let trimmed = entry.trim();
        if !is_id(trimmed) {
            return err(
                "invalid_id",
                format!("{field} entry {trimmed:?} is not 64 lowercase hex"),
            );
        }
        if !seen.insert(trimmed.to_owned()) {
            return err(code_dup, format!("{field} contains {trimmed} twice"));
        }
        ids.push(trimmed.to_owned());
    }
    ids.sort();
    Ok(ids)
}

/// Validate an anchor public key and its custody separation (an anchor equal to a member or
/// the old host key means the offline seed lives on a runtime machine; refuse).
pub fn validate_anchor(
    anchor_pubkey: &str,
    members: &[String],
    host_device_id: &str,
) -> Result<()> {
    if !is_id(anchor_pubkey) || parse_pubkey(anchor_pubkey).is_none() {
        return err(
            "invalid_anchor_key",
            "the recovery anchor public key must be a 64-lower-hex Ed25519 public key",
        );
    }
    if members.iter().any(|member| member == anchor_pubkey) {
        return err(
            "anchor_is_member",
            "the recovery anchor public key equals a member device id; generate a separate offline anchor key pair",
        );
    }
    if anchor_pubkey == host_device_id {
        return err(
            "anchor_is_member",
            "the recovery anchor public key equals the old host device id; generate a separate offline anchor key pair",
        );
    }
    Ok(())
}

fn map_kind(token_kind: Option<TokenKind>, has_list: bool) -> Result<(TokenKind, &'static str)> {
    let inferred = if has_list {
        TokenKind::Fleet
    } else {
        TokenKind::Device
    };
    if let Some(written) = token_kind {
        if written != inferred {
            return err(
                "token_kind_mismatch",
                "a token's written kind disagrees with its device scope shape",
            );
        }
    }
    let name = match inferred {
        TokenKind::Fleet => "fleet",
        TokenKind::Device => "device",
    };
    Ok((inferred, name))
}

struct TokenMapping {
    tokens: Vec<BundleToken>,
    excluded: Vec<ExcludedToken>,
    pre_cutover: Vec<PreCutoverToken>,
    materialized: Vec<MaterializedScope>,
}

fn map_tokens(
    host: &HostStore,
    members: &BTreeSet<String>,
    epoch: u64,
    issuer: &str,
    materialize: bool,
    now_ms: u64,
) -> Result<TokenMapping> {
    let mut tokens: Vec<BundleToken> = Vec::new();
    let mut excluded: Vec<ExcludedToken> = Vec::new();
    let mut pre_cutover: Vec<PreCutoverToken> = Vec::new();
    let mut materialized: Vec<MaterializedScope> = Vec::new();
    let mut seen_ids: BTreeSet<String> = BTreeSet::new();
    let mut seen_hashes: BTreeSet<String> = BTreeSet::new();

    for raw in &host.tokens {
        if !is_id(&raw.id) || !is_id(&raw.hash) {
            return err(
                "token_malformed",
                format!("token row {:?} does not carry 64-hex id and hash", raw.name),
            );
        }
        if !seen_ids.insert(raw.id.clone()) {
            return err(
                "duplicate_token_id",
                format!("token id {} appears twice in control/tokens.json", raw.id),
            );
        }
        if !seen_hashes.insert(raw.hash.clone()) {
            return err(
                "duplicate_token_hash",
                format!(
                    "token hash for {} appears twice in control/tokens.json",
                    raw.id
                ),
            );
        }
        let name = normalize_token_name(&raw.name).ok_or_else(|| {
            MigrationError::new(
                "invalid_token_name",
                format!(
                    "token {} ({:?}) has an empty, overlong or control-character name; rename it on the old host or exclude it explicitly",
                    raw.id, raw.name
                ),
            )
        })?;
        let (kind, kind_label) = map_kind(raw.kind, raw.device_ids.is_some())?;

        // ---- scope shape ----
        let raw_scope: Vec<String> = match kind {
            TokenKind::Fleet => {
                if !raw.device_id.is_empty() {
                    return err(
                        "token_scope_invalid",
                        format!(
                            "fleet token {} carries a single device_id as well as a scope list",
                            raw.id
                        ),
                    );
                }
                raw.device_ids.clone().unwrap_or_default()
            }
            TokenKind::Device => {
                if raw.device_ids.is_some() {
                    return err(
                        "token_scope_invalid",
                        format!("device token {} carries a scope list", raw.id),
                    );
                }
                vec![raw.device_id.clone()]
            }
        };
        if raw_scope.is_empty() {
            return err(
                "token_scope_empty",
                format!(
                    "token {} ({}) has an empty device scope; hostless requires an explicit non-empty device list (no all-machines wildcard)",
                    raw.id, name
                ),
            );
        }
        let mut scope_seen = BTreeSet::new();
        for device in &raw_scope {
            if !is_id(device) {
                return err(
                    "token_scope_invalid",
                    format!("token {} names a device id that is not 64-hex", raw.id),
                );
            }
            if !scope_seen.insert(device.clone()) {
                return err(
                    "token_scope_duplicate",
                    format!("token {} names device {device} twice in its scope", raw.id),
                );
            }
        }
        let mut scope_sorted = raw_scope.clone();
        scope_sorted.sort();

        if raw.expires_at_ms == Some(0) {
            return err(
                "invalid_token_expiry",
                format!("token {} carries a zero expiry timestamp", raw.id),
            );
        }
        let expired = raw.expires_at_ms.is_some_and(|expiry| expiry <= now_ms);

        // ---- exclusion rules (design §10.1, §13.6/§13.8) ----
        let mut legacy_epoch_none = false;
        let reason: Option<&'static str> = if kind == TokenKind::Device {
            Some(EXCLUDED_DEVICE_KIND)
        } else {
            let epoch_reason = match raw.grant_epoch {
                Some(e) if e == epoch => None,
                Some(e) if e < epoch => Some(EXCLUDED_STALE_EPOCH),
                Some(e) => {
                    return err(
                        "token_epoch_ahead",
                        format!(
                            "token {} has grant_epoch {e} ahead of the workspace epoch {epoch}; the 2.2.0 store is inconsistent",
                            raw.id
                        ),
                    )
                }
                None if epoch == 1 => {
                    legacy_epoch_none = true;
                    None
                }
                None => Some(EXCLUDED_LEGACY_EPOCH_NONE),
            };
            epoch_reason.or(if expired {
                Some(EXCLUDED_EXPIRED)
            } else {
                None
            })
        };

        let pre = PreCutoverToken {
            id: raw.id.clone(),
            token_hash: raw.hash.clone(),
            name: name.clone(),
            kind: kind_label.to_owned(),
            scope: scope_sorted.clone(),
            expires_at_ms: raw.expires_at_ms,
            migrated: reason.is_none(),
        };

        if let Some(exclusion) = reason {
            excluded.push(ExcludedToken {
                id: raw.id.clone(),
                token_hash: raw.hash.clone(),
                name,
                kind: kind_label.to_owned(),
                scope: scope_sorted,
                reason: exclusion.to_owned(),
            });
            pre_cutover.push(pre);
            continue;
        }

        // ---- migrated token: tools ----
        if raw.tools.is_empty() {
            return err(
                "token_tools_empty",
                format!("token {} ({}) permits no tools", raw.id, name),
            );
        }
        let mut tools: Vec<String> = Vec::with_capacity(raw.tools.len());
        for tool in &raw.tools {
            if !is_valid_tool_name(tool) {
                return err(
                    "token_tools_invalid",
                    format!("token {} ({}) names an invalid tool {tool:?}", raw.id, name),
                );
            }
            tools.push(tool.clone());
        }
        tools.sort();
        tools.dedup();
        if tools.len() > MAX_TOOLS {
            return err(
                "cap_exceeded",
                format!("token {} names more than {MAX_TOOLS} tools", raw.id),
            );
        }

        // ---- migrated token: explicit scope ----
        let outside: Vec<String> = scope_sorted
            .iter()
            .filter(|device| !members.contains(device.as_str()))
            .cloned()
            .collect();
        let final_scope: Vec<String> = if outside.is_empty() {
            scope_sorted.clone()
        } else if !materialize {
            return err(
                "token_scope_non_member",
                format!(
                    "token {} ({}) scopes device(s) outside the migration allowlist: {}; pass --materialize-legacy-scope to narrow the scope to the allowlist (design §13.6) or re-mint the token",
                    raw.id,
                    name,
                    outside.join(", ")
                ),
            );
        } else {
            let narrowed: Vec<String> = scope_sorted
                .iter()
                .filter(|device| members.contains(device.as_str()))
                .cloned()
                .collect();
            if narrowed.is_empty() {
                return err(
                    "token_scope_empty_after_materialize",
                    format!(
                        "token {} ({}) scopes only devices outside the allowlist ({}); it cannot be materialized to a non-empty scope — exclude or re-mint it",
                        raw.id,
                        name,
                        outside.join(", ")
                    ),
                );
            }
            materialized.push(MaterializedScope {
                token_id: raw.id.clone(),
                old_scope: scope_sorted.clone(),
                new_scope: narrowed.clone(),
            });
            narrowed
        };

        tokens.push(BundleToken {
            id: raw.id.clone(),
            token_hash: raw.hash.clone(),
            name,
            kind: "fleet".to_owned(),
            device_ids: final_scope,
            tools,
            allow_destructive: raw.allow_destructive,
            created_at_ms: raw.created_at_ms,
            expires_at_ms: raw.expires_at_ms,
            grant_epoch: epoch,
            legacy_epoch_none,
            issuer: issuer.to_owned(),
        });
        pre_cutover.push(pre);
    }

    if tokens.len() > MAX_TOKENS {
        return err(
            "cap_exceeded",
            format!(
                "{} tokens are valid at epoch {epoch}, but the hostless snapshot cap is {MAX_TOKENS}",
                tokens.len()
            ),
        );
    }
    tokens.sort_by(|left, right| left.id.cmp(&right.id));
    excluded.sort_by(|left, right| left.id.cmp(&right.id));
    pre_cutover.sort_by(|left, right| left.id.cmp(&right.id));
    materialized.sort_by(|left, right| left.token_id.cmp(&right.token_id));
    Ok(TokenMapping {
        tokens,
        excluded,
        pre_cutover,
        materialized,
    })
}

/// Build and sign the migration bundle from an existing 2.2.0 host store.
///
/// The old store is read only. The old host identity found at `host_key_file` (default
/// `<data>/identity.key`) signs the canonical body; its id must equal `group.json`'s
/// `hub_device_id`, so a bundle cannot be signed by an unrelated key.
pub fn export_bundle(options: &ExportOptions) -> Result<Bundle> {
    if options.min_admins == 0 {
        return err("invalid_min_admins", "--min-admins must be at least 1");
    }
    if options.allowlist.is_empty() {
        return err(
            "members_empty",
            "an explicit non-empty member allowlist is required (OPS-1 excludes stale rows)",
        );
    }
    let allowlist = normalize_id_list("allowlist", &options.allowlist, "duplicate_member")?;
    if allowlist.len() > MAX_MEMBERS {
        return err(
            "cap_exceeded",
            format!("the allowlist has more than {MAX_MEMBERS} members"),
        );
    }

    // The old host must be stopped (or this must be an offline copy): reading `control/` while
    // the 2.2.0 runtime serves can capture a torn snapshot.
    ensure_old_host_stopped(&options.data_dir)?;
    let host = hoststore::read_host_store(&options.data_dir, options.audit_db.as_deref())?;
    if options.require_audit && host.audit.is_none() {
        return err(
            "audit_missing",
            "--require-audit was set but the old host audit index is absent",
        );
    }
    options
        .policy
        .validate()
        .map_err(|error| MigrationError::new("invalid_policy", error.to_string()))?;

    // The old host identity signs the bundle and must be the old group's hub id.
    let host_key_path = options
        .host_key_file
        .clone()
        .unwrap_or_else(|| options.data_dir.join(IDENTITY_FILE));
    let host_key = read_seed_key(&host_key_path)?;
    let signer_id = key_id(&host_key);
    if signer_id != host.host_device_id() {
        return err(
            "host_identity_mismatch",
            format!(
                "the identity {} is {signer_id}, but control/group.json names {} as the old host",
                host_key_path.display(),
                host.host_device_id()
            ),
        );
    }

    // ---- members: the allowlist, resolved against the local workspace's device rows ----
    let known: BTreeSet<&str> = host
        .devices
        .iter()
        .map(|device| device.id.as_str())
        .collect();
    let missing: Vec<&String> = allowlist
        .iter()
        .filter(|id| !known.contains(id.as_str()))
        .collect();
    if !missing.is_empty() {
        return err(
            "allowlist_unknown_device",
            format!(
                "the allowlist names device(s) absent from control/devices.json for this workspace: {}",
                missing
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let members: Vec<BundleMember> = allowlist
        .iter()
        .map(|id| BundleMember {
            id: id.clone(),
            name: host.device(id).and_then(|device| device.name.clone()),
        })
        .collect();
    let member_set: BTreeSet<String> = allowlist.iter().cloned().collect();

    // ---- admins ----
    let admin_raw: Vec<String> = match &options.admins {
        Some(explicit) => explicit.clone(),
        None => host.legacy_admin_ids(),
    };
    if admin_raw.is_empty() {
        return err("admins_empty", "the genesis admin set must not be empty");
    }
    let admins = normalize_id_list("admins", &admin_raw, "duplicate_admin")?;
    let non_member_admins: Vec<&String> = admins
        .iter()
        .filter(|admin| !member_set.contains(admin.as_str()))
        .collect();
    if !non_member_admins.is_empty() {
        let detail = if options.admins.is_some() {
            format!(
                "explicit admin(s) are not in the member allowlist: {}",
                non_member_admins
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else {
            format!(
                "the old group.json admin(s) {} are not in the member allowlist; promote/exclude them on the 2.2.0 host or pass an explicit --admins set (admins must be members)",
                non_member_admins
                    .iter()
                    .map(|id| id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        return err("admin_not_member", detail);
    }
    if admins.len() < options.min_admins {
        return err(
            "too_few_admins",
            format!(
                "the genesis admin set has {} admin(s), below the required minimum {}; promote admins on the 2.2.0 host first (design §13.2: hub + 9VH + 84T) or pass an explicit lower --min-admins for a test group",
                admins.len(),
                options.min_admins
            ),
        );
    }

    // ---- anchor, policy, epoch, issuer ----
    validate_anchor(&options.anchor_pubkey, &allowlist, host.host_device_id())?;
    let epoch = host.workspace.grant_epoch;
    let issuer = options
        .issuer
        .clone()
        .unwrap_or_else(|| host.host_device_id().to_owned());
    if !is_id(&issuer) {
        return err(
            "invalid_issuer",
            "the token issuer must be 64 lowercase hex",
        );
    }
    let group_name = normalize_group_name(&host.group.name).ok_or_else(|| {
        MigrationError::new(
            "invalid_group_name",
            "the old group name is not a valid hostless group name",
        )
    })?;

    let mapping = map_tokens(
        &host,
        &member_set,
        epoch,
        &issuer,
        options.materialize_legacy_scope,
        options.now_ms,
    )?;

    let body = BundleBody {
        exported_at_ms: options.now_ms,
        source: BundleSource {
            group_name,
            host_device_id: host.host_device_id().to_owned(),
            workspace_id: host.workspace.id.clone(),
            workspace_epoch: epoch,
            group_json_sha256: host.digests.group_json_sha256.clone(),
            workspace_json_sha256: host.digests.workspace_json_sha256.clone(),
            devices_json_sha256: host.digests.devices_json_sha256.clone(),
            tokens_json_sha256: host.digests.tokens_json_sha256.clone(),
            audit_db: host.audit.clone(),
        },
        allowlist,
        members,
        admins,
        anchor_pubkey: options.anchor_pubkey.clone(),
        policy: options.policy.clone(),
        epoch,
        issuer,
        tokens: mapping.tokens,
        excluded_tokens: mapping.excluded,
        pre_cutover_tokens: mapping.pre_cutover,
        materialized_legacy_scopes: mapping.materialized,
    };
    let body_bytes = canonical_body_bytes(&body)?;
    let bundle_hash = sha256_hex(&body_bytes);
    let sig = sign_domain(&host_key, DOMAIN_MIGRATION_BUNDLE, &body_bytes);
    let bundle = Bundle {
        format: BUNDLE_FORMAT.to_owned(),
        version: BUNDLE_VERSION,
        body,
        signature: BundleSignature {
            signer: signer_id.clone(),
            domain: DOMAIN_MIGRATION_BUNDLE.to_owned(),
            sig,
        },
        bundle_hash,
    };
    verify_bundle(&bundle, &signer_id)?;
    Ok(bundle)
}

/// Verify a bundle's shape, hash, host signature and every mapping invariant.
///
/// `expected_host_signer` is the old host device id the operator pinned out of band (the 2.2.0
/// `control/group.json` `hub_device_id`, recorded before cutover). It is mandatory: the bundle's
/// own `source.host_device_id` is signed by the same self-declared key, so accepting it without a
/// pinned id would let any key authorize a bundle. A mismatch is refused
/// (`bundle_signer_mismatch`) and a malformed pin is refused (`invalid_host_pubkey`).
pub fn verify_bundle(bundle: &Bundle, expected_host_signer: &str) -> Result<BundleReport> {
    if !is_id(expected_host_signer) {
        return err(
            "invalid_host_pubkey",
            "the expected old host signer must be the old host's 64-lowercase-hex device id (control/group.json hub_device_id)",
        );
    }
    if bundle.format != BUNDLE_FORMAT {
        return err(
            "bundle_format",
            format!("unknown migration bundle format {:?}", bundle.format),
        );
    }
    if bundle.version != BUNDLE_VERSION {
        return err(
            "bundle_version",
            format!("unsupported migration bundle version {}", bundle.version),
        );
    }
    let body = &bundle.body;
    let body_bytes = canonical_body_bytes(body)?;
    if body_bytes.len() > MAX_BUNDLE_BODY_BYTES {
        return err(
            "bundle_too_large",
            format!(
                "the canonical bundle body is {} bytes, over the {MAX_BUNDLE_BODY_BYTES}-byte cap",
                body_bytes.len()
            ),
        );
    }
    let computed_hash = sha256_hex(&body_bytes);
    if computed_hash != bundle.bundle_hash {
        return err(
            "bundle_hash_mismatch",
            "the bundle hash does not match the canonical body bytes",
        );
    }
    if bundle.signature.domain != DOMAIN_MIGRATION_BUNDLE {
        return err(
            "bundle_signature_domain",
            format!(
                "the bundle signature domain is {:?}, expected {:?}",
                bundle.signature.domain, DOMAIN_MIGRATION_BUNDLE
            ),
        );
    }
    if bundle.signature.signer != body.source.host_device_id {
        return err(
            "bundle_signer_mismatch",
            format!(
                "the bundle signer {} is not the recorded host device id {}",
                bundle.signature.signer, body.source.host_device_id
            ),
        );
    }
    if !is_id(&bundle.signature.signer) || !is_signature(&bundle.signature.sig) {
        return err(
            "bundle_signature_malformed",
            "the bundle signature must carry a 64-hex signer and a 128-hex signature",
        );
    }
    if !verify_domain(
        &bundle.signature.signer,
        &bundle.signature.sig,
        DOMAIN_MIGRATION_BUNDLE,
        &body_bytes,
    ) {
        return err(
            "bad_bundle_signature",
            "the old host's signature over the bundle body does not verify",
        );
    }
    if bundle.signature.signer != expected_host_signer {
        return err(
            "bundle_signer_mismatch",
            format!(
                "the bundle is signed by {}, expected the old host {}",
                bundle.signature.signer, expected_host_signer
            ),
        );
    }

    // ---- source facts ----
    if body.exported_at_ms == 0 {
        return err("invalid_timestamp", "exported_at_ms must be positive");
    }
    if normalize_group_name(&body.source.group_name).as_deref()
        != Some(body.source.group_name.as_str())
    {
        return err(
            "invalid_group_name",
            "the bundle group name is not normalized",
        );
    }
    if !is_id(&body.source.host_device_id) {
        return err("invalid_id", "source.host_device_id is not 64-hex");
    }
    if !is_workspace_id(&body.source.workspace_id) {
        return err("invalid_id", "source.workspace_id is not 32-hex");
    }
    for (field, digest) in [
        ("group_json_sha256", &body.source.group_json_sha256),
        ("workspace_json_sha256", &body.source.workspace_json_sha256),
        ("devices_json_sha256", &body.source.devices_json_sha256),
        ("tokens_json_sha256", &body.source.tokens_json_sha256),
    ] {
        if !is_id(digest) {
            return err("invalid_digest", format!("source.{field} is not 64-hex"));
        }
    }
    if let Some(audit) = &body.source.audit_db {
        if !is_id(&audit.sha256) {
            return err("invalid_digest", "source.audit_db.sha256 is not 64-hex");
        }
    }

    // ---- epoch ----
    if body.epoch == 0 {
        return err("invalid_epoch", "the bundle epoch starts at 1");
    }
    if body.source.workspace_epoch != body.epoch {
        return err(
            "epoch_mismatch",
            "source.workspace_epoch does not equal the bundle epoch",
        );
    }

    // ---- members / allowlist / admins ----
    if body.members.is_empty() {
        return err("members_empty", "the bundle has no members");
    }
    if body.members.len() > MAX_MEMBERS {
        return err("cap_exceeded", "the bundle has more than 16 members");
    }
    let mut previous: Option<&str> = None;
    for member in &body.members {
        if !is_id(&member.id) {
            return err("invalid_id", "a member id is not 64-hex");
        }
        if previous.is_some_and(|prev| prev >= member.id.as_str()) {
            return err("unsorted_list", "members must be sorted by id and unique");
        }
        previous = Some(&member.id);
        if let Some(name) = &member.name {
            if device_name(Some(name)).as_deref() != Some(name.as_str()) {
                return err(
                    "invalid_device_name",
                    format!("member {} has an invalid name", member.id),
                );
            }
        }
    }
    let member_ids: Vec<String> = body.members.iter().map(|m| m.id.clone()).collect();
    if body.allowlist != member_ids {
        return err(
            "allowlist_mismatch",
            "the allowlist must equal the sorted member ids",
        );
    }
    if body.admins.is_empty() {
        return err("admins_empty", "the bundle has no admins");
    }
    let mut previous: Option<&str> = None;
    for admin in &body.admins {
        if !is_id(admin) {
            return err("invalid_id", "an admin id is not 64-hex");
        }
        if previous.is_some_and(|prev| prev >= admin.as_str()) {
            return err("unsorted_list", "admins must be sorted by id and unique");
        }
        previous = Some(admin);
        if !member_ids.iter().any(|id| id == admin) {
            return err("admin_not_member", format!("admin {admin} is not a member"));
        }
    }

    // ---- anchor, policy, issuer ----
    validate_anchor(
        &body.anchor_pubkey,
        &member_ids,
        &body.source.host_device_id,
    )?;
    body.policy
        .validate()
        .map_err(|error| MigrationError::new("invalid_policy", error.to_string()))?;
    if !is_id(&body.issuer) {
        return err("invalid_issuer", "the token issuer is not 64-hex");
    }

    // ---- tokens / excluded / pre-cutover / materialized ----
    let member_set: BTreeSet<&str> = member_ids.iter().map(String::as_str).collect();
    let mut token_ids: BTreeSet<&str> = BTreeSet::new();
    let mut token_hashes: BTreeSet<&str> = BTreeSet::new();
    let mut previous: Option<&str> = None;
    for token in &body.tokens {
        if !is_id(&token.id) || !is_id(&token.token_hash) || !is_id(&token.issuer) {
            return err(
                "invalid_token",
                "a migrated token id/hash/issuer is not 64-hex",
            );
        }
        if previous.is_some_and(|prev| prev >= token.id.as_str()) {
            return err("unsorted_list", "migrated tokens must be sorted by id");
        }
        previous = Some(&token.id);
        if token.kind != "fleet" {
            return err(
                "invalid_token_kind",
                format!(
                    "migrated token {} must be a fleet token (hostless v1 has no device-kind tokens)",
                    token.id
                ),
            );
        }
        if normalize_token_name(&token.name).as_deref() != Some(token.name.as_str()) {
            return err(
                "invalid_token_name",
                format!("migrated token {} has a non-normalized name", token.id),
            );
        }
        if token.grant_epoch != body.epoch {
            return err(
                "token_epoch",
                format!(
                    "migrated token {} has epoch {}, expected {}",
                    token.id, token.grant_epoch, body.epoch
                ),
            );
        }
        if token.issuer != body.issuer {
            return err(
                "token_issuer",
                format!("migrated token {} has a different issuer", token.id),
            );
        }
        if token.device_ids.is_empty() {
            return err(
                "token_scope_empty",
                format!("migrated token {} has an empty device scope", token.id),
            );
        }
        let mut previous_device: Option<&str> = None;
        for device in &token.device_ids {
            if !is_id(device) {
                return err("token_scope_invalid", "a token scope device is not 64-hex");
            }
            if previous_device.is_some_and(|prev| prev >= device.as_str()) {
                return err(
                    "unsorted_list",
                    "token device_ids must be sorted and unique",
                );
            }
            previous_device = Some(device);
            if !member_set.contains(device.as_str()) {
                return err(
                    "token_scope_not_member",
                    format!(
                        "migrated token {} scopes {}, which is not a member",
                        token.id, device
                    ),
                );
            }
        }
        if token.tools.is_empty() || token.tools.len() > MAX_TOOLS {
            return err(
                "invalid_token_tools",
                format!(
                    "migrated token {} must name 1..={MAX_TOOLS} tools",
                    token.id
                ),
            );
        }
        let mut previous_tool: Option<&str> = None;
        for tool in &token.tools {
            if !is_valid_tool_name(tool) {
                return err(
                    "invalid_token_tools",
                    format!("migrated token {} names an invalid tool", token.id),
                );
            }
            if previous_tool.is_some_and(|prev| prev >= tool.as_str()) {
                return err("unsorted_list", "token tools must be sorted and unique");
            }
            previous_tool = Some(tool);
        }
        if token.expires_at_ms == Some(0) {
            return err(
                "invalid_token_expiry",
                format!("migrated token {} has a zero expiry", token.id),
            );
        }
        if !token_ids.insert(&token.id) {
            return err("duplicate_token_id", "duplicate migrated token id");
        }
        if !token_hashes.insert(&token.token_hash) {
            return err("duplicate_token_hash", "duplicate migrated token hash");
        }
    }
    if body.tokens.len() > MAX_TOKENS {
        return err(
            "cap_exceeded",
            format!("more than {MAX_TOKENS} migrated tokens"),
        );
    }
    let tokens_by_id: BTreeMap<&str, &BundleToken> = body
        .tokens
        .iter()
        .map(|token| (token.id.as_str(), token))
        .collect();
    let excluded_by_id: BTreeMap<&str, &ExcludedToken> = body
        .excluded_tokens
        .iter()
        .map(|token| (token.id.as_str(), token))
        .collect();
    let materialized_by_token: BTreeMap<&str, &MaterializedScope> = body
        .materialized_legacy_scopes
        .iter()
        .map(|scope| (scope.token_id.as_str(), scope))
        .collect();

    if body.excluded_tokens.len() > MAX_BUNDLE_EXCLUDED_TOKENS {
        return err(
            "cap_exceeded",
            format!("more than {MAX_BUNDLE_EXCLUDED_TOKENS} excluded tokens"),
        );
    }
    let mut previous: Option<&str> = None;
    for excluded in &body.excluded_tokens {
        if !is_id(&excluded.id) || !is_id(&excluded.token_hash) {
            return err("invalid_token", "an excluded token id/hash is not 64-hex");
        }
        if previous.is_some_and(|prev| prev >= excluded.id.as_str()) {
            return err("unsorted_list", "excluded tokens must be sorted by id");
        }
        previous = Some(&excluded.id);
        if !matches!(excluded.kind.as_str(), "device" | "fleet") {
            return err(
                "invalid_token_kind",
                "an excluded token kind is not device/fleet",
            );
        }
        if normalize_token_name(&excluded.name).as_deref() != Some(excluded.name.as_str()) {
            return err(
                "invalid_token_name",
                format!("excluded token {} has a non-normalized name", excluded.id),
            );
        }
        if !EXCLUSION_REASONS.contains(&excluded.reason.as_str()) {
            return err(
                "invalid_exclusion_reason",
                format!("unknown exclusion reason {:?}", excluded.reason),
            );
        }
        if excluded.scope.is_empty() {
            return err(
                "token_scope_empty",
                format!("excluded token {} has an empty scope", excluded.id),
            );
        }
        if excluded.scope.len() > MAX_LEGACY_SCOPE_DEVICES {
            return err(
                "cap_exceeded",
                format!(
                    "excluded token {} names more than {MAX_LEGACY_SCOPE_DEVICES} devices",
                    excluded.id
                ),
            );
        }
        let mut previous_scope: Option<&str> = None;
        for device in &excluded.scope {
            if !is_id(device) {
                return err(
                    "token_scope_invalid",
                    "an excluded scope device is not 64-hex",
                );
            }
            if previous_scope.is_some_and(|prev| prev >= device.as_str()) {
                return err(
                    "unsorted_list",
                    "excluded token scopes must be sorted and unique",
                );
            }
            previous_scope = Some(device);
        }
        if !token_ids.insert(&excluded.id) {
            return err(
                "duplicate_token_id",
                "a token id is both migrated and excluded",
            );
        }
        if !token_hashes.insert(&excluded.token_hash) {
            return err(
                "duplicate_token_hash",
                "a token hash is both migrated and excluded",
            );
        }
    }

    // Pre-cutover accounting is a bijection with migrated + excluded tokens.
    if body.pre_cutover_tokens.len() > MAX_BUNDLE_PRE_CUTOVER_TOKENS {
        return err(
            "cap_exceeded",
            format!("more than {MAX_BUNDLE_PRE_CUTOVER_TOKENS} pre-cutover tokens"),
        );
    }
    let mut previous: Option<&str> = None;
    let mut pre_ids: BTreeSet<&str> = BTreeSet::new();
    for pre in &body.pre_cutover_tokens {
        if !is_id(&pre.id) || !is_id(&pre.token_hash) {
            return err("invalid_token", "a pre-cutover token id/hash is not 64-hex");
        }
        if previous.is_some_and(|prev| prev >= pre.id.as_str()) {
            return err("unsorted_list", "pre-cutover tokens must be sorted by id");
        }
        previous = Some(&pre.id);
        if !matches!(pre.kind.as_str(), "device" | "fleet") {
            return err(
                "invalid_token_kind",
                "a pre-cutover token kind is not device/fleet",
            );
        }
        if normalize_token_name(&pre.name).as_deref() != Some(pre.name.as_str()) {
            return err(
                "invalid_token_name",
                format!("pre-cutover token {} has a non-normalized name", pre.id),
            );
        }
        if pre.scope.is_empty() {
            return err(
                "token_scope_empty",
                format!("pre-cutover token {} has an empty scope", pre.id),
            );
        }
        if pre.scope.len() > MAX_LEGACY_SCOPE_DEVICES {
            return err(
                "cap_exceeded",
                format!(
                    "pre-cutover token {} names more than {MAX_LEGACY_SCOPE_DEVICES} devices",
                    pre.id
                ),
            );
        }
        let mut previous_scope: Option<&str> = None;
        for device in &pre.scope {
            if !is_id(device) {
                return err(
                    "token_scope_invalid",
                    "a pre-cutover scope device is not 64-hex",
                );
            }
            if previous_scope.is_some_and(|prev| prev >= device.as_str()) {
                return err(
                    "unsorted_list",
                    "pre-cutover token scopes must be sorted and unique",
                );
            }
            previous_scope = Some(device);
        }
        if pre.expires_at_ms == Some(0) {
            return err(
                "invalid_token_expiry",
                "a pre-cutover token has a zero expiry",
            );
        }
        if !pre_ids.insert(&pre.id) {
            return err("duplicate_token_id", "duplicate pre-cutover token id");
        }
        let token_row = tokens_by_id.get(pre.id.as_str()).copied();
        let excluded_row = excluded_by_id.get(pre.id.as_str()).copied();
        if token_row.is_some() == excluded_row.is_some() {
            return err(
                "pre_cutover_mismatch",
                format!(
                    "pre-cutover token {} must appear in exactly one of migrated or excluded tokens",
                    pre.id
                ),
            );
        }
        if pre.migrated != token_row.is_some() {
            return err(
                "pre_cutover_mismatch",
                format!("pre-cutover token {} has the wrong migrated flag", pre.id),
            );
        }
        if let Some(token) = token_row {
            // Every field rollback relies on must agree with the migrated token row, including the
            // materialized-scope narrowing when one was applied.
            let expected_scope: &[String] = match materialized_by_token.get(pre.id.as_str()) {
                Some(scope) => {
                    if scope.old_scope != pre.scope || scope.new_scope != token.device_ids {
                        return err(
                            "pre_cutover_mismatch",
                            format!(
                                "pre-cutover token {} scope disagrees with its materialized legacy scope",
                                pre.id
                            ),
                        );
                    }
                    &scope.old_scope
                }
                None => &token.device_ids,
            };
            if token.token_hash != pre.token_hash
                || token.name != pre.name
                || token.kind != pre.kind
                || token.expires_at_ms != pre.expires_at_ms
                || expected_scope != pre.scope.as_slice()
            {
                return err(
                    "pre_cutover_mismatch",
                    format!(
                        "pre-cutover token {} metadata disagrees with its migrated token row",
                        pre.id
                    ),
                );
            }
        } else {
            let Some(excluded) = excluded_row else {
                // The bijection check above guarantees one row exists; keep the invariant explicit.
                return err(
                    "pre_cutover_mismatch",
                    format!("pre-cutover token {} has no token row", pre.id),
                );
            };
            if excluded.token_hash != pre.token_hash
                || excluded.name != pre.name
                || excluded.kind != pre.kind
                || excluded.scope != pre.scope
            {
                return err(
                    "pre_cutover_mismatch",
                    format!(
                        "pre-cutover token {} metadata disagrees with its excluded token row",
                        pre.id
                    ),
                );
            }
            check_exclusion_semantics(
                &excluded.reason,
                &pre.kind,
                pre.expires_at_ms,
                body.exported_at_ms,
                &pre.id,
            )?;
        }
    }
    if pre_ids.len() != body.tokens.len() + body.excluded_tokens.len() {
        return err(
            "pre_cutover_mismatch",
            "pre-cutover token list does not cover every migrated/excluded token",
        );
    }

    let mut previous: Option<&str> = None;
    for materialized in &body.materialized_legacy_scopes {
        if previous.is_some_and(|prev| prev >= materialized.token_id.as_str()) {
            return err(
                "unsorted_list",
                "materialized scopes must be sorted by token id",
            );
        }
        previous = Some(&materialized.token_id);
        let Some(token) = tokens_by_id.get(materialized.token_id.as_str()).copied() else {
            return err(
                "materialized_scope_unknown",
                format!(
                    "materialized scope names {} which is not a migrated token",
                    materialized.token_id
                ),
            );
        };
        if materialized.new_scope != token.device_ids {
            return err(
                "materialized_scope_mismatch",
                format!(
                    "materialized scope for {} does not equal the migrated scope",
                    materialized.token_id
                ),
            );
        }
        if materialized.old_scope.is_empty() || materialized.new_scope.is_empty() {
            return err(
                "token_scope_empty",
                "a materialized scope must be non-empty on both sides",
            );
        }
        if materialized.old_scope.len() > MAX_LEGACY_SCOPE_DEVICES
            || materialized.new_scope.len() > MAX_LEGACY_SCOPE_DEVICES
        {
            return err(
                "cap_exceeded",
                format!(
                    "materialized scope for {} names more than {MAX_LEGACY_SCOPE_DEVICES} devices",
                    materialized.token_id
                ),
            );
        }
        if !materialized
            .new_scope
            .iter()
            .all(|device| materialized.old_scope.contains(device))
            || materialized
                .old_scope
                .iter()
                .all(|device| member_set.contains(device.as_str()))
        {
            return err(
                "materialized_scope_mismatch",
                format!(
                    "materialized scope for {} must be a strict narrowing of a scope that contains a non-member",
                    materialized.token_id
                ),
            );
        }
    }

    // The snapshot must be a valid state-core snapshot (the final authority on shape and caps).
    snapshot_from_bundle(body)?;
    let rollback_metadata_digest = rollback_metadata_digest(body)?;

    Ok(BundleReport {
        bundle_hash: bundle.bundle_hash.clone(),
        signer: bundle.signature.signer.clone(),
        group_name: body.source.group_name.clone(),
        epoch: body.epoch,
        members: member_ids,
        admins: body.admins.clone(),
        migrated_tokens: body.tokens.len(),
        excluded_tokens: body.excluded_tokens.len(),
        pre_cutover_tokens: body.pre_cutover_tokens.len(),
        materialized_scopes: body.materialized_legacy_scopes.len(),
        rollback_metadata_digest,
    })
}

/// The genesis snapshot a bundle maps to: the exact state-core input (field-for-field).
///
/// Migrated tokens keep their 2.2.0 hash (existing fleet tokens keep working); the snapshot
/// carries no revocations at genesis and no plaintext, `last_used` or `created_at` metadata.
pub fn snapshot_from_bundle(body: &BundleBody) -> Result<Snapshot> {
    let snapshot = Snapshot {
        name: body.source.group_name.clone(),
        members: body
            .members
            .iter()
            .map(|member| member.id.clone())
            .collect(),
        admins: body.admins.clone(),
        epoch: body.epoch,
        anchor_pubkey: body.anchor_pubkey.clone(),
        policy: body.policy.clone(),
        tokens: body
            .tokens
            .iter()
            .map(|token| TokenRecord {
                id: token.id.clone(),
                name: token.name.clone(),
                token_hash: token.token_hash.clone(),
                device_ids: token.device_ids.clone(),
                tools: token.tools.clone(),
                allow_destructive: token.allow_destructive,
                expires_at_ms: token.expires_at_ms,
                issuer: token.issuer.clone(),
                epoch: token.grant_epoch,
            })
            .collect(),
        revocations: Vec::new(),
    };
    snapshot.validate_shape().map_err(|error| {
        MigrationError::new(
            "snapshot_invalid",
            format!("the bundle does not map to a valid hostless snapshot: {error}"),
        )
    })?;
    Ok(snapshot)
}

/// Normalize a comma-separated allowlist/admins argument into ids.
pub fn split_id_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Parse a `--allowlist-file` (one id per line, commas and `#` comments tolerated).
pub fn parse_id_list_file(path: &Path) -> Result<Vec<String>> {
    let text = std::fs::read_to_string(path).map_err(|error| {
        fail(
            "allowlist_unreadable",
            format!("cannot read {}: {error}", path.display()),
        )
    })?;
    let mut ids = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        for piece in line.split(',') {
            let piece = piece.trim();
            if !piece.is_empty() {
                ids.push(piece.to_owned());
            }
        }
    }
    Ok(ids)
}
