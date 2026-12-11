//! The public router and its TLS listener.
//!
//! The router is the static page, `/entry/identity`, the two entry-local probes and the matrix
//! demultiplexer - and, when `SUMMRISE_P5_ENTRY=1` arms it, the browser call door `/entry/mcp`.
//! Nothing else: no loopback route is ever merged into it. The listener accepts TLS, then hands
//! each connection to hyper with the router; a plaintext connection fails the handshake and is
//! dropped without an HTTP answer.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{ConnectInfo, Extension};
use axum::http::{header, HeaderValue, Request, StatusCode};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use hyper::body::Incoming;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use rustls::ServerConfig;
use serde_json::Value;
use summrise_console_page::{static_router, StaticPage};
use summrise_mesh::Identity;
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;

use super::auth::{self, EntryAuth};
use super::identity;
use super::routes::{self, RouteClass, RouteError, RouteId};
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
    /// The browser call door, when `SUMMRISE_P5_ENTRY=1` and its facts exist.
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
    // The browser call door is a separate opt-in router, mounted beside the matrix like the page
    // and identity routers: with the flag off it is not there at all.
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
const C36_MOUNTED: [bool; 4] = [true, true, true, false];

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
        router.route(
            "/activity/shot/:device/:id",
            get(move |_: axum::extract::State<DoorState>| async move {
                entry_error(StatusCode::NOT_IMPLEMENTED, "entry_not_routed", Some(id))
            }),
        )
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

