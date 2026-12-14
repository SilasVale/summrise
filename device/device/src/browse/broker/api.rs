//! Broker types and auth: the lifecycle, the error body, the request payloads, the
//! session/caller records and the constant-shape secret comparison.
//!
//! Extracted from `broker.rs`; the parent imports every moved name, so paths and
//! behavior are unchanged.

use super::*;

/// The lifecycle in design §4. `recovering` is the one-restart state between a crash and serving.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lifecycle {
    Starting,
    Ready,
    Serving,
    Idle,
    Recovering,
    Draining,
    Stopped,
    Failed,
}

impl Lifecycle {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Ready => "ready",
            Self::Serving => "serving",
            Self::Idle => "idle",
            Self::Recovering => "recovering",
            Self::Draining => "draining",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}

/// A JSON error body shaped as `{error:{code,message,detail?}}`.
#[derive(Debug)]
pub(super) struct ApiError {
    pub(super) status: StatusCode,
    pub(super) code: &'static str,
    pub(super) message: String,
    pub(super) detail: Option<String>,
}

impl ApiError {
    pub(super) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: scrub(&message.into()),
            detail: None,
        }
    }

    pub(super) fn bad(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }

    pub(super) fn unauthorized() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "missing or wrong browse token",
        )
    }

    pub(super) fn not_found(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    pub(super) fn limit(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "limit", message)
    }

    pub(super) fn unavailable(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, code, message)
    }

    pub(super) fn timeout(method: &str) -> Self {
        Self::new(
            StatusCode::GATEWAY_TIMEOUT,
            "timeout",
            format!("{method} exceeded its deadline"),
        )
    }

    pub(super) fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(scrub(&detail.into()));
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut error = json!({
            "code": self.code,
            "message": scrub(&self.message),
        });
        if let Some(detail) = self.detail {
            error
                .as_object_mut()
                .expect("the error object is built as an object")
                .insert("detail".to_owned(), Value::String(scrub(&detail)));
        }
        (self.status, Json(json!({ "error": error }))).into_response()
    }
}

impl From<CdpError> for ApiError {
    fn from(error: CdpError) -> Self {
        match error {
            CdpError::Timeout {
                ref method,
                timeout_ms,
            } => Self::timeout(method).with_detail(format!("{timeout_ms} ms")),
            CdpError::MessageTooLarge { bytes, max } => {
                Self::limit(format!("a CDP message of {bytes} bytes exceeds {max}"))
            }
            CdpError::Protocol { ref message, .. } if message.contains("clipboard_refused") => {
                Self::bad("clipboard_refused", "clipboard access is not available")
            }
            other => Self::unavailable("browser_crashed", other.to_string()),
        }
    }
}

pub(super) type ApiResult<T> = Result<T, ApiError>;

#[derive(Debug, Deserialize)]
pub(super) struct ReadRequest {
    pub(super) url: String,
    pub(super) wait_until: Option<String>,
    pub(super) timeout_ms: Option<u64>,
    pub(super) screenshot: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct NavigateRequest {
    pub(super) url: String,
    pub(super) timeout_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RefRequest {
    #[serde(rename = "ref")]
    pub(super) reference: String,
}

#[derive(Debug, Deserialize)]
pub(super) struct TypeRequest {
    #[serde(rename = "ref")]
    pub(super) reference: String,
    pub(super) text: String,
    pub(super) submit: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub(super) struct EvalRequest {
    pub(super) expr: String,
}

/// One MCP session's browser context. `pages` is the per-context tab count the ceiling checks.
/// `capability` is the bearer proof returned at open; `owner` is the optional caller identity that
/// the boot token alone cannot spoof.
#[derive(Clone, Debug)]
pub(super) struct Session {
    pub(super) id: String,
    pub(super) context: String,
    pub(super) target: String,
    pub(super) connection: String,
    pub(super) pages: usize,
    pub(super) capability: String,
    pub(super) owner: Option<String>,
}

/// What the HTTP layer knows about the caller of a session route.
#[derive(Clone, Debug, Default)]
pub(super) struct Caller {
    pub(super) capability: Option<String>,
    pub(super) owner: Option<String>,
}

impl Caller {
    pub(super) fn from_headers(headers: &HeaderMap) -> Self {
        Self {
            capability: headers
                .get(CAPABILITY_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            owner: headers
                .get(OWNER_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        }
    }
}

/// Constant-shape comparison: neither a token nor a capability becomes a prefix oracle.
pub(super) fn secret_eq(provided: Option<&str>, expected: &str) -> bool {
    let Some(provided) = provided else {
        return false;
    };
    let a = provided.as_bytes();
    let b = expected.as_bytes();
    let mut difference = a.len() ^ b.len();
    for (left, right) in a.iter().zip(b) {
        difference |= (left ^ right) as usize;
    }
    difference == 0
}
