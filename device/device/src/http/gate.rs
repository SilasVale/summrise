//! The gate shared by the loopback panel reads: a loopback peer, then this boot's panel token.

use std::net::SocketAddr;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;

use super::{error_response, AppState};

/// The shared gate of the loopback panel reads.
///
/// The peer check runs first, so a remote caller learns nothing about the token, and a caller on
/// this machine gets one generic refusal whether the token is absent, malformed or wrong.
pub(super) fn panel_read_gate(
    app: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
) -> Result<(), Response> {
    if !peer.ip().is_loopback() {
        return Err(error_response(StatusCode::FORBIDDEN, "loopback_only", None));
    }
    if !app.panel_authorized(headers) {
        return Err(error_response(StatusCode::FORBIDDEN, "unauthorized", None));
    }

    Ok(())
}
