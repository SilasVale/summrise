//! Forwarded-request metadata and the CSRF-1 gate: the edge's `x-forwarded-proto`
//! signal, the origin the console expects, the predicate that decides whether a
//! write must present one, and the session cookie whose `Secure` attribute
//! depends on both.
//!
//! Split from `http.rs` as the forwarding/origin cluster: the contiguous block
//! from `forwarded_https` to `clear_session_cookie`. The router in `http.rs`
//! still owns every path registration; this module owns only the request-shape
//! decisions. It reaches into the parent read-only for the session cookie's
//! name, the trusted-proxy identity header and the two env var names.

mod cookie;
pub(super) use self::cookie::{
    clear_session_cookie, parse_secure_cookie, secure_cookie, session_cookie, SecureCookieMode,
};
mod csrf;
pub(super) use self::csrf::{csrf_origin_ok, login_link_cross_site, sign_in_origin_refused};
mod origin;
pub(super) use self::origin::parse_allowed_origins;

// The tests reach the ops router through `super::super`, which is this module now that they live
// in a subdirectory.
#[cfg(test)]
use crate::http::ops_http_tests;

#[cfg(test)]
mod tests;
