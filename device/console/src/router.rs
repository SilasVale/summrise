//! The resolver: one versioned or legacy service spelling -> bounded online holders in one workspace.
//!
//! This is a library seam (P4's router role stays dormant), not a new HTTP door: `/mcp/all` keeps
//! its own resolution and is unchanged. The wire types live in `summrise_protocol::resolve` (P4-1);
//! this module is their first caller and adds no parallel schema.
//!
//! P4-2 adds [`route`] on top of [`resolve`]: the same holders and allow-list, plus the workspace
//! profile's one answer for the one device they leave, and a closed decision set the MCP door maps
//! to its wire answer and its one console row. It is still pure - no I/O, no await, no audit, no
//! grant, no second authorization pass - and [`ROUTER_FLAG`] (on by default; only an explicit
//! `0` turns it off) gates the door.

use std::ffi::OsStr;

use ed25519_dalek::{Signer, SigningKey};
use serde_json::Value;
use summrise_protocol::route::{
    RouteCandidate, RouteError, RouteGrantEnvelope, RouteGrantV1, MAX_ROUTE_CANDIDATES,
    MAX_ROUTE_TTL_MS, ROUTE_VERSION,
};
use summrise_protocol::{
    Resolution, ResolveHolder, ResolveReply, ResolveRequest, ResolveWireError, ServiceRef,
    UriScheme,
};

use crate::hex;

/// One in-scope machine the caller may reach, as the registry sees it.
#[derive(Clone, Debug)]
pub struct ResolveDevice {
    /// The device id.
    pub id: String,
    /// Its label in the caller's workspace, when it has one.
    pub name: Option<String>,
}

/// The caller's verified context. None of it comes from the request body.
#[derive(Clone, Debug)]
pub struct ResolveScope<'a> {
    /// The workspace's current grant epoch.
    pub workspace_epoch: u64,
    /// The epoch carried by the caller's verified credential (0 = a pre-epoch caller).
    pub credential_epoch: u64,
    /// The token's allow-list, already narrowed to this workspace.
    pub allowed: &'a [String],
    /// The machines in this workspace, already narrowed by the allow-list.
    pub devices: &'a [ResolveDevice],
}

/// A refusal before any reply is written. Closed set; no variant carries a device or label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResolveRefusal {
    /// The caller's credential predates a revocation.
    StaleEpoch,
    /// `panel://` at this router; the panel door owns that scheme.
    WrongDoor,
    /// The wire value or its version is not understood.
    Wire(ResolveWireError),
}

impl std::fmt::Display for ResolveRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = match self {
            Self::StaleEpoch => "stale_epoch",
            Self::WrongDoor => "wrong_door",
            Self::Wire(error) => return write!(f, "{error}"),
        };
        f.write_str(code)
    }
}

impl std::error::Error for ResolveRefusal {}

enum Target<'a> {
    /// A v1 `mcp://` ref: service holders only, no device id/name fallback.
    Service,
    /// The legacy bare value: device id, then unique device label, then service.
    Legacy(&'a str),
}

