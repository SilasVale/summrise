//! The static page role: the built page, its assets and the public page routes.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;

use crate::compression;
use crate::manifest;
use crate::stamp;
/// The static assets behind the page's own paths.
mod assets {
    /// The brand mark at 128 px: the browser tab's icon and the console's face in a task switcher.
    /// The React build already points at `/assets/icon.png`, so this route is the page's, not the
    /// deleted surface's.
    pub(super) const ICON: &[u8] = include_bytes!("../../console/assets/icon.png");
    /// The same mark at the two sizes a browser tab actually asks for. A 128 px file scaled down
    /// to 16 px loses the ridges; these are rasterized at their own size.
    pub(super) const ICON_16: &[u8] = include_bytes!("../../console/assets/icon-16.png");
    pub(super) const ICON_32: &[u8] = include_bytes!("../../console/assets/icon-32.png");
}
/// The page role's static half: the built page, its icon and an optional operator directory.
///
/// It holds no [`PageSource`] and no secret at all: a device door can serve exactly these bytes
/// without owning the console's state. [`tests::the_page_holds_nothing_secret`] is the executable
/// form of that rule for the whole role.
pub struct StaticPage {
    /// The built page, stamped with this build's version before the first request.
    page: &'static str,
    /// The brand mark, served at `/favicon.ico` and `/assets/icon.png`.
    icon: &'static [u8],
    /// An operator-supplied directory to read the page from at request time. `None` serves the
    /// embedded build above, so a bare binary behaves exactly as before.
    page_dir: Option<PathBuf>,
    /// The manifest trust for `page_dir` (C2/B5). When set, the directory is
    /// served only after [`manifest::verify_page_dir`] passes — a failed
    /// verification is an error, never the embedded page. `None` is the
    /// pre-C2 directory behaviour and exists only for the console binary's
    /// own page-host path, which retires with that binary (design C5); the
    /// device entry always configures trust when it configures a directory.
    page_trust: Option<manifest::PageTrust>,
    /// The page's compressed variants, one cached content per coding.
    variants: compression::Variants,
}
impl StaticPage {
    /// Build the static page role.
    ///
    /// `version` and `ops_mode` are stamped before the first request; a later call is a no-op, so
    /// the first loaded page owns the claim.
    pub fn new(version: &str, ops_mode: &str) -> StaticPage {
        stamp::stamp_version(version);
        stamp::stamp_ops_mode(ops_mode);
        StaticPage {
            page: stamp::stamped_page(),
            icon: assets::ICON,
            page_dir: None,
            page_trust: None,
            variants: compression::Variants::default(),
        }
    }

    /// Serve the page from `dir` (an `index.html` inside it) instead of the embedded copy.
    ///
    /// A configured but unreadable directory is an error at request time, never a silent fallback
    /// to the embedded page: the operator asked for that page and must learn it is not there.
    pub fn with_page_dir(mut self, dir: Option<PathBuf>) -> StaticPage {
        self.page_dir = dir;
        self
    }

    /// Pin the manifest trust for the directory above (C2/B5): root public
    /// key plus revocation epoch floor. With trust set the directory is
    /// served only after [`manifest::verify_page_dir`] passes for this
    /// request; without it the pre-C2 unverified directory path remains
    /// (the console binary's page-host path, retired at design C5).
    pub fn with_page_trust(mut self, trust: Option<manifest::PageTrust>) -> StaticPage {
        self.page_trust = trust;
        self
    }

    /// Verify the configured directory against the configured trust, if both
    /// are set. `Ok(None)` is the no-directory / no-trust legacy path.
    fn verified_dir(&self) -> std::io::Result<Option<manifest::VerifiedPage>> {
        let (Some(dir), Some(trust)) = (&self.page_dir, &self.page_trust) else {
            return Ok(None);
        };
        manifest::verify_page_dir(dir, trust)
            .map(Some)
            .map_err(Into::into)
    }

