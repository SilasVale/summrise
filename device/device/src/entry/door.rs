//! The public router and its TLS listener.
//!
//! The router is the static page, `/entry/identity`, the two entry-local probes and the matrix
//! demultiplexer - and, unless `SUMMRISE_P5_ENTRY=0` disables it, the browser call door
//! `/entry/mcp`.
//! Nothing else: no loopback route is ever merged into it. The listener accepts TLS, then hands
//! each connection to hyper with the router; a plaintext connection fails the handshake and is
//! dropped without an HTTP answer.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, Extension, Path, State};
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use base64::Engine as _;
use hyper::body::Incoming;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use rustls::ServerConfig;
use serde_json::{json, Value};
use summrise_console_page::{static_router, StaticPage};
use summrise_mesh::Identity;
use summrise_protocol::{EntryCall, ENTRY_OP_HTTP_REQUEST, MAX_ENTRY_HTTP_REPLY_BYTES};
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;

use super::auth::{self, assertion_text, random_hex, CookieJar, EntryAuth};
use super::identity;
use super::routes::{self, RouteClass, RouteError, RouteId};
use super::upstream::{self, UpstreamError};
use super::EntryError;

/// How long a client may take to finish the TLS handshake.
const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a client may take to send its request head: a peer that opens a connection and
/// says nothing must not hold a task for ever.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Everything the public router's handlers and layers read.
#[derive(Clone)]
pub struct DoorState {
    /// The secret-free page the door serves.
    pub page: Arc<StaticPage>,
    /// This device's mesh identity, the signer of `/entry/identity`.
    pub identity: Arc<Identity>,
    /// SHA-256 of the leaf certificate's SubjectPublicKeyInfo.
    pub spki_sha256: [u8; 32],
    /// The `Host` values the door answers.
    pub allowed_hosts: Arc<Vec<String>>,
    /// The one peer whose forwarded identity headers are believed.
    pub trusted_proxy: Option<std::net::IpAddr>,
    /// This build's version, as `/health` reports it.
    pub version: Arc<str>,
    /// When the door started, so `/health` can report an uptime.
    pub started: std::time::Instant,
    /// The browser call door, when it is enabled (the default; `SUMMRISE_P5_ENTRY=0`
    /// disables) and its facts exist.
    pub browser: Option<Arc<super::browser::BrowserEntry>>,
    /// The C3-3 browser authentication, when this entry has a control plane to ask.
    ///
    /// `None` is C3-2's door: the page is served, the sign-in routes are not mounted, and
    /// `/session` answers the signed-out shape without reading a cookie.
    pub auth: Option<Arc<EntryAuth>>,
    /// The audit log the C3-4 relay writes its one ingress row per upstream attempt to.
    pub audit: Arc<crate::mcp::Audit>,
    /// The C3_6 streaming feeds, keyed by route plus instance parameters (N5).
    pub feeds: Arc<StreamRegistry>,
    /// The process-wide viewer cap every feed shares (N3 stream's `ViewerCaps`).
    pub viewer_caps: Arc<super::stream::ViewerCaps>,
    /// The terminal stream's mesh opener (C5a-S3), when a wiring provides one.
    ///
    /// `None` is the transition default: the terminal handler falls back to the
    /// console `stream_open` byte-for-byte. Production construction waits on S2
    /// (device-addressed route lookup + dial credential material); until then
    /// this seam stays unwired in the real door and exercised by fixtures.
    pub terminal_streams: Option<Arc<dyn super::upstream::TerminalStreamOpener>>,
}