/// Resolve one request against one workspace's holders.
///
/// `holders` must be the online holders of the requested service name in the caller's workspace:
/// the workspace key is the caller's, so a foreign row cannot be named here. The reply's closed
/// resolution set comes from the protocol; out-of-scope, offline and cross-workspace all read as
/// `unknown`, never as a distinct answer (ADR S3).
pub fn resolve(
    request: &ResolveRequest,
    scope: &ResolveScope<'_>,
    holders: &[String],
) -> Result<ResolveReply, ResolveRefusal> {
    // The epoch is the credential's, not a claim the request body could forge or replay.
    if scope.credential_epoch != 0 && scope.credential_epoch != scope.workspace_epoch {
        return Err(ResolveRefusal::StaleEpoch);
    }
    let target = match request {
        ResolveRequest::Legacy(value) => {
            let Value::String(value) = value else {
                return Err(ResolveRefusal::Wire(ResolveWireError::Malformed));
            };
            Target::Legacy(value)
        }
        ResolveRequest::V1(request) => {
            // A future shape is refused whole as a wire error, never as a door decision: the
            // taxonomy keeps a bad `v` distinct from `panel://` at the MCP router.
            if !request.understood() || !request.service.understood() {
                return Err(ResolveRefusal::Wire(ResolveWireError::UnsupportedVersion));
            }
            if request.wrong_door() {
                return Err(ResolveRefusal::WrongDoor);
            }
            Target::Service
        }
    };

    let in_scope = |id: &str| scope.allowed.iter().any(|allowed| allowed == id);
    let service_holders = || {
        holders
            .iter()
            .map(String::as_str)
            .filter(|id| in_scope(id))
            .collect::<Vec<&str>>()
    };
    let candidates: Vec<&str> = match target {
        Target::Service => service_holders(),
        Target::Legacy(value) => {
            if in_scope(value) {
                vec![value]
            } else {
                let labels: Vec<&str> = scope
                    .devices
                    .iter()
                    .filter(|device| device.name.as_deref() == Some(value) && in_scope(&device.id))
                    .map(|device| device.id.as_str())
                    .collect();
                if labels.is_empty() {
                    service_holders()
                } else {
                    labels
                }
            }
        }
    };

    let rows = candidates
        .into_iter()
        .map(|id| {
            let name = scope
                .devices
                .iter()
                .find(|device| device.id == id)
                .and_then(|device| device.name.as_deref());
            ResolveHolder::online(id, name)
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(ResolveRefusal::Wire)?;
    match rows.len() {
        0 => Ok(ResolveReply::unknown()),
        1 => {
            let id = rows[0].id.clone();
            ResolveReply::resolved(&id, rows).map_err(ResolveRefusal::Wire)
        }
        _ => ResolveReply::ambiguous(rows).map_err(ResolveRefusal::Wire),
    }
}

/// The flag that gates the MCP door's call into [`route`].
///
/// On is the default: only an explicit `0` keeps the door on its inline arm (D7).
pub const ROUTER_FLAG: &str = "SUMMRISE_P4_ROUTER";

/// Whether one flag value enables the router: anything but exactly `0`.
fn router_enabled(value: Option<&OsStr>) -> bool {
    value != Some(OsStr::new("0"))
}

/// Whether this process should route through [`route`] (the default).
///
/// The pure parse beside it is what the tests pin, without mutating the process env.
pub fn enabled() -> bool {
    router_enabled(std::env::var_os(ROUTER_FLAG).as_deref())
}

/// The flag that gates the peer door's signed `RouteGrant` answer.
///
/// Off is the default: `/peer/resolve` answers exactly what it answered before - the resolution
/// and the device id. On, a resolved node call also carries a signed route naming the target's
/// broker candidates, so an entry node can dial instead of answering the typed `unavailable`.
pub const ROUTE_GRANT_FLAG: &str = "SUMMRISE_P5_ROUTE";

/// How long one peer route may live: a one-shot routing fact, not a seven-day grant.
pub const PEER_ROUTE_TTL_MS: u64 = 30_000;

/// A route lifetime is a route's: non-zero and at most the wire maximum.
const _: () = assert!(PEER_ROUTE_TTL_MS > 0 && PEER_ROUTE_TTL_MS <= MAX_ROUTE_TTL_MS);

/// Whether one flag value enables the signed route: exactly `1`, and nothing else.
fn route_grant_enabled(value: Option<&OsStr>) -> bool {
    value == Some(OsStr::new("1"))
}

/// Whether this process's peer door answers a signed route.
///
/// The pure parse beside it is what the tests pin, without mutating the process env.
pub fn route_grant_on() -> bool {
    route_grant_enabled(std::env::var_os(ROUTE_GRANT_FLAG).as_deref())
}

/// The facts one [`route`] reads. The door computes every one under its existing locks; the
/// router adds no query of its own.
pub struct RouteInput<'a> {
    /// The parsed request, from the door's JSON.
    pub request: &'a ResolveRequest,
    /// The caller's verified context: workspace epoch, token allow-list, workspace devices.
    pub scope: &'a ResolveScope<'a>,
    /// Online holders of the service name in the caller's workspace (`route_service`): already
    /// one workspace's rows, already stripped of offline ones.
    pub holders: &'a [String],
    /// The workspace profile's answer for one device id (`permits_device`). Called at most once.
    pub permits: &'a dyn Fn(&str) -> bool,
    /// Whether one device id is revoked by the workspace's signed snapshot. Called at most once.
    pub revoked: &'a dyn Fn(&str) -> bool,
}

/// What one [`route`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RouteDecision {
    /// A bare name: not a v1 request, so the door keeps its inline path byte for byte (D4).
    Legacy,
    /// Exactly one in-scope online holder, admitted by the profile.
    Resolved(ResolveReply),
    /// More than one in-scope online holder: bounded and counted, never a guess.
    Ambiguous(ResolveReply),
    /// Nothing this token may route: also an offline holder and another workspace's name.
    Unknown,
    /// Holders exist in this workspace, but none the token reaches.
    OutOfScope,
    /// One device resolved and the workspace profile refused it.
    PolicyDenied(ResolveReply),
    /// One device resolved but its identity is revoked: the caller sees the existing Unknown
    /// collapse, and the door writes its one denial row with detail `revoked_peer`.
    Revoked(ResolveReply),
    /// Refused before a reply: a stale credential epoch, the wrong door, an unreadable wire.
    Refused(ResolveRefusal),
}

impl RouteDecision {
    /// The §2.2 value this decision writes in process, when it has one.
    ///
    /// It is never sent to a device and never audited: the door maps it to the existing answer
    /// and the existing single console row.
    pub fn reply(&self) -> Option<ResolveReply> {
        match self {
            RouteDecision::Legacy | RouteDecision::Refused(_) => None,
            RouteDecision::Resolved(reply)
            | RouteDecision::Ambiguous(reply)
            | RouteDecision::PolicyDenied(reply)
            | RouteDecision::Revoked(reply) => Some(reply.clone()),
            RouteDecision::Unknown | RouteDecision::OutOfScope => Some(ResolveReply::unknown()),
        }
    }
}

/// Decide one request from facts the door already computed: directory holders -> token
/// allow-list -> workspace profile -> bounded route.
///
/// [`resolve`] answers the first two steps; this adds the profile's one answer for the one
/// device they left, and classifies the answer for the door's single mapping site. A bare name
/// is [`RouteDecision::Legacy`] without a lookup (dual-read, D4): the door's inline path owns it.
pub fn route(input: RouteInput<'_>) -> RouteDecision {
    if matches!(input.request, ResolveRequest::Legacy(_)) {
        return RouteDecision::Legacy;
    }
    let reply = match resolve(input.request, input.scope, input.holders) {
        Ok(reply) => reply,
        Err(refusal) => return RouteDecision::Refused(refusal),
    };
    match reply.resolution {
        Resolution::Resolved => {
            let device = reply
                .device
                .clone()
                .expect("a resolved reply names its device");
            // A revoked identity is no route at all: the caller gets the Unknown collapse and
            // never a grant to dial a key the console has already withdrawn.
            if (input.revoked)(&device) {
                return RouteDecision::Revoked(ResolveReply::unknown());
            }
            // One policy pass, and only after the allow-list left exactly one device.
            if (input.permits)(&device) {
                RouteDecision::Resolved(reply)
            } else {
                match ResolveReply::policy_denied(&device) {
                    Ok(denied) => RouteDecision::PolicyDenied(denied),
                    // The seam already validated this id; a malformed one is still refused whole.
                    Err(error) => RouteDecision::Refused(ResolveRefusal::Wire(error)),
                }
            }
        }
        Resolution::Ambiguous => RouteDecision::Ambiguous(reply),
        Resolution::Unknown => {
            // The caller already knows its own token list, so telling it that existing holders
            // are all outside it is not an oracle; a foreign-workspace name leaves no holder at
            // all and stays plain unknown.
            let out_of_scope = !input.holders.is_empty()
                && !input
                    .holders
                    .iter()
                    .any(|id| input.scope.allowed.contains(id));
            if out_of_scope {
                RouteDecision::OutOfScope
            } else {
                RouteDecision::Unknown
            }
        }
        // The seam never writes this resolution; a reader still handles it.
        Resolution::PolicyDenied => RouteDecision::PolicyDenied(reply),
    }
}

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
}

