//! The browser entry's request facts: what one call carries and what is believed about it.
//!
//! A child of [`super`]: `browser.rs` keeps the door, the call handler and the router leg. A
//! malformed credential, a call without an id or a service name, and a route that is not a fact
//! are all refused here, with one bare code and never a name or a path.

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use ed25519_dalek::Signature;
use serde_json::{json, Value};

use summrise_protocol::{PrincipalCredential, ServiceName, SubkeyCertificate};

use super::route::BelievedRoute;
use crate::entry::subkey::SubkeyTrust;

use crate::ops_console::PRINCIPAL_CREDENTIAL_HEADER;

/// One refusal answer: a status and a bare code, never a name or a path.
pub(crate) fn refuse(status: StatusCode, code: &'static str) -> Response {
    (status, Json(json!({ "error": code }))).into_response()
}

/// Read the one portable credential a request carries.
///
/// Only the principal header is an authority here. A cookie or an edge JWT is *not* read at all:
/// the entry has no console session to check one against, so presenting one is the same refusal
/// as presenting nothing.
pub(crate) fn principal(
    headers: &HeaderMap,
) -> Result<(PrincipalCredential, Option<SubkeyCertificate>), (&'static str, StatusCode)> {
    let mut values = headers.get_all(PRINCIPAL_CREDENTIAL_HEADER).iter();
    let Some(value) = values.next() else {
        return Err(("unauthorized", StatusCode::UNAUTHORIZED));
    };
    if values.next().is_some() {
        return Err(("malformed", StatusCode::BAD_REQUEST));
    }
    let text = value
        .to_str()
        .map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?;
    if text.len() > summrise_protocol::MAX_CREDENTIAL_BYTES {
        return Err(("malformed", StatusCode::BAD_REQUEST));
    }
    let body: Value =
        serde_json::from_str(text).map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?;
    // The epoch subkey certificate rides as an optional sibling member of the credential
    // document: `PrincipalCredential::from_value` reads only its own members and ignores it, so
    // the credential wire is unchanged and an old client simply sends none (the root path).
    let certificate = match body.get("subkey") {
        None => None,
        Some(value) => Some(
            SubkeyCertificate::from_value(value)
                .map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?,
        ),
    };
    let credential = PrincipalCredential::from_value(&body)
        .map_err(|_| ("malformed", StatusCode::BAD_REQUEST))?;
    Ok((credential, certificate))
}

/// The call id shared by the entry's ingress row and the target's answer: the JSON-RPC id.
///
/// A request without one is refused: the entry cannot write a row a reader could join to the
/// target's record.
pub(crate) fn call_id(mcp: &Value) -> Option<String> {
    match mcp.get("id")? {
        Value::Number(number) => Some(number.to_string()),
        Value::String(name) => Some(name.clone()),
        _ => None,
    }
}

/// The service a call names: the tool name, under the one `ServiceName` rule.
pub(crate) fn requested_service(mcp: &Value) -> Option<ServiceName> {
    let name = mcp
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())?;
    ServiceName::parse(name).ok()
}

/// Check the route as a fact before anything in it is used.
///
/// The entry must know the target before it can verify a proof bound to it, so it reads the same
/// signed value the dialer will read again. These are two readings of one fact, never two
/// decisions: no authorization is made here, and the target still runs the one pass.
pub(crate) fn check_route(
    route: &BelievedRoute,
    subkey: &SubkeyTrust,
    own_peer: &str,
    now_ms: u64,
) -> Result<(), &'static str> {
    let grant = &route.grant;
    if !grant.understood() {
        return Err("bad_route");
    }
    let signature = hex_decode(&grant.signature).ok_or("bad_route")?;
    let signature = Signature::from_slice(&signature).map_err(|_| "bad_route")?;
    let message = grant.canonical_message();
    // One derivation, never either-or: no certificate is the root path, exactly as before; a
    // present certificate selects its chained key only (checked by the route source before the
    // route was believed, and re-derived here against the same trust) - a root signature
    // carrying a stray certificate is refused, never fallen back to the root.
    let key = subkey
        .assertion_key(
            route.certificate.as_ref(),
            grant.route_grant.grant_epoch,
            now_ms,
        )
        .map_err(|_| "bad_route")?;
    key.verify_strict(message.as_bytes(), &signature)
        .map_err(|_| "bad_route")?;
    let body = &grant.route_grant;
    if body.caller != own_peer || body.target == own_peer {
        return Err("bad_route");
    }
    if now_ms >= body.expires_at_ms {
        return Err("expired");
    }
    Ok(())
}

/// Decode one lowercase hex string into exactly the bytes its length names.
fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).ok())
        .collect()
}