/// One feed's registry key: the matrix row plus its instance parameters.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[allow(dead_code)] // door 面临时豁免 (N5): 键变体仅测试构造, 摘除随真 handler 落码
pub(crate) enum FeedKey {
    /// `GET /events` (events.stream, Control).
    Events,
    /// `GET /ops/frames` (ops.frames, Target).
    OpsFrames,
    /// `GET /terminal/:device/:session/stream` (terminal.stream, Target).
    Terminal {
        /// The device the terminal session belongs to.
        device: String,
        /// The terminal session's id.
        session: String,
    },
    // activity.shot 不入注册表: 一元中继无 feed (N9 行契约).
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

/// The public router: the page, the identity document, the entry-local probes, the matrix
/// demultiplexer, and the guards in front of all of them.
pub(crate) fn public_router(state: DoorState) -> Router {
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
const C36_MOUNTED: [bool; 4] = [true, true, true, true];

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
    // 索引 0 events.stream (Control): GET /events.
    let id = c36_route_id("events.stream");
    router = if C36_MOUNTED[0] {
        // N6: the real handler; the placeholder arm below stays as the rollback face.
        router.route("/events", get(super::events::events_stream_handler))
    } else {
        router.route(
            "/events",
            get(move |_: axum::extract::State<DoorState>| async move {
                entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(id))
            }),
        )
    };
    // 索引 1 ops.frames (Target): GET /ops/frames.
    let id = c36_route_id("ops.frames");
    router = if C36_MOUNTED[1] {
        // N7: the real WebSocket handler; the placeholder arm below stays as the rollback face.
        router.route("/ops/frames", get(super::frames::ops_frames_ws))
    } else {
        router.route(
            "/ops/frames",
            get(move |_: axum::extract::State<DoorState>| async move {
                entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(id))
            }),
        )
    };
    // 索引 2 terminal.stream (Target): GET /terminal/:device/:session/stream.
    // 路径参数行: 真 handler 以 Path 提取两个实例段.
    let id = c36_route_id("terminal.stream");
    router = if C36_MOUNTED[2] {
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
    // 索引 3 activity.shot (Target): GET /activity/shot/:device/:id.
    let id = c36_route_id("activity.shot");
    router = if C36_MOUNTED[3] {
        // N9: the real unary relay; the placeholder arm below stays as the rollback face.
        router.route("/activity/shot/:device/:id", get(activity_shot_handler))
    } else {
        router.route(
            "/activity/shot/:device/:id",
            get(move |_: axum::extract::State<DoorState>| async move {
                entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(id))
            }),
        )
    };
    router.with_state(state)
}

/// `GET /health`: the entry's own health, with the upstream facts joining in C3-4.
async fn health(axum::extract::State(state): axum::extract::State<DoorState>) -> Response {
    axum::Json(serde_json::json!({
        "status": "ok",
        "entry": true,
        "version": state.version.as_ref(),
        "uptime_s": state.started.elapsed().as_secs(),
        "control_plane": { "configured": false },
    }))
    .into_response()
}

/// `GET /session`: unauthenticated at the entry until C3-3 (the shape the page already reads,
/// `api.ts:4-12`).
async fn session() -> Response {
    axum::Json(serde_json::json!({
        "authenticated": false,
        "via": "entry",
        "access": { "configured": false, "header": false },
    }))
    .into_response()
}

