//! The signed route grant: one resolved decision -> one signed `RouteGrant v1`.
//!
//! [`issue_route`] is the decision-shaped wrapper; a door that resolved the peer itself calls
//! [`issue_route_for`] directly, so there is still exactly one validator and one signer for the
//! wire type. The decision itself is in [`super::route`].

use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use summrise_protocol::route::{
    RouteCandidate, RouteError, RouteGrantEnvelope, RouteGrantV1, MAX_ROUTE_CANDIDATES,
    MAX_ROUTE_TTL_MS, ROUTE_VERSION,
};
use summrise_protocol::{ServiceRef, SubkeyCertificate, UriScheme};

use crate::hex;

use super::route::RouteDecision;

/// The facts one [`issue_route`] reads: the router's decision plus what the door verified.
///
/// None of it comes from the request body except `service`, which is the parsed wire value: the
/// caller, workspace, epoch, id and candidates are the door's verified facts.
pub struct GrantInput<'a> {
    /// The decision [`route`] made for this call. Only a `Resolved` one names a device.
    pub decision: &'a RouteDecision,
    /// The service the caller asked to reach, from the parsed request.
    pub service: ServiceRef,
    /// The caller's workspace, 32 lowercase hex.
    pub workspace: &'a str,
    /// The caller device's mesh peer id, 64 lowercase hex (the id the mesh authenticates).
    pub caller: &'a str,
    /// The workspace's grant epoch at issue.
    pub grant_epoch: u64,
    /// The one-shot route id, 16 lowercase hex. The caller refuses a second use.
    pub id: &'a str,
    /// The ordered candidates the target's registration named, signed as one list.
    pub candidates: &'a [RouteCandidate],
    /// The issue instant, Unix milliseconds.
    pub now_ms: u64,
    /// How long the route may live; at most [`MAX_ROUTE_TTL_MS`].
    pub ttl_ms: u64,
}

/// Why no route grant was issued. Closed set, and no variant carries a device id or a label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GrantRefusal {
    /// The router did not resolve exactly one admitted device (legacy, ambiguous, unknown,
    /// out of scope, policy-denied or refused).
    NotResolved,
    /// The service is not this door's: only `mcp://` travels a mesh route.
    WrongDoor,
    /// More candidates than one grant may name.
    TooManyCandidates,
    /// The ttl is zero or longer than a route may live.
    BadTtl,
    /// The assembled grant is not a valid v1 value: an id, epoch, expiry or address rule failed.
    Wire(RouteError),
    /// The configured epoch subkey does not chain to the workspace root for this route's epoch
    /// (bad signature, revoked epoch, epoch mismatch or expiry), or the configured key is not the
    /// certificate's. A deployment fault, never something a request chose; it names no key
    /// material and never falls back to the root.
    SubkeyInvalid,
}

impl std::fmt::Display for GrantRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotResolved => f.write_str("the route did not resolve one device"),
            Self::WrongDoor => f.write_str("the route names another door"),
            Self::TooManyCandidates => f.write_str("the route names too many candidates"),
            Self::BadTtl => f.write_str("the route's lifetime is not a route's"),
            Self::Wire(error) => write!(f, "the route grant is not valid: {error}"),
            Self::SubkeyInvalid => f.write_str("the route subkey chain did not verify"),
        }
    }
}

impl std::error::Error for GrantRefusal {}

/// Turn one resolved decision into a signed `RouteGrant v1`.
///
/// This is a routing fact, never an authorization decision: it says *where* the caller may dial
/// the device the router picked, and the target still admits the call under its one pass. The
/// console grant key signs the canonical message; the caller and the callee both verify it against
/// the key they already pin. A decision that is not [`RouteDecision::Resolved`] issues nothing.
pub fn issue_route(
    input: GrantInput<'_>,
    key: &SigningKey,
) -> Result<RouteGrantEnvelope, GrantRefusal> {
    // The door is a property of the request, not of the decision: a panel call is wrong-door even
    // when the router already refused it for another reason.
    if input.service.scheme != UriScheme::Mcp {
        return Err(GrantRefusal::WrongDoor);
    }
    let reply = match input.decision {
        RouteDecision::Resolved(reply) => reply,
        _ => return Err(GrantRefusal::NotResolved),
    };
    let target = reply.device.clone().ok_or(GrantRefusal::NotResolved)?;
    issue_route_for(
        TargetGrantInput {
            target: &target,
            service: input.service,
            workspace: input.workspace,
            caller: input.caller,
            grant_epoch: input.grant_epoch,
            id: input.id,
            candidates: input.candidates,
            now_ms: input.now_ms,
            ttl_ms: input.ttl_ms,
        },
        key,
    )
}

