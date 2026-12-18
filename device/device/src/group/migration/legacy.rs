//! The legacy-authority boundary (design §10.5/§10.7, §12 migration rows).
//!
//! Two different jobs live here:
//!
//! 1. **Refusal seam.** [`refuse_legacy_target_frame`] inspects a presented target frame and
//!    refuses every 2.2.0 host-authority artifact: console/host grants, console token scopes,
//!    principal assertions, one-shot route grants, epoch-subkey certificates, root/subkey-signed
//!    control facts, old host group RPC frames (`status`/`mcp`/`tokens.*`/`join`/...),
//!    peer-revocation snapshots, old host addressing/control documents. A hostless target's
//!    admission calls this before any hostless rule: nothing the old host or its epoch subkey
//!    signed is authority in a hostless group. The seam is pure; the target runtime (slice 2/3)
//!    wires it into its admission path.
//! 2. **On-disk authority retirement.** [`inspect_legacy_facts`] / [`retire_legacy_authority`]
//!    identify the old host-mode files (`control/group.json`, `group-client.json`, a hub
//!    `role.json`, and the old host's custody/credential directory under `secrets/`) and move
//!    them into an operator-chosen offline backup directory with a manifest, so the live
//!    hostless data path holds no old authority. `identity.key`, the mesh transport pointer
//!    (the retained legacy file name), `audit.db` and `group-hostless/` are never moved.
//!
//! The old 2.2.0 code paths remain untouched: the tests prove the old `GroupStore`/`GroupHost`
//! and the state-core `HostlessStore` each ignore the other namespace, and that the old host
//! cannot authorize a hostless member absent from its own `group.json`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::error::{err, fail, Result};
use super::hoststore::{self, AUDIT_DB_FILE, IDENTITY_FILE, LEGACY_CONTROL_DIR, LEGACY_GROUP_FILE};
use super::util::{self, sha256_hex};

/// Wire refusal code: an old console/host grant was presented to a hostless target.
pub const LEGACY_GRANT_REFUSED: &str = "legacy_grant_refused";
/// Wire refusal code: an old console token scope was presented to a hostless target.
pub const LEGACY_TOKEN_SCOPE_REFUSED: &str = "legacy_token_scope_refused";
/// Wire refusal code: an old principal assertion was presented to a hostless target.
pub const LEGACY_PRINCIPAL_REFUSED: &str = "legacy_principal_refused";
/// Wire refusal code: an old one-shot route grant was presented to a hostless target.
pub const LEGACY_ROUTE_REFUSED: &str = "legacy_route_refused";
/// Wire refusal code: an old epoch-subkey certificate was presented to a hostless target.
pub const LEGACY_SUBKEY_REFUSED: &str = "legacy_subkey_refused";
/// Wire refusal code: an old root/subkey-signed control fact was presented to a hostless target.
pub const LEGACY_CONTROL_FACT_REFUSED: &str = "legacy_control_fact_refused";
/// Wire refusal code: an old peer-revocation snapshot was presented to a hostless target.
pub const LEGACY_REVOCATIONS_REFUSED: &str = "legacy_revocations_refused";
/// Wire refusal code: an old host remote/entry/console-channel frame was presented.
pub const LEGACY_REMOTE_FRAME_REFUSED: &str = "legacy_remote_frame_refused";
/// Wire refusal code: an old 2.2.0 host group RPC frame (`{"group":{"op":...}}`) was presented.
pub const LEGACY_GROUP_RPC_REFUSED: &str = "legacy_group_rpc_refused";
/// Wire refusal code: an old host address (`host_peer_id`/`host`) was presented as authority.
pub const LEGACY_HOST_ADDRESS_REFUSED: &str = "legacy_host_address_refused";
/// Wire refusal code: an old host group document or control store value was presented as authority.
pub const LEGACY_HOST_AUTHORITY_REFUSED: &str = "legacy_host_authority_refused";

