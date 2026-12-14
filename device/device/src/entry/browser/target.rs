//! The target MCP rows at the entry: `POST /mcp` and `POST /mcp/:id` forwarded over the mesh.
//!
//! The rows are the matrix's `Target` class (`mcp.proxy`, `mcp.device`). Like the browser door
//! they are forwarders, never an authorization point: the caller is the portable principal
//! assertion, the signed route names the device to dial, and the target still runs its one
//! admission pass and writes its one audit begin/end pair.
//!
//! The difference from `/entry/mcp` is one fact the caller states: it names the device it means.
//! The route is still looked up by the service the call names, and the signed route's target is
//! then compared with that device - a route to another device is the bare `unknown` refusal, never
//! a call to a machine the caller did not name.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::Value;

use super::call::relay;
use super::door::BrowserEntry;
use super::facts::{principal, refuse};
use crate::entry::routes::RouteId;

/// The largest call body the relay reads: the mesh's own frame ceiling, so a body the target
/// could never receive is refused before it is buffered.
const MAX_CALL_BYTES: usize = 1024 * 1024;

/// The body of `POST /mcp`: the console proxy's shape, minus the authorities the entry never
/// accepts. `grant` and `poll` are parsed only so a client that still sends them gets a named
/// refusal instead of having an authority silently dropped.
#[derive(Deserialize)]
struct McpProxy {
    device_id: String,
    request: Value,
    #[serde(default)]
    grant: Option<Value>,
}

/// One target row: read the credential, the bounded body and the device it names, then relay.
pub(crate) async fn handle(
    entry: &Arc<BrowserEntry>,
    route: RouteId,
    request: Request<Body>,
) -> Response {
    let headers = request.headers().clone();
    let path = request.uri().path().to_owned();
    let (credential, certificate) = match principal(&headers) {
        Ok(parsed) => parsed,
        Err((code, status)) => return refuse(status, code),
    };
    let body = match axum::body::to_bytes(request.into_body(), MAX_CALL_BYTES).await {
        Ok(body) => body,
        Err(_) => return refuse(StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
    };
    let (device, mcp) = match parse(route, &path, &body) {
        Ok(parsed) => parsed,
        Err(code) => return refuse(StatusCode::BAD_REQUEST, code),
    };
    if !plain_segment(&device) {
        return refuse(StatusCode::BAD_REQUEST, "malformed");
    }
    relay(entry, credential, certificate, mcp, Some(&device)).await
}

/// The device and the MCP exchange one target row carries.
fn parse(route: RouteId, path: &str, body: &Bytes) -> Result<(String, Value), &'static str> {
    if route.as_str() == "mcp.proxy" {
        let proxy: McpProxy = serde_json::from_slice(body).map_err(|_| "malformed")?;
        if proxy.grant.is_some() {
            // The entry has no console session to verify a legacy grant against, and the
            // principal is the one authority it reads: two authorities are refused, not merged.
            return Err("unsupported_authority");
        }
        return Ok((proxy.device_id, proxy.request));
    }
    let device = path.strip_prefix("/mcp/").ok_or("malformed")?;
    let mcp: Value = serde_json::from_slice(body).map_err(|_| "malformed")?;
    Ok((device.to_owned(), mcp))
}

/// Whether one instance segment is a plain path segment.
///
/// The matrix's strict path rule already ran on the whole path; this holds the segment the relay
/// reads to the same core shape (non-empty, no separator, no control byte) on its own.
fn plain_segment(segment: &str) -> bool {
    !segment.is_empty() && !segment.contains('/') && !segment.chars().any(char::is_control)
}