/// `GET /activity/shot/:device/:id`: relay one unary screen capture through `http.request`.
///
/// The gate order is the entry's: no auth state is the closed 501 (an unconfigured door never
/// relays), an instance segment that could smuggle a separator is the closed 400, a missing or
/// bad assertion is the closed 401 - all before any upstream call. The one upstream call carries
/// the ten-field `entry.request.v1` body and forwards no browser header: the assertion travels in
/// its own field, and a shot is a read.
async fn activity_shot_handler(
    State(state): State<DoorState>,
    Path((device, id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let route = c36_route_id("activity.shot");
    let Some(auth) = state.auth.clone() else {
        return entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(route));
    };
    if !path_segment_ok(&device) || !path_segment_ok(&id) {
        return entry_error(StatusCode::BAD_REQUEST, "entry_path_invalid", Some(route));
    }
    let Some(cookie) = CookieJar::from_headers(&headers).assertion else {
        return entry_error(StatusCode::UNAUTHORIZED, "entry_auth_required", Some(route));
    };
    // The assertion binds the concrete instance path, never the matrix template.
    let path = format!("/activity/shot/{device}/{id}");
    if let Err(error) = auth.verify(&cookie, "GET", &path, None) {
        return super::auth::auth_error(error);
    }
    let Ok(assertion) = assertion_text(&cookie) else {
        return entry_error(StatusCode::UNAUTHORIZED, "entry_auth_required", Some(route));
    };
    let inner = json!({
        "schema": "entry.request.v1", "method": "GET", "route": route.as_str(),
        "path": path, "query": Value::Null, "headers": {},
        "body_b64": Value::Null, "assertion": assertion,
        "entry_device": state.identity.public_hex(),
        "request_id": random_hex(16),
    });
    let call = EntryCall::new(ENTRY_OP_HTTP_REQUEST, inner);
    let (status, code) = match upstream::http_request(auth.control.as_ref(), call.body).await {
        Ok(reply) if reply.ok => {
            return match shot_reply(&reply.body) {
                Ok(answer) => answer,
                Err(code) => entry_error(StatusCode::BAD_GATEWAY, code, Some(route)),
            }
        }
        Ok(_) => (StatusCode::BAD_GATEWAY, "entry_upstream_refused"),
        Err(UpstreamError::Unavailable) => (
            StatusCode::SERVICE_UNAVAILABLE,
            "entry_upstream_unavailable",
        ),
        Err(UpstreamError::Timeout) => (StatusCode::GATEWAY_TIMEOUT, "entry_upstream_timeout"),
        Err(UpstreamError::Refused(_)) => (StatusCode::BAD_GATEWAY, "entry_upstream_refused"),
        Err(UpstreamError::Malformed) => (StatusCode::BAD_GATEWAY, "entry_upstream_malformed"),
    };
    entry_error(status, code, Some(route))
}

/// Whether one instance segment is a plain path segment.
///
/// The mounted route bypasses the matrix's strict path rule, so the two `:param` segments are
/// held to its core shape here: non-empty, no separator (a decoded `%2F` is one), no control byte.
fn path_segment_ok(segment: &str) -> bool {
    !segment.is_empty() && !segment.contains('/') && !segment.chars().any(char::is_control)
}

/// Parse one `entry.reply.v1` into the browser answer, or the closed code that refuses it whole.
///
/// A truncated answer is refused, never delivered: half a PNG is not a picture.
fn shot_reply(reply: &Value) -> Result<Response, &'static str> {
    const MALFORMED: &str = "entry_upstream_malformed";
    let object = reply
        .as_object()
        .filter(|o| o.len() == 5 && o["schema"] == "entry.reply.v1" && o["truncated"].is_boolean())
        .ok_or(MALFORMED)?;
    let code = object["status"].as_u64().ok_or(MALFORMED)?;
    let status =
        StatusCode::from_u16(u16::try_from(code).map_err(|_| MALFORMED)?).map_err(|_| MALFORMED)?;
    let headers = object["headers"].as_object().ok_or(MALFORMED)?;
    let encoded = object["body_b64"].as_str().ok_or(MALFORMED)?;
    let body = crate::mcp::BASE64.decode(encoded).map_err(|_| MALFORMED)?;
    let carried = headers.get("content-length");
    let length = carried.and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()));
    if body.len() > MAX_ENTRY_HTTP_REPLY_BYTES
        || (carried.is_some() && length != Some(body.len() as u64))
    {
        return Err(MALFORMED);
    }
    if object["truncated"].as_bool() == Some(true) {
        return Err("entry_upstream_truncated");
    }
    let value = |name: &str| headers.get(name).and_then(Value::as_str);
    let mut answer = Response::builder()
        .status(status)
        .header(header::CONTENT_LENGTH, body.len());
    answer = answer.header(
        header::CONTENT_TYPE,
        value("content-type").unwrap_or("application/octet-stream"),
    );
    if let Some(cache_control) = value("cache-control") {
        answer = answer.header(header::CACHE_CONTROL, cache_control);
    }
    let answer = answer.body(axum::body::Body::from(body));
    answer.map_err(|_| MALFORMED)
}

