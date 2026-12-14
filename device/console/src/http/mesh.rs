//! The mesh routes (`/mesh`, `/fleet/:id/mesh`): the brokers this console knows, their health
//! and one device's readiness across them.
//!
//! Split from `http.rs` as the contiguous mesh section: the probe constants, the endpoint helpers,
//! the ordered probe join, the health view and the readiness answer. The router in `http.rs` still
//! owns the path registration; this module owns the handler bodies and the shapes on their wire.
//! Its reach into the parent is the shared seams every operator route uses: `AppState`, the
//! `OperatorSession` gate and the mesh's own broker vocabulary.

use super::*;

/// How long one broker gets to answer the console's `/health` probe on `GET /mesh`.
///
/// The view is an operator read, not a call path: a slow broker is reported unreachable rather
/// than holding the answer for a rendezvous timeout.
const MESH_HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);

/// How long one broker gets to answer a readiness lookup.
const MESH_READINESS_TIMEOUT: Duration = Duration::from_secs(3);

/// The broker endpoints this console would ask, in configured order.
///
/// The stored value is one origin today; it is read through the set grammar the mesh already
/// defines, so the view and its fan-out do not change when the configuration carries a list.
///
/// An unparseable stored value is a configuration error, not an empty set: the parse error is
/// propagated untouched so both mesh routes can name it instead of silently reporting no endpoints.
fn mesh_endpoints(
    broker: &str,
    trust: &summrise_mesh::BrokerTrust,
) -> Result<Vec<summrise_mesh::BrokerEndpoint>, summrise_mesh::RendezvousError> {
    summrise_mesh::parse_broker_list_trusted(broker, trust)
}

/// One endpoint as the view spells it: the origin without a trailing slash, exactly as the
/// configuration stores a single broker.
fn endpoint_url(endpoint: &summrise_mesh::BrokerEndpoint) -> String {
    endpoint.origin.to_string().trim_end_matches('/').to_owned()
}

/// Join indexed probe tasks back into configured order, one slot per url.
///
/// A lost task (panicked or aborted) leaves its slot empty and is filled by `missing` at its
/// own index: the result always has `urls.len()` members, in order, so a lost probe is named
/// in place rather than silently shortening the list.
pub(super) async fn join_in_order<V: 'static>(
    urls: &[String],
    mut probes: tokio::task::JoinSet<(usize, V)>,
    missing: impl Fn(&str) -> V,
) -> Vec<V> {
    let mut slots: Vec<Option<V>> = urls.iter().map(|_| None).collect();
    while let Some(joined) = probes.join_next().await {
        if let Ok((index, value)) = joined {
            slots[index] = Some(value);
        }
    }
    slots
        .into_iter()
        .zip(urls)
        .map(|(slot, url)| slot.unwrap_or_else(|| missing(url)))
        .collect()
}

/// One health probe per endpoint, concurrently, answered in configured order.
///
/// Each member is exactly `{url, reachable}`: an address and a boolean, never a peer id or a
/// count from the broker's table.
async fn broker_health_view(
    endpoints: &[summrise_mesh::BrokerEndpoint],
    trust: &summrise_mesh::BrokerTrust,
) -> Vec<serde_json::Value> {
    let urls: Vec<String> = endpoints.iter().map(endpoint_url).collect();
    let mut probes = tokio::task::JoinSet::new();
    for (index, url) in urls.iter().enumerate() {
        let url = url.clone();
        let trust = trust.clone();
        probes.spawn(async move {
            let reachable = summrise_mesh::broker_health(&url, MESH_HEALTH_TIMEOUT, &trust)
                .await
                .is_ok();
            (index, json!({ "url": url, "reachable": reachable }))
        });
    }
    join_in_order(
        &urls,
        probes,
        |url| json!({ "url": url, "reachable": false }),
    )
    .await
}

