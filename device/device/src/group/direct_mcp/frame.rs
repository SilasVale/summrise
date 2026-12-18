//! The direct `mcp.call` parameters and the page caller grant v1 format.
//!
//! The design's `group.mcp.call` is carried on slice 2's `hostless` mesh namespace as op
//! `mcp.call`. `params` is a closed object carrying exactly one credential: a page caller grant
//! (signed by the calling device) or a fleet token (presented unchanged). Unknown fields, a
//! second credential or a legacy-shaped credential are refused before any verification.
//!
//! A page grant is signed by the caller device's Ed25519 identity (the mesh peer key) over the
//! domain-separated canonical JSON of the unsigned fields:
//! `"summrise-group-page-grant-v1" || 0x00 || canonical_json(unsigned)`. It binds the group,
//! caller, target, target epoch, exact tool, scope, destructive policy, the stable page-holder id
//! and a single-use `jti`. One grant is minted per call; the **stable holder** — not the grant —
//! is what survives renewal, so open sessions and transactions are not orphaned when a five
//! minute grant expires.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::group::fence;

use super::DirectError;

/// The page caller grant signing domain (design §6.5).
pub const PAGE_GRANT_DOMAIN: &str = "summrise-group-page-grant-v1";
/// The page-holder derivation domain for the deterministic default.
pub const PAGE_HOLDER_DOMAIN: &str = "summrise-page-holder-v1";
/// Grant version.
pub const GRANT_VERSION: u8 = 1;
/// The lifetime of one page grant: five minutes.
pub const GRANT_TTL_MS: u64 = 5 * 60 * 1000;
/// The largest lifetime a grant may claim (bounds a stolen/replayed grant; 5 min + margin).
pub const GRANT_MAX_TTL_MS: u64 = 6 * 60 * 1000;
/// Clock-skew allowance for `iat`/`exp` and replay-cache retention (bounded skew, design §6.5).
pub const CLOCK_SKEW_MS: u64 = 30_000;
/// A stable page-holder / jti / trace is 16 bytes = 32 lowercase hex.
pub const SHORT_HEX_LEN: usize = 32;
/// A device id / group id / token hash is 32 bytes = 64 lowercase hex.
pub const ID_HEX_LEN: usize = 64;
/// An Ed25519 signature is 64 bytes = 128 lowercase hex.
pub const SIGNATURE_HEX_LEN: usize = 128;
/// A fleet token is `srm_` plus 64 lowercase hex.
pub const TOKEN_PREFIX: &str = "srm_";
pub const TOKEN_HEX_LEN: usize = 64;
/// The largest grant object the target will parse (bytes of the `grant` value).
pub const MAX_GRANT_BYTES: usize = 8 * 1024;
/// The largest `mcp.call` params object accepted (defensive; the mesh frame cap is 1 MiB).
pub const MAX_PARAMS_BYTES: usize = 1024 * 1024;
/// The largest caller-claimed deadline (the O10 long class plus margin).
pub const MAX_DEADLINE_MS: u64 = 650_000;
/// At most this many epoch-proof fence copies in one frame.
pub const MAX_EPOCH_PROOF_RECORDS: usize = 64;

/// Which door a direct call arrived through. The two doors never cross.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Door {
    /// The local page proxy `/api/group/mcp`: accepts a page caller grant only.
    Page,
    /// The local AI-client gateway `/mcp/all`: accepts a fleet token only.
    Fleet,
}

impl Door {
    pub fn as_str(self) -> &'static str {
        match self {
            Door::Page => "page",
            Door::Fleet => "fleet",
        }
    }
}

/// The page grant's scope: registry tools (`page`) or the catalogue (`tools_list`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantScope {
    /// `tools/call` for one exact registry tool.
    Page,
    /// `tools/list` (the member catalogue).
    ToolsList,
}

impl GrantScope {
    pub fn as_str(self) -> &'static str {
        match self {
            GrantScope::Page => "page",
            GrantScope::ToolsList => "tools_list",
        }
    }
}

