//! The MCP doors' closed wire vocabulary: refusals, JSON-RPC envelopes, content negotiation and
//! the one mesh-answer unwrap.
//!
//! Every status/body/challenge here is ported byte-for-byte from the console's MCP doors
//! (`device/console/src/http/mcp_wire.rs`, `mcp.rs`) except `serverInfo.name`, which is
//! `summrise-entry` on the hub entry (O16). Nothing in this module reads state, so its goldens are
//! pure.

use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

/// The MCP protocol revision this endpoint speaks.
pub(crate) const PROTOCOL_VERSION: &str = "2025-06-18";

/// The `serverInfo.name` both `/mcp/all` and `/mcp/:device` report (O16).
pub(crate) const SERVER_NAME: &str = "summrise-entry";

/// The inbound body bound for `/mcp*`: 8 MiB (Q7).
pub(crate) const MAX_BODY_BYTES: usize = 8 * 1024 * 1024;

/// The most devices `initialize` and `tools/list` will describe.
pub(crate) const MAX_SCOPE_DEVICES: usize = 4096;

/// The most tools one target `tools/list` may return before the answer is refused whole.
pub(crate) const MAX_TARGET_TOOLS: usize = 1024;

/// The `Retry-After` hint on the aggregate no-online-device refusal.
pub(crate) const RETRY_AFTER_MS: u64 = 1_000;

/// The bare bearer challenge a door sends when no bearer was presented.
pub(crate) const BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\"";

/// The challenge a door sends when it was given a bearer it does not accept.
pub(crate) const INVALID_BEARER_CHALLENGE: &str =
    "Bearer realm=\"summrise-console\", error=\"invalid_token\"";

/// The console refusal shape: `{"error": "<code>"}` plus optional message/retry/challenge.
///
/// The field set mirrors `device/console/src/http/api_error.rs`; a door uses only the constructors
/// it needs, and only the bearer 401s attach a challenge.
pub(crate) struct WireError {
    status: StatusCode,
    code: &'static str,
    message: Option<String>,
    retry_after_ms: Option<u64>,
    challenge: Option<&'static str>,
}

impl WireError {
    /// A fresh `{"error": code}` at `status`.
    fn new(status: StatusCode, code: &'static str) -> Self {
        WireError {
            status,
            code,
            message: None,
            retry_after_ms: None,
            challenge: None,
        }
    }

    /// 400 with a closed code.
    pub(crate) fn bad_request(code: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code)
    }

    /// 401 `unauthorized`; attach the challenge with [`Self::challenging`] or
    /// [`Self::with_invalid_bearer`].
    pub(crate) fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized")
    }

    /// 403 with a closed code.
    pub(crate) fn forbidden(code: &'static str) -> Self {
        Self::new(StatusCode::FORBIDDEN, code)
    }

    /// 404 with a closed code.
    pub(crate) fn not_found(code: &'static str) -> Self {
        Self::new(StatusCode::NOT_FOUND, code)
    }

    /// 406 `not_acceptable`.
    pub(crate) fn not_acceptable() -> Self {
        Self::new(StatusCode::NOT_ACCEPTABLE, "not_acceptable")
    }

    /// 413 `payload_too_large`.
    pub(crate) fn payload_too_large() -> Self {
        Self::new(StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large")
    }

    /// 415 `unsupported_media_type`.
    pub(crate) fn unsupported_media_type() -> Self {
        Self::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media_type")
    }

    /// 502 `bad_gateway`.
    pub(crate) fn bad_gateway() -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "bad_gateway")
    }

    /// 502 `unreachable`.
    pub(crate) fn unreachable() -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "unreachable")
    }

    /// 503 with a closed code.
    pub(crate) fn unavailable(code: &'static str) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, code)
    }

    /// Attach the sentence a caller reads; names the next action, never only the failure.
    pub(crate) fn saying(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Mark the refusal as safe to retry after `retry_after_ms`.
    pub(crate) fn retrying(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    /// Attach the bare challenge (no credential was presented).
    pub(crate) fn challenging(mut self) -> Self {
        self.challenge = Some(BEARER_CHALLENGE);
        self
    }

    /// Attach the `invalid_token` challenge (a credential was presented and refused).
    pub(crate) fn with_invalid_bearer(mut self) -> Self {
        self.challenge = Some(INVALID_BEARER_CHALLENGE);
        self
    }

    /// The HTTP status, for audit rows and tests.
    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }
}

