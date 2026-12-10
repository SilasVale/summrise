//! The signed identity document: what binds this TLS session to the device's mesh identity.
//!
//! A browser cannot validate the mesh's self-signed pin, so the door separates the two things it
//! can prove: the TLS certificate is the host's (operator-provisioned, CA-trusted or not), and the
//! Ed25519 document is the device's. A CA compromise can MITM the TLS leg but cannot forge the
//! signature; a first visit is still trust-on-first-use, which is why the nonce is caller-chosen.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use summrise_mesh::keys::hex_encode;

use super::door::DoorState;
use super::headers;

/// The document's schema string; it is also the first signed line.
pub(crate) const SCHEMA: &str = "entry.identity.v1";

/// The shortest nonce the door accepts, in hex characters (16 bytes).
pub(crate) const NONCE_MIN_HEX: usize = 32;
/// The longest nonce the door accepts, in hex characters (64 bytes).
pub(crate) const NONCE_MAX_HEX: usize = 128;

/// Why a nonce was refused.
enum NonceError {
    /// No `nonce` parameter at all.
    Missing,
    /// Present but not one lowercase-hex value of the accepted length.
    Invalid,
}

/// The one `nonce` parameter, validated: 32..=128 lowercase hex characters.
///
/// The query is parsed by hand rather than through a map, because a map would silently keep the
/// last of repeated parameters; a repeated nonce is ambiguous and is refused.
fn nonce(query: Option<&str>) -> Result<String, NonceError> {
    let Some(query) = query else {
        return Err(NonceError::Missing);
    };
    let mut found: Option<&str> = None;
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        if name != "nonce" {
            continue;
        }
        if found.is_some() {
            return Err(NonceError::Invalid);
        }
        found = Some(value);
    }
    let value = found.ok_or(NonceError::Missing)?;
    if !(NONCE_MIN_HEX..=NONCE_MAX_HEX).contains(&value.len())
        || !value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(NonceError::Invalid);
    }
    Ok(value.to_owned())
}

/// The exact bytes the device signs (UTF-8, `\n`-joined).
///
/// In proxy mode there is no TLS session at this hop, so `spki_sha256` is empty and the document is
/// a weaker pin: it proves the device, not the certificate the browser saw.
pub(crate) fn canonical_message(
    device_id: &str,
    mode: &str,
    spki_sha256: Option<&str>,
    host: &str,
    nonce: &str,
    issued_at_ms: u64,
) -> String {
    [
        SCHEMA,
        device_id,
        mode,
        spki_sha256.unwrap_or(""),
        host,
        nonce,
        &issued_at_ms.to_string(),
    ]
    .join("\n")
}

/// `GET /entry/identity?nonce=<32..128 lowercase hex>`: the device's signed document.
pub(crate) async fn identity_document(
    State(state): State<DoorState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    let nonce = match nonce(query.as_deref()) {
        Ok(nonce) => nonce,
        Err(NonceError::Missing) => {
            return super::door::entry_error(StatusCode::BAD_REQUEST, "nonce_required", None)
        }
        Err(NonceError::Invalid) => {
            return super::door::entry_error(StatusCode::BAD_REQUEST, "nonce_invalid", None)
        }
    };
    let Some(host) = headers::request_host(&headers) else {
        return super::door::entry_error(StatusCode::MISDIRECTED_REQUEST, "host_not_allowed", None);
    };
    // Direct when this connection is the browser's TLS leg; proxy when a configured terminator
    // forwarded it, which is the weaker guarantee the page must be told about.
    let mode = if state.trusted_proxy == Some(peer.ip()) {
        "proxy"
    } else {
        "direct"
    };
    let spki = (mode == "direct").then(|| hex_encode(&state.spki_sha256));
    let device_id = state.identity.public_hex();
    let issued_at_ms = crate::http::now_ms().max(0) as u64;
    let canonical = canonical_message(
        &device_id,
        mode,
        spki.as_deref(),
        &host,
        &nonce,
        issued_at_ms,
    );
    let signature = hex_encode(&state.identity.sign(canonical.as_bytes()));
    axum::Json(json!({
        "schema": SCHEMA,
        "device_id": device_id,
        "tls": { "mode": mode, "spki_sha256": spki },
        "host": host,
        "nonce": nonce,
        "issued_at_ms": issued_at_ms,
        "signature": signature,
    }))
    .into_response()
}