/// One signed page caller grant (wire shape). `signature` is over the canonical unsigned fields.
///
/// `Debug` redacts the signature: a grant is a short-lived bearer and must never reach a log line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageGrant {
    pub v: u8,
    pub domain: String,
    pub group_id: String,
    pub caller: String,
    pub target: String,
    pub target_epoch: u64,
    pub scope: GrantScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    pub allow_destructive: bool,
    pub page_holder: String,
    pub iat_ms: u64,
    pub exp_ms: u64,
    pub jti: String,
    pub signature: String,
}

impl std::fmt::Debug for PageGrant {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PageGrant")
            .field("v", &self.v)
            .field("domain", &self.domain)
            .field("group_id", &self.group_id)
            .field("caller", &self.caller)
            .field("target", &self.target)
            .field("target_epoch", &self.target_epoch)
            .field("scope", &self.scope)
            .field("tool", &self.tool)
            .field("allow_destructive", &self.allow_destructive)
            .field("page_holder", &self.page_holder)
            .field("iat_ms", &self.iat_ms)
            .field("exp_ms", &self.exp_ms)
            .field("jti", &self.jti)
            .field("signature", &"<redacted>")
            .finish()
    }
}

/// The unsigned fields a caller supplies when minting a page grant.
#[derive(Clone, Debug)]
pub struct GrantSpec<'a> {
    pub group_id: &'a str,
    pub caller: &'a str,
    pub target: &'a str,
    pub target_epoch: u64,
    pub scope: GrantScope,
    pub tool: Option<&'a str>,
    pub allow_destructive: bool,
    pub page_holder: &'a str,
    pub iat_ms: u64,
    pub exp_ms: u64,
    pub jti: &'a str,
}

/// Mint a page grant with an empty signature (the backend signs it with the caller identity).
pub fn mint_page_grant(spec: GrantSpec<'_>) -> PageGrant {
    PageGrant {
        v: GRANT_VERSION,
        domain: PAGE_GRANT_DOMAIN.to_owned(),
        group_id: spec.group_id.to_owned(),
        caller: spec.caller.to_owned(),
        target: spec.target.to_owned(),
        target_epoch: spec.target_epoch,
        scope: spec.scope,
        tool: spec.tool.map(str::to_owned),
        allow_destructive: spec.allow_destructive,
        page_holder: spec.page_holder.to_owned(),
        iat_ms: spec.iat_ms,
        exp_ms: spec.exp_ms,
        jti: spec.jti.to_owned(),
        signature: String::new(),
    }
}

/// The exact bytes a page grant signature covers: `domain || 0x00 || canonical_json(unsigned)`.
pub fn page_grant_signing_input(grant: &PageGrant) -> Result<Vec<u8>, DirectError> {
    let mut value = serde_json::to_value(grant)
        .map_err(|_| DirectError::new("invalid_grant", "the page grant could not be encoded"))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("signature");
    }
    let canonical = fence::canonical_json(&value).map_err(|_| {
        DirectError::new(
            "invalid_grant",
            "the page grant fields are not canonicalizable",
        )
    })?;
    let mut input = Vec::with_capacity(PAGE_GRANT_DOMAIN.len() + 1 + canonical.len());
    input.extend_from_slice(PAGE_GRANT_DOMAIN.as_bytes());
    input.push(0);
    input.extend_from_slice(&canonical);
    Ok(input)
}

/// Sign a page grant in place with this device's mesh identity key.
pub fn sign_page_grant_with_identity(
    identity: &summrise_mesh::Identity,
    grant: &mut PageGrant,
) -> Result<(), DirectError> {
    let input = page_grant_signing_input(grant)?;
    let signature = identity.sign(&input);
    grant.signature = fence::encode_hex(&signature);
    Ok(())
}

/// Whether `grant.signature` verifies under the caller device key it names.
pub fn verify_page_grant_signature(grant: &PageGrant) -> bool {
    if !is_hex_len(&grant.caller, ID_HEX_LEN) || !is_hex_len(&grant.signature, SIGNATURE_HEX_LEN) {
        return false;
    }
    let Ok(canonical) = page_grant_canonical_body(grant) else {
        return false;
    };
    fence::verify_domain(
        &grant.caller,
        &grant.signature,
        PAGE_GRANT_DOMAIN,
        &canonical,
    )
}