/// The file a 2.2.0 member stores its host-mode membership in.
pub const LEGACY_GROUP_CLIENT_FILE: &str = "group-client.json";
/// The role file that turns a 2.2.0 device into a hub/group-host (or a plain node).
pub const LEGACY_ROLE_FILE: &str = "role.json";
/// A root-level legacy `group.json`, if one was written at the data root.
pub const LEGACY_ROOT_GROUP_FILE: &str = "group.json";
/// Format marker of the retirement manifest written next to the moved files.
pub const RETIREMENT_MANIFEST: &str = "retirement-manifest.json";
/// Manifest format marker.
pub const RETIREMENT_MANIFEST_FORMAT: &str = "summrise-legacy-authority-retirement";

/// The 16 old group RPC ops (2.2.0 `GroupOp::ALL`). Hostless wire op names must not reuse them.
pub const OLD_GROUP_OPS: [&str; 16] = [
    "status",
    "fleet",
    "audit",
    "mcp",
    "tokens.list",
    "tokens.create",
    "tokens.revoke",
    "enroll",
    "pair",
    "pair.redeem",
    "join",
    "rename",
    "machines.remove",
    "leave",
    "epoch",
    "heartbeat",
];

/// One legacy-authority refusal: a closed code and a sentence (no secrets).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LegacyRefusal {
    /// One of the `LEGACY_*_REFUSED` codes.
    pub code: &'static str,
    /// Human-readable explanation for the audit row / tests.
    pub detail: String,
}

