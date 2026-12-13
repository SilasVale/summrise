//! A remote frame and the grant it carries, admitted once for every transport.
//!
//! Two transports deliver the same frame — the console's outbound WebSocket and a mesh channel —
//! and both must reach the same decision about it: the signature against the console key compiled
//! into this device, the device the grant names, its expiry with the clock-skew allowance, and the
//! tool a `tools/call` asks for. The decision lives here, in one function, so a rule fixed on one
//! transport cannot stay broken on the other.
//!
//! The frame is `{"id","mcp":{...},"grant":{"grant":{...},"signature":"..."}}`, exactly what the
//! console sends, and the device answers `{"id","result"|"error"}`. The grant is optional here so
//! that a frame which carries none is a typed refusal the caller can audit, rather than a frame
//! that cannot be correlated with its answer.

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::{json, Value};

use summrise_protocol::route::{RouteError, RouteGrantEnvelope};
pub(crate) use summrise_protocol::{
    Frame as RemoteFrame, GrantEnvelope, PrincipalCredential, TokenScope, MAX_CREDENTIAL_BYTES,
};

use summrise_core::grant::{self, CLOCK_SKEW_MS, MAX_EPOCH_CREDENTIAL_AGE_MS};
use summrise_mesh::keys::hex_decode;

/// The JSON-RPC code a refusal that happened before the request could run answers with.
///
/// It is the console's own code for "not authorized", and the mesh answers the same one: the
/// caller's fix is the same either way — a grant that names this device and covers the tool.
pub(crate) const GRANT_REFUSAL_CODE: i32 = -32001;

/// The shared operator identity (C3): every door reads the principal credential
/// (`x-summrise-principal-credential` header and the MCP frame member) and verifies it in the
/// one admission pass by default, so the same operator session is admitted at any device's
/// door without per-boot opt-in. Only an explicit `SUMMRISE_C1_VERIFY=0` turns verification
/// off — the deployment rollback lever, so a bad pin can be backed out without a release.
/// When no principal is presented the legacy token/grant paths are untouched.
pub(crate) fn c1_verify_enabled() -> bool {
    c1_verify_from(std::env::var("SUMMRISE_C1_VERIFY").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn c1_verify_from(value: Option<&str>) -> bool {
    value != Some("0")
}

/// The documented P5 callee flag. `1` reads a mesh frame's optional `route` member and binds it
/// inside the one admission pass; anything else ignores the member, exactly as a device that
/// predates P5 does.
pub(crate) fn p5_mesh_enabled() -> bool {
    p5_mesh_from(std::env::var("SUMMRISE_P5_MESH").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn p5_mesh_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// The documented C4 flag. `1` bounds the age of every epoch-bearing credential this device
/// admits; anything else leaves today's byte-for-byte admission in place.
pub(crate) fn c4_max_age_enabled() -> bool {
    max_age_enabled_from(std::env::var("SUMMRISE_C4_MAX_AGE").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn max_age_enabled_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// The one maximum-age check both grant doors share, with the flag passed in.
///
/// An epoch-bearing credential claims the workspace's revocation state. The console never mints
/// one with more than [`MAX_EPOCH_CREDENTIAL_AGE_MS`] of life, so a remaining life beyond that
/// plus the clock skew proves it was minted outside the rule, and it is refused. The allowance
/// is the same skew every expiry check uses; that is why the residual for a device that never
/// learns a signed fact is the max plus the skew. A legacy epoch-0 grant is untouched: it makes
/// no revocation claim to outlive.
pub(crate) fn admit_max_age_with(
    grant_epoch: u64,
    remaining_ms: u64,
    enforce: bool,
) -> Result<(), GrantRefusal> {
    if !enforce || grant_epoch == 0 {
        return Ok(());
    }
    if remaining_ms > MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64 {
        return Err(GrantRefusal::CredentialAge);
    }
    Ok(())
}

/// [`admit_max_age_with`] under the device's flag.
pub(crate) fn admit_max_age(grant_epoch: u64, remaining_ms: u64) -> Result<(), GrantRefusal> {
    admit_max_age_with(grant_epoch, remaining_ms, c4_max_age_enabled())
}

/// The documented C4-5 flag. `1` refuses an equal-epoch credential while the device's pin is
/// unconfirmed; anything else leaves today's admission in place.
pub(crate) fn c4_epoch_confirm_enabled() -> bool {
    epoch_confirm_from(std::env::var("SUMMRISE_C4_EPOCH_CONFIRM").ok().as_deref())
}

/// The flag's value as one pure decision, so a test never mutates the process environment.
fn epoch_confirm_from(value: Option<&str>) -> bool {
    value == Some("1")
}

/// Why a frame was refused before the request could run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrantRefusal {
    /// The frame carries no grant at all.
    NoGrant,
    /// The signature is absent, malformed, or not the pinned console key's.
    BadSignature,
    /// The grant is authentic but names a different device.
    DeviceMismatch,
    /// The grant is authentic but has expired, even allowing for clock skew.
    Expired,
    /// The grant is authentic and live, but does not cover the tool the request names.
    ToolNotCovered,
    /// The grant is authentic and live, and this device has already admitted it. A captured frame
    /// run twice is two side effects from one consent, which is what the nonce exists to stop.
    Replay,
    /// The grant predates the epoch this device pinned from a signed control fact.
    StaleEpoch,
    /// The grant is epoch-bearing and older than the one maximum credential age allows.
    CredentialAge,
    /// The grant's epoch equals the pin, but no signed fact has confirmed that pin yet: the
    /// device may have missed a bump while it was offline, so an equal epoch proves nothing.
    EpochUnconfirmed,
    /// The principal credential was refused; the closed code is the only detail that may escape.
    PrincipalDenied(&'static str),
    /// The route binding was refused; the closed route code is the only detail that may escape.
    Route(RouteError),
    /// The channel's peer is named in the console's signed revocation snapshot.
    PeerRevoked,
}

impl GrantRefusal {
    /// The closed-set name the audit line records.
    pub(crate) fn error_kind(self) -> &'static str {
        match self {
            GrantRefusal::NoGrant => "no_grant",
            GrantRefusal::BadSignature => "bad_grant",
            GrantRefusal::DeviceMismatch => "grant_device_mismatch",
            GrantRefusal::Expired => "grant_expired",
            GrantRefusal::ToolNotCovered => "tool_not_covered",
            GrantRefusal::Replay => "replay",
            GrantRefusal::StaleEpoch => "stale_epoch",
            GrantRefusal::CredentialAge => "credential_age",
            GrantRefusal::EpochUnconfirmed => "epoch_unconfirmed",
            GrantRefusal::PrincipalDenied(_) => "principal_denied",
            GrantRefusal::Route(error) => match error {
                RouteError::UnsupportedVersion | RouteError::Malformed => "bad_route",
                RouteError::BadSignature => "bad_grant",
                RouteError::EpochStale => "stale_epoch",
                RouteError::Expired => "grant_expired",
                RouteError::TargetMismatch => "grant_device_mismatch",
                RouteError::CallerMismatch => "route_caller_mismatch",
                RouteError::WrongDoor => "wrong_door",
            },
            GrantRefusal::PeerRevoked => "revoked_peer",
        }
    }

    /// The closed detail an audit row may carry: the principal code when there is one.
    pub(crate) fn detail(self) -> &'static str {
        match self {
            GrantRefusal::PrincipalDenied(code) => code,
            other => other.error_kind(),
        }
    }

    /// The sentence the caller reads.
    pub(crate) fn message(self) -> &'static str {
        match self {
            GrantRefusal::NoGrant => "the frame carries no console grant",
            GrantRefusal::BadSignature => "the console grant signature does not verify",
            GrantRefusal::DeviceMismatch => "the console grant is for a different device",
            GrantRefusal::Expired => "the console grant has expired",
            GrantRefusal::ToolNotCovered => "tool not permitted by grant",
            GrantRefusal::Replay => "this console grant has already been used on this device",
            GrantRefusal::StaleEpoch => "the console grant predates this device's current epoch",
            GrantRefusal::CredentialAge => {
                "the console grant is older than the allowed maximum age"
            }
            GrantRefusal::EpochUnconfirmed => {
                "this device has not confirmed the console's epoch yet"
            }
            GrantRefusal::PrincipalDenied(_) => "the principal credential was refused",
            GrantRefusal::Route(error) => match error {
                RouteError::UnsupportedVersion => {
                    "the route grant's version is not one this device reads"
                }
                RouteError::Malformed => "the route grant is malformed",
                RouteError::BadSignature => "the route grant signature does not verify",
                RouteError::EpochStale => "the route grant predates this device's current epoch",
                RouteError::Expired => "the route grant has expired",
                RouteError::TargetMismatch => "the route grant is for a different device",
                RouteError::CallerMismatch => "the route grant names a different caller",
                RouteError::WrongDoor => {
                    "the route grant names a service this device does not serve"
                }
            },
            GrantRefusal::PeerRevoked => "this peer has been revoked",
        }
    }
}

/// The authenticated mesh peer, and the snapshot that may refuse it.
///
/// The session already proved the peer's key; this is the console's signed statement that the
/// identity is revoked. It is a transport refusal inside the one admission pass, never a second
/// authorization function.
pub(crate) struct PeerDoor<'a> {
    /// The peer id the channel authenticated.
    pub(crate) peer: &'a str,
    /// The device's pinned revocation snapshot.
    pub(crate) revocations: &'a crate::revocations::RevocationPin,
}

/// Admit one remote frame, or say why not.
///
/// The order is the console's, unchanged: the signature first, because nothing in the grant is
/// believed before the bytes are the console's; then the device it names; then its expiry; and last
/// the tool, which is only meaningful once the grant is authentic and live.
#[derive(Clone, Debug)]
pub(crate) enum Admitted<'a> {
    Grant(&'a GrantEnvelope),
    Token(&'a TokenScope),
    /// A verified portable principal, owned because the verifier builds a fresh admission.
    Principal(crate::principal::AdmittedPrincipal),
}

impl PartialEq for Admitted<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Admitted::Grant(a), Admitted::Grant(b)) => a == b,
            (Admitted::Token(a), Admitted::Token(b)) => {
                a.token_id == b.token_id && a.scopes == b.scopes
            }
            (Admitted::Principal(a), Admitted::Principal(b)) => a == b,
            _ => false,
        }
    }
}

