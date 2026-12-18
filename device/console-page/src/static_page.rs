//! The static page role: the built page, its brand assets and the public page routes.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;

use crate::compression;
use crate::stamp;

/// The static assets behind the page's own paths.
mod assets {
    /// The brand mark at 128 px: the browser tab's icon and the device panel's face in a task
    /// switcher. The React build already points at `/assets/icon.png`, so this route is the page's.
    pub(super) const ICON: &[u8] = include_bytes!("../assets/icon.png");
    /// The same mark at the two sizes a browser tab actually asks for. A 128 px file scaled down
    /// to 16 px loses the ridges; these are rasterized at their own size.
    pub(super) const ICON_16: &[u8] = include_bytes!("../assets/icon-16.png");
    pub(super) const ICON_32: &[u8] = include_bytes!("../assets/icon-32.png");
}

/// The embedded static page role: the built page and its brand mark, and nothing else.
///
/// The page and the assets are compiled in, so the device entry serves exactly these bytes at the
/// hub's public origin and at local entries. This crate holds no directory, no manifest, no trust
/// anchor and no state; [`crate::tests::the_page_holds_nothing_secret`] is the executable form of
/// that boundary.
pub struct StaticPage {
    /// The built page, stamped with this build's version before the first request.
    page: &'static str,
    /// The brand mark, served at `/favicon.ico` and `/assets/icon.png`.
    icon: &'static [u8],
    /// The page's compressed variants, one cached content per coding.
    variants: compression::Variants,
}

impl StaticPage {
    /// Build the static page role.
    ///
    /// `version` is stamped before the first request; a later call is a no-op, so the first
    /// loaded page owns the claim.
    pub fn new(version: &str) -> StaticPage {
        stamp::stamp_version(version);
        StaticPage {
            page: stamp::stamped_page(),
            icon: assets::ICON,
            variants: compression::Variants::default(),
        }
    }

    /// The page bytes every request is answered with: the embedded build, stamped once with the
    /// process's version.
    pub fn page_html(&self) -> &'static str {
        self.page
    }

    /// The brand mark served at `/favicon.ico` and `/assets/icon.png`.
    pub fn icon(&self) -> &'static [u8] {
        self.icon
    }

    /// A smaller face of the brand mark: the embedded 16 or 32 px PNG, or `None` for another size.
    pub fn icon_at(&self, size: u16) -> Option<&'static [u8]> {
        match size {
            16 => Some(assets::ICON_16),
            32 => Some(assets::ICON_32),
            _ => None,
        }
    }
}

/// The static page's routes and nothing else: the public paths the page owns.
///
/// The device entry mounts this router for the page. It carries no `/events` (the entry's own
/// gated stream) and no `/next` (the entry's login-code route), and it reads no directory: the
/// page is the embedded build.
pub fn static_router(page: Arc<StaticPage>) -> Router {
    let mut router = Router::new();
    for (path, route) in static_route_table() {
        router = router.route(path, route);
    }
    router.with_state(page)
}

/// The static page's route table, in registration order: the one place the paths and their
/// handlers are named together, so the router built from it and [`route_paths`] cannot drift
/// apart.
pub(super) fn static_route_table(
) -> Vec<(&'static str, axum::routing::MethodRouter<Arc<StaticPage>>)> {
    vec![
        ("/", get(root)),
        // The conventional favicon path: a browser asks for it on every page, and a 404 there is a
        // console error in every page that does not declare an icon. It is the same PNG.
        ("/favicon.ico", get(favicon)),
        ("/assets/icon.png", get(icon)),
        // The tab-sized faces the page declares beside the 128 px one.
        ("/assets/icon-16.png", get(icon_16)),
        ("/assets/icon-32.png", get(icon_32)),
        ("/app", get(react_page)),
    ]
}