/// Classify a presented target frame: `Some` means it carries 2.2.0 authority that a hostless
/// target must refuse, `None` means no legacy authority artifact was recognized (hostless
/// admission must still authenticate the frame through its own hostless rules).
///
/// The order of checks is deterministic: old host group RPC first, then old host documents,
/// then credentials (grant, principal, console token scope, route, control fact, revocation
/// snapshot), then the epoch-subkey certificate, then host addressing and console-channel
/// members. A frame carrying several legacy artifacts is refused by the first match.
pub fn refuse_legacy_target_frame(payload: &Value) -> Option<LegacyRefusal> {
    let Some(object) = payload.as_object() else {
        return None;
    };
    let refusal = |code: &'static str, detail: String| Some(LegacyRefusal { code, detail });

    // Old host group RPC envelope: {"group":{"op":"mcp"|"fleet"|"tokens.create"|...}}.
    if let Some(group) = object.get("group").and_then(Value::as_object) {
        if let Some(op) = group.get("op").and_then(Value::as_str) {
            if OLD_GROUP_OPS.contains(&op) {
                return refusal(
                    LEGACY_GROUP_RPC_REFUSED,
                    format!(
                        "the old 2.2.0 group RPC op `{op}` is not hostless group traffic; the old host's group authority does not carry into a hostless group"
                    ),
                );
            }
        }
    }

    // Old host documents presented as authority (group.json / group-client.json / GroupDoc).
    if object.contains_key("hub_peer_id")
        || object.contains_key("hub_device_id")
        || (object.contains_key("host_peer_id") && object.contains_key("roles"))
    {
        return refusal(
            LEGACY_HOST_AUTHORITY_REFUSED,
            "an old host group document / group-client address is not hostless authority"
                .to_owned(),
        );
    }

    if object.contains_key("host_peer_id") || object.contains_key("host") {
        return refusal(
            LEGACY_HOST_ADDRESS_REFUSED,
            "the old host address (host_peer_id/host) is not a hostless group authority; hostless bootstrap uses signed invite hints and the fence chain".to_owned(),
        );
    }

    if object.get("grant").is_some_and(|value| !value.is_null()) {
        return refusal(
            LEGACY_GRANT_REFUSED,
            "the old console/host grant is not accepted by a hostless target; hostless calls authorize through a fleet token or page caller grant bound to the hostless fence epoch".to_owned(),
        );
    }
    if object
        .get("principal")
        .is_some_and(|value| !value.is_null())
    {
        return refusal(
            LEGACY_PRINCIPAL_REFUSED,
            "the old principal/assertion credential is not accepted by a hostless target"
                .to_owned(),
        );
    }
    // Only the old console TokenScope shape is refused: a different hostless token-bearing
    // object (for example a hostless token hash record) is left to hostless admission.
    if let Some(token) = object.get("token").and_then(Value::as_object) {
        if token.contains_key("scopes")
            || (token.contains_key("token_id") && token.contains_key("device_id"))
            || token.contains_key("allow_destructive")
        {
            return refusal(
                LEGACY_TOKEN_SCOPE_REFUSED,
                "the old console token scope (device door / control broadcast) is not accepted by a hostless target".to_owned(),
            );
        }
    }
    if object.get("route").is_some_and(|value| !value.is_null()) {
        return refusal(
            LEGACY_ROUTE_REFUSED,
            "the old one-shot route grant is not accepted by a hostless target; direct peer calls carry hostless target authorization, not console routes".to_owned(),
        );
    }
    if object.get("control").is_some_and(|value| !value.is_null()) {
        return refusal(
            LEGACY_CONTROL_FACT_REFUSED,
            "the old root/subkey-signed control fact is not accepted by a hostless target; hostless epoch/authority comes only from the fence chain".to_owned(),
        );
    }
    // A bare ControlStateV1 value (workspace + grant_epoch + signature) presented without the
    // frame wrapper is still an old control fact.
    if object.contains_key("workspace")
        && object.contains_key("grant_epoch")
        && object.contains_key("signature")
        && !object.contains_key("fence")
    {
        return refusal(
            LEGACY_CONTROL_FACT_REFUSED,
            "the old signed workspace control state is not accepted by a hostless target"
                .to_owned(),
        );
    }
    if object
        .get("revocations")
        .is_some_and(|value| !value.is_null())
    {
        return refusal(
            LEGACY_REVOCATIONS_REFUSED,
            "the old console peer-revocation snapshot is not accepted as hostless authority"
                .to_owned(),
        );
    }
    if object.get("subkey").is_some_and(|value| !value.is_null()) {
        return refusal(
            LEGACY_SUBKEY_REFUSED,
            "an epoch-subkey certificate is not hostless authority; the hostless design removes the group-wide runtime subkey".to_owned(),
        );
    }
    for member in [
        "entry",
        "entry_stream",
        "entry_stream_up",
        "subscribe",
        "events",
        "unsubscribe",
        "mcp",
    ] {
        if object.get(member).is_some_and(|value| !value.is_null()) {
            // `mcp` beside only hostless fields is not classified here; the old console
            // channel/member shapes above already caught every legacy credential. A bare
            // `mcp` member without any hostless marker is an old console/host remote frame.
            if member == "mcp" {
                let hostless_marker = object.contains_key("hostless")
                    || object.contains_key("fence")
                    || object.contains_key("op")
                    || object.contains_key("token_hash");
                if hostless_marker {
                    continue;
                }
            }
            return refusal(
                LEGACY_REMOTE_FRAME_REFUSED,
                format!(
                    "the old console/host remote frame member `{member}` is not hostless group traffic"
                ),
            );
        }
    }
    None
}

/// One legacy-authority file found in a data directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LegacyFile {
    /// Path relative to the data directory, slash-separated.
    pub relative_path: String,
    /// What kind of old authority file this is.
    pub kind: String,
    /// Whether it must be retried/moved before hostless state is written.
    pub hard: bool,
    /// File size in bytes.
    pub bytes: u64,
    /// SHA-256 of the file contents, lowercase hex.
    pub sha256: String,
}

/// What the retirement move did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RetireReport {
    /// The offline backup directory the files were moved to.
    pub backup_dir: String,
    /// Path of the retirement manifest, when anything was moved.
    pub manifest_path: Option<String>,
    /// Every moved file or directory.
    pub moved: Vec<MovedItem>,
    /// Hard legacy files still present after the move (must be empty for a clean retirement).
    pub remaining_hard: Vec<String>,
    /// Advisory (non-authority) files left in place.
    pub advisories: Vec<LegacyFile>,
}

/// One moved path in a [`RetireReport`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MovedItem {
    /// Path relative to the data directory.
    pub relative_path: String,
    /// `file` or `directory`.
    pub kind: String,
    /// SHA-256 of the file, or a tree digest for a directory.
    pub sha256: String,
    /// Total bytes moved.
    pub bytes: u64,
    /// Number of files moved (1 for a single file).
    pub files: u64,
}

