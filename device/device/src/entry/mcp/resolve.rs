//! The aggregate `device` argument and the resolution-to-wire mapping.
//!
//! Resolution itself is control's (`McpControl::resolve`); this module takes the argument out of a
//! `tools/call`, parses the reserved `://` marker, and renders every [`Resolution`] into the exact
//! rev 1 §4 / §6 wire refusal. The `/mcp/:device` wire 404 and policy 403 live here too so a
//! handler never hand-builds a refusal sentence.

use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{json, Value};

use summrise_protocol::{ServiceRef, ServiceUri, ServiceUriError, UriScheme};

use super::control::Resolution;
use super::credentials::{device_door, short_device_id};
use super::present::{device_list_bounded, next_step};
use super::wire::{jsonrpc_error, WireError};

/// What an aggregate `tools/call` carried as `params.arguments.device`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AggregateDeviceArgument {
    /// A non-empty string, used exactly as sent.
    Named(String),
    /// No device argument at all: the call may default to the only device in scope.
    Absent,
    /// Present but not a non-empty string: refused as it always was.
    Invalid,
}

/// Remove `params.arguments.device` from a `tools/call`, saying what was there.
pub(crate) fn take_aggregate_device(request: &mut Value) -> AggregateDeviceArgument {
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
pub(crate) fn default_aggregate_device(
    devices: &[super::control::DeviceRef],
) -> Result<String, String> {
    match devices {
        [only] => Ok(only.wire_id.clone()),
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
            device_list_bounded(several),
        )),
    }
}

/// The device a `tools/call` acts on: the argument when given, else the only device in scope.
pub(crate) fn aggregate_call_device(
    taken: AggregateDeviceArgument,
    devices: &[super::control::DeviceRef],
) -> Result<String, String> {
    match taken {
        AggregateDeviceArgument::Named(device) => Ok(device),
        AggregateDeviceArgument::Absent => default_aggregate_device(devices),
        AggregateDeviceArgument::Invalid => {
            Err("invalid params: tools/call requires params.arguments.device".to_owned())
        }
    }
}

