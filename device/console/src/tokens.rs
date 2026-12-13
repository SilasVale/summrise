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
use std::path::Path;

use crate::auth::{constant_time_eq, random_32};
use crate::config::{self, StartupError};
use crate::hex;
use crate::workspace::{Role, Workspace, WorkspaceId, WS_TOKEN_DENIED};

mod record;
pub use record::{Token, TokenKind, TokenMeta};
mod store;
pub(crate) use store::Tokens;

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

/// How often a token's last use is allowed to rewrite the file.
///
/// Every successful exchange updates the in-memory fact; the file is written only when the value it
/// already holds is older than this, so a busy client does not rewrite the credential file once per
/// request. A reload can therefore lag by under a minute, which is the documented behaviour.
pub(crate) const LAST_USED_SAVE_MS: u64 = 60_000;

/// The store's file name under the data directory.
const TOKENS_FILE: &str = "tokens.json";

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
    let quarantined = crate::store::quarantine(path);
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

    use std::path::PathBuf;

    pub(crate) fn tempdir(tag: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("summrise-tokens-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("temp dir");
        path
    }

    pub(crate) fn device_id() -> String {
        "ab".repeat(32)
    }

    pub(crate) fn other_device() -> String {
        "cd".repeat(32)
    }

    pub(crate) fn draft(name: &str, device_id: &str, tools: &[&str]) -> Draft {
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

    pub(crate) fn is_token(text: &str) -> bool {
        let Some(body) = text.strip_prefix(TOKEN_PREFIX) else {
            return false;
        };
        body.len() == TOKEN_HEX_CHARS
            && body
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }

    /// A failed save is not a half rotation: `Storage` is returned, memory keeps the old record and
    /// the file is untouched, so the old secret is still the one that works.
    #[cfg(unix)]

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

    /// A failed write is not a failed call: memory keeps the fact, the file keeps the old value, and
    /// the next due use tries again.
    #[cfg(unix)]

    /// A write that fails leaves memory exactly as the file still is.
    #[cfg(unix)]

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

    pub(crate) fn aggregate(ids: &[&str]) -> Draft {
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

    // ── workspace ownership ────────────────────────────────────────────────────────────────────────
    //
    // A token is a bearer, so the hash is the only credential fact a request carries. Without an
    // owner check, a token minted for one workspace is a bearer at the other workspace's MCP door.
    // These tests pin that the hash lookup, use, rotation and revocation are all owner-scoped, that
    // the cap is per workspace, and that an ownerless legacy file is adopted once at load.
}