/// The legacy-authority inventory of one data directory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LegacyFacts {
    /// The data directory inspected.
    pub data_dir: String,
    /// Hard legacy authority files (import refuses while any are present).
    pub hard_files: Vec<LegacyFile>,
    /// Advisory legacy files (old control stores without a group document, etc.).
    pub advisory_files: Vec<LegacyFile>,
    /// Whether `role.json` describes an old hub/group-host role.
    pub hub_role: bool,
    /// Whether a hostless ledger is present.
    pub hostless_state_present: bool,
    /// This device's id from `identity.key`, if readable.
    pub identity_id: Option<String>,
    /// Why `identity.key` could not be read, if it exists and is unusable.
    pub identity_error: Option<String>,
    /// The old device port recorded in `device.port`, when present.
    pub device_port: Option<u16>,
    /// Whether the old host group-client file is present (2.2.0 host-mode membership).
    pub host_mode: bool,
}

fn file_fact(data_dir: &Path, relative: &str, kind: &str, hard: bool) -> Option<LegacyFile> {
    let path = util::under(data_dir, relative);
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    Some(LegacyFile {
        relative_path: relative.to_owned(),
        kind: kind.to_owned(),
        hard,
        bytes: bytes.len() as u64,
        sha256: sha256_hex(&bytes),
    })
}

/// Classify `role.json`: `Some(true)` = old hub/group-host role, `Some(false)` = plain node,
/// `None` = unreadable/malformed (treated as hard legacy authority by the inventory).
fn role_is_hub_role(data_dir: &Path) -> Option<bool> {
    let path = data_dir.join(LEGACY_ROLE_FILE);
    let bytes = fs::read(&path).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let object = value.as_object()?;
    let role = object.get("role").and_then(Value::as_str)?;
    if role == "node" && !object.contains_key("entry") && !object.contains_key("control") {
        Some(false)
    } else {
        Some(true)
    }
}

/// Every file under the old host's `secrets/` custody directory (epoch subkey seeds and
/// certificates, the root public key, and the legacy operator credential). The directory is
/// the old hub's private-credential store; a hostless runtime holds no runtime subkey or group
/// root secret, so the whole directory is retired with the old authority instead of naming
/// individual legacy credential files in active source.
fn secrets_files(data_dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let secrets = data_dir.join("secrets");
    if !secrets.is_dir() {
        return found;
    }
    collect_files(&secrets, "secrets", &mut found);
    found.sort();
    found
}

