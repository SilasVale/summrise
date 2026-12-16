//! The proxy path: the origin gate in front of writes.
//!
//! Split from `http.rs` as the proxy cluster; S5 P3 retired `proxy_reply` with the console's MCP
//! doors, so what remains is the CSRF-1 gate (`origin_gate`). The router in `http.rs` still owns
//! every path registration and the middleware wiring.

use super::*;

/// CSRF-1: refuse a state-changing request whose ambient credential (the session cookie) arrives
/// without an `Origin` the console expects.
///
/// The full predicate is [`csrf_origin_ok`]; this middleware only reads the
/// entry-principal extension, asks the predicate, and turns a refusal into
/// the console's standard 403 shape plus a denial-log row. It writes no CORS
/// header: a cross-origin page learns nothing but the refusal. Safe methods
/// never reach the predicate's origin half, so safe readers keep today's
/// answers.
pub(super) async fn origin_gate(
    State(app): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let has_entry_principal = request
        .extensions()
        .get::<crate::entry::EntryPrincipal>()
        .is_some();
    if csrf_origin_ok(
        request.method(),
        request.headers(),
        has_entry_principal,
        app.allowed_origins.as_deref(),
    ) {
        return next.run(request).await;
    }
    let mut response = app
        .refuse(None, ApiError::forbidden("csrf_origin_refused"))
        .await
        .into_response();
    // The gate sits outside the `no_store` layer, so say it here: a refusal is
    // never cacheable, like every other answer this console gives.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