/// The URI a `device` argument spells, or `None` when it is the legacy bare value.
///
/// `://` is the reserved marker: a value carrying it is a URI attempt, so a parse failure is
/// refused as a URI and never re-read as a device id or name.
pub(crate) fn aggregate_service_uri(
    requested: &str,
) -> Result<Option<ServiceUri>, ServiceUriError> {
    match ServiceUri::parse(requested) {
        Ok(uri) => Ok(Some(uri)),
        Err(ServiceUriError::NotAUri) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Add the versioned `service` member to a refusal's data when the argument was a URI.
pub(crate) fn with_service_ref(mut data: Value, uri: Option<&ServiceUri>) -> Value {
    if let Some(uri) = uri {
        data["service"] = json!(ServiceRef::new(uri.scheme(), uri.authority().clone()));
    }
    data
}

/// A refusal that is a JSON-RPC error answer: the handler passes the request id and renders it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct JsonRpcRefusal {
    /// HTTP status.
    pub status: StatusCode,
    /// JSON-RPC error code.
    pub code: i64,
    /// JSON-RPC error message.
    pub message: String,
    /// Optional structured data.
    pub data: Option<Value>,
}

impl JsonRpcRefusal {
    /// Render the answer with the request's own id.
    pub(crate) fn into_response(self, id: Value) -> Response {
        jsonrpc_error(self.status, id, self.code, &self.message, self.data)
    }

    /// Render the refusal for an MCP client: the same JSON-RPC error at HTTP 200.
    ///
    /// MCP clients report a non-2xx status as a transport failure and hide the error's message;
    /// the 200 status lets the client surface the machine, the reason and the next action. Doors
    /// that are not MCP clients (and tests pinning HTTP semantics) keep `into_response`.
    pub(crate) fn into_mcp_response(self, id: Value) -> Response {
        jsonrpc_error(StatusCode::OK, id, self.code, &self.message, self.data)
    }
}

/// The one unknown-device answer (`404 -32602`): a machine that does not exist in the fleet.
pub(crate) fn unknown_device_refusal(requested: &str, uri: Option<&ServiceUri>) -> JsonRpcRefusal {
    JsonRpcRefusal {
        status: StatusCode::NOT_FOUND,
        code: -32602,
        message: format!(
            "unknown device: {requested} is not in this console's fleet; check the id on \
             the Machines page"
        ),
        data: Some(with_service_ref(json!({ "device": requested }), uri)),
    }
}

/// The one workspace-profile refusal (`403 -32001`): the device resolved, the profile did not
/// admit it.
pub(crate) fn workspace_policy_refusal(device_id: &str) -> JsonRpcRefusal {
    JsonRpcRefusal {
        status: StatusCode::FORBIDDEN,
        code: -32001,
        message: format!(
            "device {device_id} is not permitted by this workspace's policy; an admin can grant \
             it on the workspace page"
        ),
        data: Some(json!({ "device": device_id })),
    }
}

/// The sentence and data an unresolved device argument is refused with.
pub(crate) fn device_resolution_refusal(
    requested: &str,
    uri: Option<&ServiceUri>,
    resolution: &Resolution,
) -> JsonRpcRefusal {
    let (message, data, next) = match resolution {
        Resolution::Ambiguous(_) => (
            format!(
                "device name {requested} is ambiguous: it matches more than one \
                 machine in this token's fleet; use the machine id instead"
            ),
            json!({ "device": requested }),
            true,
        ),
        Resolution::AmbiguousService(candidates) => (
            format!(
                "device {requested} is ambiguous: it names a service offered by more \
                 than one machine in this token's fleet: {}; use the machine id instead",
                device_list_bounded(candidates)
            ),
            json!({ "device": requested }),
            true,
        ),
        Resolution::PolicyDenied { .. } => (
            format!(
                "device {requested} is not permitted by this workspace's policy; an admin can \
                 grant it on the workspace page"
            ),
            json!({ "device": requested }),
            false,
        ),
        _ => (
            format!(
                "device {requested} is not permitted by this token; it is not in the \
                 token's fleet. Mint a token that includes it, or call a machine the \
                 token lists"
            ),
            json!({ "device": requested }),
            false,
        ),
    };
    let mut data = with_service_ref(data, uri);
    if next {
        data["next"] = json!(next_step(
            "use_machine_id",
            "the name matches more than one machine; retry with the machine id from the Machines page",
        ));
    }
    JsonRpcRefusal {
        status: StatusCode::FORBIDDEN,
        code: -32001,
        message,
        data: Some(data),
    }
}

/// The one wrong-door refusal (`400 -32602`): `panel://` at the MCP router, before any lookup.
pub(crate) fn wrong_door_refusal(requested: &str, uri: &ServiceUri) -> JsonRpcRefusal {
    JsonRpcRefusal {
        status: StatusCode::BAD_REQUEST,
        code: -32602,
        message: "panel:// addresses the device panel; pass mcp:// or a device id/name".to_owned(),
        data: Some(with_service_ref(json!({ "device": requested }), Some(uri))),
    }
}

/// The one URI refusal (`400 -32602`): a `://` value that did not parse, or a router wire refusal.
pub(crate) fn service_uri_refusal(
    requested: &str,
    uri: Option<&ServiceUri>,
    reason: &str,
) -> JsonRpcRefusal {
    JsonRpcRefusal {
        status: StatusCode::BAD_REQUEST,
        code: -32602,
        message: format!("invalid service URI {requested}: {reason}"),
        data: Some(with_service_ref(json!({ "device": requested }), uri)),
    }
}

/// The control denial detail for one failed resolution (Q6: one denied row through control).
pub(crate) fn control_denial_detail(resolution: &Resolution) -> &'static str {
    match resolution {
        Resolution::Resolved(_) => "resolved",
        Resolution::Unknown => "unknown_device",
        Resolution::OutOfScope => "device_not_permitted",
        Resolution::Ambiguous(_) | Resolution::AmbiguousService(_) => "device_not_permitted",
        Resolution::PolicyDenied {
            workspace_mismatch: true,
        } => "workspace_mismatch",
        Resolution::PolicyDenied {
            workspace_mismatch: false,
        } => "workspace_policy_denied",
        Resolution::Revoked => "revoked_peer",
    }
}

