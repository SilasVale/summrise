//! The standard MCP transport: `POST /mcp/:id`, the route an AI client connects to.
//!
//! Split from `http.rs` as the standard-transport cluster: the one handler `standard_mcp`. It
//! verifies the single authority the frame carries (grant, token or C1 principal credential),
//! resolves the named device and forwards the exchange through [`super::proxy::forward`]. The
//! router in `http.rs` still owns the path registration; the refusal helpers it shares with the
//! other doors stay there.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

use super::proxy::forward;
use super::{
    audit_device_id, bearer_unauthorized, device_door, ensure_registered, invalid_bearer,
    invalid_protocol_request, live_token, lock, mint_token_scope_from, resolve_device,
    verify_presented, ApiError, AppState, AuditFacts, CallIdentity, TokenRefusal,
    MAX_STANDARD_MCP_BODY_BYTES,
};
use crate::audit::Caller;
use crate::channels::RequestAuth;
use crate::grants::GrantEnvelope;
use crate::mcp::McpWorkspaceDenied;

/// `POST /mcp/:id`: the standard MCP transport an AI client connects to.
///
/// The authority is one of three credentials: a grant envelope, verified exactly as it always was;
/// a token, found by hash, checked for expiry and against this path's device and exchanged for a
/// sixty-second grant with the token's tools and consent; or - with `SUMMRISE_C1_ASSERTIONS` on -
/// the C1 principal credential, forwarded whole because only the device can verify it. The device
/// sees exactly one of them per frame.
///
/// Either credential is checked before the device lookup (no registry oracle) and before the body is
/// read (no 8 MiB buffer for an unauthenticated caller). Everything before a verified grant or a
/// valid token goes to the denial log; everything after it is an audited action. A 401 names this
/// door and the reason (no bearer, unknown or revoked, expired, the other door's token, another
/// machine's token) and carries `WWW-Authenticate`; once a token has authenticated, an id that names
/// no machine is a 404 `unknown_device`, not another token blamed for the wrong door.
pub(super) async fn standard_mcp(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    request: axum::extract::Request,
) -> Response {
    let audit_id = audit_device_id(&device_id);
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

    let door = device_door(&device_id);
    let Some(bearer) = crate::mcp::bearer_from_headers(&headers, app.c1_assertions) else {
        // The flag on and a credential header present means it was malformed, oversized, or sent
        // beside a bearer. The flag off never reaches this: the header is not read at all.
        if app.c1_assertions && headers.contains_key(crate::mcp::PRINCIPAL_CREDENTIAL_HEADER) {
            let code = match crate::mcp::principal_from_headers(&headers) {
                Err(problem) => problem.code(),
                Ok(_) => "multiple_authorities",
            };
            return app
                .refuse_attributed(
                    &headers,
                    "/mcp/:id",
                    peer,
                    audit_id.as_deref(),
                    ApiError::bad_request(code),
                    code,
                )
                .await
                .into_response();
        }
        let problem = crate::mcp::bearer_problem(&headers);
        let error = bearer_unauthorized(&door, problem, "the device token (srm_…)");
        let detail = error.code;
        return app
            .refuse_attributed(
                &headers,
                "/mcp/:id",
                peer,
                audit_id.as_deref(),
                error,
                detail,
            )
            .await
            .into_response();
    };
    // Two bearer types, one grant from here on: a presented envelope is verified exactly as before,
    // and a token mints an envelope with the token's scope. A token failure is a
    // pre-authentication refusal, so it goes to the denial log, never to the audit. Only a token
    // gives the forwarded lines a token id; a grant has no permanent record to name.
    enum BearerAuth {
        Grant(GrantEnvelope),
        Token(crate::channels::TokenScope),
        Principal(summrise_protocol::PrincipalCredential),
    }
    let (bearer_auth, token_id) = match bearer {
        crate::mcp::BearerKind::Principal(credential) => (BearerAuth::Principal(*credential), None),
        crate::mcp::BearerKind::Grant(grant) => {
            if let Err(error) = verify_presented(&app, &device_id, &grant) {
                let detail = error.code;
                return app
                    .refuse_attributed(
                        &headers,
                        "/mcp/:id",
                        peer,
                        audit_id.as_deref(),
                        error,
                        detail,
                    )
                    .await
                    .into_response();
            }
            (BearerAuth::Grant(grant), None)
        }
        crate::mcp::BearerKind::Token(token) => {
            // The credential is looked up before the registry, and the door it opens is decided
            // before the registry too: a token names its own machine, so an id it does not name is
            // refused as a wrong door without asking whether that id exists. The registry is
            // consulted only for the machine the token names (the shared check below).
            let record = match live_token(&app, &token) {
                Ok(record) => record,
                Err(TokenRefusal::Unauthenticated(detail)) => {
                    let reason = match detail {
                        "expired_api_token" => {
                            format!("the bearer token has expired; mint a new one for {door}")
                        }
                        "stale_epoch" => format!(
                            "the bearer token is stale: the workspace's grants were rotated after \
                             it was minted; mint a new one for {door}"
                        ),
                        "member_api_token" => format!(
                            "this token's role is read-only; mint a token with the operator role \
                             for {door}"
                        ),
                        _ => format!(
                            "the bearer token is not one this console issued, or it was revoked; \
                             mint a new token for {door}"
                        ),
                    };
                    return app
                        .refuse_attributed(
                            &headers,
                            "/mcp/:id",
                            peer,
                            audit_id.as_deref(),
                            invalid_bearer(&door, &reason),
                            detail,
                        )
                        .await
                        .into_response();
                }
                Err(_) => {
                    return app
                        .refuse_attributed(
                            &headers,
                            "/mcp/:id",
                            peer,
                            audit_id.as_deref(),
                            invalid_bearer(
                                &door,
                                &format!(
                                    "the bearer token was not accepted; mint a new one for {door}"
                                ),
                            ),
                            "unknown_api_token",
                        )
                        .await
                        .into_response();
                }
            };
            match mint_token_scope_from(&app, &device_id, record) {
                Ok(minted) => (BearerAuth::Token(minted.scope), Some(minted.token_id)),
                // A live token of the other kind is authenticated, so its refusal may name the door
                // it opens. The audit keeps the difference from a plain wrong-device attempt.
                Err(TokenRefusal::WrongDoor(token_door)) => {
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: audit_id.as_deref(),
                        status: StatusCode::UNAUTHORIZED,
                        detail: Some("api_token_wrong_endpoint"),
                        tool: None,
                        token_id: None,
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    return invalid_bearer(
                        &door,
                        &format!(
                            "this token is for {token_door}; a device endpoint takes a device \
                             token for that machine"
                        ),
                    )
                    .into_response();
                }
                Err(TokenRefusal::ForeignDevice(token_door)) => {
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: audit_id.as_deref(),
                        status: StatusCode::UNAUTHORIZED,
                        detail: Some("api_token_device_mismatch"),
                        tool: None,
                        token_id: None,
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    return invalid_bearer(
                        &door,
                        &format!(
                            "this token is for {token_door}; it is not accepted at another \
                             machine's endpoint"
                        ),
                    )
                    .into_response();
                }
                Err(TokenRefusal::Unauthenticated(detail)) => {
                    // `live_token` already succeeded, so this arm is unreachable in the current
                    // split; it still names the door rather than falling back to a bare 401.
                    return app
                        .refuse_attributed(
                            &headers,
                            "/mcp/:id",
                            peer,
                            audit_id.as_deref(),
                            invalid_bearer(
                                &door,
                                &format!("the bearer token could not be re-read; mint a new one for {door}"),
                            ),
                            detail,
                        )
                        .await
                        .into_response();
                }
            }
        }
    };
    let auth = match &bearer_auth {
        BearerAuth::Grant(grant) => RequestAuth::Grant(grant),
        BearerAuth::Token(scope) => RequestAuth::Token(scope),
        BearerAuth::Principal(credential) => RequestAuth::Principal(credential),
    };
    if let Err(error) = ensure_registered(&app, &device_id) {
        return app
            .deny_from(Some(Caller::Client), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    // A presented grant is a bearer for one device: resolve its own device against the principal
    // before the envelope is trusted. This runs after the registry's "no such machine" answer so a
    // removed device still gets its unchanged 404, and a foreign one gets only the wire code.
    if let BearerAuth::Grant(_) = &bearer_auth {
        let grant_denied = {
            let devices = lock(&app.devices);
            crate::mcp::grant_from_headers_for(&devices, &headers, &app.principal().workspace).err()
        };
        if let Some(McpWorkspaceDenied::WorkspaceDenied(code)) = grant_denied {
            let error = ApiError::forbidden(code);
            let detail = error.code;
            return app
                .refuse_attributed(
                    &headers,
                    "/mcp/:id",
                    peer,
                    audit_id.as_deref(),
                    error,
                    detail,
                )
                .await
                .into_response();
        }
    }
    if let Err(error) = resolve_device(&app, &device_id) {
        return app
            .deny_from(Some(Caller::Client), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    // The workspace profile is the second authorization rule, after the credential admitted this
    // device: `open` admits a same-workspace member, `strict` needs an explicit workspace grant,
    // and the token's own allow-list narrows both. Cross-workspace is refused above under both.
    if !app.workspace().permits_device(&device_id) {
        app.record_facts(AuditFacts {
            kind: "denied",
            device_id: audit_id.as_deref(),
            status: StatusCode::FORBIDDEN,
            detail: Some("workspace_policy_denied"),
            tool: None,
            token_id: token_id.as_deref(),
            caller: Some(Caller::Client),
            trace: None,
            txn: None,
            machine_seq: None,
        })
        .await;
        return ApiError::forbidden("workspace_policy_denied").into_response();
    }

    // The grant is verified, so this buffer can only be filled by a caller who proved a credential.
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
    let request: Value = match serde_json::from_slice(&bytes) {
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
        // A notification. `notifications/initialized` is the only one with meaning here; the rest
        // are dropped, as JSON-RPC says a notification gets no answer.
        return StatusCode::ACCEPTED.into_response();
    }

    match method.as_str() {
        "initialize" => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_result(
                id,
                crate::mcp::initialize_result(&device_id, &app.version),
            )),
        )
            .into_response(),
        "ping" => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_result(id, json!({}))),
        )
            .into_response(),
        "tools/list" => {
            forward(
                &app,
                &device_id,
                &auth,
                CallIdentity {
                    caller: Caller::Client,
                    token_id: token_id.as_deref(),
                    poll: false,
                    // A client's own transaction is the device's gate to meet; the console only
                    // forwards what the client sent.
                    auto_txn: false,
                },
                request,
                StatusCode::OK,
                Some(auth.tools()),
            )
            .await
        }
        "tools/call" => {
            forward(
                &app,
                &device_id,
                &auth,
                CallIdentity {
                    caller: Caller::Client,
                    token_id: token_id.as_deref(),
                    poll: false,
                    // A client's own transaction is the device's gate to meet; the console only
                    // forwards what the client sent.
                    auto_txn: false,
                },
                request,
                StatusCode::OK,
                None,
            )
            .await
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