    /// The page bytes for this request: the embedded build, or the directory's `index.html`
    /// stamped with the same version and ops mode the embedded page carries.
    /// With trust configured the directory bytes are served only from the
    /// verified file set; a verification failure is an error at request time.
    pub fn page_html(&self) -> std::io::Result<String> {
        let Some(dir) = &self.page_dir else {
            return Ok(self.page.to_owned());
        };
        let index_path = match self.verified_dir()? {
            Some(verified) => verified
                .listed_path(manifest::INDEX_FILE)
                .expect("verified: index is listed")
                .to_path_buf(),
            None => dir.join(manifest::INDEX_FILE),
        };
        let raw = std::fs::read_to_string(index_path)?;
        let version = stamp::PAGE_VERSION.get().map(String::as_str).unwrap_or("");
        let ops_mode = stamp::PAGE_OPS_MODE.get().map(String::as_str).unwrap_or("");
        Ok(stamp::stamp_page(&raw, version, ops_mode))
    }

    /// The brand mark for this request: the embedded PNG, or `icon.png` from the directory.
    /// Under trust, the directory icon is served only when the verified
    /// manifest lists it; a directory verified without an icon keeps the
    /// embedded mark, exactly as a directory predating the icon did.
    pub fn icon(&self) -> std::io::Result<Vec<u8>> {
        let Some(dir) = &self.page_dir else {
            return Ok(self.icon.to_vec());
        };
        if let Some(verified) = self.verified_dir()? {
            return match verified.listed_path("icon.png") {
                Some(path) => std::fs::read(path),
                None => Ok(self.icon.to_vec()),
            };
        }
        std::fs::read(dir.join("icon.png"))
    }

