//! The group store: `<hub data>/control/group.json`, one atomic 0600 JSON document that is the
//! group host's authority for membership, roles, one-time codes and presence.
//!
//! **One writer, one document.** Every mutation is clone → change → persist (temporary file,
//! fsync, rename) → swap under the store's mutex, the same discipline as the control stores. A
//! failed write leaves the in-memory document exactly as it was. The file is written 0600 on
//! Unix and carries no backup copy: a spent one-time code can never be resurrected from a
//! `.bak`, and a corrupt or unreadable file is a closed startup error, never a silent reset of
//! membership.
//!
//! **Hashes only.** Join and pairing codes are 32 lowercase hex characters (16 random bytes)
//! minted here; the store keeps only `sha256(code)` alongside the code's id, expiry and
//! `used_at_ms`. Consumption happens under the store lock in the same write as the role and
//! presence change it authorizes, so a code is never spent without the role and a role is never
//! granted without spending the code.
//!
//! **Migration.** When `group.json` is absent, [`GroupStore::open`] creates it from a
//! [`GroupSeed`]: the hub peer id as admin plus every device row the control workspace holds as
//! member, unless [`MIGRATION_MEMBERS_ENV`] names an explicit allowlist of member device ids. The
//! control stores (`devices.json`, `tokens.json`, `workspace.json`, ...) are only read, never
//! written, so devices, tokens, grants, audit and the grant epoch are retained unchanged and no
//! fleet row is added. An existing `group.json` is loaded and validated, never re-migrated, so the
//! migration is idempotent.
//!
//! **Presence.** `presence[peer].last_seen_ms` is bumped on every authenticated group RPC and
//! on `heartbeat`; it is persisted with the document. `online` is derived by the host from the
//! control fleet's live presence OR a `last_seen_ms` within [`ONLINE_WINDOW_MS`].

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use summrise_control::auth::{constant_time_eq, random_32};
use summrise_control::hash::sha256_hex;
use summrise_control::hex;
use summrise_control::role::ControlRole;
use summrise_control::serve::state::ControlState;
use summrise_control::store::{create_data_dir, write_json_atomic_without_backup};

/// The group store's file name under `<data>/control`.
pub const GROUP_FILE: &str = "group.json";

/// The first-migration member allowlist environment variable: comma-separated 64-hex device ids.
///
/// Unset or empty keeps the historical rule (every control device row becomes a member). When
/// set, only the listed rows become members; the hub is always the admin. The variable only
/// affects a first migration — an existing `group.json` is never re-seeded — and the control store
/// is not changed either way. This is the supported way to keep a stale/foreign device row out of
/// a group without editing the control JSON or advancing the grant epoch.
pub const MIGRATION_MEMBERS_ENV: &str = "SUMMRISE_GROUP_MIGRATION_MEMBERS";

/// The schema version this build writes and the only one it loads.
pub const GROUP_VERSION: u32 = 1;

/// The group name a fresh group gets when the workspace names none.
pub const DEFAULT_GROUP_NAME: &str = "Local";

/// The longest group name, in characters, after trimming.
pub const MAX_GROUP_NAME_CHARS: usize = 64;

/// How long a freshly minted join code stays usable.
pub const JOIN_CODE_TTL_MS: u64 = 10 * 60 * 1000;

/// How long a freshly minted admin pairing code stays usable.
pub const PAIR_CODE_TTL_MS: u64 = 5 * 60 * 1000;

/// How many live (unspent, unexpired) join codes may exist at once.
pub const MAX_LIVE_JOIN_CODES: usize = 16;

/// How many live (unspent, unexpired) pairing codes may exist at once.
pub const MAX_LIVE_PAIR_CODES: usize = 8;

/// How long a used or expired code row is retained in the bounded list before pruning.
pub const CODE_RETENTION_MS: u64 = 60 * 60 * 1000;

/// The hard bound on rows kept in either code list (used + live + recently expired).
pub const MAX_CODE_ROWS: usize = 64;

/// How recently a device must have been seen for the host to call it online.
pub const ONLINE_WINDOW_MS: u64 = 45 * 1000;

/// One device's role in the group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroupRole {
    /// Full member powers plus token, enrollment, pairing, rename and machine-removal admin.
    Admin,
    /// Reads fleet/audit/epoch/status, operates machines through group MCP, heartbeats.
    Member,
}

