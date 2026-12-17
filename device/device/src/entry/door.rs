//! The hub entry's public router and its loopback HTTP listener.
//!
//! The router is the static page, `/entry/identity`, the two entry-local probes and the matrix
//! demultiplexer - and, when its facts exist, the browser call door
//! `/entry/mcp`.
//! Nothing else: no loopback route is ever merged into it. The listener binds loopback only; TLS
//! is the deployment's reverse proxy's, so the entry speaks plain HTTP to the proxy and never
//! reads a certificate or key.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, Extension};
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use serde_json::Value;
use summrise_console_page::{static_router, StaticPage};
use summrise_mesh::Identity;
use tokio::net::TcpListener;

use super::auth::{self, EntryAuth};
use super::identity;
use super::routes::{self, RouteClass, RouteError, RouteId};
use super::{EntryError, EntryMode};
use crate::config::Role;

/// How long a client may take to send its request head: a peer that opens a connection and
/// says nothing must not hold a task for ever.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything the public router's handlers and layers read.
#[derive(Clone)]
pub struct DoorState {
    /// Which public surface this entry serves: the legacy operator page (direct fixtures) or
    /// the group host (MCP doors, `/devices` preauth and `/health` only).
    pub mode: EntryMode,
    /// The secret-free page the door serves.
    pub page: Arc<StaticPage>,
    /// This device's mesh identity, the signer of `/entry/identity`.
    pub identity: Arc<Identity>,
    /// The hub role this entry serves (`role: "hub"`, `scope: "hub"` in `/health`).
    pub role: Role,
    /// The `Host` values the door answers.
    pub allowed_hosts: Arc<Vec<String>>,
    /// The one peer whose forwarded identity headers are believed.
    pub trusted_proxy: Option<std::net::IpAddr>,
    /// This build's version, as `/health` reports it.
    pub version: Arc<str>,
    /// When the door started, so `/health` can report an uptime.
    pub started: std::time::Instant,
    /// The browser call door, when its facts exist (S5 P4 retired the flag that used to gate it;
    /// rollback is the previous signed release).
    pub browser: Option<Arc<super::browser::BrowserEntry>>,
    /// The three hub MCP doors' shared state (`/mcp`, `/mcp/all`, `/mcp/:device`).
    ///
    /// Built by `serve_entry` from the opened control role and the process's self/mesh handles.
    /// A direct router fixture that leaves it `None` still gets each row's closed gate answer:
    /// `403 hub_only` off the hub role, `503 unavailable` on a hub without control.
    pub mcp: Option<Arc<super::mcp::McpState>>,
    /// The C3-3 browser authentication, when this entry has a control plane to ask.
    ///
    /// `None` is C3-2's door: the page is served, the sign-in routes are not mounted, and
    /// `/session` answers the signed-out shape without reading a cookie.
    pub auth: Option<Arc<EntryAuth>>,
    /// The audit log the C3-4 relay writes its one ingress row per upstream attempt to.
    pub audit: Arc<crate::mcp::Audit>,
    /// The hub audit index the `/audit*` reads answer from (S4b). `None` only in direct fixtures
    /// that mount no index; the J routes then answer the closed 503 `unavailable`.
    pub audit_index: Option<Arc<super::audit_log::AuditLog>>,
    /// The J-row read state (S4b): the control/presence/dial seam behind `/audit*`, `/journal/*`
    /// and `/audit/join`. `None` only in direct fixtures; the J routes then answer the closed gate.
    pub reads: Option<Arc<super::reads::ReadState>>,
    /// The opened control state when this entry is the hub: the control router and the page's
    /// `/health` facts (`devices`, `features`) read it. `None` only in a direct test fixture.
    pub control: Option<summrise_control::serve::ControlState>,
    /// The C3_6 streaming feeds, keyed by route plus instance parameters (N5).
    pub feeds: Arc<StreamRegistry>,
    /// The process-wide viewer cap every feed shares (N3 stream's `ViewerCaps`).
    pub viewer_caps: Arc<super::stream::ViewerCaps>,
    /// The terminal stream's opener (C5a-S3 seam, production-wired by S2).
    ///
    /// The hub entry always sets it to
    /// [`crate::entry::terminal::ProductionTerminalStreams`] when it has a control state: the
    /// device-addressed mesh grant stream door, or the same target admission/producer in-process
    /// for the hub's own device. `None` only for a direct fixture without control/auth: the
    /// handler then answers the closed `503 entry_upstream_unavailable`. There is no console
    /// fallback.
    pub terminal_streams: Option<Arc<dyn super::upstream::TerminalStreamOpener>>,
    /// S3b: the fleet the hub entry's `/events` follows (the hub's own journal plus one
    /// `events.follow` per online node). `None` is a closed 503 before any SSE byte — there is
    /// no console fallback.
    pub events: Option<Arc<dyn super::events::EventFleet>>,
}