/// The matrix's one demultiplexer: classify, then answer the row's closed disposition.
///
/// Control rows in slice C3-4 relay through [`super::proxy`] when this door has an auth state -
/// the classification gate, with the auth gate right behind it (`auth=None` keeps the closed 501,
/// so no unauthenticated relay is ever possible; T6). Every other row answers byte-identically to
/// before C3-4: Target and later-slice Control rows 501, the refused row 403, a local row that
/// reaches the fallback (mount and matrix disagreeing) 501.
async fn dispatch_with(state: DoorState, request: Request<axum::body::Body>) -> Response {
    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    match routes::classify(&method, &path) {
        Err(RouteError::PathInvalid) => {
            entry_error(StatusCode::BAD_REQUEST, "entry_path_invalid", None)
        }
        Err(RouteError::Unknown) => entry_error(StatusCode::NOT_FOUND, "entry_route_unknown", None),
        Ok(classified)
            if classified.class == RouteClass::Control
                && classified.slice == routes::Slice::C3_4 =>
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

/// `cache-control: no-store` on every public answer: nothing here is cacheable.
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
mod tests {
    use std::net::IpAddr;

    use axum::body::Body;
    use axum::http::{HeaderMap, StatusCode};
    use serde_json::Value;

    use super::*;
    use crate::entry::stream::{RelayLimits, StreamEnd, ViewerCaps};
    use crate::entry::{
        headers as header_rules, identity, serve_entry, test_support, tls, EntryConfig, EntryError,
    };

    /// A loopback port nothing is listening on right now.
    fn free_port() -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        listener.local_addr().expect("an address").port()
    }

    /// **THE FLAG-OFF PROCESS IS UNCHANGED.** No certificate is read (the path does not exist), no
    /// listener is created: `serve_entry` answers `None`.
    #[tokio::test]
    async fn an_unconfigured_door_reads_nothing_and_binds_nothing() {
        let dir = test_support::temp_dir("off");
        let mut config = test_support::config(&dir);
        config.entry = EntryConfig {
            tls_cert_file: Some(dir.join("missing.pem")),
            ..EntryConfig::default()
        };
        let door = serve_entry(&config).await.expect("off is not an error");
        assert!(door.is_none(), "no public_bind, no door");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **A HALF-CONFIGURED DOOR IS REFUSED BEFORE IT BINDS.** The operator asked for a public
    /// listener; silently serving only the loopback API would be the wrong half.
    #[tokio::test]
    async fn the_door_does_not_start_without_a_certificate_and_key() {
        let dir = test_support::temp_dir("half-door");
        let port = free_port();
        let mut config = test_support::config(&dir);
        config.entry.public_bind = Some(SocketAddr::from(([127, 0, 0, 1], port)));
        let error = serve_entry(&config)
            .await
            .expect_err("a half door is refused");
        assert!(matches!(error, EntryError::MissingCertificate), "{error:?}");
        // Nothing was bound: the port is still free for a real listener.
        let probe =
            std::net::TcpListener::bind(("127.0.0.1", port)).expect("nothing bound the port");
        drop(probe);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A door with a certificate and key but no Host allowlist is refused too: without it the
    /// DNS-rebinding guard would be absent.
    #[tokio::test]
    async fn the_door_does_not_start_without_allowed_hosts() {
        let dir = test_support::temp_dir("no-hosts");
        let (cert, key) = test_support::write_fixtures(&dir);
        let mut config = test_support::config(&dir);
        config.entry = EntryConfig {
            public_bind: Some("127.0.0.1:0".parse().expect("an address")),
            tls_cert_file: Some(cert),
            tls_key_file: Some(key),
            ..EntryConfig::default()
        };
        let error = serve_entry(&config)
            .await
            .expect_err("a door with no Host allowlist is refused");
        assert!(matches!(error, EntryError::MissingHosts), "{error:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The whole configuration path: a `Config` with entry facts starts the real door, and it
    /// answers over TLS.
    /// The key file is a credential: a mode others can read is a startup refusal.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_insecure_key_file_is_refused_at_startup() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_support::temp_dir("key-mode");
        let (cert, key) = test_support::write_fixtures(&dir);
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644))
            .expect("the widened mode");
        assert!(matches!(
            tls::load(&cert, &key),
            Err(tls::TlsError::InsecureKey { .. })
        ));
    }

    /// Browser hardening rides every answer, refusals included.
    #[tokio::test]
    async fn every_entry_answer_carries_the_security_headers() {
        let door = test_support::start().await;
        for path in ["/", "/nope"] {
            let answer =
                test_support::https(door.address, &test_support::get("localhost", path)).await;
            assert_eq!(
                test_support::header(&answer, "x-frame-options"),
                Some("DENY")
            );
            assert_eq!(
                test_support::header(&answer, "x-content-type-options"),
                Some("nosniff")
            );
            assert_eq!(
                test_support::header(&answer, "referrer-policy"),
                Some("no-referrer")
            );
            assert!(test_support::header(&answer, "content-security-policy")
                .expect("a CSP")
                .contains("frame-ancestors 'none'"));
        }
    }

    #[tokio::test]
    async fn a_configured_door_starts_and_serves() {
        let dir = test_support::temp_dir("served");
        let (cert, key) = test_support::write_fixtures(&dir);
        let mut config = test_support::config(&dir);
        config.entry = EntryConfig {
            public_bind: Some("127.0.0.1:0".parse().expect("an address")),
            tls_cert_file: Some(cert),
            tls_key_file: Some(key),
            allowed_hosts: vec!["localhost".to_owned()],
            ..EntryConfig::default()
        };
        let door = serve_entry(&config)
            .await
            .expect("the door starts")
            .expect("the door is configured");
        let answer = test_support::https(door.address, &test_support::get("localhost", "/")).await;
        assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **THE HOST ALLOWLIST IS THE DNS-REBINDING GUARD.** Only an allowed `Host` reaches a
    /// handler; the port is not part of the name and the case is folded, but a suffix is not a
    /// match.
    #[tokio::test]
    async fn a_host_outside_the_allowlist_is_refused_with_421() {
        let door = test_support::start().await;
        for host in ["localhost", "LOCALHOST:7738"] {
            let answer = test_support::https(door.address, &test_support::get(host, "/")).await;
            assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK", "{host}");
        }
        for host in ["evil.example", "localhost.evil"] {
            let answer = test_support::https(door.address, &test_support::get(host, "/")).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 421 Misdirected Request",
                "{host}"
            );
        }
    }

    /// **THE DOCUMENT IS THE DEVICE'S SIGNATURE OVER THE TLS SESSION'S KEY.** The signature
    /// verifies with the device identity and the pinned SPKI digest is the fixture certificate's.
    #[tokio::test]
    async fn the_identity_document_verifies_against_the_device_key() {
        let door = test_support::start().await;
        let nonce = "ab".repeat(16);
        let answer = test_support::https(
            door.address,
            &test_support::get("localhost", &format!("/entry/identity?nonce={nonce}")),
        )
        .await;
        assert_eq!(test_support::status(&answer), "HTTP/1.1 200 OK");
        let lower = answer.to_ascii_lowercase();
        assert!(!lower.contains("\r\nserver:"), "no Server header");
        assert!(lower.contains("cache-control: no-store"));
        let document: Value =
            serde_json::from_str(test_support::body(&answer)).expect("the document is JSON");
        assert_eq!(document["schema"], "entry.identity.v1");
        assert_eq!(document["device_id"], door.identity.public_hex());
        assert_eq!(document["tls"]["mode"], "direct");
        assert_eq!(
            document["tls"]["spki_sha256"],
            test_support::FIXTURE_SPKI_SHA256
        );
        assert_eq!(document["host"], "localhost");
        assert_eq!(document["nonce"], nonce);
        let canonical = identity::canonical_message(
            document["device_id"].as_str().expect("device id"),
            "direct",
            document["tls"]["spki_sha256"].as_str(),
            "localhost",
            &nonce,
            document["issued_at_ms"].as_u64().expect("a timestamp"),
        );
        let signature: [u8; 64] =
            summrise_mesh::keys::hex_decode(document["signature"].as_str().expect("a signature"))
                .expect("hex")
                .try_into()
                .expect("an Ed25519 signature is 64 bytes");
        door.identity
            .verify(canonical.as_bytes(), &signature)
            .expect("the device signed the document");
    }

    /// **THE NONCE IS THE CALLER'S AND IS BOUNDED.** Missing, non-hex, too short, too long, upper
    /// case and repeated are all refused with one closed code, never echoed.
    #[tokio::test]
    async fn the_identity_document_refuses_a_missing_or_unbounded_nonce() {
        let door = test_support::start().await;
        let valid = "ab".repeat(16);
        let cases = [
            ("/entry/identity".to_owned(), "nonce_required"),
            ("/entry/identity?nonce=".to_owned(), "nonce_invalid"),
            (
                format!("/entry/identity?nonce={}", "a".repeat(31)),
                "nonce_invalid",
            ),
            (
                format!("/entry/identity?nonce={}", "a".repeat(129)),
                "nonce_invalid",
            ),
            (
                format!("/entry/identity?nonce={}", "A".repeat(32)),
                "nonce_invalid",
            ),
            (
                format!("/entry/identity?nonce={valid}&nonce={valid}"),
                "nonce_invalid",
            ),
        ];
        for (path, code) in cases {
            let answer =
                test_support::https(door.address, &test_support::get("localhost", &path)).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 400 Bad Request",
                "{path}"
            );
            assert!(
                test_support::body(&answer).contains(code),
                "{path}: {}",
                test_support::body(&answer)
            );
        }
    }

    /// **THE PAGE DIRECTORY OVERRIDE KEEPS ITS CONTRACT.** A configured directory is served; an
    /// unreadable one is a 500, never a silent fallback to the embedded page.
    #[tokio::test]
    async fn a_page_dir_override_is_served_and_an_unreadable_dir_is_an_error() {
        let dir = test_support::temp_dir("page-dir");
        std::fs::write(dir.join("index.html"), "CUSTOM-PAGE").expect("the custom page");
        let page = Arc::new(StaticPage::new("", "").with_page_dir(Some(dir.clone())));
        let answer = static_router(page)
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(axum::body::Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the static router answers");
        assert_eq!(answer.status(), StatusCode::OK);
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX)
            .await
            .expect("a body");
        assert_eq!(&body[..], b"CUSTOM-PAGE");

        let missing =
            Arc::new(StaticPage::new("", "").with_page_dir(Some(dir.join("does-not-exist"))));
        let answer = static_router(missing)
            .oneshot(
                Request::builder()
                    .uri("/")
                    .body(axum::body::Body::empty())
                    .expect("a request"),
            )
            .await
            .expect("the static router answers");
        assert_eq!(
            answer.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "an unreadable directory is an error, not a fallback"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// **NO DEVICE API IS PUBLIC.** The loopback API's names are not routes on the public door:
    /// unknown ones are the closed 404, and the two that are matrix rows now (`/mcp`,
    /// `/ops/frames`) answer their row's 501 - never a device API answer. The panel token's only
    /// carrier (its meta tag) is never rendered.
    #[tokio::test]
    async fn the_public_router_serves_no_device_api_route() {
        let door = test_support::start().await;
        for path in ["/api/state", "/api/health", "/panel"] {
            let answer =
                test_support::https(door.address, &test_support::get("localhost", path)).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 404 Not Found",
                "{path}"
            );
        }
        // N7 mounted `GET /ops/frames`: its 501 with `auth=None` is still asserted by
        // `c36_placeholders_still_answer_501`, its gate faces by `entry::frames`.
        for (method, path, route) in [("POST", "/mcp", "mcp.proxy")] {
            let answer = ask(&door, method, path, "").await;
            assert_eq!(status_code(&answer), 501, "{path}");
            assert_eq!(json_body(&answer)["route"], route, "{path}");
        }
        let page = test_support::https(door.address, &test_support::get("localhost", "/")).await;
        assert!(
            !page.contains("summrise-panel"),
            "the panel token is served only by the loopback page"
        );
    }

    /// **THE PUBLIC ROUTES AND THE LOOPBACK ROUTES SHARE EXACTLY ONE NAME, AND IT IS THE PAGE.**
    /// `/` is the React page on the public door and the panel on the loopback one; the public
    /// handler is the page's, proven by its version stamp and by the panel token's absence.
    #[tokio::test]
    async fn the_public_door_never_reaches_a_loopback_handler() {
        let door = test_support::start().await;
        let page = test_support::https(door.address, &test_support::get("localhost", "/")).await;
        assert_eq!(test_support::status(&page), "HTTP/1.1 200 OK");
        assert!(
            test_support::body(&page).contains("console-version"),
            "the public / is the built React page"
        );
        assert!(
            !test_support::body(&page).contains("summrise-panel"),
            "never the loopback panel"
        );
        for path in ["/panel", "/api/state", "/mcp"] {
            let answer =
                test_support::https(door.address, &test_support::get("localhost", path)).await;
            assert_eq!(
                test_support::status(&answer),
                "HTTP/1.1 404 Not Found",
                "{path}"
            );
        }
        let public = [
            "/",
            "/app",
            "/favicon.ico",
            "/assets/icon.png",
            "/entry/identity",
        ];
        let shared: Vec<&str> = crate::http::LOOPBACK_ROUTES
            .iter()
            .copied()
            .filter(|route| public.contains(route))
            .collect();
        assert_eq!(
            shared,
            vec!["/"],
            "only / is named by both routers, and the public one serves the page there"
        );
    }

    /// The probe answers one line per header, so a test can see exactly what the inner service saw.
    async fn probe(headers: HeaderMap) -> String {
        [
            "x-forwarded-user",
            "x-forwarded-proto",
            "cf-access-jwt-assertion",
            "x-summrise-panel",
            "x-summrise-console-grant",
            "forwarded",
        ]
        .iter()
        .map(|name| {
            format!(
                "{name}={:?}",
                headers.get(*name).and_then(|value| value.to_str().ok())
            )
        })
        .collect::<Vec<_>>()
        .join(";")
    }

    /// One request through the hygiene layer with every identity header set.
    async fn hygiene_request(trusted: Option<IpAddr>, peer: IpAddr) -> String {
        let mut state = test_support::state();
        state.trusted_proxy = trusted;
        let app = Router::new()
            .route("/probe", get(probe))
            .layer(middleware::from_fn_with_state(state, header_rules::hygiene));
        let request = Request::builder()
            .uri("/probe")
            .header("x-forwarded-user", "alice")
            .header("x-forwarded-proto", "https")
            .header("cf-access-jwt-assertion", "jwt")
            .header("x-summrise-panel", "token")
            .header("x-summrise-console-grant", "grant")
            .header("forwarded", "for=1.2.3.4")
            .extension(ConnectInfo(SocketAddr::from((peer, 1234))))
            .body(Body::empty())
            .expect("a request");
        let answer = app.oneshot(request).await.expect("the probe answers");
        String::from_utf8(
            axum::body::to_bytes(answer.into_body(), usize::MAX)
                .await
                .expect("a body")
                .to_vec(),
        )
        .expect("ASCII")
    }

    /// **A CLAIMED IDENTITY IS STRIPPED FROM THE PUBLIC DOOR.** An arbitrary peer gets none of
    /// the proxy headers, whatever it sends.
    #[tokio::test]
    async fn client_identity_headers_are_stripped_from_the_public_door() {
        let answer = hygiene_request(None, IpAddr::from([100, 64, 0, 9])).await;
        for name in [
            "x-forwarded-user",
            "x-forwarded-proto",
            "cf-access-jwt-assertion",
            "x-summrise-panel",
            "x-summrise-console-grant",
            "forwarded",
        ] {
            assert!(
                answer.contains(&format!("{name}=None")),
                "{name} reached the inner service: {answer}"
            );
        }
    }

    /// **ONLY THE CONFIGURED PROXY IS BELIEVED, AND ONLY FOR TWO HEADERS.** The same request from
    /// the trusted address keeps `x-forwarded-user`/`-proto` and still loses the rest.
    #[tokio::test]
    async fn forwarded_identity_is_believed_only_from_the_trusted_proxy() {
        let proxy = IpAddr::from([100, 85, 163, 159]);
        let answer = hygiene_request(Some(proxy), proxy).await;
        assert!(
            answer.contains("x-forwarded-user=Some(\"alice\")"),
            "{answer}"
        );
        assert!(
            answer.contains("x-forwarded-proto=Some(\"https\")"),
            "{answer}"
        );
        for name in [
            "cf-access-jwt-assertion",
            "x-summrise-panel",
            "x-summrise-console-grant",
            "forwarded",
        ] {
            assert!(answer.contains(&format!("{name}=None")), "{answer}");
        }

        // The same headers from a different peer are all dropped.
        let answer = hygiene_request(Some(proxy), IpAddr::from([100, 64, 0, 9])).await;
        assert!(answer.contains("x-forwarded-user=None"), "{answer}");
    }

    /// The status code of a raw HTTP answer.
    fn status_code(answer: &str) -> u16 {
        test_support::status(answer)
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .expect("a status line")
    }

    /// The JSON body of a raw HTTP answer.
    fn json_body(answer: &str) -> Value {
        serde_json::from_str(test_support::body(answer)).expect("a JSON body")
    }

    /// One concrete path for a matrix pattern: every `:name` segment becomes `x`.
    fn concrete(pattern: &str) -> String {
        pattern
            .split('/')
            .map(|segment| {
                if segment.starts_with(':') {
                    "x"
                } else {
                    segment
                }
            })
            .collect::<Vec<_>>()
            .join("/")
    }

    /// One request over TLS against the running door.
    async fn ask(door: &test_support::StartedDoor, method: &str, path: &str, body: &str) -> String {
        test_support::https(
            door.address,
            &test_support::request("localhost", method, path, body),
        )
        .await
    }

    /// **AN UNKNOWN PATH IS A CLOSED 404.** Not a 501 (nothing is known), not a 403 (nothing is
    /// refused), and never a device-local handler: `/panel` and `/api/state` are the loopback
    /// surface's names and the public door does not have them.
    #[tokio::test]
    async fn unknown_paths_are_404_and_never_501_or_403() {
        let door = test_support::start().await;
        for path in [
            "/nope",
            "/fleet/x/y",
            "/tokens/x/rotate/again",
            "/panel",
            "/api/state",
        ] {
            let answer = ask(&door, "GET", path, "").await;
            assert_eq!(status_code(&answer), 404, "{path}");
            let body = json_body(&answer);
            assert_eq!(body["error"], "entry_route_unknown", "{path}");
            assert_eq!(body["status"], 404, "{path}");
            assert!(body.get("route").is_none(), "{path}: {body}");
        }
    }

    /// **EVERY KNOWN NON-LOCAL ROW ANSWERS ONE CLOSED CODE ON THIS DOOR.** This door is started
    /// without an auth state (`test_support::start`), so the C3-4 relay never engages: Control
    /// rows - the C3-4 ones included - and target rows answer 501 `entry_not_routed`, the refused
    /// row 403, each carrying its matrix id. The C3-4 rows keep 501 here precisely because
    /// `auth=None` must never relay unauthenticated; with auth present their relay is covered by
    /// `entry::proxy`'s T1-T18 tests through this same router.
    #[tokio::test]
    async fn known_unrouted_routes_answer_one_closed_code() {
        use crate::entry::routes::{RouteClass, MATRIX};

        let door = test_support::start().await;
        for route in MATRIX.iter().filter(|route| {
            route.class != RouteClass::Local
                // N6 mounted `GET /events`: the row answers from its handler now, so it leaves
                // this placeholder sweep (its 501 with `auth=None` is still asserted by
                // `c36_placeholders_still_answer_501`, its non-501 faces by `entry::events`).
                && route.id.as_str() != "events.stream"
                // N8 mounted `GET /terminal/:device/:session/stream` for the same reason.
                && route.id.as_str() != "terminal.stream"
                // N7 mounted `GET /ops/frames` for the same reason.
                && route.id.as_str() != "ops.frames"
        }) {
            let path = concrete(route.path);
            let answer = ask(&door, route.method.as_str(), &path, "").await;
            let body = json_body(&answer);
            assert_eq!(body["route"], route.id.as_str(), "{path}");
            match route.class {
                RouteClass::Refused => {
                    assert_eq!(status_code(&answer), 403, "{path}");
                    assert_eq!(body["error"], "entry_route_refused", "{path}");
                }
                RouteClass::Control | RouteClass::Target => {
                    assert_eq!(status_code(&answer), 501, "{path}");
                    assert_eq!(body["error"], "entry_not_routed", "{path}");
                }
                RouteClass::Local => unreachable!("filtered"),
            }
        }
    }

    /// **NO ERROR ANSWER REFLECTS THE REQUEST PATH.** A script-shaped path or suffix is never
    /// echoed (the encoded forms are refused by the strict path rule before any handler), and a
    /// known route's answer names only its matrix id.
    #[tokio::test]
    async fn no_error_answer_reflects_the_request_path() {
        let door = test_support::start().await;
        for path in [
            "/x%3Csvg%2Fonload%3D1%3Ey",
            "/tokens/%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        ] {
            let answer = ask(&door, "GET", path, "").await;
            assert_eq!(status_code(&answer), 400, "{path}");
            let body = test_support::body(&answer);
            assert!(!body.contains('<') && !body.contains('>'), "{path}: {body}");
            assert!(
                !body.contains("svg") && !body.contains("script") && !body.contains(path),
                "{path}: {body}"
            );
            assert_eq!(json_body(&answer)["error"], "entry_path_invalid", "{path}");
        }
        let answer = ask(&door, "POST", "/mcp", "{}").await;
        assert_eq!(json_body(&answer)["route"], "mcp.proxy");
        assert!(
            !test_support::body(&answer).contains("/mcp"),
            "{}",
            test_support::body(&answer)
        );
    }

    /// **THE DEVICE CHANNEL IS REFUSED WHATEVER THE CREDENTIAL.** A bearer token changes nothing:
    /// the class belongs to the route, and the refusal never starts an upgrade or echoes the token.
    #[tokio::test]
    async fn the_device_channel_is_refused_at_entry_even_with_a_bearer() {
        let door = test_support::start().await;
        let request = "GET /devices/abc/channel HTTP/1.1\r\nHost: localhost\r\n\
                       Authorization: Bearer summrise-secret\r\nConnection: close\r\n\r\n";
        let answer = test_support::https(door.address, request).await;
        assert_eq!(status_code(&answer), 403);
        let body = json_body(&answer);
        assert_eq!(body["error"], "entry_route_refused");
        assert_eq!(body["route"], "devices.channel");
        assert!(
            !answer.contains("summrise-secret"),
            "the credential is not echoed"
        );
        assert!(
            !answer.to_ascii_lowercase().contains("upgrade"),
            "no channel is opened"
        );
    }

    /// **THE LOCAL SET IS EXACTLY THE MATRIX'S LOCAL ROWS.** Every local row is served, no
    /// non-local row is (whatever its class), and the two entry-local probes answer their
    /// documented shapes.
    #[tokio::test]
    async fn the_local_route_set_is_exactly_the_matrix_local_rows() {
        use crate::entry::routes::{RouteClass, MATRIX};

        let door = test_support::start().await;
        let nonce = "ab".repeat(16);
        let mut served = std::collections::BTreeSet::new();
        for route in MATRIX {
            let mut path = concrete(route.path);
            if route.id.as_str() == "entry.identity" {
                path = format!("{path}?nonce={nonce}");
            }
            if route.class == RouteClass::Local {
                if matches!(route.path, "/favicon.ico" | "/assets/icon.png") {
                    // Binary assets: the status line is text, the body is not.
                    let answer = test_support::https_raw(
                        door.address,
                        &test_support::request("localhost", route.method.as_str(), &path, ""),
                    )
                    .await;
                    assert!(
                        answer.starts_with(b"HTTP/1.1 200 OK"),
                        "{path}: {}",
                        String::from_utf8_lossy(&answer[..answer.len().min(64)])
                    );
                } else {
                    let answer = ask(&door, route.method.as_str(), &path, "").await;
                    assert_eq!(status_code(&answer), 200, "{path}");
                }
                served.insert(route.path);
            } else {
                let answer = ask(&door, route.method.as_str(), &path, "").await;
                assert_ne!(status_code(&answer), 200, "{path} is not local");
            }
        }
        let expected: std::collections::BTreeSet<&str> = [
            "/",
            "/app",
            "/favicon.ico",
            "/assets/icon.png",
            "/health",
            "/session",
            "/entry/identity",
        ]
        .into_iter()
        .collect();
        assert_eq!(served, expected, "no extra local route");

        let health = json_body(&ask(&door, "GET", "/health", "").await);
        assert_eq!(health["status"], "ok");
        assert_eq!(health["entry"], true);
        assert!(health["version"].is_string(), "{health}");
        assert!(health["uptime_s"].is_u64(), "{health}");
        assert_eq!(health["control_plane"]["configured"], false);

        let session = json_body(&ask(&door, "GET", "/session", "").await);
        assert_eq!(session["authenticated"], false);
        assert_eq!(session["via"], "entry");
        assert_eq!(session["access"]["configured"], false);
        assert_eq!(session["access"]["header"], false);
    }

    /// **THE MCP PATH AT THE ENTRY IS THE TARGET ROUTE, NOT THE LOOPBACK MCP SERVICE.** It answers
    /// the closed 501 with its matrix id, no MCP session header and no JSON-RPC result. (Target
    /// rows are C3-5's and stay unrelayed by S3 on every door, auth or not; the auth-present
    /// relay of the C3-4 control rows is `entry::proxy`'s T1-T18.)
    #[tokio::test]
    async fn the_mcp_path_is_the_entry_target_route_not_the_loopback_mcp_service() {
        let door = test_support::start().await;
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
        let answer = ask(&door, "POST", "/mcp", body).await;
        assert_eq!(status_code(&answer), 501);
        let parsed = json_body(&answer);
        assert_eq!(parsed["error"], "entry_not_routed");
        assert_eq!(parsed["route"], "mcp.proxy");
        assert!(test_support::header(&answer, "mcp-session-id").is_none());
        assert!(parsed.get("result").is_none());
        assert!(parsed.get("jsonrpc").is_none());
    }

    /// **A PREFLIGHT IS NEVER A CORS GRANT.** No answer carries `access-control-allow-*`, and an
    /// OPTIONS that reaches no row is the ordinary closed 404.
    #[tokio::test]
    async fn an_options_preflight_gets_no_cors_grant() {
        let door = test_support::start().await;
        for path in ["/", "/health", "/fleet", "/mcp"] {
            let request = format!(
                "OPTIONS {path} HTTP/1.1\r\nHost: localhost\r\nOrigin: https://evil.example\r\n\
                 Access-Control-Request-Method: POST\r\n\
                 Access-Control-Request-Headers: authorization\r\nConnection: close\r\n\r\n"
            );
            let answer = test_support::https(door.address, &request).await;
            for header in [
                "access-control-allow-origin",
                "access-control-allow-methods",
                "access-control-allow-headers",
                "access-control-allow-credentials",
            ] {
                assert!(
                    test_support::header(&answer, header).is_none(),
                    "{path}: {header}: {answer}"
                );
            }
            assert_eq!(status_code(&answer), 404, "{path}");
            assert_eq!(json_body(&answer)["error"], "entry_route_unknown", "{path}");
        }
    }

    /// **THE FOUR C3_6 ROWS STILL ANSWER THE CLOSED 501.** Mounted by the N5 framework, each row
    /// answers exactly what the fallback answered before - the same status, code, matrix id and
    /// no-store policy - so the two pre-existing 501 sweeps stay green beside this one.
    #[tokio::test]
    async fn c36_placeholders_still_answer_501() {
        let door = test_support::start().await;
        for (path, route) in [
            ("/events", "events.stream"),
            ("/ops/frames", "ops.frames"),
            ("/terminal/dev1/sess1/stream", "terminal.stream"),
            ("/activity/shot/dev1/id1", "activity.shot"),
        ] {
            let answer = ask(&door, "GET", path, "").await;
            assert_eq!(status_code(&answer), 501, "{path}");
            let body = json_body(&answer);
            assert_eq!(body["error"], "entry_not_routed", "{path}");
            assert_eq!(body["route"], route, "{path}");
            assert_eq!(body["status"], 501, "{path}");
            assert_eq!(
                test_support::header(&answer, "cache-control"),
                Some("no-store"),
                "{path}"
            );
        }
    }

    /// **A WRONG METHOD ON A MOUNTED ROW STAYS THE CLOSED 404.** Mounting `GET /events` must not
    /// turn `POST /events` into axum's own 405: the door's method-not-allowed fallback runs the
    /// matrix demultiplexer, which knows no row for that method and answers `entry_route_unknown`.
    #[tokio::test]
    async fn c36_wrong_method_stays_closed_404() {
        let door = test_support::start().await;
        for path in ["/events", "/ops/frames", "/terminal/dev1/sess1/stream"] {
            let answer = ask(&door, "POST", path, "").await;
            assert_eq!(status_code(&answer), 404, "{path}");
            let body = json_body(&answer);
            assert_eq!(body["error"], "entry_route_unknown", "{path}");
            assert!(body.get("route").is_none(), "{path}: {body}");
        }
    }

    /// **ONE KEY, ONE FEED.** The registry hands the same `Arc` to every caller of a key, and an
    /// evicted key is rebuilt as a different feed.
    #[test]
    fn registry_same_key_shares_one_feed() {
        let registry = StreamRegistry::default();
        let limits = RelayLimits::default();
        let first = registry.get_or_create(FeedKey::Events, limits);
        let second = registry.get_or_create(FeedKey::Events, limits);
        assert!(Arc::ptr_eq(&first, &second));
        assert!(registry.evict(&FeedKey::Events));
        let third = registry.get_or_create(FeedKey::Events, limits);
        assert!(!Arc::ptr_eq(&first, &third));
    }

    /// **KEYS DO NOT CROSS INSTANCES.** A terminal key is per (device, session), and the two
    /// singleton routes are keys of their own: no two distinct keys share a feed.
    #[test]
    fn registry_keys_do_not_cross_sessions() {
        use std::collections::HashSet;

        let keys = [
            FeedKey::Terminal {
                device: "dev1".to_owned(),
                session: "sess1".to_owned(),
            },
            FeedKey::Terminal {
                device: "dev1".to_owned(),
                session: "sess2".to_owned(),
            },
            FeedKey::Terminal {
                device: "dev2".to_owned(),
                session: "sess1".to_owned(),
            },
            FeedKey::Events,
            FeedKey::OpsFrames,
        ];
        let unique: HashSet<&FeedKey> = keys.iter().collect();
        assert_eq!(unique.len(), keys.len(), "the five keys are distinct");

        let registry = StreamRegistry::default();
        let limits = RelayLimits::default();
        let feeds: Vec<_> = keys
            .iter()
            .cloned()
            .map(|key| registry.get_or_create(key, limits))
            .collect();
        for (index, feed) in feeds.iter().enumerate() {
            for (other, other_feed) in feeds.iter().enumerate().skip(index + 1) {
                assert!(
                    !Arc::ptr_eq(feed, other_feed),
                    "keys {index} and {other} must not alias"
                );
            }
        }
    }

    /// **A REFUSED SUBSCRIBE HAS TWO CAUSES, AND ONLY ONE IS TERMINAL.** An ended feed is replaced
    /// through the registry's open path; a full feed is not evicted - its live viewers stay - and
    /// the registry keeps handing out the same feed.
    #[test]
    fn registry_resubscribe_distinguishes_ended_vs_full() {
        let registry = StreamRegistry::default();
        let caps = Arc::new(ViewerCaps::new(16));
        let limits = RelayLimits::default();

        // (a) terminal: replaced exactly once by the open path.
        let (ended, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
        assert!(opener);
        registry.finish_open(&FeedKey::Events);
        assert!(ended.subscribe(&caps).is_some());
        ended.end(StreamEnd::UpstreamEnd);
        assert!(ended.is_ended());
        assert!(ended.subscribe(&caps).is_none());
        let (replacement, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
        assert!(opener);
        assert!(!Arc::ptr_eq(&ended, &replacement));
        assert!(replacement.subscribe(&caps).is_some());

        // (b) full is not ended and is not evicted: the held viewer keeps its slot.
        let small = RelayLimits {
            viewers_per_feed: 1,
            ..RelayLimits::default()
        };
        let (full, opener) = registry.get_or_create_or_open(FeedKey::OpsFrames, small);
        assert!(opener);
        registry.finish_open(&FeedKey::OpsFrames);
        let held = full.subscribe(&caps).expect("the first viewer");
        assert!(full.subscribe(&caps).is_none());
        assert!(!full.is_ended(), "a full feed is not a terminal one");
        let used = caps.used();
        let (same, opener) = registry.get_or_create_or_open(FeedKey::OpsFrames, small);
        assert!(!opener);
        assert!(Arc::ptr_eq(&full, &same));
        assert_eq!(caps.used(), used, "the held viewer was not evicted");
        assert_eq!(full.viewers(), 1);
        drop(held);
        assert_eq!(caps.used(), used - 1);
    }

    /// **THE VIEWER CAP IS PROCESS-WIDE, NOT PER FEED.** Sixteen viewers spread over two feeds use
    /// the one `ViewerCaps`; the seventeenth is refused wherever it asks, and a released slot is
    /// acquirable again.
    #[test]
    fn viewer_caps_bound_across_feeds() {
        let registry = StreamRegistry::default();
        let limits = RelayLimits {
            viewers_per_feed: 64,
            ..RelayLimits::default()
        };
        let first = registry.get_or_create(FeedKey::Events, limits);
        let second = registry.get_or_create(FeedKey::OpsFrames, limits);
        let caps = Arc::new(ViewerCaps::new(16));
        let mut viewers = Vec::new();
        for index in 0..16 {
            let feed = if index % 2 == 0 { &first } else { &second };
            viewers.push(feed.subscribe(&caps).expect("a viewer under the cap"));
        }
        assert!(first.subscribe(&caps).is_none(), "the process cap is full");
        assert!(second.subscribe(&caps).is_none(), "the cap is shared");
        drop(viewers.pop().expect("one viewer"));
        assert!(
            first.subscribe(&caps).is_some(),
            "a released slot is reusable"
        );
    }

    /// **A CLONE SHARES THE STREAM STATE.** `DoorState` is cloned per request; the registry and
    /// the caps must be the same process-wide values behind the clone.
    #[test]
    fn door_state_clone_shares_registry() {
        let state = test_support::state();
        let clone = state.clone();
        assert!(Arc::ptr_eq(&state.feeds, &clone.feeds));
        assert!(Arc::ptr_eq(&state.viewer_caps, &clone.viewer_caps));
    }

    /// **ONE OPENER PER KEY, AND CLEANUP OBEYS POINTER EQUALITY.** While a key is opening only its
    /// first caller is the opener; a finished feed stays shared; a cleanup for a foreign feed
    /// removes nothing, and the same feed's cleanup removes exactly its own registration.
    #[test]
    fn registry_open_once_is_atomic() {
        let registry = StreamRegistry::default();
        let limits = RelayLimits::default();
        let (feed, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
        assert!(opener);
        let (again, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
        assert!(!opener, "the key is already opening");
        assert!(Arc::ptr_eq(&feed, &again));
        registry.finish_open(&FeedKey::Events);
        let (after, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
        assert!(!opener, "a live feed is not reopened");
        assert!(Arc::ptr_eq(&feed, &after));

        let foreign = StreamRegistry::default().get_or_create(FeedKey::Events, limits);
        assert!(!registry.evict_if_same(&FeedKey::Events, &foreign));
        let still = registry.get_or_create(FeedKey::Events, limits);
        assert!(
            Arc::ptr_eq(&feed, &still),
            "a foreign cleanup deleted nothing"
        );

        assert!(registry.evict_if_same(&FeedKey::Events, &feed));
        let (fresh, opener) = registry.get_or_create_or_open(FeedKey::Events, limits);
        assert!(opener, "an evicted key opens again");
        assert!(!Arc::ptr_eq(&feed, &fresh));
    }
}