fn page_grant_canonical_body(grant: &PageGrant) -> Result<Vec<u8>, DirectError> {
    let mut value = serde_json::to_value(grant)
        .map_err(|_| DirectError::new("invalid_grant", "the page grant could not be encoded"))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("signature");
    }
    fence::canonical_json(&value).map_err(|_| {
        DirectError::new(
            "invalid_grant",
            "the page grant fields are not canonicalizable",
        )
    })
}

/// The exact `mcp.call` parameters (the design's `group.mcp.call`).
///
/// `Debug` redacts the credential and the JSON-RPC body so no bearer or payload reaches a log.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectCallParams {
    pub group_id: String,
    pub target: String,
    pub trace: String,
    pub request: Value,
    pub caller_device_id: String,
    pub epoch: u64,
    pub door: Door,
    pub credential: DirectCredential,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch_proof: Option<Vec<Value>>,
}

impl std::fmt::Debug for DirectCallParams {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DirectCallParams")
            .field("group_id", &self.group_id)
            .field("target", &self.target)
            .field("trace", &self.trace)
            .field("request", &"<redacted>")
            .field("caller_device_id", &self.caller_device_id)
            .field("epoch", &self.epoch)
            .field("door", &self.door)
            .field("credential", &self.credential)
            .field("deadline_ms", &self.deadline_ms)
            .field(
                "epoch_proof",
                &self.epoch_proof.as_ref().map(|rows| rows.len()),
            )
            .finish()
    }
}

/// Exactly one credential. The `kind` tag is the wire discriminator and must agree with `door`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DirectCredential {
    PageGrant { grant: PageGrant },
    FleetToken { token: String },
}

impl std::fmt::Debug for DirectCredential {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DirectCredential::PageGrant { grant } => formatter
                .debug_struct("PageGrant")
                .field("grant", grant)
                .finish(),
            DirectCredential::FleetToken { .. } => formatter
                .debug_struct("FleetToken")
                .field("token", &"<redacted>")
                .finish(),
        }
    }
}

impl DirectCredential {
    pub fn kind(&self) -> &'static str {
        match self {
            DirectCredential::PageGrant { .. } => "page_grant",
            DirectCredential::FleetToken { .. } => "fleet_token",
        }
    }
}

/// Legacy credential kinds a hostless target must refuse explicitly (design §10 step 7).
fn is_legacy_kind(kind: &str) -> bool {
    matches!(
        kind,
        "legacy_grant"
            | "console_grant"
            | "root_grant"
            | "subkey_grant"
            | "device_token"
            | "host_grant"
            | "operator_token"
            | "grant"
    )
}

fn invalid(message: impl Into<String>) -> DirectError {
    DirectError::new("invalid_request", message)
}

fn legacy_refused() -> DirectError {
    DirectError::new(
        "legacy_grant_refused",
        "this group is hostless and refuses legacy host, console, root and subkey authority",
    )
}