impl GroupRole {
    /// The wire and disk spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            GroupRole::Admin => "admin",
            GroupRole::Member => "member",
        }
    }
}

impl std::fmt::Display for GroupRole {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One one-time code row: the hash only, never the code itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupCode {
    /// Non-secret row id (16 lowercase hex characters).
    pub id: String,
    /// SHA-256 of the issued code, 64 lowercase hex characters.
    pub code_hash: String,
    /// When the code stops being usable, Unix milliseconds.
    pub expires_at_ms: u64,
    /// When the code was spent, Unix milliseconds; `None` while it is still live.
    #[serde(default)]
    pub used_at_ms: Option<u64>,
}

/// One device's presence row: when the group host last authenticated a call from it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresenceRow {
    /// Unix milliseconds of the last authenticated group RPC or heartbeat.
    pub last_seen_ms: u64,
}

/// The whole persisted group document (contract shape).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupDoc {
    /// Schema version; always [`GROUP_VERSION`].
    pub v: u32,
    /// The group's display name.
    pub name: String,
    /// When the group was created, Unix milliseconds.
    pub created_at_ms: u64,
    /// When the document last changed, Unix milliseconds.
    pub updated_at_ms: u64,
    /// The host's mesh peer id (64 lowercase hex) — the group address.
    pub hub_peer_id: String,
    /// The host's device id; the same value as `hub_peer_id`.
    pub hub_device_id: String,
    /// Device id → role.
    pub roles: BTreeMap<String, GroupRole>,
    /// One-time join codes (hashes only).
    #[serde(default)]
    pub join_codes: Vec<GroupCode>,
    /// One-time admin pairing codes (hashes only).
    #[serde(default)]
    pub pairing_codes: Vec<GroupCode>,
    /// Device id → presence.
    #[serde(default)]
    pub presence: BTreeMap<String, PresenceRow>,
}

/// What a migration or fresh create seeds the group with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupSeed {
    /// The group's display name; normalized on create.
    pub name: String,
    /// The hub's mesh peer id (`role.hub_node_id()`, 64 lowercase hex).
    pub hub_peer_id: String,
    /// Every device row the control workspace currently holds (the hub's own row included).
    pub member_ids: Vec<String>,
}

impl GroupSeed {
    /// Seed from the opened control role: the workspace name (or `Local`), the hub identity, and
    /// every device row of the workspace.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_control(role: &ControlRole) -> GroupSeed {
        Self::from_control_allowing(role, None)
    }

    /// Seed from the opened control role, optionally restricting the non-hub members to `allowlist`.
    ///
    /// `None` keeps every control device row (the historical migration); `Some(ids)` keeps the hub
    /// plus only the rows whose id is in `ids`. The allowlist never adds a row the control store
    /// does not hold, and the hub row is always kept so the group has its admin.
    pub fn from_control_allowing(role: &ControlRole, allowlist: Option<&[String]>) -> GroupSeed {
        let workspace = role.workspace();
        let name =
            normalize_group_name(&workspace.name).unwrap_or_else(|| DEFAULT_GROUP_NAME.to_owned());
        let hub_peer_id = role.hub_node_id().to_owned();
        let member_ids = role
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .list_for(&workspace.id)
            .into_iter()
            .map(|device| device.id)
            .filter(|id| {
                id == &hub_peer_id
                    || allowlist.is_none_or(|allowed| allowed.iter().any(|entry| entry == id))
            })
            .collect();
        GroupSeed {
            name,
            hub_peer_id,
            member_ids,
        }
    }

    /// Seed a fresh group with the hub admin only and no stale rows.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn fresh(hub_peer_id: impl Into<String>) -> GroupSeed {
        GroupSeed {
            name: DEFAULT_GROUP_NAME.to_owned(),
            hub_peer_id: hub_peer_id.into(),
            member_ids: Vec::new(),
        }
    }

    /// Build the initial document for this seed at `now_ms`.
    fn build_doc(&self, now_ms: u64) -> Result<GroupDoc, StoreError> {
        if !is_peer_id(&self.hub_peer_id) {
            return Err(StoreError::InvalidSeed(
                "the hub peer id must be 64 lowercase hex characters",
            ));
        }
        let Some(name) = normalize_group_name(&self.name) else {
            return Err(StoreError::InvalidSeed(
                "the group name must be 1 to 64 characters with no control characters",
            ));
        };
        let mut roles = BTreeMap::new();
        roles.insert(self.hub_peer_id.clone(), GroupRole::Admin);
        for member in &self.member_ids {
            if !is_peer_id(member) {
                return Err(StoreError::InvalidSeed(
                    "a migrated device id is not 64 lowercase hex characters",
                ));
            }
            if member == &self.hub_peer_id {
                continue;
            }
            roles.insert(member.clone(), GroupRole::Member);
        }
        let mut presence = BTreeMap::new();
        presence.insert(
            self.hub_peer_id.clone(),
            PresenceRow {
                last_seen_ms: now_ms,
            },
        );
        Ok(GroupDoc {
            v: GROUP_VERSION,
            name,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            hub_peer_id: self.hub_peer_id.clone(),
            hub_device_id: self.hub_peer_id.clone(),
            roles,
            join_codes: Vec::new(),
            pairing_codes: Vec::new(),
            presence,
        })
    }
}

