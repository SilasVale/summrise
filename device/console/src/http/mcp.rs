//! The MCP transports (`/mcp`, `/mcp/all`, `/mcp/:id`): the operator proxy, the standard
//! per-device transport and the aggregate token's one, with the aggregate device resolution they
//! share.
//!
//! Split from `http.rs` as the contiguous MCP section: the forwarding helper, the three handlers
//! and the aggregate helpers. The router in `http.rs` still owns the path registration; this
//! module owns the handler bodies and the shapes on their wire. Its reach into the parent is the
//! shared seams every operator route uses: `AppState`, the session/principal gates and the
//! `Reply`/`RequestAuth` channel vocabulary.

use super::*;

/// Forward one MCP exchange and turn the reply into the HTTP response.
///
/// A device `error` envelope is HTTP 200 with the JSON-RPC body unchanged: an MCP client treats a
/// non-2xx as a transport failure and would lose the error's code and message.
async fn forward(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    identity: CallIdentity<'_>,
    request: Value,
    invalid_params_status: StatusCode,
    filter: Option<&[String]>,
) -> Response {
    match proxy_reply(
        app,
        device_id,
        auth,
        identity,
        request,
        invalid_params_status,
        filter,
    )
    .await
    {
        Ok(Reply::Result(result)) => (StatusCode::OK, Json(result)).into_response(),
        Ok(Reply::Error(error)) => (StatusCode::OK, Json(error)).into_response(),
        Err(response) => *response,
    }
}

