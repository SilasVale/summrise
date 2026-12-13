//! The gate shared by the loopback panel reads: a loopback peer, then this boot's panel token.

use std::net::SocketAddr;

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};

use super::{error_response, AppState};

/// Why a loopback panel read was refused.
///
/// Small on purpose: the handlers carry it as their `Result` error, and a `Response` there is
/// large enough for `clippy::result_large_err` to refuse. Each variant renders exactly the
/// refusal the route's inline check wrote before the gate was shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelRefusal {
    /// The peer is not on this machine.
    Remote,
    /// The request did not carry this boot's panel token.
    Token,
}

impl IntoResponse for PanelRefusal {
    fn into_response(self) -> Response {
        match self {
            Self::Remote => error_response(StatusCode::FORBIDDEN, "loopback_only", None),
            Self::Token => error_response(StatusCode::FORBIDDEN, "unauthorized", None),
        }
    }
}

/// The shared gate of the loopback panel reads.
///
/// The peer check runs first, so a remote caller learns nothing about the token, and a caller on
/// this machine gets one generic refusal whether the token is absent, malformed or wrong.
pub(super) fn panel_read_gate(
    app: &AppState,
    peer: SocketAddr,
    headers: &HeaderMap,
) -> Result<(), PanelRefusal> {
    if !peer.ip().is_loopback() {
        return Err(PanelRefusal::Remote);
    }
    if !app.panel_authorized(headers) {
        return Err(PanelRefusal::Token);
    }

    Ok(())
}
