//! The signed identity document: what binds this entry's origin to the device's mesh identity.
//!
//! The hub entry speaks loopback HTTP behind the deployment's TLS reverse proxy, so the entry
//! itself has no TLS certificate to attest: the document is proxy mode only (`spki_sha256` is
//! null) and proves the signed `device_id` the page pins. A CA compromise of the reverse proxy
//! can MITM the TLS leg but cannot forge the document's signature; a first visit is still
//! trust-on-first-use, which is why the nonce is caller-chosen.

use axum::extract::{RawQuery, State};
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
/// Entries speak loopback HTTP behind the deployment's reverse proxy, so there is no TLS session
/// at this hop: `mode` is always `"proxy"`, `spki_sha256` is empty, and the document proves the
/// device, not the certificate the browser saw.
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
    // The entry is always behind the deployment's TLS reverse proxy: there is no direct TLS leg
    // to attest, so the document is proxy mode and carries no key pin.
    let mode = "proxy";
    let spki: Option<String> = None;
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