/// The matrix's one demultiplexer: classify, then answer the row's closed disposition.
///
/// Control rows in slice C3-4 relay through [`super::proxy`] to the control plane's door —
/// behind the `ControlPlane` seam, whose transport the matrix does not name (the console
/// channel in the M3a transition; the mesh control door when the console handlers retire,
/// C5b M3b) — when this door has an auth state: the classification gate, with the auth gate
/// right behind it (`auth=None` keeps the closed 501, so no unauthenticated relay is ever
/// possible; T6). Every other row answers byte-identically to before C3-4: Target and
/// later-slice Control rows 501, the refused row 403, a local row that reaches the fallback
/// (mount and matrix disagreeing) 501.
async fn dispatch_with(state: DoorState, request: Request<axum::body::Body>) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    match routes::classify(&method, &path) {
        Err(RouteError::PathInvalid) => {
            entry_error(StatusCode::BAD_REQUEST, "entry_path_invalid", None)
        }
        Err(RouteError::Unknown) => entry_error(StatusCode::NOT_FOUND, "entry_route_unknown", None),
        Ok(classified)
            if classified.class.is_control() && classified.slice == routes::Slice::C3_4 =>
        {
            match &state.auth {
                Some(auth) => {
                    let entry_device = state.identity.public_hex();
                    super::proxy::handle(auth, &state.audit, &entry_device, classified.id, request)
                        .await
                }
                None => entry_error(
                    StatusCode::NOT_IMPLEMENTED,
                    "entry_not_routed",
                    Some(classified.id),
                ),
            }
        }
        Ok(classified)
            if classified.class == RouteClass::Target
                && matches!(classified.id.as_str(), "mcp.proxy" | "mcp.device") =>
        {
            // The two MCP rows run entry -> mesh -> target through the same relay state the
            // browser door uses. Without that state (the browser-entry facts are not armed)
            // the row keeps its closed 501: a half-armed relay is worse than none.
            match &state.browser {
                Some(entry) => super::browser::target_handle(entry, classified.id, request).await,
                None => entry_error(
                    StatusCode::NOT_IMPLEMENTED,
                    "entry_not_routed",
                    Some(classified.id),
                ),
            }
        }
        Ok(classified) => match classified.class {
            RouteClass::Control | RouteClass::Target => entry_error(
                StatusCode::NOT_IMPLEMENTED,
                "entry_not_routed",
                Some(classified.id),
            ),
            RouteClass::Refused => entry_error(
                StatusCode::FORBIDDEN,
                "entry_route_refused",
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
        },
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

/// `cache-control: no-store` on every public answer except the shot relay's own.
///
/// Only `/activity/shot/` may keep a cache policy it set (the console's `private, max-age=60`);
/// every other answer - the page's icon included, which asks for a public max-age - stays
/// no-store, exactly as before.
async fn no_store(request: Request<axum::body::Body>, next: middleware::Next) -> Response {
    let shot = request.uri().path().starts_with("/activity/shot/");
    let mut response = next.run(request).await;
    if !shot || !response.headers().contains_key(header::CACHE_CONTROL) {
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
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

/// Bind and serve the TLS door, returning the address and the accept task.
pub(crate) async fn serve(
    bind: SocketAddr,
    tls: Arc<ServerConfig>,
    router: Router,
) -> Result<EntryDoor, EntryError> {
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .map_err(|source| EntryError::Bind {
            address: bind,
            source,
        })?;
    let address = listener.local_addr().map_err(|source| EntryError::Bind {
        address: bind,
        source,
    })?;
    let acceptor = TlsAcceptor::from(tls);
    eprintln!("summrise-device: entry door listening on https://{address}");
    let task = tokio::spawn(async move {
        loop {
            let (tcp, peer) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(error) => {
                    // A transient accept error (a file-descriptor limit, a reset) is not a reason
                    // to stop being a door; a permanent one keeps failing and keeps logging.
                    eprintln!("summrise-device: entry accept error: {error}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                    continue;
                }
            };
            let acceptor = acceptor.clone();
            // The peer address is per connection, so the extension is layered per connection; a
            // request can never name its own address.
            let service = router
                .clone()
                .layer(Extension(ConnectInfo(peer)))
                .map_request(|request: Request<Incoming>| request.map(axum::body::Body::new));
            tokio::spawn(async move {
                let Ok(Ok(tls)) =
                    tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await
                else {
                    // Plaintext, a wrong protocol, a client that gave up or one that never
                    // finished the handshake: there is no HTTP answer to give on a connection
                    // that never became TLS.
                    return;
                };
                let connection = hyper::server::conn::http1::Builder::new()
                    .timer(TokioTimer::new())
                    .header_read_timeout(HEADER_READ_TIMEOUT)
                    .serve_connection(TokioIo::new(tls), TowerToHyperService::new(service))
                    .with_upgrades();
                if let Err(error) = connection.await {
                    eprintln!("summrise-device: entry connection error: {error}");
                }
            });
        }
    });
    Ok(EntryDoor { address, task })
}

#[cfg(test)]
mod tests;
