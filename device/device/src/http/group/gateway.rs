//! The local `/mcp/all` fleet-token gateway: bearer-shape checks, frame and content-type
//! gates, target/policy refusals and the relayed target answer. Split out of `group.rs`
//! (monolith ratchet, 2026-12-19); the page proxy and the group route handlers stay in the
//! parent module and share its imports and helpers through `super::*`.

use super::*;

use axum::extract::Request;
use axum::response::IntoResponse;

// ── Local `/mcp/all` fleet-token gateway ──────────────────────────────────────────────────────

/// A `WWW-Authenticate` challenge plus the `/mcp/all` closed error body.
pub(crate) fn gateway_unauthorized(challenge: &str, code: &str, message: &str) -> Response {
    let mut response = (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "error": code, "message": message })),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(challenge) {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, value);
    }
    response
}

/// The gateway's own closed error: `{"error":"<code>","message":"<sentence>"}`, matching the
/// entry aggregate door's wire shape (the AI client's parser reads `error`/`message`).
pub(crate) fn gateway_error(
    status: StatusCode,
    code: &str,
    message: impl Into<String>,
) -> Response {
    let mut response = json_status(status, json!({ "error": code, "message": message.into() }));
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}

pub(crate) fn jsonrpc_failure(status: StatusCode, id: Value, code: i64, message: &str) -> Response {
    json_status(
        status,
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
    )
}

/// Content-Type must be `application/json` (parameters allowed); a missing header is not JSON.
pub(crate) fn content_type_is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
        .unwrap_or(false)
}

/// Accept must allow JSON; an absent Accept is `*/*` by HTTP's rule.
pub(crate) fn accept_allows_json(headers: &HeaderMap) -> bool {
    let Some(accept) = headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
    else {
        return true;
    };
    accept.split(',').any(|media| {
        let media = media.split(';').next().unwrap_or("").trim();
        media.eq_ignore_ascii_case("application/json")
            || media == "*/*"
            || media.eq_ignore_ascii_case("application/*")
    })
}

