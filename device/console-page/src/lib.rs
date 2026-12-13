//! The page role: the built page, its assets, and the live stream.
//!
//! The console may host both roles in one process, but the split is a code boundary first
//! (architecture of record, §0.4 and §4.2): this crate serves the static page, the icon and the
//! operator's event stream, and it is handed no secret to hold. Enrollment, the device registry,
//! grant signing and permanent-token management stay in `summrise-console`; that control role
//! implements [`PageSource`], builds a [`Page`] and mounts [`router`].
//!
//! `/events` is the one route here that is not public. This crate cannot ask who the caller is and
//! deliberately does not learn: the control router wraps this router with its operator gate before
//! serving it. The page still never holds a way to mint or check a credential, which is the
//! invariant [`tests::the_page_holds_nothing_secret`] makes executable.

#![forbid(unsafe_code)]

use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

mod compression;

/// The signed page-directory manifest chain (C2/B5): root → epoch subkey →
/// manifest → per-file SHA-256, verified before a directory page is served.
pub mod manifest;

/// What the page role may read.
///
/// The handler needs exactly these reads and nothing else: the live index, the newest lines, the
/// calls in flight, the clock, the buffered device events, and the sentence for a stored line. The
/// control role implements this over its own state; the page never receives that state itself.
pub trait PageSource: Send + Sync + 'static {
    /// Follow the live index as it is written. Subscribe before [`PageSource::newest`], or a line
    /// written between the two is in neither the snapshot nor the stream.
    fn follow(&self) -> tokio::sync::broadcast::Receiver<serde_json::Value>;

    /// The newest `limit` lines, newest first.
    fn newest(&self, limit: usize) -> Vec<serde_json::Value>;

    /// The calls still running at `now_ms`, oldest first.
    fn running(&self, now_ms: u64) -> Vec<serde_json::Value>;

    /// The console's clock, in Unix milliseconds.
    fn now_ms(&self) -> u64;

    /// The buffered device events for `device` after `seq`, oldest first.
    fn events_after(&self, device: &str, seq: u64) -> Vec<serde_json::Value>;

    /// A human sentence for one stored line.
    fn sentence(&self, line: &serde_json::Value) -> String;
}

/// The React console page, embedded as one self-contained file.
///
/// `/` and `/app` both serve it. The build is committed and gated, so a stale page cannot compile
/// and ship.
const REACT_PAGE: &str = include_str!("../../console/web/dist/index.html");

/// **THE PAGE KNOWS WHICH BUILD IT IS (the hundred-and-ninety-ninth list).** A tab left open across a deploy kept calling the routes of
/// an older page — measured: `monitor.add`, `memory.list` and `monitor.status` refusals in the audit, all `caller: console`, all from a
/// bundle that had already been fixed. The page is stamped at start with this build's version, so it can compare itself with `/health`
/// and offer a Reload rather than keep asking in an older language.
///
/// The same one-time stamp carries the ops rollout mode: the page cannot read the console's
/// environment, so the flag it renders behind is injected here, and an unbuilt placeholder is
/// replaced with the empty string (off) exactly like the version.
fn stamped_page() -> &'static str {
    static STAMPED: OnceLock<String> = OnceLock::new();
    STAMPED.get_or_init(|| {
        let version = PAGE_VERSION.get().map(String::as_str).unwrap_or("");
        // No ops mode configured is `off`: the page keeps its legacy tree.
        let ops_mode = PAGE_OPS_MODE.get().map(String::as_str).unwrap_or("");
        // A console built without a version (a test binary) serves the page with an empty
        // `<meta>`: a placeholder there is not a claim.
        stamp_page(REACT_PAGE, version, ops_mode)
    })
}

/// Stamp the page's own `<meta>` tags, and nothing else.
///
/// The page's JS also compares the meta content with the placeholder literal to tell "no claim"
/// from a real value. A replace over the whole document rewrites that guard as well, so the value
/// the console delivers looks unclaimed and the ops page refuses to mount (measured in
/// `round18/o1-witness-local-2.md`). Only the `content` attribute of the matching `<meta>` is a
/// claim; every other occurrence of the placeholder stays as it is.
fn stamp_page(page: &str, version: &str, ops_mode: &str) -> String {
    let page = stamp_meta(page, "console-version", "__CONSOLE_VERSION__", version);
    stamp_meta(&page, "ops-stream", "__OPS_STREAM__", ops_mode)
}

