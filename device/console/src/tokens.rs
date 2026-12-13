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

use crate::auth::constant_time_eq;
use crate::workspace::WorkspaceId;

mod record;
pub use record::{Token, TokenKind, TokenMeta};
mod store;
pub(crate) use store::Tokens;
mod scope;
use scope::{issue, Scope};
pub(crate) use scope::{Draft, TokenError, TokenScope};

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

    /// Every refused create is typed, and none of them writes anything.

    /// A plugin tool is a per-device fact the caller has already read from `tools/list`; the store
    /// accepts it only when that read put it in the draft. The record's stored shape is unchanged:
    /// the tools remain the same list of names, and a reload keeps them.

    /// The window is inclusive at both ends, one second outside is a typed refusal, and the
    /// computed time saturates instead of wrapping.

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
