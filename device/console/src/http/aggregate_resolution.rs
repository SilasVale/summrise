//! The aggregate `device` argument's resolution: which machine one value points at.
//!
//! Split from `http.rs` (R1 fourth cut) as the service-directory resolution cluster: a value may
//! be a machine id, a device name, a bare service name or a v1 service URI, and every answer is
//! one workspace's. The module owns the decision, not the door: `http.rs` keeps the router, the
//! argument extraction and the refusal rows, and asks here what a value resolves to.

use serde_json::{json, Value};
use summrise_protocol::{ServiceRef, ServiceUri, ServiceUriError};

use crate::mcp::DeviceRef;

use super::AppState;

/// Where one `device` argument points inside an aggregate token's scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DeviceResolution {
    Resolved(String),
    /// The machine resolved, but its identity is revoked: answered exactly like [`Unknown`],
    /// with one denial row that says `revoked_peer`.
    Revoked,
    /// A registered machine, but not one this token lists.
    OutOfScope,
    /// A name or id no machine in the fleet has: a typo or a removed machine, not a scope refusal.
    Unknown,
    Ambiguous,
    /// A service name several in-scope machines registered: the caller must pick one.
    AmbiguousService(Vec<DeviceRef>),
}

/// Resolve the `device` argument against the token's allowed ids and the registered names.
///
/// An exact id wins. A name is matched only among the **allowed** devices, so a name that exists
/// outside the scope is an out-of-scope request, not a hint; a name shared by two allowed devices is
/// ambiguous rather than resolved by order. A value that names no machine at all is [`Unknown`]:
/// the operator needs to check the id, not mint another token.
///
/// A value that names no machine may still name a service. `offering` is the in-scope devices that
/// registered it (computed by the caller from the workspace-scoped directory, so it can never hold
/// another workspace's device): one is that machine, several are [`AmbiguousService`], none stays
/// [`Unknown`]. A service never overrides a device id or name - the explicit paths are unchanged.
pub(super) fn resolve_aggregate_device(
    allowed: &[String],
    in_scope: &[DeviceRef],
    fleet: &[DeviceRef],
    requested: &str,
    offering: &[DeviceRef],
) -> DeviceResolution {
    if allowed.iter().any(|id| id == requested) {
        return DeviceResolution::Resolved(requested.to_owned());
    }
    let matches: Vec<&String> = in_scope
        .iter()
        .filter(|device| device.name.as_deref() == Some(requested))
        .map(|device| &device.id)
        .collect();
    match matches.as_slice() {
        [id] => DeviceResolution::Resolved((*id).clone()),
        [] => {
            let exists = fleet
                .iter()
                .any(|device| device.id == requested || device.name.as_deref() == Some(requested));
            if exists {
                DeviceResolution::OutOfScope
            } else {
                resolve_service_uri(offering)
            }
        }
        _ => DeviceResolution::Ambiguous,
    }
}

