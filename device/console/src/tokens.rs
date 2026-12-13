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

mod index;
pub(crate) use index::{index, owned_by, quarantine_and_start_empty, same_hash};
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

/// The lookup key for a presented token: SHA-256 of the whole string, prefix included.
pub(crate) fn hash_token(token: &str) -> String {
    crate::hash::sha256_hex(token.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::BTreeSet;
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