/// Replace `placeholder` with `value` in the content attribute of the `<meta name="{name}">`
/// tag, if the page has one. Other tags, and the page's JS, are copied through unchanged.
///
/// The attribute is matched by its exact value, not by its spelling: `name='x'`, `name = "x"` and
/// `name=x` are the same attribute, and a `content` that merely contains the placeholder
/// (`prefix__OPS_STREAM__`) is not the placeholder. The document's quoting style is preserved.
fn stamp_meta(page: &str, name: &str, placeholder: &str, value: &str) -> String {
    let mut stamped = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(open) = rest.find("<meta") {
        let Some(len) = rest[open..].find('>') else {
            break;
        };
        let end = open + len + 1;
        let tag = &rest[open..end];
        stamped.push_str(&rest[..open]);
        stamped.push_str(&stamp_tag(tag, name, placeholder, value));
        rest = &rest[end..];
    }
    stamped.push_str(rest);
    stamped
}

/// One attribute of a start tag: its name, its exact value, and where the value sits in the tag.
struct Attribute<'a> {
    name: &'a str,
    value: &'a str,
    value_start: usize,
    value_end: usize,
}

/// The attributes of one `<meta ...>` tag, in document order.
///
/// This is the small part of HTML's start-tag grammar the stamp needs: a name, an optional `=`,
/// and a value that is double-quoted, single-quoted or bare. Attribute names are case-insensitive;
/// values are not.
fn attributes(tag: &str) -> Vec<Attribute<'_>> {
    let bytes = tag.as_bytes();
    let mut attributes = Vec::new();
    let mut at = "<meta".len().min(bytes.len());
    while at < bytes.len() {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if at >= bytes.len() || bytes[at] == b'>' || bytes[at] == b'/' {
            break;
        }
        let name_start = at;
        while at < bytes.len()
            && !bytes[at].is_ascii_whitespace()
            && bytes[at] != b'='
            && bytes[at] != b'>'
            && bytes[at] != b'/'
        {
            at += 1;
        }
        let name = &tag[name_start..at];
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if at >= bytes.len() || bytes[at] != b'=' {
            // A bare attribute (`<meta disabled>`): no value to match.
            attributes.push(Attribute {
                name,
                value: "",
                value_start: at,
                value_end: at,
            });
            continue;
        }
        at += 1;
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let (value_start, value_end) = match bytes.get(at) {
            Some(&quote @ (b'"' | b'\'')) => {
                at += 1;
                let value_start = at;
                while at < bytes.len() && bytes[at] != quote {
                    at += 1;
                }
                let value_end = at;
                if at < bytes.len() {
                    at += 1;
                }
                (value_start, value_end)
            }
            _ => {
                let value_start = at;
                while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'>' {
                    at += 1;
                }
                (value_start, at)
            }
        };
        attributes.push(Attribute {
            name,
            value: &tag[value_start..value_end],
            value_start,
            value_end,
        });
    }
    attributes
}

/// [`stamp_meta`] for one tag: replace only the value of the `content` attribute of the meta whose
/// `name` attribute is exactly `name` and whose value is exactly `placeholder`.
fn stamp_tag(tag: &str, name: &str, placeholder: &str, value: &str) -> String {
    let attributes = attributes(tag);
    let named = attributes
        .iter()
        .any(|attribute| attribute.name.eq_ignore_ascii_case("name") && attribute.value == name);
    if !named {
        return tag.to_owned();
    }
    let Some(content) = attributes.iter().find(|attribute| {
        attribute.name.eq_ignore_ascii_case("content") && attribute.value == placeholder
    }) else {
        return tag.to_owned();
    };
    let mut stamped = String::with_capacity(tag.len() - content.value.len() + value.len());
    stamped.push_str(&tag[..content.value_start]);
    stamped.push_str(value);
    stamped.push_str(&tag[content.value_end..]);
    stamped
}

/// The build this process serves; set once, when the page is constructed.
static PAGE_VERSION: OnceLock<String> = OnceLock::new();