/// The URI a `device` argument spells, or `None` when it is the legacy bare value.
///
/// `://` is the reserved marker (ADR D9): a value carrying it is a URI attempt, so a parse failure
/// is refused as a URI and never re-read as a device id or name. Everything without the marker is
/// the reviewed legacy path, unchanged.
pub(super) fn aggregate_service_uri(
    requested: &str,
) -> Result<Option<ServiceUri>, ServiceUriError> {
    match ServiceUri::parse(requested) {
        Ok(uri) => Ok(Some(uri)),
        Err(ServiceUriError::NotAUri) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Decide a service URI's target: a URI names a service, never a device id or name.
///
/// `offering` is already the workspace-scoped holders narrowed by the token's allow-list, so this
/// is the same three answers the legacy service fallback gives - and no id/name fallback, which is
/// what makes the URI unambiguous about the namespace it addresses.
pub(super) fn resolve_service_uri(offering: &[DeviceRef]) -> DeviceResolution {
    match offering {
        [] => DeviceResolution::Unknown,
        [only] => DeviceResolution::Resolved(only.id.clone()),
        several => DeviceResolution::AmbiguousService(several.to_vec()),
    }
}

/// The one unknown-device answer: a machine that does not exist is not a scope refusal.
pub(super) fn unknown_device_refusal(requested: &str, uri: Option<&ServiceUri>) -> (String, Value) {
    (
        format!(
            "unknown device: {requested} is not in this console's fleet; check the id on \
             the Machines page"
        ),
        with_service_ref(json!({ "device": requested }), uri),
    )
}

/// The one workspace-profile refusal: the device resolved, the profile did not admit it.
pub(super) fn workspace_policy_refusal(device_id: &str) -> (String, Value) {
    (
        format!(
            "device {device_id} is not permitted by this workspace's policy; an admin can grant \
             it on the workspace page"
        ),
        json!({ "device": device_id }),
    )
}

/// The legacy resolution arm, unchanged: id -> unique device name -> service for a bare value,
/// and holders only for a URI. P4-3's flag-off path calls exactly this, so the reviewed
/// precedence keeps one home.
pub(super) fn inline_aggregate_resolution(
    app: &AppState,
    service_uri: &Option<ServiceUri>,
    devices: &[DeviceRef],
    fleet: &[DeviceRef],
    allowed: &[String],
    requested: &str,
) -> DeviceResolution {
    let resolution = match service_uri {
        None => {
            // A `device` value that names no machine may still name a service. Routing is
            // workspace-scoped and then narrowed to this token's devices: the directory knows
            // only the caller's workspace, and the token's list is the one authorization rule.
            let offering: Vec<DeviceRef> = match summrise_protocol::ServiceName::parse(requested) {
                Ok(name) => {
                    let holders = app
                        .channels
                        .route_service(&app.principal().workspace, &name);
                    devices
                        .iter()
                        .filter(|device| holders.contains(&device.id))
                        .cloned()
                        .collect()
                }
                Err(_) => Vec::new(),
            };
            resolve_aggregate_device(allowed, devices, fleet, requested, &offering)
        }
        Some(uri) => {
            // A URI addresses the service namespace only: the id/name paths are not consulted
            // for it. The holders come from the caller's workspace and are narrowed by the same
            // token allow-list as the bare path, so a URI adds no reach.
            let holders = app
                .channels
                .route_service(&app.principal().workspace, uri.authority());
            let offering: Vec<DeviceRef> = devices
                .iter()
                .filter(|device| holders.contains(&device.id))
                .cloned()
                .collect();
            resolve_service_uri(&offering)
        }
    };
    // The legacy door is not a revocation bypass: a resolved device whose identity is in the
    // signed snapshot collapses to the same Revoked outcome (Unknown on the wire, one denial
    // row) the router gives, so flag-off and bare-name calls cannot reach a revoked peer.
    if let DeviceResolution::Resolved(id) = &resolution {
        if app.revocations().is_revoked(id) {
            return DeviceResolution::Revoked;
        }
    }
    resolution
}

/// Add the versioned `service` member to a refusal's data when the argument was a URI.
///
/// The member is additive beside `device`, which an old reader still reads unchanged (ADR §6); a
/// bare argument's data is returned exactly as it was.
pub(super) fn with_service_ref(mut data: Value, uri: Option<&ServiceUri>) -> Value {
    if let Some(uri) = uri {
        data["service"] = json!(ServiceRef::new(uri.scheme(), uri.authority().clone()));
    }
    data
}

/// The sentence and data an unresolved device argument is refused with.
///
/// The wire code stays the plan's one scope refusal, so the data always names the `device` value
/// as sent. When the value was merely ambiguous the data also carries a bounded
/// [`crate::mcp::next_step`]: that refusal is the caller's to fix with the machine id. Every other
/// resolution keeps its answer byte-identical.
pub(super) fn device_resolution_refusal(
    requested: &str,
    resolution: &DeviceResolution,
) -> (String, Value) {
    let message = match resolution {
        DeviceResolution::Ambiguous => format!(
            "device name {requested} is ambiguous: it matches more than one \
             machine in this token's fleet; use the machine id instead"
        ),
        DeviceResolution::AmbiguousService(candidates) => format!(
            "device {requested} is ambiguous: it names a service offered by more \
             than one machine in this token's fleet: {}; use the machine id instead",
            crate::mcp::device_list_bounded(candidates)
        ),
        _ => format!(
            "device {requested} is not permitted by this token; it is not in the \
             token's fleet. Mint a token that includes it, or call a machine the \
             token lists"
        ),
    };
    let mut data = json!({ "device": requested });
    if matches!(
        resolution,
        DeviceResolution::Ambiguous | DeviceResolution::AmbiguousService(_)
    ) {
        data["next"] = crate::mcp::next_step(
            "use_machine_id",
            "the name matches more than one machine; retry with the machine id from the Machines page",
        );
    }
    (message, data)
}

/// What an aggregate `tools/call` carried as `params.arguments.device`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum AggregateDeviceArgument {
    /// A non-empty string, used exactly as sent.
    Named(String),
    /// No device argument at all: the call may default to the only device in scope.
    Absent,
    /// Present but not a non-empty string: refused as it always was.
    Invalid,
}

/// Remove `params.arguments.device` from a `tools/call`, saying what was there.
pub(super) fn take_aggregate_device(request: &mut Value) -> AggregateDeviceArgument {
    let Some(arguments) = request
        .get_mut("params")
        .and_then(|params| params.get_mut("arguments"))
    else {
        return AggregateDeviceArgument::Absent;
    };
    if arguments.is_null() {
        return AggregateDeviceArgument::Absent;
    }
    let Some(arguments) = arguments.as_object_mut() else {
        return AggregateDeviceArgument::Invalid;
    };
    match arguments.remove("device") {
        None => AggregateDeviceArgument::Absent,
        Some(Value::String(device)) if !device.is_empty() => AggregateDeviceArgument::Named(device),
        _ => AggregateDeviceArgument::Invalid,
    }
}

/// Decide the device for a `tools/call` that omitted `params.arguments.device`.
///
/// One device in scope is the default; none or several refuse with a sentence naming the
/// candidates (bounded), because the caller has to pick and the console will not guess.
fn default_aggregate_device(devices: &[DeviceRef]) -> Result<String, String> {
    match devices {
        [only] => Ok(only.id.clone()),
        [] => Err(
            "invalid params: tools/call omitted params.arguments.device, and no device is \
             registered in this token's scope; connect or register a device, or pass \
             params.arguments.device"
                .to_owned(),
        ),
        several => Err(format!(
            "invalid params: tools/call omitted params.arguments.device, and this token reaches \
             {} devices: {}; pass the device id or a unique device name",
            several.len(),
            crate::mcp::device_list_bounded(several),
        )),
    }
}

/// The device a `tools/call` acts on: the argument when given, else the only device in scope.
///
/// An explicit value is returned untouched, so its later resolution and refusals are exactly what
/// they were; only an omitted one can be filled in.
pub(super) fn aggregate_call_device(
    taken: AggregateDeviceArgument,
    devices: &[DeviceRef],
) -> Result<String, String> {
    match taken {
        AggregateDeviceArgument::Named(device) => Ok(device),
        AggregateDeviceArgument::Absent => default_aggregate_device(devices),
        AggregateDeviceArgument::Invalid => {
            Err("invalid params: tools/call requires params.arguments.device".to_owned())
        }
    }
}

/// P4-3's one call into the router for a parsed `mcp://` argument.
///
/// Every fact is the door's existing state: the caller's verified workspace and its epoch, the
/// token's allow-list already narrowed to this workspace, the online holders from the directory,
/// and the workspace profile as the one `permits` answer. The §2.1 request is built here from the
/// parsed `ServiceRef`, never from caller-supplied JSON. No device is called, no row is written,
/// no grant is minted: the door maps the decision.
pub(super) fn route_aggregate_device(
    app: &AppState,
    uri: &ServiceUri,
    devices: &[DeviceRef],
    credential_epoch: u64,
) -> crate::router::RouteDecision {
    use summrise_protocol::{ResolveRequest, ResolveRequestV1};

    let workspace = app.principal().workspace;
    let workspace_epoch = app.workspace().grant_epoch;
    let scope: Vec<String> = devices.iter().map(|device| device.id.clone()).collect();
    let devices: Vec<crate::router::ResolveDevice> = devices
        .iter()
        .map(|device| crate::router::ResolveDevice {
            id: device.id.clone(),
            name: device.name.clone(),
        })
        .collect();
    let holders = app.channels.route_service(&workspace, uri.authority());
    let request = ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
        uri.scheme(),
        uri.authority().clone(),
    )));
    let permits = |id: &str| app.workspace().permits_device(id);
    crate::router::route(crate::router::RouteInput {
        request: &request,
        scope: &crate::router::ResolveScope {
            workspace_epoch,
            credential_epoch,
            allowed: &scope,
            devices: &devices,
        },
        holders: &holders,
        permits: &permits,
        revoked: &|id: &str| app.revocations().is_revoked(id),
    })
}

