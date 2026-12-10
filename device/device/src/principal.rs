//! Device-side verification of the portable principal credential (C1-3).
//!
//! This is the verifier only: a pure function over an injected context, the compiled-in workspace
//! root key and a replay log. It is not a door and not a second authorization system - C1-4 wires
//! the result into the one `summrise_core::auth::authorize` pass, and the one audit pair at the
//! callee stays the only call record. This module writes no audit row, holds no state beyond the
//! bounded replay log, and raises no epoch: a higher signed epoch is only *reported* to the caller,
//! which applies it with P3-4's pin API.
//!
//! The check order is the design's §5: shape/version, workspace-root signature, holder proof (with
//! the request binding it signs, when the door hands the request over), workspace pin, audience,
//! time, policy, epoch, role/service, proof freshness, replay. Nothing in
//! an assertion is believed before its root signature verifies, and every refusal is a fieldless
//! closed code that names no id, workspace, role, service or signature.
//!
//! C1-4 is the only caller, so the public surface is intentionally unused until that lane lands.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use summrise_core::grant::{CLOCK_SKEW_MS, MAX_EPOCH_CREDENTIAL_AGE_MS};
use summrise_protocol::{
    canonical_json, Audience, Policy, PrincipalAssertion, PrincipalCredential, Role, ServiceName,
    ASSERTION_VERSION, MAX_ASSERTION_TTL_MS, PROOF_VERSION,
};

/// The facts the caller injects: the workspace pin, the door being addressed and the local clock.
///
/// A pure context keeps the verifier testable without a device, a channel or a clock read. The pin
/// is a copy of P3-4's, never a live handle: verify cannot raise it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct AssertionContext<'a> {
    /// `(workspace hex, epoch floor)`, or `None` on a device that has not enrolled yet.
    pub(crate) workspace_pin: Option<(&'a str, u64)>,
    /// The proof's door: `mcp:<64 hex>`, `panel:<64 hex>`, `ops:<64 hex>` or `page:<32 hex>`.
    pub(crate) target: &'a str,
    /// The device's local clock, in Unix milliseconds.
    pub(crate) now_ms: u64,
    /// `SUMMRISE_C4_MAX_AGE=1`: hold an epoch-bearing assertion to the one maximum age.
    pub(crate) enforce_max_age: bool,
    /// `SUMMRISE_C4_EPOCH_CONFIRM=1`: an equal-epoch claim needs a pin a signed fact confirmed.
    pub(crate) enforce_confirm: bool,
    /// Whether a signed fact has confirmed the pin. Only read when `enforce_confirm` is set.
    pub(crate) pin_confirmed: bool,
}

/// What an assertion's signed epoch means against the caller's pin.
///
/// `Raised` is reported, not applied: only P3-4's pin API may move a device's floor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EpochOutcome {
    /// The claim equals the pin (or there is no pin to compare it with).
    Unchanged,
    /// The claim is a higher signed fact; the caller may raise the pin to it.
    Raised(u64),
    /// The claim predates the pinned epoch.
    Stale,
}

/// Compare a signed epoch with a pinned one without touching the pin.
pub(crate) fn epoch_outcome(claim_epoch: u64, pin: Option<(&str, u64)>) -> EpochOutcome {
    match pin {
        None => EpochOutcome::Unchanged,
        Some((_, pinned)) if claim_epoch < pinned => EpochOutcome::Stale,
        Some((_, pinned)) if claim_epoch > pinned => EpochOutcome::Raised(claim_epoch),
        Some(_) => EpochOutcome::Unchanged,
    }
}

/// Why a principal credential was refused. Closed and fieldless: no variant carries an id, a
/// workspace, a role, a service, a signature or a time back to a caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PrincipalRefusal {
    /// A version was present but is not a shape this build knows.
    UnsupportedVersion,
    /// A member is absent, mistyped or violates a bound.
    Malformed,
    /// The workspace root signature does not verify.
    BadSignature,
    /// The holder's proof signature does not verify.
    BadHolderProof,
    /// The proof names an assertion other than the one presented.
    HolderMismatch,
    /// The proof names a request other than the one this door is serving.
    RequestMismatch,
    /// This device has no workspace pin to check the claim against.
    Unpinned,
    /// The assertion is for another workspace.
    WorkspaceMismatch,
    /// The assertion or the proof is for another door.
    AudienceMismatch,
    /// The assertion's issue time is beyond the skew window.
    NotYetValid,
    /// The assertion has expired, even allowing for skew.
    Expired,
    /// The assertion is epoch-bearing and older than the one maximum credential age allows.
    CredentialAge,
    /// The assertion's epoch equals the pin, but no signed fact has confirmed that pin: a device
    /// that was offline during a bump holds a pin that may be behind, so an equal epoch proves
    /// nothing on its own.
    EpochUnconfirmed,
    /// The workspace policy does not allow this audience at this door.
    PolicyDenied,
    /// The assertion predates the pinned epoch.
    StaleEpoch,
    /// The principal's role cannot use this door.
    RoleDenied,
    /// The named service is outside the claim's `services` list.
    ServiceDenied,
    /// The proof is outside the freshness window.
    ProofExpired,
    /// This holder proof has already been admitted here.
    Replay,
}

impl PrincipalRefusal {
    /// The one closed code a caller may log or return; it never embeds a claim.
    pub(crate) fn code(self) -> &'static str {
        match self {
            PrincipalRefusal::UnsupportedVersion => "unsupported_version",
            PrincipalRefusal::Malformed => "malformed",
            PrincipalRefusal::BadSignature => "bad_signature",
            PrincipalRefusal::BadHolderProof => "bad_holder_proof",
            PrincipalRefusal::HolderMismatch => "holder_mismatch",
            PrincipalRefusal::RequestMismatch => "request_mismatch",
            PrincipalRefusal::Unpinned => "unpinned",
            PrincipalRefusal::WorkspaceMismatch => "workspace_mismatch",
            PrincipalRefusal::AudienceMismatch => "audience_mismatch",
            PrincipalRefusal::NotYetValid => "not_yet_valid",
            PrincipalRefusal::Expired => "expired",
            PrincipalRefusal::CredentialAge => "credential_age",
            PrincipalRefusal::EpochUnconfirmed => "epoch_unconfirmed",
            PrincipalRefusal::PolicyDenied => "policy_denied",
            PrincipalRefusal::StaleEpoch => "stale_epoch",
            PrincipalRefusal::RoleDenied => "role_denied",
            PrincipalRefusal::ServiceDenied => "service_denied",
            PrincipalRefusal::ProofExpired => "proof_expired",
            PrincipalRefusal::Replay => "replay",
        }
    }
}