/// The facts a signed route needs once a door has already named the one target.
///
/// Every field is a verified fact of the door, except `service` (the parsed request) and the
/// candidates (the target's own registration, read through the broker).
pub struct TargetGrantInput<'a> {
    /// The 64-lower-hex peer id of the target the router resolved.
    pub target: &'a str,
    /// The service the caller asked to reach, from the parsed request.
    pub service: ServiceRef,
    /// The caller's workspace, 32 lowercase hex.
    pub workspace: &'a str,
    /// The caller device's mesh peer id, 64 lowercase hex (the id the mesh authenticates).
    pub caller: &'a str,
    /// The workspace's grant epoch at issue.
    pub grant_epoch: u64,
    /// The one-shot route id, 16 lowercase hex. The caller refuses a second use.
    pub id: &'a str,
    /// The ordered candidates the target's registration named, signed as one list.
    pub candidates: &'a [RouteCandidate],
    /// The issue instant, Unix milliseconds.
    pub now_ms: u64,
    /// How long the route may live; at most [`MAX_ROUTE_TTL_MS`].
    pub ttl_ms: u64,
}

/// Turn one already-named target into a signed `RouteGrant v1`.
///
/// [`issue_route`] is its decision-shaped wrapper; a door that resolved the peer itself (the
/// console's peer door) calls this directly, so there is still exactly one validator and one
/// signer for the wire type.
pub fn issue_route_for(
    input: TargetGrantInput<'_>,
    key: &SigningKey,
) -> Result<RouteGrantEnvelope, GrantRefusal> {
    if input.service.scheme != UriScheme::Mcp {
        return Err(GrantRefusal::WrongDoor);
    }
    if input.candidates.len() > MAX_ROUTE_CANDIDATES {
        return Err(GrantRefusal::TooManyCandidates);
    }
    if input.ttl_ms == 0 || input.ttl_ms > MAX_ROUTE_TTL_MS {
        return Err(GrantRefusal::BadTtl);
    }
    let assembled = RouteGrantV1 {
        v: ROUTE_VERSION,
        id: input.id.to_owned(),
        workspace: input.workspace.to_owned(),
        caller: input.caller.to_owned(),
        target: input.target.to_owned(),
        service: input.service,
        grant_epoch: input.grant_epoch,
        issued_at_ms: input.now_ms,
        expires_at_ms: input.now_ms.saturating_add(input.ttl_ms),
        candidates: input.candidates.to_vec(),
    };
    // Re-apply the wire rules to the assembled value: one validator, not a second copy here.
    let value =
        serde_json::to_value(&assembled).map_err(|_| GrantRefusal::Wire(RouteError::Malformed))?;
    let route_grant = RouteGrantV1::from_value(&value).map_err(GrantRefusal::Wire)?;
    let signature = key.sign(route_grant.canonical_message().as_bytes());
    Ok(RouteGrantEnvelope {
        route_grant,
        signature: hex::encode(&signature.to_bytes()),
    })
}

/// The signed route a door emits, and the certificate it chains to when a subkey signed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuedRoute {
    /// The signed `RouteGrant v1` envelope.
    pub envelope: RouteGrantEnvelope,
    /// The epoch subkey certificate the signature chains to. `None` is the root path: the wire
    /// value is exactly the envelope JSON this console has always sent.
    pub subkey: Option<SubkeyCertificate>,
}

/// Sign one route with the deployment's configured subkey when one is set, else the root path.
///
/// The `None` arm calls [`issue_route_for`] itself, so "no subkey configured" is the exact old
/// call and not a re-derivation of it (the same shape as `assertion::mint_configured`). A
/// configured subkey signs only when its certificate chain-checks against the workspace's root
/// for the route's own epoch and names the configured key; any failure is
/// [`GrantRefusal::SubkeyInvalid`], never a root-signed fallback.
pub fn issue_route_for_configured(
    input: TargetGrantInput<'_>,
    grant_key: &SigningKey,
    subkey: Option<&crate::assertion::Subkey>,
) -> Result<IssuedRoute, GrantRefusal> {
    let (signing, certificate) = crate::assertion::subkey_signing_key(
        grant_key,
        subkey.map(crate::assertion::Subkey::mint),
        input.grant_epoch,
        input.now_ms,
    )
    .map_err(|_| GrantRefusal::SubkeyInvalid)?;
    Ok(IssuedRoute {
        envelope: issue_route_for(input, signing)?,
        subkey: certificate,
    })
}

/// Sign one route with the configured subkey only: no root arm (the hub control role holds no
/// root seed). The chain is checked against the root's public half at the route's own epoch and
/// under the subkey's floor; any failure is [`GrantRefusal::SubkeyInvalid`].
pub fn issue_route_for_subkey(
    input: TargetGrantInput<'_>,
    root: &VerifyingKey,
    subkey: &crate::assertion::Subkey,
) -> Result<IssuedRoute, GrantRefusal> {
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        input.grant_epoch,
        input.now_ms,
    )
    .map_err(|_| GrantRefusal::SubkeyInvalid)?;
    Ok(IssuedRoute {
        envelope: issue_route_for(input, signing)?,
        subkey: Some(certificate),
    })
}