/// The ops rollout mode this process serves; set once with the version.
static PAGE_OPS_MODE: OnceLock<String> = OnceLock::new();

/// Stamp the page with the build the console is serving.
///
/// Called at load: the page's copy of the version is fixed before the first request, and a later
/// call is a no-op rather than a second claim.
fn stamp_version(version: &str) {
    let _ = PAGE_VERSION.set(version.to_owned());
}

/// Stamp the page with the ops rollout mode the console is running.
///
/// Same rule as the version: fixed before the first request, and a later call is a no-op.
fn stamp_ops_mode(mode: &str) {
    let _ = PAGE_OPS_MODE.set(mode.to_owned());
}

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
        stamp_version(version);
        stamp_ops_mode(ops_mode);
        StaticPage {
            page: stamped_page(),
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
        let version = PAGE_VERSION.get().map(String::as_str).unwrap_or("");
        let ops_mode = PAGE_OPS_MODE.get().map(String::as_str).unwrap_or("");
        Ok(stamp_page(&raw, version, ops_mode))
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
    fn rebuilt_with_page_dir(&self, dir: Option<PathBuf>) -> StaticPage {
        StaticPage {
            page: self.page,
            icon: self.icon,
            page_dir: dir,
            page_trust: self.page_trust.clone(),
            variants: compression::Variants::default(),
        }
    }

    fn rebuilt_with_page_trust(&self, trust: Option<manifest::PageTrust>) -> StaticPage {
        StaticPage {
            page: self.page,
            icon: self.icon,
            page_dir: self.page_dir.clone(),
            page_trust: trust,
            variants: compression::Variants::default(),
        }
    }
}

/// The page role's state.
///
/// It holds only what the page's routes read: a [`StaticPage`] and the [`PageSource`] behind it.
/// There is deliberately no signing key, no operator credential, no device registry and no
/// delivery channel here; [`tests::the_page_holds_nothing_secret`] is the executable form of that
/// rule.
pub struct Page {
    static_page: Arc<StaticPage>,
    source: Arc<dyn PageSource>,
}

impl Page {
    /// Build the page role from the control role's read-only view of its state.
    pub fn new(source: Arc<dyn PageSource>, version: &str, ops_mode: &str) -> Page {
        Page {
            static_page: Arc::new(StaticPage::new(version, ops_mode)),
            source,
        }
    }

    /// Serve the page from `dir` instead of the embedded copy (see [`StaticPage::with_page_dir`]).
    pub fn with_page_dir(mut self, dir: Option<PathBuf>) -> Page {
        self.static_page = Arc::new(self.static_page.rebuilt_with_page_dir(dir));
        self
    }

    /// Pin the manifest trust for the directory (see [`StaticPage::with_page_trust`]).
    pub fn with_page_trust(mut self, trust: Option<manifest::PageTrust>) -> Page {
        self.static_page = Arc::new(self.static_page.rebuilt_with_page_trust(trust));
        self
    }

    /// The static half, for a door that serves the page without the console's state.
    pub fn static_page(&self) -> Arc<StaticPage> {
        Arc::clone(&self.static_page)
    }

    /// The page bytes for this request.
    pub fn page_html(&self) -> std::io::Result<String> {
        self.static_page.page_html()
    }

    /// The brand mark for this request.
    pub fn icon(&self) -> std::io::Result<Vec<u8>> {
        self.static_page.icon()
    }

    /// A smaller face of the brand mark for this request (see [`StaticPage::icon_at`]).
    pub fn icon_at(&self, size: u16) -> std::io::Result<Vec<u8>> {
        self.static_page.icon_at(size)
    }