    /// A smaller face of the brand mark: `icon-<size>.png` from the directory when the operator
    /// ships one, else the embedded PNG of exactly that size. A directory that predates these
    /// faces keeps the embedded ones rather than turning the tab icon into a 404.
    pub fn icon_at(&self, size: u16) -> std::io::Result<Vec<u8>> {
        let embedded = match size {
            16 => assets::ICON_16,
            32 => assets::ICON_32,
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the console ships brand-mark faces at 16 and 32 px",
                ))
            }
        };
        let Some(dir) = &self.page_dir else {
            return Ok(embedded.to_vec());
        };
        // Under trust a sized face is served only from the verified set;
        // an unlisted face keeps the embedded one (never an unverified read).
        if let Some(verified) = self.verified_dir()? {
            return match verified.listed_path(&format!("icon-{size}.png")) {
                Some(path) => std::fs::read(path),
                None => Ok(embedded.to_vec()),
            };
        }
        match std::fs::read(dir.join(format!("icon-{size}.png"))) {
            Ok(bytes) => Ok(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(embedded.to_vec()),
            Err(error) => Err(error),
        }
    }

    /// A copy of this page pointing at another directory (the embedding and the stamp are kept;
    /// the compression cache is per-content and starts empty).
    pub(super) fn rebuilt_with_page_dir(&self, dir: Option<PathBuf>) -> StaticPage {
        StaticPage {
            page: self.page,
            icon: self.icon,
            page_dir: dir,
            page_trust: self.page_trust.clone(),
            variants: compression::Variants::default(),
        }
    }

    pub(super) fn rebuilt_with_page_trust(&self, trust: Option<manifest::PageTrust>) -> StaticPage {
        StaticPage {
            page: self.page,
            icon: self.icon,
            page_dir: self.page_dir.clone(),
            page_trust: trust,
            variants: compression::Variants::default(),
        }
    }
}
/// The static page's routes and nothing else: the public paths the page owns.
///
/// This is the router a device-hosted door mounts. It carries no `/events`: the live stream needs
/// a [`PageSource`], which is the console's state, not the page's.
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
        match page.page_html() {
            Ok(html) => compression::respond(
                &page.variants,
                "text/html; charset=utf-8",
                html.as_bytes(),
                &headers,
            ),
            Err(error) => {
                eprintln!("console page unreadable: {error}");
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    "the console page is unreadable",
                )
                    .into_response()
            }
        }
    }
}
/// `GET /app`: the React console page, one embedded file. It carries no data of its own; the page
/// authenticates with the console's own session and calls the JSON routes that already exist.
async fn react_page(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    match page.page_html() {
        Ok(html) => compression::respond(
            &page.variants,
            "text/html; charset=utf-8",
            html.as_bytes(),
            &headers,
        ),
        Err(error) => {
            eprintln!("console page unreadable: {error}");
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "the console page is unreadable",
            )
                .into_response()
        }
    }
}
/// `GET /favicon.ico`: the brand mark, as PNG, at the path a browser asks for on its own.
async fn favicon(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    match page.icon() {
        Ok(bytes) => compression::respond(&page.variants, "image/png", &bytes, &headers),
        Err(error) => {
            eprintln!("console icon unreadable: {error}");
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "the console icon is unreadable",
            )
                .into_response()
        }
    }
}
/// A brand-mark PNG with the day-long cache the page's own assets carry, or the 500 that says the
/// operator's icon is unreadable.
fn cached_icon(
    page: &StaticPage,
    headers: &HeaderMap,
    result: std::io::Result<Vec<u8>>,
) -> Response {
    match result {
        Ok(bytes) => {
            let mut response = compression::respond(&page.variants, "image/png", &bytes, headers);
            // The page's own asset URL is immutable for a day; the console's global no-store
            // layer still wins over this where it is mounted.
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            response
        }
        Err(error) => {
            eprintln!("console icon unreadable: {error}");
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "the console icon is unreadable",
            )
                .into_response()
        }
    }
}
/// `GET /assets/icon.png`: the brand mark the built page points at.
async fn icon(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    cached_icon(&page, &headers, page.icon())
}
/// `GET /assets/icon-16.png`: the mark at the size a browser tab's smallest slot asks for.
async fn icon_16(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    cached_icon(&page, &headers, page.icon_at(16))
}
/// `GET /assets/icon-32.png`: the mark at the size a tab or a task switcher asks for next.
async fn icon_32(State(page): State<Arc<StaticPage>>, headers: HeaderMap) -> Response {
    cached_icon(&page, &headers, page.icon_at(32))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    use crate::tests::{page_request, test_page, TestSource};
    use crate::Page;
    /// One request through the static router, as a device-hosted door mounts it.
    async fn static_request(page: Arc<StaticPage>, path: &str) -> Response {
        static_router(page)
            .oneshot(
                Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the static router answers")
    }
    /// **THE STATIC ROUTER IS THE PUBLIC PAGE AND NOTHING ELSE.** A device door mounts exactly
    /// these six paths; the live stream stays with the console's state and is not one of them.
    /// Each path is pinned by what it serves as well as by its status, in the same registration
    /// order `route_paths` publishes, so the serving pin and the registration pin cannot drift.
    #[tokio::test]
    async fn static_router_serves_only_the_public_page_paths() {
        let page = Arc::new(StaticPage::new("", ""));
        let html_body = page.page_html().expect("the embedded page").into_bytes();
        for (path, content_type, expected_body) in [
            ("/", "text/html; charset=utf-8", html_body.clone()),
            ("/favicon.ico", "image/png", assets::ICON.to_vec()),
            ("/assets/icon.png", "image/png", assets::ICON.to_vec()),
            ("/assets/icon-16.png", "image/png", assets::ICON_16.to_vec()),
            ("/assets/icon-32.png", "image/png", assets::ICON_32.to_vec()),
            ("/app", "text/html; charset=utf-8", html_body),
        ] {
            let response = static_request(Arc::clone(&page), path).await;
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
        let response = static_request(page, "/events").await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "the stream needs a source the static page does not have"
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
    /// **THE MEGABYTE IS THE DEFECT.** The page is one embedded 1.28 MB file and the console
    /// answers it uncompressed; a browser that offers gzip gets the bytes it can read.
    #[tokio::test]
    async fn the_page_is_gzipped_when_the_client_offers_gzip() {
        let page = test_page(TestSource::empty());
        let html = page.page_html().expect("the embedded page");

        let response = page_request(page, "/", &[("accept-encoding", "gzip")]).await;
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
        let page = test_page(TestSource::empty());
        let html = page.page_html().expect("the embedded page");

        let response =
            page_request(page, "/app", &[("accept-encoding", "gzip, deflate, br")]).await;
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
        let page = test_page(TestSource::empty());
        let html = page.page_html().expect("the embedded page");

        let response = page_request(
            page.clone(),
            "/",
            &[("accept-encoding", "gzip;q=0.5, br;q=0.9")],
        )
        .await;
        assert_eq!(
            response.headers().get(header::CONTENT_ENCODING).unwrap(),
            "br"
        );

        let response = page_request(page, "/", &[("accept-encoding", "gzip;q=0, br;q=0")]).await;
        assert!(
            response.headers().get(header::CONTENT_ENCODING).is_none(),
            "a refused coding is not served"
        );
        assert_eq!(body_bytes(response).await, html.as_bytes());
    }
    /// A client that offers nothing gets exactly today's bytes, and still learns the answer varies.
    #[tokio::test]
    async fn the_page_is_unchanged_when_no_encoding_is_offered() {
        let page = test_page(TestSource::empty());
        let html = page.page_html().expect("the embedded page");

        let response = page_request(page, "/", &[]).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(header::CONTENT_ENCODING).is_none());
        vary_is_accept_encoding(&response);
        assert_eq!(body_bytes(response).await, html.as_bytes());
    }
    /// **THE VALIDATOR IS THE CONTENT, NOT THE ENCODING.** One strong ETag over the uncompressed
    /// page revalidates to a 304 with no body, whichever coding the request asks for.
    #[tokio::test]
    async fn the_etag_is_a_strong_hash_of_the_page_and_revalidates_to_304() {
        let page = test_page(TestSource::empty());
        let first = page_request(page.clone(), "/", &[("accept-encoding", "gzip")]).await;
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

        let again = page_request(
            page.clone(),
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
        let identity = page_request(page, "/", &[("if-none-match", etag.to_str().unwrap())]).await;
        assert_eq!(identity.status(), StatusCode::NOT_MODIFIED);
    }
    /// **A DEPLOY MUST NOT BE VALIDATED AS THE OLD PAGE.** The content changes, so the ETag
    /// changes, so an old If-None-Match gets the new page and never a 304.
    #[tokio::test]
    async fn a_redeployed_page_never_revalidates_to_304() {
        let dir = std::env::temp_dir().join(format!("console-page-etag-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // Long enough that gzip is smaller than the page, so the compressed path is the one under test.
        std::fs::write(dir.join("index.html"), "PAGE-ONE ".repeat(512)).expect("write page");
        let page = Arc::new(
            Page::new(Arc::new(TestSource::empty()), "", "").with_page_dir(Some(dir.clone())),
        );
        let first = page_request(page.clone(), "/", &[("accept-encoding", "gzip")]).await;
        let etag = first
            .headers()
            .get(header::ETAG)
            .expect("a validator")
            .clone();

        std::fs::write(dir.join("index.html"), "PAGE-TWO ".repeat(512)).expect("rewrite page");
        let second = page_request(
            page,
            "/",
            &[
                ("accept-encoding", "gzip"),
                ("if-none-match", etag.to_str().unwrap()),
            ],
        )
        .await;
        assert_eq!(second.status(), StatusCode::OK);
        assert_ne!(second.headers().get(header::ETAG), Some(&etag));
        assert_eq!(
            second.headers().get(header::CONTENT_ENCODING).unwrap(),
            "gzip",
            "the new page is served through the same compressed path"
        );
        assert_eq!(
            gunzip(&body_bytes(second).await),
            "PAGE-TWO ".repeat(512).as_bytes(),
            "the body is the new page, not the cached old one"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
    /// The icon gets the same validator. A 3 kB PNG that does not compress smaller is served as
    /// it is: an encoding that grows the bytes is never a saving.
    #[tokio::test]
    async fn the_icon_is_validated_and_never_encoded_larger() {
        let page = test_page(TestSource::empty());
        let response = page_request(page, "/assets/icon.png", &[("accept-encoding", "gzip")]).await;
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
    #[tokio::test]
    async fn root_sends_only_login_codes_to_the_login_link() {
        let page = test_page(TestSource::empty());
        let static_page = page.static_page();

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
    #[test]
    fn a_page_from_a_directory_is_served_from_disk_not_the_embedded_copy() {
        let dir = std::env::temp_dir().join(format!("console-page-disk-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let document = concat!(
            "<meta name=\"console-version\" content=\"__CONSOLE_VERSION__\">",
            "<meta name=\"ops-stream\" content=\"__OPS_STREAM__\">FROM-DISK",
            "<script>const v = content === \"__CONSOLE_VERSION__\";",
            "const o = content === \"__OPS_STREAM__\";</script>",
        );
        std::fs::write(dir.join("index.html"), document).expect("write page");
        let page =
            Page::new(Arc::new(TestSource::empty()), "", "").with_page_dir(Some(dir.clone()));
        let html = page.page_html().expect("a readable page");
        assert!(html.contains("FROM-DISK"), "the directory's page wins");
        // Independent of `stamp_page`: the served disk page carries a stamp, not the placeholder,
        // in both meta tags. This is the invariant the equality with `stamp_page` could not fail:
        // a disk page served unstamped would still equal a no-op stamp only by both being broken.
        for (name, placeholder) in [
            ("console-version", "__CONSOLE_VERSION__"),
            ("ops-stream", "__OPS_STREAM__"),
        ] {
            assert!(
                !html.contains(&format!("<meta name=\"{name}\" content=\"{placeholder}\">")),
                "the disk page's {name} meta is stamped, not left as the placeholder: {html}"
            );
        }
        // The test binary configures no version and no ops mode, so the stamp is the empty claim:
        // the page's own JS reads that as "no claim" and keeps its legacy tree.
        assert!(
            html.contains("<meta name=\"console-version\" content=\"\">"),
            "the unconfigured version stamps the empty claim: {html}"
        );
        assert!(
            html.contains("<meta name=\"ops-stream\" content=\"\">"),
            "the unconfigured ops mode stamps the empty claim: {html}"
        );
        assert!(
            html.contains("const v = content === \"__CONSOLE_VERSION__\";"),
            "the page's own version guard is not a stamp target: {html}"
        );
        assert!(
            html.contains("const o = content === \"__OPS_STREAM__\";"),
            "the page's own ops guard is not a stamp target: {html}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn the_icon_comes_from_the_directory_when_configured() {
        let dir = std::env::temp_dir().join(format!("console-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("index.html"), "PAGE").expect("write page");
        std::fs::write(dir.join("icon.png"), b"PNG-FROM-DISK").expect("write icon");
        let page =
            Page::new(Arc::new(TestSource::empty()), "", "").with_page_dir(Some(dir.clone()));
        assert_eq!(page.icon().expect("a readable icon"), b"PNG-FROM-DISK");
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn the_small_icon_faces_come_from_the_directory_when_it_has_them() {
        let dir = std::env::temp_dir().join(format!("console-small-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("index.html"), "PAGE").expect("write page");
        std::fs::write(dir.join("icon-16.png"), b"PNG-16-FROM-DISK").expect("write icon");
        std::fs::write(dir.join("icon-32.png"), b"PNG-32-FROM-DISK").expect("write icon");
        let page =
            Page::new(Arc::new(TestSource::empty()), "", "").with_page_dir(Some(dir.clone()));
        assert_eq!(
            page.icon_at(16).expect("a readable icon"),
            b"PNG-16-FROM-DISK"
        );
        assert_eq!(
            page.icon_at(32).expect("a readable icon"),
            b"PNG-32-FROM-DISK"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn a_directory_without_small_faces_keeps_the_embedded_ones() {
        let dir =
            std::env::temp_dir().join(format!("console-no-small-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::write(dir.join("index.html"), "PAGE").expect("write page");
        std::fs::write(dir.join("icon.png"), b"PNG-FROM-DISK").expect("write icon");
        let page =
            Page::new(Arc::new(TestSource::empty()), "", "").with_page_dir(Some(dir.clone()));
        assert_eq!(
            page.icon_at(16).expect("the embedded icon"),
            assets::ICON_16
        );
        assert_eq!(
            page.icon_at(32).expect("the embedded icon"),
            assets::ICON_32
        );
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn a_configured_directory_that_is_missing_is_an_error_not_an_empty_page() {
        let page = Page::new(Arc::new(TestSource::empty()), "", "")
            .with_page_dir(Some("/nonexistent/console-page-dir".into()));
        assert!(page.page_html().is_err());
    }
}
