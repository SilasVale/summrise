//! The control role's refusal shape: the console's `{"error": "<code>"}` body, the status,
//! the optional retry hint and enrollment counts, the not-sent marker and the bearer challenge.
//!
//! Every control handler renders its refusal through [`ApiError`], and the type is re-exported
//! at the crate root (`summrise_control::ApiError`) so the hub entry and the temporarily
//! dependent console can name it without touching `serve`. The wire shape, status codes and
//! optional members are byte-for-byte the console's: the page and existing clients already
//! read them.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::codes::EnrollmentStatus;

/// A refusal the control role renders as `{"error": "<code>"}`, plus an optional sentence a
/// page can show verbatim. The sentence is additive: callers that switch on `error` are
/// unchanged, and a refusal whose next step is not obvious from its code carries the action in
/// words.
#[derive(Clone, Debug)]
pub struct ApiError {
    pub(crate) status: StatusCode,
    pub(crate) code: &'static str,
    pub(crate) message: Option<String>,
    /// Present only when nothing was written and a retry is safe: the body's `retry_after_ms`
    /// and the HTTP `Retry-After` header carry the same fact.
    pub(crate) retry_after_ms: Option<u64>,
    /// Present only on the enrollment-cap refusal: live capacity, never a code or hash.
    pub(crate) enrollment_status: Option<EnrollmentStatus>,
    /// Set only by a transport failure that proved no frame was sent.
    pub(crate) not_sent: bool,
    /// The `WWW-Authenticate` challenge, on the 401s whose credential is a bearer.
    pub(crate) challenge: Option<&'static str>,
}

/// The challenge for a door that wants a bearer and was given none.
const BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\"";

/// The challenge for a door that was given a bearer it does not accept.
const INVALID_BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\", error=\"invalid_token\"";

impl ApiError {
    /// The empty refusal skeleton both constructors and the public builders share.
    fn at(status: StatusCode, code: &'static str) -> Self {
        ApiError {
            status,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    /// `401 {"error":"unauthorized"}`: no verified principal, or a bearer door without one.
    pub fn unauthorized() -> Self {
        Self::at(StatusCode::UNAUTHORIZED, "unauthorized")
    }

    /// `403 {"error":"<code>"}`.
    pub fn forbidden(code: &'static str) -> Self {
        Self::at(StatusCode::FORBIDDEN, code)
    }

    /// `400 {"error":"<code>"}`.
    pub fn bad_request(code: &'static str) -> Self {
        Self::at(StatusCode::BAD_REQUEST, code)
    }

    /// `404 {"error":"<code>"}`.
    pub fn not_found(code: &'static str) -> Self {
        Self::at(StatusCode::NOT_FOUND, code)
    }

    /// `429 {"error":"<code>"}`.
    pub fn too_many(code: &'static str) -> Self {
        Self::at(StatusCode::TOO_MANY_REQUESTS, code)
    }

    /// `503 {"error":"<code>"}`.
    pub fn unavailable(code: &'static str) -> Self {
        Self::at(StatusCode::SERVICE_UNAVAILABLE, code)
    }

    /// `502 {"error":"<code>"}`.
    pub fn bad_gateway(code: &'static str) -> Self {
        Self::at(StatusCode::BAD_GATEWAY, code)
    }

    /// `504 {"error":"<code>"}`.
    pub fn gateway_timeout(code: &'static str) -> Self {
        Self::at(StatusCode::GATEWAY_TIMEOUT, code)
    }

    /// `500 {"error":"internal"}`.
    pub fn internal() -> Self {
        Self::at(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    }

    /// `500 {"error":"<code>"}` where the code names a bounded internal cause.
    pub fn internal_code(code: &'static str) -> Self {
        Self::at(StatusCode::INTERNAL_SERVER_ERROR, code)
    }

    /// A bare refusal with an explicit status and code (used by the hub mount's closed rows).
    pub fn with_status(status: StatusCode, code: &'static str) -> Self {
        Self::at(status, code)
    }

    /// Attach the sentence a person reads. It names the next action, never only the failure.
    pub fn saying(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Mark the refusal as safe to retry, and say how long the caller should wait.
    pub fn retrying(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    /// Attach the live code count and earliest expiry. The type has no code or hash field.
    pub fn with_enrollment_status(mut self, status: EnrollmentStatus) -> Self {
        self.enrollment_status = Some(status);
        self
    }

    /// A channel refusal before send is proof independent of a status code or retry delay.
    pub fn not_sent(mut self) -> Self {
        self.not_sent = true;
        self
    }

    /// The 401 for a bearer door that was given no bearer.
    pub fn challenging(mut self) -> Self {
        self.challenge = Some(BEARER_CHALLENGE);
        self
    }

    /// The 401 for a bearer door that was given a bearer it does not accept.
    pub fn with_invalid_bearer(mut self) -> Self {
        self.challenge = Some(INVALID_BEARER_CHALLENGE);
        self
    }

    /// The HTTP status this refusal answers with.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// The closed wire code this refusal answers with.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// The optional human sentence, when the refusal carries one.
    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.code });
        if self.not_sent {
            body["delivery"] = json!("not_sent");
        }
        if let Some(message) = self.message {
            body["message"] = json!(message);
        }
        if let Some(retry_after_ms) = self.retry_after_ms {
            body["retry_after_ms"] = json!(retry_after_ms);
        }
        if let Some(status) = self.enrollment_status {
            body["outstanding_codes"] = json!(status.outstanding_codes);
            body["earliest_expires_at_ms"] = json!(status.earliest_expires_at_ms);
        }
        let mut response = (self.status, Json(body)).into_response();
        if let Some(retry_after_ms) = self.retry_after_ms {
            // `Retry-After` is in seconds; round up so a 250 ms wait is not advertised as zero.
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