/// The caller-injected facts the C1 verifier needs at a frame door.
///
/// The flag is the caller's `Option`: `None` means this build ignores the additive member, exactly
/// as a device that predates it would. Nothing here reads a clock or a global pin: a copy of P3-4's
/// pin is passed in, and only the caller may raise it with the signed epoch outcome.
#[derive(Clone)]
pub(crate) struct PrincipalDoor<'a> {
    /// The proof's target: `mcp:<64 hex>` for every MCP frame.
    pub(crate) target: &'a str,
    /// A copy of the device's pinned workspace and epoch floor.
    pub(crate) pin: Option<crate::node::WorkspacePin>,
    /// The single-use holder-proof log, shared across transports.
    pub(crate) replay: &'a crate::principal::ReplayLog,
    /// The workspace root key; without it no assertion can be believed.
    pub(crate) root_key: Option<VerifyingKey>,
}

impl<'a> PrincipalDoor<'a> {
    /// The door one request target is served by: the caller supplies the target, the shared
    /// replay log and the root key; the pin is always this boot's, so a door cannot be built
    /// around a stale workspace pin.
    pub(crate) fn new(
        target: &'a str,
        replay: &'a crate::principal::ReplayLog,
        root_key: Option<VerifyingKey>,
    ) -> Self {
        PrincipalDoor {
            target,
            pin: crate::node::current_pin(),
            replay,
            root_key,
        }
    }
}

/// Whether the signed role may use this door. Services are for operators and admins; the two
/// administrative doors need an admin, and a page door is the read surface every signed role may
/// reach, a member included.
pub(crate) fn role_permitted(role: &summrise_protocol::Role, target: &str) -> bool {
    use summrise_protocol::Role;
    match target.split_once(':').map(|(door, _)| door) {
        Some("ops") | Some("panel") => matches!(role, Role::Admin),
        Some("mcp") | Some("service") => matches!(role, Role::Operator | Role::Admin),
        Some("page") => matches!(role, Role::Member | Role::Operator | Role::Admin),
        _ => false,
    }
}

/// Verify one principal credential and hand its admission back to the one authorization pass.
///
/// `request` is the call this door is serving, as the door knows it: the verifier hashes it and
/// compares the holder's signed `request_hash` inside the same pass, so a captured proof cannot be
/// forwarded with a different call. A door never passes a hash it computed itself.
pub(crate) fn admit_principal(
    credential: &PrincipalCredential,
    door: &PrincipalDoor<'_>,
    request: &crate::principal::RequestBinding<'_>,
    now_ms: i64,
) -> Result<crate::principal::AdmittedPrincipal, GrantRefusal> {
    let bytes = serde_json::to_string(credential)
        .map_err(|_| GrantRefusal::PrincipalDenied("malformed"))?
        .len();
    if bytes > MAX_CREDENTIAL_BYTES {
        return Err(GrantRefusal::PrincipalDenied("malformed"));
    }
    let now = now_ms.max(0) as u64;
    let pin = door
        .pin
        .as_ref()
        .ok_or(GrantRefusal::PrincipalDenied("unpinned"))?;
    let admitted = crate::principal::verify_with_key_for_request(
        credential,
        crate::principal::AssertionContext {
            workspace_pin: Some((pin.workspace(), pin.grant_epoch())),
            target: door.target,
            now_ms: now,
            enforce_max_age: c4_max_age_enabled(),
            enforce_confirm: c4_epoch_confirm_enabled(),
            pin_confirmed: pin.is_confirmed(),
        },
        request,
        door.replay,
        door.root_key.as_ref(),
    )
    .map_err(|refusal| GrantRefusal::PrincipalDenied(refusal.code()))?;
    if !role_permitted(&admitted.role, door.target) {
        return Err(GrantRefusal::PrincipalDenied("role_denied"));
    }
    // A higher signed epoch is a fact the root signed, so the caller may raise its own floor. The
    // verifier only reports the outcome; P3-4's pin API remains the only writer.
    if let crate::principal::EpochOutcome::Raised(epoch) = admitted.epoch_outcome {
        crate::node::raise_pin(pin.workspace(), epoch, now);
    }
    Ok(admitted)
}

/// How many admitted nonces are remembered. One entry is 16 bytes plus a string, and the log is
/// pruned by the grant's own expiry, so this is a ceiling on a burst, not a growing history.
const NONCE_LOG_CAP: usize = 4096;

/// The unexpired grant nonces this device has already admitted.
///
/// A grant is a bearer: anyone holding a frame can present it again, and the signature will verify
/// just as it did the first time. The nonce is signed along with the rest of the grant, so the
/// device can answer "I have seen this exact grant" and refuse the second arrival; a replayer cannot
/// change the nonce without invalidating the signature.
#[derive(Clone, Debug, Default)]
pub(crate) struct NonceLog {
    /// Shared, so a cloned server (the MCP service clones one per session) sees one log.
    seen: std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<(String, u64)>>>,
}

impl NonceLog {
    pub(crate) fn new() -> NonceLog {
        NonceLog::default()
    }

    /// Record one nonce; `false` when it was already admitted and its grant is still live.
    ///
    /// `expires_at_ms` is the grant's own expiry: once it passes, an admission of that grant is no
    /// longer something a replay could act on, so the entry is dropped and a nonce reused by a
    /// later grant is a new grant.
    pub(crate) fn first_use(&self, nonce: &str, expires_at_ms: u64, now_ms: i64) -> bool {
        let now = now_ms.max(0) as u64;
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The same skew the expiry check allows: an entry stays until its grant could no longer run.
        seen.retain(|(_, expires)| expires.saturating_add(CLOCK_SKEW_MS as u64) > now);
        if seen.iter().any(|(known, _)| known == nonce) {
            return false;
        }
        if seen.len() >= NONCE_LOG_CAP {
            seen.pop_front();
        }
        seen.push_back((nonce.to_owned(), expires_at_ms));
        true
    }
}

