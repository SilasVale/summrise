//! Router grant issuance on the control role, ported from the console's
//! `router/grant.rs` `issue_route_for` and its configured wrapper.
//!
//! One already-named target becomes one signed `RouteGrant v1`: the same assembly,
//! the same one validator (the wire rules re-applied to the assembled value), and
//! the same signer choice — the epoch subkey, after its certificate chain-checks to
//! the pinned root at the route's own epoch. There is no root arm: a broken subkey
//! is [`RouteGrantRefusal::SubkeyInvalid`], never a fallback signature.

use ed25519_dalek::{Signer as _, VerifyingKey};
use summrise_protocol::route::{
    RouteCandidate, RouteError, RouteGrantEnvelope, RouteGrantV1, MAX_ROUTE_CANDIDATES,
    MAX_ROUTE_TTL_MS, ROUTE_VERSION,
};
use summrise_protocol::subkey::Subkey;
use summrise_protocol::{ServiceRef, SubkeyCertificate, UriScheme};

/// The facts a signed route needs once a door has named the one target. Every field
/// is a verified fact of the door, except `service` and the target's candidates.
pub(crate) struct TargetGrantInput<'a> {
    /// The 64-lower-hex peer id of the target.
    pub(crate) target: &'a str,
    /// The service the caller asked to reach (the parsed wire value).
    pub(crate) service: ServiceRef,
    /// The caller's workspace, 32 lowercase hex.
    pub(crate) workspace: &'a str,
    /// The caller device's mesh peer id, 64 lowercase hex.
    pub(crate) caller: &'a str,
    /// The workspace's grant epoch at issue.
    pub(crate) grant_epoch: u64,
    /// The one-shot route id, 16 lowercase hex.
    pub(crate) id: &'a str,
    /// The ordered candidates the target's registration named.
    pub(crate) candidates: &'a [RouteCandidate],
    /// The issue instant, Unix milliseconds.
    pub(crate) now_ms: u64,
    /// How long the route may live; at most [`MAX_ROUTE_TTL_MS`].
    pub(crate) ttl_ms: u64,
}

/// Why no route grant was issued. Closed, and no variant carries a device id.
/// (The console's `NotResolved` belongs to its decision wrapper, which this port
/// does not carry: a control door names its target itself.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteGrantRefusal {
    /// The service is not this door's: only `mcp://` travels a mesh route.
    WrongDoor,
    /// More candidates than one grant may name.
    TooManyCandidates,
    /// The ttl is zero or longer than a route may live.
    BadTtl,
    /// The assembled grant is not a valid v1 value.
    Wire(RouteError),
    /// The configured epoch subkey does not chain to the pinned root for this
    /// route's epoch, or the configured key is not the certificate's.
    SubkeyInvalid,
}

impl std::fmt::Display for RouteGrantRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WrongDoor => f.write_str("the route names another door"),
            Self::TooManyCandidates => f.write_str("the route names too many candidates"),
            Self::BadTtl => f.write_str("the route's lifetime is not a route's"),
            Self::Wire(error) => write!(f, "the route grant is not valid: {error}"),
            Self::SubkeyInvalid => f.write_str("the route subkey chain did not verify"),
        }
    }
}

impl std::error::Error for RouteGrantRefusal {}

/// The signed route a door emits, and the certificate it chains to.
pub(crate) struct IssuedRoute {
    pub(crate) envelope: RouteGrantEnvelope,
    pub(crate) subkey: SubkeyCertificate,
}

