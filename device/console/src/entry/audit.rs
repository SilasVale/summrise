//! The stream arm's wire helpers: base64, the header strip rule and the `entry_route` audit row.
//!
//! These lived in `entry/http_dispatch.rs` until C3b/C4 of C5b M3b deleted the unary http relay.
//! The stream half still carries bodies as base64 frames, filters the headers it forwards and
//! writes the one audit row per opened or refused stream, so its three helpers stay here.

use crate::http::AppState;

/// Whether one inner request header may be forwarded (ruling Q4). The stripped names are the
/// ones that could let the entry device present a *different* identity than the verified
/// assertion: Access outranks the entry identity, so a forwarded `authorization` or `cookie`
/// would let the device's claim become the highest-priority identity on the request.
/// `accept-encoding` is stripped for a second reason, accounted at the match below: it is the
/// one deliberate addition to Q4's literal list, and Q2's closed reply allowlist is why.
pub(super) fn http_header_forwarded(name: &str) -> bool {
    // The Access assertion header rides with `authorization`: it outranks the entry
    // identity in `identity_from`, so forwarding it would let the device's claim become
    // the highest-priority (owner) identity instead of the verified assertion's.
    // `accept-encoding`: the entry dispatch runs this same router, whose outermost
    // CompressionLayer takes the forwarded offer up on a JSON answer over its size
    // floor - and the reply allowlist (ruling Q2) has no `content-encoding` to name
    // that coding, so the entry device would receive compressed bytes labelled as
    // identity. Stripping the offer keeps both rulings true at once: the inner answer
    // stays identity and its absent coding header stays honest. Direct requests never
    // pass through here, so their CompressionLayer offers are untouched.
    name != crate::access::ACCESS_HEADER
        && !matches!(
            name,
            "authorization" | "cookie" | "host" | "content-length" | "accept-encoding"
        )
        && !name.starts_with("x-forwarded-")
}

/// Standard padded base64: the alphabet `entry.request.v1`'s `body_b64` decoding accepts,
/// so the reply encodes in the same dialect it decodes.
pub(super) fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let triple = ((chunk[0] as u32) << 16) | ((second as u32) << 8) | third as u32;
        out.push(ALPHABET[(triple >> 18) as usize & 63] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(triple >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[triple as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// The one `entry_route` audit row a stream open or pre-open refusal writes (ruling Q3): the
/// claiming entry device, the shared request id as `trace`, the router status when answered or
/// the closed refusal code as `detail` when refused, and the verified principal's hex as `actor`
/// when the assertion verified.
pub(super) async fn audit_http_dispatch(
    app: &AppState,
    entry_device: &str,
    request_id: &str,
    status: u16,
    detail: Option<&str>,
    actor: Option<&str>,
) {
    app.audit
        .append(&crate::audit::Entry {
            ts_ms: (app.now)(),
            kind: "entry_route",
            device_id: Some(entry_device),
            status,
            detail,
            tool: None,
            token_id: None,
            caller: None,
            txn: None,
            machine_seq: None,
            trace: Some(request_id),
            actor,
        })
        .await;
}