/// Where a frame came from, which decides what may authorize it.
///
/// A GRANT is self-authenticating: the console's key signed it, so it is admitted on any transport.
/// A TOKEN SCOPE has no signature at all — the console's authenticated channel is what stands behind
/// it — so it is admitted only when the frame arrived over that channel. A mesh peer is
/// authenticated as a peer, not as the console, and must never be able to name its own scopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transport {
    Console,
    Mesh,
}

/// The legacy entry point, kept for the byte-identical tests; production calls the C1 form.
#[cfg(test)]
pub(crate) fn admit<'a>(
    frame: &'a RemoteFrame,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
    transport: Transport,
    nonces: &NonceLog,
) -> Result<Admitted<'a>, GrantRefusal> {
    admit_with_principal(frame, device_id, key, now_ms, transport, nonces, None)
}

/// The same one admission, with the optional C1 door facts.
///
/// With `principal: None` (flag off, or a build that predates C1) the member is ignored and the
/// legacy token/grant path is byte-identical. With facts present, exactly one authority is read:
/// two authorities in one frame are `Malformed`, never first-wins, and a signed assertion is
/// admitted on both transports because it proves possession of a holder key, not channel trust.
pub(crate) fn admit_with_principal<'a>(
    frame: &'a RemoteFrame,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
    transport: Transport,
    nonces: &NonceLog,
    principal: Option<&PrincipalDoor<'_>>,
) -> Result<Admitted<'a>, GrantRefusal> {
    if let (Some(credential), Some(door)) = (frame.principal.as_ref(), principal) {
        if frame.grant.is_some() || frame.token.is_some() {
            return Err(GrantRefusal::PrincipalDenied("malformed"));
        }
        // A holder proof is bound to one request, so a frame carrying one must carry the request
        // the proof was made for: without it there is nothing to compare, and the answer is a
        // refusal, never a fall back to the unbound check.
        let request = frame
            .mcp
            .as_ref()
            .ok_or(GrantRefusal::PrincipalDenied("malformed"))?;
        let admitted = admit_principal(
            credential,
            door,
            &crate::principal::RequestBinding::Mcp(request),
            now_ms,
        )?;
        return Ok(Admitted::Principal(admitted));
    }
    if let Some(scope) = frame.token.as_ref() {
        if transport != Transport::Console {
            return Err(GrantRefusal::NoGrant);
        }
        // The console authenticated the token; the device still checks the facts the console's
        // record promised, exactly as it checks a grant's: the device, the expiry, the tool.
        if scope.device_id != device_id {
            return Err(GrantRefusal::DeviceMismatch);
        }
        if scope.expires_at_ms.is_some_and(|expires_at| {
            now_ms.saturating_sub(CLOCK_SKEW_MS) >= i64::try_from(expires_at).unwrap_or(i64::MAX)
        }) {
            return Err(GrantRefusal::Expired);
        }
        if let Some(tool) = frame.mcp.as_ref().and_then(requested_tool) {
            // The control plane is admitted before the scope's list is asked, so a record that
            // predates `txn.*` can still group its work; `*` is a wildcard for everything else,
            // as it is on the console.
            if !summrise_core::auth::permits(&scope.scopes, tool) {
                return Err(GrantRefusal::ToolNotCovered);
            }
        }
        return Ok(Admitted::Token(scope));
    }
    let envelope = frame.grant.as_ref().ok_or(GrantRefusal::NoGrant)?;
    // The channel itself is authenticated by this device's registration token; the pinned key adds
    // a signature over console frames. A build without a usable key must not lose the channel (that
    // is a permission limit the operator asked not to have), so an unpinned build trusts the
    // transport it already authenticated.
    if let Some(key) = key {
        grant::verify(&envelope.grant, &envelope.signature, key)
    } else {
        Ok(())
    }
    .map_err(|_| GrantRefusal::BadSignature)?;
    crate::node::admit_credential_epoch(
        envelope.grant.grant_epoch,
        c4_epoch_confirm_enabled(),
        now_ms.max(0) as u64,
    )
    .map_err(|refusal| match refusal {
        crate::node::EpochRefusal::Stale => GrantRefusal::StaleEpoch,
        crate::node::EpochRefusal::Unconfirmed => GrantRefusal::EpochUnconfirmed,
    })?;
    admit_max_age(
        envelope.grant.grant_epoch,
        envelope
            .grant
            .expires_at_ms
            .saturating_sub(now_ms.max(0) as u64),
    )?;
    if envelope.grant.device_id != device_id {
        return Err(GrantRefusal::DeviceMismatch);
    }
    // The console signs an expiry from its clock, and the device reads it with a different clock:
    // subtracting `CLOCK_SKEW_MS` from "now" means a grant may run for up to five minutes past its
    // stated expiry. That is the deliberate cost of device clock drift — a device whose clock runs
    // slow must not refuse every frame at the stated instant — and it widens only the time window,
    // never the tools the grant names.
    let expired_at = i64::try_from(envelope.grant.expires_at_ms).unwrap_or(i64::MAX);
    if now_ms.saturating_sub(CLOCK_SKEW_MS) >= expired_at {
        return Err(GrantRefusal::Expired);
    }
    if let Some(tool) = frame.mcp.as_ref().and_then(requested_tool) {
        // The control plane is admitted before the grant's coverage is asked. Every other tool is
        // still compared exactly: a signed grant's names are a permission, never a glob.
        if !summrise_core::registry::control_plane(tool)
            && !envelope.grant.tools.iter().any(|allowed| allowed == tool)
        {
            return Err(GrantRefusal::ToolNotCovered);
        }
    }
    // A grant with an empty nonce came from a console that predates the field; refusing it would
    // break a live console during a rolling update, so it is admitted exactly as before.
    if !envelope.grant.nonce.is_empty()
        && !nonces.first_use(&envelope.grant.nonce, envelope.grant.expires_at_ms, now_ms)
    {
        return Err(GrantRefusal::Replay);
    }
    Ok(Admitted::Grant(envelope))
}

/// The route a mesh frame arrived under, and the facts the binding is checked against.
///
/// The member is passed as the frame's raw JSON: the one reader in [`admit_mesh`] refuses an
/// unknown version whole, so a shape this build does not know is never partially decoded.
pub(crate) struct RouteDoor<'a> {
    /// The frame's optional `route` member.
    pub(crate) route: &'a Value,
    /// The peer the channel authenticated: the caller the route must name.
    pub(crate) peer: &'a str,
    /// A copy of the device's pinned workspace epoch, checked as a floor and never raised.
    pub(crate) pin: Option<crate::node::WorkspacePin>,
}

/// The mesh's one admission: bind the optional route as a fact, then run the existing pass.
///
/// A route is a routing fact, never an authorization: it says where the call came from and for
/// which service, and the one `authorize` in the MCP handler still decides what may run. The
/// binding is checked in this same pass, so a refusal here is one refusal audit pair and no
/// second decision function.
#[allow(clippy::too_many_arguments)] // one argument per admission fact checked in this one pass: frame, device, key, time, nonces, principal, route, peer
pub(crate) fn admit_mesh<'a>(
    frame: &'a RemoteFrame,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
    nonces: &NonceLog,
    principal: Option<&PrincipalDoor<'_>>,
    route: Option<&RouteDoor<'_>>,
    peer: Option<&PeerDoor<'_>>,
) -> Result<Admitted<'a>, GrantRefusal> {
    // One more condition inside this pass, before any grant, route or principal is read: a peer
    // the console revoked gets no admission, so `authorize` is never reached.
    if let Some(door) = peer {
        if door.revocations.is_revoked(door.peer) {
            return Err(GrantRefusal::PeerRevoked);
        }
    }
    if let Some(door) = route {
        admit_route(door, device_id, key, now_ms)?;
    }
    admit_with_principal(
        frame,
        device_id,
        key,
        now_ms,
        Transport::Mesh,
        nonces,
        principal,
    )
}

