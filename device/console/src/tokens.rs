//! Permanent API tokens: the console-issued credential an AI client keeps in a fixed MCP
//! configuration.
//!
//! A token is `srm_` plus 32 bytes of OS randomness, in lowercase hex. It is shown **once**, in the
//! create or rotate response, and only its SHA-256 is persisted, so the file (or a copy of it) never
//! holds a usable credential. A client presents the token as its bearer at the door its kind opens:
//! `/mcp/:id` for a device token, `/mcp/all` for a fleet token. The console finds the record by
//! hash, refuses a token at the other door, and signs a sixty-second grant with the token's tools
//! and destructive consent. The device protocol and its offline verification are unchanged, because
//! the device only ever sees a grant.
//!
//! A token is a bearer whose lifetime the operator chooses at creation: absent by default, in
//! which case revocation is the only withdrawal and it removes the record. A token given a lifetime
//! stops authenticating calls at that instant, as a revoked one does. Rotation is the other way
//! out: one atomic replacement whose new id and secret keep the old scope and lifetime policy, so
//! the previous bearer stops working at the same instant the next one starts.
//! The scope is fixed at creation — one device or an explicit list of devices, a non-empty set of
//! registry tools, and the operator's destructive consent — so a token can never name a tool or a
//! device the operator did not.
//!
//! The record also keeps when it last authenticated a call. The in-memory fact moves on every
//! successful exchange, the file at most once a minute ([`LAST_USED_SAVE_MS`]), so a reload may lag
//! by under a minute. The operator's list shows it: revoking an unused token is an informed act.
//!
//! The file is `<data>/tokens.json`, written whole through a temporary file and a rename, mode 0600,
//! like the device registry. A file this build cannot trust is quarantined and the console starts
//! with no tokens: the file is a lookup table for a credential the operator can mint again, and a
//! damaged one must deny API clients, not take the control plane down.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::auth::{constant_time_eq, random_32};
use crate::config::{self, StartupError};
use crate::hex;
use crate::store;
use crate::workspace::{Role, Workspace, WorkspaceId, WS_TOKEN_DENIED};

/// At most this many tokens may exist at once.
pub(crate) const MAX_TOKENS: usize = 64;

/// The longest a token's name may be, in characters, after trimming.
pub(crate) const MAX_NAME_CHARS: usize = 80;

/// The shortest lifetime a token may be given at creation, in seconds: one hour.
///
/// A shorter window is a unit error (`ms` sent as seconds), not a credential, so it is refused
/// rather than minted with a surprise expiry.
pub(crate) const MIN_TOKEN_EXPIRY_S: u64 = 3_600;

/// The longest lifetime a token may be given at creation, in seconds: 365 days.
pub(crate) const MAX_TOKEN_EXPIRY_S: u64 = 31_536_000;

/// The prefix every token carries, so a bearer is recognized without a second field.
pub(crate) const TOKEN_PREFIX: &str = "srm_";

/// How many hex characters follow the prefix: 32 bytes.
pub(crate) const TOKEN_HEX_CHARS: usize = 64;

/// The full length of a token: the prefix plus its 32 bytes.
pub(crate) const TOKEN_LEN: usize = TOKEN_PREFIX.len() + TOKEN_HEX_CHARS;

/// Which MCP door a token opens.
///
/// A device token is the bearer at `/mcp/<device_id>`; a fleet token (the aggregate) is the bearer
/// at `/mcp/all`. The record's scope already proves which it is — a fleet token names its devices in
/// `device_ids`, a device token names one in `device_id` — but the page and the 401 must not have to
/// re-derive the door from that shape, so the kind is written down and carried in the metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenKind {
    /// One machine, at `/mcp/<device_id>`.
    Device,
    /// A recorded list of machines, at `/mcp/all`.
    Fleet,
}

/// How often a token's last use is allowed to rewrite the file.
///
/// Every successful exchange updates the in-memory fact; the file is written only when the value it
/// already holds is older than this, so a busy client does not rewrite the credential file once per
/// request. A reload can therefore lag by under a minute, which is the documented behaviour.
pub(crate) const LAST_USED_SAVE_MS: u64 = 60_000;

/// The store's file name under the data directory.
const TOKENS_FILE: &str = "tokens.json";

/// One token as it is stored: the public facts plus the hash of the secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    /// The record's id, from the OS CSPRNG. Revocation names it; it is not a credential.
    pub id: String,
    /// The operator's label for the token.
    pub name: String,
    /// The endpoint this token opens. A file written before the field existed has no value; the
    /// loader fills it from the scope shape, which is the only fact that can prove it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<TokenKind>,
    /// The one device the token may reach; empty on an aggregate token.
    pub device_id: String,
    /// The devices an aggregate token may reach; absent on a device token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_ids: Option<Vec<String>>,
    /// The registry tools the minted grant may name.
    pub tools: Vec<String>,
    /// The operator's signed consent to destructive tools under this token.
    pub allow_destructive: bool,
    /// When the token was created, in Unix milliseconds.
    pub created_at_ms: u64,
    /// When the token stops being a credential, in Unix milliseconds; absent means it never does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// When the token last authenticated an MCP call, in Unix milliseconds; absent until it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used_ms: Option<u64>,
    /// The value in the file right now: the memory fact may be newer while the save window is open.
    /// It is not a second fact to serialize — the file's own `last_used_ms` is what this mirrors.
    #[serde(skip)]
    saved_last_used_ms: Option<u64>,
    /// The workspace this bearer belongs to. The typed view is rebuilt for the caller by every
    /// `*_for` read; the authoritative on-disk fact is `owner_hex`, which is what authorization
    /// compares. Missing from the JSON shape: a workspace id is never served to a caller.
    #[serde(skip, default = "WorkspaceId::mint")]
    pub(crate) owner: WorkspaceId,
    /// The owner persisted as canonical lowercase hex. An ownerless file from before this change
    /// adopts the local workspace once at load; an uppercase hand-edit is canonicalized then too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner_hex: Option<String>,
    /// SHA-256 of the token, 64 lowercase hex. The plaintext is never stored.
    pub hash: String,
    /// The workspace grant epoch this token was minted under.
    ///
    /// Absent on a row written before the field existed: that is a legacy token, admitted as
    /// before (the rolling-upgrade read), never read as stale. A row that carries an epoch is
    /// refused once the workspace has moved past it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_epoch: Option<u64>,
    /// The role this bearer acts under. Absent on a row written before roles existed: it keeps
    /// today's behavior (admitted as before), never read as a downgrade or a refusal. A row that
    /// carries a role is held to it - a member token may not call a service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) role: Option<Role>,
}

impl Token {
    /// The door this record opens.
    ///
    /// A loaded record has been normalized by [`index`], so the fallback is only for a record this
    /// build did not load. It still reads the scope shape, never a guess: a list of devices is the
    /// fleet door, the single device is the machine door.
    pub(crate) fn kind(&self) -> TokenKind {
        self.kind.unwrap_or(if self.device_ids.is_some() {
            TokenKind::Fleet
        } else {
            TokenKind::Device
        })
    }

    /// The public facts, without the hash: what a list may carry.
    fn meta(&self) -> TokenMeta {
        TokenMeta {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind(),
            device_id: self.device_id.clone(),
            device_ids: self.device_ids.clone(),
            tools: self.tools.clone(),
            allow_destructive: self.allow_destructive,
            role: self.role,
            created_at_ms: self.created_at_ms,
            expires_at_ms: self.expires_at_ms,
            last_used_ms: self.last_used_ms,
            owner: self.owner,
        }
    }
}

/// One token as the operator's list sees it: never the hash, never the secret.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TokenMeta {
    pub id: String,
    pub name: String,
    /// The door this token opens: `/mcp/all` for a fleet token, `/mcp/<device_id>` for a device.
    pub kind: TokenKind,
    pub device_id: String,
    /// The devices an aggregate token may reach; absent on a device token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_ids: Option<Vec<String>>,
    pub tools: Vec<String>,
    pub allow_destructive: bool,
    /// The role claim of the record this mints. `None` is the legacy shape a test or an old
    /// caller produces: the record carries no claim and is admitted exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) role: Option<Role>,
    pub created_at_ms: u64,
    /// When the token stops being a credential, in Unix milliseconds; absent means it never does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// When the token last authenticated an MCP call, in Unix milliseconds; absent until it does.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_ms: Option<u64>,
    /// The workspace that owns this row. Never serialized: the list carries no workspace id.
    #[serde(skip)]
    pub(crate) owner: WorkspaceId,
}

/// What one token may reach: one device, or an explicit list of devices.
pub(crate) enum TokenScope {
    Device(String),
    Devices(Vec<String>),
}

/// A request to mint one token, after the operator has filled a form.
pub(crate) struct Draft {
    pub(crate) name: String,
    pub(crate) scope: TokenScope,
    pub(crate) tools: Vec<String>,
    /// Tools outside the static registry that the requested device advertised in its live
    /// `tools/list`. The caller fills this from the device; empty means the static registry is the
    /// whole scope. An aggregate token keeps it empty: plugin tools are per-device in v1.
    pub(crate) advertised_tools: BTreeSet<String>,
    pub(crate) allow_destructive: bool,
    /// The requested lifetime in seconds; absent means the token never expires.
    pub(crate) expires_in_s: Option<u64>,
    /// The workspace's grant epoch at mint time. `None` is the legacy shape a test or an old
    /// caller produces: the record then carries no epoch and is admitted as before.
    pub(crate) grant_epoch: Option<u64>,
    /// The role claim of the record this mints. `None` is the legacy shape a test or an old
    /// caller produces: the record carries no claim and is admitted exactly as before.
    pub(crate) role: Option<Role>,
}

/// The facts a token's identity shares with its replacement: everything except the secret, id,
/// timestamps and lifetime. A rotation copies these from the old record; a creation fills them from
/// the operator's form.
struct Scope {
    name: String,
    device_id: String,
    device_ids: Option<Vec<String>>,
    tools: Vec<String>,
    allow_destructive: bool,
    grant_epoch: Option<u64>,
    role: Option<Role>,
}

/// Build one new record for `scope`: a fresh id and `srm_` secret, the given expiry and creation
/// time, no last use. The plaintext is returned once and never stored. The owner comes from the
/// caller's principal, never from the request that asked for the token.
fn issue(
    scope: Scope,
    expires_at_ms: Option<u64>,
    now_ms: u64,
    owner: &WorkspaceId,
) -> (Token, String) {
    let plaintext = format!("{TOKEN_PREFIX}{}", hex::encode(&random_32()));
    let kind = if scope.device_ids.is_some() {
        TokenKind::Fleet
    } else {
        TokenKind::Device
    };
    let token = Token {
        id: hex::encode(&random_32()),
        name: scope.name,
        kind: Some(kind),
        device_id: scope.device_id,
        device_ids: scope.device_ids,
        tools: scope.tools,
        allow_destructive: scope.allow_destructive,
        role: scope.role,
        created_at_ms: now_ms,
        expires_at_ms,
        last_used_ms: None,
        saved_last_used_ms: None,
        owner: *owner,
        owner_hex: Some(owner.as_hex()),
        hash: hash_token(&plaintext),
        grant_epoch: scope.grant_epoch,
    };
    (token, plaintext)
}