/// A freshly minted one-time code: the plaintext exists in the answer only, never on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedCode {
    /// The plaintext code (32 lowercase hex characters). Returned once; only its hash is kept.
    pub code: String,
    /// When the code stops being usable, Unix milliseconds.
    pub expires_at_ms: u64,
}

/// What a join call did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinOutcome {
    /// The caller was added as a member and the join code was spent.
    Joined(GroupRole),
    /// The caller already held a role; nothing was spent and nothing changed.
    AlreadyMember(GroupRole),
}

/// Why a code could not be issued or spent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeError {
    /// Unknown, used, expired, empty or wrong-kind code. One answer on purpose.
    Invalid,
    /// The live outstanding cap for this kind was reached.
    TooMany,
    /// The document could not be persisted; nothing changed.
    Storage(String),
}

impl From<StoreError> for CodeError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Io(_) | StoreError::Corrupt(_) | StoreError::InsecurePermissions { .. } => {
                CodeError::Storage(error.to_string())
            }
            other => CodeError::Storage(other.to_string()),
        }
    }
}

/// Why a leave/remove was refused by the membership guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RoleError {
    /// The caller/target holds no role.
    NotMember,
    /// The action would leave zero admins.
    LastAdmin,
    /// The host machine cannot be removed or leave its own group.
    HostProtected,
    /// The document could not be persisted; nothing changed.
    Storage(String),
}

impl From<StoreError> for RoleError {
    fn from(error: StoreError) -> Self {
        RoleError::Storage(error.to_string())
    }
}

/// Why the store could not be opened, loaded or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// Reading or writing the document failed.
    Io(String),
    /// The document is unreadable, unsupported or breaks a store invariant.
    Corrupt(String),
    /// The file's Unix mode is not 0600.
    InsecurePermissions {
        /// The file path.
        path: PathBuf,
        /// The mode bits found.
        mode: u32,
    },
    /// `group.json` names another hub than the control role/seed does.
    HubMismatch {
        /// The hub id the group file names.
        expected: String,
        /// The hub id the control role/seed names.
        found: String,
    },
    /// The migration/fresh seed itself is malformed.
    InvalidSeed(&'static str),
    /// The group name failed validation (empty, too long, control characters).
    InvalidName,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Io(reason) => {
                write!(formatter, "the group store could not be written: {reason}")
            }
            StoreError::Corrupt(reason) => {
                write!(formatter, "the group store is unusable: {reason}")
            }
            StoreError::InsecurePermissions { path, mode } => write!(
                formatter,
                "{} has mode {:04o}; the group store must be 0600",
                path.display(),
                mode
            ),
            StoreError::HubMismatch { expected, found } => write!(
                formatter,
                "the group store belongs to hub {found}, but this host is {expected}"
            ),
            StoreError::InvalidSeed(reason) => {
                write!(formatter, "the group seed is invalid: {reason}")
            }
            StoreError::InvalidName => formatter
                .write_str("the group name must be 1 to 64 characters with no control characters"),
        }
    }
}

impl std::error::Error for StoreError {}