fn is_hex_len(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Lowercase hex of exactly `len` ASCII chars.
pub fn is_lower_hex(text: &str, len: usize) -> bool {
    is_hex_len(text, len)
}

/// Validate a page-holder id: `[0-9a-f]{32}`. Returns the normalized id.
pub fn validate_page_holder(text: &str) -> Option<String> {
    let trimmed = text.trim();
    is_hex_len(trimmed, SHORT_HEX_LEN).then(|| trimmed.to_owned())
}

/// Deterministic default page-holder id for `(caller, target)`:
/// first 32 hex of `SHA-256("summrise-page-holder-v1" || 0x00 || caller || ":" || target)`.
pub fn default_page_holder(caller: &str, target: &str) -> String {
    let mut input =
        Vec::with_capacity(PAGE_HOLDER_DOMAIN.len() + 1 + caller.len() + 1 + target.len());
    input.extend_from_slice(PAGE_HOLDER_DOMAIN.as_bytes());
    input.push(0);
    input.extend_from_slice(caller.as_bytes());
    input.push(b':');
    input.extend_from_slice(target.as_bytes());
    let digest = fence::sha256_hex(&input);
    digest[..SHORT_HEX_LEN].to_owned()
}

/// `SHA-256(token)` in lowercase hex (the only form a token is ever matched by).
pub fn token_hash(token: &str) -> String {
    fence::sha256_hex(token.as_bytes())
}

/// Whether a bearer has the exact fleet-token shape (`srm_` + 64 lowercase hex).
pub fn is_fleet_token_shape(token: &str) -> bool {
    token.len() == TOKEN_PREFIX.len() + TOKEN_HEX_LEN
        && token.starts_with(TOKEN_PREFIX)
        && is_hex_len(&token[TOKEN_PREFIX.len()..], TOKEN_HEX_LEN)
}

/// Parse and shape-check one `mcp.call` params object. Unknown keys, oversize objects, wrong
/// hex/widths and a missing or doubled credential are `invalid_request`; legacy authority shapes
/// and legacy credential kinds are `legacy_grant_refused`; an unknown credential kind is
/// `unsupported_credential`.
pub fn parse_call_params(params: &Value) -> Result<DirectCallParams, DirectError> {
    let object = params
        .as_object()
        .ok_or_else(|| invalid("the mcp.call params must be one JSON object"))?;
    if serde_json::to_vec(params)
        .map(|bytes| bytes.len() > MAX_PARAMS_BYTES)
        .unwrap_or(true)
    {
        return Err(DirectError::new(
            "payload_too_large",
            "the mcp.call params exceed the 1 MiB frame bound",
        ));
    }
    // Legacy host-mode params/credential shapes are refused explicitly, never parsed as a
    // malformed modern frame. The hostless namespace must not become an oracle for old grants.
    for key in [
        "grant",
        "fleet_token",
        "token",
        "page",
        "subkey",
        "principal",
        "operator_token",
    ] {
        if object.contains_key(key) {
            return Err(legacy_refused());
        }
    }
    if let Some(credential) = object.get("credential") {
        let credential = credential
            .as_object()
            .ok_or_else(|| invalid("the mcp.call credential must be one JSON object"))?;
        let kind = credential.get("kind").and_then(Value::as_str).unwrap_or("");
        if is_legacy_kind(kind) {
            return Err(legacy_refused());
        }
        if kind.is_empty()
            && (credential.contains_key("grant") || credential.contains_key("subkey"))
        {
            return Err(legacy_refused());
        }
        if !kind.is_empty() && kind != "page_grant" && kind != "fleet_token" {
            return Err(DirectError::new(
                "unsupported_credential",
                "this credential kind is not accepted on the hostless MCP door",
            ));
        }
        if kind == "page_grant" {
            if let Some(grant) = credential.get("grant").and_then(Value::as_object) {
                // A signed blob that names a different domain is a legacy grant, not ours.
                if let Some(domain) = grant.get("domain").and_then(Value::as_str) {
                    if domain != PAGE_GRANT_DOMAIN {
                        return Err(legacy_refused());
                    }
                }
            }
        }
    }
    let parsed: DirectCallParams = serde_json::from_value(params.clone())
        .map_err(|_| invalid("the mcp.call frame is malformed or carries an unknown field"))?;
    validate_call_shape(&parsed)?;
    Ok(parsed)
}

fn validate_call_shape(params: &DirectCallParams) -> Result<(), DirectError> {
    if !is_hex_len(&params.group_id, ID_HEX_LEN)
        || !is_hex_len(&params.target, ID_HEX_LEN)
        || !is_hex_len(&params.caller_device_id, ID_HEX_LEN)
    {
        return Err(invalid(
            "group_id, target and caller_device_id must be 64-character lowercase hex ids",
        ));
    }
    if !is_hex_len(&params.trace, SHORT_HEX_LEN) {
        return Err(invalid(
            "trace must be a 32-character lowercase hex trace id",
        ));
    }
    if let Some(deadline) = params.deadline_ms {
        if deadline == 0 || deadline > MAX_DEADLINE_MS {
            return Err(invalid(
                "deadline_ms must be between 1 and 650000 milliseconds",
            ));
        }
    }
    if let Some(proof) = &params.epoch_proof {
        if proof.len() > MAX_EPOCH_PROOF_RECORDS {
            return Err(invalid(
                "epoch_proof carries more than 64 canonical fence records",
            ));
        }
        if proof.is_empty() || proof.iter().any(|record| !record.is_object()) {
            return Err(invalid(
                "epoch_proof must be a non-empty array of canonical fence records",
            ));
        }
    }
    match &params.credential {
        DirectCredential::PageGrant { grant } => validate_grant_shape(grant)?,
        DirectCredential::FleetToken { token } => {
            if token.len() > 128 {
                return Err(DirectError::new(
                    "invalid_token",
                    "the fleet token is not a well-formed bearer",
                ));
            }
        }
    }
    Ok(())
}

fn validate_grant_shape(grant: &PageGrant) -> Result<(), DirectError> {
    let bytes =
        serde_json::to_vec(grant).map_err(|_| invalid("the page grant could not be encoded"))?;
    if bytes.len() > MAX_GRANT_BYTES {
        return Err(invalid("the page grant is too large"));
    }
    if grant.v != GRANT_VERSION {
        return Err(DirectError::new(
            "invalid_grant",
            "the page grant version is not supported",
        ));
    }
    if grant.domain != PAGE_GRANT_DOMAIN {
        return Err(legacy_refused());
    }
    if !is_hex_len(&grant.group_id, ID_HEX_LEN)
        || !is_hex_len(&grant.caller, ID_HEX_LEN)
        || !is_hex_len(&grant.target, ID_HEX_LEN)
    {
        return Err(DirectError::new(
            "invalid_grant",
            "the page grant carries a malformed group or device id",
        ));
    }
    if validate_page_holder(&grant.page_holder).is_none() {
        return Err(DirectError::new(
            "invalid_grant",
            "the page grant carries a malformed page-holder id",
        ));
    }
    if !is_hex_len(&grant.jti, SHORT_HEX_LEN) {
        return Err(DirectError::new(
            "invalid_grant",
            "the page grant carries a malformed nonce",
        ));
    }
    if !is_hex_len(&grant.signature, SIGNATURE_HEX_LEN) {
        return Err(DirectError::new(
            "invalid_grant",
            "the page grant carries a malformed signature",
        ));
    }
    if grant.exp_ms <= grant.iat_ms {
        return Err(DirectError::new(
            "invalid_grant",
            "the page grant expiry must be after its issue time",
        ));
    }
    if grant.exp_ms.saturating_sub(grant.iat_ms) > GRANT_MAX_TTL_MS {
        return Err(DirectError::new(
            "invalid_grant",
            "the page grant lifetime exceeds the five-minute bound",
        ));
    }
    match grant.scope {
        GrantScope::Page => {
            let tool = grant
                .tool
                .as_deref()
                .filter(|name| !name.is_empty() && name.chars().count() <= 128);
            let Some(tool) = tool else {
                return Err(DirectError::new(
                    "invalid_grant",
                    "a page-scope grant must name its exact tool",
                ));
            };
            if tool.chars().any(char::is_control) {
                return Err(DirectError::new(
                    "invalid_grant",
                    "the page grant tool name is malformed",
                ));
            }
            if summrise_core::registry::tool(tool).is_none() {
                return Err(DirectError::new(
                    "tool_not_permitted",
                    "this tool is not available through group page calls",
                ));
            }
        }
        GrantScope::ToolsList => {
            if grant.tool.is_some() {
                return Err(DirectError::new(
                    "invalid_grant",
                    "a tools_list grant carries no exact tool",
                ));
            }
        }
    }
    Ok(())
}

/// The bounded single-use grant nonce cache.
///
/// Keyed by `(caller, target, jti)`; entries expire at `exp_ms + skew` and are pruned on insert.
/// At capacity after pruning, insertion fails closed (`rate_limited`) instead of evicting a live
/// grant. A replay of a live nonce is `invalid_grant`.
pub struct ReplayCache {
    entries: Mutex<HashMap<(String, String, String), u64>>,
    cap: usize,
}

/// Why a nonce could not be admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplayRefusal {
    /// The nonce was already seen while its grant could still be valid.
    Replay,
    /// The cache is full of live nonces; the call is refused retryably.
    Full,
}

