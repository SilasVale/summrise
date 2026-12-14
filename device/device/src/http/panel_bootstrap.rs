//! The device-local page's bootstrap: mint and redeem a single-use panel-token ticket.
//!
//! The React page is public bytes (the console door serves the identical bundle), so it cannot
//! carry this boot's panel token in its markup. A loopback caller with an allowlisted Host mints a
//! short-TTL ticket here and redeems it exactly once for the token; the ticket store lives in
//! [`AppState`] and is never logged or persisted. The router in [`crate::http`] mounts both doors.

use super::*;

/// S0/B5 bootstrap (panel-retirement design §2/§3): how the device-local React page receives
/// this boot's panel token without the secret ever entering the static page bytes. The page
/// bundle is public (the console door serves the identical bytes), so the token travels only
/// in this endpoint's no-store JSON to a caller that is already on loopback with an allowlisted
/// Host. The ticket is single-use with a short TTL; redeeming it consumes it atomically.
///
/// Audit posture, stated rather than assumed: minting a ticket is exempt in exactly the way
/// serving `GET /panel` is exempt today — the panel page has carried the token in its meta to
/// loopback callers since the panel existed, with no audit line for the read itself. Every
/// privileged call made with the redeemed token keeps its own audit line in its own handler.
/// Ticket and token values are never logged here.
const BOOTSTRAP_TICKET_TTL_MS: u64 = 60_000;

/// The Host allowlist for bootstrap: a browser on this machine names a loopback host; anything
/// else (a public hostname, a missing Host) is a rebinding-shaped request and is refused.
fn bootstrap_host_allowed(headers: &HeaderMap) -> bool {
    let Some(host) = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let host = host.trim().to_ascii_lowercase();
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host.split(':').next().unwrap_or("")
    };
    matches!(name, "127.0.0.1" | "::1" | "localhost")
}

/// The bootstrap gate, fail-closed in both halves: loopback peer first (the same refusal the
/// panel pages use), then the Host allowlist. Either failure is a 403 with no token material.
// The refusal is an axum `Response`, large by construction; boxing it would allocate on a path
// that already ends the request.
#[allow(clippy::result_large_err)]
fn bootstrap_gate(peer: SocketAddr, headers: &HeaderMap) -> Result<(), Response> {
    if !peer.ip().is_loopback() {
        return Err(error_response(StatusCode::FORBIDDEN, "loopback_only", None));
    }
    if !bootstrap_host_allowed(headers) {
        return Err(error_response(
            StatusCode::FORBIDDEN,
            "host_not_allowed",
            None,
        ));
    }
    Ok(())
}

fn bootstrap_no_store() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    headers
}

/// `GET /api/panel/bootstrap`: mint a single-use, short-TTL ticket (see the module note above).
pub(super) async fn panel_bootstrap_ticket(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if let Err(refusal) = bootstrap_gate(peer, &headers) {
        return refusal;
    }
    let now = now_ms().max(0) as u64;
    let expires_at_ms = now + BOOTSTRAP_TICKET_TTL_MS;
    let ticket = mint_panel_token();
    {
        let mut tickets = app
            .bootstrap_tickets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tickets.retain(|_, expiry| *expiry > now);
        tickets.insert(ticket.clone(), expires_at_ms);
    }
    (
        bootstrap_no_store(),
        Json(serde_json::json!({
            "ticket": ticket,
            "expires_at_ms": expires_at_ms,
            "local": true,
        })),
    )
        .into_response()
}

/// The redeem request body: the ticket, and nothing else.
#[derive(serde::Deserialize)]
pub(super) struct BootstrapRedeemBody {
    pub(super) ticket: String,
}

/// `POST /api/panel/bootstrap/redeem`: consume a ticket once for this boot's panel token.
/// Unknown, expired and replayed tickets are indistinguishable refusals (403), so the endpoint
/// is not an oracle for which tickets exist.
pub(super) async fn panel_bootstrap_redeem(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<BootstrapRedeemBody>,
) -> Response {
    if let Err(refusal) = bootstrap_gate(peer, &headers) {
        return refusal;
    }
    let now = now_ms().max(0) as u64;
    let consumed = {
        let mut tickets = app
            .bootstrap_tickets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        tickets.remove(&body.ticket)
    };
    match consumed {
        Some(expiry) if expiry > now => (
            bootstrap_no_store(),
            Json(serde_json::json!({
                "panel_token": app.panel_token,
                "local": true,
            })),
        )
            .into_response(),
        _ => error_response(StatusCode::FORBIDDEN, "bootstrap_refused", None),
    }
}