/// Map a control resolution to either the resolved target or its closed wire refusal.
///
/// The anti-oracle rule (rev 1 §4): unknown, out-of-scope and revoked produce **byte-identical**
/// `404 -32602` bodies and data; only control's denial detail tells them apart. Ambiguous and
/// ambiguous-service are `403 -32001`; policy is `403 -32001` with the workspace-policy sentence.
pub(crate) fn resolve_for_wire(
    requested: &str,
    uri: Option<&ServiceUri>,
    resolution: Resolution,
) -> Result<super::control::DeviceRef, JsonRpcRefusal> {
    match resolution {
        Resolution::Resolved(device) => Ok(device),
        Resolution::Unknown | Resolution::OutOfScope | Resolution::Revoked => {
            Err(unknown_device_refusal(requested, uri))
        }
        Resolution::Ambiguous(_) | Resolution::AmbiguousService(_) => {
            Err(device_resolution_refusal(requested, uri, &resolution))
        }
        Resolution::PolicyDenied { workspace_mismatch } => {
            if workspace_mismatch {
                Err(JsonRpcRefusal {
                    status: StatusCode::FORBIDDEN,
                    code: -32001,
                    message: format!(
                        "device {requested} is not permitted by this workspace's policy; an admin \
                         can grant it on the workspace page"
                    ),
                    data: Some(json!({ "device": requested })),
                })
            } else {
                Err(workspace_policy_refusal(requested))
            }
        }
    }
}

/// The 404 for a device door that names no machine in the hub's fleet.
pub(crate) fn unknown_device_wire(device_id: &str) -> WireError {
    WireError::not_found("unknown_device").saying(format!(
        "there is no machine {} in this console's fleet; check the id on the Machines page",
        short_device_id(device_id)
    ))
}

/// The 403 for a device door whose workspace profile denies the resolved machine.
pub(crate) fn workspace_policy_wire() -> WireError {
    WireError::forbidden("workspace_policy_denied")
}

/// The 403 a token/grant device door gives a revoked machine: same closed code as unknown.
pub(crate) fn revoked_device_wire(device_id: &str) -> WireError {
    unknown_device_wire(device_id)
}

/// A `panel://` or other non-`mcp` URI on a bare aggregate call's door name, for `/mcp/:device`
/// parity when a URI arrives there (device doors treat the path segment as an id, never a URI).
pub(crate) fn device_door_name(device_id: &str) -> String {
    device_door(device_id)
}

/// Whether the parsed URI names the device panel rather than an MCP service.
pub(crate) fn wrong_door_uri(uri: &ServiceUri) -> bool {
    uri.scheme() != UriScheme::Mcp
}

#[cfg(test)]
mod tests {
    use super::super::control::DeviceRef;
    use super::*;
    use axum::body::to_bytes;
    use axum::response::IntoResponse;
    use serde_json::json;