/// A 64-character lowercase hex id (peer id, device id, code hash, workspace-agnostic ids).
pub fn is_peer_id(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Parse [`MIGRATION_MEMBERS_ENV`]: empty/whitespace is `None`; otherwise a comma-separated list
/// of unique 64-hex device ids. A malformed entry is a closed migration refusal, never a silently
/// widened seed.
pub fn parse_migration_allowlist(raw: &str) -> Result<Option<Vec<String>>, StoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut ids = Vec::new();
    for part in trimmed.split(',') {
        let id = part.trim();
        if !is_peer_id(id) {
            return Err(StoreError::InvalidSeed(
                "SUMMRISE_GROUP_MIGRATION_MEMBERS must be comma-separated 64-hex device ids",
            ));
        }
        if !ids.iter().any(|existing| existing == id) {
            ids.push(id.to_owned());
        }
    }
    Ok(Some(ids))
}

/// Read the optional first-migration allowlist from [`MIGRATION_MEMBERS_ENV`].
fn migration_allowlist_from_env() -> Result<Option<Vec<String>>, StoreError> {
    match std::env::var_os(MIGRATION_MEMBERS_ENV) {
        None => Ok(None),
        Some(raw) => parse_migration_allowlist(&raw.to_string_lossy()),
    }
}

/// Normalize a group name: trim; require 1..=64 characters and no control characters.
/// Returns `None` when the name is invalid.
pub fn normalize_group_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.chars().count() > MAX_GROUP_NAME_CHARS {
        return None;
    }
    if trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

/// The persisted group: one document behind one mutex, with every mutation written atomically.
#[derive(Debug)]
pub struct GroupStore {
    path: PathBuf,
    doc: Mutex<GroupDoc>,
}

impl GroupStore {
    /// Where the group document lives under a control directory.
    pub fn path(control_dir: &Path) -> PathBuf {
        control_dir.join(GROUP_FILE)
    }

    /// Open or migrate the group store under the hub's control state. See [`GroupStore::open`].
    pub fn open_for_control(
        control: &ControlState,
        now_ms: u64,
    ) -> Result<(GroupStore, bool), StoreError> {
        let allowlist = migration_allowlist_from_env()?;
        Self::open_for_control_allowing(control, now_ms, allowlist.as_deref())
    }

    /// Open or migrate the group store with an explicit first-migration allowlist.
    ///
    /// `None` migrates every control device row; `Some(ids)` keeps only those rows plus the hub.
    /// An existing `group.json` is loaded and never re-seeded, so the allowlist only matters when
    /// this call creates the file. The control store is read and never written.
    pub fn open_for_control_allowing(
        control: &ControlState,
        now_ms: u64,
        allowlist: Option<&[String]>,
    ) -> Result<(GroupStore, bool), StoreError> {
        let role = control.role();
        let total = role
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .list_for(&role.workspace_id())
            .len();
        let seed = GroupSeed::from_control_allowing(role, allowlist);
        let (store, created) = GroupStore::open(&role.control_dir, &seed, now_ms)?;
        if created && allowlist.is_some() {
            eprintln!(
                "summrise: group migration seeded {} of {} control device row(s) under {}",
                seed.member_ids.len(),
                total,
                MIGRATION_MEMBERS_ENV
            );
        }
        Ok((store, created))
    }

    /// Load `<control_dir>/group.json`, or create it from `seed` when absent.
    ///
    /// Returns the store and whether this call created the file (`true` = migrated/fresh; a
    /// second open of the same directory returns `false` and ignores the seed's member list).
    /// An existing file is validated and its hub id must equal `seed.hub_peer_id`.
    pub fn open(
        control_dir: &Path,
        seed: &GroupSeed,
        now_ms: u64,
    ) -> Result<(GroupStore, bool), StoreError> {
        let path = GroupStore::path(control_dir);
        match load_doc(&path)? {
            Some(doc) => {
                if doc.hub_peer_id != seed.hub_peer_id {
                    return Err(StoreError::HubMismatch {
                        expected: seed.hub_peer_id.clone(),
                        found: doc.hub_peer_id,
                    });
                }
                Ok((
                    GroupStore {
                        path,
                        doc: Mutex::new(doc),
                    },
                    false,
                ))
            }
            None => {
                let doc = seed.build_doc(now_ms)?;
                validate_doc(&doc)?;
                create_data_dir(control_dir).map_err(|error| {
                    StoreError::Io(format!("cannot create {}: {error}", control_dir.display()))
                })?;
                persist(&path, &doc)?;
                Ok((
                    GroupStore {
                        path,
                        doc: Mutex::new(doc),
                    },
                    true,
                ))
            }
        }
    }