impl IntoResponse for WireError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.code });
        if let Some(message) = self.message {
            body["message"] = json!(message);
        }
        if let Some(retry_after_ms) = self.retry_after_ms {
            body["retry_after_ms"] = json!(retry_after_ms);
        }
        let mut response = (self.status, Json(body)).into_response();
        if let Some(retry_after_ms) = self.retry_after_ms {
            let seconds = retry_after_ms.div_ceil(1_000).max(1);
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from_str(&seconds.to_string()).expect("a decimal Retry-After"),
            );
        }
        if let Some(challenge) = self.challenge {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static(challenge),
            );
        }
        response
    }
}

/// A JSON-RPC 2.0 result envelope.
pub(crate) fn jsonrpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

/// A JSON-RPC 2.0 error envelope, as a value: the caller decides the HTTP status.
pub(crate) fn jsonrpc_error_body(id: Value, code: i64, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message },
    })
}

/// A JSON-RPC 2.0 error answer with an optional `data` member.
pub(crate) fn jsonrpc_error(
    status: StatusCode,
    id: Value,
    code: i64,
    message: &str,
    data: Option<Value>,
) -> Response {
    let error = match data {
        Some(data) => json!({ "code": code, "message": message, "data": data }),
        None => json!({ "code": code, "message": message }),
    };
    (
        status,
        Json(json!({ "jsonrpc": "2.0", "id": id, "error": error })),
    )
        .into_response()
}

/// The 400 every malformed JSON-RPC request gets (`-32600 "invalid request"`).
pub(crate) fn invalid_protocol_request(id: Value, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(jsonrpc_error_body(id, -32600, message)),
    )
        .into_response()
}

/// The 400 a body that is not JSON gets (`-32700 "parse error"`, id null).
pub(crate) fn parse_error() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(jsonrpc_error_body(Value::Null, -32700, "parse error")),
    )
        .into_response()
}

/// The local `-32601 "method not found"` answer (HTTP 200).
pub(crate) fn method_not_found(id: Value) -> Response {
    (
        StatusCode::OK,
        Json(jsonrpc_error_body(id, -32601, "method not found")),
    )
        .into_response()
}

/// The 202 empty answer a valid notification gets: no dispatch, no target, no row.
pub(crate) fn accepted() -> Response {
    StatusCode::ACCEPTED.into_response()
}

/// An empty 200 answer for local `ping`.
pub(crate) fn empty_ok() -> Response {
    (StatusCode::OK, Json(json!({}))).into_response()
}

/// A parsed JSON-RPC request envelope that is valid enough to dispatch.
#[derive(Debug)]
pub(crate) struct Envelope {
    /// The request id; `None` is a notification (answered 202 before dispatch).
    pub id: Option<Value>,
    /// The request method.
    pub method: String,
}

impl Envelope {
    /// The id value for a reply: the request's own id, or `null`.
    pub(crate) fn reply_id(&self) -> Value {
        self.id.clone().unwrap_or(Value::Null)
    }
}

/// Validate one parsed JSON body per the console's envelope rules.
///
/// The error is already the closed wire answer: parse error, `-32600` with null id, or `-32600`
/// with the request's own id. A notification is valid and returns `Ok` with `id: None`; the caller
/// answers 202 before looking at the method.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
pub(crate) fn validate_request(body: &[u8]) -> Result<Envelope, Response> {
    let request: Value = match serde_json::from_slice(body) {
        Ok(request) => request,
        Err(_) => return Err(parse_error()),
    };
    validate_value(request)
}

/// The same validation over an already-parsed JSON value.
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
pub(crate) fn validate_value(request: Value) -> Result<Envelope, Response> {
    let Some(object) = request.as_object() else {
        return Err(invalid_protocol_request(Value::Null, "invalid request"));
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid_protocol_request(Value::Null, "invalid request"));
    }
    let id = object.get("id").cloned();
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Err(invalid_protocol_request(
            id.unwrap_or(Value::Null),
            "invalid request",
        ));
    };
    Ok(Envelope {
        id,
        method: method.to_owned(),
    })
}