/// Inspect a data directory for 2.2.0 host-mode authority files. Never writes anything.
pub fn inspect_legacy_facts(data_dir: &Path) -> LegacyFacts {
    let mut hard_files: Vec<LegacyFile> = Vec::new();
    let mut advisory_files: Vec<LegacyFile> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();

    let role_state = role_is_hub_role(data_dir);
    let hub_role = role_state == Some(true);
    let role_exists = data_dir.join(LEGACY_ROLE_FILE).is_file();

    // ---- 2.2.0 member host-mode membership ----
    if let Some(fact) = file_fact(
        data_dir,
        LEGACY_GROUP_CLIENT_FILE,
        "legacy_group_client",
        true,
    ) {
        seen.insert(fact.relative_path.clone());
        hard_files.push(fact);
    }
    // ---- root-level group.json (older layout) ----
    if let Some(fact) = file_fact(data_dir, LEGACY_ROOT_GROUP_FILE, "legacy_group_doc", true) {
        if !seen.contains(&fact.relative_path) {
            seen.insert(fact.relative_path.clone());
            hard_files.push(fact);
        }
    }
    // ---- role.json (hub role or unreadable) ----
    if role_exists {
        if hub_role {
            if let Some(fact) = file_fact(data_dir, LEGACY_ROLE_FILE, "legacy_hub_role", true) {
                seen.insert(fact.relative_path.clone());
                hard_files.push(fact);
            }
        } else if role_state.is_none() {
            if let Some(fact) =
                file_fact(data_dir, LEGACY_ROLE_FILE, "legacy_role_unreadable", true)
            {
                seen.insert(fact.relative_path.clone());
                hard_files.push(fact);
            }
        }
    }

    // ---- control/ store ----
    let control_dir = data_dir.join(LEGACY_CONTROL_DIR);
    let control_group = control_dir.join(LEGACY_GROUP_FILE);
    let hub_control = hub_role || control_group.is_file();
    if control_dir.is_dir() {
        if let Some(fact) = file_fact(data_dir, "control/group.json", "legacy_group_doc", true) {
            seen.insert(fact.relative_path.clone());
            hard_files.push(fact);
        }
        for relative in [
            "control/subkey.seed",
            "control/subkey.cert.json",
            "control/root.pub",
            "control/refresh.json",
        ] {
            if let Some(fact) = file_fact(data_dir, relative, "legacy_custody", true) {
                seen.insert(fact.relative_path.clone());
                hard_files.push(fact);
            }
        }
        // Every other file under control/ is part of the old control store. On a hub it goes with
        // control/ during retirement; on a non-hub device it is advisory (never group authority).
        let mut others: Vec<String> = Vec::new();
        collect_files(&control_dir, "control", &mut others);
        others.sort();
        for relative in others {
            if seen.contains(&relative)
                || relative == "control/group.json"
                || relative == "control/subkey.seed"
                || relative == "control/subkey.cert.json"
                || relative == "control/root.pub"
                || relative == "control/refresh.json"
            {
                continue;
            }
            if let Some(fact) = file_fact(
                data_dir,
                &relative,
                if hub_control {
                    "legacy_control_store"
                } else {
                    "legacy_control_store_advisory"
                },
                false,
            ) {
                seen.insert(fact.relative_path.clone());
                advisory_files.push(fact);
            }
        }
    }

    // ---- old host custody/credential directory (secrets/) ----
    for relative in secrets_files(data_dir) {
        if let Some(fact) = file_fact(data_dir, &relative, "legacy_custody", true) {
            seen.insert(fact.relative_path.clone());
            hard_files.push(fact);
        }
    }

    // ---- hostless state and identity facts (never legacy) ----
    let hostless_state_present = super::genesis::has_hostless_ledger(data_dir);
    let (identity_id, identity_error) = match hoststore::identity_id(data_dir) {
        Ok(id) => (id, None),
        Err(error) => (None, Some(error.to_string())),
    };

    hard_files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    advisory_files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
    let host_mode = !hard_files.is_empty() || hostless_host_mode_marker(data_dir);
    LegacyFacts {
        data_dir: data_dir.display().to_string(),
        hard_files,
        advisory_files,
        hub_role,
        hostless_state_present,
        identity_id,
        identity_error,
        device_port: util::recorded_device_port(data_dir),
        host_mode,
    }
}

/// Whether the data directory still carries 2.2.0 host-mode credentials/config (group-client or
/// an old hub role) — used by `rollback-check`.
fn hostless_host_mode_marker(data_dir: &Path) -> bool {
    data_dir.join(LEGACY_GROUP_CLIENT_FILE).is_file() || role_is_hub_role(data_dir) == Some(true)
}

fn collect_files(root: &Path, prefix: &str, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let relative = format!("{prefix}/{name}");
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, &relative, out);
        } else if path.is_file() {
            out.push(relative);
        }
    }
}

fn walk_files(dir: &Path, prefix: &str, files: &mut Vec<(String, String, u64)>) -> Result<()> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    let mut names: Vec<_> = entries.flatten().collect();
    names.sort_by_key(|entry| entry.file_name());
    for entry in names {
        let name = entry.file_name().to_string_lossy().to_string();
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let path = entry.path();
        if path.is_dir() {
            walk_files(&path, &relative, files)?;
        } else if path.is_file() {
            let bytes = fs::read(&path).map_err(|error| {
                fail(
                    "retire_failed",
                    format!("cannot read {} for the manifest: {error}", path.display()),
                )
            })?;
            files.push((relative, sha256_hex(&bytes), bytes.len() as u64));
        }
    }
    Ok(())
}