/// One feed's registry key: the matrix row plus its instance parameters.
///
/// `/events` is not a registry key: S3b gives every viewer its own feed and cursor, so only the
/// terminal stream feed remains in the registry (the Ops frames feed retired with the Ops
/// workspace in S5 P2).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum FeedKey {
    /// `GET /terminal/:device/:session/stream` (terminal.stream, Target).
    Terminal {
        /// The device the terminal session belongs to.
        device: String,
        /// The terminal session's id.
        session: String,
    },
}

/// route+实例参数 -> feed 的注册表; 同键同 Arc, 异键不串流.
///
/// 同一 Mutex 内同持 feeds 与 opening 标记: opening 中的键仅首开者返回 `is_opener=true`,
/// 其余并发首访者同 Arc 返回 false 且禁开上游.
#[derive(Default)]
pub(crate) struct StreamRegistry {
    inner: std::sync::Mutex<RegistryInner>,
}

#[derive(Default)]
struct RegistryInner {
    feeds: std::collections::HashMap<FeedKey, Arc<super::stream::Feed>>,
    opening: std::collections::HashSet<FeedKey>,
}

#[allow(dead_code)] // door 面临时豁免 (N5): 摘除随真调用落码 (N6 首个订阅/契约④清理)
impl StreamRegistry {
    /// 取键对应 feed; 无则以 limits 新建并登记. 不标 opening、不 spawn (handler 面的原子首开
    /// 走 [`StreamRegistry::get_or_create_or_open`]).
    pub(crate) fn get_or_create(
        &self,
        key: FeedKey,
        limits: super::stream::RelayLimits,
    ) -> Arc<super::stream::Feed> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(feed) = inner.feeds.get(&key) {
            return Arc::clone(feed);
        }
        let feed = super::stream::Feed::new(limits);
        inner.feeds.insert(key, Arc::clone(&feed));
        feed
    }

    /// 原子取房+首开登记: 同一锁内——无键或现行 feed 已终态 (且无 opening 在先) 则新建+标
    /// opening 并回 `(arc, true)`; 现行未终态或正在 opening 的在册 feed 则回 `(同 arc, false)`.
    ///
    /// 本方法不 spawn fanout: `is_opener=true` 者开上游/spawn 后调
    /// [`StreamRegistry::finish_open`]. 锁序为注册表锁 -> feed 锁 (见 `Feed::is_ended` 文档).
    pub(crate) fn get_or_create_or_open(
        &self,
        key: FeedKey,
        limits: super::stream::RelayLimits,
    ) -> (Arc<super::stream::Feed>, bool) {
        let mut inner = self.inner.lock().unwrap();
        let existing = inner.feeds.get(&key).cloned();
        if let Some(feed) = existing {
            // 一个正在 opening 的键只有一个首开者: 并发的首访者一律 false, 即使 feed 已终态
            // (重复开流比一次拒绝更糟; handler 面以三态分辨再决定重呼恰一次).
            if !inner.opening.contains(&key) && feed.is_ended() {
                let feed = super::stream::Feed::new(limits);
                inner.feeds.insert(key.clone(), Arc::clone(&feed));
                inner.opening.insert(key);
                return (feed, true);
            }
            return (feed, false);
        }
        let feed = super::stream::Feed::new(limits);
        inner.feeds.insert(key.clone(), Arc::clone(&feed));
        inner.opening.insert(key);
        (feed, true)
    }

    /// 清除 opening 标记 (开流方 spawn 成功或失败后调用); 不动 feeds 登记.
    pub(crate) fn finish_open(&self, key: &FeedKey) {
        self.inner.lock().unwrap().opening.remove(key);
    }

    /// 移除键对应 feed 与其 opening 标记; 无键返回 false.
    pub(crate) fn evict(&self, key: &FeedKey) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.opening.remove(key);
        inner.feeds.remove(key).is_some()
    }

    /// 仅当注册表现行登记仍为所持同一 Arc 时移除 (契约④: fanout 返回后清理归属, 防误删锁内
    /// 已替换的新 feed). 成功删除时内部同步清该键 opening 标记.
    pub(crate) fn evict_if_same(&self, key: &FeedKey, feed: &Arc<super::stream::Feed>) -> bool {
        let mut inner = self.inner.lock().unwrap();
        let same = inner
            .feeds
            .get(key)
            .is_some_and(|current| Arc::ptr_eq(current, feed));
        if same {
            inner.feeds.remove(key);
            inner.opening.remove(key);
        }
        same
    }
}

