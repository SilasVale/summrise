//! The mesh transport's route binding, checked inside the one admission pass.
//!
//! A route is a routing fact, never an authorization: it says where a call came from and for
//! which service, and the binding is verified here before the pass decides what may run.

use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;

use summrise_protocol::route::{RouteError, RouteGrantEnvelope};
use summrise_protocol::SubkeyCertificate;

use summrise_mesh::keys::hex_decode;

use super::{
    admit_grant_with_tool, admit_principal, admit_with_principal, Admitted, GrantRefusal, NonceLog,
    PeerDoor, PrincipalDoor, RemoteFrame, Transport,
};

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

/// What a stream open was admitted as: the one admission returned a principal identity
/// or a grant, and the producer needs no more than that it was admitted once.
pub(crate) enum StreamAdmitted {
    /// A console grant covering the stream's tool.
    Grant,
    /// A verified portable principal; the id is for the audit line's subject.
    #[allow(dead_code)] // carried for the audit subject the stream door wiring will name
    Principal(crate::principal::AdmittedPrincipal),
}

/// The mesh transport's one stream admission (C5a-S3): the same doors, in the same
/// order, as [`admit_mesh`], for a `Kind::Req` frame carrying an `entry`
/// (`stream.request`) open instead of an MCP request.
///
/// The differences from the unary pass are exactly the design's three:
///
/// 1. The principal door's target is the caller's (`mcp:<device>` in this lane —
///    the temporary Q2 default; a dedicated stream door is the operator's call and
///    would change what assertions are minted for).
/// 2. A holder proof binds the HTTP-shaped open (`RequestBinding::PageApi` over the
///    open body's method+path+cursor), never an MCP request: the entry that will
///    mint such a proof knows those three facts, and no target-invented request.
/// 3. A grant must cover `tool` (this lane: `terminal.read`, the read the stream
///    performs), checked by the shared grant branch.
///
/// A token scope is never admitted here: over the mesh it has no signature and the
/// unary pass refuses it the same way (`NoGrant`). One stream, one admission: the
/// caller runs this once at open and produces the whole stream under it.
#[allow(clippy::too_many_arguments)] // one argument per admission fact, as admit_mesh
pub(crate) fn admit_mesh_stream(
    frame: &RemoteFrame,
    device_id: &str,
    key: Option<&VerifyingKey>,
    now_ms: i64,
    nonces: &NonceLog,
    principal: Option<&PrincipalDoor<'_>>,
    route: Option<&RouteDoor<'_>>,
    peer: Option<&PeerDoor<'_>>,
    binding: &crate::principal::RequestBinding<'_>,
    tool: &str,
) -> Result<StreamAdmitted, GrantRefusal> {
    if let Some(door) = peer {
        if door.revocations.is_revoked(door.peer) {
            return Err(GrantRefusal::PeerRevoked);
        }
    }
    if let Some(door) = route {
        admit_route(door, device_id, key, now_ms)?;
    }
    if let (Some(credential), Some(door)) = (frame.principal.as_ref(), principal) {
        if frame.grant.is_some() || frame.token.is_some() {
            return Err(GrantRefusal::PrincipalDenied("malformed"));
        }
        let admitted = admit_principal(credential, frame.subkey.as_ref(), door, binding, now_ms)?;
        return Ok(StreamAdmitted::Principal(admitted));
    }
    // A token scope over the mesh is `NoGrant`, exactly as the unary pass decides:
    // fall through to the grant branch, which refuses a grantless frame that way.
    admit_grant_with_tool(frame, device_id, key, now_ms, nonces, Some(tool))?;
    Ok(StreamAdmitted::Grant)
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
    // The certificate, when one rides beside the envelope in the route value, is read before
    // anything in the envelope is believed: present-but-malformed is a bad signature, never
    // treated as absent. Absent is the root path, unchanged. Reading `grant_epoch` from the
    // parsed envelope to select the key is safe - nothing is believed until the signature
    // verifies under the derived key, and an epoch mismatch inside the chain refuses first.
    let certificate = match door.route.get("subkey") {
        None => None,
        Some(value) => Some(
            SubkeyCertificate::from_value(value)
                .map_err(|_| GrantRefusal::Route(RouteError::BadSignature))?,
        ),
    };
    let trust = crate::entry::subkey::SubkeyTrust::from_process(*key);
    let verify_key = trust
        .document_key(
            certificate.as_ref(),
            envelope.route_grant.grant_epoch,
            now_ms.max(0) as u64,
        )
        .map_err(|_| GrantRefusal::Route(RouteError::BadSignature))?;
    verify_key
        .verify_strict(envelope.canonical_message().as_bytes(), &signature)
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

#[cfg(test)]
mod tests {
    use super::super::tests::{call, device_id, grant_for, hex, now_ms, remote_frame, signing};
    use super::*;

    use ed25519_dalek::{Signer, SigningKey};
    use serde_json::json;

    use summrise_protocol::ServiceName;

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

    // ---------------------------------------------------------------------------------------
    // The epoch subkey at the target: the certificate rides as a sibling member of the route
    // value, and the target chain-checks it against its pinned root before believing the
    // route's signature - never a root fallback once a certificate is present.
    // (The epoch *floor* case is not exercised here: `admit_route` reads the process floor
    // (`SubkeyTrust::from_process`: the deployment flag and the persisted learned floor), so a
    // floor test here would need a process-floor override. The floor is covered at the entry
    // level (`tests/route.rs` revoked-epoch case, `entry/subkey.rs` unit tests), at the
    // principal/revocation doors (`remote/pass.rs`, `console/tests/control.rs`) and at the
    // protocol level (`protocol/subkey.rs` tests).)
    // ---------------------------------------------------------------------------------------

    fn subkey_signing() -> SigningKey {
        SigningKey::from_bytes(&[0x77; 32])
    }

    /// The root-signed fixture route re-signed by the epoch subkey.
    fn subkey_signed(envelope: RouteGrantEnvelope) -> RouteGrantEnvelope {
        let signature = subkey_signing().sign(envelope.canonical_message().as_bytes());
        RouteGrantEnvelope {
            signature: hex(&signature.to_bytes()),
            ..envelope
        }
    }

    /// The certificate chaining the fixture subkey to the pinned root for `epoch`.
    fn subkey_certificate(epoch: u64, issued_at_ms: u64) -> summrise_protocol::SubkeyCertificate {
        summrise_protocol::sign_subkey(
            &signing(),
            epoch,
            &subkey_signing().verifying_key(),
            issued_at_ms,
        )
    }

    /// The route value as it rides the mesh payload: the envelope plus the `subkey` sibling.
    fn route_value_with_certificate(
        envelope: &RouteGrantEnvelope,
        certificate: &summrise_protocol::SubkeyCertificate,
    ) -> Value {
        let mut value = serde_json::to_value(envelope).expect("the route serializes");
        value["subkey"] = certificate.to_value();
        value
    }

    /// Admit one mesh frame under one raw route value, exactly as the mesh transport does.
    fn admit_mesh_route_value<'a>(
        frame: &'a RemoteFrame,
        device: &str,
        peer: &str,
        route: &'a Value,
        pin: Option<WorkspacePin>,
    ) -> Result<Admitted<'a>, GrantRefusal> {
        let door = RouteDoor { route, peer, pin };
        admit_mesh(
            frame,
            device,
            Some(&signing().verifying_key()),
            now_ms(),
            &NonceLog::new(),
            None,
            Some(&door),
            None,
        )
    }

    #[test]
    fn a_subkey_signed_route_with_its_certificate_is_admitted_at_the_target() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));
        let envelope = subkey_signed(route_for(&caller, &device));
        let certificate = subkey_certificate(1, now_ms().max(0) as u64);
        let value = route_value_with_certificate(&envelope, &certificate);

        assert!(
            admit_mesh_route_value(&frame, &device, &caller, &value, None).is_ok(),
            "the chained subkey's signature is the route's, at the target too"
        );
    }

    #[test]
    fn a_broken_subkey_chain_at_the_target_is_a_bad_signature() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));
        let envelope = subkey_signed(route_for(&caller, &device));
        let other_root = SigningKey::from_bytes(&[0x99; 32]);
        let cases = [
            (
                "certificate signed by another root",
                summrise_protocol::sign_subkey(
                    &other_root,
                    1,
                    &subkey_signing().verifying_key(),
                    now_ms().max(0) as u64,
                ),
            ),
            (
                "certificate epoch is not the grant epoch",
                subkey_certificate(2, now_ms().max(0) as u64),
            ),
            ("expired certificate", subkey_certificate(1, 0)),
        ];
        for (label, certificate) in cases {
            let value = route_value_with_certificate(&envelope, &certificate);
            assert_eq!(
                admit_mesh_route_value(&frame, &device, &caller, &value, None),
                Err(GrantRefusal::Route(RouteError::BadSignature)),
                "{label}"
            );
        }
    }

    #[test]
    fn a_root_signed_route_with_a_stray_certificate_is_refused_at_the_target() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));
        // Root-signed, but a valid unrelated certificate rides beside it: present selects the
        // chained key only, so the root signature fails under it - no root fallback.
        let envelope = route_for(&caller, &device);
        let certificate = subkey_certificate(1, now_ms().max(0) as u64);
        let value = route_value_with_certificate(&envelope, &certificate);

        assert_eq!(
            admit_mesh_route_value(&frame, &device, &caller, &value, None),
            Err(GrantRefusal::Route(RouteError::BadSignature))
        );
    }

    #[test]
    fn a_subkey_signed_route_without_its_certificate_is_a_bad_signature_at_the_target() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));
        let envelope = subkey_signed(route_for(&caller, &device));

        assert_eq!(
            admit_mesh_frame(&frame, &device, &caller, Some(&envelope), None),
            Err(GrantRefusal::Route(RouteError::BadSignature)),
            "no certificate: the root-only verify cannot believe a subkey signature"
        );
    }

    #[test]
    fn a_malformed_route_subkey_sibling_is_a_bad_signature_not_an_absence() {
        let device = device_id();
        let caller = caller_peer();
        let grant = grant_for(&device, &["state.get"], now_ms() as u64 + 60_000);
        let frame = remote_frame(call("state.get"), Some(grant));
        let mut value =
            serde_json::to_value(route_for(&caller, &device)).expect("the route serializes");
        value["subkey"] = json!({ "epoch": "x" });

        assert_eq!(
            admit_mesh_route_value(&frame, &device, &caller, &value, None),
            Err(GrantRefusal::Route(RouteError::BadSignature)),
            "present-but-malformed is refused, never silently treated as the root path"
        );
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