/// Check one route binding: signature first, then the peer ids, expiry and epoch floor.
///
/// The service was already read as this door's by the one wire reader (`mcp://` only, one
/// `ServiceName`); there is no second schema here. Nothing is believed before the signature
/// verifies, and the epoch is only compared with the pin, never raised to it.
fn admit_route(
    door: &RouteDoor<'_>,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
) -> Result<(), GrantRefusal> {
    let envelope = RouteGrantEnvelope::from_value(door.route).map_err(GrantRefusal::Route)?;
    if !envelope.understood() {
        return Err(GrantRefusal::Route(RouteError::UnsupportedVersion));
    }
    let signature = hex_decode(&envelope.signature)
        .map_err(|_| GrantRefusal::Route(RouteError::BadSignature))?;
    let signature = Signature::from_slice(&signature)
        .map_err(|_| GrantRefusal::Route(RouteError::BadSignature))?;
    // A build that pins no key cannot tell a route from a forgery, so it admits none: the grant
    // path's transport trust is not a substitute for the route's signature.
    let key = key.ok_or(GrantRefusal::Route(RouteError::BadSignature))?;
    key.verify_strict(envelope.canonical_message().as_bytes(), &signature)
        .map_err(|_| GrantRefusal::Route(RouteError::BadSignature))?;

    let route = &envelope.route_grant;
    if route.target != device_id {
        return Err(GrantRefusal::Route(RouteError::TargetMismatch));
    }
    if route.caller != door.peer {
        return Err(GrantRefusal::Route(RouteError::CallerMismatch));
    }
    // The same expiry reading the caller made before dialing: no skew is added on either side,
    // so the two ends cannot disagree about whether this route is live.
    if now_ms.max(0) as u64 >= route.expires_at_ms {
        return Err(GrantRefusal::Route(RouteError::Expired));
    }
    // Equal epoch is admitted as a floor: a route is not the signed fact that confirms a pin.
    // `false` is the confirmation rule, so the only refusal this can return is a stale epoch.
    if crate::node::admit_epoch(route.grant_epoch, door.pin.as_ref(), false).is_err() {
        return Err(GrantRefusal::Route(RouteError::EpochStale));
    }
    Ok(())
}

/// The tool a JSON-RPC `tools/call` names, when it names one.
///
/// Every other method — `initialize`, `ping`, `tools/list` — names no tool and is admitted by a
/// live grant alone; the grant's tool list is a permission on calls, not on the handshake.
pub(crate) fn requested_tool(request: &Value) -> Option<&str> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return None;
    }
    request
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
}