/// The public router: the legacy operator door for a direct fixture, or the group host's closed
/// surface for production hub boot. The guards in front of both are the same (security headers,
/// no-store, Host allowlist and proxy-header hygiene).
pub(crate) fn public_router(state: DoorState) -> Router {
    match state.mode {
        EntryMode::OperatorPage => operator_router(state),
        EntryMode::GroupHost => group_host_router(state),
    }
}

/// The legacy operator door: the page, the identity document, the entry-local probes, the matrix
/// demultiplexer, the browser call door, sign-in routes and the control mount.
fn operator_router(state: DoorState) -> Router {
    let identity = Router::new()
        .route("/entry/identity", get(identity::identity_document))
        .with_state(state.clone());
    // One demultiplexer for every answer no mounted handler produced, including a known path
    // with the wrong method: axum's own 405 would be an answer outside the closed vocabulary.
    // The demultiplexer is stateful (C3-4): it needs the auth state and the audit log to relay.
    let dispatch_state = state.clone();
    let dispatch = move |request: Request<axum::body::Body>| {
        let state = dispatch_state.clone();
        async move { dispatch_with(state, request).await }
    };
    let dispatch_state = state.clone();
    let dispatch_method_not_allowed = move |request: Request<axum::body::Body>| {
        let state = dispatch_state.clone();
        async move { dispatch_with(state, request).await }
    };
    let mut router = static_router(Arc::clone(&state.page))
        .merge(identity)
        .merge(local_router(state.clone()));
    // The browser call door is a separate router, mounted beside the matrix like the page
    // and identity routers: with the kill switch on it is not there at all.
    if let Some(browser) = state.browser.clone() {
        router = router.merge(super::browser::router(browser));
    }
    if let Some(auth) = &state.auth {
        router = router.merge(auth::auth_router(Arc::clone(auth)));
    }
    // The hub entry's in-process control mount: the operator rows behind the assertion/CSRF
    // gate and the one pre-assertion row (`POST /devices`) outside it. A local/node entry
    // never has a control state, so no control row is ever mounted there.
    if let Some(control) = state.control.clone() {
        if let Some(auth) = state.auth.clone() {
            let _ = auth;
            router = router.merge(super::mount::operator_router(
                state.clone(),
                control.clone(),
            ));
        }
        router = router.merge(super::mount::preauth_router(state.clone(), control));
    }
    // C3_6 streaming frame (N5): mounted beside the matrix like the browser door; a row whose
    // handler slice has not landed answers the same closed 501 the fallback answers today.
    router = router.merge(stream_router(state.clone()));
    router
        .method_not_allowed_fallback(dispatch_method_not_allowed)
        .fallback(dispatch)
        // Outermost first: every answer, including a refusal, carries the store policy; the host
        // gate runs before a handler; the hygiene layer runs before the handler too, so nothing
        // downstream can see a claimed identity.
        .layer(middleware::from_fn(no_store))
        .layer(middleware::from_fn(security_headers))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            super::headers::host_gate,
        ))
        .layer(middleware::from_fn_with_state(
            state,
            super::headers::hygiene,
        ))
}