impl fmt::Display for PrincipalRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            PrincipalRefusal::UnsupportedVersion => "unsupported principal credential version",
            PrincipalRefusal::Malformed => "malformed principal credential",
            PrincipalRefusal::BadSignature => "the workspace root signature does not verify",
            PrincipalRefusal::BadHolderProof => "the holder proof signature does not verify",
            PrincipalRefusal::HolderMismatch => "the holder proof is for another assertion",
            PrincipalRefusal::RequestMismatch => "the holder proof is for another request",
            PrincipalRefusal::Unpinned => "this device has no pinned workspace",
            PrincipalRefusal::WorkspaceMismatch => "the assertion is not for this workspace",
            PrincipalRefusal::AudienceMismatch => "the assertion is not for this door",
            PrincipalRefusal::NotYetValid => "the assertion is not valid yet",
            PrincipalRefusal::Expired => "the assertion has expired",
            PrincipalRefusal::CredentialAge => {
                "the assertion is older than the allowed maximum age"
            }
            PrincipalRefusal::EpochUnconfirmed => {
                "this device has not confirmed the console's epoch yet"
            }
            PrincipalRefusal::PolicyDenied => "the workspace policy refuses this audience",
            PrincipalRefusal::StaleEpoch => "the assertion predates this device's epoch",
            PrincipalRefusal::RoleDenied => "the principal's role cannot use this door",
            PrincipalRefusal::ServiceDenied => "the named service is not in the claim",
            PrincipalRefusal::ProofExpired => "the holder proof is outside the freshness window",
            PrincipalRefusal::Replay => "this holder proof has already been used",
        };
        f.write_str(message)
    }
}

impl std::error::Error for PrincipalRefusal {}

/// The verified identity the caller may feed into its single authorization pass.
///
/// These fields are for the caller, never for a refusal line: no id or role is written to an audit
/// row by this module. `epoch_outcome` is the signed fact the caller must apply itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AdmittedPrincipal {
    /// The 32-hex principal id, carried for the caller's subject construction.
    pub(crate) principal: String,
    /// The workspace-scoped role the root signed.
    pub(crate) role: Role,
    /// The optional service narrowing, when the assertion narrows at all.
    pub(crate) services: Option<Vec<ServiceName>>,
    /// The signed epoch, for the caller's pin decision and audit of the fact.
    pub(crate) grant_epoch: u64,
    /// The signed destructive consent; the existing rule 3 still asks on its own.
    pub(crate) allow_destructive: bool,
    /// The assertion's expiry, for the synthesized grant at the door.
    pub(crate) expires_at_ms: u64,
    /// The holder key, for the replay log's key and the caller's label.
    pub(crate) holder: String,
    /// The mint's correlation nonce.
    pub(crate) assertion_nonce: String,
    /// What the caller should do with the signed epoch; this verifier never raises a pin.
    pub(crate) epoch_outcome: EpochOutcome,
}

/// The most admitted holder proofs remembered. Same ceiling as the grant nonce log.
const REPLAY_LOG_CAP: usize = 4096;

/// The entry door's own ceiling: the brief's 8192, for the one door that serves a browser.
pub(crate) const ENTRY_REPLAY_CAP: usize = 8192;

/// One remembered proof: its `(holder, nonce)` key and the time its entry can be forgotten.
type SeenProof = ((String, String), u64);

/// Single-use holder proofs, keyed by `(holder, proof nonce)`, shared across cloned servers.
///
/// A proof is bound to a request, so an exact replay would run that request twice. The entry is
/// kept until the proof's issue time plus two skews, after which no fresh proof with that timestamp
/// could be admitted anyway (§5 step 10), so forgetting it cannot open a window.
#[derive(Clone, Debug)]
pub(crate) struct ReplayLog {
    seen: Arc<Mutex<VecDeque<SeenProof>>>,
    /// How many proofs this log remembers before the oldest is forgotten.
    capacity: usize,
}

impl Default for ReplayLog {
    fn default() -> Self {
        Self::with_capacity(REPLAY_LOG_CAP)
    }
}

impl ReplayLog {
    pub(crate) fn new() -> ReplayLog {
        ReplayLog::default()
    }

    /// A log with a caller-chosen bound (the entry door uses [`ENTRY_REPLAY_CAP`]).
    pub(crate) fn with_capacity(capacity: usize) -> ReplayLog {
        ReplayLog {
            seen: Arc::default(),
            capacity: capacity.max(1),
        }
    }

    /// Record one proof; `false` when that holder nonce is still remembered.
    pub(crate) fn first_use(
        &self,
        holder: &str,
        nonce: &str,
        issued_at_ms: u64,
        now_ms: u64,
    ) -> bool {
        let keep_until = issued_at_ms.saturating_add(2 * CLOCK_SKEW_MS as u64);
        let mut seen = self.seen.lock().expect("the principal replay log");
        seen.retain(|(_, expires)| *expires > now_ms);
        let key = (holder.to_owned(), nonce.to_owned());
        if seen.iter().any(|(known, _)| *known == key) {
            return false;
        }
        if seen.len() >= self.capacity {
            seen.pop_front();
        }
        seen.push_back((key, keep_until));
        true
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.seen.lock().expect("the principal replay log").len()
    }
}

/// Lowercase hex, the one spelling this wire writes.
fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

fn decode_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    if text.len() != N * 2
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return None;
    }
    let mut out = [0u8; N];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

/// The bytes the holder hashes to bind its proof to one assertion: the canonical claims, a newline
/// and the root's signature hex, as the design's §3 defines them.
pub(crate) fn assertion_hash(assertion: &PrincipalAssertion, signature_hex: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(assertion.canonical_message().as_bytes());
    hasher.update(b"\n");
    hasher.update(signature_hex.as_bytes());
    encode_hex(&hasher.finalize())
}