/// Validate the fleet token's **shape** only: `Authorization: Bearer srm_<64 lowercase hex>`.
/// The host validates the record, epoch and scope. A token value is never echoed or logged.
#[allow(clippy::result_large_err)]
pub(crate) fn fleet_bearer(headers: &HeaderMap) -> Result<String, Response> {
    let Some(value) = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
    else {
        return Err(gateway_unauthorized(
            BEARER_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the request carried no bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    };
    let Some((scheme, token)) = value.split_once(' ') else {
        return Err(gateway_unauthorized(
            BEARER_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the Authorization header is not a Bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    };
    if !scheme.eq_ignore_ascii_case("bearer") || token.trim().is_empty() {
        return Err(gateway_unauthorized(
            BEARER_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the Authorization header is not a Bearer token. Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    }
    let token = token.trim();
    let well_formed = token.len() == FLEET_TOKEN_LEN
        && token.starts_with("srm_")
        && token.as_bytes()[4..]
            .iter()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
    if !well_formed {
        return Err(gateway_unauthorized(
            INVALID_TOKEN_CHALLENGE,
            "unauthorized",
            "this is the MCP door at /mcp/all; the bearer value is not a fleet token (srm_…). Send a fleet token (srm_…) as \"Authorization: Bearer …\"",
        ));
    }
    Ok(token.to_owned())
}

/// Map one host refusal from the `mcp` op onto the gateway's HTTP answer. The token families
/// become 401 (the AI client's parser reads that); a target refusal keeps its own status; an
/// unreachable target is 503 with `Retry-After`.
pub(crate) fn gateway_host_failure(code: &str, message: &str) -> Response {
    let token_family = matches!(
        code,
        "unauthorized"
            | "invalid_token"
            | "token_invalid"
            | "token_unknown"
            | "token_revoked"
            | "token_expired"
            | "stale_epoch"
            | "api_token_wrong_endpoint"
            | "api_token_device_mismatch"
            | "missing_token"
            | "not_an_aggregate_token"
    );
    if token_family {
        let mut response = gateway_unauthorized(INVALID_TOKEN_CHALLENGE, "unauthorized", message);
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        return response;
    }
    let status = host_status(code);
    let body = json!({ "error": code, "message": message });
    let mut response = json_status(status, body);
    if status == StatusCode::SERVICE_UNAVAILABLE {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
    }
    response
}

pub(crate) fn gateway_failure(error: GroupCallError) -> Response {
    // A host that is down, times out, or is not serving group RPC yet (boot window / no group
    // backend) is one retryable `host_unreachable`, never "not joined" or a host-specific code.
    if is_unreachable(&error) {
        return gateway_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "host_unreachable",
            error.message(),
        );
    }
    match &error {
        GroupCallError::NoConfig => gateway_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_joined",
            "this device is not in a group; /mcp/all needs the group host",
        ),
        GroupCallError::Protocol(_) => {
            gateway_error(StatusCode::BAD_GATEWAY, "group_protocol", error.message())
        }
        GroupCallError::Host { code, message } => gateway_host_failure(code, message),
        GroupCallError::NoMesh | GroupCallError::Timeout | GroupCallError::Unreachable(_) => {
            unreachable!("the is_unreachable branch returned above")
        }
    }
}

/// Turn the host's `mcp` result into the gateway's HTTP response: a host `{status, body,
/// content_type}` answer is relayed byte-for-byte in meaning (status, JSON or text body and
/// content type), with the aggregate door's `invalid_token` challenge on any 401; a raw JSON-RPC
/// object is `200` JSON.
pub(crate) fn gateway_result(result: Value) -> Response {
    if let Some(object) = result.as_object() {
        if let Some(status) = object.get("status").and_then(Value::as_u64) {
            let status = StatusCode::from_u16(status as u16).unwrap_or(StatusCode::BAD_GATEWAY);
            if let Some(body) = object.get("body") {
                let mut response = telemetry_body(
                    status,
                    body,
                    object.get("content_type").and_then(Value::as_str),
                );
                if status == StatusCode::UNAUTHORIZED {
                    response.headers_mut().insert(
                        header::WWW_AUTHENTICATE,
                        HeaderValue::from_static(INVALID_TOKEN_CHALLENGE),
                    );
                }
                // The aggregate door's 503 carries `Retry-After` (from `retry_after_ms`); the
                // hook relays only the body, so the gateway restores the header from the body.
                if status == StatusCode::SERVICE_UNAVAILABLE {
                    if let Some(ms) = body.get("retry_after_ms").and_then(Value::as_u64) {
                        let seconds = ms.div_ceil(1_000).max(1).to_string();
                        if let Ok(value) = HeaderValue::from_str(&seconds) {
                            response.headers_mut().insert(header::RETRY_AFTER, value);
                        }
                    }
                }
                return response;
            }
        }
        if object.contains_key("jsonrpc")
            || object.contains_key("result")
            || object.contains_key("error")
        {
            return json_ok(result);
        }
    }
    json_ok(result)
}

/// `POST /mcp/all` on the local loopback listener: the AI-client fleet-token gateway.
///
/// Programmatic door: the outer loopback-peer/loopback-`Host` layer covers it; it is **not** under
/// the browser same-origin gate and **not** under the install-token gate. Body cap 8 MiB (the
/// same bound `/mcp` carries); declared length is refused before reading. The request is
/// forwarded as group op `mcp` with `{fleet_token, request, page:false}`; the host validates the
/// token, epoch and scope, routes to the target and audits both ends.
pub(crate) async fn gateway_mcp_all(State(app): State<AppState>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;
    // Optional AI-client attribution headers (display only, never authorization). Parsed before
    // the body is spent and carried into the direct fleet path; a malformed or absent value never
    // refuses the call.
    let client = crate::mcp::ClientHint::from_headers(&headers);

    // Body bound: the declared length first, then the collected bytes (8 MiB).
    if let Some(declared) = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
    {
        if declared > MAX_BODY_BYTES as u64 {
            return gateway_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                format!(
                    "the request body is {declared} bytes; the /mcp/all limit is {MAX_BODY_BYTES}"
                ),
            );
        }
    }
    let bytes = match axum::body::to_bytes(body, MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return gateway_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                format!("the request body exceeds the /mcp/all limit of {MAX_BODY_BYTES} bytes"),
            )
        }
    };

    // Not in a group: answer before reading a token or dialing (no token oracle, no dial).
    let joined = direct_mcp::joined_for(&app.data)
        || local_group_available()
        || load_client_config(&app.data).is_some();
    if !joined {
        return gateway_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_joined",
            "this device is not in a group; /mcp/all needs the group host",
        );
    }

    // The aggregate door's HTTP shape gates, unchanged.
    if !content_type_is_json(&headers) {
        return gateway_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "this is the MCP door at /mcp/all; POST a JSON-RPC body with Content-Type: application/json",
        );
    }
    if !accept_allows_json(&headers) {
        return gateway_error(
            StatusCode::NOT_ACCEPTABLE,
            "not_acceptable",
            "this is the MCP door at /mcp/all; Accept must allow application/json",
        );
    }

    // The fleet token, by shape only; the host validates the record, epoch and scope.
    let token = match fleet_bearer(&headers) {
        Ok(token) => token,
        Err(response) => return response,
    };

    // Parse and shape-check the JSON-RPC request before dialing.
    let request: Value = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(_) => {
            return jsonrpc_failure(StatusCode::BAD_REQUEST, Value::Null, -32700, "parse error")
        }
    };
    let Some(object) = request.as_object() else {
        return jsonrpc_failure(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "invalid request",
        );
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return jsonrpc_failure(
            StatusCode::BAD_REQUEST,
            Value::Null,
            -32600,
            "invalid request",
        );
    }
    let Some(id) = object.get("id").cloned() else {
        // A notification has no response and no work; accept it as the aggregate door does.
        return StatusCode::ACCEPTED.into_response();
    };
    if object.get("method").and_then(Value::as_str).is_none() {
        return jsonrpc_failure(StatusCode::BAD_REQUEST, id, -32600, "invalid request");
    }

    // Hostless: validate the fleet token locally, resolve the target and call it directly.
    if direct_mcp::enabled_for(&app.data) {
        return direct_mcp::caller::fleet_mcp_observed_with_client(
            &token,
            &request,
            Some(&app.operator.access),
            &client,
        )
        .await;
    }
    let budget = mcp_budget(&request);
    // Legacy host-op path: the only place the hint can ride is the forwarded MCP request. Stamp
    // it (after stripping any client-supplied copy) so the host's gateway_call can lift it into
    // the reconstructed `/mcp/all` request's headers without changing the group op schema.
    let mut forwarded = request.clone();
    client.stamp(&mut forwarded);
    let params = json!({
        "fleet_token": token,
        "request": forwarded,
        "page": false,
    });
    // The forward rides one group frame: a request that cannot fit is a closed 413, never a
    // retryable host outage.
    if let Some(bytes) = group_mcp_frame_over_budget(&params) {
        return gateway_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            format!(
                "{GROUP_FRAME_LIMIT_MESSAGE} (the group request frame is {bytes} bytes; the limit is {GROUP_FRAME_LIMIT})"
            ),
        );
    }
    match call_group(&app, "mcp", params, budget).await {
        Ok(result) => gateway_result(result),
        Err(error) => gateway_failure(error),
    }
}