/// Whether the request body is JSON. A missing `Content-Type` is not JSON: the endpoint does not
/// guess what an unlabelled body means.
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

/// Whether the client accepts a JSON answer. An absent `Accept` is `*/*` by HTTP's rule.
/// `text/event-stream` alone is refused: this endpoint has no server-initiated messages.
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

/// Why one mesh answer could not be unwrapped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnpackError {
    /// The answer was not the `{id, result|error}` envelope.
    NotEnvelope,
}

/// Unwrap the one `{id, result|error}` envelope a mesh dial returns into the inner JSON-RPC body.
///
/// A success frame carries the full JSON-RPC response under `result`; a target refusal carries the
/// full JSON-RPC response under `error`; both become the HTTP-200 body. Anything else is a broken
/// peer answer and maps to `502 bad_gateway`. This is the one unwrap shared by the S4 forwarders
/// and the S1 `/entry/mcp` dial leg.
pub(crate) fn unpack_mesh_answer(answer: Value) -> Result<Value, UnpackError> {
    let Some(object) = answer.as_object() else {
        return Err(UnpackError::NotEnvelope);
    };
    if !object.contains_key("id") || object.len() != 2 {
        return Err(UnpackError::NotEnvelope);
    }
    let result = object.get("result");
    let error = object.get("error");
    match (result, error) {
        (Some(result), None) => Ok(result.clone()),
        (None, Some(error)) => Ok(error.clone()),
        _ => Err(UnpackError::NotEnvelope),
    }
}