impl std::fmt::Display for GrantRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotResolved => f.write_str("the route did not resolve one device"),
            Self::WrongDoor => f.write_str("the route names another door"),
            Self::TooManyCandidates => f.write_str("the route names too many candidates"),
            Self::BadTtl => f.write_str("the route's lifetime is not a route's"),
            Self::Wire(error) => write!(f, "the route grant is not valid: {error}"),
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

#[cfg(test)]
mod tests {
    use serde_json::json;
    use summrise_protocol::{
        Resolution, ResolveRequest, ResolveRequestV1, ServiceName, ServiceRef, UriScheme,
    };

    use super::{resolve, ResolveDevice, ResolveRefusal, ResolveScope};

    fn device(id: &str, label: Option<&str>) -> ResolveDevice {
        ResolveDevice {
            id: id.to_owned(),
            name: label.map(str::to_owned),
        }
    }

    fn v1(name: &str) -> ResolveRequest {
        let service = ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse(name).expect("a service name"),
        );
        ResolveRequest::V1(ResolveRequestV1::new(service))
    }

    fn legacy(value: &str) -> ResolveRequest {
        serde_json::from_value(json!(value)).expect("a bare legacy request")
    }

    #[test]
    fn two_workspaces_with_the_same_name_never_share_holders() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let devices = [device(&a, Some("Desk A")), device(&b, Some("Desk B"))];
        let allowed = [a.clone(), b.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&v1("files"), &scope, std::slice::from_ref(&a))
            .expect("one local holder resolves");
        assert_eq!(reply.resolution, Resolution::Resolved);
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
        assert_eq!(reply.holders.len(), 1);
        let rendered = serde_json::to_string(&reply).expect("the reply serializes");
        assert!(!rendered.contains(&b), "the foreign holder is never named");

        let reply = resolve(&v1("files"), &scope, &[]).expect("an unknown name answers");
        assert_eq!(reply.resolution, Resolution::Unknown);
        let rendered = serde_json::to_string(&reply).expect("the reply serializes");
        assert!(!rendered.contains(&b), "no foreign id is disclosed");
    }

    #[test]
    fn a_stale_credential_epoch_is_refused_without_naming_anything() {
        let a = "aa".repeat(32);
        let devices = [device(&a, Some("Desk A"))];
        let allowed = [a.clone()];
        let scope = ResolveScope {
            workspace_epoch: 2,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let refusal = resolve(&v1("files"), &scope, std::slice::from_ref(&a))
            .expect_err("a credential minted before the revocation is stale");
        assert_eq!(refusal, ResolveRefusal::StaleEpoch);
        assert!(!refusal.to_string().contains(&a));
        assert!(!refusal.to_string().contains("files"));

        let scope = ResolveScope {
            credential_epoch: 2,
            ..scope
        };
        let reply = resolve(&v1("files"), &scope, std::slice::from_ref(&a))
            .expect("a credential at the live epoch resolves");
        assert_eq!(reply.resolution, Resolution::Resolved);
    }

    #[test]
    fn ambiguity_is_bounded_and_flagged() {
        let allowed: Vec<String> = (0..11).map(|n| format!("{:064x}", n)).collect();
        let devices: Vec<ResolveDevice> =
            allowed.iter().map(|id| device(id, Some("Desk"))).collect();
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&v1("files"), &scope, &allowed).expect("an ambiguity is a reply");
        assert_eq!(reply.resolution, Resolution::Ambiguous);
        assert_eq!(reply.holders.len(), 10, "the list is bounded");
        assert!(
            reply.truncated,
            "the eleventh candidate is counted, not named"
        );
    }

    #[test]
    fn the_allow_list_narrows_holders_without_widening_reach() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let devices = [device(&a, Some("Desk A")), device(&b, Some("Desk B"))];
        let allowed = [a.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&v1("files"), &scope, &[a.clone(), b.clone()])
            .expect("only the token's holder resolves");
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
    }

    #[test]
    fn a_legacy_bare_value_keeps_id_then_label_then_service_precedence() {
        let a = "aa".repeat(32);
        let b = "bb".repeat(32);
        let devices = [device(&a, Some("files")), device(&b, Some("Desk B"))];
        let allowed = [a.clone(), b.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let reply = resolve(&legacy(&a), &scope, &[]).expect("an exact id resolves");
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
        // A device label is arbitrary UTF-8; only the directory read parses a ServiceName.
        let reply = resolve(&legacy("Desk B"), &scope, &[]).expect("a unique label resolves");
        assert_eq!(reply.device.as_deref(), Some(b.as_str()));
        let reply = resolve(&legacy("terminal"), &scope, std::slice::from_ref(&b))
            .expect("the service is consulted last");
        assert_eq!(reply.device.as_deref(), Some(b.as_str()));
    }

    #[test]
    fn a_panel_ref_is_refused_before_any_lookup() {
        let a = "aa".repeat(32);
        let devices = [device(&a, Some("Desk A"))];
        let allowed = [a.clone()];
        let scope = ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed: &allowed,
            devices: &devices,
        };
        let service = ServiceRef::new(
            UriScheme::Panel,
            ServiceName::parse(&a).expect("a device id is a service name"),
        );
        let request = ResolveRequest::V1(ResolveRequestV1::new(service));
        assert_eq!(
            resolve(&request, &scope, std::slice::from_ref(&a)).expect_err("wrong door"),
            ResolveRefusal::WrongDoor
        );
    }
}

