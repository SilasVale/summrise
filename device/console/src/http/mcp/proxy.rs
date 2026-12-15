//! The operator proxy transport: the forwarding helper and the `/mcp` handler.

use super::*;

/// Forward one MCP exchange and turn the reply into the HTTP response.
///
/// A device `error` envelope is HTTP 200 with the JSON-RPC body unchanged: an MCP client treats a
/// non-2xx as a transport failure and would lose the error's code and message.
pub(crate) async fn forward(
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

#[derive(Deserialize)]
pub(crate) struct McpProxy {
    device_id: String,
    /// The legacy signed grant. When absent, the operator's session is the authorization: the full
    /// tool set on the named device, destructive allowed.
    #[serde(default)]
    grant: Option<GrantEnvelope>,
    /// True when the console's own page is polling, not a person: a read of the same screen the
    /// console already shows. Honored only on the operator route and only when no grant is
    /// presented, so an older client that sends a grant cannot hide its call behind the marker.
    #[serde(default)]
    poll: bool,
    request: Value,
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
pub(crate) async fn proxy_mcp(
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
        match crate::mcp::principal_and_certificate_from_headers(&headers) {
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
    let legacy_certificate = match &body.grant {
        Some(grant) => {
            let authority = match verify_presented(&app, &body.device_id, grant) {
                Ok(authority) => authority,
                Err(error) => {
                    return app
                        .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
                        .await
                        .into_response();
                }
            };
            // The verified grant travels with the certificate of the key that signed it, so the
            // device chain-checks the same authority this console did; the root path carries none.
            carried_certificate(&app, authority)
        }
        None => None,
    };
    let legacy = body.grant.as_ref();
    let operator_scope = operator_scope(&body.device_id);
    // A grant on this route is a client still using the operator transport: it is not the console's
    // own page, so the console opens no transaction for it. The page never presents one.
    let auto_txn = body.grant.is_none();
    let auth = match (&legacy, &principal) {
        (_, Some((credential, certificate))) => {
            RequestAuth::Principal(credential, certificate.as_ref())
        }
        (Some(grant), None) => RequestAuth::Grant(grant, legacy_certificate.as_ref()),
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