/// The request a holder proof is bound to, as the door serving it knows it.
///
/// A door hands over the request itself, never a hash it computed: the verifier hashes exactly the
/// bytes the design's §3 names, so a door cannot pass a hash that does not belong to the call it
/// runs. Each variant hashes what identifies the call, and nothing else - no correlation id, no
/// header value, no query secret.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RequestBinding<'a> {
    /// An MCP frame: the JSON-RPC request. `method` and `params` are hashed; `id` and `jsonrpc`
    /// are correlation, not the call, and an absent `params` is the JSON `null`.
    Mcp(&'a Value),
    /// A WebSocket handshake for the ops or panel door: the request path, with no query.
    WsOpen(&'a str),
    /// A page API call: the method, the path and the parsed body (nothing when there is none).
    PageApi {
        method: &'a str,
        path: &'a str,
        body: Option<&'a Value>,
    },
}

impl RequestBinding<'_> {
    /// The 64-hex lowercase hash the holder signs into `proof.request_hash`.
    pub(crate) fn hash(&self) -> String {
        let text = match self {
            RequestBinding::Mcp(request) => {
                let method = request.get("method").cloned().unwrap_or_default();
                let params = request.get("params").cloned().unwrap_or_default();
                canonical_json(json!({ "method": method, "params": params }))
            }
            RequestBinding::WsOpen(path) => format!("ws-open\n{path}"),
            RequestBinding::PageApi { method, path, body } => {
                let body = match body {
                    Some(body) => canonical_json((*body).clone()),
                    None => String::new(),
                };
                format!("{method}\n{path}\n{body}")
            }
        };
        let mut hasher = Sha256::new();
        hasher.update(text.as_bytes());
        encode_hex(&hasher.finalize())
    }
}

/// The id a door addresses, for audience matching. A page door carries a 32-hex page id.
fn door_id(target: &str) -> Option<&str> {
    let (door, id) = target.split_once(':')?;
    match door {
        "ops" | "panel" | "mcp" if id.len() == 64 => Some(id),
        "page" if id.len() == 32 => Some(id),
        _ => None,
    }
}

/// Whether the signed audience names this door. A service audience is for the MCP service door in
/// v1; the `services` claim is checked against that named service at step 9.
fn audience_matches(audience: &Audience, target: &str) -> bool {
    match audience {
        Audience::Workspace => true,
        Audience::Device(id) => door_id(target) == Some(id.as_str()),
        Audience::Service(_) => target.starts_with("mcp:"),
    }
}

/// Strict mode admits only an assertion narrowed to this exact device, never a workspace-wide
/// one (D5). A service audience does not narrow to a device either.
fn narrows_to_device(audience: &Audience, target: &str) -> bool {
    matches!(audience, Audience::Device(id) if door_id(target) == Some(id.as_str()))
}

/// A member may use a page door but cannot call a service (design §2).
fn is_service_door(target: &str) -> bool {
    target.starts_with("mcp:") || target.starts_with("service:")
}

/// Verify one credential against the compiled-in workspace root key.
///
/// Tests only: it presents no request, so no door may use it (see [`verify_with_key`]).
#[cfg(test)]
pub(crate) fn verify(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    replay: &ReplayLog,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    let key = crate::console::pinned_console_key().ok();
    verify_with_key(credential, ctx, replay, key.as_ref())
}

/// The verifier proper: one pass, with the trust root injected for tests and future rotation.
///
/// This entry point does not compare `proof.request_hash`, so it is compiled for the verifier's
/// own unit tests only: every door that presents a holder proof has the request in hand and calls
/// [`verify_with_key_for_request`], which compares the binding inside the same pass.
#[cfg(test)]
pub(crate) fn verify_with_key(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    replay: &ReplayLog,
    root_key: Option<&VerifyingKey>,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    verify_inner(credential, ctx, None, replay, root_key)
}

/// Verify one credential against the request it was presented with.
///
/// This is [`verify_with_key`] plus the binding the design's §8 replay analysis relies on: the
/// holder signed `request_hash` over exactly this request, so a captured fresh proof cannot be
/// forwarded with a different call. The comparison runs inside the same one pass - after the
/// holder signature, because the hash is signed, and before the replay log - so a mismatch is a
/// fieldless refusal that consumes no nonce, and the door still runs one verification and one
/// authorization pass.
pub(crate) fn verify_with_key_for_request(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    request: &RequestBinding<'_>,
    replay: &ReplayLog,
    root_key: Option<&VerifyingKey>,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    verify_inner(credential, ctx, Some(request), replay, root_key)
}