#[cfg(test)]
mod route_tests {
    use std::cell::Cell;
    use std::ffi::OsStr;

    use serde_json::json;
    use summrise_protocol::{
        Resolution, ResolveReply, ResolveRequest, ResolveRequestV1, ResolveWireError, ServiceName,
        ServiceRef, UriScheme,
    };

    use super::{
        route, router_enabled, ResolveDevice, ResolveRefusal, ResolveScope, RouteDecision,
        RouteInput, ROUTER_FLAG,
    };

    /// One 64-lowercase-hex device id, built from a repeated byte.
    fn id(byte: u8) -> String {
        format!("{byte:02x}").repeat(32)
    }

    fn device(id: &str, name: Option<&str>) -> ResolveDevice {
        ResolveDevice {
            id: id.to_owned(),
            name: name.map(str::to_owned),
        }
    }

    fn v1(name: &str) -> ResolveRequest {
        ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse(name).expect("a service name"),
        )))
    }

    fn panel(name: &str) -> ResolveRequest {
        ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
            UriScheme::Panel,
            ServiceName::parse(name).expect("a service name"),
        )))
    }

    fn scope<'a>(allowed: &'a [String], devices: &'a [ResolveDevice]) -> ResolveScope<'a> {
        ResolveScope {
            workspace_epoch: 1,
            credential_epoch: 1,
            allowed,
            devices,
        }
    }

    fn route_v1(
        request: &ResolveRequest,
        scope: &ResolveScope<'_>,
        holders: &[String],
        permits: &dyn Fn(&str) -> bool,
    ) -> RouteDecision {
        route(RouteInput {
            request,
            scope,
            holders,
            permits,
            revoked: &|_| false,
        })
    }

    /// The same route with the workspace's revocation snapshot as the one extra fact.
    fn route_revoked(
        request: &ResolveRequest,
        scope: &ResolveScope<'_>,
        holders: &[String],
        revoked: &dyn Fn(&str) -> bool,
    ) -> RouteDecision {
        route(RouteInput {
            request,
            scope,
            holders,
            permits: &|_| true,
            revoked,
        })
    }

    #[test]
    fn a_revoked_target_is_not_granted_a_route() {
        let a = id(0xa1);
        let devices = [device(&a, Some("alpha"))];
        let allowed = [a.clone()];
        let request = v1("terminal");
        let decision = route_revoked(
            &request,
            &scope(&allowed, &devices),
            std::slice::from_ref(&a),
            &|peer| peer == a,
        );
        match decision {
            RouteDecision::Revoked(reply) => {
                assert_eq!(reply.resolution, Resolution::Unknown);
                assert!(reply.device.is_none(), "no device is named to dial");
            }
            other => panic!("a revoked target collapses to Unknown, got {other:?}"),
        }
    }

    #[test]
    fn the_router_issues_no_route_grant_to_a_revoked_target() {
        let a = id(0xa1);
        let devices = [device(&a, Some("alpha"))];
        let allowed = [a.clone()];
        let request = v1("terminal");
        let decision = route_revoked(
            &request,
            &scope(&allowed, &devices),
            std::slice::from_ref(&a),
            &|peer| peer == a,
        );
        let service = ServiceRef::new(
            UriScheme::Mcp,
            ServiceName::parse("terminal").expect("a service name"),
        );
        let key = ed25519_dalek::SigningKey::from_bytes(&[0x51; 32]);
        let input = GrantInput {
            decision: &decision,
            service,
            workspace: &"ab".repeat(16),
            caller: &"cd".repeat(32),
            grant_epoch: 1,
            id: &"ef".repeat(8),
            candidates: &[],
            now_ms: 1_000,
            ttl_ms: 1_000,
        };
        assert_eq!(
            issue_route(input, &key),
            Err(GrantRefusal::NotResolved),
            "a revoked target gets no grant to dial"
        );
    }

    #[test]
    fn two_workspaces_with_the_same_name_never_see_each_other() {
        let a = id(0xa1);
        let b = id(0xb2);
        let devices_a = [device(&a, Some("alpha"))];
        let devices_b = [device(&b, Some("beta"))];
        let allowed_a = [a.clone()];
        let allowed_b = [b.clone()];
        let request = v1("terminal");
        // Each call gets one workspace's facts: the directory query is scoped to the caller's
        // workspace, and this module has no workspace parameter that could widen it.
        let RouteDecision::Resolved(reply_a) = route_v1(
            &request,
            &scope(&allowed_a, &devices_a),
            std::slice::from_ref(&a),
            &|_| true,
        ) else {
            panic!("a resolves");
        };
        let RouteDecision::Resolved(reply_b) = route_v1(
            &request,
            &scope(&allowed_b, &devices_b),
            std::slice::from_ref(&b),
            &|_| true,
        ) else {
            panic!("b resolves");
        };
        assert_eq!(reply_a.device.as_deref(), Some(a.as_str()));
        assert_eq!(reply_b.device.as_deref(), Some(b.as_str()));
        let rendered_a = serde_json::to_string(&reply_a).unwrap();
        let rendered_b = serde_json::to_string(&reply_b).unwrap();
        assert!(!rendered_a.contains(&b), "{rendered_a}");
        assert!(!rendered_b.contains(&a), "{rendered_b}");
    }

    #[test]
    fn an_offline_holder_is_dropped_and_reads_as_unknown() {
        // `route_service` drops a holder whose channel is gone before calling the router, so an
        // offline row arrives as no holder at all - and the answer must not hint it existed.
        let a = id(0x11);
        let devices = [device(&a, Some("offline-now"))];
        let allowed = [a];
        let request = v1("terminal");
        let decision = route_v1(&request, &scope(&allowed, &devices), &[], &|_| true);
        assert_eq!(decision, RouteDecision::Unknown);
        assert_eq!(decision.reply(), Some(ResolveReply::unknown()));
    }

    #[test]
    fn the_token_allow_list_narrows_the_holders() {
        let a = id(0xa1);
        let b = id(0xb2);
        let devices = [device(&a, Some("alpha")), device(&b, Some("beta"))];
        let allowed = [a.clone()];
        let holders = [a.clone(), b];
        let request = v1("terminal");
        // Both are online holders; this token reaches only `a`, so the answer is not ambiguous.
        let narrowed = route_v1(&request, &scope(&allowed, &devices), &holders, &|_| true);
        let RouteDecision::Resolved(reply) = narrowed else {
            panic!("the allow-list narrows to one");
        };
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
        // None of the holders is in the token's list: out of scope, not unknown.
        let out = route_v1(&request, &scope(&[], &[]), &holders, &|_| true);
        assert_eq!(out, RouteDecision::OutOfScope);
        assert_eq!(out.reply(), Some(ResolveReply::unknown()));
    }

    #[test]
    fn more_than_one_holder_is_ambiguous_and_bounded() {
        let allowed: Vec<String> = (1..=12).map(id).collect();
        let devices: Vec<ResolveDevice> = allowed.iter().map(|id| device(id, None)).collect();
        let request = v1("terminal");
        let decision = route_v1(&request, &scope(&allowed, &devices), &allowed, &|_| true);
        let RouteDecision::Ambiguous(reply) = decision else {
            panic!("expected an ambiguity");
        };
        assert_eq!(reply.resolution, Resolution::Ambiguous);
        assert_eq!(reply.holders.len(), 10);
        assert!(reply.truncated);
    }

    #[test]
    fn a_foreign_workspace_name_is_unknown_not_denied() {
        // Another workspace's row is not in this call's directory view, so the name simply does
        // not exist here: the same answer as a typo, never a denial that would confirm it
        // exists somewhere else.
        let a = id(0x21);
        let devices = [device(&a, Some("mine"))];
        let allowed = [a];
        let request = v1("terminal");
        let decision = route_v1(&request, &scope(&allowed, &devices), &[], &|_| true);
        assert_eq!(decision, RouteDecision::Unknown);
    }

    #[test]
    fn a_resolved_device_failing_the_profile_is_policy_denied() {
        let a = id(0xa1);
        let devices = [device(&a, None)];
        let allowed = [a.clone()];
        let request = v1("terminal");
        let decision = route_v1(
            &request,
            &scope(&allowed, &devices),
            std::slice::from_ref(&a),
            &|_| false,
        );
        let RouteDecision::PolicyDenied(reply) = decision else {
            panic!("the profile refuses the one device");
        };
        assert_eq!(reply.resolution, Resolution::PolicyDenied);
        assert_eq!(reply.device.as_deref(), Some(a.as_str()));
    }

    /// The holders are the presence authority's online set read at decision time, not a cached
    /// device list: once the channel is silent past the window the same read is empty and nothing
    /// can resolve.
    #[tokio::test]
    async fn resolve_never_returns_an_offline_holder() {
        use std::sync::atomic::Ordering;

        use crate::channels::ChannelRegistry;
        use crate::workspace::Workspace;

        let (registry, clock) = ChannelRegistry::test_with_clock(1_000_000);
        let workspace = Workspace::fixture(1).id;
        let target = id(0x51);
        registry
            .test_bring_online(&workspace, &target, &["terminal"])
            .await;
        let allowed = [target.clone()];
        let devices = [device(&target, Some("present"))];
        let request = v1("terminal");
        let name = ServiceName::parse("terminal").expect("a service name");

        let holders = registry.route_service(&workspace, &name);
        assert_eq!(holders, std::slice::from_ref(&target));
        let decision = route_v1(&request, &scope(&allowed, &devices), &holders, &|_| true);
        assert!(
            matches!(decision, RouteDecision::Resolved(_)),
            "{decision:?}"
        );

        clock.fetch_add(200_000, Ordering::Relaxed);
        let holders = registry.route_service(&workspace, &name);
        assert!(holders.is_empty(), "an offline channel is not a holder");
        let decision = route_v1(&request, &scope(&allowed, &devices), &holders, &|_| true);
        assert_eq!(decision, RouteDecision::Unknown);
    }

    /// Two online holders in the caller's workspace are ambiguous and bounded; a third device
    /// serving the same name in another workspace is never among the candidates.
    #[tokio::test]
    async fn an_ambiguous_name_returns_bounded_candidates_from_one_workspace() {
        use crate::channels::ChannelRegistry;
        use crate::workspace::Workspace;

        let (registry, _clock) = ChannelRegistry::test_with_clock(1_000_000);
        let a = Workspace::fixture(1).id;
        let b = Workspace::fixture(2).id;
        let a1 = id(0xa1);
        let a2 = id(0xa2);
        let b1 = id(0xb1);
        for holder in [&a1, &a2] {
            registry.test_bring_online(&a, holder, &["terminal"]).await;
        }
        registry.test_bring_online(&b, &b1, &["terminal"]).await;

        let holders = registry.route_service(&a, &ServiceName::parse("terminal").expect("a name"));
        assert_eq!(holders.len(), 2, "only A's two holders");
        let allowed = [a1.clone(), a2.clone(), b1.clone()];
        let devices = [device(&a1, None), device(&a2, None), device(&b1, None)];
        let decision = route_v1(
            &v1("terminal"),
            &scope(&allowed, &devices),
            &holders,
            &|_| true,
        );
        let RouteDecision::Ambiguous(reply) = decision else {
            panic!("two holders are ambiguous");
        };
        assert_eq!(reply.holders.len(), 2);
        assert!(!reply.truncated);
        assert!(
            reply.holders.iter().all(|holder| holder.id != b1),
            "B never appears"
        );
    }

    /// **A NAME IS WORKSPACE-SCOPED, NOT GLOBAL.** The same service name served in a second
    /// workspace is simply unknown in the first: the directory read is keyed by workspace, so the
    /// other machine is not a holder here and the answer names nothing outside.
    #[tokio::test]
    async fn a_second_workspace_with_the_same_service_name_is_unknown() {
        use crate::channels::ChannelRegistry;
        use crate::workspace::Workspace;

        let (registry, _clock) = ChannelRegistry::test_with_clock(1_000_000);
        let a = Workspace::fixture(1).id;
        let b = Workspace::fixture(2).id;
        let in_b = id(0xb2);
        registry.test_bring_online(&b, &in_b, &["terminal"]).await;

        let name = ServiceName::parse("terminal").expect("a name");
        let holders_a = registry.route_service(&a, &name);
        assert!(holders_a.is_empty(), "B's holder is not in A's directory");

        // Even a token that names B cannot turn A's empty holder set into a resolution.
        let allowed = [in_b.clone()];
        let devices = [device(&in_b, Some("beta"))];
        let decision = route_v1(
            &v1("terminal"),
            &scope(&allowed, &devices),
            &holders_a,
            &|_| true,
        );
        assert_eq!(decision, RouteDecision::Unknown);
        let rendered = serde_json::to_string(&decision.reply().expect("an answer"))
            .expect("the reply is JSON");
        assert!(!rendered.contains(&in_b), "{rendered}");

        // The same read inside B does resolve it: the name is not unknown everywhere.
        assert_eq!(registry.route_service(&b, &name), vec![in_b]);
    }

    /// Presence is routing, not authorization: a holder the presence authority reports online
    /// still does not resolve with a credential from before the workspace's epoch.
    #[tokio::test]
    async fn a_resolved_holder_still_needs_a_credential() {
        use crate::channels::ChannelRegistry;
        use crate::workspace::Workspace;

        let (registry, _clock) = ChannelRegistry::test_with_clock(1_000_000);
        let workspace = Workspace::fixture(1).id;
        let target = id(0x61);
        registry
            .test_bring_online(&workspace, &target, &["terminal"])
            .await;
        let holders =
            registry.route_service(&workspace, &ServiceName::parse("terminal").expect("a name"));
        let allowed = [target.clone()];
        let devices = [device(&target, None)];
        let request = v1("terminal");

        let stale = ResolveScope {
            workspace_epoch: 7,
            credential_epoch: 6,
            allowed: &allowed,
            devices: &devices,
        };
        assert_eq!(
            route_v1(&request, &stale, &holders, &|_| true),
            RouteDecision::Refused(ResolveRefusal::StaleEpoch),
            "presence does not bypass the credential's epoch"
        );
        let current = ResolveScope {
            workspace_epoch: 7,
            credential_epoch: 7,
            allowed: &allowed,
            devices: &devices,
        };
        assert!(matches!(
            route_v1(&request, &current, &holders, &|_| true),
            RouteDecision::Resolved(_)
        ));
    }

    #[test]
    fn a_panel_service_ref_is_wrong_door_before_lookup() {
        let a = id(0xa1);
        let devices = [device(&a, None)];
        let allowed = [a.clone()];
        let request = panel("terminal");
        let decision = route_v1(
            &request,
            &scope(&allowed, &devices),
            // Facts that would resolve if the scheme were not checked first.
            std::slice::from_ref(&a),
            &|_| panic!("the wrong door must be refused before the profile is asked"),
        );
        assert_eq!(decision, RouteDecision::Refused(ResolveRefusal::WrongDoor));
    }

    #[test]
    fn a_bare_name_still_takes_the_legacy_decision() {
        let a = id(0xa1);
        let devices = [device(&a, None)];
        let allowed = [a.clone()];
        let request = ResolveRequest::Legacy(json!("terminal"));
        let decision = route_v1(
            &request,
            &scope(&allowed, &devices),
            std::slice::from_ref(&a),
            &|_| panic!("the legacy arm owns its own policy check"),
        );
        assert_eq!(decision, RouteDecision::Legacy);
        assert_eq!(decision.reply(), None);
    }

    #[test]
    fn the_decision_function_is_called_once_per_call() {
        let a = id(0xa1);
        let devices = [device(&a, None)];
        let allowed = [a.clone()];
        let request = v1("terminal");
        let calls = Cell::new(0);
        let permits = |_: &str| {
            calls.set(calls.get() + 1);
            true
        };
        let decision = route_v1(
            &request,
            &scope(&allowed, &devices),
            std::slice::from_ref(&a),
            &permits,
        );
        assert!(matches!(decision, RouteDecision::Resolved(_)));
        assert_eq!(calls.get(), 1, "one policy pass, never a second one");
    }

    #[test]
    fn a_future_version_is_refused_whole() {
        let mut future = v1("terminal");
        let ResolveRequest::V1(request) = &mut future else {
            unreachable!()
        };
        request.v = 2;
        let decision = route_v1(&future, &scope(&[], &[]), &[], &|_| true);
        assert_eq!(
            decision,
            RouteDecision::Refused(ResolveRefusal::Wire(ResolveWireError::UnsupportedVersion))
        );
    }

    #[test]
    fn the_router_flag_is_on_unless_it_is_exactly_zero() {
        assert_eq!(ROUTER_FLAG, "SUMMRISE_P4_ROUTER");
        assert!(router_enabled(None), "unset is the default-on state");
        assert!(!router_enabled(Some(OsStr::new("0"))));
        assert!(router_enabled(Some(OsStr::new("1"))));
        assert!(
            router_enabled(Some(OsStr::new("true"))),
            "anything but exactly `0` is on"
        );
    }

    // ---------------------------------------------------------------------------------------
    // P5-2: the RouteGrant issuer.
    // ---------------------------------------------------------------------------------------

    use ed25519_dalek::Signature;
    use summrise_protocol::route::{
        CandidateKind, RouteCandidate, RouteGrantEnvelope, MAX_ROUTE_TTL_MS,
    };

    use super::{
        issue_route, issue_route_for, route_grant_enabled, GrantInput, GrantRefusal,
        TargetGrantInput, PEER_ROUTE_TTL_MS,
    };
    use crate::hex;

    const WORKSPACE: &str = "0123456789abcdef0123456789abcdef";
    const ROUTE_ID: &str = "0123456789abcdef";
    const NOW: u64 = 1_700_000_000_000;

    fn caller() -> String {
        id(0xb2)
    }

    fn signing() -> ed25519_dalek::SigningKey {
        ed25519_dalek::SigningKey::from_bytes(&[0x51; 32])
    }

    fn candidate(addr: &str) -> RouteCandidate {
        RouteCandidate::new(CandidateKind::Udp, addr).expect("a candidate")
    }

    /// The decision for one device holding `terminal`.
    fn resolved(target: &str) -> (RouteDecision, ResolveRequest) {
        let devices = [device(target, Some("alpha"))];
        let allowed = [target.to_owned()];
        let request = v1("terminal");
        let decision = route_v1(
            &request,
            &scope(&allowed, &devices),
            std::slice::from_ref(&target.to_owned()),
            &|_| true,
        );
        (decision, request)
    }

    fn service(request: &ResolveRequest) -> summrise_protocol::ServiceRef {
        match request {
            ResolveRequest::V1(request) => request.service.clone(),
            ResolveRequest::Legacy(_) => unreachable!("the fixture asks v1"),
        }
    }

    fn issue(
        decision: &RouteDecision,
        service: summrise_protocol::ServiceRef,
        candidates: &[RouteCandidate],
        ttl_ms: u64,
    ) -> Result<RouteGrantEnvelope, GrantRefusal> {
        issue_route(
            GrantInput {
                decision,
                service,
                workspace: WORKSPACE,
                caller: &caller(),
                grant_epoch: 7,
                id: ROUTE_ID,
                candidates,
                now_ms: NOW,
                ttl_ms,
            },
            &signing(),
        )
    }

    #[test]
    fn a_resolved_route_issues_a_signed_grant_naming_the_caller_and_target() {
        let target = id(0xa1);
        let (decision, request) = resolved(&target);
        let candidates = [candidate("10.0.0.2:51820"), candidate("10.0.0.3:51820")];

        let grant = issue(&decision, service(&request), &candidates, 60_000)
            .expect("a resolved route issues a grant");

        assert_eq!(grant.route_grant.caller, caller());
        assert_eq!(grant.route_grant.target, target);
        assert_eq!(grant.route_grant.workspace, WORKSPACE);
        assert_eq!(grant.route_grant.id, ROUTE_ID);
        assert_eq!(grant.route_grant.grant_epoch, 7);
        assert_eq!(grant.route_grant.issued_at_ms, NOW);
        assert_eq!(grant.route_grant.expires_at_ms, NOW + 60_000);
        assert_eq!(grant.route_grant.candidates, candidates.to_vec());
        assert_eq!(grant.route_grant.service.name.as_str(), "terminal");

        let signature = hex::decode_64(&grant.signature).expect("a 128-hex signature");
        signing()
            .verifying_key()
            .verify_strict(
                grant.canonical_message().as_bytes(),
                &Signature::from_bytes(&signature),
            )
            .expect("the console grant key signed the canonical message");
    }

    #[test]
    fn an_unresolved_route_issues_no_grant() {
        let target = id(0xa1);
        let other = id(0xc3);
        let devices = [device(&target, Some("alpha")), device(&other, Some("beta"))];
        let allowed = [target.clone(), other.clone()];
        let request = v1("terminal");
        let holders = [target.clone(), other.clone()];
        let decisions = [
            // more than one holder: bounded, counted, never a guess
            route_v1(&request, &scope(&allowed, &devices), &holders, &|_| true),
            // nothing this token reaches
            route_v1(&request, &scope(&allowed, &devices), &[], &|_| true),
            // the profile refuses the one device
            route_v1(
                &request,
                &scope(std::slice::from_ref(&target), &devices),
                std::slice::from_ref(&target),
                &|_| false,
            ),
        ];
        for decision in decisions {
            assert_eq!(
                issue(&decision, service(&request), &[], 60_000),
                Err(GrantRefusal::NotResolved),
                "{decision:?} names no single device, so no route is issued"
            );
        }
        // A bare name keeps the inline path: no v1 route is minted for it either.
        let legacy = route_v1(
            &ResolveRequest::Legacy(json!(target)),
            &scope(&allowed, &devices),
            &holders,
            &|_| true,
        );
        assert_eq!(
            issue(&legacy, service(&request), &[], 60_000),
            Err(GrantRefusal::NotResolved)
        );
    }

    #[test]
    fn a_grant_over_sixty_seconds_or_too_many_candidates_is_refused() {
        let target = id(0xa1);
        let (decision, request) = resolved(&target);
        let service = service(&request);

        assert_eq!(
            issue(&decision, service.clone(), &[], MAX_ROUTE_TTL_MS + 1),
            Err(GrantRefusal::BadTtl),
            "a route is not a seven-day grant"
        );
        assert_eq!(
            issue(&decision, service.clone(), &[], 0),
            Err(GrantRefusal::BadTtl)
        );
        let nine = (0..9)
            .map(|port| candidate(&format!("10.0.0.2:{}", 51820 + port)))
            .collect::<Vec<_>>();
        assert_eq!(
            issue(&decision, service.clone(), &nine, 60_000),
            Err(GrantRefusal::TooManyCandidates)
        );

        // The panel door never travels a mesh route.
        let panel_request = panel("frames");
        let panel_decision = route_v1(
            &panel_request,
            &scope(std::slice::from_ref(&target), &[device(&target, None)]),
            std::slice::from_ref(&target),
            &|_| true,
        );
        assert_eq!(
            issue(
                &panel_decision,
                summrise_protocol::ServiceRef::new(
                    UriScheme::Panel,
                    ServiceName::parse("frames").expect("a service name"),
                ),
                &[],
                60_000,
            ),
            Err(GrantRefusal::WrongDoor)
        );
    }

    #[test]
    fn the_issued_grant_round_trips_as_v1() {
        let target = id(0xa1);
        let (decision, request) = resolved(&target);
        let grant = issue(
            &decision,
            service(&request),
            &[candidate("10.0.0.2:51820")],
            30_000,
        )
        .expect("a grant");

        assert!(grant.understood());
        let value = serde_json::to_value(&grant).expect("the grant is JSON");
        assert_eq!(
            RouteGrantEnvelope::from_value(&value).expect("the wire reader accepts it"),
            grant,
            "the issuer writes exactly the shape the P5-1 reader validates"
        );
    }

    #[test]
    fn the_route_grant_flag_is_off_unless_it_is_exactly_one() {
        assert!(route_grant_enabled(Some(OsStr::new("1"))));
        for off in [
            None,
            Some(OsStr::new("0")),
            Some(OsStr::new("true")),
            Some(OsStr::new("on")),
            Some(OsStr::new("")),
        ] {
            assert!(!route_grant_enabled(off), "{off:?} is not 1");
        }
    }

    #[test]
    fn a_named_target_issues_the_same_signed_grant_without_a_decision() {
        let target = id(0xa1);
        let (_, request) = resolved(&target);
        let candidates = [candidate("10.0.0.2:51820")];

        let grant = issue_route_for(
            TargetGrantInput {
                target: &target,
                service: service(&request),
                workspace: WORKSPACE,
                caller: &caller(),
                grant_epoch: 7,
                id: ROUTE_ID,
                candidates: &candidates,
                now_ms: NOW,
                ttl_ms: PEER_ROUTE_TTL_MS,
            },
            &signing(),
        )
        .expect("a named target issues a grant");

        assert_eq!(grant.route_grant.target, target);
        assert_eq!(grant.route_grant.candidates, candidates.to_vec());
        let value = serde_json::to_value(&grant).expect("the grant is JSON");
        assert_eq!(
            RouteGrantEnvelope::from_value(&value).expect("the wire reader accepts it"),
            grant,
            "one validator, whether the target came from a decision or a door"
        );
    }

    #[test]
    fn a_named_target_still_refuses_a_bad_lifetime_and_a_panel_service() {
        let target = id(0xa1);
        let (_, request) = resolved(&target);
        let candidates = [candidate("10.0.0.2:51820")];

        assert_eq!(
            issue_route_for(
                TargetGrantInput {
                    target: &target,
                    service: service(&request),
                    workspace: WORKSPACE,
                    caller: &caller(),
                    grant_epoch: 7,
                    id: ROUTE_ID,
                    candidates: &candidates,
                    now_ms: NOW,
                    ttl_ms: 0,
                },
                &signing(),
            ),
            Err(GrantRefusal::BadTtl)
        );
        assert_eq!(
            issue_route_for(
                TargetGrantInput {
                    target: &target,
                    service: service(&request),
                    workspace: WORKSPACE,
                    caller: &caller(),
                    grant_epoch: 7,
                    id: ROUTE_ID,
                    candidates: &candidates,
                    now_ms: NOW,
                    ttl_ms: MAX_ROUTE_TTL_MS + 1,
                },
                &signing(),
            ),
            Err(GrantRefusal::BadTtl)
        );
        // The panel door never travels a mesh route.
        assert_eq!(
            issue_route_for(
                TargetGrantInput {
                    target: &target,
                    service: summrise_protocol::ServiceRef::new(
                        UriScheme::Panel,
                        ServiceName::parse("frames").expect("a service name"),
                    ),
                    workspace: WORKSPACE,
                    caller: &caller(),
                    grant_epoch: 7,
                    id: ROUTE_ID,
                    candidates: &candidates,
                    now_ms: NOW,
                    ttl_ms: PEER_ROUTE_TTL_MS,
                },
                &signing(),
            ),
            Err(GrantRefusal::WrongDoor)
        );
    }
}