/// The group host's public door: the three MCP doors, the pre-assertion `/devices` row (when the
/// control role is wired) and `/health`.
///
/// Nothing else is mounted. The operator page (`/`, `/app`, brand assets), `/auth`, `/next`,
/// `/logout`, `/session`, `/entry/identity`, `/events`, the browser call door `/entry/mcp`, the
/// control mount and every matrix row are absent, so each answers the closed
/// `404 entry_route_unknown` (never a page, redirect, login shape or cookie). The legacy operator
/// door remains reachable only through [`EntryMode::OperatorPage`] fixtures.
fn group_host_router(state: DoorState) -> Router {
    let mut router: Router<DoorState> = Router::new()
        .route("/health", get(health))
        .route("/mcp", axum::routing::post(group_host_mcp))
        .route("/mcp/all", axum::routing::post(group_host_mcp))
        .route("/mcp/:device", axum::routing::post(group_host_mcp));
    // The one pre-assertion bootstrap row: enrollment stays open on the private host entry.
    if let Some(control) = state.control.clone() {
        let preauth: Router<DoorState> =
            super::mount::preauth_router(state.clone(), control).with_state(());
        router = router.merge(preauth);
    }
    let router = router.with_state(state.clone());
    router
        .method_not_allowed_fallback(group_host_closed)
        .fallback(group_host_closed)
        .layer(middleware::from_fn(no_store))
        .layer(middleware::from_fn(security_headers))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            super::headers::host_gate,
        ))
        .layer(middleware::from_fn_with_state(
            state,
            super::headers::hygiene,
        ))
}

/// Every route the group host does not mount: the closed unknown-route answer, no cookie.
async fn group_host_closed(_request: Request<axum::body::Body>) -> Response {
    entry_error(StatusCode::NOT_FOUND, "entry_route_unknown", None)
}

/// Dispatch one of the group host's three MCP doors (`/mcp`, `/mcp/all`, `/mcp/:device`).
///
/// The row id decides, exactly as on the operator door; the MCP door's own token/principal gates
/// are unchanged, so an unauthenticated call is refused by that gate and never by the router.
async fn group_host_mcp(
    axum::extract::State(state): axum::extract::State<DoorState>,
    request: Request<axum::body::Body>,
) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    match routes::classify(&method, &path) {
        Ok(classified) => mcp_dispatch(&state, &classified, &path, request).await,
        Err(_) => entry_host_closed_error(),
    }
}

/// The closed unknown-route answer for a group-host dispatch that matched no MCP row.
fn entry_host_closed_error() -> Response {
    entry_error(StatusCode::NOT_FOUND, "entry_route_unknown", None)
}

/// The matrix's local rows that the entry serves itself, mounted from the table.
///
/// C3-1's static page and identity document are separate routers merged beside this one; every
/// other local row must have a handler here (`the_local_route_set_is_exactly_the_matrix_local_rows`
/// is the test that keeps the two in step).
fn local_router(state: DoorState) -> Router {
    let mut router = Router::new();
    for route in routes::MATRIX
        .iter()
        .filter(|route| route.class == RouteClass::Local)
    {
        router = if route.id == RouteId::HEALTH {
            router.route(route.path, get(health))
        } else if route.id == RouteId::SESSION && state.auth.is_none() {
            router.route(route.path, get(session))
        } else {
            // Served by C3-1's routers.
            router
        };
    }
    router.with_state(state)
}

/// 逐路由编译期开关: true=已挂真 handler (N6-N9 切片逐行翻转并同步摘其 501 测试行),
/// false=占位 501. 实际读取点在 [`stream_router`] 逐行 if; 常量本身不切分支.
/// 一片只翻一行且同片替换该行 true 分支 handler.
const C36_MOUNTED: [bool; 2] = [true, true];

/// 矩阵行 id 取值口: `RouteId::new` 仅 routes 模块可见, door 侧禁自造字面 id, 以 MATRIX 行为准.
pub(crate) fn c36_route_id(name: &'static str) -> RouteId {
    routes::MATRIX
        .iter()
        .find(|route| route.id.as_str() == name)
        .expect("C3_6 matrix row")
        .id
}