fn tree_digest(root: &Path) -> Result<(String, u64, u64)> {
    let mut files: Vec<(String, String, u64)> = Vec::new();
    walk_files(root, "", &mut files)?;
    files.sort_by(|left, right| left.0.cmp(&right.0));
    let mut input = Vec::new();
    let mut total_bytes = 0u64;
    for (relative, digest, bytes) in &files {
        input.extend_from_slice(relative.as_bytes());
        input.push(b'\n');
        input.extend_from_slice(digest.as_bytes());
        input.push(b'\n');
        total_bytes += bytes;
    }
    Ok((sha256_hex(&input), total_bytes, files.len() as u64))
}

/// Move the old 2.2.0 group authority out of the live data directory into an offline backup
/// directory and record a manifest.
///
/// Moved (when present):
/// - `group-client.json` (2.2.0 host-mode membership);
/// - a root-level `group.json`;
/// - `role.json` when it is a hub role (or unreadable/malformed);
/// - the whole `control/` directory when a hub role or `control/group.json` is present (the old
///   host control store, including its group document and any subkey/root custody inside it);
/// - the old host's `secrets/` custody/credential directory (epoch subkey seeds and
///   certificates, root public key, legacy operator credential).
///
/// Never moved: `identity.key` (the machine identity continues as the member id), the mesh
/// transport pointer, `audit.db` (read-only evidence; archive separately), the hostless
/// namespace `group-hostless/`, and any other device state.
///
/// The backup directory must be outside the data directory and empty or absent. The source is
/// removed only after a successful move (rename, or copy + remove across filesystems); the
/// manifest is written owner-only inside the backup directory.
pub fn retire_legacy_authority(
    data_dir: &Path,
    backup_dir: &Path,
    now_ms: u64,
) -> Result<RetireReport> {
    if util::path_is_inside(backup_dir, data_dir) {
        return err(
            "retire_backup_inside_data",
            format!(
                "the offline backup {} must not be inside the live data directory {}",
                backup_dir.display(),
                data_dir.display()
            ),
        );
    }
    let facts = inspect_legacy_facts(data_dir);
    if facts.hard_files.is_empty() {
        return Ok(RetireReport {
            backup_dir: backup_dir.display().to_string(),
            manifest_path: None,
            moved: Vec::new(),
            remaining_hard: Vec::new(),
            advisories: facts.advisory_files,
        });
    }
    util::prepare_backup_dir(backup_dir, "retire_backup_unusable")?;

    let mut plan: Vec<(String, &'static str)> = Vec::new();
    let control_group_present = data_dir.join("control/group.json").is_file();
    let move_control_dir = facts.hub_role || control_group_present;
    if data_dir.join(LEGACY_GROUP_CLIENT_FILE).is_file() {
        plan.push((LEGACY_GROUP_CLIENT_FILE.to_owned(), "file"));
    }
    if data_dir.join(LEGACY_ROOT_GROUP_FILE).is_file() {
        plan.push((LEGACY_ROOT_GROUP_FILE.to_owned(), "file"));
    }
    if facts.hub_role || role_is_hub_role(data_dir).is_none() {
        if data_dir.join(LEGACY_ROLE_FILE).is_file() {
            plan.push((LEGACY_ROLE_FILE.to_owned(), "file"));
        }
    }
    if move_control_dir && data_dir.join(LEGACY_CONTROL_DIR).is_dir() {
        plan.push((LEGACY_CONTROL_DIR.to_owned(), "directory"));
    } else if !move_control_dir {
        // A non-hub control store is not authority; leave it in place and report it as advisory.
    }
    if !secrets_files(data_dir).is_empty() {
        plan.push(("secrets".to_owned(), "directory"));
    }

    let mut moved: Vec<MovedItem> = Vec::new();
    let mut manifest_items: Vec<Value> = Vec::new();
    for (relative, kind) in plan {
        let source = util::under(data_dir, &relative);
        if !source.exists() {
            continue;
        }
        let (digest, bytes, files) = if kind == "directory" {
            tree_digest(&source)?
        } else {
            let bytes = fs::read(&source).map_err(|error| {
                fail(
                    "retire_failed",
                    format!("cannot read {}: {error}", source.display()),
                )
            })?;
            (sha256_hex(&bytes), bytes.len() as u64, 1u64)
        };
        let destination = util::under(backup_dir, &relative);
        util::move_path(&source, &destination)?;
        if !destination.exists() {
            return err(
                "retire_failed",
                format!(
                    "the retirement of {} did not land at {}",
                    source.display(),
                    destination.display()
                ),
            );
        }
        // Read the moved bytes back where possible, so the manifest records what actually landed.
        let (landed_digest, landed_bytes) = if kind == "directory" {
            let (digest, bytes, _) = tree_digest(&destination)?;
            (digest, bytes)
        } else {
            match util::digest_line(&destination) {
                Some((digest, bytes)) => (digest, bytes),
                None => (digest.clone(), bytes),
            }
        };
        if landed_digest != digest || (kind == "file" && landed_bytes != bytes) {
            return err(
                "retire_failed",
                format!(
                    "the moved copy of {} does not match the source digest; inspect {} before retrying",
                    relative,
                    backup_dir.display()
                ),
            );
        }
        moved.push(MovedItem {
            relative_path: relative.clone(),
            kind: kind.to_owned(),
            sha256: landed_digest.clone(),
            bytes: landed_bytes,
            files,
        });
        manifest_items.push(serde_json::json!({
            "relative_path": relative,
            "kind": kind,
            "sha256": landed_digest,
            "bytes": landed_bytes,
            "files": files,
        }));
    }

    let after = inspect_legacy_facts(data_dir);
    if !after.hard_files.is_empty() {
        return err(
            "retire_incomplete",
            format!(
                "legacy authority files remain after retirement: {}",
                after
                    .hard_files
                    .iter()
                    .map(|file| file.relative_path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }

    let manifest_path = backup_dir.join(RETIREMENT_MANIFEST);
    let manifest = serde_json::json!({
        "format": RETIREMENT_MANIFEST_FORMAT,
        "version": 1,
        "retired_at_ms": now_ms,
        "data_dir": data_dir.display().to_string(),
        "backup_dir": backup_dir.display().to_string(),
        "note": "offline rollback backup: keep together with the 2.2.0 host backup and the bundle; v2.2.0 tag/mirror are not moved",
        "moved": manifest_items,
        "left_in_place": ["identity.key", "audit.db", "group-hostless/", "mesh transport pointer"],
    });
    util::write_private_file(&manifest_path, &util::pretty_json(&manifest)?)?;

    Ok(RetireReport {
        backup_dir: backup_dir.display().to_string(),
        manifest_path: Some(manifest_path.display().to_string()),
        moved,
        remaining_hard: Vec::new(),
        advisories: after.advisory_files,
    })
}

/// Build a human-readable list of the hard files, for refusal details.
pub fn hard_file_list(facts: &LegacyFacts) -> String {
    facts
        .hard_files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether a data directory is clean of 2.2.0 host-mode membership (used by rollback checks):
/// returns `(clean, hard_files, host_mode, hostless_state_present)`.
pub fn rollback_host_mode_check(data_dir: &Path) -> (bool, LegacyFacts) {
    let facts = inspect_legacy_facts(data_dir);
    (facts.hard_files.is_empty(), facts)
}

/// Ensure the old host's `group.json` path and the hostless namespace are distinct, for
/// diagnostics: returns `(old_group_path, hostless_ledger_path)`.
pub fn authority_paths(data_dir: &Path) -> (PathBuf, PathBuf) {
    (
        util::under(data_dir, "control/group.json"),
        super::genesis::ledger_path_for(data_dir),
    )
}

/// The immutable 2.2.0 identity files that must stay in place across the cutover.
pub fn preserved_files(data_dir: &Path) -> Vec<String> {
    [IDENTITY_FILE, "console.json", AUDIT_DB_FILE]
        .iter()
        .filter(|name| data_dir.join(name).is_file())
        .map(|name| (*name).to_owned())
        .collect()
}
