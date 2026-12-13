//! The console's grant, as the device's `/ops/frames` handshake reads it.
//!
//! The frame channel is the one device route a console may open with something narrower than this
//! boot's panel token: a short-lived, single-use, frames-only grant that the console signs with the
//! same key the device already pins for every remote MCP frame. The device verifies it offline:
//! the signature against the pinned console key, the device the grant names, its expiry with the
//! clock-skew allowance, the tool the route serves, and the nonce that makes one consent one use.
//!
//! This is deliberately the same order and the same rules as [`crate::remote::admit`], so a
//! reviewer has one decision to hold rather than two that can drift. Two differences are the
//! route's, not the grant's: a build with no pinned key refuses here instead of trusting the
//! transport (the panel token is the alternative, and `/ops/frames` is loopback-only anyway), and
//! the only tool this route can use is `browser.cast`.

use summrise_protocol::MAX_CREDENTIAL_BYTES;

/// The header the console's grant travels in, on the `/ops/frames` upgrade request.
pub(crate) use summrise_core::grant::CONSOLE_GRANT_HEADER;

/// The header that carries the C1 credential on `/ops/frames` and the panel grant door.
pub(crate) const PRINCIPAL_CREDENTIAL_HEADER: &str = "x-summrise-principal-credential";

/// The same wire bound as a frame's credential: one value, at most 8192 bytes.
pub(crate) const MAX_CREDENTIAL_HEADER_BYTES: usize = MAX_CREDENTIAL_BYTES;

/// The largest grant header the device reads. The console's envelope is a few hundred bytes; the
/// bound keeps an unauthenticated caller from making the device parse an arbitrarily large string.
pub(crate) const MAX_GRANT_HEADER_BYTES: usize = 4096;

/// The one tool `/ops/frames` needs: the registry name the console signs into the grant.
pub(crate) const OPS_FRAMES_TOOL: &str = "browser.cast";

mod admission;

pub(crate) use admission::{authorize_with_principal, Admission, ConsoleAuth, Refusal};

/// Write the one ingress/routing audit row a dialed call leaves at the caller.
///
/// It is deliberately a single `begin` line with no end: the caller is not the authorization
/// point, so there is no decision to close. `decision` is `defer` (never `allow`/`deny`) and the
/// target's own admission pass writes the call's real begin/end pair. `call` is the shared request
/// id a reader joins this row to the target's record with, and `target` is the peer the route
/// names - never a workspace id or a device label.
pub(crate) async fn ingress_row(audit: &crate::mcp::Audit, target: &str, call: &str) -> bool {
    let id = audit.next_id();
    audit
        .begin_traced(
            id,
            crate::http::now_ms(),
            "mesh.dial",
            "defer",
            crate::mcp::Arrival::Mesh,
            Some(target),
            None,
            None,
            None,
            Some(call),
            false,
        )
        .await
}

/// One ingress row for a dial this device refused before it opened anything: the closed reason
/// travels in the row, and no device call was made.
pub(crate) async fn ingress_refused_row(
    audit: &crate::mcp::Audit,
    target: &str,
    call: &str,
    reason: &'static str,
) -> bool {
    audit
        .begin_refused(
            "mesh.dial",
            reason,
            crate::mcp::Arrival::Mesh,
            Some(target),
            Some(call),
        )
        .await
}