/// Why a token could not be minted, or a revocation could not be written.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TokenError {
    /// The name is empty after trimming.
    NameEmpty,
    /// The name is longer than [`MAX_NAME_CHARS`] after trimming.
    NameTooLong,
    /// No tools were named; a token that permits nothing is a mistake, not a token.
    EmptyTools,
    /// At least one tool is not in the device's capability registry.
    UnknownTool,
    /// The token names a device this console does not have.
    UnknownDevice,
    /// The named token belongs to another workspace. Only the wire code is carried; no id, hash,
    /// device or other content of the foreign row reaches the refusal.
    WorkspaceDenied(&'static str),
    /// An aggregate token named no devices.
    EmptyDevices,
    /// An aggregate token named the same device twice.
    DuplicateDevice,
    /// [`MAX_TOKENS`] tokens already exist.
    TooManyTokens,
    /// The requested lifetime is shorter than [`MIN_TOKEN_EXPIRY_S`].
    ExpiryTooShort,
    /// The requested lifetime is longer than [`MAX_TOKEN_EXPIRY_S`].
    ExpiryTooLong,
    /// The file could not be written; memory still serves the previous list.
    Storage,
}

/// The in-memory token registry and the file it is persisted to.
pub(crate) struct Tokens {
    path: PathBuf,
    tokens: BTreeMap<String, Token>,
    /// The local workspace resolved at load. The old signatures are wrappers onto this id; callers
    /// with a different principal use the `*_for` methods instead.
    #[allow(dead_code)] // legacy local-workspace wrappers
    local: WorkspaceId,
}

impl Tokens {
    /// Load `<data>/tokens.json`, creating the data directory if it is absent.
    pub(crate) fn load(data: &Path) -> Result<Tokens, StartupError> {
        store::create_data_dir(data).map_err(|source| StartupError::DataDirectory {
            path: data.to_path_buf(),
            source,
        })?;

        // Resolve the id at load, never cache one across loads: a damaged workspace file is
        // quarantined and reminted, and an ownerless token file adopts the id that is live now.
        let local = Workspace::local(data)?.id;
        let path = data.join(TOKENS_FILE);
        config::check_private_file("API tokens", &path)?;
        // A token file never uses the registry's backup path: a backup is the previous complete
        // list, so the save after a revocation would keep the withdrawn hash alive on disk, and a
        // lost `tokens.json` would then resurrect the token. Remove one left by an older build.
        let _ = std::fs::remove_file(store::backup_path(&path));
        let list: Vec<Token> = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(list) => list,
                Err(reason) => {
                    quarantine_and_start_empty(&path, &format!("not a tokens file: {reason}"));
                    Vec::new()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                quarantine_and_start_empty(&path, &error.to_string());
                Vec::new()
            }
        };

        let (tokens, dropped, adopted) = match index(list, &local) {
            Ok(indexed) => indexed,
            Err(reason) => {
                quarantine_and_start_empty(&path, &reason);
                (BTreeMap::new(), 0, false)
            }
        };
        if dropped > 0 {
            // A tool leaving the registry does not make the file untrustworthy: the records that
            // name it are dropped and the operator's fixed configs keep working where they can.
            eprintln!(
                "summrise-console: {}: {dropped} API token record(s) named tools outside this \
                 build's registry and were ignored",
                path.display()
            );
        }
        if adopted {
            // One atomic, private, backup-free rewrite. An ownerless copy must not survive to be
            // re-adopted into a different id after a workspace quarantine and re-mint.
            let list: Vec<&Token> = tokens.values().collect();
            store::write_json_atomic_without_backup(&path, &list).map_err(|source| {
                StartupError::Registry {
                    path: path.clone(),
                    reason: format!("cannot write token owners: {source}"),
                }
            })?;
        }

        Ok(Tokens {
            path,
            tokens,
            local,
        })
    }

    /// Every token's public facts, newest first, for the local workspace. Never the hash and never
    /// the secret.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn list(&self) -> Vec<TokenMeta> {
        self.list_for(&self.local)
    }

    /// Every token owned by `workspace`, newest first. A foreign row is absent, not shown with a
    /// redacted body: the owner hex is the one fact every read and mutation compares.
    pub(crate) fn list_for(&self, workspace: &WorkspaceId) -> Vec<TokenMeta> {
        let mut list: Vec<TokenMeta> = self
            .tokens
            .values()
            .filter(|token| owned_by(token, workspace))
            .map(|token| {
                let mut meta = token.meta();
                // The typed view follows the caller, not the placeholder filled at load.
                meta.owner = *workspace;
                meta
            })
            .collect();
        // Newest first; equal timestamps order by id so a list is stable rather than file order.
        list.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| a.id.cmp(&b.id))
        });
        list
    }

    /// Mint one token and return its public facts with the plaintext, which is the only time it is
    /// ever visible.
    ///
    /// `known_devices` is the registry's answer about every id in the draft's scope; this store does
    /// not keep a second copy of the device list, so the caller passes the fact in.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn create(
        &mut self,
        draft: Draft,
        known_devices: impl Fn(&str) -> bool,
        now_ms: u64,
    ) -> Result<(TokenMeta, String), TokenError> {
        let workspace = self.local;
        self.create_for(draft, known_devices, now_ms, &workspace)
    }

    /// Mint one token for `workspace`. The owner is the caller's principal, never a field from the
    /// request body, so a client cannot ask to be issued a bearer for another workspace.
    pub(crate) fn create_for(
        &mut self,
        draft: Draft,
        known_devices: impl Fn(&str) -> bool,
        now_ms: u64,
        workspace: &WorkspaceId,
    ) -> Result<(TokenMeta, String), TokenError> {
        let name = draft.name.trim();
        if name.is_empty() {
            return Err(TokenError::NameEmpty);
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(TokenError::NameTooLong);
        }
        if draft.tools.is_empty() {
            return Err(TokenError::EmptyTools);
        }
        if draft.tools.iter().any(|tool| {
            summrise_core::registry::tool(tool).is_none() && !draft.advertised_tools.contains(tool)
        }) {
            return Err(TokenError::UnknownTool);
        }
        let (device_id, device_ids) = match draft.scope {
            TokenScope::Device(id) => {
                if !known_devices(&id) {
                    return Err(TokenError::UnknownDevice);
                }
                (id, None)
            }
            TokenScope::Devices(ids) => {
                if ids.is_empty() {
                    return Err(TokenError::EmptyDevices);
                }
                let mut seen = BTreeSet::new();
                for id in &ids {
                    if !seen.insert(id.clone()) {
                        return Err(TokenError::DuplicateDevice);
                    }
                    if !known_devices(id) {
                        return Err(TokenError::UnknownDevice);
                    }
                }
                (String::new(), Some(ids))
            }
        };
        // The cap belongs to the workspace, not to the file: a full local namespace does not stop
        // another workspace from minting its own first token.
        if self
            .tokens
            .values()
            .filter(|token| owned_by(token, workspace))
            .count()
            >= MAX_TOKENS
        {
            return Err(TokenError::TooManyTokens);
        }
        if let Some(seconds) = draft.expires_in_s {
            if seconds < MIN_TOKEN_EXPIRY_S {
                return Err(TokenError::ExpiryTooShort);
            }
            if seconds > MAX_TOKEN_EXPIRY_S {
                return Err(TokenError::ExpiryTooLong);
            }
        }
        // An absent lifetime stays absent: permanence is the default, not a sentinel value.
        let expires_at_ms = draft
            .expires_in_s
            .map(|seconds| now_ms.saturating_add(seconds.saturating_mul(1_000)));

        let scope = Scope {
            name: name.to_owned(),
            device_id,
            device_ids,
            tools: draft.tools,
            allow_destructive: draft.allow_destructive,
            grant_epoch: draft.grant_epoch,
            role: draft.role,
        };
        let (token, plaintext) = issue(scope, expires_at_ms, now_ms, workspace);
        let meta = token.meta();

        let mut next = self.tokens.clone();
        next.insert(token.id.clone(), token);
        self.save_and_adopt(next)?;

        Ok((meta, plaintext))
    }

    /// Replace one token's identity in one save, keeping its scope and lifetime policy.
    ///
    /// The next map is built first — the old record removed, the replacement inserted with the old
    /// name, device, tools and destructive consent, a new id, secret and creation time, and a new
    /// expiry of the same duration as the old one (or none, if the old was permanent) — then
    /// written once. Memory adopts it only after the write succeeds, so a failed save is [`Storage`]
    /// with the old token still valid in memory and in the file: there is no moment with both
    /// secrets or neither.
    ///
    /// The count does not change, so [`MAX_TOKENS`] is not checked: a rotation at the cap is the
    /// operator replacing a token, not minting an extra one.
    ///
    /// [`Storage`]: TokenError::Storage
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn rotate(
        &mut self,
        id: &str,
        now_ms: u64,
    ) -> Result<Option<(TokenMeta, String)>, TokenError> {
        let workspace = self.local;
        self.rotate_for(id, now_ms, &workspace)
    }

    /// Replace one of `workspace`'s tokens. A foreign id is refused before any clone or save, so
    /// the other workspace's secret stays valid and its file is not rewritten.
    pub(crate) fn rotate_for(
        &mut self,
        id: &str,
        now_ms: u64,
        workspace: &WorkspaceId,
    ) -> Result<Option<(TokenMeta, String)>, TokenError> {
        let Some(old) = self.tokens.get(id) else {
            return Ok(None);
        };
        if !owned_by(old, workspace) {
            return Err(TokenError::WorkspaceDenied(WS_TOKEN_DENIED));
        }

        // The old record's lifetime is the policy — expiry minus creation — so the replacement gets
        // a fresh period of the same length, never the old absolute date.
        let lifetime = old
            .expires_at_ms
            .map(|expires_at_ms| expires_at_ms.saturating_sub(old.created_at_ms));

        let scope = Scope {
            name: old.name.clone(),
            device_id: old.device_id.clone(),
            device_ids: old.device_ids.clone(),
            tools: old.tools.clone(),
            allow_destructive: old.allow_destructive,
            // A rotation replaces the secret, not the authority: a stale record stays stale until
            // the operator mints a new token at the current epoch.
            grant_epoch: old.grant_epoch,
            // A rotation replaces the secret, not the authority: the role claim travels with
            // the scope, exactly as the tools and destructive consent do.
            role: old.role,
        };
        let expires_at_ms = lifetime.map(|duration| now_ms.saturating_add(duration));
        let (token, plaintext) = issue(scope, expires_at_ms, now_ms, workspace);
        let meta = token.meta();

        let mut next = self.tokens.clone();
        next.remove(id);
        next.insert(token.id.clone(), token);
        self.save_and_adopt(next)?;

        Ok(Some((meta, plaintext)))
    }

    /// Remove a token, returning the record so the audit can name its device.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn revoke(&mut self, id: &str) -> Result<Option<Token>, TokenError> {
        let workspace = self.local;
        self.revoke_for_owner(id, &workspace)
    }

    /// Remove one of `workspace`'s tokens. A foreign id returns the denial code alone: no record,
    /// no hash and no device is named, and nothing is written.
    pub(crate) fn revoke_for_owner(
        &mut self,
        id: &str,
        workspace: &WorkspaceId,
    ) -> Result<Option<Token>, TokenError> {
        let Some(record) = self.tokens.get(id) else {
            return Ok(None);
        };
        if !owned_by(record, workspace) {
            return Err(TokenError::WorkspaceDenied(WS_TOKEN_DENIED));
        }
        let mut next = self.tokens.clone();
        let mut removed = next.remove(id);
        if let Some(token) = &mut removed {
            token.owner = *workspace;
        }
        self.save_and_adopt(next)?;
        Ok(removed)
    }

    /// Remove every token scoped to `device_id`, returning the records. Device removal calls this so
    /// a retired machine's tokens do not outlive it and consume the cap with no page to revoke them.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn revoke_for_device(&mut self, device_id: &str) -> Result<Vec<Token>, TokenError> {
        let workspace = self.local;
        self.revoke_for_device_for(device_id, &workspace)
    }

    /// Retire `workspace`'s tokens that could reach `device_id`. Device removal is the caller's
    /// owning workspace's act; another workspace's token naming the same id is not its to revoke.
    pub(crate) fn revoke_for_device_for(
        &mut self,
        device_id: &str,
        workspace: &WorkspaceId,
    ) -> Result<Vec<Token>, TokenError> {
        let removed: Vec<Token> = self
            .tokens
            .values()
            .filter(|token| owned_by(token, workspace))
            // An aggregate token names its devices in `device_ids`; one that lists the retired
            // device must not survive it, or re-registering the same id (same key, new code) would
            // make an old bearer reach it again — and its page only lists `device_id` tokens, so
            // nobody would see it to revoke.
            .filter(|token| {
                token.device_id == device_id
                    || token
                        .device_ids
                        .as_ref()
                        .is_some_and(|ids| ids.iter().any(|id| id == device_id))
            })
            .cloned()
            .map(|mut token| {
                token.owner = *workspace;
                token
            })
            .collect();
        if removed.is_empty() {
            return Ok(removed);
        }
        let mut next = self.tokens.clone();
        for token in &removed {
            next.remove(&token.id);
        }
        self.save_and_adopt(next)?;
        Ok(removed)
    }

    /// The token whose hash is `hash`, if any, for the local workspace.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn find_by_hash(&self, hash: &str) -> Option<Token> {
        self.find_by_hash_for(hash, &self.local)
    }

    /// The token whose hash is `hash` among `workspace`'s tokens. A valid bearer minted by another
    /// workspace is not a credential here: the answer is none, with no content from that row.
    pub(crate) fn find_by_hash_for(&self, hash: &str, workspace: &WorkspaceId) -> Option<Token> {
        // The comparison walks the whole hash, as every credential comparison in this service does.
        let mut found = self
            .tokens
            .values()
            .find(|token| owned_by(token, workspace) && same_hash(token, hash))
            .cloned()?;
        found.owner = *workspace;
        Some(found)
    }

    /// Record that the token whose hash is `hash` authenticated a call at `now_ms`.
    ///
    /// Every use moves the in-memory fact; the file is written only when the value it holds is absent
    /// or at least [`LAST_USED_SAVE_MS`] old. A failed write is not a failed call: the memory fact
    /// stays, the previous persisted value is kept, and the next due use tries again. Returns whether
    /// a record matched at all.
    #[allow(dead_code)] // legacy local-workspace wrapper
    pub(crate) fn mark_used(&mut self, hash: &str, now_ms: u64) -> bool {
        let workspace = self.local;
        self.mark_used_for(hash, now_ms, &workspace)
    }

    /// Record a use only when `hash` belongs to `workspace`. A foreign bearer changes no record and
    /// writes no file, so another workspace cannot move the operator's last-use fact either.
    pub(crate) fn mark_used_for(
        &mut self,
        hash: &str,
        now_ms: u64,
        workspace: &WorkspaceId,
    ) -> bool {
        let Some(token) = self
            .tokens
            .values_mut()
            .find(|token| owned_by(token, workspace) && same_hash(token, hash))
        else {
            return false;
        };
        let previous = token.saved_last_used_ms;
        token.last_used_ms = Some(now_ms);
        let due =
            previous.is_none_or(|previous| now_ms.saturating_sub(previous) >= LAST_USED_SAVE_MS);
        if !due {
            return true;
        }

        // The write is the whole list, as every mutation of this store is. On success the file holds
        // exactly the current memory values, so those are the values now persisted.
        let next = self.tokens.clone();
        if self.save(&next).is_ok() {
            self.tokens = next;
            for token in self.tokens.values_mut() {
                token.saved_last_used_ms = token.last_used_ms;
            }
        }
        true
    }

    /// Write `next` and adopt it only after the write succeeded: a failed save leaves memory and
    /// file on the previous map, so a mutation is all-or-nothing.
    fn save_and_adopt(&mut self, next: BTreeMap<String, Token>) -> Result<(), TokenError> {
        self.save(&next).map_err(|_| TokenError::Storage)?;
        self.tokens = next;
        Ok(())
    }

    /// Replace the file with `tokens`, atomically.
    fn save(&self, tokens: &BTreeMap<String, Token>) -> std::io::Result<()> {
        let list: Vec<&Token> = tokens.values().collect();
        store::write_json_atomic_without_backup(&self.path, &list)
    }
}

