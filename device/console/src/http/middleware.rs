//! The console's request layers and fallback: the no-store header and the not-found answer.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the layer
//! and fallback registration; this module owns the middleware bodies.

use super::*;

/// Every answer this console gives is for one request, and a cache that disagrees is how a browser
/// keeps running yesterday's page — or yesterday's `{"authenticated":false}` — after a deploy or a
/// login. One layer says so instead of a list of routes that has to stay complete as routes are added.
///
pub(super) async fn no_store(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    // The credential-entry surface must not be frameable: a clickjacked token box is the one way a
    // page this small can leak the operator secret.
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        axum::http::HeaderValue::from_static("DENY"),
    );
    // **THE BROWSER MITIGATES NOTHING IT WAS NOT TOLD.** `X-Frame-Options` was the only one of these
    // the console sent (measured 2026-10-29: `x-frame-options`, `cache-control`, `content-type`).
    // A browser that sniffs is a browser that can run what the console meant as a download; a
    // console page can carry a device id in its path, and a referrer leaks it to whatever the page
    // links to. The CSP line constrains nothing the console does — no frames, no plugins, no base
    // rewrite — so the inline terminal bootstrap keeps working.
    response.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    response.headers_mut().insert(
        header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("no-referrer"),
    );
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        axum::http::HeaderValue::from_static(
            "frame-ancestors 'none'; object-src 'none'; base-uri 'self'",
        ),
    );
    response
}

/// Any path the router does not own: a plain, empty 404.
///
/// The console no longer serves the page (C5c-3): the device entry is the page's origin, so there
/// is no page to redirect a typed path into either. `/`, `/app`, `/next`, `/events`, the brand
/// assets, the entry door's `/entry/*` namespace and every unknown API or page-shaped path get the
/// same honest answer — 404, no body, no `Location`, no cookie. The page's boot read still needs
/// the 404 (not a redirect, not HTML) on `/entry/identity`, which it reads as `not-entry-origin`.
pub(super) async fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

#[cfg(test)]
mod tests {
    use axum::http::{header, StatusCode};

    use super::not_found;

    /// **NO PAGE, NO FALLBACK.** Every unknown path is the same closed 404: a typo or an old
    /// page-shaped bookmark never redirects into a page that no longer exists.
    #[tokio::test]
    async fn an_unknown_path_is_a_plain_404_with_no_page_fallback() {
        let answer = not_found().await;
        assert_eq!(answer.status(), StatusCode::NOT_FOUND);
        assert!(
            answer.headers().get(header::LOCATION).is_none(),
            "a 404 names no destination"
        );
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("the body is readable");
        assert!(body.is_empty(), "the closed answer has no body");
    }
}
