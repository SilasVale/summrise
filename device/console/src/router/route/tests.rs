//! The route decision's tests: holders, allow-list, profile and the closed decision set.
//!
//! They drive [`super::route`] through its two fixtures (`route_v1`, `route_revoked`), which the
//! grant tests reuse; every assertion is the one the inline module carried.

use std::cell::Cell;

use serde_json::json;
use summrise_protocol::{
    Resolution, ResolveReply, ResolveRequest, ResolveRequestV1, ResolveWireError, ServiceName,
    ServiceRef, UriScheme,
};

use super::{route, ResolveDevice, ResolveRefusal, ResolveScope, RouteDecision, RouteInput};

/// One 64-lowercase-hex device id, built from a repeated byte.
pub(super) fn id(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

pub(super) fn device(id: &str, name: Option<&str>) -> ResolveDevice {
    ResolveDevice {
        id: id.to_owned(),
        name: name.map(str::to_owned),
    }
}

pub(super) fn v1(name: &str) -> ResolveRequest {
    ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
        UriScheme::Mcp,
        ServiceName::parse(name).expect("a service name"),
    )))
}

pub(super) fn panel(name: &str) -> ResolveRequest {
    ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
        UriScheme::Panel,
        ServiceName::parse(name).expect("a service name"),
    )))
}

pub(super) fn scope<'a>(allowed: &'a [String], devices: &'a [ResolveDevice]) -> ResolveScope<'a> {
    ResolveScope {
        workspace_epoch: 1,
        credential_epoch: 1,
        allowed,
        devices,
    }
}

pub(super) fn route_v1(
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
pub(super) fn route_revoked(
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
    let rendered =
        serde_json::to_string(&decision.reply().expect("an answer")).expect("the reply is JSON");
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