/// The C3_6 streaming rows, mounted in the matrix's own words.
///
/// Every row answers the closed 501 the fallback answered before it was mounted; a slice that
/// lands its handler flips its one `C36_MOUNTED` index in the same commit that replaces that
/// row's handler. Wrong methods never reach these rows: axum's 405 is rewritten by
/// `public_router`'s `method_not_allowed_fallback` into the matrix's closed 404.
// N5: 翻转前两 arm 同形占位; 每翻一行即消除一处 (allow 不需要: clippy 不报 if_same_then_else).
fn stream_router(state: DoorState) -> Router {
    let mut router = Router::new();
    // 索引 0 events.stream (Control): GET /events. S3b: the per-viewer console-free feed
    // (the stream is mounted on the hub entry's own router; the local entry mounts the same
    // engine self-only at `http/events_local.rs`).
    let id = c36_route_id("events.stream");
    router = if C36_MOUNTED[0] {
        // N6 -> S3b: the real handler; the placeholder arm below stays as the rollback face.
        router.route("/events", get(super::events::events_stream_handler))
    } else {
        router.route(
            "/events",
            get(move |_: axum::extract::State<DoorState>| async move {
                entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(id))
            }),
        )
    };
    // 索引 1 terminal.stream (Target): GET /terminal/:device/:session/stream.
    // 路径参数行: 真 handler 以 Path 提取两个实例段.
    let id = c36_route_id("terminal.stream");
    router = if C36_MOUNTED[1] {
        // N8: the real handler; the placeholder arm below stays as the rollback face.
        router.route(
            "/terminal/:device/:session/stream",
            get(super::terminal::terminal_stream_handler),
        )
    } else {
        router.route(
            "/terminal/:device/:session/stream",
            get(move |_: axum::extract::State<DoorState>| async move {
                entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(id))
            }),
        )
    };
    router.with_state(state)
}

/// `GET /health` at the hub entry: the entry's own health plus the role/scope facts the
/// deployment and the page read. Control-fact fields (`devices`, `features`, capacity) join
/// when the control role is wired; this function never reports a fact the hub does not serve.
async fn health(axum::extract::State(state): axum::extract::State<DoorState>) -> Response {
    let facts = match state.control.as_ref() {
        Some(control) => summrise_control::serve::health_facts(control),
        None => summrise_control::serve::HealthFacts::absent(),
    };
    axum::Json(serde_json::json!({
        "status": "ok",
        "entry": true,
        "version": state.version.as_ref(),
        "uptime_s": state.started.elapsed().as_secs(),
        "role": state.role.as_str(),
        "scope": "hub",
        "devices": facts.devices,
        "online": facts.online,
        "control_pending": facts.control_pending,
        "control_stuck": facts.control_stuck,
        "features": facts.features,
    }))
    .into_response()
}

/// `GET /session` when the entry has no auth state: the signed-out shape with the hub scope.
async fn session() -> Response {
    axum::Json(serde_json::json!({
        "authenticated": false,
        "via": "entry",
        "scope": "hub",
    }))
    .into_response()
}

/// The matrix's one demultiplexer: classify, then answer the row's closed disposition.
///
/// Control rows are mounted by the hub entry's control router (in-process, behind the entry's
/// cookie/assertion gate); until that mount arms a row the fallback answers the closed 501 the
/// matrix names. The three MCP rows are served here by `entry::mcp`, **by id before class**:
/// `mcp.aggregate` is a Control-class row in the matrix while `mcp.proxy`/`mcp.device` are
/// Target-class, and none of them is ever relayed to a console link, the S1 browser relay or a
/// mesh control door: the entry is never a proxy to another device's control plane.
async fn dispatch_with(state: DoorState, request: Request<axum::body::Body>) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    match routes::classify(&method, &path) {
        Err(RouteError::PathInvalid) => {
            entry_error(StatusCode::BAD_REQUEST, "entry_path_invalid", None)
        }
        Err(RouteError::Unknown) => entry_error(StatusCode::NOT_FOUND, "entry_route_unknown", None),
        Ok(classified) => {
            if super::reads::is_read_route(classified.id.as_str()) {
                return super::reads::handle(&state, &classified, request).await;
            }
            if matches!(
                classified.id.as_str(),
                "mcp.aggregate" | "mcp.proxy" | "mcp.device"
            ) {
                return mcp_dispatch(&state, &classified, &path, request).await;
            }
            match classified.class {
                RouteClass::Control | RouteClass::Target | RouteClass::Enroll => entry_error(
                    StatusCode::NOT_IMPLEMENTED,
                    "entry_not_routed",
                    Some(classified.id),
                ),
                // A local row is mounted by `local_router` or by C3-1's routers; if one reaches the
                // fallback, the mount and the matrix disagree, and the closed answer stays the
                // matrix's: known, not served here.
                RouteClass::Local => entry_error(
                    StatusCode::NOT_IMPLEMENTED,
                    "entry_not_routed",
                    Some(classified.id),
                ),
            }
        }
    }
}