/// The records as a map by id, how many were dropped for naming unknown tools, whether an owner was
/// filled in or canonicalized and needs one rewrite, or why the file cannot be trusted.
///
/// The checks are the file's own invariants: an id and hash the console could have written, a kind
/// that agrees with the scope shape, a device and tools this build knows, and no duplicate id or
/// hash (two records with one hash would make revocation name an arbitrary one of them). A tool that
/// left the registry is not a corrupt file: that record cannot be used, so it is dropped, not the
/// whole list.
fn index(
    list: Vec<Token>,
    local: &WorkspaceId,
) -> Result<(BTreeMap<String, Token>, usize, bool), String> {
    let mut tokens = BTreeMap::new();
    let mut hashes = BTreeSet::new();
    let mut dropped = 0;
    let mut adopted = false;
    let mut per_owner: BTreeMap<String, usize> = BTreeMap::new();
    let local_hex = local.as_hex();
    for mut token in list {
        // An ownerless row is adopted into the workspace resolved for THIS load; a written owner is
        // canonicalized so an uppercase hand-edit cannot vanish from every lowercase lookup. A row
        // that already has a valid owner is never reclassified. The typed view is a placeholder
        // until a caller names its workspace: every `*_for` read re-types it, and authorization
        // compares owner_hex, never this cached value.
        let (owner_hex, changed) = match token.owner_hex.take() {
            None => (local_hex.clone(), true),
            Some(hex) => {
                let canonical = hex.to_ascii_lowercase();
                if !is_lower_hex_32(&canonical) {
                    return Err("an entry has an invalid owner workspace".to_owned());
                }
                (canonical.clone(), canonical != hex)
            }
        };
        token.owner_hex = Some(owner_hex);
        adopted |= changed;
        token.owner = *local;
        if !is_lower_hex_64(&token.id) {
            return Err("an entry's id is not 32 bytes of lowercase hex".to_owned());
        }
        if !is_lower_hex_64(&token.hash) {
            return Err("an entry's hash is not 32 bytes of lowercase hex".to_owned());
        }
        match &token.device_ids {
            Some(ids) => {
                let mut seen = BTreeSet::new();
                let unique = ids.iter().all(|id| seen.insert(id.clone()));
                if !token.device_id.is_empty()
                    || ids.is_empty()
                    || !unique
                    || ids.iter().any(|id| !is_lower_hex_64(id))
                {
                    return Err(
                        "an aggregate entry must carry a non-empty, unique list of device ids and an empty device_id"
                            .to_owned(),
                    );
                }
            }
            None => {
                if !is_lower_hex_64(&token.device_id) {
                    return Err(
                        "an entry names a device id that is not 32 bytes of lowercase hex"
                            .to_owned(),
                    );
                }
            }
        }
        // The scope shape is the fact that proves the door: a list of devices is the fleet token,
        // the single device is the machine token. A record written before the field existed gets
        // that inference, never a guess; a record whose written kind contradicts it is not served
        // at either door, because serving it at the derived one would make the file's own label lie.
        let inferred = if token.device_ids.is_some() {
            TokenKind::Fleet
        } else {
            TokenKind::Device
        };
        match token.kind {
            Some(kind) if kind != inferred => {
                return Err("an entry's kind does not match its device scope".to_owned());
            }
            Some(_) => {}
            None => token.kind = Some(inferred),
        }
        if token.name.trim().is_empty() || token.name.chars().count() > MAX_NAME_CHARS {
            return Err("an entry has an empty or overlong name".to_owned());
        }
        // The registry is not the universe at load. A plugin tool belongs to a device and is not in
        // this build's registry, so requiring a registry entry here would make a token that names
        // one disappear on the next console start. Only the wire shape is a file invariant; a tool
        // the device no longer advertises is refused by the device, not by a silent deletion.
        if token.tools.is_empty() || token.tools.iter().any(|tool| !is_tool_name(tool)) {
            dropped += 1;
            continue;
        }
        if !hashes.insert(token.hash.clone()) {
            return Err("the same hash appears twice".to_owned());
        }
        // The loaded value is what the file holds; memory starts out agreeing with it.
        token.saved_last_used_ms = token.last_used_ms;
        // The cap is per workspace: one file may hold a full local namespace and another
        // workspace's records without either workspace exceeding its own limit.
        *per_owner
            .entry(
                token
                    .owner_hex
                    .clone()
                    .expect("the owner was filled in above"),
            )
            .or_insert(0) += 1;
        if tokens.insert(token.id.clone(), token).is_some() {
            return Err("the same id appears twice".to_owned());
        }
    }
    if per_owner.values().any(|count| *count > MAX_TOKENS) {
        return Err("a workspace holds more tokens than this console can mint".to_owned());
    }
    Ok((tokens, dropped, adopted))
}

/// Quarantine `path` and say so once; the console then starts with no API tokens.
fn quarantine_and_start_empty(path: &Path, reason: &str) {
    let quarantined = store::quarantine(path);
    eprintln!(
        "summrise-console: {} is unusable ({reason}); quarantined to {} and starting with no API \
         tokens",
        path.display(),
        quarantined
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "nothing".to_owned())
    );
}

/// Whether this record's hash is `hash`, compared over the whole hash in constant time.
fn same_hash(token: &Token, hash: &str) -> bool {
    constant_time_eq(token.hash.as_bytes(), hash.as_bytes())
}

