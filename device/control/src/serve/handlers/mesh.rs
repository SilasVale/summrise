//! The mesh routes (`/mesh`, `/fleet/:id/mesh`): the brokers this hub knows, their health and
//! one device's readiness across them.
//!
//! Ported from the console's `http/mesh.rs` with the live probes moved behind the
//! [`MeshReadiness`](super::super::state::MeshReadiness) seam: the control role owns the
//! configured mesh record (workspace record, else `ControlConfig.mesh_broker`) and the
//! JSON shapes like the console, while the readiness source (S4/hub-role/S3's mesh session
//! state) supplies which endpoints answer and whether one device is registered. With no
//! source wired, every configured endpoint is reported unreachable and one device's answer is
//! the typed offline state — never a fake reachable.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use crate::workspace::Workspace;

use super::super::state::{BrokerHealth, ControlCaller, ControlState, DeviceMeshView};

/// The configured mesh record in force: the workspace's own record when an admin wrote one,
/// else the deployment's fallback from `ControlConfig`.
pub fn effective_mesh(state: &ControlState) -> Option<(String, summrise_mesh::BrokerTrust)> {
    let workspace: Workspace = state.workspace();
    if let Some(mesh) = workspace.mesh.as_ref() {
        return Some((mesh.broker.clone(), mesh.pins.clone()));
    }
    let config = &state.role().config;
    config
        .mesh_broker
        .clone()
        .map(|broker| (broker, config.mesh_broker_trust.clone()))
}

/// The broker endpoints this hub would ask, in configured order. An unparseable stored value
/// is a configuration error, not an empty set.
fn mesh_endpoints(
    broker: &str,
    trust: &summrise_mesh::BrokerTrust,
) -> Result<Vec<summrise_mesh::BrokerEndpoint>, summrise_mesh::RendezvousError> {
    summrise_mesh::parse_broker_list_trusted(broker, trust)
}

/// One endpoint as the view spells it: the origin without a trailing slash.
fn endpoint_url(endpoint: &summrise_mesh::BrokerEndpoint) -> String {
    endpoint.origin.to_string().trim_end_matches('/').to_owned()
}

/// Per-endpoint health from the seam: the source's answer when it has one (mapped into
/// configured order), else every endpoint offline. The view never invents a reachable broker.
async fn broker_health(state: &ControlState, urls: &[String]) -> Vec<BrokerHealth> {
    match state.mesh_readiness().broker_health(urls).await {
        Some(list) if list.len() == urls.len() => list,
        Some(list) => {
            // A source that answers a partial list is aligned by url; a missing url is offline.
            urls.iter()
                .map(|url| {
                    list.iter()
                        .find(|entry| &entry.url == url)
                        .cloned()
                        .unwrap_or_else(|| BrokerHealth {
                            url: url.clone(),
                            reachable: false,
                        })
                })
                .collect()
        }
        None => urls
            .iter()
            .map(|url| BrokerHealth {
                url: url.clone(),
                reachable: false,
            })
            .collect(),
    }
}

/// `GET /mesh`: whether this hub has a mesh view at all, and which endpoints it would ask.
///
/// Answers 200 in both cases: "no mesh configured" is a fact about the deployment, not a
/// failure of the request. `broker` is the legacy primary origin; `brokers` is one
/// `{url, reachable}` per configured endpoint, in order. A stored value that does not parse is
/// refused whole (502 `invalid_broker_configuration`): no endpoint is probed from a list the
/// parser rejected.
pub async fn mesh_status(State(state): State<ControlState>, _caller: ControlCaller) -> Response {
    let Some((broker, trust)) = effective_mesh(&state) else {
        return Json(json!({
            "configured": false,
            "broker": null,
            "brokers": [],
            "pinned": false,
            "pins": [],
        }))
        .into_response();
    };
    let pins: Vec<String> = trust
        .pins()
        .iter()
        .map(|pin| crate::hex::encode(pin))
        .collect();
    let endpoints = match mesh_endpoints(&broker, &trust) {
        Ok(endpoints) => endpoints,
        Err(error) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "configured": true,
                    "broker": null,
                    "brokers": [],
                    "pinned": !pins.is_empty(),
                    "pins": pins,
                    "error": "invalid_broker_configuration",
                    "detail": error.to_string(),
                })),
            )
                .into_response();
        }
    };
    let urls: Vec<String> = endpoints.iter().map(endpoint_url).collect();
    let brokers = broker_health(&state, &urls).await;
    Json(json!({
        "configured": true,
        "broker": urls.first().cloned().unwrap_or(broker),
        "brokers": brokers,
        "pinned": !pins.is_empty(),
        "pins": pins,
    }))
    .into_response()
}