fn verify_inner(
    credential: &PrincipalCredential,
    ctx: AssertionContext<'_>,
    request: Option<&RequestBinding<'_>>,
    replay: &ReplayLog,
    root_key: Option<&VerifyingKey>,
) -> Result<AdmittedPrincipal, PrincipalRefusal> {
    let claims = &credential.assertion.assertion;
    let proof = &credential.proof.proof;

    // 1. Versions first: an unknown shape is never partially read. The wire types re-validate
    // every field on read; call them again here so a hand-built value cannot skip the bounds.
    if claims.v != ASSERTION_VERSION || proof.v != PROOF_VERSION {
        return Err(PrincipalRefusal::UnsupportedVersion);
    }
    claims.validate().map_err(|_| PrincipalRefusal::Malformed)?;
    proof.validate().map_err(|_| PrincipalRefusal::Malformed)?;

    // 2. Nothing in an assertion is believed until the workspace root's signature verifies.
    let root_bytes =
        decode_hex::<64>(&credential.assertion.signature).ok_or(PrincipalRefusal::BadSignature)?;
    let root_key = root_key.ok_or(PrincipalRefusal::BadSignature)?;
    root_key
        .verify_strict(
            claims.canonical_message().as_bytes(),
            &Signature::from_bytes(&root_bytes),
        )
        .map_err(|_| PrincipalRefusal::BadSignature)?;

    // 3. The holder key is part of what the root just signed; prove possession of it, and only
    // then compare the assertion hash the proof claims to bind.
    let holder_bytes = decode_hex::<32>(&claims.holder).ok_or(PrincipalRefusal::Malformed)?;
    let holder =
        VerifyingKey::from_bytes(&holder_bytes).map_err(|_| PrincipalRefusal::Malformed)?;
    if proof.assertion_hash != assertion_hash(claims, &credential.assertion.signature) {
        return Err(PrincipalRefusal::HolderMismatch);
    }
    let proof_bytes =
        decode_hex::<64>(&credential.proof.signature).ok_or(PrincipalRefusal::BadHolderProof)?;
    holder
        .verify_strict(
            proof.canonical_message().as_bytes(),
            &Signature::from_bytes(&proof_bytes),
        )
        .map_err(|_| PrincipalRefusal::BadHolderProof)?;

    // 3b. The proof is bound to one request: the holder signed the hash of the call this door is
    // serving, so a captured proof cannot authorize another one. The unbound entry point passes
    // None; a door carrying a holder proof must pass its request.
    if let Some(request) = request {
        if proof.request_hash != request.hash() {
            return Err(PrincipalRefusal::RequestMismatch);
        }
    }

    // 4. Workspace is a tenancy check; audience is not. No pin means no v1 assertion.
    let (pin_workspace, _) = ctx.workspace_pin.ok_or(PrincipalRefusal::Unpinned)?;
    if claims.workspace != pin_workspace {
        return Err(PrincipalRefusal::WorkspaceMismatch);
    }

    // 5. Both the proof's target and the signed audience must name this door.
    if proof.target != ctx.target || !audience_matches(&claims.audience, ctx.target) {
        return Err(PrincipalRefusal::AudienceMismatch);
    }

    // 6. Skew on both ends, and the max TTL re-checked so a buggy mint cannot stretch a claim.
    let skew = CLOCK_SKEW_MS as u64;
    if ctx.now_ms.saturating_add(skew) < claims.issued_at_ms {
        return Err(PrincipalRefusal::NotYetValid);
    }
    if ctx.now_ms.saturating_sub(skew) >= claims.expires_at_ms {
        return Err(PrincipalRefusal::Expired);
    }
    if claims.expires_at_ms.saturating_sub(claims.issued_at_ms) > MAX_ASSERTION_TTL_MS {
        return Err(PrincipalRefusal::Malformed);
    }
    // An epoch-bearing assertion claims the workspace's revocation state, so it may not be
    // older than the one maximum age allows, with the same skew as the expiry checks. A legacy
    // epoch-0 claim carries no revocation claim to outlive. The flag keeps today's bytes when off.
    if ctx.enforce_max_age
        && claims.grant_epoch != 0
        && ctx.now_ms.saturating_sub(claims.issued_at_ms) > MAX_EPOCH_CREDENTIAL_AGE_MS + skew
    {
        return Err(PrincipalRefusal::CredentialAge);
    }

    // 7. Policy can only restrict: strict refuses everything but this device's own audience.
    if claims.policy == Policy::Strict && !narrows_to_device(&claims.audience, ctx.target) {
        return Err(PrincipalRefusal::PolicyDenied);
    }

    // 8. Report the epoch outcome; only the caller may raise its own pin.
    let epoch_outcome = epoch_outcome(claims.grant_epoch, ctx.workspace_pin);
    if epoch_outcome == EpochOutcome::Stale {
        return Err(PrincipalRefusal::StaleEpoch);
    }
    // C4-5: an equal epoch is not proof that the pin is current while no signed fact has
    // confirmed it - a device that was offline during a bump holds a pin that may be behind.
    // A higher epoch is reported as Raised and the caller raises and confirms the pin to it.
    if ctx.enforce_confirm
        && claims.grant_epoch != 0
        && epoch_outcome == EpochOutcome::Unchanged
        && !ctx.pin_confirmed
    {
        return Err(PrincipalRefusal::EpochUnconfirmed);
    }

    // 9. Role and the signed service narrowing: the door's own capability check still runs in the
    // one `authorize` pass; this is the claim's default-deny ceiling, nothing more.
    if claims.role == Role::Member && is_service_door(ctx.target) {
        return Err(PrincipalRefusal::RoleDenied);
    }
    if let Audience::Service(name) = &claims.audience {
        if let Some(services) = &claims.services {
            if !services.iter().any(|service| service == name) {
                return Err(PrincipalRefusal::ServiceDenied);
            }
        }
    }

    // 10. A captured proof must not be fresh an hour later.
    if proof.issued_at_ms.abs_diff(ctx.now_ms) > skew {
        return Err(PrincipalRefusal::ProofExpired);
    }

    // 11. Last: one presentation of this holder nonce.
    if !replay.first_use(&claims.holder, &proof.nonce, proof.issued_at_ms, ctx.now_ms) {
        return Err(PrincipalRefusal::Replay);
    }

    Ok(AdmittedPrincipal {
        principal: claims.principal.clone(),
        role: claims.role,
        services: claims.services.clone(),
        grant_epoch: claims.grant_epoch,
        allow_destructive: claims.allow_destructive,
        expires_at_ms: claims.expires_at_ms,
        holder: claims.holder.clone(),
        assertion_nonce: claims.nonce.clone(),
        epoch_outcome,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use ed25519_dalek::{Signer, SigningKey};
    use summrise_core::grant::{canonical_message as grant_message, Grant, GrantEnvelope};
    use summrise_protocol::{
        AssertionEnvelope, AuthorityCredential, HolderProof, ProofEnvelope, ServiceName,
    };

    const ROOT_SEED: [u8; 32] = [0x11; 32];
    const HOLDER_SEED: [u8; 32] = [0x22; 32];
    const OTHER_SEED: [u8; 32] = [0x33; 32];
    const NOW: u64 = 1_700_000_000_000;

    fn encode(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn device() -> String {
        "ab".repeat(32)
    }

    fn other_device() -> String {
        "cd".repeat(32)
    }

    fn workspace() -> String {
        "07".repeat(16)
    }

    fn other_workspace() -> String {
        "08".repeat(16)
    }

    fn assertion(holder: &str, audience: Audience) -> PrincipalAssertion {
        PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: workspace(),
            principal: "00".repeat(16),
            role: Role::Operator,
            services: None,
            grant_epoch: 1,
            issued_at_ms: NOW - 1_000,
            expires_at_ms: NOW + 60_000,
            audience,
            policy: Policy::Open,
            holder: holder.to_owned(),
            allow_destructive: false,
            nonce: "aa".repeat(16),
        }
    }

    fn proof(target: &str) -> HolderProof {
        HolderProof {
            v: PROOF_VERSION,
            assertion_hash: "00".repeat(32),
            nonce: "bb".repeat(16),
            issued_at_ms: NOW,
            target: target.to_owned(),
            request_hash: "cc".repeat(32),
        }
    }

    fn signed(
        root: &SigningKey,
        holder: &SigningKey,
        claims: PrincipalAssertion,
        body: HolderProof,
    ) -> PrincipalCredential {
        let root_sig = encode(&root.sign(claims.canonical_message().as_bytes()).to_bytes());
        let mut body = body;
        body.assertion_hash = assertion_hash(&claims, &root_sig);
        let holder_sig = encode(&holder.sign(body.canonical_message().as_bytes()).to_bytes());
        PrincipalCredential {
            assertion: AssertionEnvelope {
                assertion: claims,
                signature: root_sig,
            },
            proof: ProofEnvelope {
                proof: body,
                signature: holder_sig,
            },
        }
    }

    fn resign_proof(credential: &mut PrincipalCredential, holder: &SigningKey) {
        let signature = encode(
            &holder
                .sign(credential.proof.proof.canonical_message().as_bytes())
                .to_bytes(),
        );
        credential.proof.signature = signature;
    }

    fn context<'a>(
        pin: Option<(&'a str, u64)>,
        target: &'a str,
        now_ms: u64,
    ) -> AssertionContext<'a> {
        AssertionContext {
            workspace_pin: pin,
            target,
            now_ms,
            enforce_max_age: false,
            enforce_confirm: false,
            pin_confirmed: false,
        }
    }

    /// The same context with the C4 maximum-age read turned on.
    fn context_enforcing<'a>(
        pin: Option<(&'a str, u64)>,
        target: &'a str,
        now_ms: u64,
    ) -> AssertionContext<'a> {
        AssertionContext {
            enforce_max_age: true,
            ..context(pin, target, now_ms)
        }
    }

    /// The same context with the C4-5 equal-epoch read turned on and the pin unconfirmed.
    fn context_unconfirmed<'a>(
        pin: Option<(&'a str, u64)>,
        target: &'a str,
        now_ms: u64,
    ) -> AssertionContext<'a> {
        AssertionContext {
            enforce_confirm: true,
            ..context(pin, target, now_ms)
        }
    }

    /// The same context with the pin confirmed by a signed fact.
    fn context_confirmed<'a>(
        pin: Option<(&'a str, u64)>,
        target: &'a str,
        now_ms: u64,
    ) -> AssertionContext<'a> {
        AssertionContext {
            enforce_confirm: true,
            pin_confirmed: true,
            ..context(pin, target, now_ms)
        }
    }

    fn valid(target: &str) -> (PrincipalCredential, SigningKey, SigningKey) {
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let holder = SigningKey::from_bytes(&HOLDER_SEED);
        let audience = Audience::Device(target.split_once(':').expect("a door").1.to_owned());
        let claims = assertion(&encode(holder.verifying_key().as_bytes()), audience);
        let credential = signed(&root, &holder, claims, proof(target));
        (credential, root, holder)
    }

    fn pinned() -> (String, u64) {
        (workspace(), 1)
    }

    #[test]
    fn a_root_signed_assertion_with_a_holder_proof_is_admitted() {
        let target = format!("ops:{}", device());
        let (credential, root, _holder) = valid(&target);
        let (workspace, epoch) = pinned();
        let admitted = verify_with_key(
            &credential,
            context(Some((&workspace, epoch)), &target, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .expect("a valid principal credential");
        assert_eq!(admitted.principal, "00".repeat(16));
        assert_eq!(admitted.role, Role::Operator);
        assert_eq!(admitted.services, None);
        assert_eq!(admitted.grant_epoch, 1);
        assert!(!admitted.allow_destructive);
        assert_eq!(admitted.expires_at_ms, NOW + 60_000);
        assert_eq!(
            admitted.holder,
            encode(
                SigningKey::from_bytes(&HOLDER_SEED)
                    .verifying_key()
                    .as_bytes()
            )
        );
        assert_eq!(admitted.assertion_nonce, "aa".repeat(16));
        assert_eq!(admitted.epoch_outcome, EpochOutcome::Unchanged);
    }

    #[test]
    fn an_assertion_signed_by_another_key_is_refused() {
        let target = format!("ops:{}", device());
        let (credential, _root, _holder) = valid(&target);
        let other = SigningKey::from_bytes(&OTHER_SEED);
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&other.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::BadSignature)
        );
    }

    #[test]
    fn a_tampered_claim_breaks_the_signature() {
        let target = format!("ops:{}", device());
        let (mut credential, root, _holder) = valid(&target);
        credential.assertion.assertion.role = Role::Admin;
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::BadSignature)
        );
    }

    #[test]
    fn a_tampered_canonical_request_hash_is_refused() {
        let target = format!("ops:{}", device());
        let (mut credential, root, _holder) = valid(&target);
        // The request hash is inside the holder's canonical message: changing it after signing
        // breaks the proof even though the root-signed assertion remains intact.
        credential.proof.proof.request_hash = "44".repeat(32);
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::BadHolderProof)
        );
    }

    #[test]
    fn a_proof_for_one_request_is_refused_for_another_and_accepted_for_its_own() {
        let target = format!("mcp:{}", device());
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let holder = SigningKey::from_bytes(&HOLDER_SEED);
        let claims = assertion(
            &encode(holder.verifying_key().as_bytes()),
            Audience::Device(device()),
        );
        let first = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": {} }
        });
        let second = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "files.read", "arguments": { "path": "notes.md" } }
        });
        let mut body = proof(&target);
        body.request_hash = RequestBinding::Mcp(&first).hash();
        let credential = signed(&root, &holder, claims, body);
        let (workspace, epoch) = pinned();
        let ctx = context(Some((&workspace, epoch)), &target, NOW);
        let replay = ReplayLog::new();
        // The captured proof names the first request; the door is serving the second.
        assert_eq!(
            verify_with_key_for_request(
                &credential,
                ctx,
                &RequestBinding::Mcp(&second),
                &replay,
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::RequestMismatch)
        );
        assert_eq!(
            replay.len(),
            0,
            "a request mismatch must not burn the proof's nonce"
        );
        // The request it was made for is admitted, once.
        assert!(verify_with_key_for_request(
            &credential,
            ctx,
            &RequestBinding::Mcp(&first),
            &replay,
            Some(&root.verifying_key()),
        )
        .is_ok());
        assert_eq!(
            verify_with_key_for_request(
                &credential,
                ctx,
                &RequestBinding::Mcp(&first),
                &replay,
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::Replay)
        );
    }

    #[test]
    fn the_mcp_request_hash_is_canonical_json_of_method_and_params() {
        // A handwritten canonical spelling: keys sorted, no whitespace, only method+params.
        let expected = encode(&Sha256::digest(
            br#"{"method":"tools/call","params":{"arguments":{"a":1,"b":2},"name":"state.get"}}"#,
        ));
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": { "b": 2, "a": 1 } }
        });
        assert_eq!(RequestBinding::Mcp(&request).hash(), expected);
        // The wire's insertion order does not matter: canonicalization sorts it.
        let reordered = serde_json::json!({
            "params": { "arguments": { "a": 1, "b": 2 }, "name": "state.get" },
            "method": "tools/call"
        });
        assert_eq!(RequestBinding::Mcp(&reordered).hash(), expected);
        // One changed argument is a different request, so a proof cannot ride it.
        let tampered = serde_json::json!({
            "method": "tools/call",
            "params": { "name": "state.get", "arguments": { "b": 2, "a": 3 } }
        });
        assert_ne!(RequestBinding::Mcp(&tampered).hash(), expected);
    }

    #[test]
    fn the_ops_and_page_request_hashes_follow_the_design() {
        let sha = |text: &str| encode(&Sha256::digest(text.as_bytes()));
        assert_eq!(
            RequestBinding::WsOpen("/ops/frames").hash(),
            sha("ws-open\n/ops/frames")
        );
        assert_eq!(
            RequestBinding::PageApi {
                method: "GET",
                path: "/api/activity",
                body: None,
            }
            .hash(),
            sha("GET\n/api/activity\n")
        );
        let body = serde_json::json!({ "b": [2, 1], "a": true });
        assert_eq!(
            RequestBinding::PageApi {
                method: "POST",
                path: "/api/activity",
                body: Some(&body),
            }
            .hash(),
            sha("POST\n/api/activity\n{\"a\":true,\"b\":[2,1]}")
        );
    }

    #[test]
    fn a_proof_for_another_assertion_is_refused() {
        let target = format!("ops:{}", device());
        let (mut credential, root, holder) = valid(&target);
        credential.proof.proof.assertion_hash = "44".repeat(32);
        resign_proof(&mut credential, &holder);
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::HolderMismatch)
        );
    }

    #[test]
    fn a_proof_signed_by_another_holder_key_is_refused() {
        let target = format!("ops:{}", device());
        let (mut credential, root, _holder) = valid(&target);
        let other = SigningKey::from_bytes(&OTHER_SEED);
        // The assertion names the real holder, but the proof is signed by another key.
        resign_proof(&mut credential, &other);
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::BadHolderProof)
        );
    }

    #[test]
    fn a_workspace_that_is_not_the_pin_is_refused_with_no_name() {
        let target = format!("ops:{}", device());
        let (credential, root, _holder) = valid(&target);
        let (other, epoch) = (other_workspace(), 1);
        let refusal = verify_with_key(
            &credential,
            context(Some((&other, epoch)), &target, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .expect_err("a different workspace is refused");
        assert_eq!(refusal, PrincipalRefusal::WorkspaceMismatch);
        assert!(!format!("{refusal}{}", refusal.code()).contains(&workspace()));
        assert!(!format!("{refusal}{}", refusal.code()).contains(&other));
    }

    #[test]
    fn an_unpinned_device_refuses_an_assertion() {
        let target = format!("ops:{}", device());
        let (credential, root, _holder) = valid(&target);
        assert_eq!(
            verify_with_key(
                &credential,
                context(None, &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::Unpinned)
        );
    }

    #[test]
    fn an_audience_for_another_device_is_refused() {
        let target = format!("ops:{}", device());
        let (_credential, root, holder) = valid(&target);
        let other_audience = Audience::Device(other_device());
        let claims = assertion(&encode(holder.verifying_key().as_bytes()), other_audience);
        let other_credential = signed(&root, &holder, claims, proof(&target));
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &other_credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::AudienceMismatch)
        );
    }

    #[test]
    fn a_proof_for_another_target_is_refused() {
        let target = format!("ops:{}", device());
        let (mut credential, root, holder) = valid(&target);
        credential.proof.proof.target = format!("mcp:{}", other_device());
        resign_proof(&mut credential, &holder);
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::AudienceMismatch)
        );
    }

    #[test]
    fn an_expired_assertion_is_refused_and_the_skew_does_not_revive_it() {
        let target = format!("ops:{}", device());
        let (credential, root, holder) = valid(&target);
        let mut claims = credential.assertion.assertion.clone();
        claims.expires_at_ms = NOW - CLOCK_SKEW_MS as u64 - 1;
        claims.issued_at_ms = claims.expires_at_ms - 1_000;
        let expired = signed(&root, &holder, claims, proof(&target));
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &expired,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::Expired)
        );
    }

    #[test]
    fn an_assertion_longer_than_the_max_ttl_is_refused() {
        let target = format!("ops:{}", device());
        let (credential, root, holder) = valid(&target);
        let mut claims = credential.assertion.assertion.clone();
        claims.expires_at_ms = claims.issued_at_ms + MAX_ASSERTION_TTL_MS + 1;
        let too_long = signed(&root, &holder, claims, proof(&target));
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &too_long,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::Malformed)
        );
    }

    #[test]
    fn a_not_yet_valid_assertion_is_refused_beyond_the_skew() {
        let target = format!("ops:{}", device());
        let (credential, root, holder) = valid(&target);
        let mut claims = credential.assertion.assertion.clone();
        claims.issued_at_ms = NOW + CLOCK_SKEW_MS as u64 + 1;
        claims.expires_at_ms = claims.issued_at_ms + 60_000;
        let future = signed(&root, &holder, claims, proof(&target));
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &future,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::NotYetValid)
        );
    }

    #[test]
    fn a_stale_epoch_is_refused_and_a_higher_one_raises() {
        let target = format!("ops:{}", device());
        let (credential, root, holder) = valid(&target);
        let (workspace, epoch) = (workspace(), 5);
        let stale_claims = PrincipalAssertion {
            grant_epoch: 4,
            ..credential.assertion.assertion.clone()
        };
        let stale = signed(&root, &holder, stale_claims, proof(&target));
        assert_eq!(
            verify_with_key(
                &stale,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::StaleEpoch)
        );
        let higher_claims = PrincipalAssertion {
            grant_epoch: 7,
            ..credential.assertion.assertion.clone()
        };
        let higher = signed(&root, &holder, higher_claims, proof(&target));
        let admitted = verify_with_key(
            &higher,
            context(Some((&workspace, epoch)), &target, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .expect("a higher signed epoch");
        assert_eq!(admitted.epoch_outcome, EpochOutcome::Raised(7));
        assert_eq!(
            epoch, 5,
            "the caller keeps its own pin; verify never raises it"
        );
    }

    #[test]
    fn an_epoch_below_the_pin_is_reported_as_stale_without_moving_it() {
        let (workspace, epoch) = (workspace(), 9);
        assert_eq!(
            epoch_outcome(8, Some((&workspace, epoch))),
            EpochOutcome::Stale
        );
        assert_eq!(
            epoch_outcome(9, Some((&workspace, epoch))),
            EpochOutcome::Unchanged
        );
        assert_eq!(
            epoch_outcome(10, Some((&workspace, epoch))),
            EpochOutcome::Raised(10)
        );
        assert_eq!(epoch_outcome(1, None), EpochOutcome::Unchanged);
        assert_eq!(
            epoch, 9,
            "the pin is the caller's; this module only compares it"
        );
    }

    #[test]
    fn an_equal_epoch_assertion_is_refused_before_confirmation_and_admitted_after() {
        let target = format!("ops:{}", device());
        let (credential, root, _holder) = valid(&target);
        let (workspace, epoch) = pinned();
        // The pin seeded from the enrollment credential is a floor: no signed fact confirmed it.
        assert_eq!(
            verify_with_key(
                &credential,
                context_unconfirmed(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::EpochUnconfirmed)
        );
        // The same credential is admitted once the console's control fact confirmed the pin.
        let admitted = verify_with_key(
            &credential,
            context_confirmed(Some((&workspace, epoch)), &target, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .expect("a confirmed pin admits an equal epoch");
        assert_eq!(admitted.epoch_outcome, EpochOutcome::Unchanged);
        // The flag off keeps today's admission, confirmation or not.
        assert!(verify_with_key(
            &credential,
            context(Some((&workspace, epoch)), &target, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .is_ok());
    }

    #[test]
    fn a_member_is_refused_at_the_service_door() {
        let target = format!("mcp:{}", device());
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let holder = SigningKey::from_bytes(&HOLDER_SEED);
        let claims = PrincipalAssertion {
            role: Role::Member,
            audience: Audience::Workspace,
            ..assertion(
                &encode(holder.verifying_key().as_bytes()),
                Audience::Workspace,
            )
        };
        let credential = signed(&root, &holder, claims, proof(&target));
        let (workspace, epoch) = pinned();
        let refusal = verify_with_key(
            &credential,
            context(Some((&workspace, epoch)), &target, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .err();
        assert_eq!(refusal, Some(PrincipalRefusal::RoleDenied));
        let panel = format!("panel:{}", device());
        let panel_proof = proof(&panel);
        let panel_credential = signed(
            &root,
            &holder,
            credential.assertion.assertion.clone(),
            panel_proof,
        );
        assert!(verify_with_key(
            &panel_credential,
            context(Some((&workspace, epoch)), &panel, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .is_ok());
    }

    #[test]
    fn a_service_outside_the_claim_is_refused_and_an_absent_claim_admits() {
        let target = format!("mcp:{}", device());
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let holder = SigningKey::from_bytes(&HOLDER_SEED);
        let holder_hex = encode(holder.verifying_key().as_bytes());
        let (workspace, epoch) = pinned();
        let mut claims = assertion(
            &holder_hex,
            Audience::Service(ServiceName::parse("files").unwrap()),
        );
        claims.services = Some(vec![ServiceName::parse("memory").unwrap()]);
        let narrowed = signed(&root, &holder, claims, proof(&target));
        assert_eq!(
            verify_with_key(
                &narrowed,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::ServiceDenied)
        );
        let unbounded = signed(
            &root,
            &holder,
            assertion(
                &holder_hex,
                Audience::Service(ServiceName::parse("files").unwrap()),
            ),
            proof(&target),
        );
        assert!(verify_with_key(
            &unbounded,
            context(Some((&workspace, epoch)), &target, NOW),
            &ReplayLog::new(),
            Some(&root.verifying_key()),
        )
        .is_ok());
    }

    #[test]
    fn a_strict_workspace_refuses_a_workspace_audience() {
        let target = format!("ops:{}", device());
        let (credential, root, holder) = valid(&target);
        let mut claims = credential.assertion.assertion.clone();
        claims.policy = Policy::Strict;
        claims.audience = Audience::Workspace;
        let strict = signed(&root, &holder, claims, proof(&target));
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &strict,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::PolicyDenied)
        );
    }

    #[test]
    fn a_proof_outside_the_freshness_window_is_refused() {
        let target = format!("ops:{}", device());
        let (credential, root, holder) = valid(&target);
        let mut body = credential.proof.proof.clone();
        body.issued_at_ms = NOW - CLOCK_SKEW_MS as u64 - 1;
        let stale = signed(&root, &holder, credential.assertion.assertion.clone(), body);
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &stale,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::ProofExpired)
        );
    }

    #[test]
    fn a_replayed_proof_is_refused_once_and_forgotten_after_its_window() {
        let target = format!("ops:{}", device());
        let (credential, root, holder) = valid(&target);
        let (workspace, epoch) = pinned();
        let replay = ReplayLog::new();
        let ctx = context(Some((&workspace, epoch)), &target, NOW);
        assert!(verify_with_key(&credential, ctx, &replay, Some(&root.verifying_key()),).is_ok());
        assert_eq!(
            verify_with_key(&credential, ctx, &replay, Some(&root.verifying_key()),).err(),
            Some(PrincipalRefusal::Replay)
        );
        // A fresh proof with the same nonce after the log's window is a new presentation: the
        // entry has been pruned even though the nonce is unchanged.
        let later = NOW + 2 * CLOCK_SKEW_MS as u64 + 1;
        let mut claims = credential.assertion.assertion.clone();
        claims.issued_at_ms = later - 1_000;
        claims.expires_at_ms = later + 60_000;
        let mut body = proof(&target);
        body.issued_at_ms = later;
        let fresh = signed(&root, &holder, claims, body);
        assert!(verify_with_key(
            &fresh,
            context(Some((&workspace, epoch)), &target, later),
            &replay,
            Some(&root.verifying_key()),
        )
        .is_ok());
    }

    #[test]
    fn the_replay_log_is_bounded() {
        let replay = ReplayLog::new();
        for index in 0u64..4_100 {
            assert!(replay.first_use(&encode(&index.to_be_bytes()), "bb", NOW, NOW));
        }
        assert!(replay.len() <= 4_096);
    }

    #[test]
    fn every_refusal_has_a_distinct_code_and_no_id() {
        let refusals = [
            PrincipalRefusal::UnsupportedVersion,
            PrincipalRefusal::Malformed,
            PrincipalRefusal::BadSignature,
            PrincipalRefusal::BadHolderProof,
            PrincipalRefusal::HolderMismatch,
            PrincipalRefusal::RequestMismatch,
            PrincipalRefusal::Unpinned,
            PrincipalRefusal::WorkspaceMismatch,
            PrincipalRefusal::AudienceMismatch,
            PrincipalRefusal::NotYetValid,
            PrincipalRefusal::Expired,
            PrincipalRefusal::PolicyDenied,
            PrincipalRefusal::StaleEpoch,
            PrincipalRefusal::RoleDenied,
            PrincipalRefusal::ServiceDenied,
            PrincipalRefusal::ProofExpired,
            PrincipalRefusal::Replay,
        ];
        let mut codes = std::collections::BTreeSet::new();
        for refusal in refusals {
            assert!(codes.insert(refusal.code()), "codes must be distinct");
            let text = format!("{} {}", refusal, refusal.code());
            for secret in [
                workspace(),
                other_workspace(),
                "00".repeat(16),
                "aa".repeat(16),
                "bb".repeat(16),
                "cc".repeat(32),
                device(),
                other_device(),
                "admin".to_owned(),
            ] {
                assert!(!text.contains(&secret), "a refusal leaks {secret}: {text}");
            }
        }
    }

    #[test]
    fn a_grant_signature_does_not_verify_as_an_assertion() {
        let target = format!("ops:{}", device());
        let (mut credential, root, _holder) = valid(&target);
        let grant = Grant {
            device_id: device(),
            tools: vec!["files.read".to_owned()],
            expires_at_ms: NOW + 60_000,
            allow_destructive: false,
            nonce: "aa".repeat(16),
            grant_epoch: 1,
        };
        credential.assertion.signature =
            encode(&root.sign(grant_message(&grant).as_bytes()).to_bytes());
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::BadSignature)
        );
    }

    #[test]
    fn an_unknown_version_is_refused_whole() {
        let target = format!("ops:{}", device());
        let (mut credential, root, holder) = valid(&target);
        credential.assertion.assertion.v = 2;
        let (workspace, epoch) = pinned();
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::UnsupportedVersion)
        );
        credential = valid(&target).0;
        credential.proof.proof.v = 2;
        resign_proof(&mut credential, &holder);
        assert_eq!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::UnsupportedVersion)
        );
    }

    #[test]
    fn the_legacy_dual_read_is_unchanged_by_the_principal_path() {
        let grant = Grant {
            device_id: device(),
            tools: vec!["files.read".to_owned()],
            expires_at_ms: NOW + 60_000,
            allow_destructive: false,
            nonce: String::new(),
            grant_epoch: 0,
        };
        let grant_value = serde_json::to_value(GrantEnvelope {
            grant,
            signature: "00".repeat(64),
        })
        .expect("a grant envelope");
        let token_value = serde_json::json!({
            "token_id": "tk-1",
            "device_id": device(),
            "scopes": ["files.read"],
            "allow_destructive": false,
        });
        assert!(matches!(
            AuthorityCredential::from_value(&serde_json::json!({"grant": grant_value})),
            Ok(Some(AuthorityCredential::Grant(_)))
        ));
        assert!(matches!(
            AuthorityCredential::from_value(&serde_json::json!({"token": token_value})),
            Ok(Some(AuthorityCredential::Token(_)))
        ));
        assert!(matches!(
            AuthorityCredential::from_value(&serde_json::json!({})),
            Ok(None)
        ));
        let target = format!("ops:{}", device());
        let (credential, _root, _holder) = valid(&target);
        let principal = credential.to_value();
        assert!(matches!(
            AuthorityCredential::from_value(&serde_json::json!({"principal": principal})),
            Ok(Some(AuthorityCredential::Principal(_)))
        ));
        assert_eq!(
            AuthorityCredential::from_value(
                &serde_json::json!({"principal": credential.to_value(), "grant": {}})
            )
            .err(),
            Some(summrise_protocol::PrincipalWireError::Malformed)
        );
    }

    /// A credential whose assertion was issued `age_ms` ago and is still unexpired.
    fn aged(target: &str, age_ms: u64) -> (PrincipalCredential, SigningKey, SigningKey) {
        let root = SigningKey::from_bytes(&ROOT_SEED);
        let holder = SigningKey::from_bytes(&HOLDER_SEED);
        let mut claims = valid(target).0.assertion.assertion;
        claims.issued_at_ms = NOW - age_ms;
        // Still unexpired, and its own TTL stays inside the assertion cap.
        claims.expires_at_ms = NOW + 60_000;
        let credential = signed(&root, &holder, claims, proof(target));
        (credential, root, holder)
    }

    #[test]
    fn an_assertion_older_than_the_max_is_refused_even_if_unexpired() {
        let target = format!("ops:{}", device());
        let (workspace, epoch) = pinned();
        let (credential, root, _holder) = aged(
            &target,
            MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64 + 1,
        );
        assert!(
            credential.assertion.assertion.expires_at_ms > NOW,
            "the assertion is unexpired: only its age can refuse it"
        );
        assert_eq!(
            verify_with_key(
                &credential,
                context_enforcing(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::CredentialAge)
        );
    }

    #[test]
    fn the_assertion_age_boundary_is_the_max_plus_skew() {
        let target = format!("ops:{}", device());
        let (workspace, epoch) = pinned();
        let boundary = MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64;
        let (at, root, _holder) = aged(&target, boundary);
        assert_eq!(
            verify_with_key(
                &at,
                context_enforcing(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .map(|admitted| admitted.grant_epoch),
            Ok(1),
            "at the boundary the assertion is admitted"
        );
        let (past, root, _holder) = aged(&target, boundary + 1);
        assert_eq!(
            verify_with_key(
                &past,
                context_enforcing(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .err(),
            Some(PrincipalRefusal::CredentialAge),
            "one millisecond past it is refused"
        );
    }

    #[test]
    fn the_age_refusal_is_typed_and_names_no_id() {
        let refusal = PrincipalRefusal::CredentialAge;
        assert_eq!(refusal.code(), "credential_age");
        let message = refusal.to_string();
        assert!(!message.contains(&device()), "no device id in the answer");
        assert!(
            !message.contains(&workspace()),
            "no workspace id in the answer"
        );
    }

    #[test]
    fn the_flag_off_path_is_byte_identical() {
        let target = format!("ops:{}", device());
        let (workspace, epoch) = pinned();
        let (credential, root, _holder) = aged(
            &target,
            MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64 + 1,
        );
        assert!(
            verify_with_key(
                &credential,
                context(Some((&workspace, epoch)), &target, NOW),
                &ReplayLog::new(),
                Some(&root.verifying_key()),
            )
            .is_ok(),
            "with the flag off the verifier admits exactly what it admitted before"
        );
    }
}