    /// A read-only copy of the whole document.
    pub fn snapshot(&self) -> GroupDoc {
        self.lock().clone()
    }

    /// The host's mesh peer id (the group address).
    pub fn hub_peer_id(&self) -> String {
        self.lock().hub_peer_id.clone()
    }

    /// The host's device id (the same value as [`GroupStore::hub_peer_id`]).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn hub_device_id(&self) -> String {
        self.lock().hub_device_id.clone()
    }

    /// The group's current display name.
    pub fn name(&self) -> String {
        self.lock().name.clone()
    }

    /// The caller's role, or `None` when the caller holds no role.
    pub fn role_of(&self, peer_id: &str) -> Option<GroupRole> {
        self.lock().roles.get(peer_id).copied()
    }

    /// How many admins the group currently has.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn admin_count(&self) -> usize {
        admin_count_in(&self.lock())
    }

    /// Every role holder, sorted by device id.
    pub fn members(&self) -> Vec<(String, GroupRole)> {
        self.lock()
            .roles
            .iter()
            .map(|(id, role)| (id.clone(), *role))
            .collect()
    }

    /// When the group host last authenticated a call from `peer_id`, if ever.
    pub fn last_seen(&self, peer_id: &str) -> Option<u64> {
        self.lock()
            .presence
            .get(peer_id)
            .map(|row| row.last_seen_ms)
    }

    /// Record one authenticated call from `peer_id` at `now_ms` (persisted; monotonic).
    pub fn touch_presence(&self, peer_id: &str, now_ms: u64) -> Result<(), StoreError> {
        self.mutate(now_ms, |doc| {
            touch_presence_in(doc, peer_id, now_ms);
            Ok(())
        })
    }

    /// Mint one single-use join code. See [`GroupStore::issue_code`].
    pub fn issue_join_code(&self, now_ms: u64) -> Result<IssuedCode, CodeError> {
        self.issue_code(CodeKind::Join, now_ms)
    }

    /// Mint one single-use admin pairing code. See [`GroupStore::issue_code`].
    pub fn issue_pair_code(&self, now_ms: u64) -> Result<IssuedCode, CodeError> {
        self.issue_code(CodeKind::Pair, now_ms)
    }

    /// Spend a join code and add `member_id` as a member in one write.
    ///
    /// A caller that already holds a role is idempotent: nothing is spent or changed and the
    /// existing role is returned. For a caller with no role the join code must be live and
    /// unspent; it is marked used in the same write that inserts the member role.
    pub fn redeem_join(
        &self,
        code: &str,
        member_id: &str,
        now_ms: u64,
    ) -> Result<JoinOutcome, CodeError> {
        self.mutate(now_ms, |doc| {
            if let Some(role) = doc.roles.get(member_id).copied() {
                touch_presence_in(doc, member_id, now_ms);
                return Ok(JoinOutcome::AlreadyMember(role));
            }
            consume_code(&mut doc.join_codes, code, now_ms)?;
            doc.roles.insert(member_id.to_owned(), GroupRole::Member);
            touch_presence_in(doc, member_id, now_ms);
            Ok(JoinOutcome::Joined(GroupRole::Member))
        })
    }

    /// Spend a pairing code and make `member_id` an admin in one write.
    ///
    /// Returns `(role, changed)`: an existing admin is answered `(Admin, false)` without
    /// consuming the code (the code stays for its intended target and no audit row is earned).
    /// A member or a registered non-member is promoted to admin and the code is spent.
    pub fn redeem_pair(
        &self,
        code: &str,
        member_id: &str,
        now_ms: u64,
    ) -> Result<(GroupRole, bool), CodeError> {
        self.mutate(now_ms, |doc| {
            if doc.roles.get(member_id) == Some(&GroupRole::Admin) {
                touch_presence_in(doc, member_id, now_ms);
                return Ok((GroupRole::Admin, false));
            }
            consume_code(&mut doc.pairing_codes, code, now_ms)?;
            doc.roles.insert(member_id.to_owned(), GroupRole::Admin);
            touch_presence_in(doc, member_id, now_ms);
            Ok((GroupRole::Admin, true))
        })
    }

    /// Rename the group. The name is normalized first; invalid names are refused.
    pub fn rename(&self, name: &str, now_ms: u64) -> Result<String, StoreError> {
        let normalized = normalize_group_name(name).ok_or(StoreError::InvalidName)?;
        self.mutate(now_ms, |doc| {
            doc.name = normalized.clone();
            Ok(normalized.clone())
        })
    }

    /// The host-protection and last-admin guards for removing `target`, before any control
    /// call: `HostProtected` for the host peer id, `LastAdmin` when the target is the only
    /// admin, otherwise the target's current role (`None` when it holds none).
    pub fn precheck_remove(&self, target: &str) -> Result<Option<GroupRole>, RoleError> {
        let doc = self.lock();
        remove_guard(&doc, target)?;
        Ok(doc.roles.get(target).copied())
    }

    /// The same guards [`GroupStore::precheck_remove`] applies, for the full-removal path that
    /// runs after the control device was deleted (tokens revoked, epoch bumped, peer revoked).
    /// Removes the role and presence row; returns the role the target held.
    pub fn remove_role_for_admin(
        &self,
        target: &str,
        now_ms: u64,
    ) -> Result<Option<GroupRole>, RoleError> {
        self.mutate(now_ms, |doc| {
            remove_guard(doc, target)?;
            let role = doc.roles.remove(target);
            doc.presence.remove(target);
            Ok(role)
        })
    }

    /// The host-protection and last-admin guards for `leave` by `caller`, before any control
    /// call: `HostProtected` for the host peer id, `LastAdmin` when the caller is the only
    /// admin, `NotMember` when the caller holds no role.
    pub fn precheck_leave(&self, caller: &str) -> Result<GroupRole, RoleError> {
        let doc = self.lock();
        leave_guard(&doc, caller)
    }

    /// Finish a leave after the control device was removed: re-run the guards, remove the
    /// caller's role and presence row, and return the role the caller held.
    pub fn remove_role_for_leave(&self, caller: &str, now_ms: u64) -> Result<GroupRole, RoleError> {
        self.mutate(now_ms, |doc| {
            let role = leave_guard(doc, caller)?;
            doc.roles.remove(caller);
            doc.presence.remove(caller);
            Ok(role)
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, GroupDoc> {
        self.doc
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Clone → change → persist → swap, all under the document lock. A persist failure leaves
    /// the in-memory document exactly as it was.
    fn mutate<T, E>(
        &self,
        now_ms: u64,
        change: impl FnOnce(&mut GroupDoc) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        let mut guard = self.lock();
        let mut next = guard.clone();
        let outcome = change(&mut next)?;
        next.updated_at_ms = next.updated_at_ms.max(now_ms);
        persist(&self.path, &next).map_err(E::from)?;
        *guard = next;
        Ok(outcome)
    }

    fn issue_code(&self, kind: CodeKind, now_ms: u64) -> Result<IssuedCode, CodeError> {
        let (ttl, cap) = match kind {
            CodeKind::Join => (JOIN_CODE_TTL_MS, MAX_LIVE_JOIN_CODES),
            CodeKind::Pair => (PAIR_CODE_TTL_MS, MAX_LIVE_PAIR_CODES),
        };
        self.mutate(now_ms, |doc| {
            prune_codes(&mut doc.join_codes, now_ms);
            prune_codes(&mut doc.pairing_codes, now_ms);
            let list = match kind {
                CodeKind::Join => &mut doc.join_codes,
                CodeKind::Pair => &mut doc.pairing_codes,
            };
            let live = list
                .iter()
                .filter(|code| code.used_at_ms.is_none() && code.expires_at_ms > now_ms)
                .count();
            if live >= cap {
                return Err(CodeError::TooMany);
            }
            let code = mint_hex(16);
            let entry = GroupCode {
                id: mint_hex(8),
                code_hash: sha256_hex(code.as_bytes()),
                expires_at_ms: now_ms.saturating_add(ttl),
                used_at_ms: None,
            };
            list.push(entry);
            prune_codes(list, now_ms);
            Ok(IssuedCode {
                code,
                expires_at_ms: now_ms.saturating_add(ttl),
            })
        })
    }
}

#[derive(Clone, Copy)]
enum CodeKind {
    Join,
    Pair,
}

fn admin_count_in(doc: &GroupDoc) -> usize {
    doc.roles
        .values()
        .filter(|role| **role == GroupRole::Admin)
        .count()
}

/// The host-protection and last-admin guards shared by `precheck_remove` and
/// `remove_role_for_admin`.
fn remove_guard(doc: &GroupDoc, target: &str) -> Result<(), RoleError> {
    if target == doc.hub_peer_id {
        return Err(RoleError::HostProtected);
    }
    if doc.roles.get(target) == Some(&GroupRole::Admin) && admin_count_in(doc) <= 1 {
        return Err(RoleError::LastAdmin);
    }
    Ok(())
}

/// The host-protection and last-admin guards shared by `precheck_leave` and
/// `remove_role_for_leave`.
fn leave_guard(doc: &GroupDoc, caller: &str) -> Result<GroupRole, RoleError> {
    if caller == doc.hub_peer_id {
        return Err(RoleError::HostProtected);
    }
    let Some(role) = doc.roles.get(caller).copied() else {
        return Err(RoleError::NotMember);
    };
    if role == GroupRole::Admin && admin_count_in(doc) <= 1 {
        return Err(RoleError::LastAdmin);
    }
    Ok(role)
}

fn touch_presence_in(doc: &mut GroupDoc, peer_id: &str, now_ms: u64) {
    doc.presence
        .entry(peer_id.to_owned())
        .and_modify(|row| row.last_seen_ms = row.last_seen_ms.max(now_ms))
        .or_insert(PresenceRow {
            last_seen_ms: now_ms,
        });
}

/// Spend one live code from `codes`: the hash must match an unspent, unexpired row. The row's
/// `used_at_ms` is set; the caller persists the same document write that grants the role.
fn consume_code(codes: &mut [GroupCode], code: &str, now_ms: u64) -> Result<(), CodeError> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Err(CodeError::Invalid);
    }
    let hash = sha256_hex(trimmed.as_bytes());
    let mut matched = None;
    for (index, entry) in codes.iter().enumerate() {
        let same = constant_time_eq(entry.code_hash.as_bytes(), hash.as_bytes());
        if same && entry.used_at_ms.is_none() && entry.expires_at_ms > now_ms {
            matched = Some(index);
        }
    }
    match matched {
        Some(index) => {
            codes[index].used_at_ms = Some(now_ms);
            Ok(())
        }
        None => Err(CodeError::Invalid),
    }
}

/// Drop used/expired rows past their retention window, then enforce the hard list cap
/// (oldest expiry first).
fn prune_codes(codes: &mut Vec<GroupCode>, now_ms: u64) {
    codes.retain(|code| match code.used_at_ms {
        Some(used) => now_ms.saturating_sub(used) < CODE_RETENTION_MS,
        None => {
            code.expires_at_ms > now_ms
                || now_ms.saturating_sub(code.expires_at_ms) < CODE_RETENTION_MS
        }
    });
    if codes.len() > MAX_CODE_ROWS {
        codes.sort_by_key(|code| code.expires_at_ms);
        let drop = codes.len() - MAX_CODE_ROWS;
        codes.drain(..drop);
    }
}

/// `count` random bytes as lowercase hex (used for codes and their non-secret row ids).
fn mint_hex(count: usize) -> String {
    let bytes = random_32();
    hex::encode(&bytes[..count])
}

fn persist(path: &Path, doc: &GroupDoc) -> Result<(), StoreError> {
    write_json_atomic_without_backup(path, doc)
        .map_err(|error| StoreError::Io(format!("cannot write {}: {error}", path.display())))
}

/// Load and validate the document; `None` when the file does not exist.
fn load_doc(path: &Path) -> Result<Option<GroupDoc>, StoreError> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(StoreError::Io(format!(
                "cannot read {}: {error}",
                path.display()
            )))
        }
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode() & 0o777;
        if mode != 0o600 {
            return Err(StoreError::InsecurePermissions {
                path: path.to_path_buf(),
                mode,
            });
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    let bytes = fs::read(path)
        .map_err(|error| StoreError::Io(format!("cannot read {}: {error}", path.display())))?;
    let doc: GroupDoc = serde_json::from_slice(&bytes).map_err(|error| {
        StoreError::Corrupt(format!("{} is not a group store: {error}", path.display()))
    })?;
    validate_doc(&doc)?;
    Ok(Some(doc))
}