/// One readiness answer on the wire: the typed offline view (configured endpoints, none
/// reachable). A source that says "offline" answers exactly this, and so does a hub with no
/// source at all.
fn offline_body(urls: &[String], brokers: Option<Vec<BrokerHealth>>) -> Value {
    let brokers = brokers.unwrap_or_else(|| {
        urls.iter()
            .map(|url| BrokerHealth {
                url: url.clone(),
                reachable: false,
            })
            .collect()
    });
    json!({
        "configured": true,
        "reachable": false,
        "candidates": 0,
        "brokers": brokers,
    })
}

/// `GET /fleet/:id/mesh`: one device's mesh readiness across the configured endpoints.
///
/// No mesh configured: 503 `{configured:false,error:"no_mesh_broker"}`. Unknown device: the
/// route's usual closed 404. Unparseable stored mesh: 502 `invalid_broker_configuration`.
/// With a mesh and a registered device: 200 `{configured:true,reachable,candidates,brokers}`,
/// where `reachable` is candidate liveness (a registration says a dial could reach the peer -
/// never that the machine is present) and comes only from the readiness source; with no
/// source the answer is the typed offline state.
pub async fn fleet_mesh(
    State(state): State<ControlState>,
    Path(device_id): Path<String>,
    caller: ControlCaller,
) -> Response {
    let Some((broker, trust)) = effective_mesh(&state) else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({
                "configured": false,
                "error": "no_mesh_broker",
            })),
        )
            .into_response();
    };
    // The registry is the authority on whether this id exists in this workspace.
    if let Err(error) = state.device_for(&caller.principal(), &device_id, "workspace_device_denied")
    {
        return error.into_response();
    }
    let pins: Vec<String> = trust
        .pins()
        .iter()
        .map(|pin| crate::hex::encode(pin))
        .collect();
    let endpoints = match mesh_endpoints(&broker, &trust) {
        Ok(endpoints) => endpoints,
        Err(error) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "configured": true,
                    "error": "invalid_broker_configuration",
                    "detail": error.to_string(),
                    "brokers": [],
                })),
            )
                .into_response();
        }
    };
    let urls: Vec<String> = endpoints.iter().map(endpoint_url).collect();
    let now = state.now_ms();
    let workspace = state.workspace_id();
    let answer = state
        .mesh_readiness()
        .device_readiness(&workspace, &device_id, now)
        .await;
    let body = match answer {
        Some(DeviceMeshView::Reachable {
            candidates,
            brokers,
        }) => json!({
            "configured": true,
            "reachable": true,
            "candidates": candidates.min(summrise_mesh::MAX_CANDIDATES),
            "brokers": brokers,
            "pinned": !pins.is_empty(),
            "pins": pins,
        }),
        Some(DeviceMeshView::Offline { brokers }) => {
            let mut body = offline_body(&urls, Some(brokers));
            body["pinned"] = json!(!pins.is_empty());
            body["pins"] = json!(pins);
            body
        }
        None => {
            let mut body = offline_body(&urls, None);
            body["pinned"] = json!(!pins.is_empty());
            body["pins"] = json!(pins);
            body
        }
    };
    Json(body).into_response()
}
