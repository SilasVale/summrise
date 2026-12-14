//! The token scope: what one token may reach, the draft a request fills in, and the typed
//! refusals a mint or a revocation can answer with.
//!
//! Split from `tokens.rs` (third cut). [`Scope`] is the validated form [`issue`] turns into a
//! record; [`Draft`] is the operator request the store checks it from; [`TokenError`] is why a
//! request was refused.

use std::collections::BTreeSet;

use crate::auth::random_32;
use crate::hex;
use crate::workspace::{Role, WorkspaceId};

use super::{hash_token, Token, TokenKind, TOKEN_PREFIX};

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
pub(super) struct Scope {
    pub(super) name: String,
    pub(super) device_id: String,
    pub(super) device_ids: Option<Vec<String>>,
    pub(super) tools: Vec<String>,
    pub(super) allow_destructive: bool,
    pub(super) grant_epoch: Option<u64>,
    pub(super) role: Option<Role>,
}

/// Build one new record for `scope`: a fresh id and `srm_` secret, the given expiry and creation
/// time, no last use. The plaintext is returned once and never stored. The owner comes from the
/// caller's principal, never from the request that asked for the token.
pub(super) fn issue(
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
    /// The name is longer than [`MAX_NAME_CHARS`](super::MAX_NAME_CHARS) after trimming.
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
    /// [`MAX_TOKENS`](super::MAX_TOKENS) tokens already exist.
    TooManyTokens,
    /// The requested lifetime is shorter than [`MIN_TOKEN_EXPIRY_S`](super::MIN_TOKEN_EXPIRY_S).
    ExpiryTooShort,
    /// The requested lifetime is longer than [`MAX_TOKEN_EXPIRY_S`](super::MAX_TOKEN_EXPIRY_S).
    ExpiryTooLong,
    /// The file could not be written; memory still serves the previous list.
    Storage,
}

#[cfg(test)]
mod tests {
    use super::super::tests::{device_id, draft, is_token, other_device, tempdir};
    use super::super::{
        Tokens, MAX_NAME_CHARS, MAX_TOKEN_EXPIRY_S, MIN_TOKEN_EXPIRY_S, TOKENS_FILE,
    };
    use super::*;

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
}
