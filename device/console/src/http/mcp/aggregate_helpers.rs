//! The aggregate transport's device resolution and refusal helpers.

use super::*;

/// The token's allowed devices that are still registered, as `(id, name)`.
pub(crate) fn aggregate_devices(app: &AppState, allowed: &[String]) -> Vec<DeviceRef> {
    // Only owned rows may be named in an aggregate answer: the ownership filter runs before the
    // token's allow-list is applied, never the other way round.
    let devices =
        crate::mcp::aggregate_devices_for(&lock(&app.devices), &app.principal().workspace);
    allowed
        .iter()
        .filter_map(|id| devices.iter().find(|device| &device.id == id).cloned())
        .collect()
}

/// Every registered machine, as `(id, name)`: the fleet an aggregate argument is checked against.
///
/// The scope check uses this only to tell "not in this token's fleet" from "no such machine"; the
/// resolved id still has to come from the token's own list.
pub(crate) fn fleet_devices(app: &AppState) -> Vec<DeviceRef> {
    crate::mcp::aggregate_devices_for(&lock(&app.devices), &app.principal().workspace)
        .into_iter()
        .map(|device| DeviceRef {
            id: device.id,
            name: device.name,
        })
        .collect()
}

/// The one wrong-door refusal: `panel://` at the MCP router, before any lookup.
pub(crate) async fn refuse_wrong_door(
    app: &AppState,
    id: Value,
    requested: &str,
    uri: &ServiceUri,
    token_id: Option<&str>,
) -> Response {
    app.record_facts(AuditFacts {
        kind: "denied",
        device_id: Some(requested),
        status: StatusCode::BAD_REQUEST,
        detail: Some("wrong_door"),
        tool: None,
        token_id,
        caller: Some(Caller::Client),
        trace: None,
        txn: None,
        machine_seq: None,
    })
    .await;
    jsonrpc_error(
        StatusCode::BAD_REQUEST,
        id,
        -32602,
        "panel:// addresses the device panel; pass mcp:// or a device id/name",
        Some(with_service_ref(json!({ "device": requested }), Some(uri))),
    )
}

/// The one URI refusal: a `://` value that did not parse, or a router wire refusal. `uri` is
/// present only when the value parsed, so a `service` member is added only then.
pub(crate) async fn refuse_service_uri(
    app: &AppState,
    id: Value,
    requested: &str,
    uri: Option<&ServiceUri>,
    reason: &str,
    token_id: Option<&str>,
) -> Response {
    app.record_facts(AuditFacts {
        kind: "denied",
        device_id: Some(requested),
        status: StatusCode::BAD_REQUEST,
        detail: Some("service_uri"),
        tool: None,
        token_id,
        caller: Some(Caller::Client),
        trace: None,
        txn: None,
        machine_seq: None,
    })
    .await;
    jsonrpc_error(
        StatusCode::BAD_REQUEST,
        id,
        -32602,
        &format!("invalid service URI {requested}: {reason}"),
        Some(with_service_ref(json!({ "device": requested }), uri)),
    )
}