/// Check every invariant the store relies on at load time. A broken file is a closed error;
/// membership is never silently reset or repaired.
pub fn validate_doc(doc: &GroupDoc) -> Result<(), StoreError> {
    let corrupt = |reason: &str| StoreError::Corrupt(reason.to_owned());
    if doc.v != GROUP_VERSION {
        return Err(StoreError::Corrupt(format!(
            "unsupported group store version {}",
            doc.v
        )));
    }
    if !is_peer_id(&doc.hub_peer_id) {
        return Err(corrupt(
            "the hub peer id is not 64 lowercase hex characters",
        ));
    }
    if doc.hub_device_id != doc.hub_peer_id {
        return Err(corrupt("hub_device_id does not equal hub_peer_id"));
    }
    if normalize_group_name(&doc.name).as_deref() != Some(doc.name.as_str()) {
        return Err(corrupt("the group name is not normalized"));
    }
    if admin_count_in(doc) == 0 {
        return Err(corrupt("the group has no admin"));
    }
    // The host is always an admin: it is the group's own machine, the last-admin/remove guards
    // name it, and every admin op resolves its role from this row. A document where the hub has
    // no role or a member role is never repaired; it is a closed corrupt-store error.
    match doc.roles.get(&doc.hub_peer_id) {
        Some(GroupRole::Admin) => {}
        Some(_) => return Err(corrupt("the hub peer is not an admin role holder")),
        None => return Err(corrupt("the hub peer has no role in the group")),
    }
    for peer in doc.roles.keys() {
        if !is_peer_id(peer) {
            return Err(corrupt("a role key is not 64 lowercase hex characters"));
        }
    }
    for peer in doc.presence.keys() {
        if !is_peer_id(peer) {
            return Err(corrupt("a presence key is not 64 lowercase hex characters"));
        }
    }
    for list in [&doc.join_codes, &doc.pairing_codes] {
        let mut ids = std::collections::BTreeSet::new();
        let mut hashes = std::collections::BTreeSet::new();
        for code in list {
            if code.id.is_empty() || code.id.len() > 64 {
                return Err(corrupt("a code row id is empty or too long"));
            }
            if !is_peer_id(&code.code_hash) {
                return Err(corrupt("a code hash is not 64 lowercase hex characters"));
            }
            if code.expires_at_ms == 0 {
                return Err(corrupt("a code row has no expiry"));
            }
            if !ids.insert(code.id.as_str()) || !hashes.insert(code.code_hash.as_str()) {
                return Err(corrupt("a code row id or hash appears twice"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    fn doc(hub: &str, roles: &[(&str, GroupRole)]) -> GroupDoc {
        GroupDoc {
            v: GROUP_VERSION,
            name: "Local".to_owned(),
            created_at_ms: 1,
            updated_at_ms: 1,
            hub_peer_id: hub.to_owned(),
            hub_device_id: hub.to_owned(),
            roles: roles
                .iter()
                .map(|(id, role)| ((*id).to_owned(), *role))
                .collect(),
            join_codes: Vec::new(),
            pairing_codes: Vec::new(),
            presence: BTreeMap::new(),
        }
    }

    /// The last-admin guards refuse a non-host sole admin before any mutation. A valid store
    /// always has the hub as an admin, so a non-host sole admin cannot be opened (`validate_doc`
    /// refuses the document); these guards are the defense in depth, tested on the document.
    #[test]
    fn last_admin_guards_refuse_a_non_host_sole_admin() {
        let hub = "ab".repeat(32);
        let other = "cd".repeat(32);
        let hostless = doc(&hub, &[(&other, GroupRole::Admin)]);
        assert_eq!(remove_guard(&hostless, &other), Err(RoleError::LastAdmin));
        assert_eq!(leave_guard(&hostless, &other), Err(RoleError::LastAdmin));
        assert_eq!(remove_guard(&hostless, &hub), Err(RoleError::HostProtected));
        assert_eq!(leave_guard(&hostless, &hub), Err(RoleError::HostProtected));

        let valid = doc(
            &hub,
            &[(&hub, GroupRole::Admin), (&other, GroupRole::Admin)],
        );
        assert_eq!(remove_guard(&valid, &other), Ok(()));
        assert_eq!(leave_guard(&valid, &other), Ok(GroupRole::Admin));
        assert_eq!(remove_guard(&valid, &hub), Err(RoleError::HostProtected));
        assert_eq!(leave_guard(&valid, &hub), Err(RoleError::HostProtected));
    }
}