/// `GET /mesh`: whether this console has a mesh view at all, and which endpoints it would ask.
///
/// It answers 200 in both cases: "the operator did not configure it" is a fact about this console, not
/// a failure of the request. `broker` is the legacy primary origin; `brokers` is one
/// `{url, reachable}` per configured endpoint, in order, and carries nothing else.
/// A stored value that does not parse is refused whole (502 `invalid_broker_configuration`):
/// the trust half of the view still answers truthfully, but no endpoint is probed from a list
/// the parser rejected.
pub(super) async fn mesh_status(State(app): State<AppState>, _: OperatorSession) -> Response {
    let Some((broker, trust)) = app.effective_mesh() else {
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
    let brokers = broker_health_view(&endpoints, &trust).await;
    Json(json!({
        "configured": true,
        "broker": endpoints.first().map(endpoint_url).unwrap_or(broker),
        "brokers": brokers,
        "pinned": !pins.is_empty(),
        "pins": pins,
    }))
    .into_response()
}

/// One broker's answer to the readiness lookup.
pub(super) enum Readiness {
    /// The broker answered with this peer's candidates (possibly an empty list).
    Registered(Vec<summrise_mesh::Candidate>),
    /// The broker answered that it holds no fresh registration for the peer.
    Unknown,
    /// The broker did not answer; `kind` is the member name and `detail` the sentence.
    Failed { kind: &'static str, detail: String },
}

/// Ask every endpoint whether `device_id` is registered, concurrently.
///
/// The answers come back as `(url, readiness)` in configured order.
async fn readiness_answers(
    endpoints: &[summrise_mesh::BrokerEndpoint],
    trust: &summrise_mesh::BrokerTrust,
    device_id: &str,
    now_ms: u64,
) -> Vec<(String, Readiness)> {
    let urls: Vec<String> = endpoints.iter().map(endpoint_url).collect();
    let mut probes = tokio::task::JoinSet::new();
    for (index, endpoint) in endpoints.iter().enumerate() {
        let url = endpoint_url(endpoint);
        let trust = trust.clone();
        let device_id = device_id.to_owned();
        probes.spawn(async move {
            let answer = summrise_mesh::lookup_candidates(
                &url,
                &device_id,
                now_ms,
                MESH_READINESS_TIMEOUT,
                &trust,
            )
            .await;
            let readiness = match answer {
                Ok(candidates) => Readiness::Registered(candidates),
                Err(summrise_mesh::RendezvousError::UnknownPeer(_)) => Readiness::Unknown,
                Err(summrise_mesh::RendezvousError::Timeout) => Readiness::Failed {
                    kind: "broker_timeout",
                    detail: "the mesh broker did not answer in time".to_owned(),
                },
                Err(error) => Readiness::Failed {
                    kind: "broker_unreachable",
                    detail: error.to_string(),
                },
            };
            (index, (url, readiness))
        });
    }
    join_in_order(&urls, probes, |url| {
        (
            url.to_owned(),
            Readiness::Failed {
                kind: "broker_unreachable",
                detail: "the mesh broker probe did not complete".to_owned(),
            },
        )
    })
    .await
}

/// The readiness route's answer: one member per endpoint, and yes if any broker knows the peer.
///
/// `reachable` is candidate liveness, never presence: a registration says a dial could reach the
/// peer, not that the machine is present. A broker that answered "no such peer" is not an error;
/// only a broker that did not answer names `broker_unreachable`/`broker_timeout`.
pub(super) fn readiness_body(answers: &[(String, Readiness)]) -> (StatusCode, serde_json::Value) {
    let mut brokers = Vec::with_capacity(answers.len());
    let mut seen = std::collections::HashSet::new();
    let mut candidates = 0usize;
    let mut reachable = false;
    let mut answered = false;
    let mut all_timeout = true;
    let mut first_failure: Option<String> = None;
    // Invariant: `answers` is never empty here. The parser guarantees `Ok` yields at least one
    // endpoint (an unparseable stored value is refused by the handler before any fan-out), and
    // `join_in_order` guarantees one answer per endpoint, including for a lost probe task.
    for (url, readiness) in answers {
        match readiness {
            Readiness::Registered(list) => {
                reachable = true;
                answered = true;
                all_timeout = false;
                for candidate in list {
                    if seen.insert((candidate.kind.as_str(), candidate.addr.clone())) {
                        candidates += 1;
                    }
                }
                brokers.push(json!({ "url": url, "reachable": true }));
            }
            Readiness::Unknown => {
                answered = true;
                all_timeout = false;
                brokers.push(json!({ "url": url, "reachable": false }));
            }
            Readiness::Failed { kind, detail } => {
                if *kind != "broker_timeout" {
                    all_timeout = false;
                }
                if first_failure.is_none() && *kind == "broker_unreachable" {
                    first_failure = Some(detail.clone());
                }
                brokers.push(json!({ "url": url, "reachable": false, "error": kind }));
            }
        }
    }
    if reachable {
        return (
            StatusCode::OK,
            json!({
                "configured": true,
                "reachable": true,
                "candidates": candidates.min(summrise_mesh::MAX_CANDIDATES),
                "brokers": brokers,
            }),
        );
    }
    if answered {
        return (
            StatusCode::OK,
            json!({
                "configured": true,
                "reachable": false,
                "candidates": 0,
                "brokers": brokers,
            }),
        );
    }
    if all_timeout {
        (
            StatusCode::GATEWAY_TIMEOUT,
            json!({ "configured": true, "error": "broker_timeout", "brokers": brokers }),
        )
    } else {
        (
            StatusCode::BAD_GATEWAY,
            json!({
                "configured": true,
                "error": "broker_unreachable",
                "detail": first_failure.unwrap_or_default(),
                "brokers": brokers,
            }),
        )
    }
}

/// `GET /fleet/:id/mesh`: ask every broker whether this device is registered **right now**.
///
/// This contacts the brokers, never the device: no operator frame and no tool call moves on this route.
/// A device no broker knows is `reachable: false` (200); brokers that do not answer in time or at all
/// are named per endpoint (`broker_timeout`/`broker_unreachable`) and decide the status only when none
/// answered.
pub(super) async fn device_mesh_readiness(
    State(app): State<AppState>,
    _: OperatorSession,
    Path(device_id): Path<String>,
) -> Response {
    let Some((broker, trust)) = app.effective_mesh() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "configured": false, "error": "no_mesh_broker" })),
        )
            .into_response();
    };
    // The registry is the authority on whether this id exists: a broker answer for an id the console
    // never registered is not this console's business to report.
    if let Err(error) = app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED) {
        return error.into_response();
    }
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
    let answers = readiness_answers(&endpoints, &trust, &device_id, (app.now)()).await;
    let (status, body) = readiness_body(&answers);
    (status, Json(body)).into_response()
}