/// A JSON-RPC error envelope for a refusal the handler did not produce.
pub(crate) fn jsonrpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    use super::*;
    use summrise_core::grant::{canonical_message, Grant};

    const SIGNING_SEED: [u8; 32] = [0x51; 32];

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn device_id() -> String {
        "ab".repeat(32)
    }

    fn signing() -> SigningKey {
        SigningKey::from_bytes(&SIGNING_SEED)
    }

    fn now_ms() -> i64 {
        crate::http::now_ms()
    }

    fn signed_by(key: &SigningKey, grant: Grant) -> GrantEnvelope {
        let signature = key.sign(canonical_message(&grant).as_bytes());
        GrantEnvelope {
            grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    fn grant_for(device_id: &str, tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
        signed_by(
            &signing(),
            Grant {
                device_id: device_id.to_owned(),
                tools: tools.iter().map(|tool| (*tool).to_owned()).collect(),
                expires_at_ms,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
        )
    }

    #[test]
    fn a_stale_epoch_refusal_is_typed_and_names_no_id_or_number() {
        let refusal = GrantRefusal::StaleEpoch;
        assert_eq!(refusal.error_kind(), "stale_epoch");
        let message = refusal.message();
        assert!(!message.contains(&device_id()));
        assert!(!message.contains("abab"), "no workspace id in the answer");
        assert!(!message.contains('3'), "no epoch number in the answer");
    }

    fn call(name: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": {} },
        })
    }

    fn remote_frame(mcp: Value, grant: Option<GrantEnvelope>) -> RemoteFrame {
        RemoteFrame {
            id: 7,
            mcp: Some(mcp),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant,
            token: None,
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    #[test]
    fn a_grant_the_pinned_key_signed_for_this_device_admits_its_tool() {
        let grant = grant_for(&device_id(), &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant.clone()));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Ok(Admitted::Grant(&grant))
        );
    }

    #[test]
    fn a_wildcard_token_scope_covers_every_tool() {
        let scope = TokenScope {
            token_id: "operator".to_owned(),
            device_id: device_id(),
            scopes: vec!["*".to_owned()],
            allow_destructive: true,
            expires_at_ms: None,
            claims: None,
        };
        let frame = RemoteFrame {
            id: 7,
            mcp: Some(call("terminal.create")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(scope),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        };
        assert!(
            matches!(
                admit(&frame, &device_id(), Some(&signing().verifying_key()), now_ms(), Transport::Console, &NonceLog::new()),
                Ok(Admitted::Token(scope)) if scope.token_id == "operator"
            ),
            "the operator scope is a wildcard, not the literal tool name `*`"
        );

        // And a narrower pattern still scopes: `files.*` covers files.read and not runs.exec.
        let narrowed = TokenScope {
            token_id: "narrow".to_owned(),
            device_id: device_id(),
            scopes: vec!["files.*".to_owned()],
            allow_destructive: false,
            expires_at_ms: None,
            claims: None,
        };
        let covered = RemoteFrame {
            id: 8,
            mcp: Some(call("files.read")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(TokenScope {
                token_id: narrowed.token_id.clone(),
                device_id: narrowed.device_id.clone(),
                scopes: narrowed.scopes.clone(),
                allow_destructive: false,
                expires_at_ms: None,
                claims: None,
            }),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        };
        assert!(admit(
            &covered,
            &device_id(),
            Some(&signing().verifying_key()),
            now_ms(),
            Transport::Console,
            &NonceLog::new()
        )
        .is_ok());
        let outside = RemoteFrame {
            id: 9,
            mcp: Some(call("runs.exec")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(narrowed),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        };
        assert_eq!(
            admit(
                &outside,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered)
        );
    }

    #[test]
    fn a_token_scope_that_predates_the_transaction_tools_still_begins_one() {
        let scope = TokenScope {
            token_id: "old".into(),
            device_id: device_id(),
            scopes: vec!["runs.exec".into()],
            allow_destructive: false,
            expires_at_ms: None,
            claims: None,
        };
        let frame = |name| RemoteFrame {
            id: 7,
            mcp: Some(call(name)),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(scope.clone()),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        };
        assert!(
            matches!(
                admit(
                    &frame("txn.begin"),
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                ),
                Ok(Admitted::Token(_))
            ),
            "the control plane is never withheld"
        );
        assert_eq!(
            admit(
                &frame("files.write"),
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered),
            "a capability stays the scope's to grant"
        );
    }

    #[test]
    fn a_grant_that_predates_the_transaction_tools_still_begins_one() {
        let grant = grant_for(&device_id(), &["runs.exec"], now_ms() as u64 + 60_000);
        let frame = |name| remote_frame(call(name), Some(grant.clone()));
        assert!(
            matches!(
                admit(
                    &frame("txn.begin"),
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                ),
                Ok(Admitted::Grant(_))
            ),
            "a grant minted before txn.* still groups its work"
        );
        assert_eq!(
            admit(
                &frame("files.write"),
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered),
            "the control plane does not widen the grant's named tools"
        );
    }

    #[test]
    fn a_grant_still_names_its_tools_exactly() {
        let grant = grant_for(&device_id(), &["files.*"], now_ms() as u64 + 60_000);
        let frame = |name| remote_frame(call(name), Some(grant.clone()));
        assert!(
            matches!(
                admit(
                    &frame("txn.begin"),
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                ),
                Ok(Admitted::Grant(_))
            ),
            "the control plane is admitted"
        );
        assert_eq!(
            admit(
                &frame("files.read"),
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered),
            "the exact-name rule on this door is not widened into a glob"
        );
    }

    #[test]
    fn an_expired_token_scope_cannot_begin_a_transaction_beyond_the_clock_skew() {
        let scope = TokenScope {
            token_id: "dead".into(),
            device_id: device_id(),
            scopes: vec!["runs.exec".into()],
            allow_destructive: false,
            expires_at_ms: Some((now_ms() - CLOCK_SKEW_MS - 1) as u64),
            claims: None,
        };
        let frame = RemoteFrame {
            id: 7,
            mcp: Some(call("txn.begin")),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: Some(scope),
            principal: None,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        };
        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::Expired),
            "the control plane does not outlive the token"
        );
    }

    #[test]
    fn a_nonce_is_admitted_once_and_forgotten_when_its_grant_expires() {
        let log = NonceLog::new();
        let expires = 10_000u64;
        assert!(log.first_use("aa", expires, 1_000), "the first use is new");
        assert!(
            !log.first_use("aa", expires, 2_000),
            "the same nonce inside its grant's life is a replay"
        );
        assert!(
            log.first_use("bb", expires, 2_000),
            "another nonce is another grant"
        );

        // Past the grant's expiry (plus the skew the expiry check allows), the entry is dropped: a
        // replay of it could no longer run, so remembering it would only grow the log.
        let later = expires + CLOCK_SKEW_MS as u64 + 1;
        assert!(
            log.first_use("aa", later, later as i64),
            "an expired grant's nonce is forgotten"
        );
    }

    #[test]
    fn a_poisoned_nonce_log_recovers_instead_of_refusing_admission() {
        let log = std::sync::Arc::new(NonceLog::new());
        let panicking = std::sync::Arc::clone(&log);
        let joined = std::thread::spawn(move || {
            let _guard = panicking.seen.lock().expect("lock before poisoning");
            panic!("poison the nonce log");
        })
        .join();
        assert!(joined.is_err());
        assert!(log.first_use("after-poison", u64::MAX, 1_000));
        assert!(!log.first_use("after-poison", u64::MAX, 1_000));
    }

    #[test]
    fn the_nonce_log_is_bounded() {
        let log = NonceLog::new();
        for index in 0..(super::NONCE_LOG_CAP + 10) {
            let nonce = format!("{index:08x}");
            assert!(log.first_use(&nonce, u64::MAX, 1_000), "{nonce}");
        }
        // The newest entries are still refused as replays; the oldest were evicted, which is the
        // documented bound: 4096 live grants is more than one console can have in flight, and an
        // evicted nonce could only be replayed by a holder of that grant inside its life.
        assert!(
            !log.first_use(
                &format!("{:08x}", super::NONCE_LOG_CAP + 9),
                u64::MAX,
                1_000
            ),
            "the newest nonce is remembered"
        );
        assert!(
            log.first_use(&format!("{:08x}", 5), u64::MAX, 1_000),
            "the oldest was evicted at the cap"
        );
    }

    #[test]
    fn a_frame_with_no_grant_is_refused_by_name() {
        let frame = remote_frame(call("state.get"), None);

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::NoGrant)
        );
    }

    #[test]
    fn a_grant_signed_by_another_key_is_refused() {
        let other = SigningKey::from_bytes(&[0x77; 32]);
        let grant = signed_by(
            &other,
            Grant {
                device_id: device_id(),
                tools: vec!["state.get".to_owned()],
                expires_at_ms: now_ms() as u64 + 60_000,
                allow_destructive: false,
                nonce: String::new(),
                grant_epoch: 0,
            },
        );
        let frame = remote_frame(call("state.get"), Some(grant));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::BadSignature)
        );
    }

    #[test]
    fn a_grant_for_another_device_is_refused() {
        let grant = grant_for(&"cd".repeat(32), &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::DeviceMismatch)
        );
    }

    #[test]
    fn an_expired_grant_is_refused_and_the_skew_does_not_revive_it() {
        let stale = grant_for(&device_id(), &["state.get"], (now_ms() - 600_000) as u64);
        let frame = remote_frame(call("state.get"), Some(stale));
        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::Expired)
        );

        // Inside the skew: the console's clock may be ahead of this device's, so a grant that has
        // just expired by the device's reading is still admitted. The window is the deliberate
        // cost of two clocks, and it never widens the tools.
        let recent = grant_for(&device_id(), &["state.get"], (now_ms() - 60_000) as u64);
        let frame = remote_frame(call("state.get"), Some(recent));
        assert!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            )
            .is_ok(),
            "a minute past the stated expiry is inside the five-minute allowance"
        );
    }

    #[test]
    fn a_tool_outside_the_grant_is_refused_by_name() {
        let grant = grant_for(&device_id(), &["files.read"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));

        assert_eq!(
            admit(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new()
            ),
            Err(GrantRefusal::ToolNotCovered)
        );
    }

    #[test]
    fn a_method_that_names_no_tool_is_admitted_by_a_live_grant_alone() {
        let grant = grant_for(&device_id(), &["files.read"], now_ms() as u64 + 60_000);
        for mcp in [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        ] {
            let frame = remote_frame(mcp.clone(), Some(grant.clone()));
            assert!(
                admit(
                    &frame,
                    &device_id(),
                    Some(&signing().verifying_key()),
                    now_ms(),
                    Transport::Console,
                    &NonceLog::new()
                )
                .is_ok(),
                "{mcp}"
            );
        }
    }

    #[test]
    fn only_a_tools_call_with_a_non_empty_name_names_a_tool() {
        assert_eq!(requested_tool(&call("files.read")), Some("files.read"));
        assert_eq!(
            requested_tool(&call("")),
            None,
            "an empty name names nothing"
        );
        assert_eq!(
            requested_tool(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": 7 },
            })),
            None,
            "a name that is not a string names nothing"
        );
        assert_eq!(
            requested_tool(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })),
            None
        );
        assert_eq!(requested_tool(&json!({ "id": 1 })), None);
    }

    #[test]
    fn every_refusal_has_a_distinct_audit_kind_and_a_sentence() {
        let refusals = [
            GrantRefusal::NoGrant,
            GrantRefusal::BadSignature,
            GrantRefusal::DeviceMismatch,
            GrantRefusal::Expired,
            GrantRefusal::ToolNotCovered,
        ];
        let mut kinds: Vec<&str> = refusals
            .iter()
            .map(|refusal| refusal.error_kind())
            .collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(
            kinds.len(),
            refusals.len(),
            "the audit kinds are a closed set with no collisions: {kinds:?}"
        );
        for refusal in refusals {
            assert!(
                !refusal.message().is_empty(),
                "{refusal:?} needs a sentence"
            );
        }
    }

    // ---- C1-4: the principal credential at the real frame door (RED first) ----

    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, PrincipalCredential,
        ProofEnvelope, Role, ServiceName, ASSERTION_VERSION, PROOF_VERSION,
    };

    const ROOT_SEED: [u8; 32] = [0x44; 32];
    const HOLDER_SEED: [u8; 32] = [0x55; 32];
    const DOOR_NOW: u64 = 1_700_000_000_000;

    fn workspace() -> String {
        "07".repeat(16)
    }

    fn principal_signing() -> SigningKey {
        SigningKey::from_bytes(&HOLDER_SEED)
    }

    fn principal_root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    /// The MCP request the frame-door tests serve unless they name another.
    ///
    /// It is the one `call()` builds for `state.get`, and the helpers below bind their proofs to
    /// it: a test that serves a different frame builds its proof with
    /// [`signed_principal_bound_to`], so a hash that does not belong to the call is never
    /// inherited by accident.
    pub(crate) fn served_request() -> Value {
        call("state.get")
    }

    /// A root-signed operator assertion with a holder proof for one target, as C1-3 verifies it.
    pub(crate) fn signed_principal(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
    ) -> PrincipalCredential {
        signed_principal_at(target, role, services, DOOR_NOW)
    }

    /// The same credential at an injected clock, for doors that read the process clock.
    pub(crate) fn signed_principal_at(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        now: u64,
    ) -> PrincipalCredential {
        signed_principal_with_epoch(target, role, services, now, 1, now + 60_000)
    }

    /// A credential whose signed epoch and expiry the test chooses, for the revocation cases.
    pub(crate) fn signed_principal_with_epoch(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        now: u64,
        grant_epoch: u64,
        expires_at_ms: u64,
    ) -> PrincipalCredential {
        signed_principal_with_epoch_bound_to(
            target,
            role,
            services,
            now,
            grant_epoch,
            expires_at_ms,
            &crate::principal::RequestBinding::Mcp(&served_request()),
        )
    }

    /// A credential bound to exactly the request the calling door serves.
    pub(crate) fn signed_principal_bound_to(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        request: &crate::principal::RequestBinding<'_>,
    ) -> PrincipalCredential {
        signed_principal_with_epoch_bound_to(
            target,
            role,
            services,
            DOOR_NOW,
            1,
            DOOR_NOW + 60_000,
            request,
        )
    }

    /// The full helper: signed epoch, expiry and the request the proof is bound to.
    pub(crate) fn signed_principal_with_epoch_bound_to(
        target: &str,
        role: Role,
        services: Option<Vec<ServiceName>>,
        now: u64,
        grant_epoch: u64,
        expires_at_ms: u64,
        request: &crate::principal::RequestBinding<'_>,
    ) -> PrincipalCredential {
        let root = principal_root();
        let holder = principal_signing();
        let audience = target
            .strip_prefix("mcp:")
            .or_else(|| target.strip_prefix("ops:"))
            .map(|id| Audience::Device(id.to_owned()))
            .unwrap_or(Audience::Workspace);
        let claims = PrincipalAssertion {
            v: ASSERTION_VERSION,
            workspace: workspace(),
            principal: "00".repeat(16),
            role,
            services,
            grant_epoch,
            issued_at_ms: now.saturating_sub(1_000),
            expires_at_ms,
            audience,
            policy: Policy::Open,
            holder: hex(holder.verifying_key().as_bytes()),
            allow_destructive: false,
            nonce: "aa".repeat(16),
        };
        let root_sig = hex(&root.sign(claims.canonical_message().as_bytes()).to_bytes());
        let mut body = HolderProof {
            v: PROOF_VERSION,
            assertion_hash: String::new(),
            nonce: "bb".repeat(16),
            issued_at_ms: now,
            target: target.to_owned(),
            request_hash: request.hash(),
        };
        body.assertion_hash = crate::principal::assertion_hash(&claims, &root_sig);
        let holder_sig = hex(&holder.sign(body.canonical_message().as_bytes()).to_bytes());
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

    pub(crate) fn principal_door<'a>(
        target: &'a str,
        pin: &'a crate::node::WorkspacePin,
        replay: &'a crate::principal::ReplayLog,
    ) -> crate::remote::PrincipalDoor<'a> {
        crate::remote::PrincipalDoor {
            target,
            pin: Some(pin.clone()),
            replay,
            root_key: Some(principal_root().verifying_key()),
        }
    }

    fn door_frame(mcp: Value, credential: Option<PrincipalCredential>) -> RemoteFrame {
        RemoteFrame {
            id: 7,
            mcp: Some(mcp),
            subscribe: None,
            unsubscribe: None,
            events: None,
            grant: None,
            token: None,
            principal: credential,
            trace: None,
            control: None,
            entry: None,
            revocations: None,
            entry_stream: None,
            entry_stream_up: None,
        }
    }

    fn pinned_workspace() -> crate::node::WorkspacePin {
        crate::node::WorkspacePin::from_credential(&workspace(), 1)
    }

    #[test]
    fn a_frame_proof_for_one_request_is_refused_at_another_and_admitted_for_its_own() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let first = call("state.get");
        let second = call("files.list");
        let credential = signed_principal_bound_to(
            &target,
            Role::Operator,
            None,
            &crate::principal::RequestBinding::Mcp(&first),
        );
        let admit = |request: Value| {
            let frame = door_frame(request, Some(credential.clone()));
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            )
            .map(|admitted| matches!(admitted, Admitted::Principal(_)))
        };

        assert_eq!(
            admit(second),
            Err(GrantRefusal::PrincipalDenied("request_mismatch")),
            "a proof for one frame never authorizes another"
        );
        assert_eq!(
            admit(first.clone()),
            Ok(true),
            "a mismatch consumes no nonce: the proof is still good for its own request"
        );
        assert_eq!(
            admit(first),
            Err(GrantRefusal::PrincipalDenied("replay")),
            "and only once"
        );
    }

    #[test]
    fn a_principal_frame_without_its_request_is_refused_as_malformed() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let mut frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        frame.mcp = None;

        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::PrincipalDenied("malformed")),
            "no request in the frame means nothing to bind the proof to: refuse, never admit unbound"
        );
    }

    #[test]
    fn a_frame_with_both_a_grant_and_an_assertion_is_refused_as_malformed() {
        let target = format!("mcp:{}", device_id());
        let mut frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        frame.grant = Some(grant_for(
            &device_id(),
            &["state.get"],
            now_ms() as u64 + 60_000,
        ));
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(&target, &pin, &replay);

        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::PrincipalDenied("malformed")),
            "two authorities in one frame are never read twice or first-wins"
        );
    }

    #[test]
    fn a_legacy_frame_is_admitted_exactly_as_before_with_the_flag_on() {
        let grant = grant_for(&device_id(), &["state.get"], now_ms() as u64 + 60_000);
        let mut frame = remote_frame(call("state.get"), Some(grant.clone()));
        frame.principal = None;
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);

        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Ok(Admitted::Grant(&grant))
        );
    }

    #[test]
    fn a_token_scope_on_the_mesh_is_still_refused_and_an_assertion_is_not() {
        let scope = TokenScope {
            token_id: "operator".to_owned(),
            device_id: device_id(),
            scopes: vec!["*".to_owned()],
            allow_destructive: true,
            expires_at_ms: None,
            claims: None,
        };
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let mut token_frame = door_frame(call("state.get"), None);
        token_frame.token = Some(scope);
        assert_eq!(
            admit_with_principal(
                &token_frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Mesh,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::NoGrant),
            "an unsigned token scope is still console-only"
        );

        let credential = signed_principal(&target, Role::Operator, None);
        let frame = door_frame(call("state.get"), Some(credential));
        let admitted = admit_with_principal(
            &frame,
            &device_id(),
            Some(&signing().verifying_key()),
            DOOR_NOW as i64,
            Transport::Mesh,
            &NonceLog::new(),
            Some(&door),
        )
        .expect("a signed assertion is self-authenticating on the mesh");
        assert!(matches!(admitted, Admitted::Principal(_)));
    }

    #[test]
    fn an_assertion_is_admitted_once_and_a_replay_is_refused_once() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("mcp:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Operator, None)),
        );
        let admit = || {
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            )
        };
        assert!(matches!(admit(), Ok(Admitted::Principal(_))));
        assert_eq!(admit(), Err(GrantRefusal::PrincipalDenied("replay")));
    }

    #[test]
    fn a_member_is_refused_at_the_admin_door_even_with_a_signed_assertion() {
        let pin = pinned_workspace();
        let replay = crate::principal::ReplayLog::new();
        let target = format!("ops:{}", device_id());
        let door = principal_door(&target, &pin, &replay);
        let frame = door_frame(
            call("state.get"),
            Some(signed_principal(&target, Role::Member, None)),
        );
        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                DOOR_NOW as i64,
                Transport::Console,
                &NonceLog::new(),
                Some(&door),
            ),
            Err(GrantRefusal::PrincipalDenied("role_denied"))
        );
    }

    #[test]
    fn only_the_page_door_admits_a_member() {
        let id = device_id();
        // (door, member, operator, admin): the page door is the member's one read surface, the
        // two administrative doors stay admin-only, and services stay operator-and-up.
        let expected = [
            ("ops", false, false, true),
            ("panel", false, false, true),
            ("mcp", false, true, true),
            ("service", false, true, true),
            ("page", true, true, true),
            ("unknown", false, false, false),
        ];
        for (door, member, operator, admin) in expected {
            let target = format!("{door}:{id}");
            for (role, permitted) in [
                (Role::Member, member),
                (Role::Operator, operator),
                (Role::Admin, admin),
            ] {
                assert_eq!(
                    role_permitted(&role, &target),
                    permitted,
                    "{} at the {door} door",
                    role.as_str()
                );
            }
        }
    }

    #[test]
    fn a_frame_without_verification_ignores_the_new_member() {
        let mut frame = remote_frame(
            call("state.get"),
            Some(grant_for(
                &device_id(),
                &["state.get"],
                now_ms() as u64 + 60_000,
            )),
        );
        frame.principal = Some(signed_principal(
            &format!("mcp:{}", device_id()),
            Role::Operator,
            None,
        ));
        assert_eq!(
            admit_with_principal(
                &frame,
                &device_id(),
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Console,
                &NonceLog::new(),
                None,
            ),
            Ok(Admitted::Grant(frame.grant.as_ref().expect("the grant"))),
            "flag off: an old device sees only the grant it understands"
        );
    }

    #[test]
    fn a_long_lived_epoch_grant_is_refused_and_a_legacy_one_is_admitted() {
        let seven_days = 7 * 24 * 60 * 60 * 1_000;
        assert_eq!(
            admit_max_age_with(2, seven_days, true),
            Err(GrantRefusal::CredentialAge),
            "an epoch-bearing grant may not outlive the credential max"
        );
        assert_eq!(
            admit_max_age_with(0, seven_days, true),
            Ok(()),
            "a legacy epoch-0 grant carries no revocation claim to outlive"
        );
    }

    #[test]
    fn a_grant_at_the_max_age_boundary_is_admitted_and_one_past_it_is_refused() {
        let boundary = MAX_EPOCH_CREDENTIAL_AGE_MS + CLOCK_SKEW_MS as u64;
        assert_eq!(admit_max_age_with(1, boundary, true), Ok(()));
        assert_eq!(
            admit_max_age_with(1, boundary + 1, true),
            Err(GrantRefusal::CredentialAge)
        );
    }

    #[test]
    fn the_age_refusal_is_typed_and_names_no_id() {
        let refusal = GrantRefusal::CredentialAge;
        assert_eq!(refusal.error_kind(), "credential_age");
        assert_eq!(refusal.detail(), "credential_age");
        let message = refusal.message();
        assert!(
            !message.contains(&device_id()),
            "no device id in the answer"
        );
    }

    #[test]
    fn the_flag_off_path_is_byte_identical() {
        assert!(!max_age_enabled_from(None));
        assert!(!max_age_enabled_from(Some("0")));
        assert!(!max_age_enabled_from(Some("on")));
        assert!(max_age_enabled_from(Some("1")));
        assert_eq!(
            admit_max_age_with(2, u64::MAX, false),
            Ok(()),
            "flag off: no age is refused, exactly as before"
        );
    }

    // ---- C1-5: assertion epoch and revocation ----

    /// A frame carrying only a principal credential, for the epoch cases.
    fn principal_frame(_target: &str, credential: PrincipalCredential) -> RemoteFrame {
        door_frame(call("state.get"), Some(credential))
    }

    /// One admission of a credential at the door, with a fresh replay log.
    fn admit_credential<'a>(
        frame: &'a RemoteFrame,
        target: &str,
        pin: &crate::node::WorkspacePin,
    ) -> Result<Admitted<'a>, GrantRefusal> {
        let replay = crate::principal::ReplayLog::new();
        let door = principal_door(target, pin, &replay);
        admit_with_principal(
            frame,
            &device_id(),
            Some(&signing().verifying_key()),
            DOOR_NOW as i64,
            Transport::Console,
            &NonceLog::new(),
            Some(&door),
        )
    }

    #[test]
    fn an_assertion_above_the_pin_raises_it_and_below_it_is_stale() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let target = format!("mcp:{}", device_id());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 5));

        // A higher epoch is a fact the root signed: admitted, and it moves the floor.
        let pin = crate::node::current_pin().expect("pinned");
        let frame = principal_frame(
            &target,
            signed_principal_with_epoch(
                &target,
                Role::Operator,
                None,
                DOOR_NOW,
                7,
                DOOR_NOW + 60_000,
            ),
        );
        let raised = admit_credential(&frame, &target, &pin);
        assert!(
            matches!(raised, Ok(Admitted::Principal(_))),
            "a higher signed epoch is admitted"
        );
        assert_eq!(
            crate::node::current_pin().expect("pinned").grant_epoch(),
            7,
            "the root-signed epoch raises the pin"
        );

        // The same assertion shape one epoch lower is stale, and never lowers the floor.
        let pin = crate::node::current_pin().expect("pinned");
        let frame = principal_frame(
            &target,
            signed_principal_with_epoch(
                &target,
                Role::Operator,
                None,
                DOOR_NOW,
                6,
                DOOR_NOW + 60_000,
            ),
        );
        let stale = admit_credential(&frame, &target, &pin);
        assert_eq!(stale, Err(GrantRefusal::PrincipalDenied("stale_epoch")));
        assert_eq!(crate::node::current_pin().expect("pinned").grant_epoch(), 7);
    }

    #[test]
    fn an_offline_device_keeps_its_pin_until_the_next_signed_fact() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let target = format!("mcp:{}", device_id());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 5));

        // No signed fact arrives: two presentations of an epoch-5 assertion are admitted and the
        // pin never moves. The residual is documented, not fixed: this device accepts the
        // credential until its own expiry (plus skew), not until the revocation.
        for _ in 0..2 {
            let pin = crate::node::current_pin().expect("pinned");
            assert!(matches!(
                admit_credential(
                    &principal_frame(
                        &target,
                        signed_principal_with_epoch(
                            &target,
                            Role::Operator,
                            None,
                            DOOR_NOW,
                            5,
                            DOOR_NOW + 60_000
                        ),
                    ),
                    &target,
                    &pin,
                ),
                Ok(Admitted::Principal(_))
            ));
            assert_eq!(crate::node::current_pin().expect("pinned").grant_epoch(), 5);
        }
    }

    #[test]
    fn a_revoked_principal_is_refused_within_the_max_ttl() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        let target = format!("mcp:{}", device_id());
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 5));

        // The assertion was minted before the revocation and is still unexpired at the maximum
        // TTL; once the signed fact raises the pin, the same credential is refused as stale.
        let credential = signed_principal_with_epoch(
            &target,
            Role::Operator,
            None,
            DOOR_NOW,
            5,
            // The helper issues at `DOOR_NOW - 1_000`: this is exactly the maximum TTL, and the
            // credential is still unexpired at `DOOR_NOW`.
            DOOR_NOW - 1_000 + summrise_protocol::MAX_ASSERTION_TTL_MS,
        );
        crate::node::raise_pin(&workspace(), 6, DOOR_NOW);
        let pin = crate::node::current_pin().expect("pinned");
        assert_eq!(
            admit_credential(&principal_frame(&target, credential), &target, &pin),
            Err(GrantRefusal::PrincipalDenied("stale_epoch")),
            "revocation wins over the credential's remaining lifetime"
        );
    }

    /// P3-3's rule is unchanged: a token carries no epoch, so it neither reads nor raises the pin.
    #[test]
    fn a_token_above_the_pin_is_admitted_without_raising_it() {
        let _guard = crate::node::EPOCH_TEST_LOCK.lock().expect("the epoch test");
        crate::node::seed_pin(crate::node::WorkspacePin::from_credential(&workspace(), 9));
        let pin = crate::node::current_pin().expect("pinned");
        let mut frame = door_frame(call("state.get"), None);
        frame.token = Some(TokenScope {
            token_id: "operator".to_owned(),
            device_id: device_id(),
            scopes: vec!["*".to_owned()],
            allow_destructive: true,
            expires_at_ms: None,
            claims: None,
        });
        assert!(matches!(
            admit_credential(&frame, &format!("mcp:{}", device_id()), &pin),
            Ok(Admitted::Token(_))
        ));
        assert_eq!(
            crate::node::current_pin().expect("pinned").grant_epoch(),
            9,
            "an unsigned token never raises the pin"
        );
    }
    // ---------------------------------------------------------------------------------------
    // P5-3: the route binding, checked inside the one admission pass.
    // ---------------------------------------------------------------------------------------

    use summrise_protocol::route::{
        CandidateKind, RouteCandidate, RouteGrantEnvelope, RouteGrantV1,
    };
    use summrise_protocol::{ServiceRef, UriScheme};

    use crate::node::WorkspacePin;

    /// The route the router would have signed, with an explicit epoch and expiry.
    fn route_expiring(
        caller: &str,
        target: &str,
        grant_epoch: u64,
        expires_at_ms: u64,
    ) -> RouteGrantEnvelope {
        let route_grant = RouteGrantV1 {
            v: 1,
            id: "0123456789abcdef".to_owned(),
            workspace: "ab".repeat(16),
            caller: caller.to_owned(),
            target: target.to_owned(),
            service: ServiceRef::new(
                UriScheme::Mcp,
                ServiceName::parse("state.get").expect("a service name"),
            ),
            grant_epoch,
            issued_at_ms: expires_at_ms.saturating_sub(30_000),
            expires_at_ms,
            // A route with nothing to dial is refused by the wire reader, so the fixture names
            // one candidate; the binding never dials it.
            candidates: vec![RouteCandidate::new(CandidateKind::Tcp, "127.0.0.1:9")
                .expect("a loopback candidate")],
        };
        let signature = signing().sign(route_grant.canonical_message().as_bytes());
        RouteGrantEnvelope {
            route_grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    fn route_for(caller: &str, target: &str) -> RouteGrantEnvelope {
        route_expiring(caller, target, 1, now_ms().max(0) as u64 + 30_000)
    }

    /// The peer a mesh channel authenticated for these tests.
    fn caller_peer() -> String {
        "cd".repeat(32)
    }

    /// Admit one mesh frame with an optional route door, exactly as the mesh transport does.
    fn admit_mesh_frame<'a>(
        frame: &'a RemoteFrame,
        device: &str,
        peer: &str,
        route: Option<&RouteGrantEnvelope>,
        pin: Option<WorkspacePin>,
    ) -> Result<Admitted<'a>, GrantRefusal> {
        let value = route.map(|route| serde_json::to_value(route).expect("the route serializes"));
        let door = value.as_ref().map(|value| RouteDoor {
            route: value,
            peer,
            pin,
        });
        admit_mesh(
            frame,
            device,
            Some(&signing().verifying_key()),
            now_ms(),
            &NonceLog::new(),
            None,
            door.as_ref(),
            None,
        )
    }

    #[test]
    fn a_route_without_a_grant_is_no_grant_not_an_authorization() {
        let device = device_id();
        let caller = caller_peer();
        let route = route_for(&caller, &device);
        let frame = remote_frame(call("state.get"), None);

        let refusal = admit_mesh_frame(&frame, &device, &caller, Some(&route), None)
            .expect_err("a route is never an authorization");
        assert_eq!(refusal.error_kind(), "no_grant");
        assert!(
            !matches!(refusal, GrantRefusal::Route(_)),
            "the route is a binding, not the authority the call lacks"
        );
    }

    #[test]
    fn a_route_for_another_target_or_caller_is_refused_in_the_one_pass() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));

        let wrong_target = route_for(&caller, &"ef".repeat(32));
        assert_eq!(
            admit_mesh_frame(&frame, &device, &caller, Some(&wrong_target), None),
            Err(GrantRefusal::Route(RouteError::TargetMismatch))
        );
        let wrong_caller = route_for(&"ef".repeat(32), &device);
        assert_eq!(
            admit_mesh_frame(&frame, &device, &caller, Some(&wrong_caller), None),
            Err(GrantRefusal::Route(RouteError::CallerMismatch))
        );
        let bound = route_for(&caller, &device);
        assert!(
            admit_mesh_frame(&frame, &device, &caller, Some(&bound), None).is_ok(),
            "the correctly bound route admits, so the refusals above are the binding"
        );
    }

    #[test]
    fn a_bad_route_version_is_a_refusal_not_a_silent_control_frame() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));
        let mut value =
            serde_json::to_value(route_for(&caller, &device)).expect("the route serializes");
        value["route_grant"]["v"] = json!(2);
        let door = RouteDoor {
            route: &value,
            peer: &caller,
            pin: None,
        };

        let refusal = admit_mesh(
            &frame,
            &device,
            Some(&signing().verifying_key()),
            now_ms(),
            &NonceLog::new(),
            None,
            Some(&door),
            None,
        )
        .expect_err("an unknown version is refused whole");
        assert_eq!(refusal, GrantRefusal::Route(RouteError::UnsupportedVersion));
        assert_eq!(refusal.error_kind(), "bad_route");
        assert_eq!(
            refusal.message(),
            "the route grant's version is not one this device reads"
        );
    }

    #[test]
    fn an_expired_or_unsigned_route_is_refused() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));

        let expired = route_expiring(&caller, &device, 1, now_ms().max(0) as u64 - 1);
        assert_eq!(
            admit_mesh_frame(&frame, &device, &caller, Some(&expired), None),
            Err(GrantRefusal::Route(RouteError::Expired))
        );
        let mut tampered = route_for(&caller, &device);
        tampered.signature = "00".repeat(64);
        assert_eq!(
            admit_mesh_frame(&frame, &device, &caller, Some(&tampered), None),
            Err(GrantRefusal::Route(RouteError::BadSignature))
        );
    }

    #[test]
    fn a_stale_route_epoch_is_refused_against_the_pin_and_an_equal_one_is_admitted() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));
        let pin = WorkspacePin::from_credential(&"ab".repeat(16), 3);

        let stale = route_expiring(&caller, &device, 2, now_ms().max(0) as u64 + 30_000);
        assert_eq!(
            admit_mesh_frame(&frame, &device, &caller, Some(&stale), Some(pin.clone())),
            Err(GrantRefusal::Route(RouteError::EpochStale))
        );
        let at_floor = route_expiring(&caller, &device, 3, now_ms().max(0) as u64 + 30_000);
        assert!(
            admit_mesh_frame(&frame, &device, &caller, Some(&at_floor), Some(pin.clone())).is_ok(),
            "the epoch is a floor, and an equal one is admitted without confirming anything"
        );
        let ahead = route_expiring(&caller, &device, 4, now_ms().max(0) as u64 + 30_000);
        assert!(
            admit_mesh_frame(&frame, &device, &caller, Some(&ahead), Some(pin)).is_ok(),
            "a route never raises the pin: a higher epoch is only admitted"
        );
    }

    #[test]
    fn the_route_member_is_ignored_when_the_flag_is_off() {
        assert!(p5_mesh_from(Some("1")));
        assert!(!p5_mesh_from(Some("0")));
        assert!(!p5_mesh_from(Some("true")));
        assert!(!p5_mesh_from(None));
    }

    #[test]
    fn principal_verification_is_on_unless_explicitly_disabled() {
        assert!(
            c1_verify_from(None),
            "unset is the default deployment: verify"
        );
        assert!(c1_verify_from(Some("1")));
        assert!(!c1_verify_from(Some("0")), "the explicit kill switch");
        assert!(c1_verify_from(Some("true")));
        assert!(c1_verify_from(Some("")));
    }

    #[test]
    fn the_legacy_console_frame_is_byte_identical_when_route_is_absent() {
        let device = device_id();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let payload = json!({ "id": 7, "mcp": call("state.get"), "grant": grant });
        let frame: RemoteFrame =
            serde_json::from_value(payload.clone()).expect("the legacy frame parses");
        assert_eq!(
            serde_json::to_value(&frame).expect("it serializes"),
            payload,
            "P5-3 adds no member to a legacy frame"
        );
        assert_eq!(
            admit_mesh(
                &frame,
                &device,
                Some(&signing().verifying_key()),
                now_ms(),
                &NonceLog::new(),
                None,
                None,
                None,
            ),
            admit_with_principal(
                &frame,
                &device,
                Some(&signing().verifying_key()),
                now_ms(),
                Transport::Mesh,
                &NonceLog::new(),
                None,
            ),
            "with no route the mesh door is the existing door"
        );
    }
}