/// Every path this crate registers, in registration order: the static page and its assets.
///
/// The entry owns `/events` and `/next`, so neither is a page-role path. This is the list an
/// entry-side contract can compare against the static router.
pub fn route_paths() -> Vec<&'static str> {
    static_route_table()
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

/// `GET /`: the React workspace. A `code` query still goes to `/next`, because `--login-link`
/// puts a one-time code there and the React page does not redeem it; dropping the query would
/// turn a working link into a page with no explanation. Every other query stays on the React
/// page: a cache-bust or a shared link must not become a redirect.
async fn root(State(page): State<Arc<StaticPage>>, uri: Uri, headers: HeaderMap) -> Response {
    let login_code = uri.query().is_some_and(|query| {
        query
            .split('&')
            .any(|part| part == "code" || part.starts_with("code="))
    });
    if login_code {
        Redirect::to(&format!("/next?{}", uri.query().unwrap_or_default())).into_response()
    } else {
        page_response(&page, &headers)
    }
}

/// `GET /app`: the React page, one embedded file. It carries no data of its own; the page
/// authenticates with the entry's own session and calls the JSON routes that already exist.
async fn react_page(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    page_response(&page, &headers)
}

/// The page as a compressed answer, negotiated against the client's `Accept-Encoding`.
///
/// The HTML response itself carries the page's anti-framing and no-store policy, so every door
/// that mounts the static router — the local entry, which has no entry `door` header layer, and
/// the retained operator entry — sends it. The CSP is deliberately only `frame-ancestors 'none'`:
/// the page is one embedded file with inline scripts/wasm and an EventSource, and a restrictive
/// `default-src`/`script-src` policy would be a page change, not an O8 header fix.
fn page_response(page: &StaticPage, headers: &HeaderMap) -> Response {
    let mut response = compression::respond(
        &page.variants,
        "text/html; charset=utf-8",
        page.page_html().as_bytes(),
        headers,
    );
    let response_headers = response.headers_mut();
    response_headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    response_headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static("frame-ancestors 'none'"),
    );
    response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `GET /favicon.ico`: the brand mark, as PNG, at the path a browser asks for on its own.
async fn favicon(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    compression::respond(&page.variants, "image/png", page.icon(), &headers)
}

/// A brand-mark PNG with the day-long cache the page's own assets carry.
fn cached_icon(page: &StaticPage, headers: &HeaderMap, bytes: &[u8]) -> Response {
    let mut response = compression::respond(&page.variants, "image/png", bytes, headers);
    // The page's own asset URL is immutable for a day; the entry's global no-store layer still
    // wins over this where it is mounted.
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=86400"),
    );
    response
}

/// `GET /assets/icon.png`: the brand mark the built page points at.
async fn icon(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    cached_icon(&page, &headers, page.icon())
}

/// `GET /assets/icon-16.png`: the mark at the size a browser tab's smallest slot asks for.
async fn icon_16(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    cached_icon(
        &page,
        &headers,
        page.icon_at(16).expect("the 16 px face is embedded"),
    )
}

