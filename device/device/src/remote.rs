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

use summrise_mesh::keys::hex_decode;

mod admission;
mod doors;
mod nonce;
mod pass;
mod refusal;

pub(crate) use admission::{
    admit_max_age, admit_max_age_with, c1_verify_enabled, c4_epoch_confirm_enabled,
    c4_max_age_enabled, p5_mesh_enabled, GRANT_REFUSAL_CODE,
};
pub(crate) use doors::{admit_principal, Admitted, PeerDoor, PrincipalDoor};
pub(crate) use nonce::NonceLog;
pub(crate) use pass::{admit_with_principal, Transport};
pub(crate) use refusal::GrantRefusal;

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

    pub(super) fn device_id() -> String {
        "ab".repeat(32)
    }

    pub(super) fn signing() -> SigningKey {
        SigningKey::from_bytes(&SIGNING_SEED)
    }

    pub(super) fn now_ms() -> i64 {
        crate::http::now_ms()
    }

    pub(super) fn signed_by(key: &SigningKey, grant: Grant) -> GrantEnvelope {
        let signature = key.sign(canonical_message(&grant).as_bytes());
        GrantEnvelope {
            grant,
            signature: hex(&signature.to_bytes()),
        }
    }

    pub(super) fn grant_for(device_id: &str, tools: &[&str], expires_at_ms: u64) -> GrantEnvelope {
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

    pub(super) fn call(name: &str) -> Value {
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": {} },
        })
    }

    pub(super) fn remote_frame(mcp: Value, grant: Option<GrantEnvelope>) -> RemoteFrame {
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

    // ---- C1-4: the principal credential at the real frame door (RED first) ----

    use summrise_protocol::{
        AssertionEnvelope, Audience, HolderProof, Policy, PrincipalAssertion, PrincipalCredential,
        ProofEnvelope, Role, ServiceName, ASSERTION_VERSION, PROOF_VERSION,
    };

    const ROOT_SEED: [u8; 32] = [0x44; 32];
    const HOLDER_SEED: [u8; 32] = [0x55; 32];
    pub(super) const DOOR_NOW: u64 = 1_700_000_000_000;

    pub(super) fn workspace() -> String {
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

    pub(super) fn door_frame(mcp: Value, credential: Option<PrincipalCredential>) -> RemoteFrame {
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

    pub(super) fn pinned_workspace() -> crate::node::WorkspacePin {
        crate::node::WorkspacePin::from_credential(&workspace(), 1)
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
