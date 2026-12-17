//! The in-process control adapter: the group host drives the hub's real control handlers
//! (`summrise_control::serve::router`) without a socket, a cookie, an operator assertion or a
//! browser session.
//!
//! For every call it constructs the `VerifiedPrincipal` the hub entry's assertion gate used to
//! insert — the hosted workspace, the fixed owner principal (`"00" * 16`), the role the group
//! role maps to, the current grant epoch and a short expiry — and dispatches the request through
//! the real router with `tower::ServiceExt::oneshot`. The extractor and every handler's own
//! role check and audit rows are therefore the same ones the operator surface uses; a group
//! adapter that forgets the extension would still be refused `401 unauthorized`, and a member
//! that reached an admin handler would still be refused `403 workspace_policy_denied` with the
//! handler's own `denied` audit row.
//!
//! Role mapping: group `admin` → `ClaimRole::Admin`; group `member` → `ClaimRole::Operator`
//! (the control rung that may call services but may not administer). The group host enforces
//! its own admin gate for `tokens.*`, `enroll`, `rename` and `machines.remove` before calling
//! here, because several member-class control rows (`POST /enroll`, `POST /fleet/:id/name`,
//! `DELETE /fleet/:id`) do not call `require_admin` themselves.

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use serde_json::Value;
use summrise_control::serve::router;
use summrise_control::serve::state::{ControlState, VerifiedPrincipal};
use summrise_protocol::principal::Role as ClaimRole;
use tower::ServiceExt;

use super::proto::{codes, GroupError};
use super::store::GroupRole;

/// The owner principal id (`PrincipalId::OWNER`, 16 zero bytes): the group adapter acts as the
/// workspace owner, matching the single-operator workspace the control role hosts.
const OWNER_PRINCIPAL_ID: &str = "00000000000000000000000000000000";

/// How long the adapter's constructed principal is valid. The adapter builds one per call, so
/// this is only a sanity bound for the extractor, never a cached credential.
const PRINCIPAL_TTL_MS: u64 = 60_000;

/// The largest control answer body the adapter will read.
const MAX_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// The control router behind the group host, on the hub's live [`ControlState`].
pub(crate) struct ControlAdapter {
    state: ControlState,
    router: axum::Router,
}

impl ControlAdapter {
    /// Build the adapter over the hub's control state (one router over the same state).
    pub(crate) fn new(state: ControlState) -> Self {
        let router = router(state.clone());
        ControlAdapter { state, router }
    }

    /// The control state the adapter dispatches against.
    pub(crate) fn state(&self) -> &ControlState {
        &self.state
    }

    /// Whether `device_id` is a registered device row of the hosted workspace.
    pub(crate) fn has_device(&self, device_id: &str) -> bool {
        let workspace = self.state.workspace_id();
        self.state
            .role()
            .devices
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_for(device_id, &workspace)
            .is_some()
    }

    /// Dispatch one control request as `actor`'s role and return the handler's JSON body.
    ///
    /// A 2xx answer is `Ok(body)` (`Value::Null` for an empty body, e.g. 204). A refusal is
    /// `Err`: a JSON refusal keeps the handler's own code and message; an unparseable shape
    /// refusal is `invalid_request`; an unexpected 5xx/401 is `control_unavailable`.
    pub(crate) async fn call(
        &self,
        method: Method,
        path: &str,
        actor: GroupRole,
        body: Option<Value>,
    ) -> Result<Value, GroupError> {
        let now = self.state.now_ms();
        let workspace = self.state.workspace();
        let principal = VerifiedPrincipal {
            workspace: workspace.id.as_hex(),
            principal_id: OWNER_PRINCIPAL_ID.to_owned(),
            role: match actor {
                GroupRole::Admin => ClaimRole::Admin,
                // The control rung for a non-admin member: may call services, may not
                // administer. `ClaimRole::Member` would stay readable only; the group member's
                // own handlers (`GET /fleet`, `GET /tokens`) accept any verified principal, and
                // admin rows still refuse both rungs.
                GroupRole::Member => ClaimRole::Operator,
            },
            epoch: workspace.grant_epoch,
            expires_at_ms: now.saturating_add(PRINCIPAL_TTL_MS),
        };
        let (body, has_body) = match body {
            Some(value) => (
                Body::from(serde_json::to_vec(&value).map_err(|_| {
                    GroupError::new(
                        codes::INVALID_REQUEST,
                        "the adapted control request body could not be serialized",
                    )
                })?),
                true,
            ),
            None => (Body::empty(), false),
        };
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "127.0.0.1:7736");
        if has_body {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
        }
        let mut request = builder.body(body).map_err(|_| {
            GroupError::new(
                codes::INVALID_REQUEST,
                "the adapted control request could not be built",
            )
        })?;
        request.extensions_mut().insert(principal);
        let response = self.router.clone().oneshot(request).await.map_err(|_| {
            GroupError::new(
                codes::CONTROL_UNAVAILABLE,
                "the control router did not answer",
            )
        })?;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .map_err(|_| {
                GroupError::new(
                    codes::CONTROL_UNAVAILABLE,
                    "the control answer could not be read",
                )
            })?;
        let parsed: Option<Value> = if bytes.is_empty() {
            None
        } else {
            serde_json::from_slice(&bytes).ok()
        };
        if status.is_success() {
            return Ok(parsed.unwrap_or(Value::Null));
        }
        if let Some(value) = parsed.as_ref() {
            if let Some(code) = value.get("error").and_then(Value::as_str) {
                let message = value
                    .get("message")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("the control handler refused the request ({code})"));
                return Err(GroupError::new(code, message));
            }
        }
        if status == StatusCode::UNPROCESSABLE_ENTITY
            || status == StatusCode::UNSUPPORTED_MEDIA_TYPE
            || status == StatusCode::BAD_REQUEST
        {
            return Err(GroupError::new(
                codes::INVALID_REQUEST,
                "the control handler rejected the request shape",
            ));
        }
        if status == StatusCode::UNAUTHORIZED {
            return Err(GroupError::new(
                codes::CONTROL_UNAVAILABLE,
                "the control handler refused the adapted principal",
            ));
        }
        Err(GroupError::new(
            codes::CONTROL_UNAVAILABLE,
            format!("the control handler answered HTTP {}", status.as_u16()),
        ))
    }
}