/// `POST /mcp`: verify the operator's grant, enforce the tool it permits, then forward one MCP
/// exchange over the device channel.
///
/// The console verifies its own signature, which is what makes this route refuse a grant altered in
/// transit. It also enforces the grant's tools before the frame leaves: a `tools/call` naming a tool
/// the grant does not cover is a 403 JSON-RPC error, audited with the tool name and `denied`. The
/// verified grant itself travels with every frame, so the device can re-verify the same bytes offline
/// and apply its own authorization rules as well; the proxy's check is defence in depth, not the
/// only one.
///
/// A device `error` envelope is an MCP-level answer, not a transport failure: it is returned as HTTP
/// 200 with the JSON-RPC body unchanged, because an MCP client treats a non-2xx as a transport
/// failure and would lose the error's `code`/`message`/`data`.
///
/// A device that is between connections (the request waits [`crate::channels::RECONNECT_WAIT`] for
/// the next one) returns 503, because nothing was written and the operator's client can retry. The
/// sentence and the retry hint come from [`LinkState`]: "reconnecting" (with `retry_after_ms`) while
/// the last frame is recent, otherwise "not connected since <age>" with no hint. A request whose
/// channel closed after the frame was written returns 502 with no retry hint: the outcome is
/// unknown, and a retry could execute it twice. 504 remains the request the device took and did not
/// answer.
///
/// This route's refusals are audited: the operator session has already proved a credential. The
/// standard route (`/mcp/:id`) shares the same three pieces and sends its pre-authentication refusals
/// to the denial log instead.
pub(super) async fn proxy_mcp(
    State(app): State<AppState>,
    session: OperatorSession,
    headers: HeaderMap,
    Json(body): Json<McpProxy>,
) -> Response {
    if let Err(error) = workspace::require_operator(&app, &session.principal).await {
        return error.into_response();
    }
    let audit_id = audit_device_id(&body.device_id);

    if let Err(error) = ensure_registered(&app, &body.device_id) {
        return app
            .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    if let Err(error) = resolve_device(&app, &body.device_id) {
        return app
            .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    // C1: a portable principal credential is a whole authority of its own, forwarded unverified.
    // The console has no workspace pin, so it never treats the claims as authority here; the
    // device's one authorize pass is the decision. The page session still authenticates the HTTP
    // request, but the frame carries one authority: the credential, never a grant or token beside
    // it. With the flag off the header is not read at all and this is today's path exactly.
    let principal = if app.c1_assertions {
        match crate::mcp::principal_from_headers(&headers) {
            Ok(principal) => principal,
            Err(problem) => {
                return app
                    .deny_from(
                        Some(Caller::Console),
                        audit_id.as_deref(),
                        ApiError::bad_request(problem.code()),
                    )
                    .await
                    .into_response()
            }
        }
    } else {
        None
    };
    if principal.is_some() && (body.grant.is_some() || crate::mcp::bearer_value(&headers).is_some())
    {
        return app
            .deny_from(
                Some(Caller::Console),
                audit_id.as_deref(),
                ApiError::bad_request("multiple_authorities"),
            )
            .await
            .into_response();
    }
    // The operator's session is the credential. A legacy client may still present a grant, verified
    // exactly as before; a client that presents none gets the operator's own authority: every tool on
    // the named device, destructive allowed. "I have a token" means "I may do everything".
    let legacy = match &body.grant {
        Some(grant) => {
            if let Err(error) = verify_presented(&app, &body.device_id, grant) {
                return app
                    .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
                    .await
                    .into_response();
            }
            Some(grant)
        }
        None => None,
    };
    let operator_scope = operator_scope(&body.device_id);
    // A grant on this route is a client still using the operator transport: it is not the console's
    // own page, so the console opens no transaction for it. The page never presents one.
    let auto_txn = body.grant.is_none();
    let auth = match (&legacy, &principal) {
        (_, Some(credential)) => RequestAuth::Principal(credential),
        (Some(grant), None) => RequestAuth::Grant(grant),
        (None, None) => RequestAuth::Token(&operator_scope),
    };
    forward(
        &app,
        &body.device_id,
        &auth,
        CallIdentity {
            caller: Caller::Console,
            token_id: None,
            // The page's own automatic reads say so. A legacy grant on this route is a client that
            // still uses the operator transport; it must not be able to hide behind the marker.
            poll: body.poll && body.grant.is_none(),
            auto_txn,
        },
        body.request,
        StatusCode::BAD_REQUEST,
        None,
    )
    .await
}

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
fn unknown_device_refusal(requested: &str, uri: Option<&ServiceUri>) -> (String, Value) {
    (
        format!(
            "unknown device: {requested} is not in this console's fleet; check the id on \
             the Machines page"
        ),
        with_service_ref(json!({ "device": requested }), uri),
    )
}

/// The one workspace-profile refusal: the device resolved, the profile did not admit it.
fn workspace_policy_refusal(device_id: &str) -> (String, Value) {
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
fn inline_aggregate_resolution(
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

/// The token's allowed devices that are still registered, as `(id, name)`.
fn aggregate_devices(app: &AppState, allowed: &[String]) -> Vec<DeviceRef> {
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
fn fleet_devices(app: &AppState) -> Vec<DeviceRef> {
    crate::mcp::aggregate_devices_for(&lock(&app.devices), &app.principal().workspace)
        .into_iter()
        .map(|device| DeviceRef {
            id: device.id,
            name: device.name,
        })
        .collect()
}

/// P4-3's one call into the router for a parsed `mcp://` argument.
///
/// Every fact is the door's existing state: the caller's verified workspace and its epoch, the
/// token's allow-list already narrowed to this workspace, the online holders from the directory,
/// and the workspace profile as the one `permits` answer. The §2.1 request is built here from the
/// parsed `ServiceRef`, never from caller-supplied JSON. No device is called, no row is written,
/// no grant is minted: the door maps the decision.
fn route_aggregate_device(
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
fn reply_holders(reply: &summrise_protocol::ResolveReply) -> Vec<DeviceRef> {
    reply
        .holders
        .iter()
        .map(|holder| DeviceRef {
            id: holder.id.clone(),
            name: holder.name.clone(),
        })
        .collect()
}

/// The one wrong-door refusal: `panel://` at the MCP router, before any lookup.
async fn refuse_wrong_door(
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
async fn refuse_service_uri(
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

/// `POST /mcp/all`: one standard MCP transport for every device an aggregate token names.
///
/// The bearer is an aggregate token only. `initialize` names the token's devices, `tools/list` is
/// answered by the first allowed device that has a channel and its schemas gain the required
/// `device` property, and `tools/call` resolves that property, strips it, and forwards an ordinary
/// per-device grant. The device never sees the token.
pub(super) async fn aggregate_mcp(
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
        let detail = error.code;
        return app
            .refuse_attributed(&headers, "/mcp/all", peer, None, error, detail)
            .await
            .into_response();
    };
    let token = match bearer {
        crate::mcp::BearerKind::Token(token) => token,
        crate::mcp::BearerKind::Grant(_) | crate::mcp::BearerKind::Principal(_) => {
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