/// The bounded candidates a router reply names, in the legacy list shape the refusal renders.
pub(super) fn reply_holders(reply: &summrise_protocol::ResolveReply) -> Vec<DeviceRef> {
    reply
        .holders
        .iter()
        .map(|holder| DeviceRef {
            id: holder.id.clone(),
            name: holder.name.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use summrise_protocol::UriScheme;

    fn device(id: &str, name: Option<&str>) -> DeviceRef {
        DeviceRef {
            id: id.to_owned(),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn a_device_name_resolves_only_within_the_scope() {
        let fleet = vec![
            device("a", Some("ALPHA")),
            device("b", Some("BETA")),
            device("c", Some("GAMMA")),
        ];
        let allowed = vec!["a".to_string(), "b".to_string()];
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "b", &[]),
            DeviceResolution::Resolved("b".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "BETA", &[]),
            DeviceResolution::Resolved("b".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "GAMMA", &[]),
            DeviceResolution::OutOfScope
        );
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "nope", &[]),
            DeviceResolution::Unknown
        );
    }

    #[test]
    fn an_unknown_machine_is_not_a_scope_refusal() {
        let fleet = vec![device("a", Some("ALPHA"))];
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet, &fleet, "deadbeef", &[]),
            DeviceResolution::Unknown
        );
        // A machine that exists outside the token is the scope's refusal, not a typo.
        let fleet = vec![device("a", Some("ALPHA")), device("b", Some("BETA"))];
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet[..1], &fleet, "BETA", &[]),
            DeviceResolution::OutOfScope
        );
    }

    #[test]
    fn a_shared_device_name_is_ambiguous() {
        let fleet = vec![device("a", Some("SAME")), device("b", Some("SAME"))];
        assert_eq!(
            resolve_aggregate_device(&["a".into(), "b".into()], &fleet, &fleet, "SAME", &[]),
            DeviceResolution::Ambiguous
        );
        // The same name outside the scope is not a match at all.
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet[..1], &fleet, "SAME", &[]),
            DeviceResolution::Resolved("a".to_owned())
        );
    }

    /// A service name is a routing hint only after ids and device names: one in-scope device that
    /// registered it is the answer, and none stays the unknown-device refusal.
    #[test]
    fn a_service_name_routes_to_the_one_machine_offering_it() {
        let fleet = vec![device("a", Some("ALPHA")), device("b", None)];
        let offering = vec![fleet[1].clone()];

        assert_eq!(
            resolve_aggregate_device(
                &["a".into(), "b".into()],
                &fleet,
                &fleet,
                "files",
                &offering
            ),
            DeviceResolution::Resolved("b".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&["a".into(), "b".into()], &fleet, &fleet, "files", &[]),
            DeviceResolution::Unknown,
            "no machine registered it, so it is the unknown-device refusal"
        );
        // An explicit id or device name wins over a service with the same spelling.
        assert_eq!(
            resolve_aggregate_device(&["a".into(), "b".into()], &fleet, &fleet, "a", &offering),
            DeviceResolution::Resolved("a".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(
                &["a".into(), "b".into()],
                &fleet,
                &fleet,
                "ALPHA",
                &offering
            ),
            DeviceResolution::Resolved("a".to_owned())
        );
    }

    /// Several machines offering one service are never resolved by order: the candidates are
    /// carried back so the refusal can name them, and the sentence stays bounded.
    #[test]
    fn a_service_offered_by_several_machines_is_ambiguous_and_bounded() {
        let fleet: Vec<DeviceRef> = (0..12)
            .map(|index| device(&format!("d{index:02}"), None))
            .collect();
        let offering = fleet.clone();

        let DeviceResolution::AmbiguousService(candidates) =
            resolve_aggregate_device(&[], &fleet, &fleet, "files", &offering)
        else {
            panic!("twelve machines offering one name is ambiguous");
        };
        assert_eq!(candidates.len(), 12);
        let listed = crate::mcp::device_list_bounded(&candidates);
        assert!(listed.contains("d00") && listed.contains("d09"), "{listed}");
        assert!(
            !listed.contains("d10") && listed.contains("and 2 more"),
            "the list is capped and the rest counted: {listed}"
        );
    }

    #[test]
    fn a_device_argument_without_the_marker_stays_the_legacy_path() {
        assert_eq!(aggregate_service_uri("files"), Ok(None));
        assert_eq!(aggregate_service_uri("ALPHA"), Ok(None));
        assert_eq!(aggregate_service_uri(&"ab".repeat(32)), Ok(None));
    }

    #[test]
    fn a_device_argument_with_the_marker_is_a_uri_or_a_refusal() {
        let mcp = aggregate_service_uri("mcp://files")
            .expect("parses")
            .expect("a URI");
        assert_eq!(mcp.scheme(), UriScheme::Mcp);
        assert_eq!(mcp.authority().as_str(), "files");
        let panel = aggregate_service_uri("panel://deadbeef")
            .expect("parses")
            .expect("a URI");
        assert_eq!(panel.scheme(), UriScheme::Panel);

        assert_eq!(
            aggregate_service_uri("http://files"),
            Err(ServiceUriError::UnknownScheme {
                scheme: "http".to_owned()
            })
        );
        assert_eq!(
            aggregate_service_uri("mcp://"),
            Err(ServiceUriError::MissingAuthority)
        );
        assert_eq!(
            aggregate_service_uri("mcp://files/read"),
            Err(ServiceUriError::ReservedPart { part: '/' })
        );
    }

    #[test]
    fn a_service_uri_resolves_only_the_holders() {
        assert_eq!(resolve_service_uri(&[]), DeviceResolution::Unknown);
        let one = vec![device("a", None)];
        assert_eq!(
            resolve_service_uri(&one),
            DeviceResolution::Resolved("a".to_owned())
        );
        let two = vec![device("a", None), device("b", None)];
        assert_eq!(
            resolve_service_uri(&two),
            DeviceResolution::AmbiguousService(two.clone())
        );
    }

    #[test]
    fn a_uri_refusal_carries_the_versioned_service_ref() {
        let uri = ServiceUri::parse("mcp://files").expect("parses");
        assert_eq!(
            with_service_ref(json!({ "device": "mcp://files" }), Some(&uri)),
            json!({
                "device": "mcp://files",
                "service": { "v": 1, "scheme": "mcp", "name": "files" }
            })
        );
        // A bare argument's data is unchanged: no member is invented for it.
        assert_eq!(
            with_service_ref(json!({ "device": "files" }), None),
            json!({ "device": "files" })
        );
    }

    #[test]
    fn the_aggregate_strips_the_device_before_forwarding() {
        let mut request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "a"}}});
        assert_eq!(
            take_aggregate_device(&mut request),
            AggregateDeviceArgument::Named("a".to_owned())
        );
        assert!(request["params"]["arguments"].get("device").is_none());
        assert_eq!(request["params"]["arguments"]["path"], json!("C:\\x"));
    }

    #[test]
    fn a_malformed_device_is_refused_and_an_absent_one_is_told_apart() {
        let mut request = json!({"method": "tools/call", "params": {"name": "x"}});
        assert_eq!(
            take_aggregate_device(&mut request),
            AggregateDeviceArgument::Absent
        );
        let mut request = json!({"method": "tools/call", "params": {"name": "x", "arguments": {}}});
        assert_eq!(
            take_aggregate_device(&mut request),
            AggregateDeviceArgument::Absent
        );
        for arguments in [json!({"device": ""}), json!({"device": 7})] {
            let mut request =
                json!({"method": "tools/call", "params": {"name": "x", "arguments": arguments}});
            assert_eq!(
                take_aggregate_device(&mut request),
                AggregateDeviceArgument::Invalid
            );
        }
    }

    #[test]
    fn an_omitted_device_defaults_only_when_one_is_in_scope() {
        let fleet = vec![device("a", Some("ALPHA")), device("b", Some("BETA"))];
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Absent, &fleet[..1]),
            Ok("a".to_owned())
        );
        let none = aggregate_call_device(AggregateDeviceArgument::Absent, &[])
            .expect_err("no device is not a default");
        assert!(none.contains("no device"), "{none}");
        assert!(none.contains("params.arguments.device"), "{none}");
        let several = aggregate_call_device(AggregateDeviceArgument::Absent, &fleet)
            .expect_err("several devices are not a default");
        assert!(several.contains("a (ALPHA)"), "{several}");
        assert!(several.contains("b (BETA)"), "{several}");
        assert!(several.contains("2 devices"), "{several}");
        // An explicit value is used exactly as sent, known or not: the existing resolution owns
        // the rest of the story.
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Named("b".to_owned()), &fleet),
            Ok("b".to_owned())
        );
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Named("nope".to_owned()), &fleet),
            Ok("nope".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet[..1], &fleet, "nope", &[]),
            DeviceResolution::Unknown
        );
        // A malformed argument is still the old refusal even when a default exists.
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Invalid, &fleet[..1]),
            Err("invalid params: tools/call requires params.arguments.device".to_owned())
        );
    }
}
