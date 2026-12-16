//! The J-row read gate: one operator-assertion verification, shared by all seven routes.
//!
//! Modelled on `entry/mount.rs::operator_gate`, minus the body binding and minus the ingress row:
//! a GET binds no body and a read is not a routed control action. The order is the mount's:
//! origin/CSRF rule first (a state-changing request from a foreign origin is refused before the
//! cookie is read), the assertion cookie's presence, then the one assertion verification binding
//! the method and path. Any verified workspace principal may read (console `OperatorSession`
//! parity; R11).

use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;

use crate::entry::auth::{self, AuthError, CookieJar};
use crate::entry::door::{entry_error, DoorState};

/// Verify one J-row request against the entry's assertion gate. Returns the verified principal, or
/// the closed auth response (`entry_auth_required` family, 401/403, `no-store`).
#[allow(clippy::result_large_err)] // the closed error answer is the wire Response every door returns
pub(crate) fn verify_operator(
    state: &DoorState,
    method: &Method,
    headers: &HeaderMap,
    path: &str,
) -> Result<auth::Verified, Response> {
    let Some(auth) = state.auth.as_ref() else {
        return Err(entry_error(
            StatusCode::NOT_IMPLEMENTED,
            "entry_not_routed",
            None,
        ));
    };
    let cookies = CookieJar::from_headers(headers);
    if let Err(error) = auth::check_origin(method, headers, &state.allowed_hosts, &cookies, false) {
        return Err(auth::auth_error(error));
    }
    let Some(assertion) = cookies.assertion else {
        return Err(auth::auth_error(AuthError::Missing));
    };
    // A read names no body: the proof binds the method and path only.
    auth.verify(&assertion, method.as_str(), path, None)
        .map_err(auth::auth_error)
}