/// Whether a row belongs to `workspace`. The canonical hex written on disk is the authority; the
/// typed `owner` on a loaded record is only a caller-facing view and is re-typed on every read.
fn owned_by(token: &Token, workspace: &WorkspaceId) -> bool {
    let hex = workspace.as_hex();
    token.owner_hex.as_deref() == Some(hex.as_str())
}

/// Whether `value` has the shape of an MCP tool name: `[A-Za-z0-9_.-]{1,64}` (spec §8.2).
///
/// The file's tool names are checked for this shape, never against the registry: a plugin tool is
/// not in this build's registry, and a record that names one is valid.
fn is_tool_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// Whether `value` is exactly 64 lowercase hex characters: the only shape this build writes.
fn is_lower_hex_64(value: &str) -> bool {
    value.len() == TOKEN_HEX_CHARS
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `value` is exactly 32 lowercase hex characters: a sixteen-byte workspace id.
fn is_lower_hex_32(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The lookup key for a presented token: SHA-256 of the whole string, prefix included.
pub(crate) fn hash_token(token: &str) -> String {
    crate::hash::sha256_hex(token.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(tag: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("summrise-tokens-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        path
    }

    fn device_id() -> String {
        "ab".repeat(32)
    }

    fn other_device() -> String {
        "cd".repeat(32)
    }

    fn draft(name: &str, device_id: &str, tools: &[&str]) -> Draft {
        Draft {
            name: name.to_owned(),
            scope: TokenScope::Device(device_id.to_owned()),
            tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
            advertised_tools: BTreeSet::new(),
            allow_destructive: false,
            expires_in_s: None,
            grant_epoch: None,
            role: None,
        }
    }

    fn is_token(text: &str) -> bool {
        let Some(body) = text.strip_prefix(TOKEN_PREFIX) else {
            return false;
        };
        body.len() == TOKEN_HEX_CHARS
            && body
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }

    /// The secret is shown once and stored as its hash: the file is not a credential, and the list
    /// carries neither the hash nor the secret.
    #[test]
    fn a_minted_token_is_srm_plus_sixty_four_hex_and_only_its_hash_reaches_the_file() {
        let data = tempdir("mint");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");

        let (meta, plaintext) = tokens
            .create(
                draft(
                    "  laptop-dsh  ",
                    &device_id(),
                    &["files.read", "memory.search"],
                ),
                |_| true,
                1_000,
            )
            .expect("a valid token");

        assert!(
            is_token(&plaintext),
            "the token is 'srm_' plus 64 lowercase hex, got {plaintext}"
        );
        assert_eq!(plaintext.len(), TOKEN_LEN);
        assert_eq!(meta.name, "laptop-dsh", "the name is stored trimmed");
        assert_eq!(meta.device_id, device_id());
        assert_eq!(
            meta.tools,
            vec!["files.read".to_owned(), "memory.search".to_owned()]
        );
        assert!(!meta.allow_destructive);
        assert_eq!(meta.created_at_ms, 1_000);

        let hash = hash_token(&plaintext);
        let stored = tokens
            .find_by_hash(&hash)
            .expect("the hash finds the token");
        assert_eq!(stored.id, meta.id);
        assert_eq!(stored.hash, hash);
        assert_eq!(stored.tools, meta.tools);

        let text = std::fs::read_to_string(data.join(TOKENS_FILE)).expect("the file is readable");
        assert!(text.contains(&hash), "the file keeps the hash");
        assert!(
            !text.contains(&plaintext),
            "the file must never hold the token"
        );

        let listed = tokens.list();
        assert_eq!(listed, vec![meta.clone()]);
        let json = serde_json::to_value(&listed[0]).expect("a meta serializes");
        assert!(
            json.get("hash").is_none(),
            "the list carries no hash: {json}"
        );
        assert!(
            json.get("token").is_none(),
            "the list carries no secret: {json}"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert_eq!(
            reloaded.find_by_hash(&hash).map(|token| token.id),
            Some(meta.id),
            "a restart still finds the token"
        );
        assert!(
            tokens.find_by_hash(&"00".repeat(32)).is_none(),
            "another hash finds nothing"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(data.join(TOKENS_FILE))
                .expect("the file exists")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the token file is private");
        }
        std::fs::remove_dir_all(&data).ok();
    }

    /// Revocation is a fact on disk: a restart must not admit a token the operator withdrew.
    #[test]
    fn revoking_a_token_removes_it_from_memory_and_from_the_file() {
        let data = tempdir("revoke");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, plaintext) = tokens
            .create(draft("ci", &device_id(), &["files.read"]), |_| true, 1_000)
            .expect("a valid token");
        let hash = hash_token(&plaintext);

        assert!(
            tokens
                .revoke(&meta.id)
                .expect("the write succeeds")
                .is_some(),
            "the token was there"
        );
        assert!(tokens.find_by_hash(&hash).is_none());
        assert!(tokens.list().is_empty());
        assert!(
            tokens
                .revoke(&meta.id)
                .expect("a second revocation is a no-op")
                .is_none(),
            "revoking a gone token reports that it was gone"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert!(reloaded.find_by_hash(&hash).is_none());
        std::fs::remove_dir_all(&data).ok();
    }

    /// Rotation keeps the scope and replaces the identity: a new id and secret, a fresh creation
    /// time and no last use, with the old hash gone from the one record left behind.
    #[test]
    fn rotating_a_token_keeps_its_scope_and_replaces_its_identity() {
        let data = tempdir("rotate");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let mut scope = draft("laptop-dsh", &device_id(), &["files.read", "memory.search"]);
        scope.allow_destructive = true;
        let (old_meta, old_plaintext) = tokens
            .create(scope, |_| true, 1_000)
            .expect("a valid token");
        assert!(
            tokens.mark_used(&hash_token(&old_plaintext), 1_500),
            "the old record has a use to lose"
        );

        let (meta, plaintext) = tokens
            .rotate(&old_meta.id, 2_000)
            .expect("the rotation writes")
            .expect("the id was there");

        assert!(
            is_token(&plaintext),
            "the replacement is 'srm_' plus 64 lowercase hex, got {plaintext}"
        );
        assert_ne!(plaintext, old_plaintext, "a rotation mints a new secret");
        assert_ne!(meta.id, old_meta.id, "a rotation mints a new id");
        assert_eq!(meta.name, old_meta.name, "the name is kept");
        assert_eq!(meta.device_id, old_meta.device_id, "the device is kept");
        assert_eq!(meta.tools, old_meta.tools, "the tools are kept");
        assert!(meta.allow_destructive, "the destructive consent is kept");
        assert_eq!(meta.created_at_ms, 2_000, "the new record is new");
        assert_eq!(
            meta.last_used_ms, None,
            "the new record has never been used"
        );

        let old_hash = hash_token(&old_plaintext);
        let new_hash = hash_token(&plaintext);
        assert!(
            tokens.find_by_hash(&old_hash).is_none(),
            "the old hash is gone from memory"
        );
        assert_eq!(
            tokens.find_by_hash(&new_hash).map(|token| token.id),
            Some(meta.id.clone()),
            "the new hash finds the replacement"
        );
        assert_eq!(tokens.list(), vec![meta.clone()], "one record, the new one");

        let text = std::fs::read_to_string(data.join(TOKENS_FILE)).expect("the file is readable");
        assert!(!text.contains(&old_hash), "the old hash is gone from disk");
        assert!(text.contains(&new_hash), "the new hash is on disk");
        assert!(
            !text.contains(&plaintext),
            "the file must never hold the token"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert!(
            reloaded.find_by_hash(&old_hash).is_none(),
            "a reload does not resurrect the old hash"
        );
        assert_eq!(
            reloaded.find_by_hash(&new_hash).map(|token| token.id),
            Some(meta.id.clone()),
            "a reload finds the replacement by its hash"
        );
        assert_eq!(
            reloaded.list(),
            vec![meta],
            "a reload holds exactly the new record"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// Rotation replaces a record rather than adding one, so it is allowed at the cap: the operator
    /// does not have to revoke a token to make room for its replacement.
    #[test]
    fn rotating_at_the_cap_keeps_the_count() {
        let data = tempdir("rotate-at-cap");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let mut ids = Vec::new();
        for index in 0..MAX_TOKENS {
            let (meta, _) = tokens
                .create(
                    draft(&format!("client-{index}"), &device_id(), &["files.read"]),
                    |_| true,
                    1_000 + index as u64,
                )
                .expect("a token under the cap");
            ids.push(meta.id);
        }

        let (rotated, _) = tokens
            .rotate(&ids[0], 2_000)
            .expect("a rotation at the cap writes")
            .expect("the id was there");

        assert_ne!(rotated.id, ids[0], "the record was replaced");
        assert_eq!(
            tokens.list().len(),
            MAX_TOKENS,
            "rotation replaces one record instead of adding one"
        );
        assert_eq!(
            Tokens::load(&data).expect("the store reloads").list().len(),
            MAX_TOKENS,
            "the file still holds exactly the cap"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// An unknown id is a plain `None`, and nothing is written: a rotation of something that is not
    /// there is not a way to rewrite the list.
    #[test]
    fn rotating_an_unknown_id_writes_nothing() {
        let data = tempdir("rotate-unknown");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, _) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        let before = std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable");
        let list_before = tokens.list();

        let rotated = tokens
            .rotate(&"ff".repeat(32), 2_000)
            .expect("an unknown id is not an error");

        assert!(rotated.is_none(), "there is no such token to replace");
        assert_eq!(tokens.list(), list_before, "the list is unchanged");
        assert_eq!(tokens.list()[0].id, meta.id, "the token is still there");
        assert_eq!(
            std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable"),
            before,
            "nothing was written"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A failed save is not a half rotation: `Storage` is returned, memory keeps the old record and
    /// the file is untouched, so the old secret is still the one that works.
    #[cfg(unix)]
    #[test]
    fn a_failed_rotation_write_leaves_the_old_token_valid() {
        use std::os::unix::fs::PermissionsExt;

        let data = tempdir("rotate-write-failure");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, plaintext) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        let hash = hash_token(&plaintext);
        let before = std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable");
        let list_before = tokens.list();

        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500))
            .expect("the directory is made read-only");
        let rotated = tokens.rotate(&meta.id, 2_000);
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))
            .expect("the directory is writable again");

        assert_eq!(rotated.err(), Some(TokenError::Storage));
        assert_eq!(
            tokens.find_by_hash(&hash).map(|token| token.id),
            Some(meta.id.clone()),
            "the old token still authenticates from memory"
        );
        assert_eq!(tokens.list(), list_before, "the list is unchanged");
        assert_eq!(
            std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable"),
            before,
            "the file still holds exactly the old record"
        );
        assert_eq!(
            Tokens::load(&data)
                .expect("the file still loads")
                .find_by_hash(&hash)
                .map(|token| token.id),
            Some(meta.id),
            "a reload still finds the old token"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A cap, not an unbounded credential list.
    #[test]
    fn the_registry_refuses_the_sixty_fifth_token() {
        let data = tempdir("cap");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        for index in 0..MAX_TOKENS {
            tokens
                .create(
                    draft(&format!("client-{index}"), &device_id(), &["files.read"]),
                    |_| true,
                    1_000 + index as u64,
                )
                .expect("a token under the cap");
        }

        let refused = tokens.create(
            draft("one-too-many", &device_id(), &["files.read"]),
            |_| true,
            2_000,
        );

        assert_eq!(refused.err(), Some(TokenError::TooManyTokens));
        assert_eq!(tokens.list().len(), MAX_TOKENS);
        assert_eq!(
            Tokens::load(&data).expect("the store reloads").list().len(),
            MAX_TOKENS,
            "the refusal was not written"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// Every refused create is typed, and none of them writes anything.
    #[test]
    fn names_tools_and_the_device_are_validated_without_writing() {
        let data = tempdir("validate");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");

        assert_eq!(
            tokens
                .create(draft("   ", &device_id(), &["files.read"]), |_| true, 0)
                .err(),
            Some(TokenError::NameEmpty)
        );
        let long = "n".repeat(MAX_NAME_CHARS + 1);
        assert_eq!(
            tokens
                .create(draft(&long, &device_id(), &["files.read"]), |_| true, 0)
                .err(),
            Some(TokenError::NameTooLong)
        );
        assert_eq!(
            tokens
                .create(draft("x", &device_id(), &[]), |_| true, 0)
                .err(),
            Some(TokenError::EmptyTools)
        );
        assert_eq!(
            tokens
                .create(draft("x", &device_id(), &["no.such.tool"]), |_| true, 0)
                .err(),
            Some(TokenError::UnknownTool)
        );
        assert_eq!(
            tokens
                .create(draft("x", &device_id(), &["files.read"]), |_| false, 0)
                .err(),
            Some(TokenError::UnknownDevice)
        );

        assert!(
            tokens.list().is_empty(),
            "a refused create leaves the store empty"
        );
        assert!(
            !data.join(TOKENS_FILE).exists(),
            "and writes no file at all"
        );

        let exact = "n".repeat(MAX_NAME_CHARS);
        tokens
            .create(draft(&exact, &device_id(), &["files.read"]), |_| true, 0)
            .expect("eighty characters is the limit");
        assert_eq!(
            tokens
                .create(draft("y", &other_device(), &["files.read"]), |_| true, 0)
                .ok()
                .map(|(meta, _)| meta.device_id),
            Some(other_device()),
            "a second known device is a different scope, not a refusal"
        );
        assert_eq!(tokens.list().len(), 2);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A plugin tool is a per-device fact the caller has already read from `tools/list`; the store
    /// accepts it only when that read put it in the draft. The record's stored shape is unchanged:
    /// the tools remain the same list of names, and a reload keeps them.
    #[test]
    fn a_token_may_scope_an_advertised_plugin_tool() {
        let data = tempdir("plugin-tool");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");

        let mut with_plugin = draft("hello", &device_id(), &["files.read", "hello.greet"]);
        with_plugin
            .advertised_tools
            .insert("hello.greet".to_owned());
        let (meta, secret) = tokens
            .create(with_plugin, |_| true, 1_000)
            .expect("the device advertised the plugin tool");
        assert_eq!(meta.tools, vec!["files.read", "hello.greet"]);
        assert!(is_token(&secret));

        // The shape on disk is the token file's existing one: a restart still serves the scope.
        let reloaded = Tokens::load(&data).expect("the file reloads");
        assert_eq!(reloaded.list().len(), 1);
        assert_eq!(reloaded.list()[0].tools, meta.tools);

        // A name nobody advertised is still refused; the live read is what makes it valid.
        assert_eq!(
            tokens
                .create(
                    draft("typo", &device_id(), &["hello.greet"]),
                    |_| true,
                    2_000
                )
                .err(),
            Some(TokenError::UnknownTool)
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A damaged file denies API clients but does not take the console down; the bytes are kept.
    #[test]
    fn a_damaged_tokens_file_starts_with_no_tokens_and_keeps_its_bytes() {
        let data = tempdir("corrupt");
        let path = data.join(TOKENS_FILE);
        std::fs::write(&path, b"{ not a tokens file").expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(tokens.list().is_empty());
        assert!(!path.exists(), "the damaged file is out of the way");
        assert!(
            data.join("tokens.json.bad").exists(),
            "the bytes are kept as evidence"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A record whose hash is not one the console could have written makes the whole file
    /// untrustworthy: a credential file with a broken hash is not partly served.
    #[test]
    fn a_record_with_a_bad_hash_quarantines_the_whole_file() {
        let data = tempdir("untrusted-hash");
        let path = data.join(TOKENS_FILE);
        let bad = serde_json::json!([{
            "id": "ab".repeat(32),
            "name": "laptop",
            "device_id": "ab".repeat(32),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "zz",
        }]);
        std::fs::write(&path, bad.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(tokens.list().is_empty(), "no record is served");
        assert!(!path.exists(), "the file is out of the way");
        assert!(
            data.join("tokens.json.bad").exists(),
            "the bytes are kept as evidence"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A record with a tool name the wire could never carry is dropped alone, not every token:
    /// fixed configurations for other tools keep working. A name outside this build's registry is
    /// NOT such a record: it may be a plugin tool, and the device, not this file, decides it.
    #[test]
    fn a_record_with_a_malformed_tool_name_is_dropped_alone() {
        let data = tempdir("registry-drift");
        let path = data.join(TOKENS_FILE);
        let valid = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "keep",
            "device_id": "ab".repeat(32),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 2_000,
            "hash": "11".repeat(32),
        }, {
            "id": "bb".repeat(32),
            "name": "drop",
            "device_id": "ab".repeat(32),
            "tools": ["not a tool name"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "22".repeat(32),
        }]);
        std::fs::write(&path, valid.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert_eq!(tokens.list().len(), 1, "only the valid record is served");
        assert_eq!(tokens.list()[0].name, "keep");
        assert!(path.exists(), "a malformed record is not file corruption");
        assert!(
            !data.join("tokens.json.bad").exists(),
            "nothing is quarantined"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A revocation is durable: the store keeps no backup of the pre-revocation list, so losing
    /// `tokens.json` cannot resurrect a withdrawn token.
    #[test]
    fn a_revocation_leaves_no_backup_to_restore() {
        let data = tempdir("revoke-durable");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, plaintext) = tokens
            .create(draft("laptop", &device_id(), &["files.read"]), |_| true, 0)
            .expect("a valid token");
        tokens.revoke(&meta.id).expect("the revocation writes");

        assert!(
            !data.join("tokens.json.bak").exists(),
            "a credential file keeps no previous list"
        );
        std::fs::remove_file(data.join(TOKENS_FILE)).expect("the operator loses the file");
        let reloaded = Tokens::load(&data).expect("the console still starts");
        assert!(reloaded.list().is_empty(), "no token is resurrected");
        assert!(reloaded.find_by_hash(&hash_token(&plaintext)).is_none());
        std::fs::remove_dir_all(&data).ok();
    }

    /// The cap is a property of the file too: a hand-edited list larger than the console can mint
    /// is quarantined, not served.
    #[test]
    fn a_file_over_the_cap_is_quarantined() {
        let data = tempdir("over-cap");
        let path = data.join(TOKENS_FILE);
        let list: Vec<serde_json::Value> = (0..MAX_TOKENS + 1)
            .map(|index| {
                serde_json::json!({
                    "id": format!("{index:064x}"),
                    "name": format!("token-{index}"),
                    "device_id": device_id(),
                    "tools": ["files.read"],
                    "allow_destructive": false,
                    "created_at_ms": 1_000,
                    "hash": format!("{:064x}", index + 10_000),
                })
            })
            .collect();
        std::fs::write(&path, serde_json::json!(list).to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(tokens.list().is_empty());
        assert!(data.join("tokens.json.bad").exists());
        std::fs::remove_dir_all(&data).ok();
    }

    /// Removing a device removes its tokens, not another device's.
    #[test]
    fn revoking_for_a_device_removes_only_that_devices_tokens() {
        let data = tempdir("revoke-device");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (_a1, _) = tokens
            .create(draft("one", &device_id(), &["files.read"]), |_| true, 0)
            .expect("a token");
        let (_a2, _) = tokens
            .create(draft("two", &device_id(), &["files.read"]), |_| true, 0)
            .expect("a token");
        let (_b, _) = tokens
            .create(
                draft("other", &other_device(), &["files.read"]),
                |_| true,
                0,
            )
            .expect("a token");

        let removed = tokens
            .revoke_for_device(&device_id())
            .expect("the revocation writes");

        assert_eq!(removed.len(), 2);
        assert_eq!(tokens.list().len(), 1);
        assert_eq!(tokens.list()[0].name, "other");
        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert_eq!(reloaded.list().len(), 1);
        assert_eq!(reloaded.list()[0].name, "other");
        std::fs::remove_dir_all(&data).ok();
    }

    /// A leftover temporary file is not the store; the complete file is what loads.
    #[test]
    fn a_leftover_temporary_file_does_not_replace_the_store() {
        let data = tempdir("leftover");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, plaintext) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        std::fs::write(data.join("tokens.json.tmp"), b"{ half a write")
            .expect("the leftover is written");

        let reloaded = Tokens::load(&data).expect("the complete file is readable");

        assert_eq!(
            reloaded
                .find_by_hash(&hash_token(&plaintext))
                .map(|token| token.id),
            Some(meta.id),
            "the complete file is what loads, not the leftover"
        );
        assert!(
            data.join("tokens.json.tmp").exists(),
            "the leftover is not the store and is not silently promoted"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A token that has never authenticated a call says so by saying nothing.
    #[test]
    fn a_new_token_has_no_last_use() {
        let data = tempdir("last-used-none");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, _) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");

        assert_eq!(meta.last_used_ms, None, "a new token has never been used");
        let json = serde_json::to_value(&tokens.list()[0]).expect("a meta serializes");
        assert!(
            json.get("last_used_ms").is_none(),
            "an unused token carries no last_used_ms: {json}"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// Every use updates memory; the file is rewritten only once the persisted value is a minute
    /// old, so a busy client does not rewrite the credential file on every request.
    #[test]
    fn a_use_is_remembered_every_time_and_written_once_a_minute() {
        let data = tempdir("last-used-throttle");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, plaintext) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        let hash = hash_token(&plaintext);

        assert!(tokens.mark_used(&hash, 10_000), "a known token is marked");
        assert_eq!(
            tokens.list()[0].last_used_ms,
            Some(10_000),
            "the first use is remembered"
        );
        assert_eq!(
            Tokens::load(&data).expect("the file loads").list()[0].last_used_ms,
            Some(10_000),
            "the first use is written: there was no previous value"
        );

        // Inside the minute the memory fact moves and the file still holds the first write.
        assert!(tokens.mark_used(&hash, 40_000));
        assert_eq!(tokens.list()[0].last_used_ms, Some(40_000));
        assert_eq!(
            Tokens::load(&data).expect("the file loads").list()[0].last_used_ms,
            Some(10_000),
            "a use inside the window does not rewrite the file"
        );

        // The window is measured from what was persisted, not from the last in-memory use.
        assert!(tokens.mark_used(&hash, 70_000));
        assert_eq!(tokens.list()[0].last_used_ms, Some(70_000));
        let reloaded = Tokens::load(&data).expect("the file loads");
        assert_eq!(
            reloaded.list()[0].last_used_ms,
            Some(70_000),
            "the use after the window writes the newest value"
        );
        assert_eq!(reloaded.list()[0].id, meta.id, "the record is the same one");
        std::fs::remove_dir_all(&data).ok();
    }

    /// A use of a hash this store does not hold changes no record and writes nothing.
    #[test]
    fn marking_an_unknown_hash_returns_false_and_touches_nothing() {
        let data = tempdir("last-used-unknown");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (_meta, plaintext) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        let before = std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable");
        let list_before = tokens.list();

        let marked = tokens.mark_used(&"00".repeat(32), 50_000);

        assert!(!marked, "an unknown hash marks nothing");
        assert_eq!(tokens.list(), list_before, "no record changed");
        assert_eq!(
            std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable"),
            before,
            "nothing was written"
        );
        assert!(
            tokens
                .find_by_hash(&hash_token(&plaintext))
                .expect("the token is there")
                .last_used_ms
                .is_none(),
            "the known token was not marked by someone else's hash"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A file this build wrote before the field existed loads: an absent value is `None`, and the
    /// first use after the upgrade writes it.
    #[test]
    fn an_old_file_without_last_used_loads_with_none() {
        let data = tempdir("last-used-old-file");
        let path = data.join(TOKENS_FILE);
        let hash = "11".repeat(32);
        let old = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "laptop",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": hash,
        }]);
        std::fs::write(&path, old.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let mut tokens = Tokens::load(&data).expect("an old file still loads");

        assert_eq!(tokens.list().len(), 1);
        assert_eq!(
            tokens.list()[0].last_used_ms,
            None,
            "the absent field reads as never used"
        );
        assert!(tokens.mark_used(&hash, 20_000));
        assert_eq!(
            Tokens::load(&data).expect("the file reloads").list()[0].last_used_ms,
            Some(20_000),
            "the first post-upgrade use is persisted, because there was nothing to throttle"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A failed write is not a failed call: memory keeps the fact, the file keeps the old value, and
    /// the next due use tries again.
    #[cfg(unix)]
    #[test]
    fn a_failed_last_use_write_keeps_the_memory_fact() {
        use std::os::unix::fs::PermissionsExt;

        let data = tempdir("last-used-write-failure");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (_meta, plaintext) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        let hash = hash_token(&plaintext);

        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500))
            .expect("the directory is made read-only");
        let marked = tokens.mark_used(&hash, 30_000);
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))
            .expect("the directory is writable again");

        assert!(marked, "a save failure does not fail the use");
        assert_eq!(
            tokens.list()[0].last_used_ms,
            Some(30_000),
            "the in-memory fact stays"
        );
        assert_eq!(
            Tokens::load(&data).expect("the file loads").list()[0].last_used_ms,
            None,
            "the file was not written"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A write that fails leaves memory exactly as the file still is.
    #[cfg(unix)]
    #[test]
    fn a_failed_write_leaves_the_previous_list_serving() {
        use std::os::unix::fs::PermissionsExt;

        let data = tempdir("write-failure");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, _) = tokens
            .create(
                draft("first", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");

        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500))
            .expect("the directory is made read-only");
        let refused = tokens.create(
            draft("second", &device_id(), &["files.read"]),
            |_| true,
            2_000,
        );
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700))
            .expect("the directory is writable again");

        assert_eq!(refused.err(), Some(TokenError::Storage));
        assert_eq!(tokens.list(), vec![meta.clone()], "memory is unchanged");
        assert_eq!(
            Tokens::load(&data).expect("the file still loads").list(),
            vec![meta],
            "and the file still holds the first token"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// The window is inclusive at both ends, one second outside is a typed refusal, and the
    /// computed time saturates instead of wrapping.
    #[test]
    fn the_expiry_window_is_one_hour_to_a_year_and_its_edges_are_typed() {
        let data = tempdir("expiry-bounds");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let now = 1_000;

        let mut shortest = draft("shortest", &device_id(), &["files.read"]);
        shortest.expires_in_s = Some(MIN_TOKEN_EXPIRY_S);
        let (shortest_meta, _) = tokens
            .create(shortest, |_| true, now)
            .expect("one hour is allowed");
        assert_eq!(
            shortest_meta.expires_at_ms,
            Some(now + MIN_TOKEN_EXPIRY_S * 1_000),
            "the lifetime is stored as an absolute time"
        );

        let mut longest = draft("longest", &device_id(), &["files.read"]);
        longest.expires_in_s = Some(MAX_TOKEN_EXPIRY_S);
        let (longest_meta, _) = tokens
            .create(longest, |_| true, now)
            .expect("a year is allowed");
        assert_eq!(
            longest_meta.expires_at_ms,
            Some(now + MAX_TOKEN_EXPIRY_S * 1_000),
            "the longest lifetime is inclusive"
        );

        let mut too_short = draft("too-short", &device_id(), &["files.read"]);
        too_short.expires_in_s = Some(MIN_TOKEN_EXPIRY_S - 1);
        assert_eq!(
            tokens.create(too_short, |_| true, now).err(),
            Some(TokenError::ExpiryTooShort),
            "one second under an hour is a unit error"
        );

        let mut too_long = draft("too-long", &device_id(), &["files.read"]);
        too_long.expires_in_s = Some(MAX_TOKEN_EXPIRY_S + 1);
        assert_eq!(
            tokens.create(too_long, |_| true, now).err(),
            Some(TokenError::ExpiryTooLong),
            "one second over a year is a unit error"
        );

        assert_eq!(
            tokens.list().len(),
            2,
            "a refused window mints nothing: the two accepted tokens are the store"
        );

        let mut saturated = draft("saturated", &device_id(), &["files.read"]);
        saturated.expires_in_s = Some(MIN_TOKEN_EXPIRY_S);
        let (saturated_meta, _) = tokens
            .create(saturated, |_| true, u64::MAX)
            .expect("a clock at the end of time still mints");
        assert_eq!(
            saturated_meta.expires_at_ms,
            Some(u64::MAX),
            "now + lifetime saturates instead of wrapping"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// No lifetime is the default and stays permanent: the record, the list and the file all say
    /// nothing rather than invent an expiry.
    #[test]
    fn a_create_without_an_expiry_is_permanent() {
        let data = tempdir("expiry-none");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");

        let (meta, _) = tokens
            .create(
                draft("laptop", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");

        assert_eq!(meta.expires_at_ms, None, "an absent lifetime is permanent");
        let listed = serde_json::to_value(&tokens.list()[0]).expect("a meta serializes");
        assert!(
            listed.get("expires_at_ms").is_none(),
            "the list omits the absent fact: {listed}"
        );
        let text = std::fs::read_to_string(data.join(TOKENS_FILE)).expect("the file is readable");
        assert!(
            !text.contains("expires_at_ms"),
            "the file omits the absent fact: {text}"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert_eq!(
            reloaded.list()[0].expires_at_ms,
            None,
            "a permanent token is still permanent after a restart"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A file this build wrote before the field existed loads as permanent: no migration turns the
    /// operator's existing tokens into expiring ones.
    #[test]
    fn an_old_file_without_an_expiry_loads_permanent() {
        let data = tempdir("expiry-old-file");
        let path = data.join(TOKENS_FILE);
        let old = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "laptop",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "11".repeat(32),
        }]);
        std::fs::write(&path, old.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("an old file still loads");

        assert_eq!(tokens.list().len(), 1, "the record is served");
        assert_eq!(
            tokens.list()[0].expires_at_ms,
            None,
            "the absent field reads as no expiry"
        );
        assert!(
            path.exists(),
            "an old file is not quarantined for lacking the field"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// Rotation carries the lifetime policy, not the old absolute date: a thirty-day-old token
    /// created with ninety days rotates to now + ninety days, and a permanent token stays permanent.
    #[test]
    fn rotation_keeps_the_lifetime_policy() {
        let data = tempdir("rotate-expiry");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        const DAY_MS: u64 = 86_400_000;
        const DAY_S: u64 = 86_400;

        let mut thirty = draft("thirty", &device_id(), &["files.read"]);
        thirty.expires_in_s = Some(30 * DAY_S);
        let (thirty_meta, _) = tokens
            .create(thirty, |_| true, 1_000)
            .expect("a valid token");
        assert_eq!(thirty_meta.expires_at_ms, Some(1_000 + 30 * DAY_MS));

        let mut ninety = draft("ninety", &device_id(), &["files.read"]);
        ninety.expires_in_s = Some(90 * DAY_S);
        let (ninety_meta, _) = tokens
            .create(ninety, |_| true, 1_000)
            .expect("a valid token");
        assert_eq!(ninety_meta.expires_at_ms, Some(1_000 + 90 * DAY_MS));

        let (permanent_meta, _) = tokens
            .create(
                draft("permanent", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a valid token");
        assert_eq!(permanent_meta.expires_at_ms, None);

        // Thirty days later the old expiry is irrelevant: the policy is the duration it was given.
        let rotated_at = 1_000 + 30 * DAY_MS;
        let (rotated_thirty, _) = tokens
            .rotate(&thirty_meta.id, rotated_at)
            .expect("the write succeeds")
            .expect("the id exists");
        assert_eq!(rotated_thirty.created_at_ms, rotated_at);
        assert_eq!(
            rotated_thirty.expires_at_ms,
            Some(rotated_at + 30 * DAY_MS),
            "a thirty-day policy stays thirty days from the rotation"
        );

        let (rotated_ninety, _) = tokens
            .rotate(&ninety_meta.id, rotated_at)
            .expect("the write succeeds")
            .expect("the id exists");
        assert_eq!(
            rotated_ninety.expires_at_ms,
            Some(rotated_at + 90 * DAY_MS),
            "a ninety-day policy stays ninety days, not the old absolute date"
        );

        let (rotated_permanent, _) = tokens
            .rotate(&permanent_meta.id, rotated_at)
            .expect("the write succeeds")
            .expect("the id exists");
        assert_eq!(
            rotated_permanent.expires_at_ms, None,
            "a permanent token stays permanent"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert_eq!(reloaded.list().len(), 3);
        let disk = std::fs::read_to_string(data.join(TOKENS_FILE)).expect("the file is readable");
        let records: Vec<serde_json::Value> =
            serde_json::from_str(&disk).expect("the file is a JSON list");
        let ninety_record = records
            .iter()
            .find(|record| record["id"] == serde_json::json!(rotated_ninety.id))
            .expect("the rotated ninety-day record is on disk");
        assert_eq!(
            ninety_record["expires_at_ms"],
            serde_json::json!(rotated_at + 90 * DAY_MS),
            "the policy reaches the file: {ninety_record}"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    fn aggregate(ids: &[&str]) -> Draft {
        Draft {
            name: "all".into(),
            scope: TokenScope::Devices(ids.iter().map(|id| (*id).to_owned()).collect()),
            tools: vec!["files.read".into()],
            advertised_tools: BTreeSet::new(),
            allow_destructive: false,
            expires_in_s: None,
            grant_epoch: None,
            role: None,
        }
    }

    #[test]
    fn an_aggregate_token_records_every_device_and_never_a_single_device() {
        let data = tempdir("aggregate-scope");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, secret) = tokens
            .create(aggregate(&["a", "b", "c"]), |_| true, 1_000)
            .expect("an aggregate token is mintable");
        assert!(is_token(&secret));
        assert_eq!(meta.device_id, "");
        assert_eq!(
            meta.device_ids,
            Some(vec!["a".into(), "b".into(), "c".into()])
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn an_aggregate_token_needs_one_known_unique_device() {
        let data = tempdir("aggregate-validate");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        assert!(matches!(
            tokens.create(aggregate(&[]), |_| true, 0),
            Err(TokenError::EmptyDevices)
        ));
        assert!(matches!(
            tokens.create(aggregate(&["a", "a"]), |_| true, 0),
            Err(TokenError::DuplicateDevice)
        ));
        assert!(matches!(
            tokens.create(aggregate(&["a", "z"]), |id| id == "a", 0),
            Err(TokenError::UnknownDevice)
        ));
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn rotating_an_aggregate_token_keeps_its_scope() {
        let data = tempdir("aggregate-rotate");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, _) = tokens
            .create(aggregate(&["a", "b"]), |_| true, 0)
            .expect("an aggregate token is mintable");
        let (rotated, _) = tokens
            .rotate(&meta.id, 1)
            .expect("rotation writes")
            .expect("the id was there");
        assert_eq!(rotated.device_ids, Some(vec!["a".into(), "b".into()]));
        assert_eq!(rotated.device_id, "");
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn an_aggregate_token_round_trips_through_the_file() {
        let data = tempdir("aggregate-reload");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (meta, _) = tokens
            .create(aggregate(&[&device_id(), &other_device()]), |_| true, 0)
            .expect("an aggregate token is mintable");
        let reloaded = Tokens::load(&data).expect("the store reloads");
        let listed = reloaded.list();
        let record = listed
            .iter()
            .find(|entry| entry.id == meta.id)
            .expect("the record reloads");
        assert_eq!(record.device_ids, Some(vec![device_id(), other_device()]));
        assert_eq!(record.device_id, "");
        std::fs::remove_dir_all(&data).ok();
    }

    /// The metadata names the door, and the file writes it down: a list that had to re-derive the
    /// kind from the scope shape would be the same inference the 401 is not allowed to guess.
    #[test]
    fn a_token_records_the_door_it_opens() {
        let data = tempdir("kind");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let (device, _) = tokens
            .create(
                draft("machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
            )
            .expect("a device token is mintable");
        let (fleet, _) = tokens
            .create(aggregate(&[&device_id()]), |_| true, 2_000)
            .expect("a fleet token is mintable");

        assert_eq!(device.kind, TokenKind::Device);
        assert_eq!(fleet.kind, TokenKind::Fleet);
        let text = std::fs::read_to_string(data.join(TOKENS_FILE)).expect("the file is readable");
        assert!(
            text.contains("\"kind\":\"device\""),
            "the device door is written: {text}"
        );
        assert!(
            text.contains("\"kind\":\"fleet\""),
            "the fleet door is written: {text}"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        let listed = reloaded.list();
        let machine = listed
            .iter()
            .find(|entry| entry.id == device.id)
            .expect("the device token reloads");
        let all = listed
            .iter()
            .find(|entry| entry.id == fleet.id)
            .expect("the fleet token reloads");
        assert_eq!(machine.kind, TokenKind::Device);
        assert_eq!(all.kind, TokenKind::Fleet);
        std::fs::remove_dir_all(&data).ok();
    }

    /// A file this build wrote before the field existed loads: its scope shape is the only fact
    /// that can prove the door, and the list reads it rather than labelling the token unknown.
    #[test]
    fn an_old_file_without_a_kind_is_read_by_its_scope() {
        let data = tempdir("kind-old-file");
        let path = data.join(TOKENS_FILE);
        let old = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "one-machine",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "11".repeat(32),
        }, {
            "id": "bb".repeat(32),
            "name": "the-fleet",
            "device_id": "",
            "device_ids": [device_id(), other_device()],
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 2_000,
            "hash": "22".repeat(32),
        }]);
        std::fs::write(&path, old.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("an old file still loads");
        let listed = tokens.list();
        let machine = listed
            .iter()
            .find(|entry| entry.name == "one-machine")
            .expect("the device token is served");
        let fleet = listed
            .iter()
            .find(|entry| entry.name == "the-fleet")
            .expect("the fleet token is served");
        assert_eq!(
            machine.kind,
            TokenKind::Device,
            "one device is the machine door"
        );
        assert_eq!(
            fleet.kind,
            TokenKind::Fleet,
            "a device list is the fleet door"
        );
        assert!(
            path.exists(),
            "a file from before the field is not quarantined"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A written kind that contradicts the scope cannot be served: one of the two doors would then
    /// be a lie. The file is quarantined, and the console starts with no tokens, as with any record
    /// shape this build cannot trust.
    #[test]
    fn a_kind_that_contradicts_the_scope_quarantines_the_file() {
        let data = tempdir("kind-mismatch");
        let path = data.join(TOKENS_FILE);
        let bad = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "lying",
            "kind": "fleet",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "11".repeat(32),
        }]);
        std::fs::write(&path, bad.to_string()).expect("the fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("the console still starts");

        assert!(
            tokens.list().is_empty(),
            "no token is served at either door"
        );
        assert!(!path.exists(), "the file is out of the way");
        assert!(
            data.join("tokens.json.bad").exists(),
            "the bytes are kept as evidence"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    // ── workspace ownership ────────────────────────────────────────────────────────────────────────
    //
    // A token is a bearer, so the hash is the only credential fact a request carries. Without an
    // owner check, a token minted for one workspace is a bearer at the other workspace's MCP door.
    // These tests pin that the hash lookup, use, rotation and revocation are all owner-scoped, that
    // the cap is per workspace, and that an ownerless legacy file is adopted once at load.

    #[test]
    fn an_a_token_cannot_call_b_mcp() {
        let data = tempdir("cross-mcp");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);

        let (meta_a, plaintext_a) = tokens
            .create_for(
                draft("a-machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
                &a.id,
            )
            .expect("A mints its own bearer");
        let (meta_b, plaintext_b) = tokens
            .create_for(
                draft("b-machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
                &b.id,
            )
            .expect("B mints its own bearer");
        let hash_a = hash_token(&plaintext_a);
        let hash_b = hash_token(&plaintext_b);

        assert_eq!(
            tokens
                .find_by_hash_for(&hash_b, &a.id)
                .map(|token| token.id),
            None,
            "A cannot look up B's bearer at its MCP door"
        );
        assert!(
            !tokens.mark_used_for(&hash_b, 2_000, &a.id),
            "A cannot record a use of B's bearer"
        );
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_a, &a.id)
                .map(|token| token.id),
            Some(meta_a.id.clone()),
            "A's own flow is unchanged"
        );
        assert!(
            tokens.mark_used_for(&hash_a, 2_000, &a.id),
            "A can still use its own bearer"
        );
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_b, &b.id)
                .map(|token| token.id),
            Some(meta_b.id.clone()),
            "B's own bearer still works after A's refusal"
        );
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_b, &b.id)
                .and_then(|token| token.last_used_ms),
            None,
            "A's failed use wrote nothing onto B's token"
        );
        assert!(tokens.mark_used_for(&hash_b, 3_000, &b.id));

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert!(
            reloaded.find_by_hash_for(&hash_b, &a.id).is_none(),
            "the refusal survives a reload"
        );
        assert_eq!(
            reloaded
                .find_by_hash_for(&hash_b, &b.id)
                .and_then(|token| token.last_used_ms),
            Some(3_000),
            "only B's own use reached the file"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn rotating_at_the_cap_keeps_the_count_for_each_workspace() {
        let data = tempdir("rotate-cap-per-workspace");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);

        let mut a_ids = Vec::new();
        for index in 0..MAX_TOKENS {
            let (meta, _) = tokens
                .create_for(
                    draft(&format!("a-client-{index}"), &device_id(), &["files.read"]),
                    |_| true,
                    1_000 + index as u64,
                    &a.id,
                )
                .expect("A can fill its own cap");
            a_ids.push(meta.id);
        }
        let (b_meta, b_secret) = tokens
            .create_for(
                draft("b-client", &other_device(), &["files.read"]),
                |_| true,
                2_000,
                &b.id,
            )
            .expect("B has a separate cap");

        let (rotated_a, _) = tokens
            .rotate_for(&a_ids[0], 3_000, &a.id)
            .expect("A's rotation writes")
            .expect("A's id is there");
        let (rotated_b, rotated_b_secret) = tokens
            .rotate_for(&b_meta.id, 3_000, &b.id)
            .expect("B's rotation writes")
            .expect("B's id is there");

        assert_ne!(rotated_a.id, a_ids[0], "A's record was replaced");
        assert_ne!(rotated_b.id, b_meta.id, "B's record was replaced");
        assert_eq!(tokens.list_for(&a.id).len(), MAX_TOKENS);
        assert_eq!(tokens.list_for(&b.id).len(), 1);
        assert!(
            tokens.list().is_empty(),
            "the local wrapper sees only the persisted local workspace, not fixture A"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert_eq!(reloaded.list_for(&a.id).len(), MAX_TOKENS);
        assert_eq!(reloaded.list_for(&b.id).len(), 1);
        assert_eq!(
            reloaded
                .find_by_hash_for(&hash_token(&rotated_b_secret), &b.id)
                .map(|token| token.id),
            Some(rotated_b.id),
            "B's replacement is the one bearer that works"
        );
        let _ = b_secret;
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_revocation_by_a_leaves_bs_token_valid() {
        let data = tempdir("revoke-cross");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);

        let (meta_a, secret_a) = tokens
            .create_for(
                draft("a-machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
                &a.id,
            )
            .expect("A mints its own token");
        let (meta_b, secret_b) = tokens
            .create_for(
                draft("b-machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
                &b.id,
            )
            .expect("B mints its own token");
        let hash_a = hash_token(&secret_a);
        let hash_b = hash_token(&secret_b);
        let before = std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable");

        assert_eq!(
            tokens.revoke_for_owner(&meta_b.id, &a.id),
            Err(TokenError::WorkspaceDenied(WS_TOKEN_DENIED)),
            "A cannot revoke B's token"
        );
        assert_eq!(
            tokens.rotate_for(&meta_b.id, 2_000, &a.id).err(),
            Some(TokenError::WorkspaceDenied(WS_TOKEN_DENIED)),
            "A cannot rotate B's token either"
        );
        assert_eq!(
            std::fs::read(data.join(TOKENS_FILE)).expect("the file is readable"),
            before,
            "a foreign refusal does not write the other workspace's state"
        );
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_b, &b.id)
                .map(|token| token.id),
            Some(meta_b.id.clone()),
            "B's token is still live after A's refusal"
        );

        let removed = tokens
            .revoke_for_owner(&meta_a.id, &a.id)
            .expect("A's revocation writes")
            .expect("A's id is there");
        assert_eq!(removed.id, meta_a.id);
        assert!(tokens.find_by_hash_for(&hash_a, &a.id).is_none());
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_b, &b.id)
                .map(|token| token.id),
            Some(meta_b.id.clone()),
            "revoking A's token does not reach B's"
        );

        let reloaded = Tokens::load(&data).expect("the store reloads");
        assert!(reloaded.find_by_hash_for(&hash_a, &a.id).is_none());
        assert_eq!(
            reloaded
                .find_by_hash_for(&hash_b, &b.id)
                .map(|token| token.id),
            Some(meta_b.id),
            "B's token survives the restart"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_device_revocation_in_a_does_not_touch_bs_tokens() {
        let data = tempdir("revoke-device-cross");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);

        tokens
            .create_for(
                draft("a-machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
                &a.id,
            )
            .expect("A's token is minted");
        let (meta_b, secret_b) = tokens
            .create_for(
                draft("b-machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
                &b.id,
            )
            .expect("B's token names the same device id");

        let removed = tokens
            .revoke_for_device_for(&device_id(), &a.id)
            .expect("the revocation writes");
        assert_eq!(removed.len(), 1, "only A's token is removed");
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_token(&secret_b), &b.id)
                .map(|token| token.id),
            Some(meta_b.id),
            "B's token for the same device id is untouched"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn the_sixty_fifth_token_is_still_refused() {
        let data = tempdir("cap-65-per-workspace");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        let b = Workspace::fixture(2);

        for index in 0..MAX_TOKENS {
            tokens
                .create_for(
                    draft(&format!("a-client-{index}"), &device_id(), &["files.read"]),
                    |_| true,
                    1_000 + index as u64,
                    &a.id,
                )
                .expect("A is under its cap");
        }

        let refused = tokens.create_for(
            draft("one-too-many", &device_id(), &["files.read"]),
            |_| true,
            2_000,
            &a.id,
        );
        assert_eq!(refused.err(), Some(TokenError::TooManyTokens));
        assert_eq!(tokens.list_for(&a.id).len(), MAX_TOKENS);
        tokens
            .create_for(
                draft("b-client", &device_id(), &["files.read"]),
                |_| true,
                2_000,
                &b.id,
            )
            .expect("B's first token is not A's sixty-fifth");
        assert_eq!(tokens.list_for(&b.id).len(), 1);

        let mut reloaded = Tokens::load(&data).expect("the store reloads");
        assert_eq!(reloaded.list_for(&a.id).len(), MAX_TOKENS);
        assert_eq!(reloaded.list_for(&b.id).len(), 1);
        assert_eq!(
            reloaded
                .create_for(
                    draft("still-too-many", &device_id(), &["files.read"]),
                    |_| true,
                    3_000,
                    &a.id,
                )
                .err(),
            Some(TokenError::TooManyTokens),
            "the cap is a property of the reloaded workspace, not of one process"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn an_old_token_file_is_adopted_into_the_local_workspace() {
        let data = tempdir("legacy-owner");
        let path = data.join(TOKENS_FILE);
        let local = Workspace::local(&data)
            .expect("the local workspace is persisted first")
            .id;
        let foreign = Workspace::fixture(9).id;
        let old = serde_json::json!([{
            "id": "aa".repeat(32),
            "name": "legacy",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 1_000,
            "hash": "11".repeat(32),
        }, {
            "id": "bb".repeat(32),
            "name": "uppercase-owner",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 2_000,
            "hash": "22".repeat(32),
            "owner_hex": local.as_hex().to_ascii_uppercase(),
        }, {
            "id": "cc".repeat(32),
            "name": "foreign",
            "device_id": device_id(),
            "tools": ["files.read"],
            "allow_destructive": false,
            "created_at_ms": 3_000,
            "hash": "33".repeat(32),
            "owner_hex": foreign.as_hex(),
        }]);
        std::fs::write(&path, old.to_string()).expect("the legacy fixture is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }

        let tokens = Tokens::load(&data).expect("an old file still loads");
        assert_eq!(
            tokens.list().len(),
            2,
            "the local view holds only local rows"
        );
        assert_eq!(tokens.list_for(&local).len(), 2);
        assert_eq!(
            tokens.list_for(&foreign).len(),
            1,
            "no foreign row is dropped"
        );

        let legacy = tokens
            .find_by_hash_for(&"11".repeat(32), &local)
            .expect("the ownerless row is served locally");
        assert_eq!(legacy.owner, local, "the adopted row carries the local id");
        assert_eq!(
            legacy.owner_hex.as_deref().map(str::to_owned),
            Some(local.as_hex()),
            "the adoption is persisted as lowercase hex"
        );
        let upper = tokens
            .find_by_hash_for(&"22".repeat(32), &local)
            .expect("an uppercase owner is canonicalized, not discarded");
        assert_eq!(
            upper.owner_hex.as_deref().map(str::to_owned),
            Some(local.as_hex())
        );

        let bytes = std::fs::read(&path).expect("the rewritten file is readable");
        let text = String::from_utf8(bytes.clone()).expect("the file is UTF-8");
        assert!(
            text.contains(&format!("\"owner_hex\":\"{}\"", local.as_hex())),
            "the owner is written once at load: {text}"
        );
        assert!(
            !text.contains("\"owner_hex\":null"),
            "no ownerless row survives"
        );
        assert!(
            !data.join("tokens.json.bak").exists(),
            "adoption creates no backup of an ownerless list"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "the rewritten file stays private");
        }

        let second = Tokens::load(&data).expect("a second load is a no-op");
        assert_eq!(
            std::fs::read(&path).expect("the file is readable"),
            bytes,
            "adoption happens once, not on every load"
        );
        assert!(second.find_by_hash_for(&"33".repeat(32), &local).is_none());
        assert_eq!(
            second
                .find_by_hash_for(&"33".repeat(32), &foreign)
                .map(|token| token.name),
            Some("foreign".to_owned()),
            "the foreign row is preserved for its own workspace"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    #[test]
    fn a_token_list_never_carries_an_owner_id() {
        let data = tempdir("owner-not-in-response");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        tokens
            .create_for(
                draft("machine", &device_id(), &["files.read"]),
                |_| true,
                1_000,
                &a.id,
            )
            .expect("a token is minted");

        let listed = tokens.list_for(&a.id);
        let json = serde_json::to_value(&listed).expect("a list serializes");
        let encoded = json.to_string();
        assert!(
            json.as_array()
                .is_some_and(|rows| rows.iter().all(|row| row.get("owner").is_none())),
            "the page never sees an owner field: {encoded}"
        );
        assert!(
            !encoded.contains(&a.id.as_hex()),
            "the page never sees the workspace id: {encoded}"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// The epoch is the token's mint-time claim: a new record carries it, and a file written
    /// before the field existed still loads its rows as credentials (the rolling-upgrade read).
    #[test]
    fn a_token_carries_the_epoch_it_was_minted_at_and_a_legacy_row_still_loads() {
        let data = tempdir("epoch");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        let mut stamped = draft("epoch-token", &device_id(), &["files.read"]);
        stamped.grant_epoch = Some(a.grant_epoch);
        let (_, plaintext) = tokens
            .create_for(stamped, |_| true, 1_000, &a.id)
            .expect("a token is minted");
        let hash = hash_token(&plaintext);

        assert_eq!(
            tokens
                .find_by_hash_for(&hash, &a.id)
                .expect("the token is stored")
                .grant_epoch,
            Some(1),
            "the record carries the epoch it was minted at"
        );
        let path = data.join("tokens.json");
        let saved: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(&path).expect("the file")).expect("JSON");
        assert_eq!(saved[0]["grant_epoch"], serde_json::json!(1));

        // The same row as a console released before the epoch wrote it: no field at all.
        let mut legacy = saved[0].clone();
        legacy
            .as_object_mut()
            .expect("an object")
            .remove("grant_epoch");
        std::fs::write(
            &path,
            serde_json::to_vec(&vec![legacy]).expect("legacy JSON"),
        )
        .expect("the legacy file is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }
        let tokens = Tokens::load(&data).expect("the legacy file loads");
        assert_eq!(
            tokens
                .find_by_hash_for(&hash, &a.id)
                .expect("the legacy row is still a credential")
                .grant_epoch,
            None,
            "an absent epoch is read as legacy, never as stale"
        );
        std::fs::remove_dir_all(&data).ok();
    }

    /// A role claim is stored with the record and survives rotation; a row written before roles
    /// existed has no claim and keeps today's behavior (it is admitted, not read as a downgrade).
    #[test]
    fn a_token_carries_its_role_claim_and_a_legacy_row_still_loads() {
        let data = tempdir("role");
        let mut tokens = Tokens::load(&data).expect("an empty store loads");
        let a = Workspace::fixture(1);
        let mut drafted = draft("operator-token", &device_id(), &["files.read"]);
        drafted.role = Some(Role::Operator);
        let (meta, plaintext) = tokens
            .create_for(drafted, |_| true, 1_000, &a.id)
            .expect("a token is minted");
        let hash = hash_token(&plaintext);

        assert_eq!(
            meta.role,
            Some(Role::Operator),
            "the public facts carry the claim"
        );
        assert_eq!(
            tokens
                .find_by_hash_for(&hash, &a.id)
                .expect("the token is stored")
                .role,
            Some(Role::Operator)
        );
        let path = data.join("tokens.json");
        let saved: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(&path).expect("the file")).expect("JSON");
        assert_eq!(
            saved[0]["role"],
            serde_json::json!("operator"),
            "the claim is stored by its wire name"
        );

        // Rotation replaces the secret, not the authority: the claim travels with the scope.
        let (rotated_meta, rotated_secret) = tokens
            .rotate_for(&meta.id, 2_000, &a.id)
            .expect("rotation")
            .expect("a record");
        assert_eq!(rotated_meta.role, Some(Role::Operator));
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_token(&rotated_secret), &a.id)
                .expect("the replacement is stored")
                .role,
            Some(Role::Operator)
        );

        // The same row as a console released before roles wrote it: no field at all.
        let mut rows: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(&path).expect("the file")).expect("JSON");
        rows[0].as_object_mut().expect("an object").remove("role");
        std::fs::write(&path, serde_json::to_vec(&rows).expect("legacy JSON"))
            .expect("the legacy file is written");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("the fixture is private");
        }
        let tokens = Tokens::load(&data).expect("the legacy file loads");
        assert_eq!(
            tokens
                .find_by_hash_for(&hash_token(&rotated_secret), &a.id)
                .expect("the legacy row is still a credential")
                .role,
            None,
            "an absent claim is read as legacy, never as a downgrade"
        );
        std::fs::remove_dir_all(&data).ok();
    }
}