/// Dispatch one MCP row (`mcp.aggregate`, `mcp.proxy`, `mcp.device`) to the shared MCP door
/// state. The row id decides, never the matrix class; a state-less fixture still gets the closed
/// role/control gate, never a fallback relay.
async fn mcp_dispatch(
    state: &DoorState,
    classified: &routes::Classified,
    path: &str,
    request: Request<axum::body::Body>,
) -> Response {
    let Some(mcp) = state.mcp.as_deref() else {
        return super::mcp::wiring::gate_without_state(state.role);
    };
    match classified.id.as_str() {
        "mcp.aggregate" => super::mcp::aggregate::handle(mcp, request).await,
        "mcp.proxy" => super::mcp::proxy::handle(mcp, request).await,
        "mcp.device" => {
            let device_id = path.strip_prefix("/mcp/").unwrap_or_default();
            super::mcp::standard::handle(mcp, device_id, request).await
        }
        _ => entry_error(
            StatusCode::NOT_IMPLEMENTED,
            "entry_not_routed",
            Some(classified.id),
        ),
    }
}

/// The one error writer of the door: a closed code, the matrix id or nothing, and the status.
///
/// It never carries the request path, a header value or a secret - only what the matrix already
/// knows.
pub(crate) fn entry_error(
    status: StatusCode,
    code: &'static str,
    route: Option<RouteId>,
) -> Response {
    let mut body = serde_json::Map::new();
    body.insert("error".to_owned(), Value::String(code.to_owned()));
    if let Some(route) = route {
        body.insert("route".to_owned(), Value::String(route.as_str().to_owned()));
    }
    body.insert("status".to_owned(), Value::from(status.as_u16()));
    let mut response = (status, axum::Json(Value::Object(body))).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The browser hardening every public answer carries.
///
/// The page is the entry's own origin and nothing else: it is never framed, never sniffed as
/// another type, never sends its origin to a third party, and its CSP forbids framing, a foreign
/// base, a plugin and a form post to another origin while leaving the page's own scripts and
/// styles alone (a full script policy would be a page change, which S5 owns).
async fn security_headers(request: Request<axum::body::Body>, next: middleware::Next) -> Response {
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    headers.insert(
        header::HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'",
        ),
    );
    response
}

/// `cache-control: no-store` on every public answer, the page's icon included.
async fn no_store(request: Request<axum::body::Body>, next: middleware::Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// A running entry door.
#[derive(Debug)]
pub struct EntryDoor {
    /// The address actually bound (a configured port 0 becomes a real port).
    ///
    /// Read by the door's tests, which connect to it; production only logs it from `serve`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub address: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for EntryDoor {
    fn drop(&mut self) {
        // The door lives exactly as long as its owner's serve loop; dropping the handle stops the
        // listener rather than leaving it accepting after the caller is gone.
        self.task.abort();
    }
}

/// Bind and serve the loopback HTTP hub entry, returning the address and the accept task.
///
/// The listener binds the configured loopback address only (the config refuses a non-loopback
/// value before this point; the defense-in-depth check above repeats it). Each accepted
/// connection is handed to hyper with the router and the per-connection peer address; TLS is the
/// deployment's reverse proxy's, never the entry's.
pub(crate) async fn serve(bind: SocketAddr, router: Router) -> Result<EntryDoor, EntryError> {
    let listener = TcpListener::bind(bind)
        .await
        .map_err(|source| EntryError::Bind {
            address: bind,
            source,
        })?;
    let address = listener.local_addr().map_err(|source| EntryError::Bind {
        address: bind,
        source,
    })?;
    eprintln!("summrise-device: hub entry listening on http://{address}");
    let task = tokio::spawn(async move {
        loop {
            let (tcp, peer) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    // A transient accept error (a file-descriptor limit, a reset) is not a reason
                    // to stop being a door; a permanent one keeps failing and keeps logging.
                    eprintln!("summrise-device: hub entry accept error: {error}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    continue;
                }
            };
            // The peer address is per connection, so the extension is layered per connection; a
            // request can never name its own address.
            let service = router.clone().layer(Extension(ConnectInfo(peer)));
            tokio::spawn(async move {
                let connection = hyper::server::conn::http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(HEADER_READ_TIMEOUT)
                    .serve_connection(TokioIo::new(tcp), TowerToHyperService::new(service))
                    .with_upgrades();
                if let Err(error) = connection.await {
                    eprintln!("summrise-device: hub entry connection error: {error}");
                }
            });
        }
    });
    Ok(EntryDoor { address, task })
}

#[cfg(test)]
mod tests;
