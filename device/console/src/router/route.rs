//! The route decision: resolve, then the workspace profile's one answer, as a closed decision set.
//!
//! [`route`] builds on [`resolve`]: the same holders and allow-list, plus the profile's answer for
//! the one device they leave, classified for the MCP door's single mapping site. It is still pure -
//! no I/O, no await, no audit, no grant, no second authorization pass. The grant that a resolved
//! decision may issue is in [`super::grant`].

use summrise_protocol::{Resolution, ResolveReply, ResolveRequest};

use super::resolve::{resolve, ResolveRefusal, ResolveScope};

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