    /// The page role's routes: the static page plus `/events`.
    ///
    /// The caller must still mount them behind the control role's operator gate for `/events`.
    /// The page cannot authenticate a caller and must not be given the means to: the gate lives
    /// with the console's identity state, not here.
    pub fn router(page: Arc<Page>) -> Router {
        self::router(page)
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
fn static_route_table() -> Vec<(&'static str, axum::routing::MethodRouter<Arc<StaticPage>>)> {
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

/// The live stream's route table, in the same one-place form as [`static_route_table`].
fn events_route_table() -> Vec<(&'static str, axum::routing::MethodRouter<Arc<Page>>)> {
    vec![("/events", get(event_stream))]
}

/// Every path this crate's routers register, read from the same tables [`static_router`] and
/// [`router`] are built from. The console's routes-document contract compares this list against
/// `docs/CONSOLE-ROUTES.md`; a path added here is registered by construction, never by a copy.
pub fn route_paths() -> Vec<&'static str> {
    static_route_table()
        .into_iter()
        .map(|(path, _route)| path)
        .chain(events_route_table().into_iter().map(|(path, _route)| path))
        .collect()
}

/// The page role's routes, as the console mounts them (see [`Page::router`]).
pub fn router(page: Arc<Page>) -> Router {
    let static_page = page.static_page();
    let mut events = Router::new();
    for (path, route) in events_route_table() {
        events = events.route(path, route);
    }
    static_router(static_page).merge(events.with_state(page))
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

/// `GET /events`: the audit as a stream of server-sent events.
///
/// A `snapshot` carries the newest lines so the page opens with context, then each appended line is
/// an `activity` event. A slow client is told it `lagged` rather than given a growing backlog: it
/// refetches `/audit`, which is the same index from the same file.
async fn event_stream(State(page): State<Arc<Page>>, headers: HeaderMap) -> Response {
    // Subscribe BEFORE reading the newest lines: a line written between the two would otherwise be in
    // neither the snapshot nor the stream.
    let live = page.source.follow();
    // The calls in flight are not in the file, so a page that reconnects reads them here. The same
    // cut the page applies is applied by the registry: an entry whose clear was dropped expires.
    let running = page.source.running(page.source.now_ms());
    let recent: Vec<Value> = page
        .source
        .newest(40)
        .into_iter()
        .map(|mut line| {
            let sentence = page.source.sentence(&line);
            line["sentence"] = json!(sentence);
            line
        })
        .collect();
    // Oldest first, like the file: a page prepends each live event and gets a newest-first list.
    let recent: Vec<Value> = recent.into_iter().rev().collect();
    let snapshot = futures_util::stream::once(async move {
        let body = json!({ "lines": recent, "running": running });
        Ok::<Event, Infallible>(
            Event::default()
                .event("snapshot")
                .id(format!("{}:0", boot_epoch()))
                .data(body.to_string()),
        )
    });
    // A page that reconnects with a device cursor gets the buffered rows it missed before the live
    // stream. The audit side needs no replay: the snapshot re-describes its history.
    let replayed = match headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(parse_device_cursor)
    {
        Some((device, seq)) => futures_util::stream::iter(
            page.source
                .events_after(device, seq)
                .into_iter()
                .map(|value| {
                    let device = value["device_event"]["device"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let seq = value["device_event"]["event"]["seq"].as_u64().unwrap_or(0);
                    Ok::<Event, Infallible>(
                        Event::default()
                            .event("device")
                            .id(format!("device:{device}:{seq}"))
                            .data(value.to_string()),
                    )
                })
                .collect::<Vec<_>>(),
        ),
        None => futures_util::stream::iter(Vec::new()),
    };
    let live_events = futures_util::stream::unfold(live, |mut live| async move {
        match live.recv().await {
            Ok(value) => {
                // A call's announcement and clear share the audit's broadcast, but they are not
                // activity lines: the page listens for their own names and keeps them out of the
                // record. A retention reset is likewise its own event, not a device row. Everything
                // else is an activity line.
                let (name, id, data) = if let Some(reset) = value.get("device_reset") {
                    let device = reset
                        .get("device")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let snapshot_seq = reset
                        .pointer("/reset/snapshot_seq")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let body = json!({
                        "device": device,
                        "snapshot_seq": snapshot_seq,
                        "lost": reset.pointer("/reset/lost").cloned().unwrap_or(Value::Null),
                    });
                    // The id names the reset itself: the same reset replayed to a reconnecting
                    // page is not a new row, and anything else is an ordinary stream id.
                    (
                        "reset",
                        format!("reset:{device}:{snapshot_seq}"),
                        body.to_string(),
                    )
                } else if let Some(device_event) = value.get("device_event") {
                    let device = device_event
                        .get("device")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    let seq = device_event
                        .get("event")
                        .and_then(|event| event.get("seq"))
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    (
                        "device",
                        format!("device:{device}:{seq}"),
                        value.to_string(),
                    )
                } else {
                    let name = if value.get("started").is_some() {
                        "started"
                    } else if value.get("finished").is_some() {
                        "finished"
                    } else {
                        "activity"
                    };
                    (
                        name,
                        format!("{}:{}", boot_epoch(), next_event_id()),
                        value.to_string(),
                    )
                };
                Some((
                    Ok::<Event, Infallible>(Event::default().event(name).id(id).data(data)),
                    live,
                ))
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(dropped)) => {
                let body = json!({ "dropped": dropped });
                Some((
                    Ok::<Event, Infallible>(
                        Event::default().event("lagged").data(body.to_string()),
                    ),
                    live,
                ))
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => None,
        }
    });
    let tail = futures_util::StreamExt::chain(replayed, live_events);
    let mut response = Sse::new(futures_util::StreamExt::chain(snapshot, tail))
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(15)))
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// Parse `device:<device>:<seq>` from a `Last-Event-ID`; anything else is not a device cursor.
fn parse_device_cursor(id: &str) -> Option<(&str, u64)> {
    let rest = id.strip_prefix("device:")?;
    let (device, seq) = rest.rsplit_once(':')?;
    Some((device, seq.parse().ok()?))
}

/// This boot's prefix for SSE ids.
///
/// A page that reconnects with a `Last-Event-ID` from another boot is told to start over by the
/// epoch mismatch instead of being handed the wrong range.
fn boot_epoch() -> &'static str {
    static EPOCH: OnceLock<String> = OnceLock::new();
    EPOCH.get_or_init(|| {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        format!("{:x}{:x}", std::process::id(), now_ms)
    })
}

/// A console-wide monotonic id for events that are not a device's own.
fn next_event_id() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use axum::http::{StatusCode, Uri};
    use futures_util::StreamExt;
    use tower::ServiceExt;

    /// A page source the handlers can read without a console: the routes under test read only the
    /// values below and the static assets, and nothing here writes a line.
    #[derive(Clone)]
    struct TestSource {
        live: tokio::sync::broadcast::Sender<Value>,
        newest: Vec<Value>,
        running: Vec<Value>,
        replay: Vec<Value>,
        now: u64,
    }

    impl TestSource {
        fn empty() -> Self {
            let (live, _) = tokio::sync::broadcast::channel(8);
            TestSource {
                live,
                newest: Vec::new(),
                running: Vec::new(),
                replay: Vec::new(),
                now: 0,
            }
        }
    }

    impl PageSource for TestSource {
        fn follow(&self) -> tokio::sync::broadcast::Receiver<Value> {
            self.live.subscribe()
        }

        fn newest(&self, limit: usize) -> Vec<Value> {
            self.newest.iter().take(limit).cloned().collect()
        }

        fn running(&self, _now_ms: u64) -> Vec<Value> {
            self.running.clone()
        }

        fn now_ms(&self) -> u64 {
            self.now
        }

        fn events_after(&self, _device: &str, _seq: u64) -> Vec<Value> {
            self.replay.clone()
        }

        fn sentence(&self, _line: &Value) -> String {
            "A stored sentence".to_owned()
        }
    }

    fn test_page(source: TestSource) -> Arc<Page> {
        Arc::new(Page::new(Arc::new(source), "", ""))
    }

    /// One request through the page router, exactly as the console mounts it (without the
    /// console's own operator gate, which the page role does not own).
    async fn page_request(page: Arc<Page>, path: &str, headers: &[(&str, &str)]) -> Response {
        let mut request = Request::builder().uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        router(page)
            .oneshot(request.body(Body::empty()).expect("a request"))
            .await
            .expect("the page router answers")
    }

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
    /// these four paths; the live stream stays with the console's state and is not one of them.
    #[tokio::test]
    async fn static_router_serves_only_the_public_page_paths() {
        let page = Arc::new(StaticPage::new("", ""));
        for path in ["/", "/app", "/favicon.ico", "/assets/icon.png"] {
            let response = static_request(Arc::clone(&page), path).await;
            assert_eq!(response.status(), StatusCode::OK, "{path} is the page's");
        }
        let response = static_request(page, "/events").await;
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "the stream needs a source the static page does not have"
        );
    }

    /// **THE CONSOLE'S ROUTER STILL STREAMS.** Splitting the static half must not remove
    /// `/events` from the router the console mounts.
    #[tokio::test]
    async fn the_page_router_still_serves_events() {
        let response = page_request(test_page(TestSource::empty()), "/events", &[]).await;
        assert_eq!(response.status(), StatusCode::OK);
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

    type FrameStream = std::pin::Pin<Box<axum::body::BodyDataStream>>;

    async fn read_frame(stream: &mut FrameStream) -> String {
        let chunk = stream.next().await.expect("a frame").expect("frame bytes");
        String::from_utf8_lossy(&chunk).into_owned()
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
    fn a_device_cursor_parses_and_anything_else_does_not() {
        assert_eq!(parse_device_cursor("device:9vh:42"), Some(("9vh", 42)));
        assert_eq!(parse_device_cursor("device:9vh"), None);
        assert_eq!(parse_device_cursor("9vh:42"), None);
        assert_eq!(parse_device_cursor("device:9vh:not-a-number"), None);
    }

    #[tokio::test]
    async fn the_snapshot_carries_sentences_and_running_calls() {
        let source = TestSource {
            newest: vec![json!({ "kind": "grant", "status": 200 })],
            running: vec![json!({ "id": "call-1", "tool": "runs.exec" })],
            ..TestSource::empty()
        };
        let page = test_page(source);

        let response = event_stream(State(page), HeaderMap::new()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers().get("x-accel-buffering").unwrap(), "no");

        let mut stream: FrameStream = Box::pin(response.into_body().into_data_stream());
        let frame = read_frame(&mut stream).await;
        assert!(frame.contains("event: snapshot"), "{frame}");
        assert!(
            frame.contains("\"sentence\":\"A stored sentence\""),
            "{frame}"
        );
        assert!(frame.contains("call-1"), "{frame}");
    }

    #[tokio::test]
    async fn a_last_event_id_replays_the_device_cursor() {
        let source = TestSource {
            replay: vec![json!({
                "device_event": { "device": "9vh", "event": { "seq": 42 } }
            })],
            ..TestSource::empty()
        };
        let page = test_page(source);
        let mut headers = HeaderMap::new();
        headers.insert("last-event-id", HeaderValue::from_static("device:9vh:41"));

        let response = event_stream(State(page), headers).await;
        let mut stream: FrameStream = Box::pin(response.into_body().into_data_stream());
        let mut seen = String::new();
        for _ in 0..8 {
            seen.push_str(&read_frame(&mut stream).await);
            if seen.contains("event: device") {
                break;
            }
        }
        assert!(seen.contains("event: device"), "{seen}");
        assert!(seen.contains("id: device:9vh:42"), "{seen}");
    }

    #[tokio::test]
    async fn a_line_written_after_the_snapshot_arrives_as_activity() {
        let source = TestSource::empty();
        let sender = source.live.clone();
        let page = test_page(source);

        let response = event_stream(State(page), HeaderMap::new()).await;
        let mut stream: FrameStream = Box::pin(response.into_body().into_data_stream());
        let snapshot = read_frame(&mut stream).await;
        assert!(snapshot.contains("event: snapshot"), "{snapshot}");

        sender
            .send(json!({ "kind": "grant", "status": 200 }))
            .expect("the stream is subscribed");
        let activity = read_frame(&mut stream).await;
        assert!(activity.contains("event: activity"), "{activity}");
    }

    /// The document the page build produces: the two meta tags carry the placeholders, and the
    /// page's own JS compares the meta content with the same placeholder literals.
    const DOCUMENT_WITH_GUARDS: &str = concat!(
        "<meta name=\"console-version\" content=\"__CONSOLE_VERSION__\" />",
        "<meta name=\"ops-stream\" content=\"__OPS_STREAM__\" />",
        "<script>const v = content === \"__CONSOLE_VERSION__\";",
        "const o = content === \"__OPS_STREAM__\";</script>",
    );

    /// **THE STAMP IS NOT A REWRITE.** The page's JS treats the placeholder literal as "no
    /// claim"; a document-wide replace rewrites that guard too, so the delivered value looks
    /// unclaimed and the ops page refuses to mount.
    #[test]
    fn stamping_fills_the_meta_and_leaves_the_pages_own_guard_literals() {
        let stamped = stamp_page(DOCUMENT_WITH_GUARDS, "2.0.49", "local");
        assert!(
            stamped.contains("<meta name=\"console-version\" content=\"2.0.49\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("<meta name=\"ops-stream\" content=\"local\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("content === \"__CONSOLE_VERSION__\""),
            "the version guard literal is not a stamp target: {stamped}"
        );
        assert!(
            stamped.contains("content === \"__OPS_STREAM__\""),
            "the ops guard literal is not a stamp target: {stamped}"
        );
    }

    /// The same proof against the committed page the console actually serves, not a fixture.
    #[test]
    fn the_embedded_page_stamps_its_meta_and_keeps_its_guards() {
        let stamped = stamp_page(REACT_PAGE, "2.0.49", "local");
        assert!(
            stamped.contains("<meta name=\"console-version\" content=\"2.0.49\" />"),
            "the version meta is stamped"
        );
        assert!(
            stamped.contains("<meta name=\"ops-stream\" content=\"local\" />"),
            "the ops meta is stamped"
        );
        assert!(
            stamped.contains("===\"__CONSOLE_VERSION__\""),
            "the version guard literal survives"
        );
        assert!(
            stamped.contains("===\"__OPS_STREAM__\""),
            "the ops guard literal survives"
        );
    }

    #[test]
    fn an_unconfigured_stamp_empties_the_meta_and_still_leaves_the_guards() {
        let stamped = stamp_page(DOCUMENT_WITH_GUARDS, "", "");
        assert!(
            stamped.contains("<meta name=\"console-version\" content=\"\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("<meta name=\"ops-stream\" content=\"\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("content === \"__CONSOLE_VERSION__\""),
            "{stamped}"
        );
        assert!(
            stamped.contains("content === \"__OPS_STREAM__\""),
            "{stamped}"
        );
    }

    /// The stamp is a match on the attribute's value, not on one spelling of the markup: a page
    /// built with single quotes, spaces around `=` or attributes in another order is the same page.
    #[test]
    fn stamping_matches_the_attribute_whatever_its_quoting() {
        let page = concat!(
            "<meta content='__CONSOLE_VERSION__' name = 'console-version' />",
            "<meta name='ops-stream' content = '__OPS_STREAM__'>",
        );
        let stamped = stamp_page(page, "2.0.49", "local");
        assert!(
            stamped.contains("<meta content='2.0.49' name = 'console-version' />"),
            "the single-quoted version meta is stamped: {stamped}"
        );
        assert!(
            stamped.contains("<meta name='ops-stream' content = 'local'>"),
            "the single-quoted ops meta is stamped: {stamped}"
        );
    }

    /// Only the exact placeholder in the content of the named meta is a stamp target: another
    /// meta, and a content that merely contains the placeholder, keep their bytes.
    #[test]
    fn stamping_leaves_other_metas_and_partial_placeholders() {
        let page = concat!(
            "<meta name=\"other\" content=\"__OPS_STREAM__\">",
            "<meta name=\"ops-stream\" content=\"prefix-__OPS_STREAM__\">",
        );
        assert_eq!(stamp_page(page, "", "local"), page);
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

    /// **THE PAGE HOLDS NONE.** The page role is a code boundary, so this reads its own source and
    /// proves the names of the control role's state never enter it: no signing key, no operator
    /// credential, no session list, no permanent-token store, no device channel and no proxy trust.
    /// The needles are assembled from fragments so this test does not itself mention them.
    #[test]
    fn the_page_holds_nothing_secret() {
        // Every file the page role is built from: a module is not exempt from the boundary.
        let source = [include_str!("lib.rs"), include_str!("compression.rs")].concat();
        let forbidden = [
            ["grant", "_key"].concat(),
            ["operator", "_", "token"].concat(),
            ["ses", "sions"].concat(),
            ["to", "kens"].concat(),
            ["chan", "nels"].concat(),
            ["trusted", "_proxy"].concat(),
        ];
        for needle in forbidden {
            assert!(
                !source.contains(&needle),
                "lib.rs names `{needle}`: the page role must hold none of the control role's state"
            );
        }
    }
}