/// A refusal for a body over the 8 MiB inbound bound.
pub(crate) fn too_large() -> Response {
    WireError::payload_too_large().into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    async fn body_json(response: Response) -> Value {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[test]
    fn validate_accepts_a_well_formed_request_and_keeps_its_id() {
        let envelope = validate_request(br#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#).unwrap();
        assert_eq!(envelope.id, Some(json!(7)));
        assert_eq!(envelope.method, "ping");
    }

    #[test]
    fn validate_treats_absent_id_as_a_notification_but_present_null_as_an_id() {
        let absent = validate_request(br#"{"jsonrpc":"2.0","method":"ping"}"#).unwrap();
        assert_eq!(absent.id, None);
        assert_eq!(absent.reply_id(), Value::Null);
        let present_null =
            validate_request(br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#).unwrap();
        assert_eq!(present_null.id, Some(Value::Null));
        assert_eq!(present_null.reply_id(), Value::Null);
    }

    #[tokio::test]
    async fn validate_refuses_non_json_with_the_parse_error_body() {
        let response = validate_request(b"not json").unwrap_err();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            body_json(response).await,
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"parse error"}})
        );
    }

    #[tokio::test]
    async fn validate_refuses_a_batch_or_non_object_with_null_id() {
        for body in [b"[]".as_slice(), b"\"x\"".as_slice(), b"null".as_slice()] {
            let response = validate_request(body).unwrap_err();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(
                body_json(response).await,
                json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"invalid request"}})
            );
        }
    }

    #[tokio::test]
    async fn validate_refuses_a_wrong_jsonrpc_version_with_null_id() {
        let response =
            validate_request(br#"{"jsonrpc":"1.0","id":3,"method":"ping"}"#).unwrap_err();
        assert_eq!(
            body_json(response).await,
            json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"invalid request"}})
        );
    }

    #[tokio::test]
    async fn validate_refuses_a_missing_method_with_the_request_id() {
        let response = validate_request(br#"{"jsonrpc":"2.0","id":"abc"}"#).unwrap_err();
        assert_eq!(
            body_json(response).await,
            json!({"jsonrpc":"2.0","id":"abc","error":{"code":-32600,"message":"invalid request"}})
        );
    }

    #[tokio::test]
    async fn wire_error_renders_only_its_closed_fields() {
        let response = WireError::forbidden("workspace_mcp_denied").into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert!(response.headers().get(header::WWW_AUTHENTICATE).is_none());
        assert_eq!(
            body_json(response).await,
            json!({"error":"workspace_mcp_denied"})
        );
    }

    #[tokio::test]
    async fn a_retrying_refusal_carries_the_same_hint_in_body_and_header() {
        let response = WireError::unavailable("devices not connected")
            .saying("connect one")
            .retrying(1_500)
            .into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response.headers().get(header::RETRY_AFTER).unwrap(), "2");
        assert_eq!(
            body_json(response).await,
            json!({
                "error": "devices not connected",
                "message": "connect one",
                "retry_after_ms": 1500,
            })
        );
    }

    #[tokio::test]
    async fn bare_challenge_and_invalid_token_challenge_are_distinct() {
        let bare = WireError::unauthorized().challenging().into_response();
        assert_eq!(
            bare.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            BEARER_CHALLENGE
        );
        let invalid = WireError::unauthorized()
            .with_invalid_bearer()
            .into_response();
        assert_eq!(
            invalid.headers().get(header::WWW_AUTHENTICATE).unwrap(),
            INVALID_BEARER_CHALLENGE
        );
    }

    #[test]
    fn content_type_must_be_application_json_with_optional_parameters() {
        let headers = |value: &str| {
            let mut map = HeaderMap::new();
            map.insert(header::CONTENT_TYPE, HeaderValue::from_str(value).unwrap());
            map
        };
        assert!(content_type_is_json(&headers("application/json")));
        assert!(content_type_is_json(&headers(
            "Application/JSON; charset=utf-8"
        )));
        assert!(!content_type_is_json(&headers("text/plain")));
        assert!(!content_type_is_json(&HeaderMap::new()));
    }

    #[test]
    fn accept_must_name_json_or_a_wildcard_and_rejects_sse_only() {
        let headers = |value: &str| {
            let mut map = HeaderMap::new();
            map.insert(header::ACCEPT, HeaderValue::from_str(value).unwrap());
            map
        };
        assert!(accept_allows_json(&HeaderMap::new()));
        assert!(accept_allows_json(&headers("application/json")));
        assert!(accept_allows_json(&headers("application/json, text/plain")));
        assert!(accept_allows_json(&headers("*/*")));
        assert!(accept_allows_json(&headers("application/*")));
        assert!(!accept_allows_json(&headers("text/event-stream")));
        assert!(!accept_allows_json(&headers("text/plain")));
    }

    #[test]
    fn unpack_returns_the_inner_body_from_either_member() {
        let success = json!({"id": 1, "result": {"jsonrpc":"2.0","id":1,"result":{"tools":[]}}});
        assert_eq!(
            unpack_mesh_answer(success).unwrap(),
            json!({"jsonrpc":"2.0","id":1,"result":{"tools":[]}})
        );
        let refusal = json!({"id": 1, "error": {"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"no"}}});
        assert_eq!(
            unpack_mesh_answer(refusal).unwrap(),
            json!({"jsonrpc":"2.0","id":1,"error":{"code":-32001,"message":"no"}})
        );
    }

    #[test]
    fn unpack_refuses_every_shape_that_is_not_one_envelope() {
        for bad in [
            json!(null),
            json!([]),
            json!({"result": {}}),
            json!({"id": 1}),
            json!({"id": 1, "result": {}, "error": {}}),
            json!({"id": 1, "result": 2, "extra": 3}),
        ] {
            assert_eq!(unpack_mesh_answer(bad), Err(UnpackError::NotEnvelope));
        }
    }

    #[tokio::test]
    async fn local_method_and_ping_answers_are_exact() {
        let missing = method_not_found(json!(4));
        assert_eq!(missing.status(), StatusCode::OK);
        assert_eq!(
            body_json(missing).await,
            json!({"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"method not found"}})
        );
        assert_eq!(accepted().status(), StatusCode::ACCEPTED);
        assert_eq!(empty_ok().status(), StatusCode::OK);
    }

    #[test]
    fn the_constant_names_match_the_wire_contract() {
        assert_eq!(PROTOCOL_VERSION, "2025-06-18");
        assert_eq!(SERVER_NAME, "summrise-entry");
        assert_eq!(MAX_BODY_BYTES, 8 * 1024 * 1024);
        assert_eq!(MAX_SCOPE_DEVICES, 4096);
        assert_eq!(MAX_TARGET_TOOLS, 1024);
    }
}