/// `GET /assets/icon-32.png`: the mark at the size a tab or a task switcher asks for next.
async fn icon_32(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    cached_icon(
        &page,
        &headers,
        page.icon_at(32).expect("the 32 px face is embedded"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    /// One request through the static router, as a device-hosted door mounts it.
    async fn static_request(
        page: Arc<StaticPage>,
        path: &str,
        headers: &[(&str, &str)],
    ) -> Response {
        let mut request = Request::builder().uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        static_router(page)
            .oneshot(request.body(Body::empty()).expect("a request"))
            .await
            .expect("the static router answers")
    }

    /// **THE STATIC ROUTER IS THE PUBLIC PAGE AND NOTHING ELSE.** A device door mounts exactly
    /// these six paths; the live stream and the login-code route stay with the entry and are not
    /// page-role paths. Each path is pinned by what it serves as well as by its status, in the same
    /// registration order `route_paths` publishes, so the serving pin and the registration pin
    /// cannot drift.
    #[tokio::test]
    async fn static_router_serves_only_the_public_page_paths() {
        let page = Arc::new(StaticPage::new(""));
        let html_body = page.page_html().as_bytes().to_vec();
        for (path, content_type, expected_body) in [
            ("/", "text/html; charset=utf-8", html_body.clone()),
            ("/favicon.ico", "image/png", assets::ICON.to_vec()),
            ("/assets/icon.png", "image/png", assets::ICON.to_vec()),
            ("/assets/icon-16.png", "image/png", assets::ICON_16.to_vec()),
            ("/assets/icon-32.png", "image/png", assets::ICON_32.to_vec()),
            ("/app", "text/html; charset=utf-8", html_body),
        ] {
            let response = static_request(Arc::clone(&page), path, &[]).await;
            assert_eq!(response.status(), StatusCode::OK, "{path} is the page's");
            assert_eq!(
                response.headers().get(header::CONTENT_TYPE).unwrap(),
                content_type,
                "{path} serves its own content type"
            );
            assert_eq!(
                body_bytes(response).await,
                expected_body,
                "{path} serves its own bytes"
            );
        }
        for path in ["/events", "/next"] {
            let response = static_request(Arc::clone(&page), path, &[]).await;
            assert_eq!(
                response.status(),
                StatusCode::NOT_FOUND,
                "{path}: the entry owns it, not the static page role"
            );
        }
    }

    /// **O8: THE PAGE HTML IS NEVER FRAMED AND NEVER STORED.**
    ///
    /// `GET /` and `GET /app` carry `X-Frame-Options: DENY`, the `frame-ancestors 'none'` CSP and
    /// `Cache-Control: no-store` on the response itself, so the local entry (which mounts no entry
    /// `door` header layer) sends them too. The CSP is frame-ancestors only: the embedded page's
    /// inline scripts/wasm and EventSource have no `default-src`/`script-src` policy to satisfy.
    #[tokio::test]
    async fn the_page_html_refuses_framing_and_is_never_stored() {
        let page = Arc::new(StaticPage::new(""));

        for path in ["/", "/app"] {
            let response = static_request(Arc::clone(&page), path, &[]).await;
            assert_eq!(response.status(), StatusCode::OK, "{path}");
            assert_eq!(
                response.headers().get(header::CONTENT_TYPE).unwrap(),
                "text/html; charset=utf-8",
                "{path} is still the embedded HTML page"
            );
            assert_page_policy(&response, path);
        }

        // Compression chooses the transfer coding; the page policy stays on the answer.
        let compressed =
            static_request(Arc::clone(&page), "/", &[("accept-encoding", "gzip")]).await;
        assert_eq!(
            compressed.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
        assert_page_policy(&compressed, "/ gzip");

        // A revalidating 304 is still a page answer: it must not become frameable or storable.
        let etag = compressed.headers().get(header::ETAG).unwrap().clone();
        let not_modified = static_request(
            Arc::clone(&page),
            "/",
            &[("if-none-match", etag.to_str().unwrap())],
        )
        .await;
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
        assert_page_policy(&not_modified, "/ 304");

        // The brand assets are not the page: they keep their own day-long cache and gain no page
        // anti-framing policy.
        for asset in [
            "/favicon.ico",
            "/assets/icon.png",
            "/assets/icon-16.png",
            "/assets/icon-32.png",
        ] {
            let response = static_request(Arc::clone(&page), asset, &[]).await;
            assert_eq!(response.status(), StatusCode::OK, "{asset}");
            assert!(
                response.headers().get("x-frame-options").is_none(),
                "{asset} is an image, not a framed page: {:?}",
                response.headers()
            );
            assert!(
                response.headers().get("content-security-policy").is_none(),
                "{asset} carries no HTML CSP: {:?}",
                response.headers()
            );
            if asset.starts_with("/assets/icon") {
                assert_eq!(
                    response
                        .headers()
                        .get(header::CACHE_CONTROL)
                        .and_then(|value| value.to_str().ok()),
                    Some("public, max-age=86400"),
                    "{asset} keeps its own asset cache policy"
                );
            }
        }
    }

    /// The three O8 headers, asserted together so a test cannot pass with only one of them.
    fn assert_page_policy(response: &Response, label: &str) {
        assert_eq!(
            response
                .headers()
                .get("x-frame-options")
                .and_then(|value| value.to_str().ok()),
            Some("DENY"),
            "{label}: the page refuses framing"
        );
        assert_eq!(
            response
                .headers()
                .get("content-security-policy")
                .and_then(|value| value.to_str().ok()),
            Some("frame-ancestors 'none'"),
            "{label}: the page refuses framing through CSP frame-ancestors only"
        );
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok()),
            Some("no-store"),
            "{label}: the page is never stored"
        );
    }

    /// The body of a response, read to the end.
    async fn body_bytes(response: Response) -> Vec<u8> {
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the body is readable")
            .to_vec()
    }

    fn gunzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(bytes)
            .read_to_end(&mut out)
            .expect("valid gzip");
        out
    }

    fn unbrotli(bytes: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut out = Vec::new();
        brotli::Decompressor::new(bytes, 4096)
            .read_to_end(&mut out)
            .expect("valid brotli");
        out
    }

    fn vary_is_accept_encoding(response: &Response) {
        assert_eq!(
            response
                .headers()
                .get(header::VARY)
                .expect("a Vary header")
                .to_str()
                .unwrap()
                .to_ascii_lowercase(),
            "accept-encoding",
            "a negotiated answer must vary on the one header it read"
        );
    }

    /// **THE MEGABYTE IS THE DEFECT.** The page is one embedded 1.28 MB file and the entry
    /// answers it uncompressed; a browser that offers gzip gets the bytes it can read.
    #[tokio::test]
    async fn the_page_is_gzipped_when_the_client_offers_gzip() {
        let page = Arc::new(StaticPage::new(""));
        let html = page.page_html();

        let response = static_request(page, "/", &[("accept-encoding", "gzip")]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip"
        );
        vary_is_accept_encoding(&response);
        let body = body_bytes(response).await;
        assert_eq!(
            gunzip(&body),
            html.as_bytes(),
            "the gzipped page decompresses byte-identically"
        );
        assert!(
            body.len() < html.len(),
            "gzip must be smaller: {} < {}",
            body.len(),
            html.len()
        );
    }

    /// Brotli is offered as well, and a client that offers both gets the better one.
    #[tokio::test]
    async fn the_page_is_brotli_when_the_client_offers_both() {
        let page = Arc::new(StaticPage::new(""));
        let html = page.page_html();

        let response =
            static_request(page, "/app", &[("accept-encoding", "gzip, deflate, br")]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_ENCODING).unwrap(),
            "br"
        );
        vary_is_accept_encoding(&response);
        let body = body_bytes(response).await;
        assert_eq!(unbrotli(&body), html.as_bytes());
        assert!(body.len() < html.len());
    }

    /// The quality values decide, not the order the codings are listed in.
    #[tokio::test]
    async fn a_quality_value_picks_the_coding_and_zero_refuses_it() {
        let page = Arc::new(StaticPage::new(""));
        let html = page.page_html();

        let response = static_request(
            Arc::clone(&page),
            "/",
            &[("accept-encoding", "gzip;q=0.5, br;q=0.9")],
        )
        .await;
        assert_eq!(
            response.headers().get(header::CONTENT_ENCODING).unwrap(),
            "br"
        );

        let response = static_request(page, "/", &[("accept-encoding", "gzip;q=0, br;q=0")]).await;
        assert!(
            response.headers().get(header::CONTENT_ENCODING).is_none(),
            "a refused coding is not served"
        );
        assert_eq!(body_bytes(response).await, html.as_bytes());
    }

    /// A client that offers nothing gets exactly today's bytes, and still learns the answer varies.
    #[tokio::test]
    async fn the_page_is_unchanged_when_no_encoding_is_offered() {
        let page = Arc::new(StaticPage::new(""));
        let html = page.page_html();

        let response = static_request(page, "/", &[]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(header::CONTENT_ENCODING).is_none());
        vary_is_accept_encoding(&response);
        assert_eq!(body_bytes(response).await, html.as_bytes());
    }

    /// **THE VALIDATOR IS THE CONTENT, NOT THE ENCODING.** One strong ETag over the uncompressed
    /// page revalidates to a 304 with no body, whichever coding the request asks for.
    #[tokio::test]
    async fn the_etag_is_a_strong_hash_of_the_page_and_revalidates_to_304() {
        let page = Arc::new(StaticPage::new(""));
        let first = static_request(Arc::clone(&page), "/", &[("accept-encoding", "gzip")]).await;
        let etag = first
            .headers()
            .get(header::ETAG)
            .expect("a validator")
            .clone();
        assert!(
            etag.to_str().unwrap().starts_with('"'),
            "a strong validator is quoted: {etag:?}"
        );
        assert!(
            !etag.to_str().unwrap().starts_with("W/"),
            "the validator is strong: {etag:?}"
        );

        let again = static_request(
            Arc::clone(&page),
            "/",
            &[
                ("accept-encoding", "gzip"),
                ("if-none-match", etag.to_str().unwrap()),
            ],
        )
        .await;
        assert_eq!(again.status(), StatusCode::NOT_MODIFIED);
        assert_eq!(again.headers().get(header::ETAG), Some(&etag));
        vary_is_accept_encoding(&again);
        assert!(body_bytes(again).await.is_empty(), "a 304 carries no body");

        // The same validator, offered a different coding, is still the same representation.
        let identity =
            static_request(page, "/", &[("if-none-match", etag.to_str().unwrap())]).await;
        assert_eq!(identity.status(), StatusCode::NOT_MODIFIED);
    }

    /// The icon gets the same validator. A 3 kB PNG that does not compress smaller is served as
    /// it is: an encoding that grows the bytes is never a saving.
    #[tokio::test]
    async fn the_icon_is_validated_and_never_encoded_larger() {
        let page = Arc::new(StaticPage::new(""));
        let response =
            static_request(page, "/assets/icon.png", &[("accept-encoding", "gzip")]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
        assert!(response.headers().get(header::ETAG).is_some());
        vary_is_accept_encoding(&response);
        let encoded = response.headers().get(header::CONTENT_ENCODING).is_some();
        let body = body_bytes(response).await;
        if encoded {
            assert_eq!(gunzip(&body), assets::ICON);
            assert!(body.len() < assets::ICON.len(), "never larger encoded");
        } else {
            assert_eq!(body, assets::ICON);
        }
    }

    /// A `?code` query on `/` is forwarded to the entry's `/next` with the query intact; a
    /// cache-bust or any other query stays on the page.
    #[tokio::test]
    async fn root_sends_only_login_codes_to_the_next_route() {
        let static_page = Arc::new(StaticPage::new(""));

        let answer = root(
            State(static_page.clone()),
            Uri::from_static("/"),
            HeaderMap::new(),
        )
        .await;
        assert_eq!(answer.status(), StatusCode::OK);

        // A cache-bust or any other query is still the React page.
        let cache_bust = root(
            State(static_page.clone()),
            Uri::from_static("/?v=236"),
            HeaderMap::new(),
        )
        .await;
        assert_eq!(cache_bust.status(), StatusCode::OK);

        let code = root(
            State(static_page),
            Uri::from_static("/?code=abc&next=%2F"),
            HeaderMap::new(),
        )
        .await;
        assert_eq!(code.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            code.headers().get("location").unwrap(),
            "/next?code=abc&next=%2F"
        );
    }
}