/// Assemble, validate and sign one route grant with the epoch subkey.
///
/// The order is the console wrapper's: the certificate chain-checks first (at the
/// route's own epoch, under the configured floor), then the one validator runs over
/// the assembled value, then the subkey signs its canonical message.
pub(crate) fn issue_route_for(
    root: &VerifyingKey,
    subkey: &Subkey,
    input: TargetGrantInput<'_>,
) -> Result<IssuedRoute, RouteGrantRefusal> {
    let (signing, certificate) = summrise_protocol::subkey::subkey_signing_key(
        root,
        subkey.mint(),
        input.grant_epoch,
        input.now_ms,
    )
    .map_err(|_| RouteGrantRefusal::SubkeyInvalid)?;
    if input.service.scheme != UriScheme::Mcp {
        return Err(RouteGrantRefusal::WrongDoor);
    }
    if input.candidates.len() > MAX_ROUTE_CANDIDATES {
        return Err(RouteGrantRefusal::TooManyCandidates);
    }
    if input.ttl_ms == 0 || input.ttl_ms > MAX_ROUTE_TTL_MS {
        return Err(RouteGrantRefusal::BadTtl);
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
    let value = serde_json::to_value(&assembled)
        .map_err(|_| RouteGrantRefusal::Wire(RouteError::Malformed))?;
    let route_grant = RouteGrantV1::from_value(&value).map_err(RouteGrantRefusal::Wire)?;
    let signature = signing.sign(route_grant.canonical_message().as_bytes());
    Ok(IssuedRoute {
        envelope: RouteGrantEnvelope {
            route_grant,
            signature: super::hex_encode(&signature.to_bytes()),
        },
        subkey: certificate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{SigningKey, Verifier as _};
    use summrise_protocol::route::CandidateKind;
    use summrise_protocol::{sign_subkey, ServiceName};

    const ROOT_SEED: [u8; 32] = [0x43; 32];
    const SUBKEY_SEED: [u8; 32] = [0x44; 32];
    const NOW: u64 = 1_700_000_000_000;
    const EPOCH: u64 = 3;

    fn root() -> SigningKey {
        SigningKey::from_bytes(&ROOT_SEED)
    }

    fn configured() -> Subkey {
        let key = SigningKey::from_bytes(&SUBKEY_SEED);
        Subkey {
            certificate: sign_subkey(&root(), EPOCH, &key.verifying_key(), NOW - 1_000),
            key,
            min_epoch: EPOCH,
        }
    }

    fn input(service: ServiceRef) -> TargetGrantInput<'static> {
        // The string facts are leaked once by the fixture: a test-only convenience
        // for the 'static-shaped input, never production data.
        let target: &'static str = Box::leak("d".repeat(64).into_boxed_str());
        let workspace: &'static str = Box::leak("a".repeat(32).into_boxed_str());
        let caller: &'static str = Box::leak("c".repeat(64).into_boxed_str());
        let id: &'static str = Box::leak("ef".repeat(8).into_boxed_str());
        let candidates: &'static [RouteCandidate] = Box::leak(
            vec![RouteCandidate::new(CandidateKind::Udp, "127.0.0.1:51820").expect("a candidate")]
                .into_boxed_slice(),
        );
        TargetGrantInput {
            target,
            workspace,
            caller,
            service,
            grant_epoch: EPOCH,
            id,
            candidates,
            now_ms: NOW,
            ttl_ms: 60_000,
        }
    }

    fn mcp_service() -> ServiceRef {
        ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse("terminal").expect("a service name"),
        )
    }

    fn decode64(hex: &str) -> [u8; 64] {
        let mut out = [0u8; 64];
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[index * 2..index * 2 + 2], 16).expect("hex");
        }
        out
    }

    #[test]
    fn a_route_verifies_under_the_chained_subkey() {
        let issued = issue_route_for(&root().verifying_key(), &configured(), input(mcp_service()))
            .expect("issues");
        let chained = issued
            .subkey
            .verify_chain(&root().verifying_key(), EPOCH, EPOCH, NOW)
            .expect("chains");
        let signature = ed25519_dalek::Signature::from_bytes(&decode64(&issued.envelope.signature));
        assert!(chained
            .verify(
                issued.envelope.route_grant.canonical_message().as_bytes(),
                &signature
            )
            .is_ok());
        assert_eq!(issued.envelope.route_grant.grant_epoch, EPOCH);
    }

    #[test]
    fn a_broken_chain_wrong_door_and_bad_ttl_are_refused() {
        // Chain first (the console wrapper's order): an epoch the certificate does
        // not name is SubkeyInvalid even with an otherwise good request.
        let mut mismatched = configured();
        mismatched.certificate = sign_subkey(
            &root(),
            EPOCH + 1,
            &SigningKey::from_bytes(&SUBKEY_SEED).verifying_key(),
            NOW - 1_000,
        );
        assert_eq!(
            issue_route_for(&root().verifying_key(), &mismatched, input(mcp_service())).err(),
            Some(RouteGrantRefusal::SubkeyInvalid)
        );
        // A panel service is the wrong door for a mesh route.
        let panel = ServiceRef::new(
            UriScheme::Panel,
            ServiceName::parse("terminal").expect("a service name"),
        );
        assert_eq!(
            issue_route_for(&root().verifying_key(), &configured(), input(panel)).err(),
            Some(RouteGrantRefusal::WrongDoor)
        );
        // A zero ttl is not a route's lifetime (reached only past a good chain).
        let mut bad_ttl = input(mcp_service());
        bad_ttl.ttl_ms = 0;
        assert_eq!(
            issue_route_for(&root().verifying_key(), &configured(), bad_ttl).err(),
            Some(RouteGrantRefusal::BadTtl)
        );
    }
}