impl ReplayCache {
    pub fn new(cap: usize) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            cap: cap.max(1),
        }
    }

    /// Retain only nonces that could still be valid at `now_ms`; returns the live count.
    pub fn prune(&self, now_ms: u64) -> usize {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.retain(|_, expires_at_ms| *expires_at_ms > now_ms);
        entries.len()
    }

    /// Record one nonce; a duplicate live nonce is [`ReplayRefusal::Replay`].
    pub fn check_and_insert(
        &self,
        caller: &str,
        target: &str,
        jti: &str,
        expires_at_ms: u64,
        now_ms: u64,
    ) -> Result<(), ReplayRefusal> {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.retain(|_, expires| *expires > now_ms);
        let key = (caller.to_owned(), target.to_owned(), jti.to_owned());
        if entries.contains_key(&key) {
            return Err(ReplayRefusal::Replay);
        }
        if entries.len() >= self.cap {
            return Err(ReplayRefusal::Full);
        }
        entries.insert(key, expires_at_ms);
        Ok(())
    }

    /// Live entry count (tests/diagnostics).
    pub fn len(&self, now_ms: u64) -> usize {
        self.prune(now_ms)
    }

    pub fn is_empty(&self, now_ms: u64) -> bool {
        self.len(now_ms) == 0
    }
}

