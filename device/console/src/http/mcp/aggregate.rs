//! The aggregate MCP transport: `POST /mcp/all` for an aggregate token.

use super::*;

/// `POST /mcp/all`: one standard MCP transport for every device an aggregate token names.
///
/// The bearer is an aggregate token only. `initialize` names the token's devices, `tools/list` is
/// answered by the first allowed device that has a channel and its schemas gain the required
/// `device` property, and `tools/call` resolves that property, strips it, and forwards an ordinary
/// per-device grant. The device never sees the token.
pub(crate) async fn aggregate_mcp(
    State(app): State<AppState>,
    request: axum::extract::Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip());
    let headers = parts.headers;

    if !crate::mcp::content_type_is_json(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({ "error": "unsupported_media_type" })),
        )
            .into_response();
    }
    if !crate::mcp::accept_allows_json(&headers) {
        return (
            StatusCode::NOT_ACCEPTABLE,
            Json(json!({ "error": "not_acceptable" })),
        )
            .into_response();
    }

    let Some(bearer) = crate::mcp::bearer_from_headers(&headers, false) else {
        let problem = crate::mcp::bearer_problem(&headers);
        let error = bearer_unauthorized("/mcp/all", problem, "a fleet token (srm_…)");
        let detail = error.code();
        return app
            .refuse_attributed(&headers, "/mcp/all", peer, None, error, detail)
            .await
            .into_response();
    };
    let token = match bearer {
        crate::mcp::BearerKind::Token(token) => token,
        crate::mcp::BearerKind::Grant(_) | crate::mcp::BearerKind::Principal(..) => {
            return app
                .refuse_attributed(
                    &headers,
                    "/mcp/all",
                    peer,
                    None,
                    invalid_bearer(
                        "/mcp/all",
                        "a grant is not accepted here; /mcp/all takes a fleet token",
                    ),
                    "aggregate_requires_token",
                )
                .await
                .into_response()
        }
    };
    let record = match live_token(&app, &token) {
        Ok(record) => record,
        Err(refusal) => return refuse_token(&app, refusal, &headers, peer).await,
    };
    let Some(allowed) = record.device_ids.clone() else {
        return refuse_token(
            &app,
            TokenRefusal::WrongDoor(token_door(&record)),
            &headers,
            peer,
        )
        .await;
    };

    // The token is authenticated, so this buffer can only be filled by a caller who proved one.
    let bytes = match axum::body::to_bytes(body, MAX_STANDARD_MCP_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "error": "payload_too_large" })),
            )
                .into_response()
        }
    };
    let mut request: Value = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(crate::mcp::jsonrpc_error_body(
                    Value::Null,
                    -32700,
                    "parse error",
                )),
            )
                .into_response()
        }
    };
    let Some(object) = request.as_object() else {
        return invalid_protocol_request(Value::Null, "invalid request");
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid_protocol_request(Value::Null, "invalid request");
    }
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = object
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return invalid_protocol_request(id, "invalid request");
    };
    if object.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    match method.as_str() {
        "initialize" => {
            let devices = aggregate_devices(&app, &allowed);
            (
                StatusCode::OK,
                Json(crate::mcp::jsonrpc_result(
                    id,
                    crate::mcp::aggregate_initialize_result(&devices, &app.version),
                )),
            )
                .into_response()
        }
        "ping" => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_result(id, json!({}))),
        )
            .into_response(),
        "tools/list" => {
            let Some(device_id) = allowed
                .iter()
                .find(|id| app.channels.online_for(&record.owner, id))
                .cloned()
            else {
                // No machine in this token's fleet is present. A fleet list has no single age to
                // state, so it says the fleet's fact and leaves the retry open: any machine
                // connecting changes it.
                return ApiError::unavailable("devices not connected")
                    .saying(
                        "no machine in this token's fleet is connected; connect one of them, then \
                         try again",
                    )
                    .retrying(RETRY_AFTER_MS)
                    .into_response();
            };
            if let Err(error) = resolve_device(&app, &device_id) {
                return app
                    .deny_from(Some(Caller::Client), Some(device_id.as_str()), error)
                    .await
                    .into_response();
            }
            let granted = match mint_aggregate_scope_from(&app, &device_id, &record) {
                Ok(granted) => granted,
                Err(refusal) => return refuse_token(&app, refusal, &headers, peer).await,
            };
            let auth = RequestAuth::Token(&granted.scope);
            match proxy_reply(
                &app,
                &device_id,
                &auth,
                CallIdentity {
                    caller: Caller::Client,
                    token_id: Some(&granted.token_id),
                    poll: false,
                    auto_txn: false,
                },
                request,
                StatusCode::OK,
                Some(auth.tools()),
            )
            .await
            {
                Ok(Reply::Result(mut result)) => {
                    let devices = aggregate_devices(&app, &allowed);
                    crate::mcp::add_device_argument(&mut result, &devices);
                    // The aggregate surface is the one a harness registers as one server: give
                    // every dotted tool a stable alias beside its device name. The per-device
                    // route keeps its list exactly as the device sent it.
                    crate::mcp::add_tool_aliases(&mut result);
                    (StatusCode::OK, Json(result)).into_response()
                }
                Ok(Reply::Error(error)) => (StatusCode::OK, Json(error)).into_response(),
                Err(response) => *response,
            }
        }
        "tools/call" => {
            let taken = take_aggregate_device(&mut request);
            let devices = aggregate_devices(&app, &allowed);
            let requested = match aggregate_call_device(taken, &devices) {
                Ok(device) => device,
                Err(message) => {
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: None,
                        status: StatusCode::BAD_REQUEST,
                        detail: Some("missing_device"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    return jsonrpc_error(StatusCode::BAD_REQUEST, id, -32602, &message, None);
                }
            };
            // `://` is the reserved marker: a value carrying it is a URI attempt, refused as one
            // rather than looked up as a device. A bare value never enters this branch.
            let service_uri = match aggregate_service_uri(&requested) {
                Ok(uri) => uri,
                Err(error) => {
                    return refuse_service_uri(
                        &app,
                        id,
                        &requested,
                        None,
                        &error.to_string(),
                        Some(&record.id),
                    )
                    .await;
                }
            };
            if let Some(uri) = &service_uri {
                // The wrong door is refused before any lookup, so a panel URI is not an oracle
                // for the device set this token's MCP door never serves (ADR S7).
                if uri.scheme() != UriScheme::Mcp {
                    return refuse_wrong_door(&app, id, &requested, uri, Some(&record.id)).await;
                }
            }
            // P4-3: with the router enabled, a parsed `mcp://` argument is the §2.1 request and
            // the router decides it once. A bare value keeps the legacy inline path (D4), and the
            // only an explicit `SUMMRISE_P4_ROUTER=0` leaves this arm byte for byte as it was.
            let routed = match (&service_uri, crate::router::enabled()) {
                (Some(uri), true) => Some(route_aggregate_device(
                    &app,
                    uri,
                    &devices,
                    record.grant_epoch.unwrap_or(0),
                )),
                _ => None,
            };
            let fleet = fleet_devices(&app);
            // The router already asked the workspace profile for the one device it resolved; a
            // second pass in the forward path would be the double authorization P4 forbids.
            let mut policy_checked = false;
            let resolution = match routed {
                None => inline_aggregate_resolution(
                    &app,
                    &service_uri,
                    &devices,
                    &fleet,
                    &allowed,
                    &requested,
                ),
                Some(decision) => {
                    use crate::router::{ResolveRefusal, RouteDecision};
                    match decision {
                        // A bare name cannot reach here (only a URI is routed), but the
                        // dual-read answer stays the inline one if it ever does.
                        RouteDecision::Legacy => inline_aggregate_resolution(
                            &app,
                            &service_uri,
                            &devices,
                            &fleet,
                            &allowed,
                            &requested,
                        ),
                        RouteDecision::Resolved(reply) => {
                            policy_checked = true;
                            DeviceResolution::Resolved(
                                reply.device.expect("a resolved reply names its device"),
                            )
                        }
                        RouteDecision::Ambiguous(reply) => {
                            DeviceResolution::AmbiguousService(reply_holders(&reply))
                        }
                        RouteDecision::Unknown => DeviceResolution::Unknown,
                        RouteDecision::OutOfScope => {
                            // §3: the wire answer is the unknown-device one (a distinct answer
                            // would be a scope oracle); the operator's row names the scope.
                            app.record_facts(AuditFacts {
                                kind: "denied",
                                device_id: Some(requested.as_str()),
                                status: StatusCode::NOT_FOUND,
                                detail: Some("device_not_permitted"),
                                tool: None,
                                token_id: Some(&record.id),
                                caller: Some(Caller::Client),
                                trace: None,
                                txn: None,
                                machine_seq: None,
                            })
                            .await;
                            let (message, data) =
                                unknown_device_refusal(&requested, service_uri.as_ref());
                            return jsonrpc_error(
                                StatusCode::NOT_FOUND,
                                id,
                                -32602,
                                &message,
                                Some(data),
                            );
                        }
                        RouteDecision::PolicyDenied(reply) => {
                            let device_id = reply
                                .device
                                .expect("a policy-denied reply names its device");
                            app.record_facts(AuditFacts {
                                kind: "denied",
                                device_id: audit_device_id(&device_id).as_deref(),
                                status: StatusCode::FORBIDDEN,
                                detail: Some("workspace_policy_denied"),
                                tool: None,
                                token_id: Some(&record.id),
                                caller: Some(Caller::Client),
                                trace: None,
                                txn: None,
                                machine_seq: None,
                            })
                            .await;
                            let (message, data) = workspace_policy_refusal(&device_id);
                            return jsonrpc_error(
                                StatusCode::FORBIDDEN,
                                id,
                                -32001,
                                &message,
                                Some(data),
                            );
                        }
                        RouteDecision::Revoked(_) => DeviceResolution::Revoked,
                        RouteDecision::Refused(refusal) => match refusal {
                            // `live_token` already refuses a stale token; this keeps the same
                            // answer if a revocation lands between the two reads.
                            ResolveRefusal::StaleEpoch => {
                                return refuse_token(
                                    &app,
                                    TokenRefusal::Unauthenticated("stale_epoch"),
                                    &headers,
                                    peer,
                                )
                                .await
                            }
                            // Unreachable for a request built from a parsed URI; the mapping
                            // stays at the door's one site anyway.
                            ResolveRefusal::WrongDoor => match &service_uri {
                                Some(uri) => {
                                    return refuse_wrong_door(
                                        &app,
                                        id,
                                        &requested,
                                        uri,
                                        Some(&record.id),
                                    )
                                    .await
                                }
                                None => DeviceResolution::Unknown,
                            },
                            ResolveRefusal::Wire(error) => {
                                return refuse_service_uri(
                                    &app,
                                    id,
                                    &requested,
                                    service_uri.as_ref(),
                                    &error.to_string(),
                                    Some(&record.id),
                                )
                                .await
                            }
                        },
                    }
                }
            };
            match &resolution {
                DeviceResolution::Resolved(device_id) => {
                    if let Err(error) = ensure_registered(&app, device_id) {
                        return app
                            .deny_from(
                                Some(Caller::Client),
                                audit_device_id(device_id).as_deref(),
                                error,
                            )
                            .await
                            .into_response();
                    }
                    if let Err(error) = resolve_device(&app, device_id) {
                        return app
                            .deny_from(
                                Some(Caller::Client),
                                audit_device_id(device_id).as_deref(),
                                error,
                            )
                            .await
                            .into_response();
                    }
                    if !policy_checked {
                        // The workspace profile is the second authorization rule, after the
                        // token's own allow-list resolved this device: `open` admits a
                        // same-workspace member, `strict` needs an explicit workspace grant, and
                        // the token list narrows both.
                        let credential_allows = allowed.iter().any(|id| id == device_id);
                        // The profile is read under the workspace lock and copied out: no guard
                        // is held across the refusal's audit await below.
                        let workspace_allows = app.workspace().permits_device(device_id);
                        if !credential_allows || !workspace_allows {
                            app.record_facts(AuditFacts {
                                kind: "denied",
                                device_id: audit_device_id(device_id).as_deref(),
                                status: StatusCode::FORBIDDEN,
                                detail: Some("workspace_policy_denied"),
                                tool: None,
                                token_id: Some(&record.id),
                                caller: Some(Caller::Client),
                                trace: None,
                                txn: None,
                                machine_seq: None,
                            })
                            .await;
                            let (message, data) = workspace_policy_refusal(device_id);
                            return jsonrpc_error(
                                StatusCode::FORBIDDEN,
                                id,
                                -32001,
                                &message,
                                Some(data),
                            );
                        }
                    }
                    let granted = match mint_aggregate_scope_from(&app, device_id, &record) {
                        Ok(granted) => granted,
                        Err(refusal) => return refuse_token(&app, refusal, &headers, peer).await,
                    };
                    let auth = RequestAuth::Token(&granted.scope);
                    forward(
                        &app,
                        device_id,
                        &auth,
                        CallIdentity {
                            caller: Caller::Client,
                            token_id: Some(&granted.token_id),
                            poll: false,
                            auto_txn: false,
                        },
                        request,
                        StatusCode::OK,
                        None,
                    )
                    .await
                }
                DeviceResolution::Unknown => {
                    // A machine that does not exist is not a scope refusal: minting another token
                    // would not help. The distinct error and 404 say to check the id instead.
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: Some(requested.as_str()),
                        status: StatusCode::NOT_FOUND,
                        detail: Some("unknown_device"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    let (message, data) = unknown_device_refusal(&requested, service_uri.as_ref());
                    jsonrpc_error(StatusCode::NOT_FOUND, id, -32602, &message, Some(data))
                }
                DeviceResolution::Revoked => {
                    // The identity is revoked: the wire answer is the unknown-device one (a
                    // distinct answer would be an oracle), and the operator's one row says why.
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: Some(requested.as_str()),
                        status: StatusCode::NOT_FOUND,
                        detail: Some("revoked_peer"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    let (message, data) = unknown_device_refusal(&requested, service_uri.as_ref());
                    jsonrpc_error(StatusCode::NOT_FOUND, id, -32602, &message, Some(data))
                }
                DeviceResolution::OutOfScope
                | DeviceResolution::Ambiguous
                | DeviceResolution::AmbiguousService(_) => {
                    // The audit records the `device` value as sent: a name is a legal input, and an
                    // ambiguous one is exactly what an operator needs to see. The wire code stays
                    // the plan's one scope refusal, so it cannot probe for a device outside the
                    // token; the sentence still has to say which of the two happened.
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: Some(requested.as_str()),
                        status: StatusCode::FORBIDDEN,
                        detail: Some("device_not_permitted"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    let (message, data) = device_resolution_refusal(&requested, &resolution);
                    jsonrpc_error(
                        StatusCode::FORBIDDEN,
                        id,
                        -32001,
                        &message,
                        Some(with_service_ref(data, service_uri.as_ref())),
                    )
                }
            }
        }
        _ => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_error_body(
                id,
                -32601,
                "method not found",
            )),
        )
            .into_response(),
    }
}
