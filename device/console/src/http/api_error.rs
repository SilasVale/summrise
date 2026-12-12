//! The console's refusal shape: the `{"error": "<code>"}` body, the status, the optional retry
//! hint and enrollment counts, the not-sent marker and the bearer challenge.
//!
//! Split from `http.rs` as the contiguous block from the `ApiError` struct through its
//! `IntoResponse`: every door builds one of these and the router renders it, so the shape and its
//! wire contract live together.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;

use crate::codes::EnrollmentStatus;

/// A refusal the console renders as `{"error": "<code>"}`, plus an optional sentence a page can
/// show verbatim. The sentence is additive: callers that switch on `error` are unchanged, and a
/// refusal whose next step is not obvious from its code carries the action in words.
pub(crate) struct ApiError {
    pub(super) status: StatusCode,
    pub(super) code: &'static str,
    pub(super) message: Option<String>,
    /// Present only when nothing was written and a retry is safe: the body's `retry_after_ms`
    /// and the HTTP `Retry-After` header carry the same fact.
    pub(super) retry_after_ms: Option<u64>,
    /// Present only on the enrollment-cap refusal: live capacity, never a code or hash.
    pub(super) enrollment_status: Option<EnrollmentStatus>,
    /// Set only by a transport failure that proved no frame was sent.
    pub(super) not_sent: bool,
    /// The `WWW-Authenticate` challenge, on the 401s whose credential is a bearer.
    pub(super) challenge: Option<&'static str>,
}

/// The challenge for a door that wants a bearer and was given none.
const BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\"";

/// The challenge for a door that was given a bearer it does not accept.
const INVALID_BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\", error=\"invalid_token\"";

impl ApiError {
    pub(super) fn unauthorized() -> Self {
        ApiError {
            status: StatusCode::UNAUTHORIZED,
            code: "unauthorized",
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn forbidden(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::FORBIDDEN,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn bad_request(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::BAD_REQUEST,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn not_found(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::NOT_FOUND,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn too_many(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn unavailable(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn bad_gateway(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::BAD_GATEWAY,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn gateway_timeout(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::GATEWAY_TIMEOUT,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn internal() -> Self {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal",
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    pub(super) fn internal_code(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    /// Attach the sentence a person reads. It names the next action, never only the failure.
    pub(super) fn saying(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Mark the refusal as safe to retry, and say how long the caller should wait.
    pub(super) fn retrying(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    /// Attach the live code count and earliest expiry. The type has no code or hash field.
    pub(super) fn with_enrollment_status(mut self, status: EnrollmentStatus) -> Self {
        self.enrollment_status = Some(status);
        self
    }

    /// A channel refusal before send is proof independent of a status code or retry delay.
    pub(super) fn not_sent(mut self) -> Self {
        self.not_sent = true;
        self
    }

    /// The 401 for a bearer door that was given no bearer.
    pub(super) fn challenging(mut self) -> Self {
        self.challenge = Some(BEARER_CHALLENGE);
        self
    }

    /// The 401 for a bearer door that was given a bearer it does not accept.
    pub(super) fn with_invalid_bearer(mut self) -> Self {
        self.challenge = Some(INVALID_BEARER_CHALLENGE);
        self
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