/// The current unix time in milliseconds (used by tests and the grant helpers).
pub fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fleet_token_is_srm_plus_64_lowercase_hex() {
        let token = format!("srm_{}", "ab".repeat(32));
        assert!(is_fleet_token_shape(&token));
        assert!(!is_fleet_token_shape("srm_short"));
        assert!(!is_fleet_token_shape(&format!("srm_{}", "AB".repeat(32))));
        assert!(!is_fleet_token_shape(&format!("tok_{}", "ab".repeat(32))));
    }

    #[test]
    fn page_holder_validation_is_strict_and_default_is_deterministic() {
        assert!(validate_page_holder(&"ab".repeat(16)).is_some());
        assert!(validate_page_holder("AB".repeat(16).as_str()).is_none());
        assert!(validate_page_holder("short").is_none());
        let caller = "11".repeat(32);
        let target = "22".repeat(32);
        let first = default_page_holder(&caller, &target);
        let second = default_page_holder(&caller, &target);
        assert_eq!(first, second);
        assert_eq!(first.len(), 32);
        assert_ne!(first, default_page_holder(&target, &caller));
    }

    #[test]
    fn a_page_grant_round_trips_and_verifies_under_the_caller_key() {
        let identity = summrise_mesh::Identity::generate();
        let caller = identity.public_hex();
        let target = "22".repeat(32);
        let group = "33".repeat(32);
        let holder = default_page_holder(&caller, &target);
        let mut grant = mint_page_grant(GrantSpec {
            group_id: &group,
            caller: &caller,
            target: &target,
            target_epoch: 3,
            scope: GrantScope::Page,
            tool: Some("files.list"),
            allow_destructive: true,
            page_holder: &holder,
            iat_ms: 1_000,
            exp_ms: 1_000 + GRANT_TTL_MS,
            jti: &"44".repeat(16),
        });
        sign_page_grant_with_identity(&identity, &mut grant).expect("the grant signs");
        assert!(verify_page_grant_signature(&grant));
        let wire = serde_json::to_value(&grant).expect("serializes");
        let back: PageGrant = serde_json::from_value(wire).expect("deserializes");
        assert_eq!(back, grant);
        assert!(verify_page_grant_signature(&back));

        let mut tampered = grant.clone();
        tampered.tool = Some("files.write".to_owned());
        assert!(!verify_page_grant_signature(&tampered));
        let mut tampered = grant.clone();
        tampered.target_epoch = 4;
        assert!(!verify_page_grant_signature(&tampered));
    }

    #[test]
    fn a_page_grant_signed_by_another_key_does_not_verify() {
        let identity = summrise_mesh::Identity::generate();
        let other = summrise_mesh::Identity::generate();
        let caller = identity.public_hex();
        let target = "22".repeat(32);
        let mut grant = mint_page_grant(GrantSpec {
            group_id: &"33".repeat(32),
            caller: &other.public_hex(),
            target: &target,
            target_epoch: 1,
            scope: GrantScope::ToolsList,
            tool: None,
            allow_destructive: false,
            page_holder: &"44".repeat(16),
            iat_ms: 1_000,
            exp_ms: 1_000 + GRANT_TTL_MS,
            jti: &"55".repeat(16),
        });
        sign_page_grant_with_identity(&identity, &mut grant).expect("signs");
        assert!(!verify_page_grant_signature(&grant));
        let _ = caller;
    }

    #[test]
    fn a_replay_cache_accepts_one_use_and_prunes_by_expiry() {
        let cache = ReplayCache::new(2);
        let exp = 10_000;
        assert_eq!(cache.check_and_insert("a", "b", "j1", exp, 1_000), Ok(()));
        assert_eq!(
            cache.check_and_insert("a", "b", "j1", exp, 1_001),
            Err(ReplayRefusal::Replay)
        );
        // Another jti fits; a third live one fails closed at the bound.
        assert_eq!(cache.check_and_insert("a", "b", "j2", exp, 1_001), Ok(()));
        assert_eq!(
            cache.check_and_insert("a", "b", "j3", exp, 1_001),
            Err(ReplayRefusal::Full)
        );
        // Once expired, entries are pruned and new nonces fit again.
        assert_eq!(
            cache.check_and_insert("a", "b", "j3", exp + 1_000, exp + 1),
            Ok(())
        );
        assert_eq!(cache.len(exp + 1), 1);
    }

    #[test]
    fn parse_refuses_unknown_fields_double_credentials_and_legacy_shapes() {
        let base = serde_json::json!({
            "group_id": "33".repeat(32),
            "target": "22".repeat(32),
            "trace": "66".repeat(16),
            "request": {"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}},
            "caller_device_id": "11".repeat(32),
            "epoch": 1,
            "door": "page",
            "credential": {"kind":"page_grant","grant": {
                "v":1,"domain":PAGE_GRANT_DOMAIN,"group_id":"33".repeat(32),
                "caller":"11".repeat(32),"target":"22".repeat(32),"target_epoch":1,
                "scope":"tools_list","allow_destructive":false,"page_holder":"44".repeat(16),
                "iat_ms":1000,"exp_ms":1000+GRANT_TTL_MS,"jti":"55".repeat(16),
                "signature":"ab".repeat(64)
            }}
        });
        let parsed = parse_call_params(&base).expect("a shaped frame parses");
        assert_eq!(parsed.door, Door::Page);

        let mut unknown = base.clone();
        unknown["extra"] = serde_json::json!(true);
        assert_eq!(
            parse_call_params(&unknown).unwrap_err().code,
            "invalid_request"
        );

        let mut legacy = base.clone();
        legacy["grant"] = serde_json::json!({"grant":{}});
        assert_eq!(
            parse_call_params(&legacy).unwrap_err().code,
            "legacy_grant_refused"
        );

        let mut legacy_kind = base.clone();
        legacy_kind["credential"] = serde_json::json!({"kind":"console_grant","grant":{}});
        assert_eq!(
            parse_call_params(&legacy_kind).unwrap_err().code,
            "legacy_grant_refused"
        );

        let mut foreign_domain = base.clone();
        foreign_domain["credential"]["grant"]["domain"] =
            serde_json::json!("summrise-console-grant-v1");
        assert_eq!(
            parse_call_params(&foreign_domain).unwrap_err().code,
            "legacy_grant_refused"
        );

        let mut unknown_kind = base.clone();
        unknown_kind["credential"] = serde_json::json!({"kind":"mystery","value":"x"});
        assert_eq!(
            parse_call_params(&unknown_kind).unwrap_err().code,
            "unsupported_credential"
        );
    }
}