    async fn body_json(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn device(id: &str, name: Option<&str>) -> DeviceRef {
        DeviceRef {
            wire_id: id.to_owned(),
            name: name.map(str::to_owned),
            peer_id: "ab".repeat(32),
        }
    }

    #[test]
    fn take_aggregate_device_removes_the_argument_and_reports_its_shape() {
        let mut named =
            json!({"method":"tools/call","params":{"name":"x","arguments":{"device":"abc","n":1}}});
        assert_eq!(
            take_aggregate_device(&mut named),
            AggregateDeviceArgument::Named("abc".to_owned())
        );
        assert_eq!(named["params"]["arguments"], json!({"n":1}));

        let mut absent = json!({"method":"tools/call","params":{"arguments":{"n":1}}});
        assert_eq!(
            take_aggregate_device(&mut absent),
            AggregateDeviceArgument::Absent
        );
        let mut no_params = json!({"method":"tools/call"});
        assert_eq!(
            take_aggregate_device(&mut no_params),
            AggregateDeviceArgument::Absent
        );
        let mut null_arguments = json!({"method":"tools/call","params":{"arguments":null}});
        assert_eq!(
            take_aggregate_device(&mut null_arguments),
            AggregateDeviceArgument::Absent
        );

        let mut empty_arguments = json!({"method":"tools/call","params":{"arguments":{}}});
        assert_eq!(
            take_aggregate_device(&mut empty_arguments),
            AggregateDeviceArgument::Absent
        );
        for invalid in [json!({"device": ""}), json!({"device": 7}), json!([])] {
            let mut request = json!({"method":"tools/call","params":{"arguments": invalid}});
            assert_eq!(
                take_aggregate_device(&mut request),
                AggregateDeviceArgument::Invalid
            );
        }
    }

    #[test]
    fn an_omitted_device_defaults_only_when_scope_has_exactly_one() {
        let only = vec![device("a", Some("Alpha"))];
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Absent, &only).unwrap(),
            "a"
        );
        let none: Vec<DeviceRef> = vec![];
        let error = aggregate_call_device(AggregateDeviceArgument::Absent, &none).unwrap_err();
        assert!(error.contains("no device is registered in this token's scope"));
        let two = vec![device("a", Some("Alpha")), device("b", None)];
        let error = aggregate_call_device(AggregateDeviceArgument::Absent, &two).unwrap_err();
        assert!(error.contains("this token reaches 2 devices: a (Alpha), b; pass the device id"));
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Named("b".to_owned()), &two).unwrap(),
            "b"
        );
        assert!(
            aggregate_call_device(AggregateDeviceArgument::Invalid, &only)
                .unwrap_err()
                .contains("requires params.arguments.device")
        );
    }

    #[test]
    fn the_reserved_marker_decides_uri_vs_bare_and_a_bad_uri_is_not_a_bare_name() {
        assert_eq!(aggregate_service_uri("abc").unwrap(), None);
        let uri = aggregate_service_uri("mcp://runs.exec").unwrap().unwrap();
        assert_eq!(uri.as_str(), "mcp://runs.exec");
        let panel = aggregate_service_uri("panel://dev").unwrap().unwrap();
        assert!(wrong_door_uri(&panel));
        assert!(!wrong_door_uri(&uri));
        assert!(aggregate_service_uri("mcp://").is_err());
        assert!(aggregate_service_uri("nope://runs.exec").is_err());
        assert!(aggregate_service_uri("mcp://runs.exec/extra").is_err());
    }

    #[tokio::test]
    async fn unknown_device_is_404_minus_32602_with_data_and_service_ref_for_a_uri() {
        let refusal = unknown_device_refusal("abc", None);
        assert_eq!(refusal.status, StatusCode::NOT_FOUND);
        assert_eq!(refusal.code, -32602);
        let response = refusal.into_response(json!(9));
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            body_json(response).await,
            json!({
                "jsonrpc":"2.0","id":9,
                "error": {
                    "code": -32602,
                    "message": "unknown device: abc is not in this console's fleet; check the id on the Machines page",
                    "data": {"device":"abc"}
                }
            })
        );
        let uri = aggregate_service_uri("mcp://runs.exec").unwrap().unwrap();
        let refusal = unknown_device_refusal("mcp://runs.exec", Some(&uri));
        assert_eq!(
            refusal.data.unwrap()["service"],
            json!({"v": 1, "scheme": "mcp", "name": "runs.exec"})
        );
    }

    #[tokio::test]
    async fn ambiguous_name_is_403_minus_32001_with_the_use_machine_id_next_step() {
        let candidates = vec![device("a", None), device("b", None)];
        let refusal = device_resolution_refusal("dup", None, &Resolution::Ambiguous(candidates));
        assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        assert_eq!(refusal.code, -32001);
        let response = refusal.into_response(json!(1));
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = body_json(response).await;
        assert_eq!(
            body["error"]["message"],
            "device name dup is ambiguous: it matches more than one machine in this token's fleet; use the machine id instead"
        );
        assert_eq!(body["error"]["data"]["next"]["action"], "use_machine_id");
        assert!(body["error"]["data"]["next"]["hint"]
            .as_str()
            .unwrap()
            .contains("machine id"));
    }

    #[tokio::test]
    async fn ambiguous_service_names_the_bounded_candidates_and_keeps_a_service_ref() {
        let candidates = vec![device("a", Some("Alpha")), device("b", None)];
        let uri = aggregate_service_uri("mcp://runs.exec").unwrap().unwrap();
        let refusal = device_resolution_refusal(
            "mcp://runs.exec",
            Some(&uri),
            &Resolution::AmbiguousService(candidates),
        );
        assert_eq!(
            refusal.message,
            "device mcp://runs.exec is ambiguous: it names a service offered by more than one machine in this token's fleet: a (Alpha), b; use the machine id instead"
        );
        let data = refusal.data.unwrap();
        assert_eq!(data["service"]["name"], "runs.exec");
        assert_eq!(data["next"]["action"], "use_machine_id");
    }

    #[tokio::test]
    async fn unknown_out_of_scope_and_revoked_are_byte_identical_404s() {
        let unknown = resolve_for_wire("abc", None, Resolution::Unknown).unwrap_err();
        let out = resolve_for_wire("abc", None, Resolution::OutOfScope).unwrap_err();
        let revoked = resolve_for_wire("abc", None, Resolution::Revoked).unwrap_err();
        assert_eq!(unknown.status, StatusCode::NOT_FOUND);
        assert_eq!(unknown.code, -32602);
        assert_eq!(
            unknown, out,
            "out-of-scope must be byte-identical to unknown"
        );
        assert_eq!(
            unknown, revoked,
            "revoked must be byte-identical to unknown"
        );
        assert_eq!(
            unknown.message,
            "unknown device: abc is not in this console's fleet; check the id on the Machines page"
        );
        assert_eq!(unknown.data.unwrap(), json!({"device":"abc"}));
    }

    #[test]
    fn control_denial_details_distinguish_what_the_wire_collapses() {
        assert_eq!(
            control_denial_detail(&Resolution::Unknown),
            "unknown_device"
        );
        assert_eq!(
            control_denial_detail(&Resolution::OutOfScope),
            "device_not_permitted"
        );
        assert_eq!(control_denial_detail(&Resolution::Revoked), "revoked_peer");
        assert_eq!(
            control_denial_detail(&Resolution::Ambiguous(vec![])),
            "device_not_permitted"
        );
        assert_eq!(
            control_denial_detail(&Resolution::PolicyDenied {
                workspace_mismatch: false
            }),
            "workspace_policy_denied"
        );
        assert_eq!(
            control_denial_detail(&Resolution::PolicyDenied {
                workspace_mismatch: true
            }),
            "workspace_mismatch"
        );
    }

    #[tokio::test]
    async fn policy_denied_uses_the_workspace_policy_refusal_not_the_scope_sentence() {
        let refusal = device_resolution_refusal(
            "abc",
            None,
            &Resolution::PolicyDenied {
                workspace_mismatch: false,
            },
        );
        assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        assert_eq!(refusal.code, -32001);
        assert_eq!(
            refusal.message,
            "device abc is not permitted by this workspace's policy; an admin can grant it on the workspace page"
        );
        assert_eq!(refusal.data.unwrap(), json!({"device":"abc"}));
    }

    #[tokio::test]
    async fn wrong_door_is_400_minus_32602_and_names_the_panel_and_the_alternative() {
        let uri = aggregate_service_uri("panel://dev").unwrap().unwrap();
        let refusal = wrong_door_refusal("panel://dev", &uri);
        assert_eq!(refusal.status, StatusCode::BAD_REQUEST);
        assert_eq!(refusal.code, -32602);
        assert_eq!(
            refusal.message,
            "panel:// addresses the device panel; pass mcp:// or a device id/name"
        );
        let data = refusal.data.unwrap();
        assert_eq!(data["device"], "panel://dev");
        assert_eq!(data["service"]["scheme"], "panel");
    }

    #[tokio::test]
    async fn malformed_uri_refusal_keeps_the_reason_and_adds_service_only_when_parsed() {
        let refusal = service_uri_refusal("mcp://", None, "the URI has no authority");
        assert_eq!(refusal.status, StatusCode::BAD_REQUEST);
        assert_eq!(refusal.code, -32602);
        assert_eq!(
            refusal.message,
            "invalid service URI mcp://: the URI has no authority"
        );
        assert_eq!(refusal.data.unwrap(), json!({"device":"mcp://"}));
        let uri = aggregate_service_uri("mcp://runs.exec").unwrap().unwrap();
        let refusal = service_uri_refusal("mcp://runs.exec", Some(&uri), "stale epoch");
        assert!(refusal.data.unwrap()["service"].is_object());
    }

    #[test]
    fn resolve_for_wire_returns_the_target_only_for_resolved() {
        let target = device("a", Some("Alpha"));
        assert_eq!(
            resolve_for_wire("a", None, Resolution::Resolved(target.clone())).unwrap(),
            target
        );
        assert_eq!(
            resolve_for_wire("a", None, Resolution::Unknown)
                .unwrap_err()
                .status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            resolve_for_wire(
                "a",
                None,
                Resolution::PolicyDenied {
                    workspace_mismatch: true
                }
            )
            .unwrap_err()
            .status,
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn device_wire_404_and_policy_403_are_plain_error_shapes() {
        let unknown = unknown_device_wire("0123456789abcdef");
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            body_json(unknown.into_response()).await,
            json!({
                "error": "unknown_device",
                "message": "there is no machine 0123456789ab… in this console's fleet; check the id on the Machines page"
            })
        );
        let denied = workspace_policy_wire();
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            body_json(denied.into_response()).await,
            json!({"error":"workspace_policy_denied"})
        );
    }

    #[test]
    fn workspace_policy_refusal_matches_the_shared_policy_sentence() {
        let direct = workspace_policy_refusal("abcdef");
        let via = device_resolution_refusal(
            "abcdef",
            None,
            &Resolution::PolicyDenied {
                workspace_mismatch: false,
            },
        );
        assert_eq!(direct, via);
    }
}
