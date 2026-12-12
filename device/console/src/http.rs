//! The control surface: login, enrollment, the device registry, grant signing, permanent-token
//! management and health.
//!
//! It holds the keys (architecture of record, §0.4): the operator secret, the grant key, the
//! session list and the device channels. The page role is [`summrise_console_page`]; this module
//! implements its read-only seam, mounts its routes, and keeps the operator gate in front of the
//! one page route that needs a caller it can authenticate.
//!
//! One router, built once from a loaded [`Console`]. The handlers are thin on purpose: the decisions
//! live in `auth`, `codes`, `devices` and `grants`, and the router only turns refusals into status
//! codes.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{ConnectInfo, Extension, MatchedPath, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use ed25519_dalek::{Signature, Signer, SigningKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::compression::CompressionLayer;

use crate::assertion::{self, DeviceScope, MintRequest};
use crate::audit::{self, Absence, Audit, Caller};
use crate::auth::{
    bearer_secret, constant_time_eq, new_session_token, random_32, Session, SESSION_LIFETIME_MS,
};
use crate::channels::{
    Answered, ChannelRegistry, Reply, RequestAuth, RequestError, StreamDenied, MAX_PRESENCE_ROWS,
    PRESENCE_WINDOW,
};
use crate::codes::{
    ConsumeError, EnrollmentCodes, EnrollmentStatus, IssueError, ENROLLMENT_TTL_MS,
};
use crate::config::{
    load_grant_key, load_operator_token, load_ops_device_token, Config, OpsPolicy, StartupError,
};
use crate::connections;
use crate::control_plane;
use crate::denials::{CredentialFacts, Denials};
use crate::devices::{self, Device, DeviceRegistry, RegisterError};
use crate::directory::D2dResolution;
use crate::grants::{self, GrantEnvelope, GrantError, VerifyError};
use crate::hex;
use crate::joins::{IssueError as JoinIssueError, JoinCodes, RedeemError as JoinRedeemError};
use crate::mcp::{DeviceRef, McpWorkspaceDenied};
use crate::tokens::{Token, TokenError, TokenKind, TokenMeta, Tokens};
use crate::workspace::{
    owns, Member, MemberError, MeshRecordError, MeshTrust, PolicyError, Principal, PrincipalId,
    Role, StoredMesh, Workspace, WorkspaceId, WorkspacePolicy, WS_AUDIT_DENIED, WS_CAPTURE_DENIED,
    WS_DEVICE_DENIED, WS_STREAM_DENIED,
};
use summrise_console_page::Page;
use summrise_core::{session_arg, txn_policy, TxnPolicy, WORKING_TXN_ARG};
use summrise_protocol::enrollment::EnrollmentEnvelope;
use summrise_protocol::{
    AssertionEnvelope, ControlStateV1, Frame as ProtocolFrame, ServiceName, ServiceRef, ServiceUri,
    ServiceUriError, UriScheme,
};

// The whole `/ops/*` surface lives in namespaced modules. The path attribute keeps the console
// router the single registration owner without adding a crate-root module another task might edit.
#[path = "ops/mod.rs"]
mod ops;
/// The page-host role's glue: the reads, the stamp and the `/events` gate.
mod page_host;
/// The server-rendered Rust shell: the script-free sign-in and sign-out surface (`http/shell.rs`).
mod shell;

/// How far a device's clock may be from the console's when it registers: five minutes.
const REGISTRATION_SKEW_MS: u64 = 5 * 60 * 1000;

/// How many log lines `GET /audit` and `GET /denials` return when the caller names no limit.
const DEFAULT_LOG_LIMIT: usize = 100;

/// The largest limit the log routes honor: an operator reading an index must not make the console
/// hold an unbounded slice of it.
const MAX_LOG_LIMIT: usize = 1000;

/// The directory under `--data` where the deployment places the release's Windows installer.
///
/// There is no CLI flag for it: the installer is a file the deployment gives the console, and a
/// missing directory is a normal state — a release that carries no setup binary.
const INSTALLER_DIR: &str = "installer";

/// The name every installer candidate carries: `SummriseSetup-<version>[-<channel>].exe`.
const INSTALLER_PREFIX: &str = "SummriseSetup-";
const INSTALLER_SUFFIX: &str = ".exe";

/// The largest installer these routes will serve: 512 MiB.
///
/// A console is a broker, not a file server. A file dropped under the right name is read into
/// memory for its hash; anything larger than this is treated as no installer at all. The ceiling
/// has room for setups that carry the browser pack — a pack-carrying 2.0.38 setup is 186,867,464
/// bytes, past the old 128 MiB cap — and matches the release verifier/finalize artifact ceiling.
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;

/// The header a trusted reverse proxy uses to name the operator it let in.
///
/// Not a credential on its own: the console believes it only when the connection arrives from the
/// address `--trusted-proxy` names, and the proxy overwrites whatever the browser sent. A request
/// from anywhere else is asked for the operator token even when it carries this header.
const PROXY_IDENTITY_HEADER: &str = "x-forwarded-user";

/// The env var naming the console's allowed cross-origin origins (CSRF-1): a
/// comma-separated list of whole `scheme://authority` origins. Unset (or an
/// all-empty value) derives the expected origin from the request Host instead.
const ALLOWED_ORIGINS_ENV: &str = "SUMMRISE_CONSOLE_ALLOWED_ORIGINS";

/// The env var selecting the session cookie's `Secure` mode (CSRF-1 §8):
/// `1` always secure, `0` never (the plaintext-deployment escape hatch),
/// unset automatic (secure except plain-HTTP loopback development).
const SECURE_COOKIE_ENV: &str = "SUMMRISE_CONSOLE_SECURE_COOKIE";

/// How long the console tells an operator's client to wait before retrying a reconnecting device.
const RETRY_AFTER_MS: u64 = 1_000;

/// How many sessions the store keeps.
///
/// One operator, a handful of browsers. Signing in mints a session for an Access-verified request
/// that carried no cookie, so without a cap a browser that refuses cookies would append one per page
/// load and every request would scan the growing list. The oldest is dropped, which is the one a
/// person is least likely to be using.
const MAX_SESSIONS: usize = 32;

/// The largest body the standard MCP endpoint buffers, after the grant has been verified.
///
/// It matches the device's own `/mcp` cap: a body a client can send to one end must not be refused
/// by the other for a reason that is not the tool's.
const MAX_STANDARD_MCP_BODY_BYTES: usize = 8 * 1024 * 1024;

/// How long the console tells an operator's client to wait before retrying a busy device.
const BUSY_RETRY_AFTER_MS: u64 = 250;

/// The clock the console reads, in Unix milliseconds.
///
/// It is a value rather than a direct `SystemTime::now` call so a test can advance it: an expiry that
/// takes a day to observe is an expiry nobody tests.
type Now = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The loaded console. Cloning it is cloning the `Arc`; the router shares this state.
#[derive(Clone)]
pub struct Console {
    inner: Arc<Inner>,
}

impl Console {
    /// The state behind this console, for the entry tests that drive the dispatch through
    /// the same router. Test-only: production wiring in `router()` clones `self.inner`
    /// directly, so no non-test caller exists.
    #[cfg(test)]
    pub(crate) fn app(&self) -> AppState {
        Arc::clone(&self.inner)
    }
}

pub(crate) struct Inner {
    operator_token: [u8; 32],
    pub(crate) grant_key: SigningKey,
    /// The one local workspace every verified credential is minted into. Loaded once at startup
    /// from `<data>/workspace.json` (the same file the registries adopt into); the request body
    /// never selects it. This is the principal source for every server edge.
    ///
    /// Behind a lock because the profile and its grants are the one part of the workspace an
    /// admin can change while the console runs; the id is never rewritten.
    pub(crate) workspace: Mutex<Workspace>,
    /// Serialises the two admin writes (`/workspace/policy`, `/workspace/grants`). The read state
    /// above is a std lock taken briefly; this one is held across the persist + audit await, so two
    /// changes cannot interleave their read-modify-write.
    workspace_write: tokio::sync::Mutex<()>,
    pub(crate) sessions: Mutex<Vec<Session>>,
    pub(crate) devices: Mutex<DeviceRegistry>,
    /// The operator's permanent API tokens: a credential the console exchanges for a short grant.
    tokens: Mutex<Tokens>,
    /// Saved terminal presets, keyed by device inside the file. Operator convenience, not device state.
    connections: Mutex<connections::Connections>,
    /// The last screen captures, bounded and memory only: an activity row can open the image the
    /// device just sent, and a restart forgets every one of them.
    captures: crate::captures::Captures,
    codes: Mutex<EnrollmentCodes>,
    /// One-time join codes, in their own file so an old console cannot spend one as an enrollment
    /// code. Loaded once; a code is spent by the join that uses it.
    joins: Mutex<JoinCodes>,
    /// `SUMMRISE_P3_PRINCIPALS=1`. Off keeps today's single-admin session: the new routes answer
    /// 404 and no join can mint a lesser session. The members field stays an ignored additive row.
    p3_principals: bool,
    /// `SUMMRISE_C1_ASSERTIONS=1`: the console mints portable principal assertions on
    /// [`assertion::MINT_PATH`]. Off registers no route at all, so the surface is exactly today's.
    c1_assertions: bool,
    /// The whole origins a cookie-ambient state-changing request may carry
    /// (`SUMMRISE_CONSOLE_ALLOWED_ORIGINS`, CSRF-1): `None` derives the one
    /// expected origin from the request Host and forwarded-proto signal.
    allowed_origins: Option<Vec<String>>,
    /// Whether the session cookie carries `Secure`
    /// (`SUMMRISE_CONSOLE_SECURE_COOKIE`, CSRF-1 §8).
    secure_cookie: SecureCookieMode,
    /// `SUMMRISE_CONSOLE_RUST_PAGE=1`: mount the server-rendered shell routes (S1). Off
    /// registers no route at all, so the surface is exactly today's.
    rust_shell: bool,
    pub(crate) channels: ChannelRegistry,
    pub(crate) audit: Audit,
    denials: Denials,
    /// The calls the proxy is still waiting on, for the live stream's running line. Memory only:
    /// it is not the audit and nothing here is written to a file.
    /// Shared with the page role, whose `/events` snapshot names the same in-flight calls.
    running: Arc<crate::running::Running>,
    /// The page role: the built page and the only three reads it is handed. Built at load so the
    /// version is stamped before the first request; the router only mounts it.
    page: Arc<Page>,
    mcp_timeout: Duration,
    pub(crate) now: Now,
    started: Instant,
    /// What `/health` reports as this build.
    version: String,
    /// The data directory: the login-code file lives here.
    pub(crate) data: std::path::PathBuf,
    /// The workspace's signed peer-revocation snapshot: bumped on a device removal, read by the
    /// router and delivered to every live device that advertised it.
    revocations: crate::revocations::Revocations,
    /// When set, a verified Cloudflare Access JWT is an operator session.
    access: Option<crate::access::Access>,
    /// When set, a request from exactly this peer is the operator named by [`PROXY_IDENTITY_HEADER`].
    ///
    /// The header alone is never enough: it is what a reverse proxy says, and the address is what
    /// makes the proxy the one entitled to say it.
    trusted_proxy: Option<IpAddr>,
    /// What an authenticated operator may do in `/ops`. Derived at startup; a request header never
    /// widens it (the legacy headers are believed only from the trusted proxy above).
    ops_policy: OpsPolicy,
    /// The mesh broker this console asks about a device, as a canonical `http://host:port`.
    ///
    /// `None` means the console has no mesh view; the readiness route reports that rather than a fake
    /// "unreachable". No operator frame moves over the mesh yet.
    pub(crate) mesh_broker: Option<String>,
    /// What this console trusts about the broker when it asks about a device: the pinned keys
    /// (current and rotation) and whether public plaintext was explicitly allowed.
    pub(crate) mesh_broker_trust: summrise_mesh::BrokerTrust,
    /// The console's own transactions: one device-scope per machine and one per session a person is
    /// using, begun lazily and cached here. Memory only, like the sessions and the device's own book:
    /// a restart forgets them, and a device says `txn_unknown` if the record died with it.
    txns: TxnBook,
    /// The ops namespace's rollout mode and bounded event buffer. `off` is the default, so adding
    /// this field changes no legacy route's answer; the buffer is memory-only and forgotten on restart.
    ops: ops::OpsHub,
    /// The frame relay's one registry: where it may dial, with which device token, and the feeds
    /// it owns. All of it comes from startup configuration only; a request can neither read nor
    /// replace it.
    ops_frames: Arc<ops::frames::FeedRegistry>,
    /// `--entry-listener on`: the device-channel entry dispatch is served. Off by default, so a
    /// console that was never told about an entry refuses its frames like any unknown frame.
    pub(crate) entry_listener: bool,
}

/// Compress only a JSON answer.
#[derive(Clone, Copy, Debug, Default)]
struct OnlyJson;

impl Predicate for OnlyJson {
    fn should_compress<B>(&self, response: &axum::http::Response<B>) -> bool
    where
        B: axum::body::HttpBody,
    {
        response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| {
                value
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case("application/json")
            })
            .unwrap_or(false)
    }
}

/// The smallest body worth encoding: below this a coding's own header costs more than it saves.
const COMPRESS_MIN_BYTES: u16 = 256;

/// What the compression layer may encode: a JSON answer, and nothing else.
///
/// The console carries bodies that must cross untouched: the terminal stream and the page's event
/// feed are server-sent events (a reader consumes them as they are written, so a coding on top
/// would have to buffer to buy anything), the page and the brand mark are already compressed by
/// their own crate, the installer download is a two-hundred-megabyte executable, and a screenshot
/// is PNG. The allow-list is the content type, not a list of paths: every JSON answer - the MCP
/// door included, which answers JSON by contract and refuses a stream-only client - is covered,
/// and a route added later is covered without touching this.
fn compressible() -> impl Predicate {
    SizeAbove::new(COMPRESS_MIN_BYTES)
        .and(NotForContentType::GRPC)
        .and(NotForContentType::IMAGES)
        .and(NotForContentType::SSE)
        .and(OnlyJson)
}

impl Console {
    /// Load the operator secret, the grant key, the registry and the outstanding codes, using the
    /// system clock.
    pub fn load(config: &Config) -> Result<Console, StartupError> {
        Console::load_with_clock(config, system_now_ms)
    }

    /// Load with an injected clock. Tests use this to reach a session's expiry without waiting a day.
    pub fn load_with_clock<F>(config: &Config, now: F) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        Console::load_with_clock_and_timeout(config, now, Duration::from_secs(30))
    }

    /// Load with an injected clock and `/mcp` timeout.
    ///
    /// The timeout is the operator's wait for a device answer: 30 seconds in production, shorter in
    /// tests that observe the timeout rather than wait it out.
    pub fn load_with_clock_and_timeout<F>(
        config: &Config,
        now: F,
        mcp_timeout: Duration,
    ) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        Console::load_with_clock_timeout_and_audit_cap(
            config,
            now,
            mcp_timeout,
            audit::AUDIT_MAX_BYTES,
        )
    }

    /// Load with every tunable injected: the clock, the `/mcp` bound, and the audit cap.
    ///
    /// The cap is a parameter for the same reason the clock is one: a rotation that takes 8 MiB to
    /// reach is a rotation no test observes, and the discipline it encodes is the device audit's.
    pub fn load_with_clock_timeout_and_audit_cap<F>(
        config: &Config,
        now: F,
        mcp_timeout: Duration,
        audit_max_bytes: u64,
    ) -> Result<Console, StartupError>
    where
        F: Fn() -> u64 + Send + Sync + 'static,
    {
        let operator_token = load_operator_token(&config.operator_token_file)?;
        let grant_key = load_grant_key(&config.grant_key_file)?;
        // One workspace id, resolved once at load from the persisted file. The registries below
        // adopt legacy rows into this same id, so every store agrees on what "owned" means.
        let workspace = Workspace::local(&config.data)?;
        let revocations = crate::revocations::Revocations::load(
            &config.data,
            &grant_key,
            &workspace.id.to_string(),
        );
        let devices = DeviceRegistry::load(&config.data)?;
        let tokens = Tokens::load(&config.data)?;
        let connections = connections::Connections::load(&config.data)?;
        let codes = EnrollmentCodes::load(&config.data)?;
        let joins = JoinCodes::load(&config.data)?;
        let p3_principals =
            std::env::var_os("SUMMRISE_P3_PRINCIPALS").is_some_and(|value| value == "1");
        let c1_assertions =
            std::env::var_os("SUMMRISE_C1_ASSERTIONS").is_some_and(|value| value == "1");
        let rust_shell =
            std::env::var_os("SUMMRISE_CONSOLE_RUST_PAGE").is_some_and(|value| value == "1");
        let allowed_origins = parse_allowed_origins(
            std::env::var_os(ALLOWED_ORIGINS_ENV).map(|value| value.to_string_lossy().into_owned()),
        )?;
        let secure_cookie = parse_secure_cookie(
            std::env::var_os(SECURE_COOKIE_ENV).map(|value| value.to_string_lossy().into_owned()),
        )?;
        if secure_cookie == SecureCookieMode::Never {
            eprintln!(
                "summrise-console: {SECURE_COOKIE_ENV}=0: session cookies will not carry Secure; \
                 use this only on a plaintext deployment"
            );
        }
        // One clock for the console and the channel registry: the audit's lines, timestamped here,
        // are what the fleet subtracts, so the registry must not read the wall clock itself.
        let now: Now = Arc::new(now);
        let audit = Audit::new(&config.data, audit_max_bytes);
        let running = Arc::new(crate::running::Running::new(RUNS_MAX_PROXY_WAIT));

        let ops_mode = ops::OpsMode::from_env();
        let page = page_host::build_page(
            &config.version,
            ops_mode.as_str(),
            audit.clone(),
            running.clone(),
            now.clone(),
            workspace.id,
        );
        Ok(Console {
            inner: Arc::new(Inner {
                operator_token,
                grant_key,
                workspace: Mutex::new(workspace),
                workspace_write: tokio::sync::Mutex::new(()),
                sessions: Mutex::new(crate::auth::load_sessions(&config.data, (now)())),
                devices: Mutex::new(devices),
                tokens: Mutex::new(tokens),
                connections: Mutex::new(connections),
                captures: crate::captures::Captures::new(),
                codes: Mutex::new(codes),
                joins: Mutex::new(joins),
                p3_principals,
                c1_assertions,
                rust_shell,
                allowed_origins,
                secure_cookie,
                channels: ChannelRegistry::recording(audit.clone(), now.clone()),
                audit,
                denials: Denials::new(&config.data),
                running,
                page,
                mcp_timeout,
                now,
                started: Instant::now(),
                version: config.version.clone(),
                data: config.data.clone(),
                revocations,
                trusted_proxy: config.trusted_proxy,
                ops_policy: config.ops_policy.clone(),
                mesh_broker: config.mesh_broker.clone(),
                mesh_broker_trust: config.mesh_broker_trust.clone(),
                txns: TxnBook::default(),
                ops: ops::OpsHub::new(ops_mode),
                ops_frames: ops::frames::FeedRegistry::new(ops::frames::FrameFeedSettings::new(
                    config.ops_frame_upstream.clone(),
                    match &config.ops_device_token_file {
                        Some(path) => Some(load_ops_device_token(path)?),
                        None => None,
                    },
                    config.ops_frame_device.clone(),
                )),
                entry_listener: config.entry_listener,
                access: match &config.access {
                    Some(access) => Some(
                        crate::access::Access::from_jwks_file(
                            &access.jwks,
                            &access.audience,
                            &access.issuer,
                        )
                        .map_err(|error| StartupError::Access(error.to_string()))?,
                    ),
                    None => None,
                },
            }),
        })
    }

    /// Resolve one service question in this console's own workspace, for a verified allow-list.
    ///
    /// A library seam for the P4 router role: no route is mounted and no `/mcp/all` answer changes.
    /// The workspace, its epoch and the caller's epoch come from verified console state, never from
    /// the request, so a caller cannot name another workspace or replay a revoked credential.
    pub fn resolve_service(
        &self,
        request: &summrise_protocol::ResolveRequest,
        allowed: &[String],
        credential_epoch: u64,
    ) -> Result<summrise_protocol::ResolveReply, crate::router::ResolveRefusal> {
        if request.wrong_door() {
            return Err(crate::router::ResolveRefusal::WrongDoor);
        }
        let (workspace, workspace_epoch) = {
            let workspace = lock(&self.inner.workspace);
            (workspace.id, workspace.grant_epoch)
        };
        let devices: Vec<crate::router::ResolveDevice> = lock(&self.inner.devices)
            .list_for(&workspace)
            .into_iter()
            .map(|device| crate::router::ResolveDevice {
                id: device.id,
                name: device.name,
            })
            .collect();
        // A token may only reach machines that are both in this workspace and on its allow-list.
        let allowed: Vec<String> = allowed
            .iter()
            .filter(|id| devices.iter().any(|device| &device.id == *id))
            .cloned()
            .collect();
        let name = match request {
            summrise_protocol::ResolveRequest::V1(request) => request.service.name.as_str(),
            summrise_protocol::ResolveRequest::Legacy(Value::String(value)) => value.as_str(),
            summrise_protocol::ResolveRequest::Legacy(_) => "",
        };
        // A legacy bare value may be an arbitrary device label, not a ServiceName (ADR §1).
        // Only a valid service spelling consults the directory; the id/name paths stay verbatim.
        let holders = summrise_protocol::ServiceName::parse(name)
            .map(|name| self.inner.channels.route_service(&workspace, &name))
            .unwrap_or_default();
        crate::router::resolve(
            request,
            &crate::router::ResolveScope {
                workspace_epoch,
                credential_epoch,
                allowed: &allowed,
                devices: &devices,
            },
            &holders,
        )
    }

    /// Build the router. It carries no socket and no runtime: the caller decides where it listens.
    ///
    /// Two roles, one router. The control routes below hold the keys; the page role was built at
    /// load from the only three handles it may hold (the audit, the calls in flight, the clock) and
    /// is mounted from [`summrise_console_page::router`]. Its one gated route, `/events`, is wrapped
    /// here by [`page_host::operator_gate`]: only the control role can tell an operator from a
    /// stranger.
    pub fn router(&self) -> Router {
        // The table is the contract: every entry stays inside the namespace and is registered
        // below. A new `/ops/*` route must be added to both or this assertion catches the drift.
        debug_assert!(ops::OPS_ROUTES
            .iter()
            .all(|route| ops::is_ops_path(route.path)));
        let page = self.inner.page.clone();
        let mut control: Router<AppState> = Router::new()
            .route("/health", get(health))
            .route("/auth", post(authenticate))
            // The one `/next` route that survives: `--login-link` prints a URL whose `code`
            // query the React page does not redeem, and `GET /` still sends that query here.
            // It redeems the code and lands the operator on the React page; there is no page of
            // its own left. Every other `/next` route is gone with the maud surface.
            .route("/next", get(login_link))
            .route("/session", get(session_probe))
            .route("/logout", post(logout))
            .route("/enroll", post(enroll))
            .route("/enroll/status", get(enroll_status))
            // Two namespaces, because two audiences with different gates. `/devices…` is what a
            // DEVICE calls: it registers and then holds a channel, and Cloudflare Access must let it
            // through without an email login (the `console.saisi.online/devices` bypass application).
            // `/fleet…` is what the OPERATOR calls, and it must never share that prefix: a bypassed
            // request carries no `Cf-Access-Jwt-Assertion`, so an operator route under `/devices`
            // answers 401 to a page that Access just signed in — which is exactly what happened
            // (2026-10-24: the list loaded, then the page bounced to the token box).
            .route("/devices", post(register_device))
            .route("/devices/:id/channel", get(device_channel))
            .route("/mesh", get(mesh_status))
            .route("/fleet/:id/mesh", get(device_mesh_readiness))
            .route("/fleet", get(list_devices))
            .route("/fleet/:id/name", post(rename_device))
            .route(
                "/fleet/:id/connections",
                get(list_connections).post(save_connection),
            )
            .route(
                "/fleet/:id/connections/:connection",
                axum::routing::delete(remove_connection),
            )
            // The page's live catalogue: the selected device's own `tools/list`, read over the same
            // channel and operator scope `/mcp` uses. The console keeps no copy and no cache; a
            // device that cannot answer is an offline state, never a fabricated list.
            .route("/fleet/:id/tools", get(live_tool_catalogue))
            .route("/fleet/:id", axum::routing::delete(remove_device))
            // The tool catalogue the grant form reads. It is the device's own registry — the console
            // depends on `summrise-core`, so there is one list, not a copy in the page and another in
            // the device. The page still falls back to its embedded list if this route fails, but the
            // route is what makes that fallback a fallback.
            .route("/tools", get(tool_catalogue))
            .route("/grants", post(create_grant))
            // Permanent tokens an AI client can keep in a fixed configuration. The create response
            // is the only time the secret is visible; the list is metadata only.
            .route("/tokens", get(list_tokens).post(create_token))
            .route("/tokens/:id", axum::routing::delete(revoke_token))
            .route("/tokens/:id/rotate", post(rotate_token))
            // The workspace's trust profile: one read for any member, two admin-only writes. The
            // profile never widens a token's own allow-list; it narrows what a workspace member may
            // reach (see the aggregate MCP door).
            .route("/workspace", get(read_workspace))
            .route("/workspace/policy", post(set_workspace_policy))
            .route("/workspace/grants", post(grant_workspace_device))
            // The service ACL narrows the same-workspace default, and a share is the only
            // cross-workspace path: four admin writes, each one audit row.
            .route("/workspace/services", post(grant_workspace_service))
            .route("/workspace/services/revoke", post(revoke_workspace_service))
            .route("/workspace/shares", post(share_workspace_service))
            .route("/workspace/shares/revoke", post(revoke_workspace_share))
            // The peer door: one node asks to reach a service another node registered. One
            // authentication, one tenancy decision, one audit row.
            .route("/peer/resolve", post(resolve_peer))
            // T4: the one mesh broker record a workspace provisions to its devices. Any operator
            // reads it; an admin sets or clears it (the audited `workspace_policy_denied` shape).
            .route(
                "/workspace/mesh",
                get(read_workspace_mesh)
                    .post(set_workspace_mesh)
                    .delete(clear_workspace_mesh),
            )
            // P3-5 principals: one read for any member, admin-only member writes, and a join code
            // that needs no prior session. The flag off answers 404, as if none were registered.
            .route("/members", get(list_members))
            .route("/members/join-codes", post(issue_member_join_code))
            .route("/join", post(join_workspace))
            .route("/members/:id/role", post(set_member_role))
            .route("/members/:id/remove", post(remove_member))
            .route("/mcp", post(proxy_mcp))
            .route("/mcp/all", post(aggregate_mcp))
            .route("/mcp/:id", post(standard_mcp))
            // **THE TERMINAL'S OUTPUT AS ONE OPEN STREAM.** The page asked for each chunk with a
            // `terminal.read` long-poll, so every answer cost a request and the device had no reader
            // parked between them; a stream keeps the read parked and writes each answer down the
            // connection the moment it lands, which is the shape the device's own panel always had.
            .route("/terminal/:device/:session/stream", get(terminal_stream))
            .route("/audit", get(list_audit))
            // **THE INSTALLER THE CONSOLE WAS GIVEN.** The deployment stages
            // `SummriseSetup-<version>.exe` in `<data>/installer/`, and these two routes turn that
            // file into the Add-a-machine flow's download: the facts a person checks first, then
            // the bytes. The page is the operator's own, so the session `/audit` needs is the gate
            // here too. A console whose deployment staged nothing says so; it does not fail.
            .route("/installer", get(installer_facts))
            .route("/installer/download", get(installer_download))
            // **A RANGE LEAVES AS A FILE.** `/audit?from=&to=` draws a range; this answers the same
            // lines as JSON Lines, oldest first, with the filename and headers that make the file a
            // portable fact instead of a screenshot of a page. Bounded by the same scan rule as the
            // query, and a range the bound cannot prove is refused rather than silently shortened.
            .route("/audit/export", get(export_audit))
            // **WHAT THE WINDOW READS.** `/audit` answers lines; this answers the file those lines
            // came from — its name, size, both ends, the one older generation, and the retention
            // rule as configured. The page states it once beside the cap sentence: that sentence
            // says what is drawn, this fact says what is read.
            .route("/audit/source", get(audit_source))
            // **THE DAY, NOT THE WINDOW.** `/audit` is a bounded window; this is the local calendar
            // day, scanned backwards from the newest line to the same midnight the page's timeline
            // cuts at. The hub's day line and Activity's header read it; the window sentence keeps
            // describing the fetched window.
            .route("/audit/day", get(audit_day))
            // **THE JOIN ACROSS THE TWO RECORDS.** One proxied call is a console line and a machine
            // journal pair that share `trace.call`. Only the machine can say which pairs it still
            // holds, so this route asks its own `journal.get` over the channel, once per Activity
            // window, and relays the answer. It is a read about the window, not an operator action:
            // it writes no audit line and no live event.
            .route("/audit/join", get(audit_join))
            // **WHAT THE MACHINE ITSELF RECORDED.** Activity draws what the console proxied, but a
            // call that never came through here — the device's own panel, a mesh peer, a direct
            // loopback client — lives only in the machine's journal, and after a reload it exists
            // nowhere the page can reach. The machine summarises the window; this route asks for it
            // and relays the rows field by field. It is a read about the window the page draws, not
            // an operator action: it writes no audit line and no live event, and the trace it mints
            // is what keeps the machine's own `call.*` pair for the read out of Activity.
            .route("/journal/read", get(journal_read))
            .route("/journal/day", get(journal_day))
            // **THE FRAME ITSELF, NOT A DATA URL.** A screenshot can be megabytes; the event carries
            // a same-origin path and this route answers the bytes, behind the same operator gate the
            // page and `/audit` already use. The store is memory only, so an id that a restart or an
            // older capture forgot is a JSON 404, never a broken image.
            .route("/activity/shot/:device/:id", get(activity_shot))
            // The same read as `/audit`, over the unauthenticated-refusal log. Operator-only: the
            // log holds what probing looks like, and it is surfaced read-only.
            .route("/denials", get(list_denials))
            // **THE AI OPS SURFACE — REGISTERED ONCE, OWNED HERE.** The whole table is in
            // `ops::OPS_ROUTES`; M0 gave real query/events/capability/heartbeat/health handlers, the
            // replay door is implemented in its own module, and only the indexed frame-pack door
            // still answers explicit `not_implemented`. The
            // capability layer below gates only `/ops/*`, so `/events` and every legacy route keep
            // their exact bytes and 1.5 s poll. Never reopen this table in a later stage: add or
            // replace the module under `ops/` instead.
            .route("/ops/query", get(ops::query::handle))
            .route("/ops/events", get(ops::events::handle))
            .route("/ops/capability", post(ops::capability::handle))
            .route("/ops/heartbeat", post(ops::heartbeat::handle))
            .route("/ops/frames", get(ops::frames::handle))
            .route("/ops/replay", get(ops::replay::handle))
            .route("/ops/frames/pack", get(ops::frames_pack::handle))
            .route("/ops/health", get(ops::health::handle))
            .route("/ops/takeover", post(ops::takeover::handle));
        // C1-2: the mint is mounted only under its flag - flag off is today's router, not a
        // registered route that answers 404. The path is the module's constant because the
        // route-document guard scans this file for literals and a gated route must not be
        // documented as an always-on row (C1-7 owns that row).
        if self.inner.c1_assertions {
            control = control.route(assertion::MINT_PATH, post(mint_assertion));
        }
        // S1: the Rust shell is mounted only under its flag - flag off is today's router, not a
        // registered route that answers 404. The paths are the module's constants because the
        // route-document guard scans this file for literals (the C1 mint's reason, verbatim).
        if self.inner.rust_shell {
            control = control
                .route(shell::SHELL_PATH, get(shell::shell_page))
                .route(shell::SHELL_LOGIN_PATH, post(shell::shell_login))
                .route(shell::SHELL_LOGOUT_PATH, post(shell::shell_logout));
        }
        let control: Router = control.fallback(not_found).with_state(self.inner.clone());
        let router = control
            .merge(summrise_console_page::router(page))
            // The page holds no credential and cannot authenticate anyone. The operator gate belongs
            // to this role's state, and it asks only the page route that needs it.
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                page_host::operator_gate,
            ))
            .layer(axum::middleware::from_fn(no_store))
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                access_sign_in,
            ))
            // Innermost layer: a legacy path takes one `next.run` and is byte-identical; only the
            // eight registered `/ops/*` routes get a viewer and a capability decision.
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                ops_capability_gate,
            ))
            // CSRF-1 origin gate: outside `access_sign_in` (a refusal precedes any
            // session minting) and outside the ops gate (a cross-origin /ops write
            // answers csrf_origin_refused, not a capability decision). It covers the
            // merged page+control router, so a future page POST route is gated too.
            // Later-added layers run first, so this sits outside both gates above.
            .layer(axum::middleware::from_fn_with_state(
                self.inner.clone(),
                origin_gate,
            ));
        // Outermost layer: every answer, from the page's to the MCP door's, meets the client's
        // offered codings - and only a JSON one is taken up on the offer.
        let router = router.layer(CompressionLayer::new().compress_when(compressible()));
        // The one place both roles meet: the entry dispatch runs the same router through
        // `oneshot`, so an entry call meets exactly the handlers, extractors and layers a direct
        // request would - never a parallel copy of them.
        crate::entry::install(
            &self.inner.channels,
            router.clone(),
            Arc::clone(&self.inner),
            self.inner.entry_listener,
        );
        router
    }
}

/// The extra facts a run's answer carries for the timeline's expanded row.
struct RunEvidence {
    /// The tail of stdout and stderr, when the run wrote anything.
    tail: Option<String>,
    /// The process's exit status, when the device reported one (a timeout has none).
    exit_code: Option<i64>,
    /// Whether the device killed the run at its timeout.
    timed_out: Option<bool>,
}

/// The last lines of a run's own output and its exit facts, bounded, for the timeline's expanded row.
///
/// The console already proxies this answer; showing the caller their own command's output is the
/// evidence a person wants when they click a run. The exit code and timeout are facts the output
/// alone cannot state — a run that printed nothing and exited 1 is not a run that succeeded.
/// Nothing is stored: the audit file still never carries a body.
fn run_evidence(reply: &Reply) -> Option<RunEvidence> {
    const TAIL: usize = 1600;
    let parsed = run_body(reply)?;
    let exit_code = parsed.get("exit_code").and_then(Value::as_i64);
    let timed_out = parsed.get("timed_out").and_then(Value::as_bool);
    let stdout = parsed
        .get("stdout")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let stderr = parsed
        .get("stderr")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut combined = String::new();
    if !stdout.trim().is_empty() {
        combined.push_str(stdout);
    }
    if !stderr.trim().is_empty() {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        combined.push_str(stderr);
    }
    let tail = if combined.trim().is_empty() {
        None
    } else {
        let length = combined.chars().count();
        Some(if length > TAIL {
            let skip = length - TAIL;
            format!("…{}", combined.chars().skip(skip).collect::<String>())
        } else {
            combined
        })
    };
    Some(RunEvidence {
        tail,
        exit_code,
        timed_out,
    })
}

/// The base64 PNG a `screen.capture` answer carries, if it carries one at all.
///
/// The device's own tool answers a text content item holding `{format, data, width, height}`; an MCP
/// image content item (`content[0].data`) is accepted too, because that is the shape the protocol
/// names for an image and a future device may use it. The base64 is not decoded here: the capture
/// store validates it against the PNG signature before the image gets an id or a URL.
fn screen_png(reply: &Reply) -> Option<String> {
    let Reply::Result(result) = reply else {
        return None;
    };
    let body = result.get("result").unwrap_or(result);
    if body
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    let first = body.get("content")?.as_array()?.first()?;
    if let Some(data) = first.get("data").and_then(Value::as_str) {
        return Some(data.to_owned());
    }
    let text = first.get("text")?.as_str()?;
    let parsed: Value = serde_json::from_str(text).ok()?;
    parsed.get("data")?.as_str().map(str::to_owned)
}

/// The facts one audit line names. One shape, named at the call site: the `Option`s are different
/// facts, not interchangeable positionals. `caller` is present only on a line a proxied call wrote.
struct AuditFacts<'a> {
    kind: &'static str,
    device_id: Option<&'a str>,
    status: StatusCode,
    detail: Option<&'a str>,
    tool: Option<&'a str>,
    token_id: Option<&'a str>,
    caller: Option<Caller>,
    /// The `trace.call` of the proxied exchange this line records, when the line is one.
    ///
    /// It joins the console's line to the device journal's `call.started`/`call.finished|denied`
    /// pair, which share it. An operator action (a grant, a token, a sign-in) proxied nothing, so
    /// it has none.
    trace: Option<&'a str>,
    /// The transaction the call rode, when the console attached one; absent for an exempt call, a
    /// client's own call, or a device that records no transactions.
    txn: Option<&'a str>,
    /// The machine journal's `seq` for this call's outcome half, when the device named one.
    machine_seq: Option<u64>,
}

/// Who a proxied call belongs to, and the permanent token record that proved it, when one did.
///
/// The two facts travel together because both describe the caller and both go on every line and
/// event the exchange writes. `token_id` is `None` for the operator's session and for a grant, so
/// `caller` is what tells those two apart: the operator page's `/mcp` is the console's own call, a
/// grant on `/mcp/:id` is a client's.
#[derive(Clone, Copy)]
struct CallIdentity<'a> {
    caller: Caller,
    token_id: Option<&'a str>,
    /// True when the console's own poller made the call rather than a person. A poll's successful
    /// read of a pollable tool is not recorded at all; its failure is a `poll` line, and no part of
    /// it reaches the live stream. Only the operator's `/mcp` route and the terminal stream can set
    /// it; an AI client's routes always pass `false`.
    poll: bool,
    /// True only for a call the console made on a human's behalf — the operator's own page, the
    /// terminal stream, the journal reads. A client token's call is the device's gate to meet, so
    /// the console forwards it untouched.
    auto_txn: bool,
}

/// One proxied call, as the live stream describes it.
///
/// `detail` is the failure sentence the evidence panel shows — the device's own message, or the
/// console's reason for giving up — and `ok` is not the status: a device's JSON-RPC error is HTTP
/// 200 and still a refusal. The audit line keeps only the numeric code; this is what a person reads.
/// `token_id` is the same record id the audit line carries: the live event is the newest copy of a
/// line, so dropping the token here would make the merge show a tokenless row over a named one.
/// `trace` travels for the same reason: it is the one value that joins the row to the machine's
/// journal `call.*` pair, and the page reads the live copy first.
struct LiveCall<'a> {
    device_id: Option<&'a str>,
    tool: Option<&'a str>,
    sentence: &'a str,
    status: StatusCode,
    ok: bool,
    detail: &'a str,
    ms: u64,
    evidence: Option<Value>,
    caller: Caller,
    token_id: Option<&'a str>,
    /// The `trace.call` this exchange is known by, on the frame, the audit line and the journal.
    trace: Option<&'a str>,
    /// The transaction the call rode, so the page groups it from the row and never from a guess.
    txn: Option<&'a str>,
    /// The machine journal's `seq` for this call's outcome half, when the device named one.
    machine_seq: Option<u64>,
    /// The device's run verdict: closed names only, and only for a `runs.exec` answer. `ok` stays
    /// the transport fact; the page decides which of the two draws the row.
    error_kind: Option<&'static str>,
    outcome: Option<&'static str>,
}

/// A running call, cleared when the proxy stops waiting.
///
/// `Drop` is the point: an answer, a timeout, a refusal after the frame left, and a client that
/// disconnected mid-wait all clear the announcement the same way, so no exit can leave a phantom.
/// Publishing is a broadcast, which is safe from a destructor.
struct RunningCall<'a> {
    app: &'a Inner,
    id: String,
}

impl Drop for RunningCall<'_> {
    fn drop(&mut self) {
        self.app.finish_call(&self.id);
    }
}

/// The consent the operator gave, as the audit's fixed pair of strings for a grant or a token.
fn consent_detail(allow_destructive: bool) -> &'static str {
    if allow_destructive {
        "allow_destructive=true"
    } else {
        "allow_destructive=false"
    }
}

/// The state axum hands to every handler and extractor.
pub(crate) type AppState = Arc<Inner>;

impl Inner {
    /// The local workspace as it stands now: the id is fixed, the profile and grants are not.
    ///
    /// The lock is held only for the clone, never across an await, so a caller may use the copy
    /// freely and a writer is never blocked by a slow request.
    fn workspace(&self) -> Workspace {
        lock(&self.workspace).clone()
    }

    /// The one workspace id, copied out of the lock.
    pub(crate) fn workspace_id(&self) -> WorkspaceId {
        lock(&self.workspace).id
    }

    /// The broker and the keys this console would dial with: the workspace record wins when it
    /// exists, the command line is the fallback. One answer for `/mesh` and the readiness probe,
    /// so the two cannot disagree about what this console trusts.
    fn effective_mesh(&self) -> Option<(String, summrise_mesh::BrokerTrust)> {
        let workspace = self.workspace();
        if let Some(mesh) = &workspace.mesh {
            return Some((mesh.broker.clone(), mesh.pins.clone()));
        }
        self.mesh_broker
            .clone()
            .map(|broker| (broker, self.mesh_broker_trust.clone()))
    }

    /// The workspace's signed peer-revocation snapshot.
    pub(crate) fn revocations(&self) -> &crate::revocations::Revocations {
        &self.revocations
    }

    /// The verified local principal for every server edge.
    ///
    /// Sessions, enrollment codes and device tokens are all minted into the one workspace persisted
    /// in `<data>/workspace.json`; that id is therefore the workspace behind a verified credential.
    /// It is never read from a request body, a header or a self-reported email.
    fn principal(&self) -> Principal {
        // The verified session is the workspace's admin: it is the one credential that can change
        // the workspace profile. Token and device edges still only use the workspace id.
        Principal::admin(self.workspace_id())
    }

    /// Resolve a caller-named device id against the principal's workspace.
    ///
    /// The owner comes from the registry row, never from request data. An id this workspace does
    /// not hold is answered exactly like one that exists nowhere: the registry is keyed by
    /// (owner, id), so another workspace's row is simply absent here, and telling the two apart
    /// would make every device-naming door an existence oracle for ids it was never given.
    fn device_for(
        &self,
        principal: &Principal,
        device_id: &str,
        code: &'static str,
    ) -> Result<Device, ApiError> {
        if let Some(device) = lock(&self.devices).get_for(device_id, &principal.workspace) {
            owned(self, principal, &device.owner, code)?;
            return Ok(device.clone());
        }
        Err(unknown_device(device_id))
    }
}

/// The one ownership gate shared by every server edge.
///
/// Both the principal and the resource owner must name this console's workspace; a mismatch becomes
/// a bare wire code with no workspace id, device content or body. The plan abbreviates this as a
/// three-argument helper; the code is passed explicitly because the seven `WS_*_DENIED` values are
/// distinct per-edge wire facts (the same necessity that gives `grant_from_headers_for` its registry
/// argument). Address-shaped routes pick `not_found` at their call site, collections `forbidden`.
fn owned(
    app: &Inner,
    principal: &Principal,
    owner: &WorkspaceId,
    code: &'static str,
) -> Result<(), ApiError> {
    if principal.workspace == app.workspace_id() && owns(principal, owner) {
        Ok(())
    } else {
        Err(ApiError::forbidden(code))
    }
}

impl Inner {
    /// The operator behind this request, including the reverse proxy that may have let it in.
    ///
    /// Access is checked only when the operator configured it, and a token that does not verify falls
    /// through to the session check — the feature can let a request in, never let one skip a check.
    fn operator_from(
        &self,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
        entry: Option<&crate::entry::EntryPrincipal>,
    ) -> Option<Operator> {
        self.identity_from(headers, peer, entry).0
    }

    /// The operator, and the reason there is none when Access was the intended identity.
    ///
    /// One verification serves both callers: the routes only need `operator`, and `/session` needs
    /// the report so the sign-in page can say *why* it is asking for a token.
    fn identity(&self, headers: &HeaderMap) -> (Option<Operator>, AccessReport) {
        self.identity_from(headers, None, None)
    }

    /// [`Inner::identity`] with the connection's peer address: the only shape that can honor
    /// `--trusted-proxy`, because a header is only as good as the address that sent it.
    pub(crate) fn identity_from(
        &self,
        headers: &HeaderMap,
        peer: Option<IpAddr>,
        entry: Option<&crate::entry::EntryPrincipal>,
    ) -> (Option<Operator>, AccessReport) {
        let header = crate::access::token_from_headers(headers).is_some();
        let mut report = AccessReport {
            configured: self.access.is_some(),
            header,
            error: None,
        };
        if let Some(access) = &self.access {
            if let Some(token) = crate::access::token_from_headers(headers) {
                match access.verify(token) {
                    Ok(claims) => {
                        return (
                            Some(Operator {
                                email: claims.email,
                                via: "access",
                                role: Role::Admin,
                                principal: PrincipalId::OWNER,
                            }),
                            report,
                        )
                    }
                    Err(error) => report.error = Some(error.to_string()),
                }
            }
        }
        // The entry's extension comes next: it is an identity this console's own entry handler
        // verified, never a header, and it never outranks Access.
        if let Some(entry) = entry {
            return (
                Some(Operator {
                    email: entry.email.clone(),
                    via: "entry",
                    role: entry.role,
                    principal: entry.principal,
                }),
                report,
            );
        }
        (self.session_operator_from(headers, peer), report)
    }

    /// The operator this request names: the reverse proxy's header first, then a live session.
    ///
    /// The proxy is checked first because a deployment that trusts one has already established the
    /// identity at the edge; a browser that also happens to hold a session cookie is the same person.
    fn session_operator_from(&self, headers: &HeaderMap, peer: Option<IpAddr>) -> Option<Operator> {
        if let Some(operator) = self.proxy_operator(headers, peer) {
            return Some(operator);
        }
        // BOTH WAYS IN, ONE SESSION STORE. The header is what an API client presents; the cookie is
        // what the page has, because a page that has to hold its own token in JavaScript loses it on
        // every reload and asks the operator for a 64-character secret again.
        self.session_from(headers).map(|session| Operator {
            email: None,
            via: "session",
            role: session.role,
            principal: session.principal,
        })
    }

    /// The operator the reverse proxy named, when it is the proxy that is asking.
    ///
    /// Both facts are required: the peer address must be exactly the address `--trusted-proxy`
    /// names, and the header must be non-empty. Without the flag this is always `None`, so a console
    /// that was never told to trust a header cannot be talked into trusting one.
    fn proxy_operator(&self, headers: &HeaderMap, peer: Option<IpAddr>) -> Option<Operator> {
        let trusted = self.trusted_proxy?;
        if peer != Some(trusted) {
            return None;
        }
        let login = headers.get(PROXY_IDENTITY_HEADER)?.to_str().ok()?.trim();
        if login.is_empty() {
            return None;
        }
        Some(Operator {
            email: Some(login.to_owned()),
            via: "proxy",
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        })
    }

    /// The live session this request presents, from the bearer header or the cookie.
    ///
    /// The session carries its workspace and its role, so resolving it once is what lets a route
    /// ask a role question without a second lookup (and a second place to disagree).
    fn session_from(&self, headers: &HeaderMap) -> Option<Session> {
        if let Some(presented) = bearer_secret(headers) {
            let now = (self.now)();
            let presented = hash_of(&presented);
            let sessions = lock(&self.sessions);
            if let Some(session) = sessions.iter().find(|session| {
                constant_time_eq(&presented, &session.token_hash) && now < session.expires_at_ms
            }) {
                return Some(session.clone());
            }
        }
        cookie_session(self, headers)
    }

    /// Whether this request presents the device token issued at registration.
    fn device_authorized(&self, device_id: &str, headers: &HeaderMap) -> bool {
        let Some(token) = bearer_secret(headers) else {
            return false;
        };
        lock(&self.devices).verify_token_for(device_id, &token, &self.workspace_id())
    }

    /// Write one audit line for an action that succeeded.
    async fn record(
        &self,
        kind: &'static str,
        device_id: Option<&str>,
        status: StatusCode,
        detail: Option<&str>,
    ) {
        self.record_tool(kind, device_id, status, detail, None, None)
            .await;
    }

    /// Write one audit line from named facts, so the interchangeable `Option`s cannot be transposed.
    async fn record_facts(&self, facts: AuditFacts<'_>) {
        let ts_ms = (self.now)();
        self.audit
            .append(&audit::Entry {
                ts_ms,
                kind: facts.kind,
                device_id: facts.device_id,
                status: facts.status.as_u16(),
                detail: facts.detail,
                tool: facts.tool,
                token_id: facts.token_id,
                caller: facts.caller,
                trace: facts.trace,
                txn: facts.txn,
                machine_seq: facts.machine_seq,
                actor: None,
            })
            .await;
        // A call's live event is published by the proxy, which has the call's arguments; everything
        // else (a grant, a token, a refusal) is described from what this line already holds. These
        // events are live too: a row a page just watched arrive is not a row read back from the
        // audit file, even when the tool behind it has no evidence to show. A `poll` line is the
        // exception: the console's own retry is not work to watch, so it stays in the file (the
        // Activity Table draws it) and never arrives as a live event.
        if facts.kind != "mcp" && facts.kind != "poll" {
            let mut event = json!({
                "ts_ms": ts_ms,
                "kind": facts.kind,
                "status": facts.status.as_u16(),
                "live": true,
            });
            if let Some(device_id) = facts.device_id {
                event["device_id"] = json!(device_id);
            }
            if let Some(tool) = facts.tool {
                event["tool"] = json!(tool);
            }
            if let Some(trace) = facts.trace {
                event["trace"] = json!(trace);
            }
            if let Some(txn) = facts.txn {
                event["txn"] = json!(txn);
            }
            if let Some(machine_seq) = facts.machine_seq {
                event["machine_seq"] = json!(machine_seq);
            }
            if let Some(detail) = facts.detail {
                event["detail"] = json!(detail);
            }
            if let Some(caller) = facts.caller {
                event["caller"] = json!(caller);
            }
            if let Some(token_id) = facts.token_id {
                event["token_id"] = json!(token_id);
            }
            let sentence = crate::activity::line_sentence(&event);
            event["sentence"] = json!(sentence);
            self.audit.publish(event);
        }
    }

    /// Publish one proxied call to the live stream: the sentence, the tool, the device, the outcome,
    /// why it failed, how long the device took, whether the console or a client made the call, the
    /// token record when one authenticated it, and the trace both records are joined by. The newest
    /// rows are these events, so a field the audit line has and the event lacks disappears exactly
    /// where the page reads first.
    fn publish_call(&self, call: LiveCall<'_>) {
        let mut event = json!({
            "ts_ms": (self.now)(),
            "kind": "mcp",
            "status": call.status.as_u16(),
            "ok": call.ok,
            "live": true,
            "ms": call.ms,
            "sentence": call.sentence,
            "caller": call.caller,
        });
        if let Some(device_id) = call.device_id {
            event["device_id"] = json!(device_id);
        }
        if let Some(tool) = call.tool {
            event["tool"] = json!(tool);
        }
        if let Some(token_id) = call.token_id {
            event["token_id"] = json!(token_id);
        }
        if let Some(trace) = call.trace {
            event["trace"] = json!(trace);
        }
        if let Some(txn) = call.txn {
            event["txn"] = json!(txn);
        }
        if let Some(machine_seq) = call.machine_seq {
            event["machine_seq"] = json!(machine_seq);
        }
        if !call.detail.is_empty() {
            event["detail"] = json!(call.detail);
        }
        if let Some(evidence) = call.evidence {
            event["evidence"] = evidence;
        }
        // Additive run verdict: no existing key is touched, and a frame that is not a run carries
        // neither field. The page reads these beside `ok`, which remains the transport fact.
        if let Some(error_kind) = call.error_kind {
            event["error_kind"] = json!(error_kind);
        }
        if let Some(outcome) = call.outcome {
            event["outcome"] = json!(outcome);
        }
        self.audit.publish(event);
    }

    /// Publish one finished call unless it was the console's own poll.
    ///
    /// A poll is the console reading the screen it already shows: the record keeps only its failure,
    /// and even that is not work to watch live. Every ordinary call takes [`Inner::publish_call`].
    fn publish_work(&self, poll: bool, call: LiveCall<'_>) {
        if !poll {
            self.publish_call(call);
        }
    }

    /// Announce one proxied call on the live stream, before the wait for the device.
    ///
    /// **THIS IS NOT AN AUDIT LINE.** The frame goes to [`Audit::publish`], which only broadcasts;
    /// nothing is appended to the file, because a call that has not finished is not a record. The
    /// returned guard clears it however the wait ends.
    ///
    /// The evidence and token travel with the announcement because the page scopes a running call by
    /// `evidence.session` and names its actor from the caller/token. The evidence is the proxy's own
    /// bounded argument object, built before the wait, so it never carries the device's answer.
    fn start_call(
        &self,
        caller: Caller,
        device_id: Option<&str>,
        tool: &str,
        evidence: Option<&Value>,
        token_id: Option<&str>,
    ) -> RunningCall<'_> {
        let started = self.running.start(
            (self.now)(),
            caller,
            device_id,
            tool,
            evidence.cloned(),
            token_id,
        );
        self.audit.publish(json!({
            "started": started.value(),
            "caller": caller,
        }));
        RunningCall {
            app: self,
            id: started.id().to_owned(),
        }
    }

    /// Publish a call's clear and forget it. The snapshot must stop naming the call too, or a page
    /// that reconnects would keep a phantom from the registry's copy.
    fn finish_call(&self, id: &str) {
        self.running.finish(id);
        self.audit.publish(json!({ "finished": { "id": id } }));
    }

    /// Write one audit line, naming the tool when the action was a `tools/call` and the permanent
    /// token when one authenticated it. `token_id` is the record's id, never the secret.
    async fn record_tool(
        &self,
        kind: &'static str,
        device_id: Option<&str>,
        status: StatusCode,
        detail: Option<&str>,
        tool: Option<&str>,
        token_id: Option<&str>,
    ) {
        self.record_facts(AuditFacts {
            kind,
            device_id,
            status,
            detail,
            tool,
            token_id,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
        })
        .await;
    }

    /// Audit an **authenticated** refusal as `denied` and hand the error back.
    async fn deny(&self, device_id: Option<&str>, error: ApiError) -> ApiError {
        self.deny_from(None, device_id, error).await
    }

    /// [`Inner::deny`] for a route that knows the refusal's audience.
    ///
    /// `None` is an operator action (a grant, a token, a sign-in) or a line older than the field; the
    /// page treats both as "not an AI client's call", never as one.
    async fn deny_from(
        &self,
        caller: Option<Caller>,
        device_id: Option<&str>,
        error: ApiError,
    ) -> ApiError {
        self.record_facts(AuditFacts {
            kind: "denied",
            device_id,
            status: error.status,
            detail: Some(error.code),
            tool: None,
            token_id: None,
            caller,
            trace: None,
            txn: None,
            machine_seq: None,
        })
        .await;
        error
    }

    /// Record an **unauthenticated** refusal in the denial log and hand the error back.
    ///
    /// These never reach `audit.jsonl`: a caller with no credential must not be able to rotate the
    /// operator's audit history away, so the denial log is a separate, rate-limited file.
    async fn refuse(&self, device_id: Option<&str>, error: ApiError) -> ApiError {
        let detail = error.code;
        self.refuse_as(device_id, error, detail).await
    }

    /// Record an unauthenticated refusal with a reason more specific than its wire code.
    ///
    /// The wire deliberately gives every bad credential `unauthorized`; the denial log is where the
    /// difference ("bad operator token" versus a missing session) is worth keeping.
    async fn refuse_as(
        &self,
        device_id: Option<&str>,
        error: ApiError,
        detail: &'static str,
    ) -> ApiError {
        self.record_denial(device_id, error, detail, None).await
    }

    /// [`Self::refuse_as`] with the denial log's attribution filled in: the route, the peer, and
    /// a one-way fingerprint of the presented credential.
    ///
    /// The header is read again here, on the failure path only, exactly as
    /// [`crate::mcp::bearer_problem`] already does. The presented value is hashed and dropped:
    /// only eight hex characters of the digest and a length class reach the line.
    async fn refuse_attributed(
        &self,
        headers: &HeaderMap,
        route: &str,
        peer: Option<IpAddr>,
        device_id: Option<&str>,
        error: ApiError,
        detail: &'static str,
    ) -> ApiError {
        let presented = crate::mcp::bearer_value(headers);
        let facts = CredentialFacts {
            credential_fp: presented.map(|value| crate::tokens::hash_token(value)[..8].to_owned()),
            credential_len: presented.map(|value| crate::denials::length_class(value.len())),
            route: route.to_owned(),
            source: peer.map(|address| address.to_string()),
        };
        self.record_denial(device_id, error, detail, Some(&facts))
            .await
    }

    /// The one writer both refusal helpers share.
    async fn record_denial(
        &self,
        device_id: Option<&str>,
        error: ApiError,
        detail: &'static str,
        credential: Option<&CredentialFacts>,
    ) -> ApiError {
        self.denials
            .append_attributed(
                &audit::Entry {
                    ts_ms: (self.now)(),
                    kind: "denied",
                    device_id,
                    status: error.status.as_u16(),
                    detail: Some(detail),
                    tool: None,
                    token_id: None,
                    caller: None,
                    trace: None,
                    txn: None,
                    machine_seq: None,
                    actor: None,
                },
                credential,
            )
            .await;
        error
    }
}

/// A device id as the audit records it: canonical lowercase hex, or absent when the caller named
/// something that is not a 32-byte id at all. The audit is not a place for an arbitrary string.
fn audit_device_id(presented: &str) -> Option<String> {
    hex::decode_32(presented).map(|bytes| hex::encode(&bytes))
}

/// The only fact about a device answer the audit may keep: its numeric JSON-RPC error code.
///
/// A successful result says nothing beyond the `mcp` kind. An error envelope is a JSON-RPC answer
/// and is forwarded whole to the operator, but only its code spans the "no payload body" line: the
/// message and `data` are the operator's content.
fn reply_detail(reply: &Reply) -> Option<String> {
    match reply {
        Reply::Result(_) => None,
        Reply::Error(error) => Some(
            match error
                .get("error")
                .and_then(|body| body.get("code"))
                .and_then(Value::as_i64)
            {
                Some(code) => format!("jsonrpc error {code}"),
                None => "device error".to_owned(),
            },
        ),
    }
}

/// The tool result inside a device answer: MCP's `{content, isError}`.
///
/// A device's answer to `tools/call` is its JSON-RPC response envelope
/// (`{"jsonrpc":"2.0","id":N,"result":{...}}`), and the console forwards that envelope unchanged to
/// `/mcp`, where the page reads `body.result.isError` (`terminal.ts`). The audit must read the same
/// nesting. An unwrapped result is accepted too, so a caller that already picked the result out does
/// not have to rebuild the envelope.
fn tool_result(reply: &Reply) -> Option<&Value> {
    let Reply::Result(response) = reply else {
        return None;
    };
    Some(response.get("result").unwrap_or(response))
}

/// The first text item of a tool result, when it carries one.
///
/// MCP's tool result is `{content, isError}`; a run puts its JSON body in the first text item, and
/// every tool-level refusal puts its sentence there.
fn tool_text(reply: &Reply) -> Option<&str> {
    tool_result(reply)?
        .get("content")?
        .get(0)?
        .get("text")?
        .as_str()
}

/// Completed failures carry structured facts; older devices put the same object in text.
fn run_body(reply: &Reply) -> Option<Value> {
    if let Some(run) = tool_result(reply)?
        .get("structuredContent")
        .filter(|value| value.is_object())
    {
        return Some(run.clone());
    }
    serde_json::from_str::<Value>(tool_text(reply)?)
        .ok()
        .filter(|value| value.is_object())
}

/// Whether a `runs.exec` answer's own facts say the run failed.
///
/// **ONLY A ZERO EXIT STATUS IS SUCCESS.** A device that predates the `isError` rule answers a
/// failed run as an ordinary value, and the console still has to record it as a failure: the
/// record's whole job is to answer which calls failed. A null exit code is not success either —
/// the timeout killed the process group (`timed_out`), or a signal ended it.
fn run_failed(reply: &Reply) -> bool {
    let Some(run) = run_body(reply) else {
        return false;
    };
    if run
        .get("timed_out")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    match run.get("exit_code") {
        Some(exit_code) => exit_code.as_i64() != Some(0),
        None => false,
    }
}

/// The status the audit gives a tool that answered with a failure.
///
/// MCP carries a tool-level failure inside a successful exchange: the result has `isError: true`
/// and the reason in its text, and it is still HTTP 200 because a non-2xx would look like a
/// transport failure to an MCP client. A device that predates that rule answers a refused
/// `tools/call` with a JSON-RPC error envelope instead. Both are a refusal here. **424 Failed
/// Dependency** is this console's word for "the call reached the tool and the tool refused": not a
/// transport answer (5xx), and not a green row.
const TOOL_REFUSED_STATUS: StatusCode = StatusCode::FAILED_DEPENDENCY;

/// Why a `tools/call` is a failure, when it is.
///
/// Two wire shapes mean the same thing and both must be recorded as a failure:
///
/// - MCP's tool-level error: a result with `isError: true`, reason in its text. The result sits
///   inside the device's JSON-RPC response envelope.
/// - An older device's answer: a JSON-RPC error envelope for a `tools/call`. A refusal is the only
///   reason a device has to answer a well-formed tool call with an envelope, so it is a refusal
///   too. A protocol error on `ping`/`initialize`/`tools/list` is not a tool call and keeps 200.
///
/// A `runs.exec` that exited non-zero (or that the timeout killed) is a failure even when a device
/// predates `isError`: the run's own exit facts say so.
///
/// The reason is bounded exactly like the device messages other details keep — the audit never
/// carries a payload body, and a tool's error text is the tool's content.
fn tool_failure(reply: &Reply, tool: Option<&str>) -> Option<String> {
    let tool = tool?;
    if let Reply::Error(_) = reply {
        // The envelope's message is the device's own sentence. Its `data` is still not the audit's:
        // only the message, bounded, is kept.
        return Some(
            error_message(reply)
                .map(bounded_detail)
                .or_else(|| reply_detail(reply))
                .unwrap_or_else(|| "the tool refused".to_owned()),
        );
    }
    let result = tool_result(reply)?;
    let marked = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let failed_run = tool == "runs.exec" && run_failed(reply);
    if !marked && !failed_run {
        return None;
    }
    // A run's own metadata is the better reason when its body parses; otherwise the device's text
    // is already the sentence a client would show.
    let reason = if tool == "runs.exec" {
        run_detail(reply)
    } else {
        None
    }
    .or_else(|| tool_text(reply).map(bounded_detail))
    .unwrap_or_else(|| "the tool refused".to_owned());
    Some(bounded_detail(&reason))
}

/// The outcome of a `runs.exec`, as the audit keeps it: the run id, its exit and how long it took.
///
/// The output is deliberately not copied here: the device's history never stored it, and the audit
/// is a record of calls, not a second run log. This is the metadata an operator can use to find the
/// run in the Runs page; `runs.get` is still where the record lives.
fn run_detail(reply: &Reply) -> Option<String> {
    let Reply::Result(_) = reply else {
        return reply_detail(reply);
    };
    let run = run_body(reply)?;
    let id = run.get("id")?.as_str()?;
    let elapsed = run.get("duration_ms").and_then(Value::as_u64);
    if run
        .get("timed_out")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Some(match elapsed {
            Some(ms) => format!("run {id} timed out after {ms} ms"),
            None => format!("run {id} timed out"),
        });
    }
    match run.get("exit_code").and_then(Value::as_i64) {
        Some(code) => Some(match elapsed {
            Some(ms) => format!("run {id} exited {code} in {ms} ms"),
            None => format!("run {id} exited {code}"),
        }),
        None => Some(format!("run {id} ended without an exit code")),
    }
}

/// The verdict's "no error kind" sentinel: an observed exit 0 has an outcome but nothing to draw as
/// a failure. `LiveCall` turns it into `None`, so the frame carries no `error_kind` key at all.
const NO_ERROR_KIND: &str = "";

/// The closed outcome phrase family for an observed exit: `exit <n>` across the 8-bit range devices
/// report, and one fixed phrase outside it. A phrase is derived from the observed fact alone; no
/// answer text, argument, path, secret or output byte can enter it.
macro_rules! exit_phrases {
    ($($code:literal),+ $(,)?) => {
        fn bounded_exit_outcome(code: i64) -> &'static str {
            match code {
                $($code => concat!("exit ", stringify!($code)),)+
                _ => "exit non-zero",
            }
        }
    };
}

exit_phrases!(
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48, 49,
    50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71, 72, 73,
    74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97,
    98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113, 114, 115, 116,
    117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131, 132, 133, 134, 135,
    136, 137, 138, 139, 140, 141, 142, 143, 144, 145, 146, 147, 148, 149, 150, 151, 152, 153, 154,
    155, 156, 157, 158, 159, 160, 161, 162, 163, 164, 165, 166, 167, 168, 169, 170, 171, 172, 173,
    174, 175, 176, 177, 178, 179, 180, 181, 182, 183, 184, 185, 186, 187, 188, 189, 190, 191, 192,
    193, 194, 195, 196, 197, 198, 199, 200, 201, 202, 203, 204, 205, 206, 207, 208, 209, 210, 211,
    212, 213, 214, 215, 216, 217, 218, 219, 220, 221, 222, 223, 224, 225, 226, 227, 228, 229, 230,
    231, 232, 233, 234, 235, 236, 237, 238, 239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249,
    250, 251, 252, 253, 254, 255,
);

/// The device's verdict on a `runs.exec` answer, as a pair of additive live-frame fields.
///
/// `error_kind` is what the device asserted, not the transport's `ok`: an `unknown` replay still
/// answered, so `ok` stays true while the verdict says the result is not confirmed. `outcome` is a
/// bounded phrase from the observed exit alone, never the answer's own words. A body that names no
/// run — another tool, an error envelope, an unparsed text — names no verdict.
fn run_verdict(reply: &Reply) -> Option<(&'static str, &'static str)> {
    let run = run_body(reply)?;
    let id = run.get("id").and_then(Value::as_str)?;
    if id.is_empty() {
        return None;
    }
    if run.get("state").and_then(Value::as_str) == Some("unknown") {
        return Some(("unknown_result", "not confirmed"));
    }
    match run.get("exit_code").and_then(Value::as_i64) {
        Some(code) if code == 0 => Some((NO_ERROR_KIND, bounded_exit_outcome(code))),
        Some(code) => Some(("executed_failure", bounded_exit_outcome(code))),
        // No observed exit — an accept, a running answer, a timeout, a signal or a replay — is never
        // promoted to success by its own `state` spelling.
        None => Some(("unknown_result", "not confirmed")),
    }
}

/// Who the console believes is asking: a session, or an Access identity.
pub(crate) struct Operator {
    /// The verified email, when Access answered.
    email: Option<String>,
    /// `"access"`, `"entry"`, `"proxy"` or `"session"`, for the probe and the audit.
    pub(crate) via: &'static str,
    /// The role the verified identity acts with: the session's stored role, or admin for the
    /// edge/proxy identities that are the operator itself.
    pub(crate) role: Role,
    /// The member behind the identity: a session's stored principal, or the owner for an edge
    /// identity that is the operator itself.
    pub(crate) principal: PrincipalId,
}

impl Operator {
    /// A bounded, server-derived label for the audit: who acted, never what the caller claimed.
    ///
    /// It is built from the verified identity alone (`via` and, for Access or the trusted proxy,
    /// the identity that edge asserted), so no request header or body can choose it. The bound
    /// keeps an overlong email or login from growing the audit line without limit.
    pub(crate) fn label(&self) -> String {
        const MAX_CHARS: usize = 128;
        let label = match (self.via, self.email.as_deref()) {
            ("access", Some(email)) => format!("access:{email}"),
            ("proxy", Some(login)) => format!("proxy:{login}"),
            ("access", None) => "access".to_owned(),
            ("proxy", None) => "proxy".to_owned(),
            ("entry", _) => "entry".to_owned(),
            _ => "session".to_owned(),
        };
        label.chars().take(MAX_CHARS).collect()
    }
}

/// An operator session, as an extractor: every route that takes this argument is authenticated
/// before its body is read.
pub(crate) struct OperatorSession {
    /// The verified principal behind the credential: the workspace it belongs to and the role it
    /// acts with. Authentication happened in the extractor; a route that needs more asks this.
    pub(crate) principal: Principal,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for OperatorSession {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // The peer address is what makes a proxy's claim believable. Axum's connect-info service
        // inserts it; a request cannot carry it in its headers, which is the whole point.
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| address.ip());
        match state.operator_from(
            &parts.headers,
            peer,
            parts.extensions.get::<crate::entry::EntryPrincipal>(),
        ) {
            Some(operator) => Ok(OperatorSession {
                principal: Principal {
                    workspace: state.workspace_id(),
                    role: operator.role,
                    principal: operator.principal,
                },
            }),
            None => {
                let route = parts
                    .extensions
                    .get::<MatchedPath>()
                    .map(|matched| matched.as_str().to_owned());
                Err(state
                    .refuse_attributed(
                        &parts.headers,
                        route.as_deref().unwrap_or("unknown"),
                        peer,
                        None,
                        ApiError::unauthorized(),
                        "unauthorized",
                    )
                    .await)
            }
        }
    }
}

/// The verified caller of the C1 mint: a live session, or a permanent API token.
///
/// Dual-read, one credential. A session - the cookie or a bearer session token - is the principal
/// it names. An `srm_` bearer is its token record: its tool list is the assertion's `services`
/// ceiling, its role claim the role, and its device scope the most the assertion may address. The
/// two are never combined; one request presents one authority.
pub(crate) struct MintCaller {
    caller: assertion::Caller,
    /// The credential the page presented, when it did; bound to the holder the mint names.
    credential: Option<summrise_protocol::PrincipalCredential>,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for MintCaller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        // One authority member per request, read before the session fallback: a page cannot send
        // both a credential and a bearer record and ask two readers to choose between them.
        // The C1 credential on a page API request. The console parses the shape and binds it to
        // the mint; it never trusts its claims for authority - only the device pins the root key
        // and verifies the proof.
        let mut values = parts
            .headers
            .get_all(crate::mcp::PRINCIPAL_CREDENTIAL_HEADER)
            .iter();
        let presented = values.next();
        let credential = if let Some(value) = presented {
            if values.next().is_some() {
                return Err(state
                    .deny(None, ApiError::bad_request("multiple_authorities"))
                    .await);
            }
            let Some(text) = value
                .to_str()
                .ok()
                .filter(|text| text.len() <= summrise_protocol::MAX_CREDENTIAL_BYTES)
            else {
                return Err(state.deny(None, ApiError::bad_request("malformed")).await);
            };
            let Ok(body) = serde_json::from_str::<serde_json::Value>(text) else {
                return Err(state.deny(None, ApiError::bad_request("malformed")).await);
            };
            match summrise_protocol::PrincipalCredential::from_value(&body) {
                Ok(credential) => Some(credential),
                Err(_) => return Err(state.deny(None, ApiError::bad_request("malformed")).await),
            }
        } else {
            None
        };
        if let Some(token) = crate::mcp::bearer_value(&parts.headers) {
            if credential.is_some() {
                return Err(state
                    .deny(None, ApiError::bad_request("multiple_authorities"))
                    .await);
            }
            if token.starts_with(crate::tokens::TOKEN_PREFIX) {
                // The same one decision the MCP doors make about a token bearer: unknown,
                // expired, stale-epoch and member tokens are all refused here too.
                let record = match live_token(state, token) {
                    Ok(record) => record,
                    Err(TokenRefusal::Unauthenticated(detail)) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), detail)
                            .await)
                    }
                    Err(_) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), "unauthorized")
                            .await)
                    }
                };
                let services = match assertion::services_from_tools(&record.tools) {
                    Ok(services) => services,
                    Err(refusal) => {
                        return Err(state
                            .deny(None, ApiError::bad_request(refusal.code()))
                            .await)
                    }
                };
                let device_scope = match &record.device_ids {
                    Some(ids) => DeviceScope::Devices(ids.clone()),
                    None => DeviceScope::Device(record.device_id.clone()),
                };
                return Ok(MintCaller {
                    caller: assertion::Caller {
                        principal: Principal {
                            workspace: state.workspace_id(),
                            // A token row stores no principal id: it is a workspace-level
                            // capability, so it carries the owner id the edge identities use.
                            principal: PrincipalId::OWNER,
                            // A row from before roles carried no claim and kept today's power;
                            // the assertion gives it the narrowest role that may call a service,
                            // never an admin the record did not say.
                            role: record.role.unwrap_or(Role::Operator),
                        },
                        services: Some(services),
                        allow_destructive: record.allow_destructive,
                        device_scope: Some(device_scope),
                        credential_expires_at_ms: record.expires_at_ms,
                    },
                    credential,
                });
            }
        }
        if let Some(session) = state.session_from(&parts.headers) {
            return Ok(MintCaller {
                caller: assertion::Caller {
                    principal: Principal {
                        workspace: session.workspace,
                        role: session.role,
                        principal: session.principal,
                    },
                    services: None,
                    allow_destructive: false,
                    device_scope: None,
                    credential_expires_at_ms: Some(session.expires_at_ms),
                },
                credential,
            });
        }
        let route = parts
            .extensions
            .get::<MatchedPath>()
            .map(|matched| matched.as_str().to_owned());
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ConnectInfo(address)| address.ip());
        Err(state
            .refuse_attributed(
                &parts.headers,
                route.as_deref().unwrap_or("unknown"),
                peer,
                None,
                ApiError::unauthorized(),
                "unauthorized",
            )
            .await)
    }
}

/// `POST /principal/assertion`: one root-signed assertion for the verified caller.
///
/// Mounted only under `SUMMRISE_C1_ASSERTIONS`. The response is the envelope; the client keeps its
/// holder key and builds the proofs. One `auth` audit row names the via and the role label - never
/// the principal id, the holder key or the assertion, which is not persisted anywhere.
async fn mint_assertion(
    State(app): State<AppState>,
    MintCaller { caller, credential }: MintCaller,
    Json(request): Json<MintRequest>,
) -> Result<Json<AssertionEnvelope>, ApiError> {
    // A credential the page carried is only a holder-binding fact: the console has no pin to verify
    // it, so it never grants authority here. It must name the key this mint is for, or the client
    // would receive an assertion its proof can never satisfy.
    if let Some(credential) = credential {
        if credential.assertion.assertion.holder != request.holder {
            return Err(app
                .deny(None, ApiError::bad_request("holder_mismatch"))
                .await);
        }
    }
    let workspace = app.workspace();
    let minted = match assertion::mint(&app.grant_key, &caller, &request, &workspace, (app.now)()) {
        Ok(minted) => minted,
        Err(refusal) => {
            let error = if refusal.is_forbidden() {
                ApiError::forbidden(refusal.code())
            } else {
                ApiError::bad_request(refusal.code())
            };
            return Err(app.deny(None, error).await);
        }
    };
    let _ = app
        .audit
        .append(&audit::Entry {
            ts_ms: (app.now)(),
            kind: "auth",
            device_id: None,
            status: StatusCode::OK.as_u16(),
            detail: Some("assertion"),
            tool: None,
            token_id: None,
            caller: None,
            trace: None,
            txn: None,
            machine_seq: None,
            actor: Some(caller.principal.role.as_str()),
        })
        .await;
    Ok(Json(minted.envelope))
}

/// A refusal the console renders as `{"error": "<code>"}`, plus an optional sentence a page can
/// show verbatim. The sentence is additive: callers that switch on `error` are unchanged, and a
/// refusal whose next step is not obvious from its code carries the action in words.
pub(crate) struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: Option<String>,
    /// Present only when nothing was written and a retry is safe: the body's `retry_after_ms`
    /// and the HTTP `Retry-After` header carry the same fact.
    retry_after_ms: Option<u64>,
    /// Present only on the enrollment-cap refusal: live capacity, never a code or hash.
    enrollment_status: Option<EnrollmentStatus>,
    /// Set only by a transport failure that proved no frame was sent.
    not_sent: bool,
    /// The `WWW-Authenticate` challenge, on the 401s whose credential is a bearer.
    challenge: Option<&'static str>,
}

/// The challenge for a door that wants a bearer and was given none.
const BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\"";

/// The challenge for a door that was given a bearer it does not accept.
const INVALID_BEARER_CHALLENGE: &str = "Bearer realm=\"summrise-console\", error=\"invalid_token\"";

impl ApiError {
    fn unauthorized() -> Self {
        ApiError {
            status: StatusCode::UNAUTHORIZED,
            code: "unauthorized",
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn forbidden(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::FORBIDDEN,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn bad_request(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::BAD_REQUEST,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn not_found(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::NOT_FOUND,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn too_many(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn unavailable(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn bad_gateway(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::BAD_GATEWAY,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn gateway_timeout(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::GATEWAY_TIMEOUT,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn internal() -> Self {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code: "internal",
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    fn internal_code(code: &'static str) -> Self {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            code,
            message: None,
            retry_after_ms: None,
            enrollment_status: None,
            not_sent: false,
            challenge: None,
        }
    }

    /// Attach the sentence a person reads. It names the next action, never only the failure.
    fn saying(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Mark the refusal as safe to retry, and say how long the caller should wait.
    fn retrying(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    /// Attach the live code count and earliest expiry. The type has no code or hash field.
    fn with_enrollment_status(mut self, status: EnrollmentStatus) -> Self {
        self.enrollment_status = Some(status);
        self
    }

    /// A channel refusal before send is proof independent of a status code or retry delay.
    fn not_sent(mut self) -> Self {
        self.not_sent = true;
        self
    }

    /// The 401 for a bearer door that was given no bearer.
    fn challenging(mut self) -> Self {
        self.challenge = Some(BEARER_CHALLENGE);
        self
    }

    /// The 401 for a bearer door that was given a bearer it does not accept.
    fn with_invalid_bearer(mut self) -> Self {
        self.challenge = Some(INVALID_BEARER_CHALLENGE);
        self
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.code });
        if self.not_sent {
            body["delivery"] = json!("not_sent");
        }
        if let Some(message) = self.message {
            body["message"] = json!(message);
        }
        if let Some(retry_after_ms) = self.retry_after_ms {
            body["retry_after_ms"] = json!(retry_after_ms);
        }
        if let Some(status) = self.enrollment_status {
            body["outstanding_codes"] = json!(status.outstanding_codes);
            body["earliest_expires_at_ms"] = json!(status.earliest_expires_at_ms);
        }
        let mut response = (self.status, Json(body)).into_response();
        if let Some(retry_after_ms) = self.retry_after_ms {
            // `Retry-After` is in seconds; round up so a 250 ms wait is not advertised as zero.
            let seconds = retry_after_ms.div_ceil(1_000).max(1);
            response.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from_str(&seconds.to_string()).expect("a decimal Retry-After"),
            );
        }
        if let Some(challenge) = self.challenge {
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static(challenge),
            );
        }
        response
    }
}

#[derive(Deserialize)]
struct AuthRequest {
    /// The operator token, typed into the sign-in form.
    #[serde(default)]
    token: Option<String>,
    /// A one-time code from `--login-link`, which the link puts in the URL.
    #[serde(default)]
    code: Option<String>,
}

#[derive(Deserialize)]
struct RegisterDevice {
    id: String,
    public_key: String,
    /// The one-time code the operator minted; spent by this registration.
    code: String,
    /// The device's clock when it signed, in Unix milliseconds.
    ts_ms: u64,
    /// The Ed25519 signature over `register\n{id}\n{code}\n{ts_ms}`, in hex.
    signature: String,
    /// An optional display name. It is not covered by the signature; it is presentation only.
    #[serde(default)]
    name: Option<String>,
}

#[derive(Serialize)]
struct AuthResponse {
    token: String,
    expires_at_ms: u64,
}

#[derive(Serialize)]
struct EnrollResponse {
    code: String,
    expires_at_ms: u64,
    #[serde(flatten)]
    status: EnrollmentStatus,
}

#[derive(Serialize)]
struct RegisterResponse {
    #[serde(flatten)]
    device: Device,
    /// The channel token. Returned once, never again; the registry keeps only its hash.
    token: String,
    /// P3-2: the signed `(workspace, node, peer key)` credential, emitted only under
    /// `SUMMRISE_P3_CLAIMS=1`; absent is today's response, byte for byte.
    #[serde(skip_serializing_if = "Option::is_none")]
    enrollment: Option<EnrollmentEnvelope>,
    /// T4: the workspace's mesh broker record, so a device enrolled into a TLS workspace needs no
    /// per-device pin flag. Absent when the workspace has no record - never null.
    #[serde(skip_serializing_if = "Option::is_none")]
    mesh: Option<StoredMesh>,
}

#[derive(Serialize)]
struct Health {
    status: &'static str,
    devices: usize,
    /// The devices whose channel is open right now. `devices` is how many the console knows; the
    /// difference is the answer to "is anything connected", which a count of known devices cannot
    /// give — on 2026-10-29 this field said 3 while the one device an agent talked to had been
    /// reconnecting for twenty minutes.
    online: usize,
    /// The window every `online` above was judged by. The page and the operator read the same
    /// number the console used, so "seen 2m ago" and an offline row mean the same thing on both
    /// sides.
    presence_window_ms: u64,
    /// The longest life an epoch-bearing credential may have. A revocation is only as prompt as
    /// this bound, so it is stated with the counts rather than buried in the code.
    max_epoch_credential_age_ms: u64,
    /// Epoch facts still owed to a device: a bump reached fewer devices than it should have and
    /// the console is still retrying them. Aggregate only - the per-device answer is `/fleet`.
    control_pending: usize,
    /// Owed facts that have waited past the 60 s gate. Non-zero is the one number that says a
    /// connected device is not applying its workspace's epoch, and it is never silently dropped.
    control_stuck: usize,
    uptime_s: u64,
    /// Whether Cloudflare Access is configured as an operator identity. The first thing to check when
    /// the sign-in asks for a token: with this false, it always will.
    access_configured: bool,
    /// The deepest any per-device outbound queue has been since the console started. It is a bound
    /// an operator can see, not a secret.
    max_queued_frames: usize,
    /// The label the deploy passed, or the crate version for a development start.
    version: String,
    /// What the page may rely on, as versioned capability numbers. A page reads the capability it
    /// knows and ignores the rest; absence means the console predates it, so the page takes its
    /// older path. Adding a member here is the compatible direction: an older client ignores it.
    features: HealthFeatures,
}

/// The page's capabilities, each a version number rather than a flag: a page that knows version 2
/// can still talk to a console that answers 1.
#[derive(Serialize)]
struct HealthFeatures {
    /// `1` = the aggregate `device` argument accepts `mcp://<service>` (ADR
    /// `arch-a3-namespace-design.md` N3).
    service_uri: u32,
    /// `1` = the aggregate MCP door resolves a `mcp://<service>` argument through the P4
    /// router (`SUMMRISE_P4_ROUTER=1`). Absent when the flag is off: the member is
    /// additive, so a page that does not see it keeps today's behavior (P4-4).
    #[serde(skip_serializing_if = "Option::is_none")]
    resolve: Option<u32>,
    /// The staged data-plane cutover: `0` legacy (the relay, and the rollback), `1` shadow
    /// (the relay answers, a route is observed), `2` cutover.
    cutover: u32,
    /// The plane a routable node-to-node call takes now: `0` the console relay, `1` the mesh
    /// route. It is `0` whenever no route can be issued, whatever the stage asks for.
    data_plane: u32,
    /// `1` = a device may be asked for its applied epoch and the console keeps a retried delivery
    /// ledger for it (C4-4/C4-6). A page that does not see it draws no epoch column.
    presence_view: u32,
    /// `1` = the delivery ledger acknowledges applied epochs and retries owed facts (C4-4).
    control_ack: u32,
    /// `1` = the console mints principal assertions (`SUMMRISE_C1_ASSERTIONS=1`), so a page may
    /// start its holder key and prove its requests. Absent when the flag is off: the member is
    /// additive, so a page that does not see it keeps today's cookie path.
    #[serde(skip_serializing_if = "Option::is_none")]
    assertion: Option<u32>,
}

#[derive(Deserialize)]
struct LoginLinkQuery {
    /// The one-time code `--login-link` put in the URL; spent, never displayed.
    code: Option<String>,
}

/// `GET /next`: the one route of the deleted maud surface that still has a caller.
///
/// `--login-link` prints `<public-url>?code=…`, and `GET /` forwards that `code` query here
/// because the React page does not redeem it. The redemption is the whole route now: it spends
/// the code, sets the same cookie the React page reads, and lands on `/`. A request without a
/// code (a stale bookmark) simply goes home. There is no page here, and nothing else under
/// `/next` exists.
async fn login_link(
    State(app): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<LoginLinkQuery>,
) -> Response {
    let Some(code) = query.code.as_deref() else {
        return Redirect::to("/").into_response();
    };
    // CSRF-1 phase 2 (login CSRF): the legitimate entry is an emailed link's
    // top-level navigation. A cross-site/site fetch marker refuses here,
    // BEFORE the one-time code is spent, so the refusal cannot burn it.
    if login_link_cross_site(&headers) {
        return app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await
            .into_response();
    }
    if let Err(reason) = crate::store::spend_login_code(&app.data, code, (app.now)()) {
        eprintln!("summrise-console: refused a login code: {reason}");
        return (
            StatusCode::UNAUTHORIZED,
            "That sign-in link was not accepted.",
        )
            .into_response();
    }
    let Ok(workspace) = local_workspace(&app) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The sign-in could not be completed.",
        )
            .into_response();
    };
    let (_session, token) = new_session(
        &app,
        "login-link",
        &workspace.id,
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let mut response = Redirect::to("/").into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    response
}

/// CSRF-1: refuse a state-changing request whose ambient credential (the
/// session cookie, a configured Access assertion, or a configured trusted
/// proxy's identity header) arrives without an `Origin` the console expects.
///
/// The full predicate is [`csrf_origin_ok`]; this middleware only reads the
/// entry-principal extension, asks the predicate, and turns a refusal into
/// the console's standard 403 shape plus a denial-log row. It writes no CORS
/// header: a cross-origin page learns nothing but the refusal. Safe methods
/// never reach the predicate's origin half, so `/next` and friends keep
/// today's answers (the login-link source check lives in `login_link`).
async fn origin_gate(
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
        app.access.is_some(),
        app.trusted_proxy.is_some(),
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

/// The capability layer over the ops namespace only.
///
/// A legacy path returns through `next` before a header is read or an audit line is written, so
/// `/events` and every other existing route keep their bytes. An ops path gets a [`ops::Viewer`]
/// inserted into its extensions; an unauthorized one gets a JSON refusal, recorded in the audit
/// when it proved a credential and in the denial log when it did not. The heartbeat's caller is a
/// host push rather than a page, but it authenticates with the same verified principal: the Bearer
/// is checked against the console's identity, never accepted on presence alone.
async fn ops_capability_gate(
    State(app): State<AppState>,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !ops::is_ops_path(request.uri().path()) {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    // The peer address is what makes a proxy's claim believable; a request cannot carry it in a
    // header.
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip());
    let has_bearer = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("Bearer ") && value.len() > 7);
    // One authentication read serves both the 401 below and the viewer: the capability set is
    // derived from this principal, never from a header it sent.
    let operator = app.operator_from(&parts.headers, peer, None);
    // The audit's actor is the authenticated principal alone, in the bounded `Operator::label`
    // vocabulary (`session` / `access:<email>` / `proxy:<login>`). It is computed here, from the
    // verified identity, so no request header or body can choose it.
    let actor = ops::Actor(operator.as_ref().map(Operator::label));
    // Migration only: the configured trusted proxy is the one peer allowed to assert the legacy
    // ops headers (it is expected to strip the client's copies). Without the flag they are inert.
    let trusted_headers = app
        .trusted_proxy
        .is_some_and(|trusted| peer == Some(trusted));
    let now_ms = (app.now)();
    // A host push authenticates with the same principal as every other ops route. Its viewer is
    // derived from that verified identity, never from the Bearer's mere presence or a viewer
    // header, and the heartbeat grant is the door's scope rather than a claim the client made.
    let viewer = if path == "/ops/heartbeat" {
        let Some(operator) = &operator else {
            // An unauthenticated caller must never rotate the operator's audit away: these
            // refusals live in the rate-limited denial log, not in `audit.jsonl`.
            let (error, detail) = if has_bearer {
                (
                    ApiError::unauthorized().with_invalid_bearer(),
                    "invalid heartbeat bearer",
                )
            } else {
                (
                    ApiError::unauthorized().challenging(),
                    "missing heartbeat bearer",
                )
            };
            return app
                .refuse_attributed(&parts.headers, "/ops/heartbeat", peer, None, error, detail)
                .await
                .into_response();
        };
        ops::Viewer {
            id: operator.label(),
            grants: vec![ops::Viewer::HEARTBEAT.to_owned()],
        }
    } else if trusted_headers {
        ops::Viewer::from_headers(&parts.headers)
    } else if let Some(operator) = &operator {
        ops::Viewer::from_principal(operator, &app.ops_policy)
    } else {
        ops::Viewer::default()
    };
    // Auth precedes the flag: an anonymous caller never learns whether ops is enabled, and a
    // client-supplied capability header is never a credential. Health is a diagnostic shape.
    if path != "/ops/health" && path != "/ops/heartbeat" && operator.is_none() {
        // An unauthenticated caller must never be able to rotate the operator's audit history:
        // the refusal goes to the rate-limited, capped denial log, never to `audit.jsonl`
        // (F-D; `audit.rs` and `denials.rs` state the same boundary).
        // The matched route, not `path`: that string is the caller's and unbounded.
        let route = parts
            .extensions
            .get::<MatchedPath>()
            .map(|matched| matched.as_str().to_owned());
        app.refuse_attributed(
            &parts.headers,
            route.as_deref().unwrap_or("unknown"),
            peer,
            None,
            ApiError::unauthorized(),
            "unauthorized",
        )
        .await;
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "unauthorized" })),
        )
            .into_response();
    }
    // Every subscribe/resume/refusal is an audit line (backend §5). No body, id or secret is written.
    let audit_line = |status: u16, detail: Option<&'static str>| audit::Entry {
        ts_ms: now_ms,
        kind: if status < 400 {
            "ops_view"
        } else {
            "ops_denied"
        },
        device_id: None,
        status,
        detail,
        tool: None,
        txn: None,
        token_id: None,
        caller: Some(audit::Caller::Client),
        machine_seq: None,
        trace: None,
        actor: actor.as_deref(),
    };
    match ops::capability::authorize(&viewer, &path, app.ops.mode, has_bearer) {
        Ok(()) => {
            // `/ops/health` is the one route an anonymous caller can reach: a diagnostic shape
            // with no principal to attribute an action to. It writes no audit line, so
            // unauthenticated traffic can never rotate the operator's audit history (F-D); an
            // authenticated view is audited, and a refusal is audited only when it proved a
            // credential (the anonymous refusal went to the denial log above).
            if operator.is_some() {
                let _ = app
                    .audit
                    .append(&audit_line(200, Some("ops_view_granted")))
                    .await;
            }
            parts.extensions.insert(viewer);
            parts.extensions.insert(actor.clone());
            next.run(axum::extract::Request::from_parts(parts, body))
                .await
        }
        Err(refusal) => {
            let status = refusal.status().as_u16();
            let _ = app
                .audit
                .append(&audit_line(status, Some(refusal.code())))
                .await;
            refusal.into_response()
        }
    }
}

/// Every answer this console gives is for one request, and a cache that disagrees is how a browser
/// keeps running yesterday's page — or yesterday's `{"authenticated":false}` — after a deploy or a
/// login. One layer says so instead of a list of routes that has to stay complete as routes are added.
///
/// The one exception is a screen capture: it answers its own `private, max-age=60`, because the image
/// is the operator's own and a minute of browser cache saves the second fetch that opening the same
/// row again would cost.
async fn no_store(request: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let is_shot = request.uri().path().starts_with("/activity/shot/");
    let mut response = next.run(request).await;
    // Only a served image keeps its own header. A 401 or a 404 on the same path is no-store like
    // everything else, so a refusal is never what a browser shows after the operator signs in.
    if !(is_shot && response.status() == StatusCode::OK) {
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
    }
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

/// Sign the operator in when Cloudflare Access already identified them.
///
/// The React page reads the Access header on `/session` directly, but `/next` still benefits: an
/// old bookmark arrives at the login-link shim already identified, and this mints the same cookie
/// the shim would otherwise make the browser earn again. The answer sets the cookie for the next
/// request; injecting it rather than redirecting keeps a browser that refuses cookies from
/// looping between the cookie and the page.
///
/// GET `/next` only: a cross-site form POST that the edge happens to authenticate must not be able
/// to mint a session, and the API's bearer tokens are not cookies.
async fn access_sign_in(
    State(app): State<AppState>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let path = request.uri().path();
    let is_page = request.method() == axum::http::Method::GET && path == "/next";
    if !is_page || cookie_session(&app, request.headers()).is_some() {
        return next.run(request).await;
    }
    let (operator, access) = app.identity(request.headers());
    if operator.map(|operator| operator.via) != Some("access") {
        // A header that was there and did not verify is the case a person cannot see from the
        // page: the card says "did not accept", and this line is what proves the edge delivered
        // anything at all. A header that is absent is not an event — every signed-out visit to a
        // console without Access would write one.
        if access.configured && access.header && access.error.is_some() {
            app.record(
                "auth",
                None,
                StatusCode::UNAUTHORIZED,
                Some("access refused"),
            )
            .await;
        }
        return next.run(request).await;
    }

    let Ok(workspace) = local_workspace(&app) else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The sign-in could not be completed.",
        )
            .into_response();
    };
    let (_session, token) = new_session(
        &app,
        "access",
        &workspace.id,
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let cookie = format!("{SESSION_COOKIE}={}", hex::encode(&token));
    let combined = match request
        .headers()
        .get(header::COOKIE)
        .and_then(|value| value.to_str().ok())
    {
        Some(existing) => format!("{cookie}; {existing}"),
        None => cookie,
    };
    request.headers_mut().insert(
        header::COOKIE,
        HeaderValue::from_str(&combined).expect("a session cookie is a valid header value"),
    );
    let secure = secure_cookie(&app, request.headers());
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .append(header::SET_COOKIE, session_cookie(&token, secure));
    response
}

/// Any path the router does not own. **A TYPED OR SHARED PATH IS A PERSON, NOT A BOT** (the hundred-and-forty-fourth list).
///
/// Measured 2026-11-12 against the live console: `GET /activity` answered **404 with an empty body** — a blank page. The page
/// routes in the URL's HASH (`/#/activity`), which is a fine decision for links this page makes and a trap for every link a
/// person types, pastes or shares: the URL names a destination and the console answers nothing at all. A path that LOOKS like a
/// destination now answers a redirect to `/#<path>`, so the page a person asked for is the page they get.
///
/// **AND EVERYTHING ELSE IS STILL A PLAIN 404.** A client probing an API must not be handed the page: `/api/…`, `/mcp`, the
/// device and audit namespaces and any path whose last segment carries a dot (a file) keep the old answer, which is the
/// honest one.
async fn not_found(uri: axum::http::Uri) -> Response {
    let path = uri.path();
    const NOT_A_PAGE: &[&str] = &[
        "/api",
        "/mcp",
        "/devices",
        "/fleet",
        "/audit",
        "/tokens",
        "/grants",
        "/events",
        "/installer",
        "/mesh",
        "/terminal",
        "/denials",
        "/health",
        "/app",
        "/next",
        "/session",
        "/logout",
        "/enroll",
        "/activity/shot",
        "/favicon",
    ];
    let looks_like_a_page = !NOT_A_PAGE.iter().any(|prefix| path.starts_with(prefix))
        && !path.rsplit('/').next().unwrap_or("").contains('.');
    if !looks_like_a_page {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::SEE_OTHER;
    // **THE PAGE'S OWN FRAGMENT SPELLING** (`surface-link.ts`: `#activity`, `#device/<tab>`), not a path with a slash: the
    // first version of this redirect emitted `/#/activity`, the page did not recognise it and silently fell back to `#home`
    // — measured 2026-11-12 in a browser, one round after the redirect landed.
    let fragment = path.trim_start_matches('/');
    match format!("/#{fragment}").parse() {
        Ok(location) => {
            response
                .headers_mut()
                .insert(axum::http::header::LOCATION, location);
            response
        }
        // A path that cannot be a header is not a page this console can name; the plain answer is the safe one.
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

/// One installer the selection rule found: the file both installer routes answer with.
struct InstallerFile {
    path: PathBuf,
    filename: String,
    version: String,
    size_bytes: u64,
    modified: SystemTime,
}

/// The version an installer's filename carries, or `None` when the name is not the convention.
fn installer_version(filename: &str) -> Option<&str> {
    let version = filename
        .strip_prefix(INSTALLER_PREFIX)?
        .strip_suffix(INSTALLER_SUFFIX)?;
    // A publish since 2.0.0 names its channel after the version, so both channels of one version can
    // sit in one directory. The channel is not part of the version a page displays.
    let version = version
        .strip_suffix("-canary")
        .or_else(|| version.strip_suffix("-stable"))
        .unwrap_or(version);
    // An empty middle is not a version, and a route must not report one.
    (!version.is_empty()).then_some(version)
}

/// The newest staged installer under `<data>/installer`, at the production cap.
fn newest_installer(data: &std::path::Path) -> Option<InstallerFile> {
    newest_installer_up_to(data, MAX_INSTALLER_BYTES)
}

/// The newest installer under `<data>/installer` no larger than `max_bytes`.
///
/// One rule serves both routes: a regular file whose name is `SummriseSetup-<version>.exe`, newest
/// modification time first, with the filename as the tie-break so two reads cannot disagree. A
/// missing or unreadable directory, an unreadable entry and an over-cap file are all `None`; the
/// routes then answer "no installer", never a 500. The cap is a parameter for the same reason the
/// audit cap is one: a unit test can exercise it with six bytes instead of a 512 MiB fixture.
fn newest_installer_up_to(data: &std::path::Path, max_bytes: u64) -> Option<InstallerFile> {
    let entries = std::fs::read_dir(data.join(INSTALLER_DIR)).ok()?;
    let mut newest: Option<InstallerFile> = None;
    for entry in entries.flatten() {
        // A directory or a link named like an installer is not one. `file_type` does not follow
        // links, so the console serves a file the deployment staged, not whatever a link names.
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(filename) = entry.file_name().into_string() else {
            continue;
        };
        let Some(version) = installer_version(&filename).map(str::to_owned) else {
            continue;
        };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        // The cap is a property of the candidate: a file that is too large is not an installer
        // this console hands out, however new it is.
        if metadata.len() > max_bytes {
            continue;
        }
        // A moment the filesystem cannot state is the oldest possible one, not an invented now.
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        let candidate = InstallerFile {
            path: entry.path(),
            filename,
            version,
            size_bytes: metadata.len(),
            modified,
        };
        let wins = match &newest {
            None => true,
            Some(current) => {
                candidate.modified > current.modified
                    || (candidate.modified == current.modified
                        && candidate.filename > current.filename)
            }
        };
        if wins {
            newest = Some(candidate);
        }
    }
    newest
}

/// `GET /installer`: the release installer the console was given, and the facts a person needs
/// before downloading it.
///
/// The version is the filename's; the size and sha256 are the bytes the download would serve.
/// Nothing is cached and nothing is invented: a missing directory, and a file that vanished or
/// grew between selection and read, are the same `{"available": false}` answer the page can state
/// honestly.
async fn installer_facts(State(app): State<AppState>, _: OperatorSession) -> Json<Value> {
    let Some(installer) = newest_installer(&app.data) else {
        return Json(json!({ "available": false }));
    };
    match tokio::fs::read(&installer.path).await {
        // The facts are the bytes this answer hashed: if the file changed size after selection,
        // describing it would be describing a different file than the one read.
        Ok(bytes)
            if installer.size_bytes <= MAX_INSTALLER_BYTES
                && bytes.len() as u64 == installer.size_bytes =>
        {
            Json(json!({
                "available": true,
                "filename": installer.filename,
                "version": installer.version,
                "size_bytes": installer.size_bytes,
                "sha256": hex::encode(&sha2::Sha256::digest(&bytes)),
            }))
        }
        // The facts must not describe a file the download would refuse.
        _ => Json(json!({ "available": false })),
    }
}

/// `GET /installer/download`: the same file `/installer` described, as an attachment.
///
/// The page's link is same-origin, so the browser sends the HttpOnly session cookie and the gate
/// is the one every operator route has; the global middleware adds `no-store`. No installer is a
/// JSON 404 with a stable code, which the page can tell from an edge refusal.
async fn installer_download(State(app): State<AppState>, _: OperatorSession) -> Response {
    let Some(installer) = newest_installer(&app.data) else {
        return ApiError::not_found("no_installer").into_response();
    };
    let bytes = match tokio::fs::read(&installer.path).await {
        Ok(bytes) if bytes.len() as u64 <= MAX_INSTALLER_BYTES => bytes,
        _ => return ApiError::not_found("no_installer").into_response(),
    };
    let disposition = format!("attachment; filename=\"{}\"", installer.filename);
    let Ok(disposition) = HeaderValue::from_str(&disposition) else {
        // A name that cannot be a header value cannot be handed out safely.
        return ApiError::not_found("no_installer").into_response();
    };
    (
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            ),
            (header::CONTENT_DISPOSITION, disposition),
        ],
        axum::body::Bytes::from(bytes),
    )
        .into_response()
}

/// `GET /health`: unauthenticated, and deliberately so — a supervisor and a human need one route
/// that answers before any credential has been presented. It reads only counts, never a secret.
///
/// It is control, not page: it reports the registry's count, each channel's liveness, the peak
/// outbound queue and whether Access is configured — facts the page role must not hold.
async fn health(State(app): State<AppState>) -> Json<Health> {
    let devices = lock(&app.devices);
    let online = devices
        .list()
        .iter()
        .filter(|device| app.channels.online_for(&device.owner, &device.id))
        .count();
    let stage = crate::cutover::reported_stage();
    Json(Health {
        status: "ok",
        devices: devices.len(),
        online,
        presence_window_ms: PRESENCE_WINDOW.as_millis() as u64,
        max_epoch_credential_age_ms: summrise_core::grant::MAX_EPOCH_CREDENTIAL_AGE_MS,
        control_pending: app.channels.control_pending(),
        control_stuck: app.channels.control_stuck((app.now)()),
        uptime_s: app.started.elapsed().as_secs(),
        access_configured: app.access.is_some(),
        max_queued_frames: app.channels.peak_queued_frames(),
        version: app.version.clone(),
        features: HealthFeatures {
            service_uri: 1,
            resolve: crate::router::enabled().then_some(1),
            cutover: stage.version(),
            // With no route issuer in this build a call always takes the relay; a stage that
            // asks for the mesh is reported as requested, never served as if it were.
            data_plane: stage
                .data_plane(crate::cutover::ROUTE_ISSUER_AVAILABLE)
                .version(),
            presence_view: 1,
            control_ack: 1,
            // The mint route is mounted exactly when this is set; the page asks only when it sees
            // the capability, so a console without it never receives a holder start.
            assertion: app.c1_assertions.then_some(1),
        },
    })
}

/// `POST /auth`: exchange the operator token for a session token.
/// `GET /session`: whether this request already carries an operator identity — an Access
/// assertion, a bearer session, or the page's own cookie.
///
/// The page calls it on load: when Access verified the request, there is no token to type, and the
/// answer says so. It never returns a credential — only whether one is needed.
#[derive(serde::Serialize)]
struct SessionProbe {
    authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    via: Option<&'static str>,
    /// What the console made of the Access identity. The page shows this when it has to draw the
    /// login box, so "Access did not sign me in" stops being indistinguishable from "the session
    /// expired an hour ago and this tab never noticed".
    access: AccessReport,
}

/// The three facts that explain a login box that appeared while Access was supposed to be the
/// identity: whether the trust is configured, whether the header arrived, and why it was refused.
#[derive(Serialize)]
pub(crate) struct AccessReport {
    configured: bool,
    header: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

async fn session_probe(
    State(app): State<AppState>,
    headers: HeaderMap,
    peer: Option<ConnectInfo<SocketAddr>>,
    entry: Option<Extension<crate::entry::EntryPrincipal>>,
) -> Json<SessionProbe> {
    let (operator, access) = app.identity_from(
        &headers,
        peer.map(|ConnectInfo(address)| address.ip()),
        entry.as_ref().map(|Extension(entry)| entry),
    );
    // A page session travels in the cookie, and the probe can be asked with one: `identity` reads
    // the bearer, so the cookie is the fallback that makes `via: "session"` mean what it says.
    let operator = operator.or_else(|| {
        cookie_session(&app, &headers).map(|session| Operator {
            email: None,
            via: "session",
            role: session.role,
            principal: session.principal,
        })
    });
    match operator {
        Some(operator) => Json(SessionProbe {
            authenticated: true,
            email: operator.email,
            via: Some(operator.via),
            access,
        }),
        None => Json(SessionProbe {
            authenticated: false,
            email: None,
            via: None,
            access,
        }),
    }
}

/// Remove the session whose token hash is `token_hash`, persisting the removal before adopting it.
///
/// A session that cannot be written out must stay live: adopting the removal in memory and only
/// logging a failed save leaves the signed-out token in `sessions.json`, where the next start
/// re-admits it — a cookie accepted after logout.
pub(crate) fn end_session(app: &AppState, token_hash: &[u8; 32]) -> Result<(), String> {
    let next: Vec<crate::auth::Session> = {
        let sessions = lock(&app.sessions);
        sessions
            .iter()
            .filter(|session| !constant_time_eq(&session.token_hash, token_hash))
            .cloned()
            .collect()
    };
    crate::auth::save_sessions(&app.data, &next).map_err(|error| error.to_string())?;
    *lock(&app.sessions) = next;
    Ok(())
}

/// `POST /logout`: end the operator session this request presents.
///
/// The session list is memory, like the session itself, so removing the matching token is the whole
/// of logout. The token compared is the one the request presents, so another operator's session is
/// untouched. It answers 200 with `{"access_logout": <url or null>}`: an Access identity has no
/// in-memory token (the identity provider owns that session), so the URL is how the page ends the
/// edge's session; a request that arrived with a token or a cookie alone gets `null`, because there
/// is no edge session to end. The page clears regardless of the answer. No audit line on purpose —
/// session lifecycle is not a device action.
async fn logout(State(app): State<AppState>, _: OperatorSession, headers: HeaderMap) -> Response {
    // Either credential identifies the session to end; the cookie is also cleared so the browser
    // stops presenting a session the console has already forgotten.
    let token_hash = bearer_secret(&headers)
        .map(|presented| hash_of(&presented))
        .or_else(|| cookie_session(&app, &headers).map(|session| session.token_hash));
    if let Some(token_hash) = token_hash {
        if let Err(error) = end_session(&app, &token_hash) {
            eprintln!("summrise-console: the sessions could not be persisted: {error}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    }
    // The cookie is ours; the identity is the edge's. Behind Access, clearing only ours is undone by
    // the next request the edge authenticates, so the answer names the edge's logout for the page to
    // follow — but only for a request that actually carried an assertion. A token-only operator on an
    // Access-configured console never had an edge session, and sending them to Cloudflare's logout
    // would be a dead end (this is what `/next/logout` did with a redirect before the maud pages were
    // deleted).
    let access_logout = match &app.access {
        Some(access) if crate::access::Access::carried(&headers) => access
            .issuer()
            .map(|issuer| format!("{}/cdn-cgi/access/logout", issuer.trim_end_matches('/'))),
        _ => None,
    };
    let mut response = Json(json!({ "access_logout": access_logout })).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        clear_session_cookie(secure_cookie(&app, &headers)),
    );
    response
}

/// The sentence a refused operator token needs: what to type, and where the right value lives.
fn bad_operator_token() -> ApiError {
    ApiError::unauthorized().saying(
        "that token was not accepted; the operator token is the 64 hex characters in the file \
         named by --operator-token-file",
    )
}

/// Verify the operator's secret: a typed token, or a one-time login code. `/auth` is the caller,
/// and the denial line is written here so every sign-in failure records the same thing.
async fn operator_from_credentials(
    app: &AppState,
    code: Option<&str>,
    token: Option<&str>,
) -> Result<(), ApiError> {
    let accepted = if let Some(code) = code {
        let now = (app.now)();
        match crate::store::spend_login_code(&app.data, code, now) {
            Ok(()) => true,
            Err(reason) => {
                eprintln!("summrise-console: refused a login code: {reason}");
                return Err(app
                    .refuse_as(
                        None,
                        ApiError::unauthorized().saying(
                            "that sign-in code was not accepted; it may have expired, been used, \
                             or belong to another workspace. Mint a new one with --login-link",
                        ),
                        "bad_login_code",
                    )
                    .await);
            }
        }
    } else {
        let Some(presented) = token.and_then(hex::decode_32) else {
            return Err(app
                .refuse_as(None, bad_operator_token(), "bad_operator_token")
                .await);
        };
        constant_time_eq(&presented, &app.operator_token)
    };
    if !accepted {
        return Err(app
            .refuse_as(None, bad_operator_token(), "bad_operator_token")
            .await);
    }
    Ok(())
}

/// Mint one session, drop the expired ones, and return it with the token the caller must present.
///
/// The file is written here rather than on a timer: a session the operator can use must survive the
/// next restart, and a session that is not on disk is one a deploy forgets.
/// The console's local workspace for a sign-in. Task 8 adds `workspace` to `AppState`; until then
/// the callers below resolve it from `workspace.json` at mint time, never from a cached id.
fn local_workspace(app: &AppState) -> Result<Workspace, StartupError> {
    Workspace::local(&app.data)
}

/// Mint a session, persist it, and write the audit line that says how it was bought.
///
/// `via` is one of `access`, `token`, `login-link`. The line is written here rather than at each
/// caller so no future way in can forget it: the audit is where "did the edge deliver the header?"
/// gets answered, and an answer with holes is not an answer.
pub(crate) async fn new_session(
    app: &AppState,
    via: &'static str,
    workspace: &WorkspaceId,
    role: Role,
    principal: PrincipalId,
) -> (Session, [u8; 32]) {
    let now = (app.now)();
    let token = new_session_token();
    let session = Session {
        token_hash: hash_of(&token),
        expires_at_ms: now.saturating_add(SESSION_LIFETIME_MS),
        csrf: random_32(),
        workspace: *workspace,
        // The operator token, the login code and the edge identities are the owner's way in; a
        // join passes the role its code carried and a freshly minted principal id.
        role,
        principal,
    };
    {
        let mut sessions = lock(&app.sessions);
        sessions.retain(|session| session.expires_at_ms > now);
        sessions.push(session.clone());
        if sessions.len() > MAX_SESSIONS {
            sessions.sort_by_key(|session| session.expires_at_ms);
            let excess = sessions.len() - MAX_SESSIONS;
            sessions.drain(..excess);
        }
    }
    if let Err(error) = crate::auth::save_sessions(&app.data, &lock(&app.sessions)) {
        eprintln!("summrise-console: the sessions could not be persisted: {error}");
    }
    app.record("auth", None, StatusCode::OK, Some(via)).await;
    (session, token)
}

/// The stored form of a session token: its SHA-256 bytes, never the token.
pub(crate) fn hash_of(token: &[u8; 32]) -> [u8; 32] {
    let mut hash = [0u8; 32];
    hash.copy_from_slice(&sha2::Sha256::digest(token));
    hash
}

async fn authenticate(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<AuthRequest>,
) -> Result<Response, ApiError> {
    // CSRF-1 phase 2 (login CSRF): a browser sign-in POST names its origin;
    // a foreign one must not mint a session into the victim's browser.
    if sign_in_origin_refused(&headers, app.allowed_origins.as_deref()) {
        return Err(app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await);
    }
    operator_from_credentials(&app, request.code.as_deref(), request.token.as_deref()).await?;
    // A session is a thing that happened. It has no device, so it goes in as `auth` with the
    // detail a reader needs and nothing about the credential itself.
    let Ok(workspace) = local_workspace(&app) else {
        return Err(ApiError::internal());
    };
    let (session, token) = new_session(
        &app,
        "token",
        &workspace.id,
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    // THE COOKIE IS THE SESSION, and the token in the body is for clients that already speak the
    // header. Keeping a bearer in the page's JavaScript was the half-step the React port shipped
    // with: it costs a re-typed operator token on every reload, and the design's target is an
    // HttpOnly cookie the page cannot read and does not have to remember.
    let mut response = Json(AuthResponse {
        token: hex::encode(&token),
        expires_at_ms: session.expires_at_ms,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    Ok(response)
}

/// The cookie name the page uses. The console's own session, for the page and for the JSON API.
const SESSION_COOKIE: &str = "summrise_session";

fn cookie_session(app: &Inner, headers: &HeaderMap) -> Option<Session> {
    let presented = headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|part| part.trim().strip_prefix("summrise_session="))
        .find_map(hex::decode_32)?;
    let now = (app.now)();
    let token_hash = hash_of(&presented);
    let sessions = lock(&app.sessions);
    sessions
        .iter()
        .find(|session| {
            constant_time_eq(&session.token_hash, &token_hash) && now < session.expires_at_ms
        })
        .cloned()
}

/// Whether the edge signalled HTTPS for this request. The header is
/// unauthenticated, so it may widen nothing on its own: CSRF-1 uses it only
/// to pick the derived expected origin's scheme and to lift the loopback
/// exception in [`secure_cookie`].
fn forwarded_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("https"))
}

/// How the session cookie earns its `Secure` attribute (CSRF-1 §8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecureCookieMode {
    /// `SUMMRISE_CONSOLE_SECURE_COOKIE=1`: always `Secure`.
    Always,
    /// `=0`: never `Secure`, the plaintext-deployment escape hatch. Loading
    /// this mode warns once at startup.
    Never,
    /// Unset: `Secure` by default, except plain-HTTP loopback development.
    Auto,
}

/// Parse `SUMMRISE_CONSOLE_SECURE_COOKIE`: unset is automatic, `1`/`0` are
/// the two forced modes, and anything else fails startup naming the var.
fn parse_secure_cookie(value: Option<String>) -> Result<SecureCookieMode, StartupError> {
    match value.as_deref().map(str::trim) {
        None => Ok(SecureCookieMode::Auto),
        Some("1") => Ok(SecureCookieMode::Always),
        Some("0") => Ok(SecureCookieMode::Never),
        Some(other) => Err(StartupError::EnvValue {
            name: SECURE_COOKIE_ENV,
            value: other.to_owned(),
        }),
    }
}

/// Parse `SUMMRISE_CONSOLE_ALLOWED_ORIGINS` into whole origins.
///
/// Entries are comma-separated, trimmed, and stored without a trailing
/// slash (the scheme lowercased). An all-empty value is "unset" and derives
/// from the request Host instead. Any malformed entry — a bare host with no
/// scheme, a path/query/fragment, a non-http(s) scheme, a wildcard — fails
/// startup: the error text is the only guard against an operator writing a
/// host-only list the device door would have accepted.
fn parse_allowed_origins(value: Option<String>) -> Result<Option<Vec<String>>, StartupError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let mut origins = Vec::new();
    for part in value.split(',') {
        let item = part.trim().trim_end_matches('/');
        if item.is_empty() {
            continue;
        }
        if !valid_allowed_origin(item) {
            return Err(StartupError::EnvValue {
                name: ALLOWED_ORIGINS_ENV,
                value: item.to_owned(),
            });
        }
        let (scheme, authority) = item.split_once("://").expect("validated above");
        origins.push(format!("{}://{authority}", scheme.to_ascii_lowercase()));
    }
    if origins.is_empty() {
        Ok(None)
    } else {
        Ok(Some(origins))
    }
}

/// One configured origin: `http(s)://authority`, authority non-empty and
/// free of whitespace and the `/ \ @ ? # *` metacharacters, total length
/// bounded. Ports ride inside the authority, literally.
fn valid_allowed_origin(item: &str) -> bool {
    if item.is_empty() || item.len() > 261 {
        return false;
    }
    let Some((scheme, authority)) = item.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    !authority.is_empty()
        && !authority.contains(|c: char| {
            c.is_whitespace() || matches!(c, '/' | '\\' | '@' | '?' | '#' | '*')
        })
}

/// The host part of a Host header value, lowercased, port and brackets
/// removed — the device door's `normalized_host` semantics restated for the
/// loopback test. A bare IPv6 literal keeps its colons.
fn normalized_host_name(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let host = if let Some(rest) = value.strip_prefix('[') {
        let end = rest.find(']')?;
        &rest[..end]
    } else {
        match value.rsplit_once(':') {
            Some((host, port))
                if !host.contains(':')
                    && !port.is_empty()
                    && port.bytes().all(|b| b.is_ascii_digit()) =>
            {
                host
            }
            _ => value,
        }
    };
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

/// Whether this request's Host names loopback (`localhost`, `127.0.0.1`,
/// `::1`), so automatic Secure mode can keep plain-HTTP local development
/// working. A missing Host is not loopback: the default stays fail-closed.
fn is_loopback_host(headers: &HeaderMap) -> bool {
    headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .and_then(normalized_host_name)
        .is_some_and(|host| matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"))
}

/// Whether the session cookie minted or cleared for this request carries
/// `Secure` (CSRF-1 §8, replacing the old proto-only `secure_request`).
///
/// Auto is secure by default — an edge that forgets `x-forwarded-proto`, and
/// any future direct-TLS deployment, get the attribute — with one exception:
/// a loopback Host with no HTTPS signal keeps plain-HTTP local development
/// working. A plaintext LAN deployment therefore fails closed (browsers
/// refuse the cookie) until the operator sets `SECURE_COOKIE_ENV=0`.
fn secure_cookie(inner: &Inner, headers: &HeaderMap) -> bool {
    match inner.secure_cookie {
        SecureCookieMode::Always => true,
        SecureCookieMode::Never => false,
        SecureCookieMode::Auto => forwarded_https(headers) || !is_loopback_host(headers),
    }
}

/// The one expected origin derived from this request when no env list is
/// set: `{scheme}://{host}` from the raw Host header (port included, a
/// wildcard Host refused) and the forwarded-proto signal. A cross-site
/// form's Origin is the attacker's full origin, so flipping the scheme can
/// never turn a foreign origin into this derived one; production edges in
/// front of a public name should still set the env list (§4.2).
fn derived_origin(headers: &HeaderMap) -> Option<String> {
    let host = headers.get(header::HOST)?.to_str().ok()?.trim();
    if host.is_empty() || host.contains('*') || host.chars().any(|c: char| c.is_whitespace()) {
        return None;
    }
    let scheme = if forwarded_https(headers) {
        "https"
    } else {
        "http"
    };
    Some(format!("{scheme}://{host}"))
}

/// Whether this request's `Origin` is one the console expects: an exact
/// whole-string, ASCII-case-insensitive match (trailing slash dropped,
/// ports literal) against the env list when set, else the derived origin.
/// `Origin: null` and an unreadable Origin header never match.
fn origin_matches(headers: &HeaderMap, allowed: Option<&[String]>) -> bool {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let origin = origin.trim().trim_end_matches('/');
    if let Some(allowed) = allowed.filter(|list| !list.is_empty()) {
        return allowed
            .iter()
            .any(|expected| origin.eq_ignore_ascii_case(expected.trim_end_matches('/')));
    }
    derived_origin(headers).is_some_and(|expected| origin.eq_ignore_ascii_case(&expected))
}

/// Whether any ambient credential rides this request (existence only; the
/// handler still verifies the value): the session cookie in any Cookie
/// header segment, a configured Access assertion header, or a configured
/// trusted proxy's identity header.
fn has_ambient_credential(
    headers: &HeaderMap,
    access_configured: bool,
    trusted_proxy_configured: bool,
) -> bool {
    let cookie = headers.get_all(header::COOKIE).iter().any(|value| {
        value.to_str().is_ok_and(|text| {
            text.split(';').any(|part| {
                part.trim()
                    .strip_prefix(SESSION_COOKIE)
                    .is_some_and(|rest| rest.starts_with('='))
            })
        })
    });
    cookie
        || (access_configured && headers.contains_key(crate::access::ACCESS_HEADER))
        || (trusted_proxy_configured && headers.contains_key(PROXY_IDENTITY_HEADER))
}

/// The CSRF-1 predicate, in order: safe methods pass; a verified entry
/// principal passes (L2 Q5 — the dispatch is itself the authentication); a
/// Bearer Authorization passes (a browser cross-site request cannot forge
/// the custom header); with no ambient credential there is nothing to ride,
/// so the request passes; otherwise the Origin must match, and a missing
/// or unreadable Origin refuses — deliberately stricter than the device
/// door, which lets `Sec-Fetch-Site: same-origin` stand in (pack D1).
///
/// Pure: no I/O, no locks, no clock. `origin_gate` is its only caller beside
/// the tests.
fn csrf_origin_ok(
    method: &axum::http::Method,
    headers: &HeaderMap,
    has_entry_principal: bool,
    allowed: Option<&[String]>,
    access_configured: bool,
    trusted_proxy_configured: bool,
) -> bool {
    use axum::http::Method;
    if matches!(
        *method,
        Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
    ) {
        return true;
    }
    if has_entry_principal {
        return true;
    }
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split_whitespace()
                .next()
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("bearer"))
        });
    if bearer {
        return true;
    }
    if !has_ambient_credential(headers, access_configured, trusted_proxy_configured) {
        return true;
    }
    origin_matches(headers, allowed)
}

/// CSRF-1 phase 2 for the credential-bearing sign-ins (`/auth`, `/join`):
/// an Origin present must match the expected set; absent that, a
/// `Sec-Fetch-Site` present must say `same-origin` (`none` does not pass —
/// these are fetch POSTs, not navigations); with neither marker the caller
/// is not a browser riding ambient authority and the credential in the body
/// decides, as today (the entry exchange arrives exactly this way).
fn sign_in_origin_refused(headers: &HeaderMap, allowed: Option<&[String]>) -> bool {
    if headers.contains_key(header::ORIGIN) {
        return !origin_matches(headers, allowed);
    }
    if let Some(site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        return !site.trim().eq_ignore_ascii_case("same-origin");
    }
    false
}

/// CSRF-1 phase 2 for `GET /next?code=…`: only a top-level navigation
/// (`none`, `same-origin`, or no marker) may redeem the code. A cross-site
/// or same-site fetch marker refuses before the code is spent.
fn login_link_cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.trim().eq_ignore_ascii_case("cross-site")
                || value.trim().eq_ignore_ascii_case("same-site")
        })
}

fn session_cookie(token: &[u8; 32], secure: bool) -> HeaderValue {
    let mut cookie = format!(
        "{SESSION_COOKIE}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}",
        hex::encode(token),
        SESSION_LIFETIME_MS / 1000
    );
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("a valid Set-Cookie")
}

/// The clear mirrors [`session_cookie`]'s attributes, `Secure` included: a clear that drops them is
/// a different cookie in every browser that checks.
fn clear_session_cookie(secure: bool) -> HeaderValue {
    let mut cookie = format!("{SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("a valid Set-Cookie")
}

fn terminal_refusal(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// The sentence a refused [`device_tool`] carried, for the terminal stream's `fault` event.
async fn refusal_sentence(response: Response) -> String {
    let (_, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 64 * 1024).await else {
        return "the device refused the call".to_owned();
    };
    let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    value
        .get("error")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| "the device refused the call".to_owned())
}

/// One tool call on the operator's own authority, relayed through the device's channel.
///
/// The console session is the credential — the same rule `/mcp` follows: a signed-in operator may
/// use every tool on the named device, destructive ones included. The device's answer is the tool's
/// own text; this function returns it unchanged so a refusal keeps its sentence.
async fn device_tool(
    app: &AppState,
    device_id: &str,
    tool: &str,
    arguments: Value,
    poll: bool,
) -> Result<String, Box<Response>> {
    let scope = crate::channels::TokenScope {
        token_id: "operator".to_owned(),
        device_id: device_id.to_owned(),
        scopes: vec!["*".to_owned()],
        allow_destructive: true,
        expires_at_ms: None,
        claims: None,
    };
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let reply = match proxy_reply(
        app,
        device_id,
        &RequestAuth::Token(&scope),
        CallIdentity {
            caller: Caller::Console,
            token_id: None,
            poll,
            // The page's own terminal stream: a person watching a session, so the console opens
            // the session's transaction if it has none.
            auto_txn: true,
        },
        request,
        StatusCode::BAD_REQUEST,
        None,
    )
    .await
    {
        Ok(reply) => reply,
        Err(response) => return Err(response),
    };
    let result = match reply {
        Reply::Result(result) => result,
        Reply::Error(error) => {
            // The device wraps its answer in the JSON-RPC envelope it would send an MCP client
            // (`{"jsonrpc","id","error":{...}}`), so the sentence is one level deeper.
            let sentence = error
                .get("error")
                .and_then(|body| body.get("message"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| error.to_string());
            return Err(Box::new(terminal_refusal(
                StatusCode::BAD_GATEWAY,
                &sentence,
            )));
        }
    };
    // The device's `result` is the JSON-RPC envelope it would send an MCP client, not the bare
    // `{content, isError}`: the tool's text sits under `result.result.content`.
    let body = result.get("result").unwrap_or(&result);
    let text = body
        .get("content")
        .and_then(Value::as_array)
        .and_then(|content| content.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if body
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(Box::new(terminal_refusal(StatusCode::BAD_GATEWAY, text)));
    }
    Ok(text.to_owned())
}

/// One `terminal.*` call, whose answer is the tool's JSON text.
async fn terminal_tool(
    app: &AppState,
    device_id: &str,
    tool: &str,
    arguments: Value,
    poll: bool,
) -> Result<Value, Box<Response>> {
    let text = device_tool(app, device_id, tool, arguments, poll).await?;
    serde_json::from_str(&text).map_err(|_| {
        Box::new(terminal_refusal(
            StatusCode::BAD_GATEWAY,
            "the device's answer was not JSON",
        ))
    })
}

/// Whether a device-supplied id is one shape an id may have: a path segment, not a path.
///
/// The page encodes ids into its own request paths, but the console is the one holding the
/// credential, so it refuses what it would never have produced: `session-3`, `5F61…` and the like.
fn as_session_id(raw: &str) -> Option<&str> {
    let valid = !raw.is_empty()
        && raw.len() <= 64
        && raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then_some(raw)
}

// ---- one open stream per terminal ---------------------------------------------------------------

/// How many terminal streams one console carries at once.
///
/// A stream is a parked `terminal.read` and one HTTP connection; the cap is what keeps a page that
/// reloads in a loop, or a dozen browser tabs, from parking a hundred device reads at once.
pub(crate) const MAX_TERMINAL_STREAMS: usize = 64;

/// How long one stream's device read parks before its answer comes back empty.
///
/// It has to fit inside [`crate::channels::REPLY_TIMEOUT`] (30 s) or every quiet stream would turn
/// into a 504 the moment the device went quiet; 20 s leaves the channel time to answer.
const TERMINAL_STREAM_WAIT_MS: u64 = 20_000;

/// The pause between reads for a device older than `wait_ms`.
///
/// A read with no wait returns whatever is buffered and returns at once, so a stream against such a
/// device would spin; this is the page's old 250 ms poll, tightened because the console — not a
/// browser over a WAN — is the caller.
const TERMINAL_STREAM_GAP: Duration = Duration::from_millis(120);

/// The live terminal streams, process-wide. A slot is held by the stream itself and released when
/// the client disconnects or the session ends.
static TERMINAL_STREAMS: AtomicUsize = AtomicUsize::new(0);

/// A slot in the stream pool, released on drop.
struct StreamSlot;

impl StreamSlot {
    fn acquire() -> Option<Self> {
        let previous = TERMINAL_STREAMS.fetch_add(1, Ordering::SeqCst);
        if previous < MAX_TERMINAL_STREAMS {
            Some(Self)
        } else {
            TERMINAL_STREAMS.fetch_sub(1, Ordering::SeqCst);
            None
        }
    }
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        TERMINAL_STREAMS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `GET /terminal/:device/:session/stream?from=N`: the session's output as server-sent events.
///
/// Three events cross it. `output` carries the bytes since the cursor, exactly what `terminal.read`
/// answered; `end` says the session ended (with the device's exit facts when it gave them); `fault`
/// carries the sentence a refused read produced, which is the same one the page showed when a poll
/// failed. A stream that ends without `end` is the link, not the session, and the page reconnects
/// from its cursor.
///
/// **THE CURSOR IS THE PAGE'S**, not the console's: `from` is where its xterm's output ends, so a
/// reconnect after a dropped connection replays only what was missed and never duplicates a byte.
async fn terminal_stream(
    State(app): State<AppState>,
    session: OperatorSession,
    Path((device_id, session_id)): Path<(String, String)>,
    Query(query): Query<TerminalStreamQuery>,
) -> Response {
    if let Err(error) = require_operator(&app, &session.principal).await {
        return error.into_response();
    }
    let Some(session_id) = as_session_id(&session_id) else {
        return (
            StatusCode::BAD_REQUEST,
            "a session id is letters, digits, - and _",
        )
            .into_response();
    };
    if let Err(error) = owned_address(&app, &device_id, WS_STREAM_DENIED) {
        return app
            .deny_from(
                Some(Caller::Console),
                audit_device_id(&device_id).as_deref(),
                error,
            )
            .await
            .into_response();
    }
    let Some(slot) = StreamSlot::acquire() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            [(header::RETRY_AFTER, HeaderValue::from_static("2"))],
            "too many terminal streams are open",
        )
            .into_response();
    };

    // **A DEVICE THAT CAN STREAM IS FOLLOWED, NOT POLLED.** The capability is advertised in its host
    // frame; a device that does not name it answers no subscribe frame at all, so the console would
    // wait out its reply bound on every attach. Without the capability, the parked-read pump below is
    // the stream, and the page cannot tell the two apart.
    if app.channels.has_cap(&device_id, "terminal.stream") {
        let scope = operator_scope(&device_id);
        let mut read = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "terminal.read",
                "arguments": { "id": session_id, "cursor": query.from },
            },
        });
        // The subscribe's one audited read is a call like any other: it rides the session's
        // transaction, its trace goes on the frame so the device's journal pair names it, and the
        // relay drops that pair rather than drawing the console's own read twice. A begin that
        // cannot be had falls through to the parked-read pump, which surfaces the same sentence.
        if tag_request(&app, &device_id, &mut read, true).await.is_ok() {
            let trace = app.channels.mint_trace();
            match app
                .channels
                .subscribe_for(
                    &device_id,
                    session_id,
                    query.from,
                    read,
                    &RequestAuth::Token(&scope),
                    &trace,
                    &app.principal().workspace,
                )
                .await
            {
                Ok((sub, stream, ack)) => {
                    // A tool-level refusal (the transaction was refused) is not a stream: stop the
                    // follow and let the pump answer with the device's sentence.
                    if !stream_ack_refused(&ack) {
                        return subscription_stream(app, device_id, sub, stream, ack, slot);
                    }
                    app.channels.unsubscribe(&device_id, sub);
                    drop(stream);
                }
                // A cross-workspace cursor is refused before any frame is queued: only the wire
                // code crosses. A transport failure still falls through to the parked-read pump.
                Err(StreamDenied::WorkspaceDenied(code)) => {
                    return ApiError::forbidden(code).into_response()
                }
                Err(StreamDenied::Request(_)) => {}
            }
        }
    }

    let state = TerminalStreamState {
        app,
        device: device_id,
        session: session_id.to_owned(),
        cursor: query.from,
        wait: true,
        done: false,
        _slot: slot,
    };
    // `unfold` is the loop: one item per event, and the state carries the cursor (and the slot)
    // from one item to the next. Nothing is written to the device here that the page could not have
    // asked for with `terminal.read` — the read, its authorization and its audit are the same ones.
    let events = futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if state.done {
                return None;
            }
            let mut arguments = json!({ "id": state.session, "cursor": state.cursor });
            if state.wait {
                arguments["wait_ms"] = json!(TERMINAL_STREAM_WAIT_MS);
            }
            match terminal_tool(&state.app, &state.device, "terminal.read", arguments, true).await {
                Ok(answer) => {
                    if let Some(next) = answer.get("cursor").and_then(Value::as_u64) {
                        state.cursor = next;
                    }
                    let data = answer
                        .get("data")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    if !data.is_empty() {
                        let payload = json!({ "data": data, "cursor": state.cursor });
                        return Some((
                            Ok::<Event, Infallible>(
                                Event::default().event("output").data(payload.to_string()),
                            ),
                            state,
                        ));
                    }
                    if answer.get("alive").and_then(Value::as_bool) == Some(false) {
                        let payload = json!({
                            "cursor": state.cursor,
                            "exit_code": answer.get("exit_code").cloned().unwrap_or(Value::Null),
                            "signal": answer.get("signal").cloned().unwrap_or(Value::Null),
                        });
                        state.done = true;
                        return Some((
                            Ok(Event::default().event("end").data(payload.to_string())),
                            state,
                        ));
                    }
                    if !state.wait {
                        // No wait field was accepted, so the read returned at once and empty.
                        tokio::time::sleep(TERMINAL_STREAM_GAP).await;
                    }
                }
                Err(response) => {
                    let status = response.status();
                    let sentence = refusal_sentence(*response).await;
                    // A device from before `wait_ms`: drop the field once and keep the stream, the
                    // same fallback the page made when it was the one calling `terminal.read`.
                    if state.wait && refuses_wait_ms(&sentence) {
                        state.wait = false;
                        continue;
                    }
                    let payload = json!({ "sentence": sentence, "status": status.as_u16() });
                    state.done = true;
                    return Some((
                        Ok(Event::default().event("fault").data(payload.to_string())),
                        state,
                    ));
                }
            }
        }
    });

    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(15)))
        .into_response();
    // A reverse proxy that buffers would hold every event until the stream ended, which is the one
    // way this route could be worse than the polling it replaces. `no-store` (the console's
    // middleware) is not enough: nginx honors this header and nothing else.
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// The stream's one query parameter.
#[derive(Deserialize)]
struct TerminalStreamQuery {
    /// The byte offset the page's terminal already shows; a reconnect resumes there.
    #[serde(default)]
    from: u64,
}

/// The cursor and the slot, carried from one event to the next.
struct TerminalStreamState {
    app: AppState,
    device: String,
    session: String,
    cursor: u64,
    /// Whether the device accepts `wait_ms`; a refusal switches this off for the stream's life.
    wait: bool,
    /// Set once a terminal event has been produced, so the next poll of the stream ends it.
    done: bool,
    /// Released when the stream is dropped.
    _slot: StreamSlot,
}

/// One terminal stream streamed by the device: the ack already in hand, then pushed frames.
struct TerminalSubscription {
    app: AppState,
    device: String,
    sub: u64,
    /// The pushed frames, in order.
    stream: tokio::sync::mpsc::Receiver<Value>,
    /// The ack's read, consumed as the stream's first frame.
    first: Option<Value>,
    done: bool,
    /// Released when the stream is dropped, after the subscription is stopped.
    _slot: StreamSlot,
}

impl Drop for TerminalSubscription {
    fn drop(&mut self) {
        // The page went away (or the session ended): stop the device following, and drop the sink
        // so any frame already in flight is discarded instead of queued for nobody.
        self.app.channels.unsubscribe(&self.device, self.sub);
    }
}

/// Serve a subscribed terminal as SSE.
fn subscription_stream(
    app: AppState,
    device: String,
    sub: u64,
    stream: tokio::sync::mpsc::Receiver<Value>,
    ack: Reply,
    slot: StreamSlot,
) -> Response {
    let first = match &ack {
        Reply::Result(result) => result_answer(result),
        // A refused subscribe is the same sentence a refused read showed; there is no stream to
        // serve, so the connection carries the fault and ends.
        Reply::Error(error) => Some(json!({ "error": reply_error_sentence(error) })),
    };
    let state = TerminalSubscription {
        app,
        device,
        sub,
        stream,
        first,
        done: false,
        _slot: slot,
    };
    let events = futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if state.done {
                return None;
            }
            // The ack is the read the device already answered; every later frame is pushed. A quiet
            // follow pushes nothing, so a receive that finds no frame is the one true end.
            let frame = match state.first.take() {
                Some(frame) => frame,
                None => match state.stream.recv().await {
                    Some(frame) => frame,
                    None => return None,
                },
            };
            match frame_step(&frame) {
                FrameStep::Send(event) => return Some((Ok::<Event, Infallible>(event), state)),
                FrameStep::Last(event) => {
                    state.done = true;
                    return Some((Ok::<Event, Infallible>(event), state));
                }
                // An empty read that is still alive is not an end: wait for the next frame.
                FrameStep::Skip => {}
            }
        }
    });
    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::default().interval(Duration::from_secs(15)))
        .into_response();
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

/// What one frame from a subscribed device contributes to the stream.
enum FrameStep {
    /// Send this event and keep following.
    Send(Event),
    /// Send this event and end the stream: an `end` or a `fault`.
    Last(Event),
    /// An empty read that is still alive: no event; wait for the next frame.
    Skip,
}

/// One frame from the device as the stream's next step.
///
/// A pushed `error` is the follow's fault; every other frame is the read-shaped answer the ack and
/// the pushes share.
fn frame_step(frame: &Value) -> FrameStep {
    if let Some(sentence) = frame.get("error").and_then(Value::as_str) {
        let payload = json!({ "sentence": sentence, "status": 502 });
        return FrameStep::Last(Event::default().event("fault").data(payload.to_string()));
    }
    read_event(frame)
}

/// One read-shaped answer (`{data, cursor, alive, exit_code, signal}`) as the stream's next step.
///
/// **An empty read that is still alive is not an end.** The subscription's ack for an up-to-date
/// cursor is exactly that frame — and the device sends no frame at all for a quiet follow — so it
/// is [`FrameStep::Skip`]; only `alive: false` ends the session.
fn read_event(answer: &Value) -> FrameStep {
    let cursor = answer.get("cursor").and_then(Value::as_u64);
    let data = answer
        .get("data")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !data.is_empty() {
        let payload = json!({ "data": data, "cursor": cursor });
        return FrameStep::Send(Event::default().event("output").data(payload.to_string()));
    }
    if answer.get("alive").and_then(Value::as_bool) == Some(false) {
        let payload = json!({
            "cursor": cursor,
            "exit_code": answer.get("exit_code").cloned().unwrap_or(Value::Null),
            "signal": answer.get("signal").cloned().unwrap_or(Value::Null),
        });
        return FrameStep::Last(Event::default().event("end").data(payload.to_string()));
    }
    FrameStep::Skip
}

/// The read answer inside one MCP tool result.
///
/// A device wraps its answer in the JSON-RPC envelope it would send an MCP client, so the tool's
/// text sits under `result.result.content`; a bare `{content, isError}` is accepted too.
fn result_answer(result: &Value) -> Option<Value> {
    let body = result.get("result").unwrap_or(result);
    let text = body
        .get("content")?
        .as_array()?
        .first()?
        .get("text")?
        .as_str()?;
    serde_json::from_str(text).ok()
}

/// Whether a subscription's ack is a tool-level refusal rather than a read.
///
/// A device that refuses the follow's `terminal.read` (a missing transaction, a dead session)
/// answers with MCP's `isError` result; there is no stream behind it, so the pump answers instead.
fn stream_ack_refused(ack: &Reply) -> bool {
    let Reply::Result(result) = ack else {
        return false;
    };
    result
        .get("result")
        .unwrap_or(result)
        .get("isError")
        .and_then(Value::as_bool)
        == Some(true)
}

/// The sentence inside a device's JSON-RPC error envelope.
fn reply_error_sentence(error: &Value) -> String {
    error
        .get("error")
        .and_then(|body| body.get("message"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| error.to_string())
}

/// Whether a refusal is the device not knowing `wait_ms`, which is a version fact, not a fault.
fn refuses_wait_ms(sentence: &str) -> bool {
    let lower = sentence.to_ascii_lowercase();
    [
        "wait_ms",
        "unknown field",
        "unknown argument",
        "additional propert",
        "input schema",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// The refusal for a console that already holds [`crate::codes::MAX_OUTSTANDING_CODES`] pairing codes.
///
/// The machine code stays `too_many_codes`; what changes is that a person reading the answer is
/// told **when a slot frees**. The wait is the earliest live code's expiry, rounded up to whole
/// minutes in the sentence and carried exactly in `retry_after_ms` / `Retry-After`.
///
/// The expiry is the fact the codes module found when it refused to mint: there is always a live
/// code at that point, so the sentence always names a real moment rather than a fallback.
fn too_many_codes(now_ms: u64, status: EnrollmentStatus) -> ApiError {
    let wait_ms = status
        .earliest_expires_at_ms
        .map_or(ENROLLMENT_TTL_MS, |earliest| {
            earliest.saturating_sub(now_ms).max(1)
        });
    let minutes = wait_ms.div_ceil(60_000).max(1);
    let unit = if minutes == 1 { "minute" } else { "minutes" };
    ApiError::too_many("too_many_codes")
        .saying(format!(
            "the console already holds {} pairing codes that no machine has spent; it keeps only their hashes, so a reloaded page cannot list or release them; the next one frees in about {minutes} {unit}, or sooner if a machine spends one",
            status.outstanding_codes
        ))
        .with_enrollment_status(status)
        // Nothing was issued, so waiting and asking again is safe.
        .retrying(wait_ms)
}

/// `POST /enroll`: the operator mints one one-time code for a device.
async fn enroll(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Result<Json<EnrollResponse>, ApiError> {
    // The code carries the verified principal's issuer workspace, never anything from the request.
    let principal = app.principal();
    let now = (app.now)();
    let (issued, status) = {
        let mut codes = lock(&app.codes);
        let issued = codes.issue_for(now, &principal.workspace);
        let status = codes.status(now);
        (issued, status)
    };
    let (code, expires_at_ms) = match issued {
        Ok(issued) => issued,
        Err(IssueError::TooMany) => {
            // The cap is not a fault the operator can fix by pressing again; the sentence says when
            // a slot frees, so the page can offer a wait instead of a dead end.
            return Err(app.deny(None, too_many_codes(now, status)).await);
        }
        Err(IssueError::Storage) => return Err(app.deny(None, ApiError::internal()).await),
    };

    app.record("enroll", None, StatusCode::OK, None).await;

    Ok(Json(EnrollResponse {
        code,
        expires_at_ms,
        status,
    }))
}

/// `GET /enroll/status`: the live, non-secret capacity facts for an authenticated operator.
async fn enroll_status(State(app): State<AppState>, _: OperatorSession) -> Json<EnrollmentStatus> {
    let now = (app.now)();
    Json(lock(&app.codes).status(now))
}

/// `POST /devices`: a device proves possession of a key and a one-time code, then receives the token
/// its channel uses.
///
/// The checks run in this order, and the code is spent only after the signature verifies:
///
/// 1. `public_key` is a valid Ed25519 point and `id` decodes to the same 32 bytes (400);
/// 2. `ts_ms` is within five minutes of the console's clock (403 `stale_timestamp`);
/// 3. the signature verifies over exactly `register\n{id}\n{code}\n{ts_ms}` (403 `bad_signature`);
/// 4. the code exists and has not expired (403 `unknown_code`), and is consumed atomically.
///
/// The id is canonicalised to lowercase hex, but the signed message uses the id exactly as the
/// device presented it, so a device that signs its canonical id always matches.
async fn register_device(
    State(app): State<AppState>,
    Json(request): Json<RegisterDevice>,
) -> Result<Json<RegisterResponse>, ApiError> {
    let now = (app.now)();
    let presented_id = audit_device_id(&request.id);

    let verifying = match devices::verifying_key(&request.public_key) {
        Some(verifying) => verifying,
        None => {
            return Err(app
                .refuse(
                    presented_id.as_deref(),
                    ApiError::bad_request("invalid_public_key"),
                )
                .await)
        }
    };
    let key_bytes = verifying.to_bytes();
    if hex::decode_32(&request.id) != Some(key_bytes) {
        return Err(app
            .refuse(
                presented_id.as_deref(),
                ApiError::bad_request("id_mismatch"),
            )
            .await);
    }

    if request.ts_ms.abs_diff(now) > REGISTRATION_SKEW_MS {
        return Err(app
            .refuse(
                presented_id.as_deref(),
                ApiError::forbidden("stale_timestamp"),
            )
            .await);
    }

    let signature =
        match hex::decode_64(&request.signature).map(|bytes| Signature::from_bytes(&bytes)) {
            Some(signature) => signature,
            None => {
                return Err(app
                    .refuse(
                        presented_id.as_deref(),
                        ApiError::bad_request("invalid_signature"),
                    )
                    .await)
            }
        };
    let message = format!(
        "register\n{}\n{}\n{}",
        request.id, request.code, request.ts_ms
    );
    if verifying
        .verify_strict(message.as_bytes(), &signature)
        .is_err()
    {
        return Err(app
            .refuse(
                presented_id.as_deref(),
                ApiError::forbidden("bad_signature"),
            )
            .await);
    }

    // A revoked identity cannot re-register under the same key: re-enrolling a removed device
    // needs a new identity key (the F3 rotation rule), so a peer id in the signed snapshot is
    // refused here, after the key's signature proved the holder and before its code is spent.
    // The caller proved possession of the key above, so naming the refusal costs no oracle.
    if app.revocations().is_revoked(&request.id) {
        return Err(app
            .refuse(presented_id.as_deref(), ApiError::forbidden("revoked_peer"))
            .await);
    }

    // Device enrollment is unauthenticated: the one-time code IS the issuer's proof. Spend it in
    // the verified local workspace only, so a code minted by another workspace stays pending there.
    let consumed = lock(&app.codes).consume_for(&request.code, now, &app.principal().workspace);
    match consumed {
        Ok(()) => {}
        Err(ConsumeError::Unknown) => {
            return Err(app
                .refuse(presented_id.as_deref(), ApiError::forbidden("unknown_code"))
                .await)
        }
        // A code from another workspace is refused by wire code alone: no workspace id enters the
        // answer, the audit or the device, and the code is left pending for its real issuer.
        Err(ConsumeError::WorkspaceDenied(code)) => {
            return Err(app
                .refuse(presented_id.as_deref(), ApiError::forbidden(code))
                .await)
        }
        Err(ConsumeError::Storage) => {
            return Err(app
                .refuse(presented_id.as_deref(), ApiError::internal())
                .await)
        }
    }

    let token = random_32();
    // `register` stamps the registry's load-time workspace, which is the same persisted id the
    // principal carries, and is the only path that stores the channel token hash (Task 3 M3).
    // The ownership decision already happened at the code spend above; no request data names an
    // owner here.
    let registered =
        lock(&app.devices).register(&request.id, &request.public_key, request.name, &token, now);
    let device = match registered {
        Ok(device) => device,
        Err(error) => {
            let refusal = match error {
                RegisterError::InvalidPublicKey => ApiError::bad_request("invalid_public_key"),
                RegisterError::IdMismatch => ApiError::bad_request("id_mismatch"),
                RegisterError::Conflict => ApiError::bad_request("device_conflict"),
                RegisterError::Storage => ApiError::internal(),
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
            };
            return Err(app.refuse(presented_id.as_deref(), refusal).await);
        }
    };

    app.record("register", Some(&device.id), StatusCode::OK, None)
        .await;

    let enrollment = if control_plane::claims_enabled() {
        let workspace = app.principal().workspace.as_hex();
        let epoch = app.workspace().grant_epoch;
        match control_plane::mint(
            &app.grant_key,
            &workspace,
            &device.id,
            &device.id,
            epoch,
            now,
        ) {
            Ok(envelope) => Some(envelope),
            // The id was proved to be this key above and the workspace id is internally minted;
            // a mint failure can only be a local fault, never a caller-facing reason.
            Err(_) => {
                return Err(app
                    .refuse(presented_id.as_deref(), ApiError::internal())
                    .await)
            }
        }
    } else {
        None
    };

    Ok(Json(RegisterResponse {
        device,
        token: hex::encode(&token),
        enrollment,
        mesh: app.workspace().mesh.as_ref().map(MeshTrust::stored),
    }))
}

#[derive(Deserialize)]
struct CreateGrant {
    device_id: String,
    tools: Vec<String>,
    expires_in_s: u64,
    /// The operator's explicit consent to destructive tools. Absent means `false`: consent is a
    /// deliberate `true`, never a default.
    #[serde(default)]
    allow_destructive: bool,
}

/// `POST /grants`: the operator asks the console to sign what a request may do on one device.
async fn create_grant(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<CreateGrant>,
) -> Result<Json<GrantEnvelope>, ApiError> {
    require_operator(&app, &session.principal).await?;
    let device_id = audit_device_id(&request.device_id);
    if let Err(error) = app.device_for(&app.principal(), &request.device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(device_id.as_deref(), error).await);
    }

    // A device that never advertised the epoch pin in its status frame verifies only the legacy
    // five-line message; the compatibility branch keeps that grant readable. A device that did
    // advertise the pin keeps the workspace epoch. Both paths keep one consent and one audit row.
    let signed = grants::sign_for_device(
        &app.grant_key,
        &request.device_id,
        request.tools,
        request.expires_in_s,
        request.allow_destructive,
        (app.now)(),
        app.channels
            .supports_control(&request.device_id)
            .then_some(app.workspace().grant_epoch),
    );
    let signed = match signed {
        Ok(signed) => signed,
        Err(error) => {
            let refusal = match error {
                GrantError::EmptyTools => ApiError::bad_request("empty_tools"),
                GrantError::UnknownTool => ApiError::bad_request("unknown_tool"),
                GrantError::ExpiryTooShort => ApiError::bad_request("expiry_too_short"),
                GrantError::ExpiryTooLong => ApiError::bad_request("expiry_too_long"),
                GrantError::EpochLifetimeTooLong => {
                    ApiError::bad_request("epoch_lifetime_too_long")
                }
            };
            return Err(app.deny(device_id.as_deref(), refusal).await);
        }
    };

    app.record(
        "grant",
        Some(signed.grant.device_id.as_str()),
        StatusCode::OK,
        Some(consent_detail(signed.grant.allow_destructive)),
    )
    .await;

    Ok(Json(GrantEnvelope {
        grant: signed.grant,
        signature: hex::encode(&signed.signature.to_bytes()),
    }))
}

#[derive(Deserialize)]
struct CreateToken {
    name: String,
    /// One device, for the per-device endpoint. Exactly one of this and `device_ids` is required.
    #[serde(default)]
    device_id: Option<String>,
    /// Several devices, for the aggregate endpoint. Exactly one of this and `device_id` is required.
    #[serde(default)]
    device_ids: Option<Vec<String>>,
    tools: Vec<String>,
    /// The operator's explicit consent to destructive tools under this token. Absent means `false`:
    /// consent is a deliberate `true`, never a default.
    #[serde(default)]
    allow_destructive: bool,
    /// The optional lifetime in seconds. Absent (or `null`) means the token never expires, which is
    /// the default and stays so.
    #[serde(default)]
    expires_in_s: Option<u64>,
}

/// The create answer: the public facts, plus the one and only copy of the secret a client gets.
#[derive(Serialize)]
struct CreatedToken {
    #[serde(flatten)]
    meta: TokenMeta,
    /// The plaintext token. Shown once; the console stores only its SHA-256.
    token: String,
}

/// `GET /tokens`: the operator's tokens, newest first, without hashes or secrets.
async fn list_tokens(State(app): State<AppState>, _: OperatorSession) -> Json<Vec<TokenMeta>> {
    Json(lock(&app.tokens).list_for(&app.principal().workspace))
}

/// The grant list's bound. `workspace.json` is written whole on every change, so the list is capped
/// rather than allowed to grow with whatever an operator types.
const MAX_WORKSPACE_GRANTS: usize = 64;

/// The workspace as the page reads it: the profile in force (an explicit choice or the
/// principal-count default), the count it was computed from, and the explicit grants.
#[derive(Serialize)]
struct WorkspaceView {
    id: String,
    name: String,
    policy: &'static str,
    principals: usize,
    granted: Vec<String>,
    /// The service ACL: one row per admitted `(device, service)` pair.
    service_grants: Vec<ServiceGrantView>,
    /// The explicit cross-workspace shares. The peer workspace id is deliberately absent: the
    /// admin entered it, and the wire answer never repeats a foreign workspace id.
    shares: Vec<ShareView>,
}

/// One service ACL row on the wire: the local device and the service it may serve.
#[derive(Serialize)]
struct ServiceGrantView {
    device_id: String,
    service: String,
}

/// One share on the wire: its opaque revocation id and what it admits.
#[derive(Serialize)]
struct ShareView {
    id: String,
    device_id: String,
    service: String,
}

fn workspace_view(workspace: &Workspace) -> WorkspaceView {
    WorkspaceView {
        id: workspace.id.as_hex(),
        name: workspace.name.clone(),
        policy: workspace.effective_policy().as_str(),
        principals: workspace.principals,
        granted: workspace.granted.clone(),
        service_grants: workspace
            .service_grants
            .iter()
            .map(|grant| ServiceGrantView {
                device_id: grant.device_id.clone(),
                service: grant.service.clone(),
            })
            .collect(),
        shares: workspace
            .shares
            .iter()
            .map(|share| ShareView {
                id: share.id.clone(),
                device_id: share.device_id.clone(),
                service: share.service.clone(),
            })
            .collect(),
    }
}

/// The admin guard shared by the two workspace writes.
///
/// A member of this workspace and an admin of another one get the same audited refusal, and the
/// wire never names the other workspace. A session's role is the first line and this is the second:
/// the check lives beside the write, not only in the setter.
fn may_administer(principal: &Principal, workspace: WorkspaceId) -> bool {
    principal.role.may_administer() && principal.workspace == workspace
}

/// The service-call guard: a member may read the console but may not invoke a device service.
///
/// The spec gives an operator "may call the services it is granted"; the admin's extra power is
/// over members, tokens and policy, not over tools. The workspace line is the same one the admin
/// guard draws: a foreign principal gets no service either.
fn may_call_services(principal: &Principal, workspace: WorkspaceId) -> bool {
    principal.role.may_call_services() && principal.workspace == workspace
}

async fn admin_principal(app: &AppState, session: &OperatorSession) -> Result<Principal, ApiError> {
    let principal = session.principal;
    require_admin(app, &principal).await?;
    Ok(principal)
}

/// The admin guard for one principal: the write's second line beside the setter's own check.
///
/// A member or operator session now reaches the refusal, and
/// `a_non_admin_workspace_write_is_refused_and_audited` drives it against a real console and a
/// real audit, so this is not a predicate no caller can fail.
async fn require_admin(app: &AppState, principal: &Principal) -> Result<(), ApiError> {
    if may_administer(principal, app.workspace_id()) {
        return Ok(());
    }
    Err(app
        .deny(None, ApiError::forbidden("workspace_policy_denied"))
        .await)
}

/// The service guard for one principal: an operator or admin of this workspace may call.
///
/// A member is authenticated but read-only, so the refusal is audited like the admin guard's: the
/// role, not the credential, is the fact a review needs.
async fn require_operator(app: &AppState, principal: &Principal) -> Result<(), ApiError> {
    if may_call_services(principal, app.workspace_id()) {
        return Ok(());
    }
    Err(app
        .deny(None, ApiError::forbidden("operator_required"))
        .await)
}

/// `GET /workspace`: any authenticated member of the workspace may read its profile and grants.
async fn read_workspace(State(app): State<AppState>, _: OperatorSession) -> Json<WorkspaceView> {
    Json(workspace_view(&app.workspace()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetPolicy {
    policy: String,
}

/// `POST /workspace/policy`: an admin sets the profile explicitly. The stored value wins over the
/// principal-count default from then on, so a workspace never silently flips profile.
async fn set_workspace_policy(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<SetPolicy>,
) -> Result<Json<WorkspaceView>, ApiError> {
    // Strict: the two stored names exactly, no case folding and no synonyms.
    let policy = match request.policy.as_str() {
        "open" => WorkspacePolicy::Open,
        "strict" => WorkspacePolicy::Strict,
        _ => {
            return Err(app
                .deny(None, ApiError::bad_request("invalid_policy"))
                .await)
        }
    };
    let principal = admin_principal(&app, &session).await?;
    // The write lock is held across the persist + audit await; the read state is locked only to
    // clone it and only again to commit, so no lock is held across an await.
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .set_policy(&principal, policy, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the workspace policy was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// The workspace's mesh record as the admin API answers it: not configured, or the broker and
/// the pins a client would trust. Pins are public keys, so naming them is safe.
#[derive(Serialize)]
struct WorkspaceMeshView {
    configured: bool,
    broker: Option<String>,
    pins: Vec<String>,
}

fn workspace_mesh_view(mesh: Option<&MeshTrust>) -> WorkspaceMeshView {
    match mesh {
        Some(mesh) => WorkspaceMeshView {
            configured: true,
            broker: Some(mesh.broker.clone()),
            pins: mesh.pins_hex(),
        },
        None => WorkspaceMeshView {
            configured: false,
            broker: None,
            pins: Vec::new(),
        },
    }
}

/// `GET /workspace/mesh`: any operator reads the record devices are provisioned from.
async fn read_workspace_mesh(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<WorkspaceMeshView> {
    Json(workspace_mesh_view(app.workspace().mesh.as_ref()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetMesh {
    broker: String,
    #[serde(default)]
    pins: Vec<String>,
}

/// `POST /workspace/mesh`: an admin writes the one record devices are provisioned from. The
/// record has no insecure escape - a public plaintext broker is refused by the mesh policy.
async fn set_workspace_mesh(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<SetMesh>,
) -> Result<Json<WorkspaceMeshView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    // The write lock is held across persist + audit, exactly like the policy write: two admin
    // changes cannot interleave their read-modify-write of the one workspace file.
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .set_mesh(
            &principal,
            &request.broker,
            &request.pins,
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_mesh_view(workspace.mesh.as_ref())))
        }
        Err(MeshRecordError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(MeshRecordError::Invalid(code)) => {
            Err(app.deny(None, ApiError::bad_request(code)).await)
        }
        Err(MeshRecordError::Persist(source)) => {
            eprintln!("summrise-console: the workspace mesh record was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `DELETE /workspace/mesh`: an admin clears the record; devices keep their last file until an
/// operator edits it (the rotation runbook in docs/OPERATIONS.md).
async fn clear_workspace_mesh(
    State(app): State<AppState>,
    session: OperatorSession,
) -> Result<Json<WorkspaceMeshView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .clear_mesh(&principal, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_mesh_view(workspace.mesh.as_ref())))
        }
        Err(MeshRecordError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(MeshRecordError::Invalid(code)) => {
            Err(app.deny(None, ApiError::bad_request(code)).await)
        }
        Err(MeshRecordError::Persist(source)) => {
            eprintln!("summrise-console: the workspace mesh record was not cleared: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantDevice {
    device_id: String,
}

/// `POST /workspace/grants`: an admin records an explicit grant for one device of this workspace.
/// Under `strict` that grant is what admits the device; under `open` it changes nothing yet.
async fn grant_workspace_device(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<GrantDevice>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    // Strict: canonical lowercase 32-byte hex is the only form the audit may record.
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_device_id"))
            .await);
    };
    // Only a device this workspace owns can be granted: a foreign id is refused with a bare wire
    // code and no device content.
    if let Err(error) = app.device_for(&principal, &device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(Some(&device_id), error).await);
    }
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    if workspace.granted.len() >= MAX_WORKSPACE_GRANTS && !workspace.has_grant(&device_id) {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("grant_limit_reached"),
            )
            .await);
    }
    match workspace
        .grant_device(&principal, &device_id, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the workspace grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// The most service ACL rows one workspace may record.
const MAX_WORKSPACE_SERVICE_GRANTS: usize = 64;

/// The most cross-workspace shares one workspace may record.
const MAX_WORKSPACE_SHARES: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceAclRequest {
    device_id: String,
    service: String,
}

/// The one validated `(device, service)` pair a service-ACL write names.
///
/// The device must be this workspace's own row - a foreign id is refused with a bare wire code
/// and no device content - and the service is the protocol's validated name, so an ACL row can
/// never hold a traversal-shaped or unbounded string.
async fn service_acl_target(
    app: &AppState,
    principal: &Principal,
    request: &ServiceAclRequest,
) -> Result<(String, ServiceName), ApiError> {
    let Some(device_id) = audit_device_id(&request.device_id) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_device_id"))
            .await);
    };
    let Ok(service) = ServiceName::parse(&request.service) else {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_service"))
            .await);
    };
    if let Err(error) = app.device_for(principal, &device_id, WS_DEVICE_DENIED) {
        return Err(app.deny(Some(&device_id), error).await);
    }
    Ok((device_id, service))
}

/// `POST /workspace/services`: an admin narrows the same-workspace default with one ACL row.
/// Under `strict` exactly the recorded services are callable; under `open` the row changes nothing
/// yet and is kept for the profile that will read it.
async fn grant_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let (device_id, service) = service_acl_target(&app, &principal, &request).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    if workspace.service_grants.len() >= MAX_WORKSPACE_SERVICE_GRANTS
        && !workspace.has_service_grant(&device_id, service.as_str())
    {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("grant_limit_reached"),
            )
            .await);
    }
    match workspace
        .grant_service(
            &principal,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the service grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `POST /workspace/services/revoke`: an admin removes one ACL row. The epoch is not bumped: the
/// decision reads the ACL on every call, so the next call already sees the removal.
async fn revoke_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ServiceAclRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let (device_id, service) = service_acl_target(&app, &principal, &request).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .revoke_service(
            &principal,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the service grant was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareRequest {
    peer: String,
    device_id: String,
    service: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareRevokeRequest {
    id: String,
}

/// The peer workspace a share names: a canonical id that is not this workspace.
fn share_peer(app: &AppState, value: &str) -> Result<WorkspaceId, ApiError> {
    match WorkspaceId::from_hex(value) {
        Some(peer) if peer != app.workspace_id() => Ok(peer),
        // A malformed id and a share to oneself are the same refusal: neither names a peer.
        _ => Err(ApiError::bad_request("invalid_peer")),
    }
}

/// `POST /workspace/shares`: an admin records one explicit cross-workspace share. It is the only
/// way a foreign workspace is admitted, and it admits exactly one service.
async fn share_workspace_service(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ShareRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let peer = match share_peer(&app, &request.peer) {
        Ok(peer) => peer,
        Err(error) => return Err(app.deny(None, error).await),
    };
    let (device_id, service) = service_acl_target(
        &app,
        &principal,
        &ServiceAclRequest {
            device_id: request.device_id,
            service: request.service,
        },
    )
    .await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let already = workspace.shares.iter().any(|share| {
        share.peer == peer && share.device_id == device_id && share.service == service.as_str()
    });
    if workspace.shares.len() >= MAX_WORKSPACE_SHARES && !already {
        return Err(app
            .deny(
                Some(&device_id),
                ApiError::bad_request("share_limit_reached"),
            )
            .await);
    }
    match workspace
        .share_service(
            &principal,
            peer,
            &device_id,
            service.as_str(),
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the share was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// `POST /workspace/shares/revoke`: an admin revokes one share by its opaque id.
async fn revoke_workspace_share(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<ShareRevokeRequest>,
) -> Result<Json<WorkspaceView>, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    if request.id.len() != 16
        || !request
            .id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
    {
        return Err(app
            .deny(None, ApiError::bad_request("invalid_share_id"))
            .await);
    }
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    match workspace
        .revoke_share(&principal, &request.id, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(_) => {
            *lock(&app.workspace) = workspace.clone();
            Ok(Json(workspace_view(&workspace)))
        }
        Err(PolicyError::NotAdmin) => Err(app
            .deny(None, ApiError::forbidden("workspace_policy_denied"))
            .await),
        Err(PolicyError::Persist(source)) => {
            eprintln!("summrise-console: the share was not persisted: {source}");
            Err(app
                .deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await)
        }
    }
}

/// The caller of the peer door: the one node a device token names, or an operator session.
struct PeerCaller {
    /// The workspace the caller acts in. A token's is this console's; a session carries its own
    /// (which the session store already refused unless it is this workspace's).
    workspace: WorkspaceId,
    /// The role the credential carries: a member may not call a service.
    role: Role,
    /// The calling node, when the credential is a device token scoped to exactly one machine.
    node: Option<String>,
    /// The permanent token record that authenticated the call, when one did.
    token_id: Option<String>,
    /// The token's own tool list: it narrows the services this caller may ask for. `None` for a
    /// session, whose role is the whole question.
    tools: Option<Vec<String>>,
}

#[axum::async_trait]
impl axum::extract::FromRequestParts<AppState> for PeerCaller {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(token) = crate::mcp::bearer_value(&parts.headers) {
            if token.starts_with(crate::tokens::TOKEN_PREFIX) {
                let record = match live_token(state, token) {
                    Ok(record) => record,
                    Err(TokenRefusal::Unauthenticated(detail)) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), detail)
                            .await)
                    }
                    Err(_) => {
                        return Err(state
                            .refuse_as(None, ApiError::unauthorized(), "unauthorized")
                            .await)
                    }
                };
                let ids = record
                    .device_ids
                    .clone()
                    .unwrap_or_else(|| vec![record.device_id.clone()]);
                // A node is exactly one machine. An aggregate token is an operator credential,
                // not a caller that could be told apart from the node it names.
                if ids.len() != 1 {
                    return Err(state
                        .deny(None, ApiError::forbidden("caller_not_a_node"))
                        .await);
                }
                return Ok(Self {
                    workspace: state.workspace_id(),
                    role: record.role.unwrap_or(Role::Operator),
                    node: ids.into_iter().next(),
                    token_id: Some(record.id),
                    tools: Some(record.tools),
                });
            }
        }
        if let Some(session) = state.session_from(&parts.headers) {
            return Ok(Self {
                workspace: session.workspace,
                role: session.role,
                node: None,
                token_id: None,
                tools: None,
            });
        }
        Err(state
            .refuse_as(None, ApiError::unauthorized(), "unauthorized")
            .await)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PeerResolve {
    service: String,
}

/// `POST /peer/resolve`: one node asks to reach a service another node registered.
///
/// One authentication, one tenancy decision ([`Workspace::admits_service`]), one audit row. The
/// directory resolves the name inside this console's workspace only; the workspace admits the
/// caller by profile and service ACL (same workspace) or by exactly one explicit share (another
/// workspace); the credential's own tool list narrows either. A refusal is a bare wire code - it
/// names no node, no service it did not receive and no workspace.
async fn resolve_peer(
    State(app): State<AppState>,
    caller: PeerCaller,
    Json(request): Json<PeerResolve>,
) -> Response {
    let Ok(service) = ServiceName::parse(&request.service) else {
        return app
            .deny(None, ApiError::bad_request("invalid_service"))
            .await
            .into_response();
    };
    let tool_allows = caller
        .tools
        .as_ref()
        .is_none_or(|tools| tools.iter().any(|tool| tool == service.as_str()));
    let workspace = app.workspace();
    // Each refusal is (wire code, audit detail): a revoked target collapses to the same wire
    // answer as an unknown name, while the door's one row still says why.
    let decided: Result<String, (&'static str, &'static str)> = if !caller.role.may_call_services()
    {
        Err(("operator_required", "operator_required"))
    } else if !tool_allows {
        Err(("tool_not_permitted", "tool_not_permitted"))
    } else {
        match app
            .channels
            .resolve_peer(&workspace.id, &service, |device_id| {
                workspace.admits_service(&caller.workspace, device_id, service.as_str())
            }) {
            // A revoked identity is no route at all: same wire answer as an unknown name, its
            // own denial detail, and no device id or RouteGrant leaves this door.
            D2dResolution::Resolved(device_id) if app.revocations().is_revoked(&device_id) => {
                Err(("workspace_policy_denied", "revoked_peer"))
            }
            D2dResolution::Resolved(device_id) => Ok(device_id),
            D2dResolution::Ambiguous(_) => Err(("ambiguous_service", "ambiguous_service")),
            // An unadmitted holder and an unknown name are the same answer.
            D2dResolution::Unknown => Err(("workspace_policy_denied", "workspace_policy_denied")),
        }
    };
    match decided {
        Ok(device_id) => {
            app.record_facts(AuditFacts {
                kind: "peer.resolve",
                device_id: Some(&device_id),
                status: StatusCode::OK,
                detail: Some("resolved"),
                tool: Some(service.as_str()),
                token_id: caller.token_id.as_deref(),
                caller: Some(if caller.node.is_some() {
                    Caller::Client
                } else {
                    Caller::Console
                }),
                trace: None,
                txn: None,
                machine_seq: None,
            })
            .await;
            // The route is additive: the same one decision and the same one row, plus a signed
            // routing fact when this console can name the target's way in.
            let route = if crate::router::route_grant_on() {
                peer_route(&app, &caller, &service, &device_id).await
            } else {
                None
            };
            let mut answer = json!({ "resolution": "resolved", "device": device_id });
            if let Some(route) = route {
                match serde_json::to_value(&route) {
                    Ok(value) => answer["route"] = value,
                    Err(_) => eprintln!("summrise-console: the peer route did not serialize"),
                }
            }
            Json(answer).into_response()
        }
        Err((code, detail)) => {
            app.record_facts(AuditFacts {
                kind: "denied",
                device_id: None,
                status: StatusCode::FORBIDDEN,
                detail: Some(detail),
                tool: Some(service.as_str()),
                token_id: caller.token_id.as_deref(),
                caller: Some(if caller.node.is_some() {
                    Caller::Client
                } else {
                    Caller::Console
                }),
                trace: None,
                txn: None,
                machine_seq: None,
            })
            .await;
            ApiError::forbidden(code).into_response()
        }
    }
}

/// The signed route for one resolved peer, when this console can name a way in.
///
/// This is not a second decision: the peer door already resolved and admitted the target and
/// writes its one row either way. The grant only says *where* the admitted caller may dial it, and
/// the target still runs its one admission pass. `None` - no node identity, no broker view, no
/// candidate, or a value the wire reader refuses - leaves the door's existing answer exactly as it
/// was, so no new refusal code and no name is ever invented here.
async fn peer_route(
    app: &AppState,
    caller: &PeerCaller,
    service: &ServiceName,
    target: &str,
) -> Option<summrise_protocol::route::RouteGrantEnvelope> {
    use summrise_protocol::route::{
        CandidateKind as RouteCandidateKind, RouteCandidate, MAX_ROUTE_CANDIDATES,
    };

    use crate::router::{issue_route_for, TargetGrantInput, PEER_ROUTE_TTL_MS};

    // An operator session is not a node: a route names the peer id the mesh authenticates, and
    // only a device token carries one.
    let caller_peer = caller.node.as_deref()?;
    // No RouteGrant to a revoked target, whatever resolved it: the snapshot is checked at the
    // one minting site as well as at the door that resolved the name.
    if app.revocations().is_revoked(target) {
        return None;
    }
    let broker = app.mesh_broker.as_deref()?;
    let now_ms = (app.now)();
    // The broker is candidate liveness, never presence: the directory already said the target is
    // online, and this only reads the addresses a dial would try.
    let registered = summrise_mesh::lookup_candidates(
        broker,
        target,
        now_ms,
        Duration::from_secs(3),
        &app.mesh_broker_trust,
    )
    .await
    .ok()?;
    let candidates: Vec<RouteCandidate> = registered
        .iter()
        .take(MAX_ROUTE_CANDIDATES)
        .map(|candidate| {
            let kind = match candidate.kind {
                summrise_mesh::rendezvous::CandidateKind::Udp => RouteCandidateKind::Udp,
                summrise_mesh::rendezvous::CandidateKind::Tcp => RouteCandidateKind::Tcp,
            };
            RouteCandidate::new(kind, &candidate.addr)
        })
        .collect::<Result<_, _>>()
        .ok()?;
    if candidates.is_empty() {
        return None;
    }
    // One-shot id from the console's one CSPRNG: a route is a routing fact, not a bearer secret,
    // but a second use of the same id must still be refusable.
    let id = hex::encode(&random_32()[..8]);
    let workspace = caller.workspace.as_hex();
    issue_route_for(
        TargetGrantInput {
            target,
            service: ServiceRef::new(UriScheme::Mcp, service.clone()),
            workspace: &workspace,
            caller: caller_peer,
            grant_epoch: app.workspace().grant_epoch,
            id: &id,
            candidates: &candidates,
            now_ms,
            ttl_ms: PEER_ROUTE_TTL_MS,
        },
        &app.grant_key,
    )
    .ok()
}

/// The members list the page reads. Every field is server-derived: no request chooses a role.
#[derive(Serialize)]
struct MemberView {
    principal: String,
    role: &'static str,
    joined_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

#[derive(Serialize)]
struct MembersView {
    members: Vec<MemberView>,
    principals: usize,
}

fn members_view(workspace: &Workspace) -> MembersView {
    MembersView {
        principals: workspace.principal_count(),
        members: workspace
            .effective_members()
            .into_iter()
            .map(|member| MemberView {
                principal: member.principal.as_hex(),
                role: member.role.as_str(),
                joined_at_ms: member.joined_at_ms,
                label: member.label,
            })
            .collect(),
    }
}

/// The flag-off answer for a P3 route: as if it were never registered. Nothing is written.
async fn p3_disabled(app: &AppState) -> ApiError {
    app.deny(None, ApiError::not_found("not_found")).await
}

/// `POST /members/join-codes`: an admin mints a one-time code for a member or operator to join.
/// `admin` is refused: it stays the operator token's gift.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IssueJoinCode {
    role: String,
}

async fn issue_member_join_code(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<IssueJoinCode>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let principal = admin_principal(&app, &session).await?;
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        _ => return Err(app.deny(None, ApiError::bad_request("invalid_role")).await),
    };
    let issued = {
        let mut codes = lock(&app.joins);
        codes.issue((app.now)(), &principal.workspace, role)
    };
    let (code, expires_at_ms) = match issued {
        Ok(issued) => issued,
        Err(JoinIssueError::TooMany) => {
            return Err(app
                .deny(None, ApiError::too_many("join_code_limit_reached"))
                .await)
        }
        Err(JoinIssueError::Storage) => {
            return Err(app
                .deny(None, ApiError::internal_code("join_code_persist_failed"))
                .await)
        }
    };
    app.record(
        "workspace.join_code",
        None,
        StatusCode::OK,
        Some("join-code-issued"),
    )
    .await;
    Ok(Json(serde_json::json!({
        "code": code,
        "expires_at_ms": expires_at_ms,
    })))
}

/// `POST /join`: a bearer code, with no workspace and no prior session. It mints a fresh principal
/// id and one session at the role the code carried; the one audit row is written by `new_session`
/// with `via = join-code` and no principal id.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinWorkspace {
    code: String,
}

async fn join_workspace(
    State(app): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<JoinWorkspace>,
) -> Result<Response, ApiError> {
    // CSRF-1 phase 2 (login CSRF): the same source check as `/auth`.
    if sign_in_origin_refused(&headers, app.allowed_origins.as_deref()) {
        return Err(app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await);
    }
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let workspace = app.workspace();
    let redeemed = {
        let mut codes = lock(&app.joins);
        codes.redeem(&request.code, (app.now)(), &workspace.id)
    };
    let role = match redeemed {
        Ok(role) => role,
        Err(JoinRedeemError::Denied(code)) => {
            return Err(app.deny(None, ApiError::bad_request(code)).await)
        }
        Err(JoinRedeemError::Storage) => {
            return Err(app
                .deny(None, ApiError::internal_code("join_code_persist_failed"))
                .await)
        }
    };
    let member = Member {
        principal: PrincipalId::mint(),
        role,
        joined_at_ms: (app.now)(),
        label: None,
    };
    {
        let mut current = app.workspace();
        if let Err(error) = current.join_member(member.clone(), &app.data) {
            return Err(match error {
                MemberError::Persist(source) => {
                    eprintln!("summrise-console: the join was not persisted: {source}");
                    app.deny(None, ApiError::internal_code("workspace_persist_failed"))
                        .await
                }
                _ => {
                    app.deny(None, ApiError::bad_request("join_code_denied"))
                        .await
                }
            });
        }
        *lock(&app.workspace) = current;
    }
    let (session, token) =
        new_session(&app, "join-code", &workspace.id, role, member.principal).await;
    let mut response = Json(AuthResponse {
        token: hex::encode(&token),
        expires_at_ms: session.expires_at_ms,
    })
    .into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    Ok(response)
}

/// `GET /members`: any authenticated member of this workspace reads the members list.
async fn list_members(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Result<Json<MembersView>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    Ok(Json(members_view(&app.workspace())))
}

fn member_target(id: &str) -> Result<PrincipalId, ApiError> {
    PrincipalId::from_hex(id).ok_or_else(|| ApiError::bad_request("invalid_principal_id"))
}

/// Map a member-write refusal to its bare wire code. No id from another workspace is disclosed.
async fn member_refusal(app: &AppState, error: MemberError) -> ApiError {
    match error {
        MemberError::NotAdmin => {
            app.deny(None, ApiError::forbidden("workspace_policy_denied"))
                .await
        }
        MemberError::NoSuchMember => app.deny(None, ApiError::not_found("no_such_member")).await,
        MemberError::OwnerImmutable => app.deny(None, ApiError::forbidden("owner_immutable")).await,
        MemberError::AlreadyJoined => {
            app.deny(None, ApiError::bad_request("already_joined"))
                .await
        }
        MemberError::Persist(source) => {
            eprintln!("summrise-console: the member change was not persisted: {source}");
            app.deny(None, ApiError::internal_code("workspace_persist_failed"))
                .await
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetMemberRole {
    role: String,
}

/// `POST /members/:id/role`: admin-only. One audited row (the epoch bump), no principal id.
async fn set_member_role(
    State(app): State<AppState>,
    session: OperatorSession,
    Path(id): Path<String>,
    Json(request): Json<SetMemberRole>,
) -> Result<Json<MembersView>, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let target = member_target(&id)?;
    let role = match request.role.as_str() {
        "member" => Role::Member,
        "operator" => Role::Operator,
        "admin" => Role::Admin,
        _ => return Err(app.deny(None, ApiError::bad_request("invalid_role")).await),
    };
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    match workspace
        .set_member_role(
            &principal,
            &target,
            role,
            &app.data,
            (app.now)(),
            &app.audit,
        )
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace.clone();
            broadcast_epoch(&app, &workspace_id, epoch);
            drop_sessions_for(&app, &target);
            Ok(Json(members_view(&workspace)))
        }
        Err(error) => Err(member_refusal(&app, error).await),
    }
}

/// `POST /members/:id/remove`: admin-only, bumps the epoch and drops that member's sessions.
async fn remove_member(
    State(app): State<AppState>,
    session: OperatorSession,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    if !app.p3_principals {
        return Err(p3_disabled(&app).await);
    }
    let target = member_target(&id)?;
    let principal = admin_principal(&app, &session).await?;
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    match workspace
        .remove_member(&principal, &target, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace;
            broadcast_epoch(&app, &workspace_id, epoch);
            drop_sessions_for(&app, &target);
            Ok(StatusCode::NO_CONTENT)
        }
        Err(error) => Err(member_refusal(&app, error).await),
    }
}

/// The one revocation mechanism: a member's old sessions stop being credentials. No audit row here -
/// the epoch row written by the member change is the only row.
fn drop_sessions_for(app: &AppState, target: &PrincipalId) {
    let mut sessions = lock(&app.sessions);
    sessions.retain(|session| session.principal != *target);
    if let Err(error) = crate::auth::save_sessions(&app.data, &sessions) {
        eprintln!("summrise-console: the dropped sessions could not be persisted: {error}");
    }
}

/// `POST /tokens`: mint one token for one device and a fixed tool set, permanent unless the
/// request gives it a lifetime.
///
/// The answer is the only time the plaintext exists outside the operator's client: the registry
/// keeps its SHA-256, the list reports metadata only, and the audit line names the device and never
/// the token.
async fn create_token(
    State(app): State<AppState>,
    session: OperatorSession,
    Json(request): Json<CreateToken>,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    let principal = admin_principal(&app, &session).await?;
    // The failure audit names the requested device when the request named one; an aggregate token
    // names none, so its refusal is a scope fact, not a device fact.
    let audit_id = request.device_id.as_deref().and_then(audit_device_id);
    let scope = match (request.device_id, request.device_ids) {
        (Some(device_id), None) => crate::tokens::TokenScope::Device(device_id),
        (None, Some(device_ids)) => crate::tokens::TokenScope::Devices(device_ids),
        (Some(_), Some(_)) => {
            return Err(app
                .deny(
                    audit_id.as_deref(),
                    ApiError::bad_request("ambiguous_scope"),
                )
                .await)
        }
        (None, None) => {
            return Err(app
                .deny(
                    audit_id.as_deref(),
                    ApiError::bad_request("device_required"),
                )
                .await)
        }
    };
    // Resolve the registry before taking the token lock: the closure must not hold a second lock.
    // Only devices owned by the verified principal may be named in a minted token.
    let known: std::collections::BTreeSet<String> = lock(&app.devices)
        .list_for(&principal.workspace)
        .into_iter()
        .map(|device| device.id)
        .collect();

    // The static registry is accepted offline, exactly as before. A name outside it is a plugin
    // tool, and a plugin tool is a device fact: only the device that advertises it can vouch for it.
    let plugin_tools: Vec<String> = request
        .tools
        .iter()
        .filter(|tool| summrise_core::registry::tool(tool).is_none())
        .cloned()
        .collect();
    let mut advertised_tools = std::collections::BTreeSet::new();
    if let Some(tool) = plugin_tools.first() {
        match &scope {
            // An aggregate token's scope is one list applied to every device, and v1 keeps it on
            // the static registry. A plugin tool is per-device, so this refusal says so.
            crate::tokens::TokenScope::Devices(_) => {
                let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                    "plugin tools are per-device in v1; mint a token for the device that advertises \
                     {tool}"
                ));
                return Err(app.deny(audit_id.as_deref(), refusal).await);
            }
            crate::tokens::TokenScope::Device(device_id) => {
                if !known.contains(device_id) {
                    return Err(app
                        .deny(audit_id.as_deref(), ApiError::not_found("unknown_device"))
                        .await);
                }
                // The same read the catalogue route makes: the device's own `tools/list`, with the
                // operator's scope. No cache, so the check sees what the device advertises now.
                let live = match read_live_tools(&app, device_id).await {
                    Ok(live) => live,
                    Err(LiveToolsError::Unavailable) => {
                        let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                            "the machine is not connected, so the console cannot check {tool}; \
                             connect the machine, then mint the token"
                        ));
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                    Err(LiveToolsError::Timeout) => {
                        let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                            "the device did not answer while the console checked {tool}; connect \
                             the machine, then mint the token"
                        ));
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                    Err(LiveToolsError::Malformed) => {
                        let refusal = ApiError::bad_request("unknown_tool").saying(
                            "the device sent a tool list this console cannot read; update the \
                             device, then mint the token",
                        );
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                };
                let advertised: std::collections::BTreeSet<&str> = live
                    .iter()
                    .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                    .collect();
                for tool in &plugin_tools {
                    if !advertised.contains(tool.as_str()) {
                        let refusal = ApiError::bad_request("unknown_tool").saying(format!(
                            "the device does not advertise {tool}; connect it and try again"
                        ));
                        return Err(app.deny(audit_id.as_deref(), refusal).await);
                    }
                    advertised_tools.insert(tool.clone());
                }
            }
        }
    }

    // Read the epoch before taking the token lock: one lock at a time, as every mutation here does.
    let grant_epoch = app.workspace().grant_epoch;
    let created = lock(&app.tokens).create_for(
        crate::tokens::Draft {
            name: request.name,
            scope,
            tools: request.tools,
            advertised_tools,
            allow_destructive: request.allow_destructive,
            expires_in_s: request.expires_in_s,
            // The record remembers the epoch it was minted under, so a later revocation can
            // refuse it even before its own expiry.
            grant_epoch: Some(grant_epoch),
            // The claim is the minter's verified role, never a request field: a token cannot
            // claim a role the session that minted it does not hold.
            role: Some(principal.role),
        },
        |id| known.contains(id),
        (app.now)(),
        &principal.workspace,
    );

    let (meta, token) = match created {
        Ok(created) => created,
        Err(error) => {
            let refusal = match error {
                TokenError::NameEmpty => ApiError::bad_request("name_empty"),
                TokenError::NameTooLong => ApiError::bad_request("invalid_name"),
                TokenError::EmptyTools => ApiError::bad_request("empty_tools"),
                TokenError::UnknownTool => ApiError::bad_request("unknown_tool").saying(
                    "that tool is not in this build's registry; pick a tool the device advertises",
                ),
                TokenError::UnknownDevice => ApiError::not_found("unknown_device"),
                TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
                TokenError::EmptyDevices => ApiError::bad_request("empty_devices"),
                TokenError::DuplicateDevice => ApiError::bad_request("duplicate_device"),
                TokenError::TooManyTokens => ApiError::too_many("too_many_tokens"),
                TokenError::ExpiryTooShort => ApiError::bad_request("expiry_too_short"),
                TokenError::ExpiryTooLong => ApiError::bad_request("expiry_too_long"),
                TokenError::Storage => ApiError::internal(),
            };
            return Err(app.deny(audit_id.as_deref(), refusal).await);
        }
    };

    // The consent is an authorization fact, as it is on a grant: a later review must find it.
    let created_device = (!meta.device_id.is_empty()).then_some(meta.device_id.as_str());
    app.record(
        "token",
        created_device,
        StatusCode::CREATED,
        Some(consent_detail(meta.allow_destructive)),
    )
    .await;

    Ok((StatusCode::CREATED, Json(CreatedToken { meta, token })))
}

/// `POST /tokens/:id/rotate`: replace one token's secret in one write, keeping its scope.
///
/// The answer is the create shape: the new record's public facts and the one and only copy of the
/// new secret. The audit tells the replacement as two facts of the same action — a creation with the
/// replacement's consent and a revocation of the old record (`rotated`) — both naming the device.
async fn rotate_token(
    State(app): State<AppState>,
    Path(id): Path<String>,
    session: OperatorSession,
) -> Result<(StatusCode, Json<CreatedToken>), ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let rotated = lock(&app.tokens)
        .rotate_for(&id, (app.now)(), &principal.workspace)
        .map_err(|error| match error {
            TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
            _ => ApiError::internal(),
        })?;
    let Some((meta, token)) = rotated else {
        return Err(ApiError::not_found("no_such_token"));
    };

    // The consent is an authorization fact, as it is on a creation: a later review must find it.
    app.record(
        "token",
        Some(&meta.device_id),
        StatusCode::CREATED,
        Some(consent_detail(meta.allow_destructive)),
    )
    .await;
    // The old record is gone from the file before this response is built: the same device's
    // revocation is the withdrawal half of the replacement, not a second operator action.
    app.record(
        "token_revoke",
        Some(&meta.device_id),
        StatusCode::CREATED,
        Some("rotated"),
    )
    .await;

    Ok((StatusCode::CREATED, Json(CreatedToken { meta, token })))
}

/// `DELETE /tokens/:id`: revoke one token. The record is removed, so its next request is 401.
async fn revoke_token(
    State(app): State<AppState>,
    Path(id): Path<String>,
    session: OperatorSession,
) -> Result<StatusCode, ApiError> {
    let principal = admin_principal(&app, &session).await?;
    let removed = lock(&app.tokens)
        .revoke_for_owner(&id, &principal.workspace)
        .map_err(|error| match error {
            TokenError::WorkspaceDenied(code) => ApiError::forbidden(code),
            _ => ApiError::internal(),
        })?;
    let Some(token) = removed else {
        return Err(ApiError::not_found("no_such_token"));
    };
    app.record(
        "token_revoke",
        Some(&token.device_id),
        StatusCode::NO_CONTENT,
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /devices/{id}/channel`: the device dials in, and this socket becomes its one live channel.
///
/// Authentication is the token registration returned. An unregistered id and a wrong token are the
/// same 401 on purpose: the route does not confirm which devices exist to someone without a token.
/// A second channel for the same device replaces this one; `channels` owns that rule.
async fn device_channel(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if !app.device_authorized(&device_id, &headers) {
        let audited = audit_device_id(&device_id);
        return app
            .refuse_as(
                audited.as_deref(),
                ApiError::unauthorized(),
                "bad_device_token",
            )
            .await
            .into_response();
    }

    // Record the verified owner at connect, from the registry row only — never from the URL or a
    // query parameter. Both the stream registry and the journal replay gate use this one fact; a
    // later cursor or subscribe from another workspace is then refused before any bytes are moved.
    let owner = lock(&app.devices)
        .get_for(&device_id, &app.principal().workspace)
        .map(|device| device.owner);
    if let Some(owner) = owner {
        app.channels.admit_for(&device_id, &owner);
        app.audit.admit_for(&device_id, &owner);
    }

    lock(&app.devices).touch(&device_id, (app.now)());

    // `?v=` is the device volunteering its version, so the operator's device list can name it
    // without asking the device for a grant first. Bounded and character-checked: it is displayed.
    if let Some(version) = params.get("v") {
        let plausible = !version.is_empty()
            && version.len() <= 32
            && version
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
        if plausible {
            app.channels.announce_version(&device_id, version);
            // The channel is live memory; the registry is what survives a restart, and an offline
            // device is read from the registry.
            let _ = lock(&app.devices).record_version(&device_id, version);
        }
    }
    // How the attempt before this one ended. A device cannot report a failure over the connection that
    // failed, so it tells the console on the next success — the note is one attempt behind by nature.
    let attempts = params
        .get("a")
        .and_then(|value| value.parse::<u8>().ok())
        .unwrap_or(0);
    let reason = params
        .get("e")
        .filter(|value| value.len() <= 200 && !value.chars().any(|c| c.is_control()))
        .cloned()
        .unwrap_or_default();
    if attempts > 0 || !reason.is_empty() {
        app.channels
            .announce_retry(&device_id, crate::channels::RetryNote { attempts, reason });
    }

    if let Some(name) = params.get("n") {
        let plausible =
            !name.is_empty() && name.len() <= 64 && !name.chars().any(|c| c.is_control());
        if plausible {
            app.channels.announce_name(&device_id, name);
            // A machine that has never been renamed should be called what it calls itself, not by a
            // digest the operator cannot read. An operator's rename always wins: the announcement
            // only fills a name that is absent.
            let has_name = lock(&app.devices)
                .get_for(&device_id, &app.principal().workspace)
                .map(|device| device.name.is_some())
                .unwrap_or(true);
            if !has_name {
                let _ = lock(&app.devices).rename_for(
                    &device_id,
                    Some(name.to_owned()),
                    &app.principal().workspace,
                );
            }
        }
    }

    // Owe this join the current epoch. It is written as soon as the device's status frame
    // advertises `features.control_state`; an old device never receives the unknown frame.
    let workspace = app.workspace();
    if let Some(frame) =
        signed_control_frame(&app, &workspace.id.to_string(), workspace.grant_epoch)
    {
        app.channels
            .offer_epoch(&device_id, workspace.grant_epoch, frame);
    }
    // Owe this join the current revocation snapshot too. It is written once the device's status
    // frame advertises `features.revocations`; an old device never receives the unknown frame.
    if let Some(frame) = app.revocations().frame() {
        app.channels
            .offer_revocation(&device_id, app.revocations().epoch(), frame);
    }
    start_control_retry(&app);

    upgrade.on_upgrade(move |socket| async move {
        app.channels.serve(device_id, socket).await;
    })
}

/// Start this process's one control-retry task, if it is not running.
///
/// The task is the delivery obligation's clock: it ticks once a second and
/// [`ChannelRegistry::retry_pending_control`] decides per device whether ten seconds have passed.
/// One task per process is enough because the ledger lives in the one registry; the first device
/// join starts it and it lives as long as the process.
fn start_control_retry(app: &AppState) {
    static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last_stuck = 0;
        let mut last_revocation_stuck = 0;
        loop {
            tick.tick().await;
            let now = (app.now)();
            app.channels.retry_pending_control(now);
            app.channels.retry_pending_revocations(now);
            // Until the observability slice serves these on /health, the console's own log is
            // where a stuck fact is visible: one line when the count changes, not one a second.
            let stuck = app.channels.control_stuck(now);
            if stuck != last_stuck {
                eprintln!(
                    "summrise-console: control delivery: {} pending, {stuck} stuck past the gate",
                    app.channels.control_pending()
                );
                last_stuck = stuck;
            }
            let revocation_stuck = app.channels.revocation_stuck(now);
            if revocation_stuck != last_revocation_stuck {
                eprintln!(
                    "summrise-console: revocation delivery: {} pending, {revocation_stuck} stuck past the gate",
                    app.channels.revocation_pending()
                );
                last_revocation_stuck = revocation_stuck;
            }
        }
    });
}

/// The console's signed current-epoch fact for its one local workspace, as a control-only frame.
///
/// The workspace comes from the verified record, never the request; the signature is over the
/// wire's canonical message with the grant key the devices already pin.
fn signed_control_frame(app: &AppState, workspace: &str, epoch: u64) -> Option<String> {
    let mut control = ControlStateV1::new(workspace, epoch, (app.now)(), &"00".repeat(64)).ok()?;
    let signature = app.grant_key.sign(control.canonical_message().as_bytes());
    control.signature = crate::hex::encode(&signature.to_bytes());
    serde_json::to_string(&ProtocolFrame {
        id: 0,
        mcp: None,
        subscribe: None,
        events: None,
        unsubscribe: None,
        grant: None,
        token: None,
        principal: None,
        trace: None,
        control: Some(control),
        entry: None,
        revocations: None,
        entry_stream: None,
        entry_stream_up: None,
    })
    .ok()
}

/// Tell every connected device about the workspace's new epoch.
///
/// Every bump site calls this right after it persists the bump: the bump is the revocation and the
/// broadcast is how a connected device learns it inside the 60 s gate instead of at a reconnect.
fn broadcast_epoch(app: &AppState, workspace_id: &str, epoch: u64) {
    if let Some(frame) = signed_control_frame(app, workspace_id, epoch) {
        app.channels
            .broadcast_epoch(&app.workspace_id(), epoch, frame);
    }
}

#[derive(Deserialize)]
struct McpProxy {
    device_id: String,
    /// The legacy signed grant. When absent, the operator's session is the authorization: the full
    /// tool set on the named device, destructive allowed.
    #[serde(default)]
    grant: Option<GrantEnvelope>,
    /// True when the console's own page is polling, not a person: a read of the same screen the
    /// console already shows. Honored only on the operator route and only when no grant is
    /// presented, so an older client that sends a grant cannot hide its call behind the marker.
    #[serde(default)]
    poll: bool,
    request: Value,
}

/// The tool a JSON-RPC request names, when it is a `tools/call`.
///
/// `Ok(None)` is any other method; `Err(())` is a `tools/call` whose `params.name` is missing or not
/// a non-empty string, which is a malformed JSON-RPC request rather than an authorization decision.
/// The arguments object of a `tools/call`, or null for any other method. The live stream describes
/// a call from these; nothing here is written to the audit file.
fn requested_arguments(request: &Value) -> &Value {
    request
        .get("params")
        .and_then(|params| params.get("arguments"))
        .unwrap_or(&Value::Null)
}

fn requested_tool(request: &Value) -> Result<Option<&str>, ()> {
    if request.get("method").and_then(Value::as_str) != Some("tools/call") {
        return Ok(None);
    }
    match request.get("params").and_then(|params| params.get("name")) {
        Some(Value::String(name)) if !name.is_empty() => Ok(Some(name)),
        _ => Err(()),
    }
}

/// Whether a tool's answer is the screen or facts the console already shows.
///
/// A poll of one of these is not a new fact about the machine: the terminal stream already draws
/// the same bytes, the Session card the same list, and the System page the same facts. The five are
/// the read-only tools the page polls; a call that a person makes with the same tool is recorded
/// because the page does not mark it `poll`. `terminal.create`, `terminal.write`, `terminal.close`
/// and every other tool stay work even when they come from the page.
fn is_poll_read(tool: Option<&str>) -> bool {
    matches!(
        tool,
        Some("terminal.read" | "terminal.screen" | "terminal.list" | "state.get" | "host.facts")
    )
}

/// A JSON-RPC 2.0 error answer, with the request's own id when it has one.
fn jsonrpc_error(
    status: StatusCode,
    id: Value,
    code: i64,
    message: &str,
    data: Option<Value>,
) -> Response {
    let error = match data {
        Some(data) => json!({ "code": code, "message": message, "data": data }),
        None => json!({ "code": code, "message": message }),
    };
    (
        status,
        Json(json!({ "jsonrpc": "2.0", "id": id, "error": error })),
    )
        .into_response()
}

/// How long a call that legitimately parks on the device may take, above the general `/mcp` bound.
///
/// Two tools park by design. `runs.exec` runs the command, and the console's own 30-second bound
/// would turn every run longer than that into a 504 while the command kept running and its history
/// row was still written. `terminal.read` waits `wait_ms` for output, and the device's own cap on
/// that wait is 30 seconds — exactly the console's general bound, so a legal long poll would race
/// the device's deadline and be cut by the console instead of returning its wait. In both cases the
/// bound follows the argument the client sent, plus a grace for the frame and the answer, so a
/// client sees the answer it asked to wait for. Every other tool answers in milliseconds, and
/// `None` leaves the general bound in charge.
fn call_wait(request: &Value) -> Option<Duration> {
    let name = request
        .get("params")
        .and_then(|params| params.get("name"))
        .and_then(|name| name.as_str())?;
    let arguments = request
        .get("params")
        .and_then(|params| params.get("arguments"));
    match name {
        "runs.exec" => {
            let requested = arguments
                .and_then(|arguments| arguments.get("timeout_ms"))
                .and_then(|timeout| timeout.as_u64())
                .unwrap_or(60_000);
            let clamped = requested.clamp(1, RUNS_MAX_TIMEOUT_MS);
            // **THE CONSOLE MUST ANSWER BEFORE THE PROXY IN FRONT OF IT GIVES UP.** The operator's
            // console is reached through Cloudflare Access, whose origin timeout is about a hundred
            // seconds: a run that is proxied for ten minutes is cut there and the operator sees
            // Cloudflare's HTML error instead of this console's answer (measured 2026-10-28: two
            // `browser.eval`/`runs.exec` calls, CF 504 pages with ray ids). Ninety seconds leaves
            // room for the frame's round trip and the answer's write; a run that needs longer keeps
            // running on the device and is collected through `runs.list`.
            Some((Duration::from_millis(clamped) + RUNS_WAIT_GRACE).min(RUNS_MAX_PROXY_WAIT))
        }
        "terminal.read" => {
            // **THE DEVICE CAPS THE WAIT, SO THE CONSOLE MUST MIRROR THE CAP.** A `wait_ms` larger
            // than the device honours would otherwise make the console wait longer than any answer
            // can take; clamping keeps the console's bound tied to the wait that can actually
            // happen. Zero (or an absent/other-typed field) is not a long poll and keeps the
            // general bound.
            let requested = arguments
                .and_then(|arguments| arguments.get("wait_ms"))
                .and_then(|wait| wait.as_u64())
                .unwrap_or(0);
            let wait = requested.min(TERMINAL_MAX_WAIT_MS);
            (wait > 0).then(|| Duration::from_millis(wait) + TERMINAL_WAIT_GRACE)
        }
        _ => None,
    }
}

/// The device's own cap on `runs.exec`, mirrored so the wait cannot exceed it.
const RUNS_MAX_TIMEOUT_MS: u64 = 10 * 60 * 1000;

/// The longest a proxied call may hold the operator's HTTP request open.
const RUNS_MAX_PROXY_WAIT: Duration = Duration::from_secs(90);

/// The round-trip grace added to a run's wait: the channel gets this much longer than the run itself.
const RUNS_WAIT_GRACE: Duration = Duration::from_secs(5);

/// The device's own cap on `terminal.read`'s `wait_ms`, mirrored so the bound cannot exceed the
/// wait the device will ever honour (device/device/src/mcp.rs clamps `wait_ms` to 30 s).
const TERMINAL_MAX_WAIT_MS: u64 = 30_000;

/// The round-trip grace added to a read's wait: the ring copy and the answer's return must fit
/// inside the channel's bound as well as the proxy's.
const TERMINAL_WAIT_GRACE: Duration = Duration::from_secs(10);

/// The proxy's backstop around a call that parks: the channel's bound plus room for the frame's
/// round trip and the answer's write.
const WAIT_BACKSTOP_GRACE: Duration = Duration::from_secs(10);

/// Verify a presented grant: its signature, the device it names and its expiry.
///
/// It records nothing on purpose. The custom route's caller has already proved an operator session,
/// so its refusals are audited; the standard route has no session, so a refusal before a verified
/// grant is a denial. Which log a refusal belongs to is the caller's decision, not this function's.
fn verify_presented(
    app: &AppState,
    device_id: &str,
    grant: &GrantEnvelope,
) -> Result<(), ApiError> {
    match grants::verify(
        &app.grant_key,
        grant,
        device_id,
        (app.now)(),
        app.workspace().grant_epoch,
    ) {
        Ok(()) => Ok(()),
        Err(VerifyError::BadSignature) => Err(ApiError::forbidden("invalid_grant_signature")),
        Err(VerifyError::DeviceMismatch) => Err(ApiError::forbidden("grant_device_mismatch")),
        Err(VerifyError::Expired) => Err(ApiError::forbidden("grant_expired")),
        // A revocation happened after this grant was signed. The code is the whole answer: it
        // names no workspace, device or epoch.
        Err(VerifyError::StaleEpoch) => Err(ApiError::forbidden("stale_epoch")),
    }
}

/// Whether this console has the device, separate from the signature check so each route can decide
/// which refusal is a denial and which is an audited action.
fn ensure_registered(app: &AppState, device_id: &str) -> Result<(), ApiError> {
    app.device_for(&app.principal(), device_id, WS_DEVICE_DENIED)
        .map(|_| ())
}

/// The address-shaped guard for a stream or journal cursor: a missing id keeps the existing 404,
/// while an id owned by another workspace maps the module's denial enum to `forbidden(code)` — the
/// same wire shape `subscribe_for`/`events_after_for` use at the store level. No B content crosses.
fn owned_address(app: &AppState, device_id: &str, code: &'static str) -> Result<(), ApiError> {
    match app.device_for(&app.principal(), device_id, code) {
        Ok(_) => Ok(()),
        Err(error) if error.code == code => Err(ApiError::forbidden(code)),
        Err(error) => Err(error),
    }
}

/// Resolve an MCP call target through the registry-backed gate, before a scope is minted or a frame
/// is forwarded. A foreign device yields only `WS_MCP_DENIED`; no device or workspace content travels.
fn resolve_device(app: &AppState, device_id: &str) -> Result<DeviceRef, ApiError> {
    let principal = app.principal();
    crate::mcp::device_ref_for(&lock(&app.devices), device_id, &principal.workspace)
        .map_err(|McpWorkspaceDenied::WorkspaceDenied(code)| ApiError::forbidden(code))
}

/// The 404 for a door that names no machine: a wrong id, not a credential problem.
fn unknown_device(device_id: &str) -> ApiError {
    ApiError::not_found("unknown_device").saying(format!(
        "there is no machine {} in this console's fleet; check the id on the Machines page",
        short_device_id(device_id)
    ))
}

/// The operator's own scope on one device: every tool, destructive allowed.
///
/// The operator session is the credential on `/mcp`, and the live catalogue is the same operator
/// asking the same device a read-only question. One shape, built once, so the catalogue cannot
/// become a second authorization path with weaker rules than the proxy.
fn operator_scope(device_id: &str) -> crate::channels::TokenScope {
    crate::channels::TokenScope {
        token_id: "operator".to_owned(),
        device_id: device_id.to_owned(),
        scopes: vec!["*".to_owned()],
        allow_destructive: true,
        expires_at_ms: None,
        claims: None,
    }
}

// ---- the console's own transactions -------------------------------------------------------------

/// How long the console's own transaction may sit unused before the next call ends it.
///
/// The console keeps **one** device-scope transaction per machine and **one** session-bound
/// transaction per session a person is using. A person who comes back after this gap starts a new
/// record rather than extending one whose calls are already a closed stretch of work: the receipt is
/// written by the next call that proves the gap. A console that never calls again leaves its record
/// open, and both surfaces say "no end recorded" — the console never invents an ending.
const CONSOLE_TXN_IDLE_MS: u64 = 15 * 60 * 1000;

/// What a device has said about the transaction tools. A device absent from the book is "not asked".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TxnSupport {
    /// The device answered `txn.begin` with an id: it has the tools.
    Present,
    /// The device answered as a build that does not offer them: no tag is sent to it again.
    Absent,
}

/// One transaction the console holds open, and when it was last used.
#[derive(Clone, Debug)]
struct OpenTxn {
    id: String,
    used_ms: u64,
}

/// One device's transaction state: what it offers, and the one open record per scope.
#[derive(Default)]
struct DeviceTxns {
    /// What this device said about the transaction tools; `None` is "not asked yet".
    support: Option<TxnSupport>,
    /// The one working device-scope transaction for this machine.
    device: Option<OpenTxn>,
    /// The one working session-bound transaction per session on this machine.
    session: HashMap<String, OpenTxn>,
}

/// The console's transaction book: one entry per device, each with its **own** lock.
///
/// **THE OUTER MAP IS NEVER HELD ACROSS AN `await`.** It is a `std::sync::Mutex` touched only to
/// find or insert a device's entry, and every entry is its own `tokio::sync::Mutex`. A begin or a
/// commit waits on the device through that device's lock alone, so a connected but unresponsive
/// machine cannot stall another machine's forwarding (review, 2026-11-17).
#[derive(Default)]
struct TxnBook {
    devices: Mutex<HashMap<String, Arc<tokio::sync::Mutex<DeviceTxns>>>>,
}

impl TxnBook {
    /// This device's entry, created on first use. The outer lock is released before it returns.
    fn entry(&self, device_id: &str) -> Arc<tokio::sync::Mutex<DeviceTxns>> {
        let mut devices = lock(&self.devices);
        devices.entry(device_id.to_owned()).or_default().clone()
    }
}

/// Why a console-owned transaction could not be attached to a call.
enum TxnUnavailable {
    /// The channel could not carry the frame: the same link failure any call maps.
    Link(RequestError),
    /// The device took the frame and did not answer inside the console's bound.
    Timeout,
    /// The device answered the begin with its own refusal, already rendered for the caller.
    Refused(Box<Response>),
}

/// The one transaction a forwarded call rides, and the exchange that carried it.
struct TaggedExchange {
    answered: Answered,
    trace: String,
    txn: Option<String>,
    /// The implicit session-bound transaction this call opened for itself, when it did.
    one_shot: Option<OneShot>,
}

/// A tagged exchange that did not happen, with the transaction and trace the record names for it.
struct TaggedFailure {
    error: TxnUnavailable,
    trace: String,
    txn: Option<String>,
}

/// The name a device is called in the console's own purpose: the operator's name when it has one,
/// otherwise the short id the rest of the console prints.
fn device_txn_label(app: &AppState, device_id: &str) -> String {
    lock(&app.devices)
        .get(device_id)
        .and_then(|device| device.name.clone())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| short_device_id(device_id))
}

/// The purpose of the device-scope transaction: the console's declaration, not the caller's.
fn device_txn_purpose(app: &AppState, device_id: &str) -> String {
    format!("your console on {}", device_txn_label(app, device_id))
}

/// The purpose of a session-bound transaction: a person typing is named as typing; any other
/// session call is the person watching the same session. Never a client's claim.
fn session_txn_purpose(tool: &str, session: &str) -> String {
    if tool == "terminal.write" {
        format!("your typing on {session}")
    } else {
        format!("your console on {session}")
    }
}

/// The arguments object of a request, created when the call has none, or `None` when the request's
/// shape cannot carry one (a malformed call the device refuses on its own).
fn request_arguments_mut(request: &mut Value) -> Option<&mut serde_json::Map<String, Value>> {
    let params = request.get_mut("params")?.as_object_mut()?;
    let arguments = params
        .entry("arguments")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    arguments.as_object_mut()
}

/// Whether a begin's refusal is a build that does not offer the transaction tools.
///
/// A device older than the tools answers the `txn.begin` call as a name it does not know. **The
/// current gate treats an unknown name as `Required`**, so a build that has the gate but not the
/// tools answers `txn_required` instead; both mean the same thing here and neither is a refusal the
/// operator has to read.
fn names_no_transaction_tool(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("unknown tool")
        || lower.contains("no such tool")
        || message.contains("txn_required")
}

/// The sentence inside a refused begin, bounded like every other detail the console keeps.
fn begin_refusal(reply: &Reply) -> Option<String> {
    match reply {
        Reply::Error(error) => error
            .get("error")
            .and_then(|body| body.get("message"))
            .and_then(Value::as_str)
            .map(str::to_owned),
        Reply::Result(_) => {
            let result = tool_result(reply)?;
            if result.get("isError").and_then(Value::as_bool) == Some(true) {
                tool_text(reply).map(str::to_owned)
            } else {
                None
            }
        }
    }
}

/// The open record an `txn_already_open` refusal names, when the device sent one.
///
/// **A CONSOLE'S HOLDER SURVIVES ITS OWN RESTART.** The device keeps the working record of
/// `console·operator`, and the id is otherwise unrecoverable, so the refusal carries it (with the
/// purpose it declared) in `structuredContent`. A refusal from a device too old to name the record
/// has no data and is surfaced as a sentence.
fn already_open_record(reply: &Reply) -> Option<(String, String)> {
    let result = tool_result(reply)?;
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let data = result.get("structuredContent")?;
    Some((
        data.get("txn")?.as_str()?.to_owned(),
        data.get("purpose")?.as_str()?.to_owned(),
    ))
}

/// What a `txn.begin` answer was: a minted id, a device without the tools, the record already
/// holding the slot, or a refusal.
enum BeginAnswer {
    Id(String),
    NoTool,
    /// The device holds an open record for this holder; its own sentence is already rendered for
    /// the case where the console cannot use it.
    AlreadyOpen {
        txn: String,
        purpose: String,
        refusal: Box<Response>,
    },
    Refused(Box<Response>),
}

/// Parse one `txn.begin` answer into the id it minted, the fact that the device does not offer the
/// tools, the record holding the slot, or the device's own refusal sentence.
fn begin_answer(reply: &Reply) -> BeginAnswer {
    if let Some(sentence) = begin_refusal(reply) {
        if names_no_transaction_tool(&sentence) {
            return BeginAnswer::NoTool;
        }
        let refusal = Box::new(
            ApiError::bad_gateway("transaction_unavailable")
                .saying(sentence)
                .into_response(),
        );
        if let Some((txn, purpose)) = already_open_record(reply) {
            return BeginAnswer::AlreadyOpen {
                txn,
                purpose,
                refusal,
            };
        }
        return BeginAnswer::Refused(refusal);
    }
    let id = tool_text(reply)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .and_then(|answer| answer.get("txn").and_then(Value::as_str).map(str::to_owned));
    match id {
        Some(id) if !id.is_empty() => BeginAnswer::Id(id),
        _ => BeginAnswer::Refused(Box::new(
            ApiError::bad_gateway("transaction_unavailable")
                .saying("the device answered txn.begin without a transaction id")
                .into_response(),
        )),
    }
}

/// One console-origin call over the device's channel, under the operator's own scope.
///
/// Not [`proxy_reply`]: the console's bookkeeping is not the operator's action, so it writes no
/// audit line and no live row. The device's journal still records the call, and the minted trace is
/// what the console's relay uses to drop the device's copy rather than drawing it twice.
async fn console_exchange(
    app: &AppState,
    device_id: &str,
    tool: &str,
    arguments: Value,
) -> Result<Reply, TxnUnavailable> {
    let scope = operator_scope(device_id);
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let trace = app.channels.mint_trace();
    let answer = tokio::time::timeout(
        app.mcp_timeout,
        app.channels
            .request(device_id, request, &RequestAuth::Token(&scope), &trace),
    )
    .await;
    match answer {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(reply)) => Ok(reply),
    }
}

/// Open a transaction on the device and answer its id, or say the device has no transaction tools.
///
/// **A RESTARTED CONSOLE RECOVERS ITS OWN SLOT, ONCE.** The console's holder is the same before and
/// after its process restarts, so the device may answer `txn_already_open` with the record it kept.
/// If that record declares this same purpose it is adopted — the calls continue the record the
/// console itself opened earlier. A record with another purpose is ended once and one fresh begin
/// is made; the second answer is either an id or the device's sentence, never another attempt.
async fn begin_console_txn(
    app: &AppState,
    device_id: &str,
    session: Option<&str>,
    purpose: &str,
) -> Result<Option<String>, TxnUnavailable> {
    let arguments = match session {
        Some(session) => json!({ "session": session, "purpose": purpose }),
        None => json!({ "purpose": purpose }),
    };
    let reply = console_exchange(app, device_id, "txn.begin", arguments.clone()).await?;
    match begin_answer(&reply) {
        BeginAnswer::Id(id) => Ok(Some(id)),
        BeginAnswer::NoTool => Ok(None),
        BeginAnswer::AlreadyOpen {
            txn, purpose: open, ..
        } if open == purpose => Ok(Some(txn)),
        BeginAnswer::AlreadyOpen { txn, .. } => {
            // The open record is this holder's own, so the console may end it as its author. One
            // abort, then one begin: a console that could loop here would end records it cannot
            // explain, and the device's second answer is the one the caller reads.
            abort_console_txn(app, device_id, &txn).await;
            let reply = console_exchange(app, device_id, "txn.begin", arguments).await?;
            match begin_answer(&reply) {
                BeginAnswer::Id(id) => Ok(Some(id)),
                BeginAnswer::NoTool => Ok(None),
                BeginAnswer::AlreadyOpen { refusal, .. } | BeginAnswer::Refused(refusal) => {
                    Err(TxnUnavailable::Refused(refusal))
                }
            }
        }
        BeginAnswer::Refused(response) => Err(TxnUnavailable::Refused(response)),
    }
}

/// End one console-owned transaction this console no longer knows, before it begins a new one.
///
/// Best effort: a device that refuses the abort leaves the record working, and the following begin
/// surfaces the device's own sentence. The reason is the console's declaration, not a guess.
async fn abort_console_txn(app: &AppState, device_id: &str, txn: &str) {
    let _ = console_exchange(
        app,
        device_id,
        "txn.abort",
        json!({
            "txn": txn,
            "reason": "the console no longer has this record; it ends it and begins a new one",
        }),
    )
    .await;
}

/// End one console-owned transaction. Best effort: a device that does not answer leaves the record
/// open, which is the honest state a reader sees; the console never pretends it ended.
async fn commit_console_txn(app: &AppState, device_id: &str, txn: &str) {
    let _ = console_exchange(app, device_id, "txn.commit", json!({ "txn": txn })).await;
}

/// Forget a cached id the device no longer holds, so the next call begins a fresh one.
async fn forget_console_txn(app: &AppState, device_id: &str, txn: &str) {
    let entry = app.txns.entry(device_id);
    let mut book = entry.lock().await;
    if book.device.as_ref().is_some_and(|open| open.id == txn) {
        book.device = None;
    }
    let stale: Vec<String> = book
        .session
        .iter()
        .filter(|(_, open)| open.id == txn)
        .map(|(key, _)| key.clone())
        .collect();
    for key in stale {
        book.session.remove(&key);
    }
}

/// Whether a successful `terminal.close` answer carries the new cleanup fact.
///
/// The field's presence is the compatibility signal: `txn_aborted: null` still means the device
/// owns session cleanup, so the console forgets its cache without sending a redundant commit. An
/// older device omits the field and keeps the legacy post-close commit path.
fn terminal_close_reports_txn_cleanup(reply: &Reply) -> bool {
    tool_text(reply)
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .is_some_and(|body| body.get("txn_aborted").is_some())
}

/// End the session-bound transaction a closed session left open.
async fn close_session_txn(app: &AppState, device_id: &str, session: &str) {
    let entry = app.txns.entry(device_id);
    let open = entry.lock().await.session.remove(session);
    if let Some(open) = open {
        commit_console_txn(app, device_id, &open.id).await;
    }
}

/// Forget the session-bound transaction a new device already ended during `terminal.close`.
async fn forget_session_txn(app: &AppState, device_id: &str, session: &str) {
    app.txns
        .entry(device_id)
        .lock()
        .await
        .session
        .remove(session);
}

/// The one working device-scope transaction for this machine, begun lazily.
///
/// Only this device's entry is locked while the begin/commit is in flight; another device's
/// forwarding takes its own entry and never waits here.
async fn device_txn(app: &AppState, device_id: &str) -> Result<Option<String>, TxnUnavailable> {
    let now = (app.now)();
    let entry = app.txns.entry(device_id);
    let mut book = entry.lock().await;
    if book.support == Some(TxnSupport::Absent) {
        return Ok(None);
    }
    if let Some(open) = book.device.as_mut() {
        if now.saturating_sub(open.used_ms) < CONSOLE_TXN_IDLE_MS {
            open.used_ms = now;
            return Ok(Some(open.id.clone()));
        }
    }
    // The record was idle: end it before opening the next one, so a reader never sees two working
    // records for one machine. A commit that fails leaves the old record open; the begin below then
    // says what the device thinks of that slot.
    if let Some(stale) = book.device.take() {
        commit_console_txn(app, device_id, &stale.id).await;
    }
    let purpose = device_txn_purpose(app, device_id);
    match begin_console_txn(app, device_id, None, &purpose).await? {
        Some(id) => {
            book.device = Some(OpenTxn {
                id: id.clone(),
                used_ms: now,
            });
            book.support = Some(TxnSupport::Present);
            Ok(Some(id))
        }
        None => {
            book.support = Some(TxnSupport::Absent);
            Ok(None)
        }
    }
}

/// The one working session-bound transaction for this session, begun lazily.
async fn session_txn(
    app: &AppState,
    device_id: &str,
    session: &str,
    tool: &str,
) -> Result<Option<String>, TxnUnavailable> {
    let now = (app.now)();
    let entry = app.txns.entry(device_id);
    let mut book = entry.lock().await;
    if book.support == Some(TxnSupport::Absent) {
        return Ok(None);
    }
    if let Some(open) = book.session.get_mut(session) {
        if now.saturating_sub(open.used_ms) < CONSOLE_TXN_IDLE_MS {
            open.used_ms = now;
            return Ok(Some(open.id.clone()));
        }
    }
    if let Some(stale) = book.session.remove(session) {
        commit_console_txn(app, device_id, &stale.id).await;
    }
    let purpose = session_txn_purpose(tool, session);
    match begin_console_txn(app, device_id, Some(session), &purpose).await? {
        Some(id) => {
            book.session.insert(
                session.to_owned(),
                OpenTxn {
                    id: id.clone(),
                    used_ms: now,
                },
            );
            book.support = Some(TxnSupport::Present);
            Ok(Some(id))
        }
        None => {
            book.support = Some(TxnSupport::Absent);
            Ok(None)
        }
    }
}

/// The implicit session-bound transaction a client's bare `runs.exec` rides (MCP P2).
///
/// A client credential may not begin a device-scope transaction and a session-less machine call
/// without one is refused `session_required`, so the console opens both on the caller's behalf:
/// one terminal session, one transaction bound to it, the call tagged with the transaction, and the
/// transaction ended when the call returns. The ids are handed back in the result.
struct OneShot {
    session: String,
    txn: String,
}

/// Whether an argument is absent: missing, or JSON null. An empty `txn` string is absent too, the
/// same rule [`tag_request`] applies.
fn absent_argument(arguments: &Value, key: &str) -> bool {
    match arguments.get(key) {
        None | Some(Value::Null) => true,
        Some(value) if key == WORKING_TXN_ARG => value.as_str() == Some(""),
        Some(_) => false,
    }
}

/// Whether this request is a bare `runs.exec`: the tool, with neither a session nor a transaction
/// the caller named. Any explicit value keeps the caller's behavior exactly.
fn bare_runs_exec(request: &Value) -> bool {
    if requested_tool(request).ok().flatten() != Some("runs.exec") {
        return false;
    }
    let arguments = requested_arguments(request);
    absent_argument(arguments, "session") && absent_argument(arguments, WORKING_TXN_ARG)
}

/// The session id a `terminal.create` answer minted: its text JSON body, else its structured one.
fn created_session(reply: &Reply) -> Option<String> {
    let body: Value = serde_json::from_str(tool_text(reply)?).ok()?;
    if let Some(id) = body.get("id").and_then(Value::as_str) {
        return Some(id.to_owned());
    }
    tool_result(reply)?
        .get("structuredContent")?
        .get("id")?
        .as_str()
        .map(str::to_owned)
}

/// One console-orchestrated call on the caller's behalf, under the caller's own credential.
///
/// Not [`console_exchange`]: the implicit session and transaction are the caller's work, so they
/// ride the caller's grant, and a grant that does not reach them is refused by the device exactly
/// as the caller's own call would be.
async fn granted_exchange(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    tool: &str,
    arguments: Value,
) -> Result<Reply, TxnUnavailable> {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let trace = app.channels.mint_trace();
    let answer = tokio::time::timeout(
        app.mcp_timeout,
        app.channels.request(device_id, request, auth, &trace),
    )
    .await;
    match answer {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(reply)) => Ok(reply),
    }
}

/// Close the implicit session a one-shot call opened. Best effort: a device that does not answer
/// leaves it open, which is the honest state a reader sees.
async fn close_one_shot_session(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    session: &str,
) {
    let _ = granted_exchange(
        app,
        device_id,
        auth,
        "terminal.close",
        json!({ "id": session }),
    )
    .await;
}

/// End the implicit transaction: commit the work, or abort it and close its session when the call
/// did not succeed. Never both, and exactly once.
async fn end_one_shot(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    one: &OneShot,
    failed: bool,
) {
    if failed {
        let _ = granted_exchange(
            app,
            device_id,
            auth,
            "txn.abort",
            json!({
                "txn": one.txn,
                "reason": "the one-shot call did not succeed; the console ends its own record",
            }),
        )
        .await;
        close_one_shot_session(app, device_id, auth, &one.session).await;
    } else {
        let _ = granted_exchange(
            app,
            device_id,
            auth,
            "txn.commit",
            json!({ "txn": one.txn }),
        )
        .await;
    }
}

/// Open the implicit session and transaction for a bare `runs.exec`, when the caller's grant can
/// reach `terminal.create`; tag the request with the transaction it minted.
///
/// A grant that cannot create a session gets today's behavior unchanged: the call is forwarded
/// untagged and the device's own gate answers it. A device without the transaction tools is the
/// same: the one session is closed and the call goes untagged, as an old device expects.
async fn begin_one_shot(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    request: &mut Value,
) -> Result<Option<OneShot>, TxnUnavailable> {
    if !bare_runs_exec(request) || !summrise_core::auth::permits(auth.tools(), "terminal.create") {
        return Ok(None);
    }
    let created = granted_exchange(
        app,
        device_id,
        auth,
        "terminal.create",
        json!({ "kind": "pty" }),
    )
    .await?;
    let session = match created_session(&created) {
        Some(session) => session,
        None => {
            let sentence = begin_refusal(&created).unwrap_or_else(|| {
                "the device answered terminal.create without a session id".to_owned()
            });
            return Err(TxnUnavailable::Refused(Box::new(
                ApiError::bad_gateway("session_unavailable")
                    .saying(sentence)
                    .into_response(),
            )));
        }
    };
    let purpose = format!("one runs.exec on {}", device_txn_label(app, device_id));
    let begun = match granted_exchange(
        app,
        device_id,
        auth,
        "txn.begin",
        json!({ "session": session, "purpose": purpose }),
    )
    .await
    {
        Ok(begun) => begun,
        Err(error) => {
            close_one_shot_session(app, device_id, auth, &session).await;
            return Err(error);
        }
    };
    match begin_answer(&begun) {
        BeginAnswer::Id(txn) => {
            if let Some(arguments) = request_arguments_mut(request) {
                arguments.insert(WORKING_TXN_ARG.to_owned(), json!(txn));
            }
            Ok(Some(OneShot { session, txn }))
        }
        BeginAnswer::NoTool => {
            close_one_shot_session(app, device_id, auth, &session).await;
            Ok(None)
        }
        // A record already holds the caller's slot. It is not the console's to end: the device's
        // own refusal is the answer, and the session this call opened is closed again.
        BeginAnswer::AlreadyOpen { refusal, .. } | BeginAnswer::Refused(refusal) => {
            close_one_shot_session(app, device_id, auth, &session).await;
            Err(TxnUnavailable::Refused(refusal))
        }
    }
}

/// Copy the implicit session and transaction ids into the call's own result, beside the run's
/// facts, so the caller can group or continue the work it did not open itself.
fn attach_one_shot_ids(reply: &mut Reply, one: &OneShot) {
    let Reply::Result(response) = reply else {
        return;
    };
    let result = match response.get_mut("result") {
        Some(result) => result,
        None => response,
    };
    if let Some(structured) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        structured.insert("txn".to_owned(), json!(one.txn));
        structured.insert("session".to_owned(), json!(one.session));
        structured.insert("auto".to_owned(), json!(true));
    }
    let Some(text) = result
        .get_mut("content")
        .and_then(|content| content.get_mut(0))
        .and_then(|item| item.get_mut("text"))
    else {
        return;
    };
    let Some(mut body) = text
        .as_str()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
    else {
        return;
    };
    let Some(object) = body.as_object_mut() else {
        return;
    };
    object.insert("txn".to_owned(), json!(one.txn));
    object.insert("session".to_owned(), json!(one.session));
    object.insert("auto".to_owned(), json!(true));
    *text = json!(body.to_string());
}

/// **THE ONE PLACE A CONSOLE-FORWARDED FRAME IS TAGGED.**
///
/// The policy is read from `summrise_core::registry` — the same table the device's gate reads — so
/// the exempt and bootstrap sets are never copied into the console. A transaction is attached only
/// when the call is `Required`, the console made it on a human's behalf (`auto`), and the device
/// still has the tools. An explicit `txn` the caller wrote is the caller's own declaration and is
/// left alone. A client token's call never reaches here with `auto`.
async fn tag_request(
    app: &AppState,
    device_id: &str,
    request: &mut Value,
    auto: bool,
) -> Result<Option<String>, TxnUnavailable> {
    if !auto {
        return Ok(None);
    }
    let Some(tool) = requested_tool(request).ok().flatten().map(str::to_owned) else {
        return Ok(None);
    };
    // A name this console does not know is the device's to refuse; the device's own default is
    // `Required`, so an unknown tool (a plugin's) is tagged rather than let through untagged.
    let policy = txn_policy(&tool).unwrap_or(TxnPolicy::Required);
    if policy != TxnPolicy::Required {
        return Ok(None);
    }
    let Some(arguments) = request_arguments_mut(request) else {
        return Ok(None);
    };
    if arguments
        .get(WORKING_TXN_ARG)
        .and_then(Value::as_str)
        .is_some_and(|txn| !txn.is_empty())
    {
        return Ok(None);
    }
    let session = session_arg(&tool)
        .and_then(|argument| arguments.get(argument))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let txn = match &session {
        Some(session) => session_txn(app, device_id, session, &tool).await?,
        None => device_txn(app, device_id).await?,
    };
    if let Some(txn) = &txn {
        arguments.insert(WORKING_TXN_ARG.to_owned(), json!(txn));
    }
    Ok(txn)
}

/// Whether an answer says the transaction a call rode is no longer open on the device.
///
/// Only `txn_unknown` and `txn_ended` are retried: the device restarted or the record was ended
/// elsewhere, and the call never ran. A scope or session mismatch is a bug in the console's own
/// resolution and must be read, not papered over.
fn transaction_gone(reply: &Reply) -> bool {
    let Some(sentence) = begin_refusal(reply) else {
        return false;
    };
    sentence.contains("txn_unknown") || sentence.contains("txn_ended")
}

/// Give a refusal a machine-readable next step beside its sentence.
///
/// The refusal names a fix the client cannot read off the code alone: the transaction the call
/// rode has ended (`txn_ended`), or the call must ride a session (`session_required`). The prose
/// already says what to do; this adds the same fact as data a client can act on without parsing
/// English: `error.data.next` on a JSON-RPC error, `result.structuredContent.next` on a tool-level
/// `isError` answer. The object is [`crate::mcp::next_step`]'s bounded shape. Any other answer is
/// left byte-identical, and an existing `next`/`structuredContent` field is never overwritten.
///
/// For `session_required` the step also carries the exact first call — `next.call` with the tool,
/// the device that refused, and the arguments — so an agent does not have to guess the device or
/// turn prose into a call. The hint remains a declaration of what the caller must do: the caller
/// still makes that call under its own credential and the device still gates it. Nothing here
/// creates a session, opens a transaction, or admits a call the device would refuse.
fn add_refusal_next_hint(reply: &mut Reply, device_id: &str) {
    let Some(sentence) = begin_refusal(reply) else {
        return;
    };
    let mut next = if sentence.contains("txn_ended") {
        let mut next = crate::mcp::next_step(
            "begin_txn",
            "the transaction this call rode has ended; begin a new one with txn.begin, then retry the call",
        );
        next["tool"] = json!("txn.begin");
        next["reason"] = json!("txn_ended");
        next
    } else if sentence.contains("session_required") {
        let mut next = crate::mcp::next_step(
            "create_session",
            &format!(
                "call terminal.create {{device: {device_id}, kind: pty}}; \
                 then txn.begin {{session, purpose}}; pass txn on this call"
            ),
        );
        next["tool"] = json!("terminal.create");
        next["reason"] = json!("session_required");
        next["call"] = json!({
            "tool": "terminal.create",
            "device": device_id,
            "arguments": { "kind": "pty" },
        });
        next
    } else {
        return;
    };
    match reply {
        Reply::Error(error) => {
            let Some(inner) = error.get_mut("error") else {
                return;
            };
            match inner.get_mut("data") {
                Some(Value::Object(data)) => {
                    data.entry("next").or_insert(next.take());
                }
                Some(data) => *data = json!({ "next": next }),
                None => inner["data"] = json!({ "next": next }),
            }
        }
        Reply::Result(result) => {
            let Some(object) = result.as_object_mut() else {
                return;
            };
            if object.get("isError").and_then(Value::as_bool) != Some(true) {
                return;
            }
            match object.get_mut("structuredContent") {
                Some(Value::Object(structured)) => {
                    structured.entry("next").or_insert(next.take());
                }
                Some(structured) => *structured = json!({ "next": next }),
                None => {
                    object.insert("structuredContent".to_owned(), json!({ "next": next }));
                }
            }
        }
    }
}

/// Send one exchange and keep the machine's position for it.
async fn send_once(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    request: &Value,
    trace: &str,
    wait: Option<Duration>,
) -> Result<Answered, TxnUnavailable> {
    let answer = match wait {
        Some(wait) => {
            tokio::time::timeout(
                wait + WAIT_BACKSTOP_GRACE,
                app.channels.request_within_acknowledged(
                    device_id,
                    request.clone(),
                    auth,
                    trace,
                    wait,
                ),
            )
            .await
        }
        None => {
            tokio::time::timeout(
                app.mcp_timeout,
                app.channels
                    .request_acknowledged(device_id, request.clone(), auth, trace),
            )
            .await
        }
    };
    match answer {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(answered)) => Ok(answered),
    }
}

/// Tag one exchange and send it, re-beginning **once** when the device says the cached transaction
/// is gone. More than one re-begin would be a loop against a device whose answer the console has
/// already read; the second refusal is the caller's to see.
async fn exchange_tagged(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    mut request: Value,
    wait: Option<Duration>,
    auto: bool,
) -> Result<TaggedExchange, TaggedFailure> {
    let mut trace = app.channels.mint_trace();
    // **MCP P2: A CLIENT'S BARE `runs.exec` RIDES AN IMPLICIT SESSION-BOUND TRANSACTION.** The
    // console opens a session and its transaction under the caller's grant, tags the call, and
    // ends the transaction when the call returns. Any explicit session or txn keeps the old path.
    let one_shot = if auto {
        None
    } else {
        match begin_one_shot(app, device_id, auth, &mut request).await {
            Ok(one_shot) => one_shot,
            Err(error) => {
                return Err(TaggedFailure {
                    error,
                    trace,
                    txn: None,
                })
            }
        }
    };
    let mut txn = match tag_request(app, device_id, &mut request, auto).await {
        Ok(txn) => txn.or_else(|| one_shot.as_ref().map(|one| one.txn.clone())),
        Err(error) => {
            if let Some(one) = &one_shot {
                end_one_shot(app, device_id, auth, one, true).await;
            }
            return Err(TaggedFailure {
                error,
                trace,
                txn: None,
            });
        }
    };
    let mut answer = send_once(app, device_id, auth, &request, &trace, wait).await;
    // A one-shot record is used once: a re-begin would be a second transaction for the same call.
    if one_shot.is_none() {
        if let Ok(answered) = &answer {
            if let Some(stale) = txn.as_deref().filter(|_| transaction_gone(&answered.reply)) {
                forget_console_txn(app, device_id, stale).await;
                if let Some(arguments) = request_arguments_mut(&mut request) {
                    arguments.remove(WORKING_TXN_ARG);
                }
                trace = app.channels.mint_trace();
                txn = match tag_request(app, device_id, &mut request, auto).await {
                    Ok(txn) => txn,
                    Err(error) => return Err(TaggedFailure { error, trace, txn }),
                };
                answer = send_once(app, device_id, auth, &request, &trace, wait).await;
            }
        }
    }
    match answer {
        Ok(answered) => {
            if let Some(one) = &one_shot {
                let failed = tool_failure(&answered.reply, Some("runs.exec")).is_some();
                end_one_shot(app, device_id, auth, one, failed).await;
            }
            Ok(TaggedExchange {
                answered,
                trace,
                txn,
                one_shot,
            })
        }
        Err(error) => {
            if let Some(one) = &one_shot {
                end_one_shot(app, device_id, auth, one, true).await;
            }
            Err(TaggedFailure { error, trace, txn })
        }
    }
}

/// Copy the fields only a transaction's own answer knows into the row the page draws: the id a
/// `txn.begin` minted, and the receipt a `commit`/`abort` answered. Returns the id the row joins.
fn copy_transaction_answer(
    tool: Option<&str>,
    reply: &Reply,
    evidence: &mut Option<Value>,
) -> Option<String> {
    let tool = tool?;
    if !tool.starts_with("txn.") {
        return None;
    }
    let answer: Value = serde_json::from_str(tool_text(reply)?).ok()?;
    let txn = answer
        .get("txn")
        .and_then(Value::as_str)
        .map(str::to_owned)?;
    let evidence = evidence.get_or_insert_with(|| json!({}));
    if let Some(object) = evidence.as_object_mut() {
        object.insert("txn".to_owned(), json!(txn));
        if matches!(tool, "txn.commit" | "txn.abort") {
            object.insert("receipt".to_owned(), answer);
        }
    }
    Some(txn)
}

/// Mint the grant one token authorizes for this request.
///
/// The scope is the token's, never the request's: the record's device, tools and destructive consent
/// are what get signed, for [`crate::tokens::MINTED_GRANT_LIFETIME_S`] seconds. The caller of this
/// route therefore cannot widen what the token may reach, and the device verifies this grant as it
/// verifies any other.
///
/// Why a presented API token did not become a grant.
enum TokenRefusal {
    /// The credential itself does not resolve: unknown, revoked, expired, or not mintable. The
    /// caller is not authenticated, so this is a denial-log line, never the operator's audit. No
    /// door is named: an unauthenticated caller does not get the token's scope.
    Unauthenticated(&'static str),
    /// A live token presented at the other kind of endpoint. Carries the endpoint the token opens
    /// (e.g. `/mcp/all` or `/mcp/4c718d6e44c8…`), so the 401 can name the door instead of saying
    /// only "unauthorized".
    WrongDoor(String),
    /// A live device token for another machine. The caller *is* authenticated, so the operator's
    /// audit gets the refusal — a credential used against the wrong machine is what an audit is for.
    /// Carries the endpoint the token does open.
    ForeignDevice(String),
}

/// A device id as the page writes it: the first twelve characters and an ellipsis when cut.
///
/// The 401 names the endpoint a presented token opens; a 64-hex id in a sentence is unreadable, and
/// this is the same short form the token list's Scope cell prints.
fn short_device_id(device_id: &str) -> String {
    let mut chars = device_id.chars();
    let short: String = chars.by_ref().take(12).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

/// The endpoint a token opens, as a 401 names it.
fn token_door(record: &Token) -> String {
    match record.kind() {
        TokenKind::Fleet => "/mcp/all".to_owned(),
        TokenKind::Device => device_door(&record.device_id),
    }
}

/// One device's MCP door, as a refusal names it.
fn device_door(device_id: &str) -> String {
    format!("/mcp/{}", short_device_id(device_id))
}

/// The 401 a bearer door gives a request whose header is missing or not a bearer.
///
/// The door and the credential it wants are in the sentence; the challenge is the HTTP half of the
/// same fact. A malformed bearer gets `invalid_token`; an absent one gets the bare challenge,
/// because no credential was presented.
fn bearer_unauthorized(
    door: &str,
    problem: crate::mcp::BearerProblem,
    credential: &str,
) -> ApiError {
    match problem {
        crate::mcp::BearerProblem::Missing => ApiError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the request carried no bearer token. Send \
                 {credential} as \"Authorization: Bearer …\""
            ))
            .challenging(),
        crate::mcp::BearerProblem::NotBearer => ApiError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the Authorization header is not a Bearer token. \
                 Send {credential} as \"Authorization: Bearer …\""
            ))
            .challenging(),
        crate::mcp::BearerProblem::Unreadable => ApiError::unauthorized()
            .saying(format!(
                "this is the MCP door at {door}; the bearer value is neither a grant nor a token \
                 this console issued. Send {credential} as \"Authorization: Bearer …\""
            ))
            .with_invalid_bearer(),
    }
}

/// The 401 for a bearer that named itself but was not accepted.
fn invalid_bearer(door: &str, reason: &str) -> ApiError {
    ApiError::unauthorized()
        .saying(format!("this is the MCP door at {door}; {reason}"))
        .with_invalid_bearer()
}

/// The one wire answer for an aggregate token that failed lookup or minting: 401, with the denial
/// detail the refusal names. A wrong, foreign or revoked credential is not distinguished on the
/// wire; a live token of the other kind is, because the caller already proved that credential and
/// needs to know the door it opens.
async fn refuse_token(
    app: &AppState,
    refusal: TokenRefusal,
    headers: &HeaderMap,
    peer: Option<IpAddr>,
) -> Response {
    let (detail, error) = match refusal {
        TokenRefusal::Unauthenticated(detail) => {
            let reason = match detail {
                "expired_api_token" => {
                    "the bearer token has expired; mint a new fleet token for /mcp/all"
                }
                "stale_epoch" => {
                    "the bearer token is stale: the workspace's grants were rotated after it \
                     was minted; mint a new fleet token for /mcp/all"
                }
                "member_api_token" => {
                    "this token's role is read-only; mint a fleet token with the operator role"
                }
                _ => {
                    "the bearer token is not one this console issued, or it was revoked; mint a \
                     new fleet token for /mcp/all"
                }
            };
            (detail, invalid_bearer("/mcp/all", reason))
        }
        TokenRefusal::WrongDoor(door) => (
            "not_an_aggregate_token",
            invalid_bearer(
                "/mcp/all",
                &format!("this token is for {door}; /mcp/all takes a fleet token"),
            ),
        ),
        // The aggregate route reaches this only for a token whose list no longer contains the
        // requested device. That is not a wrong door, so it stays in the fleet's own words.
        TokenRefusal::ForeignDevice(door) => (
            "foreign_api_token",
            invalid_bearer(
                "/mcp/all",
                &format!(
                    "this token is for {door}; the requested machine is not in its fleet. Mint a \
                     token that includes it"
                ),
            ),
        ),
    };
    app.refuse_attributed(headers, "/mcp/all", peer, None, error, detail)
        .await
        .into_response()
}

/// The scope one token request is answered with, and the record that authenticated it.
struct MintedScope {
    scope: crate::channels::TokenScope,
    /// The token record's id: the audit names this, never the `srm_` secret.
    token_id: String,
}

/// `Err` is the refusal kind. The wire answer is always `unauthorized`: a caller holding a wrong,
/// foreign or revoked token learns only that it was refused.
///
/// A successful signing also marks the token used, best-effort: the in-memory last use moves on
/// every exchange, the file at the store's own throttle, and a failed write does not fail this call.
fn live_token(app: &AppState, token: &str) -> Result<Token, TokenRefusal> {
    let hash = crate::tokens::hash_token(token);
    let Some(record) = lock(&app.tokens).find_by_hash_for(&hash, &app.principal().workspace) else {
        return Err(TokenRefusal::Unauthenticated("unknown_api_token"));
    };
    // An expired token is a credential failure, checked before the scope: a caller cannot learn
    // which device it belongs to with a credential that is no longer valid.
    let now = (app.now)();
    if record
        .expires_at_ms
        .is_some_and(|expires_at| now >= expires_at)
    {
        return Err(TokenRefusal::Unauthenticated("expired_api_token"));
    }
    // A revocation event moved the workspace's epoch after this record was minted: the bearer is
    // stale even though it has not expired. A record with no epoch is legacy and is admitted.
    if record
        .grant_epoch
        .is_some_and(|epoch| epoch != app.workspace().grant_epoch)
    {
        return Err(TokenRefusal::Unauthenticated("stale_epoch"));
    }
    // The role claim is this bearer's ceiling: a member token is read-only and may not call a
    // service. An absent claim is a row written before roles existed and keeps today's behavior.
    if record.role == Some(Role::Member) {
        return Err(TokenRefusal::Unauthenticated("member_api_token"));
    }
    Ok(record)
}

/// Sign a grant from the record's own scope and mark the token used.
/// The token record's own scope, as the console forwards it: no signature, because the channel is
/// the authentication. Marking the token used happens here, after the device check.
fn token_scope(app: &AppState, record: &Token, device_id: &str) -> MintedScope {
    lock(&app.tokens).mark_used_for(&record.hash, (app.now)(), &app.principal().workspace);

    MintedScope {
        scope: crate::channels::TokenScope {
            token_id: record.id.clone(),
            device_id: device_id.to_owned(),
            scopes: record.tools.clone(),
            allow_destructive: record.allow_destructive,
            expires_at_ms: record.expires_at_ms,
            claims: None,
        },
        token_id: record.id.clone(),
    }
}

/// A device token on `/mcp/:id`: one device only, never a fleet record.
///
/// The caller has already looked the record up. This decision is made from the record alone, before
/// the registry: a token for another machine is a wrong door, and the answer must not say whether
/// the machine it was pointed at exists.
fn mint_token_scope_from(
    app: &AppState,
    device_id: &str,
    record: Token,
) -> Result<MintedScope, TokenRefusal> {
    match record.kind() {
        // The token authenticated; it is simply the wrong kind for this URL. Naming its own door
        // makes the first failing call say where the credential belongs.
        TokenKind::Fleet => Err(TokenRefusal::WrongDoor(token_door(&record))),
        TokenKind::Device if record.device_id != device_id => {
            Err(TokenRefusal::ForeignDevice(token_door(&record)))
        }
        TokenKind::Device => Ok(token_scope(app, &record, device_id)),
    }
}

/// An aggregate token on `/mcp/all`: the path is not a device, so the requested device is checked
/// against the record's list before anything is signed.
fn mint_aggregate_scope_from(
    app: &AppState,
    device_id: &str,
    record: &Token,
) -> Result<MintedScope, TokenRefusal> {
    let Some(allowed) = record.device_ids.as_ref() else {
        return Err(TokenRefusal::WrongDoor(token_door(record)));
    };
    if !allowed.iter().any(|id| id == device_id) {
        return Err(TokenRefusal::ForeignDevice(token_door(record)));
    }
    Ok(token_scope(app, record, device_id))
}

/// The JSON-RPC code a device's error envelope carries, when it is one.
fn error_code(reply: &Reply) -> Option<i64> {
    match reply {
        Reply::Error(error) => error
            .get("error")
            .and_then(|body| body.get("code"))
            .and_then(Value::as_i64),
        Reply::Result(_) => None,
    }
}

/// The message a device's JSON-RPC error carries, when it is one.
///
/// The console forwards the error envelope whole, so the message sits under `error`; the direct
/// shape is accepted too, because a caller reading only the message should not depend on the wrap.
fn error_message(reply: &Reply) -> Option<&str> {
    let Reply::Error(error) = reply else {
        return None;
    };
    error
        .get("error")
        .and_then(|body| body.get("message"))
        .or_else(|| error.get("message"))
        .and_then(Value::as_str)
}

/// A device's message, bounded for one row's evidence: a panel is not a log.
fn bounded_detail(message: &str) -> String {
    message.chars().take(64).collect()
}

/// Forward one MCP exchange to a device and record the authenticated outcome.
///
/// The caller has already checked the device and verified the grant. `invalid_params_status` is the
/// HTTP status a malformed `tools/call` gets: the custom route answers 400, the standard route
/// answers 200 with a JSON-RPC error, and both are the same authorization decision. `filter` is the
/// grant's tool list when the request is `tools/list` on the standard route; the custom route passes
/// `None` and keeps its unfiltered answer. `identity` names whose call it is — the page's own `/mcp`
/// or the terminal stream, against an AI client on `/mcp/:id` or `/mcp/all` — and the permanent
/// token's record id when one authenticated the exchange. Both facts are written on every line and
/// event this function records, except a successful poll: a `poll` read of a screen tool is the
/// console redrawing what it already shows and writes neither, while a failed one writes a `poll`
/// line (no live event) so the table keeps the machine's silence visible without counting it as the
/// AI's failure.
async fn proxy_reply(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    identity: CallIdentity<'_>,
    mut request: Value,
    invalid_params_status: StatusCode,
    filter: Option<&[String]>,
) -> Result<Reply, Box<Response>> {
    let audit_id = audit_device_id(device_id);
    let poll = identity.poll;
    // The one `trace.call` this exchange is known by: the frame carries it to the device, the audit
    // line carries it to the record, and the device journal's pair carries it on the machine. A
    // refused or timed-out exchange keeps it too, so a reader can still join the pair that exists.
    let trace = app.channels.mint_trace();
    let started = Instant::now();
    let request_id = request.get("id").cloned().unwrap_or(Value::Null);
    // A stable alias (`runs_exec`) is the same device tool as its dotted name (`runs.exec`).
    // Rewrite it before the permission check, so a grant that names the device tool covers it and
    // the device is asked for a name it declares. An exact name is never rewritten.
    crate::mcp::resolve_tool_alias(&mut request, auth.tools());
    let tool = match requested_tool(&request) {
        Ok(tool) => tool.map(str::to_owned),
        Err(()) => {
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "denied" },
                device_id: audit_id.as_deref(),
                status: invalid_params_status,
                detail: Some("invalid_tool_call"),
                tool: None,
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: None,
                machine_seq: None,
            })
            .await;
            return Err(Box::new(jsonrpc_error(
                invalid_params_status,
                request_id,
                -32602,
                "invalid params: tools/call requires params.name",
                None,
            )));
        }
    };
    let is_tools_list = request.get("method").and_then(Value::as_str) == Some("tools/list");
    // The optional capability filter on a `tools/list` is an extension this console answers
    // itself, so it is read and removed here rather than forwarded to a device that does not
    // know it. A malformed filter is the client's error and is answered before the exchange.
    let requested_groups = if is_tools_list {
        match crate::mcp::take_tool_groups(&mut request) {
            Ok(groups) => groups,
            Err(message) => {
                return Err(Box::new(jsonrpc_error(
                    invalid_params_status,
                    request_id,
                    -32602,
                    &message,
                    None,
                )))
            }
        }
    } else {
        None
    };
    // The session this call acts on, read before the frame is tagged and sent. The close's own
    // commit needs it after the request has moved into the exchange.
    let call_session = tool
        .as_deref()
        .and_then(session_arg)
        .and_then(|argument| requested_arguments(&request).get(argument))
        .and_then(Value::as_str)
        .map(str::to_owned);
    // The sentence a person reads, built from the call's own arguments — never a guess. It is made
    // once, before the wait, so every outcome publishes the same description of the same call.
    let sentence = match tool.as_deref() {
        Some(tool) => crate::activity::describe(tool, requested_arguments(&request)),
        None => "Listed the machine's tools".to_owned(),
    };
    let publish_sentence = sentence.clone();
    // What the page shows when the row is opened: the call's own arguments, bounded, plus the run's
    // output tail when there is one. Built once, before the wait, like the sentence.
    let mut evidence = tool
        .as_deref()
        .and_then(|tool| crate::activity::detail(tool, requested_arguments(&request)));

    if let Some(tool) = tool.as_deref() {
        // The one allowlist rule: `*` is a wildcard, as it is on the device, and the control plane
        // is never withheld — a credential that predates `txn.*` must still be able to group work.
        if !summrise_core::auth::permits(auth.tools(), tool) {
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "denied" },
                device_id: audit_id.as_deref(),
                status: StatusCode::FORBIDDEN,
                detail: Some("tool_not_permitted"),
                tool: Some(tool),
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: None,
                machine_seq: None,
            })
            .await;
            return Err(Box::new(jsonrpc_error(
                StatusCode::FORBIDDEN,
                request_id,
                -32001,
                &format!(
                    "tool {tool} is not permitted by the presented credential; include it in \
                     the token or grant, then try again"
                ),
                Some(json!({ "tool": tool })),
            )));
        }
    }

    // **ANNOUNCE THE CALL BEFORE THE WAIT.** A run can keep the device five minutes while the proxy
    // gives up at ninety seconds; without this frame the band reads "Quiet" for exactly the call a
    // person most needs to see. The guard clears it on every exit.
    let _running = match tool.as_deref() {
        Some(tool) if !poll => Some(app.start_call(
            identity.caller,
            audit_id.as_deref(),
            tool,
            evidence.as_ref(),
            identity.token_id,
        )),
        _ => None,
    };

    // **A CALL THAT PARKS IS WAITED FOR.** A run blocks on the device for its own timeout (the
    // device's cap is ten minutes) and a read long-polls for its `wait_ms` (capped at thirty
    // seconds), so both bounds follow the argument the client sent: the channel's wait for the
    // answer and the proxy's backstop around it. Without this the console's own thirty-second bound
    // would cut a legal read at exactly the wait the device was allowed to spend. Every other tool
    // keeps `mcp_timeout`, and a device that has not answered in it is one to give up on.
    let wait = call_wait(&request);
    let TaggedExchange {
        answered,
        trace,
        txn: mut row_txn,
        one_shot,
    } = match exchange_tagged(app, device_id, auth, request, wait, identity.auto_txn).await {
        Ok(tagged) => tagged,
        Err(TaggedFailure {
            error: TxnUnavailable::Refused(response),
            ..
        }) => return Err(response),
        Err(TaggedFailure {
            error,
            trace: failed_trace,
            txn: failed_txn,
        }) => match error {
            TxnUnavailable::Timeout => {
                app.publish_work(
                    poll,
                    LiveCall {
                        device_id: audit_id.as_deref(),
                        tool: tool.as_deref(),
                        sentence: &publish_sentence,
                        status: StatusCode::GATEWAY_TIMEOUT,
                        ok: false,
                        detail: "device timeout",
                        ms: started.elapsed().as_millis() as u64,
                        evidence: evidence.clone(),
                        caller: identity.caller,
                        token_id: identity.token_id,
                        trace: Some(&failed_trace),
                        txn: failed_txn.as_deref(),
                        machine_seq: None,
                        error_kind: None,
                        outcome: None,
                    },
                );
                app.record_facts(AuditFacts {
                    kind: if poll { "poll" } else { "denied" },
                    device_id: audit_id.as_deref(),
                    status: StatusCode::GATEWAY_TIMEOUT,
                    detail: Some("device timeout"),
                    tool: tool.as_deref(),
                    token_id: identity.token_id,
                    caller: Some(identity.caller),
                    trace: Some(&failed_trace),
                    txn: failed_txn.as_deref(),
                    machine_seq: None,
                })
                .await;
                return Err(Box::new(
                    ApiError::gateway_timeout("device timeout").into_response(),
                ));
            }
            TxnUnavailable::Link(error) => {
                let now = (app.now)();
                let failure = failure_for(error, app.link_state(device_id, now), now);
                app.publish_work(
                    poll,
                    LiveCall {
                        device_id: audit_id.as_deref(),
                        tool: tool.as_deref(),
                        sentence: &publish_sentence,
                        status: failure.status(),
                        ok: false,
                        detail: failure.detail,
                        ms: started.elapsed().as_millis() as u64,
                        evidence: evidence.clone(),
                        caller: identity.caller,
                        token_id: identity.token_id,
                        trace: Some(&failed_trace),
                        txn: failed_txn.as_deref(),
                        machine_seq: None,
                        error_kind: None,
                        outcome: None,
                    },
                );
                app.record_facts(AuditFacts {
                    kind: if poll { "poll" } else { "denied" },
                    device_id: audit_id.as_deref(),
                    status: failure.status(),
                    detail: Some(failure.detail),
                    tool: tool.as_deref(),
                    token_id: identity.token_id,
                    caller: Some(identity.caller),
                    trace: Some(&failed_trace),
                    txn: failed_txn.as_deref(),
                    machine_seq: None,
                })
                .await;
                return Err(Box::new(failure.into_response()));
            }
            TxnUnavailable::Refused(_) => {
                unreachable!("a refused exchange returned before its trace was used")
            }
        },
    };

    {
        // **THE MACHINE'S OWN POSITION FOR THIS CALL (round 9).** The frame named the outcome
        // half's journal `seq`; the audit line below records it, so the row can be read back
        // from the machine by its own sequence rather than guessed from two clocks.
        let machine_seq = answered.journal_seq;
        let mut reply = answered.reply;
        add_refusal_next_hint(&mut reply, device_id);
        // The implicit session and transaction are the caller's to read back: the result carries
        // their ids beside the run's own facts.
        if let Some(one) = &one_shot {
            attach_one_shot_ids(&mut reply, one);
        }
        // A device answers -32002 when a destructive call's credential did not consent to it.
        // There is no ninety-second hold: the token's consent was the decision, and a call it
        // did not authorize is refused now, with a sentence that says how to authorize it.
        if error_code(&reply) == Some(-32002) {
            if let Reply::Error(error) = &mut reply {
                if let Some(inner) = error.get_mut("error") {
                    inner["message"] = json!(
                            "this token does not allow destructive calls; mint one with destructive consent to run it"
                        );
                }
            }
            app.publish_work(
                poll,
                LiveCall {
                    device_id: audit_id.as_deref(),
                    tool: tool.as_deref(),
                    sentence: &publish_sentence,
                    status: StatusCode::FORBIDDEN,
                    ok: false,
                    detail: "destructive_without_consent",
                    ms: started.elapsed().as_millis() as u64,
                    evidence: evidence.clone(),
                    caller: identity.caller,
                    token_id: identity.token_id,
                    trace: Some(&trace),
                    txn: row_txn.as_deref(),
                    machine_seq,
                    error_kind: None,
                    outcome: None,
                },
            );
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "denied" },
                device_id: audit_id.as_deref(),
                status: StatusCode::FORBIDDEN,
                detail: Some("destructive_without_consent"),
                tool: tool.as_deref(),
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: row_txn.as_deref(),
                machine_seq,
            })
            .await;
            return Ok(reply);
        }
        if let (Some(groups), Reply::Result(result)) = (requested_groups.as_deref(), &mut reply) {
            if let Err(message) = crate::mcp::filter_tools_by_groups(result, groups) {
                // A group no tool names is answered in the protocol's own error shape, as the
                // device would answer it, rather than as an empty list the client cannot tell
                // from "this family has no tools".
                reply = Reply::Error(crate::mcp::jsonrpc_error_body(
                    request_id.clone(),
                    -32602,
                    &message,
                ));
            }
        }
        if let (Some(allowed), true) = (filter, is_tools_list) {
            if let Reply::Result(result) = &mut reply {
                // `filter_tools_for` runs the global allow-list filter first and then removes any
                // tool bound to a foreign workspace; calling both would do the first pass twice.
                crate::mcp::filter_tools_for(result, allowed, &app.principal().workspace);
            }
        }
        // **THE ROW'S FIELDS THE ANSWER MINTED.** A `txn.begin` learns its id only from its own
        // answer, and a `commit`/`abort` answers the receipt; both are copied onto the row so the
        // page groups by the record instead of drawing an unknown, purpose-less begin.
        if let Some(answer_txn) = copy_transaction_answer(tool.as_deref(), &reply, &mut evidence) {
            row_txn = Some(answer_txn);
        }
        // The audit keeps the outcome as a code; the live event also carries the device's own
        // sentence, because the panel is where a person reads why a call was refused.
        let detail = if tool.as_deref() == Some("runs.exec") {
            run_detail(&reply)
        } else {
            reply_detail(&reply)
        };
        // **A TOOL THAT ANSWERED IS NOT NECESSARILY A SUCCESS.** MCP puts the failure in the
        // result (`isError: true` with its reason), and a run says so with its exit code. A
        // device older than that rule refuses a `tools/call` with a JSON-RPC error envelope.
        // All three become a non-200 audit line; the HTTP answer to the caller is untouched,
        // and a protocol error on ping/initialize/tools/list stays a 200 answer.
        let tool_failure = tool_failure(&reply, tool.as_deref());
        let (ok, status, audit_detail, live_detail) = match &reply {
            Reply::Result(_) => match tool_failure {
                Some(reason) => (false, TOOL_REFUSED_STATUS, Some(reason.clone()), reason),
                None => (
                    true,
                    StatusCode::OK,
                    detail.clone(),
                    detail.clone().unwrap_or_default(),
                ),
            },
            Reply::Error(_) => match tool_failure {
                Some(reason) => (false, TOOL_REFUSED_STATUS, Some(reason.clone()), reason),
                None => (
                    false,
                    StatusCode::OK,
                    detail.clone(),
                    error_message(&reply)
                        .map(bounded_detail)
                        .unwrap_or_else(|| detail.clone().unwrap_or_default()),
                ),
            },
        };
        // A session that closed successfully ends its transaction. New devices abort the
        // session-bound record themselves and say so in the first text JSON; old devices omit that
        // fact and retain the legacy post-close commit.
        if ok && tool.as_deref() == Some("terminal.close") {
            if let Some(session) = call_session.as_deref() {
                if terminal_close_reports_txn_cleanup(&reply) {
                    forget_session_txn(app, device_id, session).await;
                } else {
                    close_session_txn(app, device_id, session).await;
                }
            }
        }
        // The row's words match the form's for the one failure a person causes by typing a
        // command: "Could not run the command", with the device's reason one click away.
        let publish_sentence = if tool.as_deref() == Some("runs.exec") && !ok {
            "Could not run the command".to_owned()
        } else {
            publish_sentence
        };
        if tool.as_deref() == Some("runs.exec") {
            // The evidence object is the page's, not the audit's: a run with no arguments still
            // gets one so its exit facts have somewhere to live.
            if let Some(run) = run_evidence(&reply) {
                let evidence = evidence.get_or_insert_with(|| json!({}));
                if let Some(object) = evidence.as_object_mut() {
                    if let Some(output) = run.tail {
                        object.insert("output".to_owned(), json!(output));
                    }
                    if let Some(exit_code) = run.exit_code {
                        object.insert("exit_code".to_owned(), json!(exit_code));
                    }
                    if let Some(timed_out) = run.timed_out {
                        object.insert("timed_out".to_owned(), json!(timed_out));
                    }
                }
            }
        }
        // A screenshot is evidence a row can open, not a data URL in an event: the image stays
        // in the console's memory, and the event names the path and the moment. A device answer
        // that is not a PNG is still the device's result, but it gets no `shot` it cannot serve.
        if ok && tool.as_deref() == Some("screen.capture") {
            if let (Some(device), Some(encoded)) = (audit_id.as_deref(), screen_png(&reply)) {
                let captured_at_ms = (app.now)();
                if let Some(image_id) =
                    app.captures
                        .remember_for(device, &encoded, &app.principal().workspace)
                {
                    let evidence = evidence.get_or_insert_with(|| json!({}));
                    if let Some(object) = evidence.as_object_mut() {
                        object.insert(
                            "shot".to_owned(),
                            json!(format!("/activity/shot/{device}/{image_id}")),
                        );
                        object.insert("captured_at_ms".to_owned(), json!(captured_at_ms));
                    }
                }
            }
        }
        // **THE DEVICE'S VERDICT IS NOT THE TRANSPORT'S `ok`.** An `unknown` replay still answered,
        // so `ok` stays true while these additive fields say the result was not confirmed. Only a
        // `runs.exec` answer carries them; the web decides which of the two draws the row.
        let (error_kind, outcome) = if tool.as_deref() == Some("runs.exec") {
            match run_verdict(&reply) {
                Some((kind, phrase)) => ((kind != NO_ERROR_KIND).then_some(kind), Some(phrase)),
                None => (None, None),
            }
        } else {
            (None, None)
        };
        // A successful poll of a screen read is the console redrawing what it already has.
        // It is neither an audit line nor a live event; a failed poll still writes its `poll`
        // line below, so the operator can find the machine's silence in the Activity Table.
        let silent_poll = poll && ok && is_poll_read(tool.as_deref());
        if !silent_poll {
            app.publish_work(
                poll,
                LiveCall {
                    device_id: audit_id.as_deref(),
                    tool: tool.as_deref(),
                    sentence: &publish_sentence,
                    status,
                    ok,
                    detail: &live_detail,
                    ms: started.elapsed().as_millis() as u64,
                    evidence,
                    caller: identity.caller,
                    token_id: identity.token_id,
                    trace: Some(&trace),
                    txn: row_txn.as_deref(),
                    machine_seq,
                    error_kind,
                    outcome,
                },
            );
            app.record_facts(AuditFacts {
                kind: if poll { "poll" } else { "mcp" },
                device_id: audit_id.as_deref(),
                status,
                detail: audit_detail.as_deref(),
                tool: tool.as_deref(),
                token_id: identity.token_id,
                caller: Some(identity.caller),
                trace: Some(&trace),
                txn: row_txn.as_deref(),
                machine_seq,
            })
            .await;
        }
        Ok(reply)
    }
}

/// Forward one MCP exchange and turn the reply into the HTTP response.
///
/// A device `error` envelope is HTTP 200 with the JSON-RPC body unchanged: an MCP client treats a
/// non-2xx as a transport failure and would lose the error's code and message.
async fn forward(
    app: &AppState,
    device_id: &str,
    auth: &RequestAuth<'_>,
    identity: CallIdentity<'_>,
    request: Value,
    invalid_params_status: StatusCode,
    filter: Option<&[String]>,
) -> Response {
    match proxy_reply(
        app,
        device_id,
        auth,
        identity,
        request,
        invalid_params_status,
        filter,
    )
    .await
    {
        Ok(Reply::Result(result)) => (StatusCode::OK, Json(result)).into_response(),
        Ok(Reply::Error(error)) => (StatusCode::OK, Json(error)).into_response(),
        Err(response) => *response,
    }
}

/// `POST /mcp`: verify the operator's grant, enforce the tool it permits, then forward one MCP
/// exchange over the device channel.
///
/// The console verifies its own signature, which is what makes this route refuse a grant altered in
/// transit. It also enforces the grant's tools before the frame leaves: a `tools/call` naming a tool
/// the grant does not cover is a 403 JSON-RPC error, audited with the tool name and `denied`. The
/// verified grant itself travels with every frame, so the device can re-verify the same bytes offline
/// and apply its own authorization rules as well; the proxy's check is defence in depth, not the
/// only one.
///
/// A device `error` envelope is an MCP-level answer, not a transport failure: it is returned as HTTP
/// 200 with the JSON-RPC body unchanged, because an MCP client treats a non-2xx as a transport
/// failure and would lose the error's `code`/`message`/`data`.
///
/// A device that is between connections (the request waits [`crate::channels::RECONNECT_WAIT`] for
/// the next one) returns 503, because nothing was written and the operator's client can retry. The
/// sentence and the retry hint come from [`LinkState`]: "reconnecting" (with `retry_after_ms`) while
/// the last frame is recent, otherwise "not connected since <age>" with no hint. A request whose
/// channel closed after the frame was written returns 502 with no retry hint: the outcome is
/// unknown, and a retry could execute it twice. 504 remains the request the device took and did not
/// answer.
///
/// This route's refusals are audited: the operator session has already proved a credential. The
/// standard route (`/mcp/:id`) shares the same three pieces and sends its pre-authentication refusals
/// to the denial log instead.
async fn proxy_mcp(
    State(app): State<AppState>,
    session: OperatorSession,
    headers: HeaderMap,
    Json(body): Json<McpProxy>,
) -> Response {
    if let Err(error) = require_operator(&app, &session.principal).await {
        return error.into_response();
    }
    let audit_id = audit_device_id(&body.device_id);

    if let Err(error) = ensure_registered(&app, &body.device_id) {
        return app
            .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    if let Err(error) = resolve_device(&app, &body.device_id) {
        return app
            .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    // C1: a portable principal credential is a whole authority of its own, forwarded unverified.
    // The console has no workspace pin, so it never treats the claims as authority here; the
    // device's one authorize pass is the decision. The page session still authenticates the HTTP
    // request, but the frame carries one authority: the credential, never a grant or token beside
    // it. With the flag off the header is not read at all and this is today's path exactly.
    let principal = if app.c1_assertions {
        match crate::mcp::principal_from_headers(&headers) {
            Ok(principal) => principal,
            Err(problem) => {
                return app
                    .deny_from(
                        Some(Caller::Console),
                        audit_id.as_deref(),
                        ApiError::bad_request(problem.code()),
                    )
                    .await
                    .into_response()
            }
        }
    } else {
        None
    };
    if principal.is_some() && (body.grant.is_some() || crate::mcp::bearer_value(&headers).is_some())
    {
        return app
            .deny_from(
                Some(Caller::Console),
                audit_id.as_deref(),
                ApiError::bad_request("multiple_authorities"),
            )
            .await
            .into_response();
    }
    // The operator's session is the credential. A legacy client may still present a grant, verified
    // exactly as before; a client that presents none gets the operator's own authority: every tool on
    // the named device, destructive allowed. "I have a token" means "I may do everything".
    let legacy = match &body.grant {
        Some(grant) => {
            if let Err(error) = verify_presented(&app, &body.device_id, grant) {
                return app
                    .deny_from(Some(Caller::Console), audit_id.as_deref(), error)
                    .await
                    .into_response();
            }
            Some(grant)
        }
        None => None,
    };
    let operator_scope = operator_scope(&body.device_id);
    // A grant on this route is a client still using the operator transport: it is not the console's
    // own page, so the console opens no transaction for it. The page never presents one.
    let auto_txn = body.grant.is_none();
    let auth = match (&legacy, &principal) {
        (_, Some(credential)) => RequestAuth::Principal(credential),
        (Some(grant), None) => RequestAuth::Grant(grant),
        (None, None) => RequestAuth::Token(&operator_scope),
    };
    forward(
        &app,
        &body.device_id,
        &auth,
        CallIdentity {
            caller: Caller::Console,
            token_id: None,
            // The page's own automatic reads say so. A legacy grant on this route is a client that
            // still uses the operator transport; it must not be able to hide behind the marker.
            poll: body.poll && body.grant.is_none(),
            auto_txn,
        },
        body.request,
        StatusCode::BAD_REQUEST,
        None,
    )
    .await
}

/// `POST /mcp/:id`: the standard MCP transport an AI client connects to.
///
/// The authority is one of three credentials: a grant envelope, verified exactly as it always was;
/// a token, found by hash, checked for expiry and against this path's device and exchanged for a
/// sixty-second grant with the token's tools and consent; or - with `SUMMRISE_C1_ASSERTIONS` on -
/// the C1 principal credential, forwarded whole because only the device can verify it. The device
/// sees exactly one of them per frame.
///
/// Either credential is checked before the device lookup (no registry oracle) and before the body is
/// read (no 8 MiB buffer for an unauthenticated caller). Everything before a verified grant or a
/// valid token goes to the denial log; everything after it is an audited action. A 401 names this
/// door and the reason (no bearer, unknown or revoked, expired, the other door's token, another
/// machine's token) and carries `WWW-Authenticate`; once a token has authenticated, an id that names
/// no machine is a 404 `unknown_device`, not another token blamed for the wrong door.
async fn standard_mcp(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    request: axum::extract::Request,
) -> Response {
    let audit_id = audit_device_id(&device_id);
    let (parts, body) = request.into_parts();
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip());
    let headers = parts.headers;

    if !crate::mcp::content_type_is_json(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({ "error": "unsupported_media_type" })),
        )
            .into_response();
    }
    if !crate::mcp::accept_allows_json(&headers) {
        return (
            StatusCode::NOT_ACCEPTABLE,
            Json(json!({ "error": "not_acceptable" })),
        )
            .into_response();
    }

    let door = device_door(&device_id);
    let Some(bearer) = crate::mcp::bearer_from_headers(&headers, app.c1_assertions) else {
        // The flag on and a credential header present means it was malformed, oversized, or sent
        // beside a bearer. The flag off never reaches this: the header is not read at all.
        if app.c1_assertions && headers.contains_key(crate::mcp::PRINCIPAL_CREDENTIAL_HEADER) {
            let code = match crate::mcp::principal_from_headers(&headers) {
                Err(problem) => problem.code(),
                Ok(_) => "multiple_authorities",
            };
            return app
                .refuse_attributed(
                    &headers,
                    "/mcp/:id",
                    peer,
                    audit_id.as_deref(),
                    ApiError::bad_request(code),
                    code,
                )
                .await
                .into_response();
        }
        let problem = crate::mcp::bearer_problem(&headers);
        let error = bearer_unauthorized(&door, problem, "the device token (srm_…)");
        let detail = error.code;
        return app
            .refuse_attributed(
                &headers,
                "/mcp/:id",
                peer,
                audit_id.as_deref(),
                error,
                detail,
            )
            .await
            .into_response();
    };
    // Two bearer types, one grant from here on: a presented envelope is verified exactly as before,
    // and a token mints an envelope with the token's scope. A token failure is a
    // pre-authentication refusal, so it goes to the denial log, never to the audit. Only a token
    // gives the forwarded lines a token id; a grant has no permanent record to name.
    enum BearerAuth {
        Grant(GrantEnvelope),
        Token(crate::channels::TokenScope),
        Principal(summrise_protocol::PrincipalCredential),
    }
    let (bearer_auth, token_id) = match bearer {
        crate::mcp::BearerKind::Principal(credential) => (BearerAuth::Principal(*credential), None),
        crate::mcp::BearerKind::Grant(grant) => {
            if let Err(error) = verify_presented(&app, &device_id, &grant) {
                let detail = error.code;
                return app
                    .refuse_attributed(
                        &headers,
                        "/mcp/:id",
                        peer,
                        audit_id.as_deref(),
                        error,
                        detail,
                    )
                    .await
                    .into_response();
            }
            (BearerAuth::Grant(grant), None)
        }
        crate::mcp::BearerKind::Token(token) => {
            // The credential is looked up before the registry, and the door it opens is decided
            // before the registry too: a token names its own machine, so an id it does not name is
            // refused as a wrong door without asking whether that id exists. The registry is
            // consulted only for the machine the token names (the shared check below).
            let record = match live_token(&app, &token) {
                Ok(record) => record,
                Err(TokenRefusal::Unauthenticated(detail)) => {
                    let reason = match detail {
                        "expired_api_token" => {
                            format!("the bearer token has expired; mint a new one for {door}")
                        }
                        "stale_epoch" => format!(
                            "the bearer token is stale: the workspace's grants were rotated after \
                             it was minted; mint a new one for {door}"
                        ),
                        "member_api_token" => format!(
                            "this token's role is read-only; mint a token with the operator role \
                             for {door}"
                        ),
                        _ => format!(
                            "the bearer token is not one this console issued, or it was revoked; \
                             mint a new token for {door}"
                        ),
                    };
                    return app
                        .refuse_attributed(
                            &headers,
                            "/mcp/:id",
                            peer,
                            audit_id.as_deref(),
                            invalid_bearer(&door, &reason),
                            detail,
                        )
                        .await
                        .into_response();
                }
                Err(_) => {
                    return app
                        .refuse_attributed(
                            &headers,
                            "/mcp/:id",
                            peer,
                            audit_id.as_deref(),
                            invalid_bearer(
                                &door,
                                &format!(
                                    "the bearer token was not accepted; mint a new one for {door}"
                                ),
                            ),
                            "unknown_api_token",
                        )
                        .await
                        .into_response();
                }
            };
            match mint_token_scope_from(&app, &device_id, record) {
                Ok(minted) => (BearerAuth::Token(minted.scope), Some(minted.token_id)),
                // A live token of the other kind is authenticated, so its refusal may name the door
                // it opens. The audit keeps the difference from a plain wrong-device attempt.
                Err(TokenRefusal::WrongDoor(token_door)) => {
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: audit_id.as_deref(),
                        status: StatusCode::UNAUTHORIZED,
                        detail: Some("api_token_wrong_endpoint"),
                        tool: None,
                        token_id: None,
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    return invalid_bearer(
                        &door,
                        &format!(
                            "this token is for {token_door}; a device endpoint takes a device \
                             token for that machine"
                        ),
                    )
                    .into_response();
                }
                Err(TokenRefusal::ForeignDevice(token_door)) => {
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: audit_id.as_deref(),
                        status: StatusCode::UNAUTHORIZED,
                        detail: Some("api_token_device_mismatch"),
                        tool: None,
                        token_id: None,
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    return invalid_bearer(
                        &door,
                        &format!(
                            "this token is for {token_door}; it is not accepted at another \
                             machine's endpoint"
                        ),
                    )
                    .into_response();
                }
                Err(TokenRefusal::Unauthenticated(detail)) => {
                    // `live_token` already succeeded, so this arm is unreachable in the current
                    // split; it still names the door rather than falling back to a bare 401.
                    return app
                        .refuse_attributed(
                            &headers,
                            "/mcp/:id",
                            peer,
                            audit_id.as_deref(),
                            invalid_bearer(
                                &door,
                                &format!("the bearer token could not be re-read; mint a new one for {door}"),
                            ),
                            detail,
                        )
                        .await
                        .into_response();
                }
            }
        }
    };
    let auth = match &bearer_auth {
        BearerAuth::Grant(grant) => RequestAuth::Grant(grant),
        BearerAuth::Token(scope) => RequestAuth::Token(scope),
        BearerAuth::Principal(credential) => RequestAuth::Principal(credential),
    };
    if let Err(error) = ensure_registered(&app, &device_id) {
        return app
            .deny_from(Some(Caller::Client), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    // A presented grant is a bearer for one device: resolve its own device against the principal
    // before the envelope is trusted. This runs after the registry's "no such machine" answer so a
    // removed device still gets its unchanged 404, and a foreign one gets only the wire code.
    if let BearerAuth::Grant(_) = &bearer_auth {
        let grant_denied = {
            let devices = lock(&app.devices);
            crate::mcp::grant_from_headers_for(&devices, &headers, &app.principal().workspace).err()
        };
        if let Some(McpWorkspaceDenied::WorkspaceDenied(code)) = grant_denied {
            let error = ApiError::forbidden(code);
            let detail = error.code;
            return app
                .refuse_attributed(
                    &headers,
                    "/mcp/:id",
                    peer,
                    audit_id.as_deref(),
                    error,
                    detail,
                )
                .await
                .into_response();
        }
    }
    if let Err(error) = resolve_device(&app, &device_id) {
        return app
            .deny_from(Some(Caller::Client), audit_id.as_deref(), error)
            .await
            .into_response();
    }
    // The workspace profile is the second authorization rule, after the credential admitted this
    // device: `open` admits a same-workspace member, `strict` needs an explicit workspace grant,
    // and the token's own allow-list narrows both. Cross-workspace is refused above under both.
    if !app.workspace().permits_device(&device_id) {
        app.record_facts(AuditFacts {
            kind: "denied",
            device_id: audit_id.as_deref(),
            status: StatusCode::FORBIDDEN,
            detail: Some("workspace_policy_denied"),
            tool: None,
            token_id: token_id.as_deref(),
            caller: Some(Caller::Client),
            trace: None,
            txn: None,
            machine_seq: None,
        })
        .await;
        return ApiError::forbidden("workspace_policy_denied").into_response();
    }

    // The grant is verified, so this buffer can only be filled by a caller who proved a credential.
    let bytes = match axum::body::to_bytes(body, MAX_STANDARD_MCP_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "error": "payload_too_large" })),
            )
                .into_response()
        }
    };
    let request: Value = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(crate::mcp::jsonrpc_error_body(
                    Value::Null,
                    -32700,
                    "parse error",
                )),
            )
                .into_response()
        }
    };
    let Some(object) = request.as_object() else {
        return invalid_protocol_request(Value::Null, "invalid request");
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid_protocol_request(Value::Null, "invalid request");
    }
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = object
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return invalid_protocol_request(id, "invalid request");
    };
    if object.get("id").is_none() {
        // A notification. `notifications/initialized` is the only one with meaning here; the rest
        // are dropped, as JSON-RPC says a notification gets no answer.
        return StatusCode::ACCEPTED.into_response();
    }

    match method.as_str() {
        "initialize" => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_result(
                id,
                crate::mcp::initialize_result(&device_id, &app.version),
            )),
        )
            .into_response(),
        "ping" => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_result(id, json!({}))),
        )
            .into_response(),
        "tools/list" => {
            forward(
                &app,
                &device_id,
                &auth,
                CallIdentity {
                    caller: Caller::Client,
                    token_id: token_id.as_deref(),
                    poll: false,
                    // A client's own transaction is the device's gate to meet; the console only
                    // forwards what the client sent.
                    auto_txn: false,
                },
                request,
                StatusCode::OK,
                Some(auth.tools()),
            )
            .await
        }
        "tools/call" => {
            forward(
                &app,
                &device_id,
                &auth,
                CallIdentity {
                    caller: Caller::Client,
                    token_id: token_id.as_deref(),
                    poll: false,
                    // A client's own transaction is the device's gate to meet; the console only
                    // forwards what the client sent.
                    auto_txn: false,
                },
                request,
                StatusCode::OK,
                None,
            )
            .await
        }
        _ => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_error_body(
                id,
                -32601,
                "method not found",
            )),
        )
            .into_response(),
    }
}

/// Where one `device` argument points inside an aggregate token's scope.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DeviceResolution {
    Resolved(String),
    /// The machine resolved, but its identity is revoked: answered exactly like [`Unknown`],
    /// with one denial row that says `revoked_peer`.
    Revoked,
    /// A registered machine, but not one this token lists.
    OutOfScope,
    /// A name or id no machine in the fleet has: a typo or a removed machine, not a scope refusal.
    Unknown,
    Ambiguous,
    /// A service name several in-scope machines registered: the caller must pick one.
    AmbiguousService(Vec<DeviceRef>),
}

/// Resolve the `device` argument against the token's allowed ids and the registered names.
///
/// An exact id wins. A name is matched only among the **allowed** devices, so a name that exists
/// outside the scope is an out-of-scope request, not a hint; a name shared by two allowed devices is
/// ambiguous rather than resolved by order. A value that names no machine at all is [`Unknown`]:
/// the operator needs to check the id, not mint another token.
///
/// A value that names no machine may still name a service. `offering` is the in-scope devices that
/// registered it (computed by the caller from the workspace-scoped directory, so it can never hold
/// another workspace's device): one is that machine, several are [`AmbiguousService`], none stays
/// [`Unknown`]. A service never overrides a device id or name - the explicit paths are unchanged.
fn resolve_aggregate_device(
    allowed: &[String],
    in_scope: &[DeviceRef],
    fleet: &[DeviceRef],
    requested: &str,
    offering: &[DeviceRef],
) -> DeviceResolution {
    if allowed.iter().any(|id| id == requested) {
        return DeviceResolution::Resolved(requested.to_owned());
    }
    let matches: Vec<&String> = in_scope
        .iter()
        .filter(|device| device.name.as_deref() == Some(requested))
        .map(|device| &device.id)
        .collect();
    match matches.as_slice() {
        [id] => DeviceResolution::Resolved((*id).clone()),
        [] => {
            let exists = fleet
                .iter()
                .any(|device| device.id == requested || device.name.as_deref() == Some(requested));
            if exists {
                DeviceResolution::OutOfScope
            } else {
                resolve_service_uri(offering)
            }
        }
        _ => DeviceResolution::Ambiguous,
    }
}

/// The URI a `device` argument spells, or `None` when it is the legacy bare value.
///
/// `://` is the reserved marker (ADR D9): a value carrying it is a URI attempt, so a parse failure
/// is refused as a URI and never re-read as a device id or name. Everything without the marker is
/// the reviewed legacy path, unchanged.
fn aggregate_service_uri(requested: &str) -> Result<Option<ServiceUri>, ServiceUriError> {
    match ServiceUri::parse(requested) {
        Ok(uri) => Ok(Some(uri)),
        Err(ServiceUriError::NotAUri) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Decide a service URI's target: a URI names a service, never a device id or name.
///
/// `offering` is already the workspace-scoped holders narrowed by the token's allow-list, so this
/// is the same three answers the legacy service fallback gives - and no id/name fallback, which is
/// what makes the URI unambiguous about the namespace it addresses.
fn resolve_service_uri(offering: &[DeviceRef]) -> DeviceResolution {
    match offering {
        [] => DeviceResolution::Unknown,
        [only] => DeviceResolution::Resolved(only.id.clone()),
        several => DeviceResolution::AmbiguousService(several.to_vec()),
    }
}

/// The one unknown-device answer: a machine that does not exist is not a scope refusal.
fn unknown_device_refusal(requested: &str, uri: Option<&ServiceUri>) -> (String, Value) {
    (
        format!(
            "unknown device: {requested} is not in this console's fleet; check the id on \
             the Machines page"
        ),
        with_service_ref(json!({ "device": requested }), uri),
    )
}

/// The one workspace-profile refusal: the device resolved, the profile did not admit it.
fn workspace_policy_refusal(device_id: &str) -> (String, Value) {
    (
        format!(
            "device {device_id} is not permitted by this workspace's policy; an admin can grant \
             it on the workspace page"
        ),
        json!({ "device": device_id }),
    )
}

/// The legacy resolution arm, unchanged: id -> unique device name -> service for a bare value,
/// and holders only for a URI. P4-3's flag-off path calls exactly this, so the reviewed
/// precedence keeps one home.
fn inline_aggregate_resolution(
    app: &AppState,
    service_uri: &Option<ServiceUri>,
    devices: &[DeviceRef],
    fleet: &[DeviceRef],
    allowed: &[String],
    requested: &str,
) -> DeviceResolution {
    let resolution = match service_uri {
        None => {
            // A `device` value that names no machine may still name a service. Routing is
            // workspace-scoped and then narrowed to this token's devices: the directory knows
            // only the caller's workspace, and the token's list is the one authorization rule.
            let offering: Vec<DeviceRef> = match summrise_protocol::ServiceName::parse(requested) {
                Ok(name) => {
                    let holders = app
                        .channels
                        .route_service(&app.principal().workspace, &name);
                    devices
                        .iter()
                        .filter(|device| holders.contains(&device.id))
                        .cloned()
                        .collect()
                }
                Err(_) => Vec::new(),
            };
            resolve_aggregate_device(allowed, devices, fleet, requested, &offering)
        }
        Some(uri) => {
            // A URI addresses the service namespace only: the id/name paths are not consulted
            // for it. The holders come from the caller's workspace and are narrowed by the same
            // token allow-list as the bare path, so a URI adds no reach.
            let holders = app
                .channels
                .route_service(&app.principal().workspace, uri.authority());
            let offering: Vec<DeviceRef> = devices
                .iter()
                .filter(|device| holders.contains(&device.id))
                .cloned()
                .collect();
            resolve_service_uri(&offering)
        }
    };
    // The legacy door is not a revocation bypass: a resolved device whose identity is in the
    // signed snapshot collapses to the same Revoked outcome (Unknown on the wire, one denial
    // row) the router gives, so flag-off and bare-name calls cannot reach a revoked peer.
    if let DeviceResolution::Resolved(id) = &resolution {
        if app.revocations().is_revoked(id) {
            return DeviceResolution::Revoked;
        }
    }
    resolution
}

/// Add the versioned `service` member to a refusal's data when the argument was a URI.
///
/// The member is additive beside `device`, which an old reader still reads unchanged (ADR §6); a
/// bare argument's data is returned exactly as it was.
fn with_service_ref(mut data: Value, uri: Option<&ServiceUri>) -> Value {
    if let Some(uri) = uri {
        data["service"] = json!(ServiceRef::new(uri.scheme(), uri.authority().clone()));
    }
    data
}

/// The sentence and data an unresolved device argument is refused with.
///
/// The wire code stays the plan's one scope refusal, so the data always names the `device` value
/// as sent. When the value was merely ambiguous the data also carries a bounded
/// [`crate::mcp::next_step`]: that refusal is the caller's to fix with the machine id. Every other
/// resolution keeps its answer byte-identical.
fn device_resolution_refusal(requested: &str, resolution: &DeviceResolution) -> (String, Value) {
    let message = match resolution {
        DeviceResolution::Ambiguous => format!(
            "device name {requested} is ambiguous: it matches more than one \
             machine in this token's fleet; use the machine id instead"
        ),
        DeviceResolution::AmbiguousService(candidates) => format!(
            "device {requested} is ambiguous: it names a service offered by more \
             than one machine in this token's fleet: {}; use the machine id instead",
            crate::mcp::device_list_bounded(candidates)
        ),
        _ => format!(
            "device {requested} is not permitted by this token; it is not in the \
             token's fleet. Mint a token that includes it, or call a machine the \
             token lists"
        ),
    };
    let mut data = json!({ "device": requested });
    if matches!(
        resolution,
        DeviceResolution::Ambiguous | DeviceResolution::AmbiguousService(_)
    ) {
        data["next"] = crate::mcp::next_step(
            "use_machine_id",
            "the name matches more than one machine; retry with the machine id from the Machines page",
        );
    }
    (message, data)
}

/// What an aggregate `tools/call` carried as `params.arguments.device`.
#[derive(Clone, Debug, PartialEq, Eq)]
enum AggregateDeviceArgument {
    /// A non-empty string, used exactly as sent.
    Named(String),
    /// No device argument at all: the call may default to the only device in scope.
    Absent,
    /// Present but not a non-empty string: refused as it always was.
    Invalid,
}

/// Remove `params.arguments.device` from a `tools/call`, saying what was there.
fn take_aggregate_device(request: &mut Value) -> AggregateDeviceArgument {
    let Some(arguments) = request
        .get_mut("params")
        .and_then(|params| params.get_mut("arguments"))
    else {
        return AggregateDeviceArgument::Absent;
    };
    if arguments.is_null() {
        return AggregateDeviceArgument::Absent;
    }
    let Some(arguments) = arguments.as_object_mut() else {
        return AggregateDeviceArgument::Invalid;
    };
    match arguments.remove("device") {
        None => AggregateDeviceArgument::Absent,
        Some(Value::String(device)) if !device.is_empty() => AggregateDeviceArgument::Named(device),
        _ => AggregateDeviceArgument::Invalid,
    }
}

/// Decide the device for a `tools/call` that omitted `params.arguments.device`.
///
/// One device in scope is the default; none or several refuse with a sentence naming the
/// candidates (bounded), because the caller has to pick and the console will not guess.
fn default_aggregate_device(devices: &[DeviceRef]) -> Result<String, String> {
    match devices {
        [only] => Ok(only.id.clone()),
        [] => Err(
            "invalid params: tools/call omitted params.arguments.device, and no device is \
             registered in this token's scope; connect or register a device, or pass \
             params.arguments.device"
                .to_owned(),
        ),
        several => Err(format!(
            "invalid params: tools/call omitted params.arguments.device, and this token reaches \
             {} devices: {}; pass the device id or a unique device name",
            several.len(),
            crate::mcp::device_list_bounded(several),
        )),
    }
}

/// The device a `tools/call` acts on: the argument when given, else the only device in scope.
///
/// An explicit value is returned untouched, so its later resolution and refusals are exactly what
/// they were; only an omitted one can be filled in.
fn aggregate_call_device(
    taken: AggregateDeviceArgument,
    devices: &[DeviceRef],
) -> Result<String, String> {
    match taken {
        AggregateDeviceArgument::Named(device) => Ok(device),
        AggregateDeviceArgument::Absent => default_aggregate_device(devices),
        AggregateDeviceArgument::Invalid => {
            Err("invalid params: tools/call requires params.arguments.device".to_owned())
        }
    }
}

/// The token's allowed devices that are still registered, as `(id, name)`.
fn aggregate_devices(app: &AppState, allowed: &[String]) -> Vec<DeviceRef> {
    // Only owned rows may be named in an aggregate answer: the ownership filter runs before the
    // token's allow-list is applied, never the other way round.
    let devices =
        crate::mcp::aggregate_devices_for(&lock(&app.devices), &app.principal().workspace);
    allowed
        .iter()
        .filter_map(|id| devices.iter().find(|device| &device.id == id).cloned())
        .collect()
}

/// Every registered machine, as `(id, name)`: the fleet an aggregate argument is checked against.
///
/// The scope check uses this only to tell "not in this token's fleet" from "no such machine"; the
/// resolved id still has to come from the token's own list.
fn fleet_devices(app: &AppState) -> Vec<DeviceRef> {
    crate::mcp::aggregate_devices_for(&lock(&app.devices), &app.principal().workspace)
        .into_iter()
        .map(|device| DeviceRef {
            id: device.id,
            name: device.name,
        })
        .collect()
}

/// P4-3's one call into the router for a parsed `mcp://` argument.
///
/// Every fact is the door's existing state: the caller's verified workspace and its epoch, the
/// token's allow-list already narrowed to this workspace, the online holders from the directory,
/// and the workspace profile as the one `permits` answer. The §2.1 request is built here from the
/// parsed `ServiceRef`, never from caller-supplied JSON. No device is called, no row is written,
/// no grant is minted: the door maps the decision.
fn route_aggregate_device(
    app: &AppState,
    uri: &ServiceUri,
    devices: &[DeviceRef],
    credential_epoch: u64,
) -> crate::router::RouteDecision {
    use summrise_protocol::{ResolveRequest, ResolveRequestV1};

    let workspace = app.principal().workspace;
    let workspace_epoch = app.workspace().grant_epoch;
    let scope: Vec<String> = devices.iter().map(|device| device.id.clone()).collect();
    let devices: Vec<crate::router::ResolveDevice> = devices
        .iter()
        .map(|device| crate::router::ResolveDevice {
            id: device.id.clone(),
            name: device.name.clone(),
        })
        .collect();
    let holders = app.channels.route_service(&workspace, uri.authority());
    let request = ResolveRequest::V1(ResolveRequestV1::new(ServiceRef::new(
        uri.scheme(),
        uri.authority().clone(),
    )));
    let permits = |id: &str| app.workspace().permits_device(id);
    crate::router::route(crate::router::RouteInput {
        request: &request,
        scope: &crate::router::ResolveScope {
            workspace_epoch,
            credential_epoch,
            allowed: &scope,
            devices: &devices,
        },
        holders: &holders,
        permits: &permits,
        revoked: &|id: &str| app.revocations().is_revoked(id),
    })
}

/// The bounded candidates a router reply names, in the legacy list shape the refusal renders.
fn reply_holders(reply: &summrise_protocol::ResolveReply) -> Vec<DeviceRef> {
    reply
        .holders
        .iter()
        .map(|holder| DeviceRef {
            id: holder.id.clone(),
            name: holder.name.clone(),
        })
        .collect()
}

/// The one wrong-door refusal: `panel://` at the MCP router, before any lookup.
async fn refuse_wrong_door(
    app: &AppState,
    id: Value,
    requested: &str,
    uri: &ServiceUri,
    token_id: Option<&str>,
) -> Response {
    app.record_facts(AuditFacts {
        kind: "denied",
        device_id: Some(requested),
        status: StatusCode::BAD_REQUEST,
        detail: Some("wrong_door"),
        tool: None,
        token_id,
        caller: Some(Caller::Client),
        trace: None,
        txn: None,
        machine_seq: None,
    })
    .await;
    jsonrpc_error(
        StatusCode::BAD_REQUEST,
        id,
        -32602,
        "panel:// addresses the device panel; pass mcp:// or a device id/name",
        Some(with_service_ref(json!({ "device": requested }), Some(uri))),
    )
}

/// The one URI refusal: a `://` value that did not parse, or a router wire refusal. `uri` is
/// present only when the value parsed, so a `service` member is added only then.
async fn refuse_service_uri(
    app: &AppState,
    id: Value,
    requested: &str,
    uri: Option<&ServiceUri>,
    reason: &str,
    token_id: Option<&str>,
) -> Response {
    app.record_facts(AuditFacts {
        kind: "denied",
        device_id: Some(requested),
        status: StatusCode::BAD_REQUEST,
        detail: Some("service_uri"),
        tool: None,
        token_id,
        caller: Some(Caller::Client),
        trace: None,
        txn: None,
        machine_seq: None,
    })
    .await;
    jsonrpc_error(
        StatusCode::BAD_REQUEST,
        id,
        -32602,
        &format!("invalid service URI {requested}: {reason}"),
        Some(with_service_ref(json!({ "device": requested }), uri)),
    )
}

/// `POST /mcp/all`: one standard MCP transport for every device an aggregate token names.
///
/// The bearer is an aggregate token only. `initialize` names the token's devices, `tools/list` is
/// answered by the first allowed device that has a channel and its schemas gain the required
/// `device` property, and `tools/call` resolves that property, strips it, and forwards an ordinary
/// per-device grant. The device never sees the token.
async fn aggregate_mcp(State(app): State<AppState>, request: axum::extract::Request) -> Response {
    let (parts, body) = request.into_parts();
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip());
    let headers = parts.headers;

    if !crate::mcp::content_type_is_json(&headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Json(json!({ "error": "unsupported_media_type" })),
        )
            .into_response();
    }
    if !crate::mcp::accept_allows_json(&headers) {
        return (
            StatusCode::NOT_ACCEPTABLE,
            Json(json!({ "error": "not_acceptable" })),
        )
            .into_response();
    }

    let Some(bearer) = crate::mcp::bearer_from_headers(&headers, false) else {
        let problem = crate::mcp::bearer_problem(&headers);
        let error = bearer_unauthorized("/mcp/all", problem, "a fleet token (srm_…)");
        let detail = error.code;
        return app
            .refuse_attributed(&headers, "/mcp/all", peer, None, error, detail)
            .await
            .into_response();
    };
    let token = match bearer {
        crate::mcp::BearerKind::Token(token) => token,
        crate::mcp::BearerKind::Grant(_) | crate::mcp::BearerKind::Principal(_) => {
            return app
                .refuse_attributed(
                    &headers,
                    "/mcp/all",
                    peer,
                    None,
                    invalid_bearer(
                        "/mcp/all",
                        "a grant is not accepted here; /mcp/all takes a fleet token",
                    ),
                    "aggregate_requires_token",
                )
                .await
                .into_response()
        }
    };
    let record = match live_token(&app, &token) {
        Ok(record) => record,
        Err(refusal) => return refuse_token(&app, refusal, &headers, peer).await,
    };
    let Some(allowed) = record.device_ids.clone() else {
        return refuse_token(
            &app,
            TokenRefusal::WrongDoor(token_door(&record)),
            &headers,
            peer,
        )
        .await;
    };

    // The token is authenticated, so this buffer can only be filled by a caller who proved one.
    let bytes = match axum::body::to_bytes(body, MAX_STANDARD_MCP_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({ "error": "payload_too_large" })),
            )
                .into_response()
        }
    };
    let mut request: Value = match serde_json::from_slice(&bytes) {
        Ok(request) => request,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(crate::mcp::jsonrpc_error_body(
                    Value::Null,
                    -32700,
                    "parse error",
                )),
            )
                .into_response()
        }
    };
    let Some(object) = request.as_object() else {
        return invalid_protocol_request(Value::Null, "invalid request");
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid_protocol_request(Value::Null, "invalid request");
    }
    let id = object.get("id").cloned().unwrap_or(Value::Null);
    let Some(method) = object
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_owned)
    else {
        return invalid_protocol_request(id, "invalid request");
    };
    if object.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    match method.as_str() {
        "initialize" => {
            let devices = aggregate_devices(&app, &allowed);
            (
                StatusCode::OK,
                Json(crate::mcp::jsonrpc_result(
                    id,
                    crate::mcp::aggregate_initialize_result(&devices, &app.version),
                )),
            )
                .into_response()
        }
        "ping" => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_result(id, json!({}))),
        )
            .into_response(),
        "tools/list" => {
            let Some(device_id) = allowed
                .iter()
                .find(|id| app.channels.online_for(&record.owner, id))
                .cloned()
            else {
                // No machine in this token's fleet is present. A fleet list has no single age to
                // state, so it says the fleet's fact and leaves the retry open: any machine
                // connecting changes it.
                return ApiError::unavailable("devices not connected")
                    .saying(
                        "no machine in this token's fleet is connected; connect one of them, then \
                         try again",
                    )
                    .retrying(RETRY_AFTER_MS)
                    .into_response();
            };
            if let Err(error) = resolve_device(&app, &device_id) {
                return app
                    .deny_from(Some(Caller::Client), Some(device_id.as_str()), error)
                    .await
                    .into_response();
            }
            let granted = match mint_aggregate_scope_from(&app, &device_id, &record) {
                Ok(granted) => granted,
                Err(refusal) => return refuse_token(&app, refusal, &headers, peer).await,
            };
            let auth = RequestAuth::Token(&granted.scope);
            match proxy_reply(
                &app,
                &device_id,
                &auth,
                CallIdentity {
                    caller: Caller::Client,
                    token_id: Some(&granted.token_id),
                    poll: false,
                    auto_txn: false,
                },
                request,
                StatusCode::OK,
                Some(auth.tools()),
            )
            .await
            {
                Ok(Reply::Result(mut result)) => {
                    let devices = aggregate_devices(&app, &allowed);
                    crate::mcp::add_device_argument(&mut result, &devices);
                    // The aggregate surface is the one a harness registers as one server: give
                    // every dotted tool a stable alias beside its device name. The per-device
                    // route keeps its list exactly as the device sent it.
                    crate::mcp::add_tool_aliases(&mut result);
                    (StatusCode::OK, Json(result)).into_response()
                }
                Ok(Reply::Error(error)) => (StatusCode::OK, Json(error)).into_response(),
                Err(response) => *response,
            }
        }
        "tools/call" => {
            let taken = take_aggregate_device(&mut request);
            let devices = aggregate_devices(&app, &allowed);
            let requested = match aggregate_call_device(taken, &devices) {
                Ok(device) => device,
                Err(message) => {
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: None,
                        status: StatusCode::BAD_REQUEST,
                        detail: Some("missing_device"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    return jsonrpc_error(StatusCode::BAD_REQUEST, id, -32602, &message, None);
                }
            };
            // `://` is the reserved marker: a value carrying it is a URI attempt, refused as one
            // rather than looked up as a device. A bare value never enters this branch.
            let service_uri = match aggregate_service_uri(&requested) {
                Ok(uri) => uri,
                Err(error) => {
                    return refuse_service_uri(
                        &app,
                        id,
                        &requested,
                        None,
                        &error.to_string(),
                        Some(&record.id),
                    )
                    .await;
                }
            };
            if let Some(uri) = &service_uri {
                // The wrong door is refused before any lookup, so a panel URI is not an oracle
                // for the device set this token's MCP door never serves (ADR S7).
                if uri.scheme() != UriScheme::Mcp {
                    return refuse_wrong_door(&app, id, &requested, uri, Some(&record.id)).await;
                }
            }
            // P4-3: with the router enabled, a parsed `mcp://` argument is the §2.1 request and
            // the router decides it once. A bare value keeps the legacy inline path (D4), and the
            // flag off leaves this arm byte for byte as it was.
            let routed = match (&service_uri, crate::router::enabled()) {
                (Some(uri), true) => Some(route_aggregate_device(
                    &app,
                    uri,
                    &devices,
                    record.grant_epoch.unwrap_or(0),
                )),
                _ => None,
            };
            let fleet = fleet_devices(&app);
            // The router already asked the workspace profile for the one device it resolved; a
            // second pass in the forward path would be the double authorization P4 forbids.
            let mut policy_checked = false;
            let resolution = match routed {
                None => inline_aggregate_resolution(
                    &app,
                    &service_uri,
                    &devices,
                    &fleet,
                    &allowed,
                    &requested,
                ),
                Some(decision) => {
                    use crate::router::{ResolveRefusal, RouteDecision};
                    match decision {
                        // A bare name cannot reach here (only a URI is routed), but the
                        // dual-read answer stays the inline one if it ever does.
                        RouteDecision::Legacy => inline_aggregate_resolution(
                            &app,
                            &service_uri,
                            &devices,
                            &fleet,
                            &allowed,
                            &requested,
                        ),
                        RouteDecision::Resolved(reply) => {
                            policy_checked = true;
                            DeviceResolution::Resolved(
                                reply.device.expect("a resolved reply names its device"),
                            )
                        }
                        RouteDecision::Ambiguous(reply) => {
                            DeviceResolution::AmbiguousService(reply_holders(&reply))
                        }
                        RouteDecision::Unknown => DeviceResolution::Unknown,
                        RouteDecision::OutOfScope => {
                            // §3: the wire answer is the unknown-device one (a distinct answer
                            // would be a scope oracle); the operator's row names the scope.
                            app.record_facts(AuditFacts {
                                kind: "denied",
                                device_id: Some(requested.as_str()),
                                status: StatusCode::NOT_FOUND,
                                detail: Some("device_not_permitted"),
                                tool: None,
                                token_id: Some(&record.id),
                                caller: Some(Caller::Client),
                                trace: None,
                                txn: None,
                                machine_seq: None,
                            })
                            .await;
                            let (message, data) =
                                unknown_device_refusal(&requested, service_uri.as_ref());
                            return jsonrpc_error(
                                StatusCode::NOT_FOUND,
                                id,
                                -32602,
                                &message,
                                Some(data),
                            );
                        }
                        RouteDecision::PolicyDenied(reply) => {
                            let device_id = reply
                                .device
                                .expect("a policy-denied reply names its device");
                            app.record_facts(AuditFacts {
                                kind: "denied",
                                device_id: audit_device_id(&device_id).as_deref(),
                                status: StatusCode::FORBIDDEN,
                                detail: Some("workspace_policy_denied"),
                                tool: None,
                                token_id: Some(&record.id),
                                caller: Some(Caller::Client),
                                trace: None,
                                txn: None,
                                machine_seq: None,
                            })
                            .await;
                            let (message, data) = workspace_policy_refusal(&device_id);
                            return jsonrpc_error(
                                StatusCode::FORBIDDEN,
                                id,
                                -32001,
                                &message,
                                Some(data),
                            );
                        }
                        RouteDecision::Revoked(_) => DeviceResolution::Revoked,
                        RouteDecision::Refused(refusal) => match refusal {
                            // `live_token` already refuses a stale token; this keeps the same
                            // answer if a revocation lands between the two reads.
                            ResolveRefusal::StaleEpoch => {
                                return refuse_token(
                                    &app,
                                    TokenRefusal::Unauthenticated("stale_epoch"),
                                    &headers,
                                    peer,
                                )
                                .await
                            }
                            // Unreachable for a request built from a parsed URI; the mapping
                            // stays at the door's one site anyway.
                            ResolveRefusal::WrongDoor => match &service_uri {
                                Some(uri) => {
                                    return refuse_wrong_door(
                                        &app,
                                        id,
                                        &requested,
                                        uri,
                                        Some(&record.id),
                                    )
                                    .await
                                }
                                None => DeviceResolution::Unknown,
                            },
                            ResolveRefusal::Wire(error) => {
                                return refuse_service_uri(
                                    &app,
                                    id,
                                    &requested,
                                    service_uri.as_ref(),
                                    &error.to_string(),
                                    Some(&record.id),
                                )
                                .await
                            }
                        },
                    }
                }
            };
            match &resolution {
                DeviceResolution::Resolved(device_id) => {
                    if let Err(error) = ensure_registered(&app, device_id) {
                        return app
                            .deny_from(
                                Some(Caller::Client),
                                audit_device_id(device_id).as_deref(),
                                error,
                            )
                            .await
                            .into_response();
                    }
                    if let Err(error) = resolve_device(&app, device_id) {
                        return app
                            .deny_from(
                                Some(Caller::Client),
                                audit_device_id(device_id).as_deref(),
                                error,
                            )
                            .await
                            .into_response();
                    }
                    if !policy_checked {
                        // The workspace profile is the second authorization rule, after the
                        // token's own allow-list resolved this device: `open` admits a
                        // same-workspace member, `strict` needs an explicit workspace grant, and
                        // the token list narrows both.
                        let credential_allows = allowed.iter().any(|id| id == device_id);
                        // The profile is read under the workspace lock and copied out: no guard
                        // is held across the refusal's audit await below.
                        let workspace_allows = app.workspace().permits_device(device_id);
                        if !credential_allows || !workspace_allows {
                            app.record_facts(AuditFacts {
                                kind: "denied",
                                device_id: audit_device_id(device_id).as_deref(),
                                status: StatusCode::FORBIDDEN,
                                detail: Some("workspace_policy_denied"),
                                tool: None,
                                token_id: Some(&record.id),
                                caller: Some(Caller::Client),
                                trace: None,
                                txn: None,
                                machine_seq: None,
                            })
                            .await;
                            let (message, data) = workspace_policy_refusal(device_id);
                            return jsonrpc_error(
                                StatusCode::FORBIDDEN,
                                id,
                                -32001,
                                &message,
                                Some(data),
                            );
                        }
                    }
                    let granted = match mint_aggregate_scope_from(&app, device_id, &record) {
                        Ok(granted) => granted,
                        Err(refusal) => return refuse_token(&app, refusal, &headers, peer).await,
                    };
                    let auth = RequestAuth::Token(&granted.scope);
                    forward(
                        &app,
                        device_id,
                        &auth,
                        CallIdentity {
                            caller: Caller::Client,
                            token_id: Some(&granted.token_id),
                            poll: false,
                            auto_txn: false,
                        },
                        request,
                        StatusCode::OK,
                        None,
                    )
                    .await
                }
                DeviceResolution::Unknown => {
                    // A machine that does not exist is not a scope refusal: minting another token
                    // would not help. The distinct error and 404 say to check the id instead.
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: Some(requested.as_str()),
                        status: StatusCode::NOT_FOUND,
                        detail: Some("unknown_device"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    let (message, data) = unknown_device_refusal(&requested, service_uri.as_ref());
                    jsonrpc_error(StatusCode::NOT_FOUND, id, -32602, &message, Some(data))
                }
                DeviceResolution::Revoked => {
                    // The identity is revoked: the wire answer is the unknown-device one (a
                    // distinct answer would be an oracle), and the operator's one row says why.
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: Some(requested.as_str()),
                        status: StatusCode::NOT_FOUND,
                        detail: Some("revoked_peer"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    let (message, data) = unknown_device_refusal(&requested, service_uri.as_ref());
                    jsonrpc_error(StatusCode::NOT_FOUND, id, -32602, &message, Some(data))
                }
                DeviceResolution::OutOfScope
                | DeviceResolution::Ambiguous
                | DeviceResolution::AmbiguousService(_) => {
                    // The audit records the `device` value as sent: a name is a legal input, and an
                    // ambiguous one is exactly what an operator needs to see. The wire code stays
                    // the plan's one scope refusal, so it cannot probe for a device outside the
                    // token; the sentence still has to say which of the two happened.
                    app.record_facts(AuditFacts {
                        kind: "denied",
                        device_id: Some(requested.as_str()),
                        status: StatusCode::FORBIDDEN,
                        detail: Some("device_not_permitted"),
                        tool: None,
                        token_id: Some(&record.id),
                        caller: Some(Caller::Client),
                        trace: None,
                        txn: None,
                        machine_seq: None,
                    })
                    .await;
                    let (message, data) = device_resolution_refusal(&requested, &resolution);
                    jsonrpc_error(
                        StatusCode::FORBIDDEN,
                        id,
                        -32001,
                        &message,
                        Some(with_service_ref(data, service_uri.as_ref())),
                    )
                }
            }
        }
        _ => (
            StatusCode::OK,
            Json(crate::mcp::jsonrpc_error_body(
                id,
                -32601,
                "method not found",
            )),
        )
            .into_response(),
    }
}

/// The 400 every malformed JSON-RPC request gets.
fn invalid_protocol_request(id: Value, message: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(crate::mcp::jsonrpc_error_body(id, -32600, message)),
    )
        .into_response()
}

/// `DELETE /devices/:id`: revoke a machine. The operator's answer to a stolen or retired box.
async fn remove_device(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
) -> Result<StatusCode, ApiError> {
    let removed = {
        let mut devices = lock(&app.devices);
        devices
            .remove_for(&device_id, &app.principal().workspace)
            .map_err(|error| match error {
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
                _ => ApiError::bad_request("registry_unwritable"),
            })?
    };
    if !removed {
        return Err(ApiError::not_found("no_such_device"));
    }
    // The device's permanent tokens are scoped to it; a removed machine leaves no token that only a
    // hand-edit could clear. A failed write is logged rather than failing the removal: the tokens can
    // no longer reach a registered device either way.
    let revoked = lock(&app.tokens).revoke_for_device_for(&device_id, &app.principal().workspace);
    match revoked {
        Ok(revoked) => {
            for _ in revoked {
                app.record(
                    "token_revoke",
                    Some(&device_id),
                    StatusCode::NO_CONTENT,
                    Some("device_removed"),
                )
                .await;
            }
        }
        Err(_) => eprintln!(
            "summrise-console: the tokens of removed device {device_id} could not be revoked"
        ),
    }

    // A removal is a revocation event: the workspace's grant epoch moves, so every token and
    // signed grant minted before it is stale even inside its own expiry. The device is already
    // removed and its tokens revoked, so a bump that cannot be persisted is logged, not returned.
    let principal = app.principal();
    let _write = app.workspace_write.lock().await;
    let mut workspace = app.workspace();
    let workspace_id = workspace.id.to_string();
    match workspace
        .bump_grant_epoch(&principal, &app.data, (app.now)(), &app.audit)
        .await
    {
        Ok(epoch) => {
            *lock(&app.workspace) = workspace;
            // The one bump path: a live device learns the epoch now, and an unacknowledged fact
            // is retried instead of waiting for the device's next reconnect.
            broadcast_epoch(&app, &workspace_id, epoch);
        }
        Err(error) => eprintln!(
            "summrise-console: the grant epoch was not bumped after removing {device_id}: {error:?}"
        ),
    }

    // A removal also revokes the machine's mesh peer id, in the snapshot's own epoch. The device
    // id and the mesh peer id are one key only under the node identity check (P2-2), so without
    // `SUMMRISE_NODE=1` the console cannot know the peer key and appends nothing rather than
    // revoking the wrong id. A live device learns the snapshot now; a reconnect is owed it.
    let workspace_id = app.workspace_id();
    if node_mode_enabled() && is_canonical_peer_id(&device_id) {
        match app.revocations().revoke(
            &device_id,
            (app.now)(),
            &app.grant_key,
            &workspace_id.to_string(),
        ) {
            Ok(Some(epoch)) => {
                if let Some(frame) = app.revocations().frame() {
                    app.channels
                        .broadcast_revocation(&workspace_id, epoch, frame);
                }
            }
            Ok(None) => {}
            Err(error) => eprintln!(
                "summrise-console: the peer revocation was not recorded for {device_id}: {error}"
            ),
        }
    } else if !node_mode_enabled() {
        eprintln!(
            "summrise-console: not revoking {device_id}'s peer id: SUMMRISE_NODE is not 1, so the \
             device id and the mesh peer id are not known to be one key"
        );
    }

    // The registration is gone, so the device's next connect is refused; closing the live channel
    // makes the revocation immediate instead of waiting for a disconnect.
    app.channels.disconnect(&device_id);
    Ok(StatusCode::NO_CONTENT)
}

/// Whether this deployment runs the node identity check (`SUMMRISE_NODE=1`), the rule that makes
/// the console's device id and the mesh peer id one key (P2-2).
fn node_mode_enabled() -> bool {
    std::env::var_os("SUMMRISE_NODE").is_some_and(|value| value == "1")
}

/// Whether a value is a canonical mesh peer id: 64 lowercase hex characters.
fn is_canonical_peer_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// `POST /devices/:id/name`: the operator's label for a machine, or `null` to clear it.
#[derive(Deserialize)]
struct RenameDevice {
    name: Option<String>,
}

/// `GET /fleet/:id/connections`: this device's saved terminal presets.
async fn list_connections(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
) -> Result<Json<Vec<connections::Connection>>, ApiError> {
    app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED)?;
    Ok(Json(lock(&app.connections).list(&device_id)))
}

/// `POST /fleet/:id/connections`: save one preset.
async fn save_connection(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
    Json(draft): Json<connections::Draft>,
) -> Result<(StatusCode, Json<connections::Connection>), ApiError> {
    app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED)?;
    let saved = lock(&app.connections)
        .add(&device_id, draft)
        .map_err(ApiError::bad_request)?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// `DELETE /fleet/:id/connections/:connection`: forget one preset.
async fn remove_connection(
    State(app): State<AppState>,
    Path((device_id, connection_id)): Path<(String, String)>,
    _: OperatorSession,
) -> Result<StatusCode, ApiError> {
    app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED)?;
    let removed = lock(&app.connections)
        .remove(&device_id, &connection_id)
        .map_err(ApiError::bad_request)?;
    if removed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(ApiError::not_found("no_such_connection"))
    }
}

async fn rename_device(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    session: OperatorSession,
    Json(body): Json<RenameDevice>,
) -> Result<Json<DeviceView>, ApiError> {
    let name = match body.name {
        Some(name) => {
            let trimmed = name.trim();
            if trimmed.is_empty() {
                None
            } else if trimmed.len() > 64 || trimmed.chars().any(|c| c.is_control()) {
                return Err(ApiError::bad_request("invalid_name"));
            } else {
                Some(trimmed.to_owned())
            }
        }
        None => None,
    };

    let renamed = {
        let mut devices = lock(&app.devices);
        devices
            .rename_for(&device_id, name, &app.principal().workspace)
            .map_err(|error| match error {
                RegisterError::WorkspaceDenied(code) => ApiError::forbidden(code),
                _ => ApiError::bad_request("registry_unwritable"),
            })?
    };
    let Some(device) = renamed else {
        return Err(ApiError::not_found("no_such_device"));
    };

    // Not a device action: the label lives in this console's registry, so it is not written to the
    // device audit. `session` is what proves the caller is the operator.
    let _ = session;

    // The rename answers with the row the page replaces, so it carries the same day the list
    // serves: the local calendar day, the same rule, and a machine with no line today still gets no
    // `today`.
    let window = app.audit.fleet_window().await;
    let last_outages = last_outages_with_claims(&window.boundaries.last_outages, &app);
    let day = app.audit.day((app.now)()).await;
    // The same one presence read the fleet list serves: this row is the list's row, not a second
    // derivation of the channel map.
    let presence = app
        .channels
        .presence_view(&app.principal().workspace)
        .with_last_lefts(&window.boundaries.last_lefts);
    let row = presence.row(&device.id);
    let epoch = app.channels.applied_epoch(&device.id);
    let epoch_confirmed_at_ms = row.and_then(|row| row.epoch_confirmed_at_ms);
    // A fact is owed until the device reports applying the epoch or a newer one: the ledger
    // clears it on `pending.epoch <= reported`, so a reported epoch above the workspace's owes
    // nothing either.
    let control_pending = app.channels.supports_control(&device.id)
        && epoch.is_none_or(|applied| applied < app.workspace().grant_epoch);
    Ok(Json(DeviceView {
        online: row.is_some_and(|row| row.online),
        services: row
            .map(|row| {
                row.services
                    .iter()
                    .map(|name| name.as_str().to_owned())
                    .collect()
            })
            .unwrap_or_default(),
        version: app.channels.version(&device.id),
        host: app.channels.host(&device.id),
        update: app.channels.update(&device.id),
        name: device.name.or_else(|| app.channels.name(&device.id)),
        last_attempt: app.channels.retry(&device.id).map(|note| RetryView {
            attempts: note.attempts,
            reason: note.reason,
        }),
        today: day_view(day.devices.get(&device.id), day.since_ms, day.bounded),
        last_outage: outage_view(last_outages.get(&device.id).copied()),
        last_left_ms: row
            .and_then(|row| row.last_left_ms)
            .or_else(|| window.boundaries.last_lefts.get(&device.id).copied()),
        channel_activity: channel_activity_view(
            window.boundaries.activity.get(&device.id).copied(),
            window.read,
        ),
        last_frame_ms: row.and_then(|row| row.last_frame_ms),
        epoch,
        epoch_confirmed_at_ms,
        control_pending,
        id: device.id,
        public_key: device.public_key,
        registered_at_ms: device.registered_at_ms,
        last_seen_ms: device.last_seen_ms,
    }))
}

/// `GET /devices`: the registry, for the operator.
/// `GET /tools`: the registry, as the grant form reads it.
async fn tool_catalogue(_: OperatorSession) -> Json<Vec<ToolView>> {
    let tools = summrise_core::registry::CAPABILITIES
        .iter()
        .flat_map(|capability| capability.tools)
        .map(|tool| ToolView {
            name: tool.name,
            destructive: tool.destructive,
            description: tool.description,
        })
        .collect();
    Json(tools)
}

/// One tool as `/tools` serves it.
#[derive(serde::Serialize)]
struct ToolView {
    name: &'static str,
    destructive: bool,
    description: &'static str,
}

/// `GET /fleet/:id/tools`: the selected device's live `tools/list`, classified by the console.
///
/// The device is the authority on what it advertises. The console adds only the two facts a page
/// cannot derive: where the tool comes from (`builtin`, or the plugin namespace) and, for a
/// built-in, the capability group the registry declares it under. A read never falls back to the
/// static registry: an offline device is an offline state, not a shorter list. The refusal's
/// sentence is the MCP door's own [`LinkState`] sentence, so one silence reads one way everywhere.
async fn live_tool_catalogue(
    State(app): State<AppState>,
    Path(device_id): Path<String>,
    _: OperatorSession,
) -> Response {
    if let Err(error) = app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED) {
        return error.into_response();
    }
    match read_live_tools(&app, &device_id).await {
        Ok(tools) => match catalogue_from_tools(&tools) {
            Ok(tools) => (StatusCode::OK, Json(json!({ "tools": tools }))).into_response(),
            Err(()) => LiveToolsError::Malformed
                .refusal(&app, &device_id)
                .into_response(),
        },
        Err(error) => error.refusal(&app, &device_id).into_response(),
    }
}

/// One tool as `GET /fleet/:id/tools` serves it: the device's advertisement, plus the console's
/// source/capability classification. Field names are the fixed wire contract the page reads.
#[derive(Debug, PartialEq, serde::Serialize)]
struct LiveToolView {
    name: String,
    description: String,
    #[serde(rename = "inputSchema")]
    input_schema: Value,
    source: String,
    capability: String,
    destructive: bool,
}

/// Why a live `tools/list` read produced no list.
#[derive(Debug, PartialEq, Eq)]
enum LiveToolsError {
    /// No channel, a queue at its cap, or a channel that closed: nothing was read.
    Unavailable,
    /// The device took the frame and did not answer inside the console's bound.
    Timeout,
    /// The device answered with something that is not a tool list.
    Malformed,
}

impl LiveToolsError {
    /// The catalogue route's answer: 503 offline, 504 timeout, 500 malformed, each with a sentence.
    ///
    /// The offline sentence comes from the same [`LinkState`] the MCP door uses, so the operator's
    /// read and an AI client's refused call never describe one silence two ways.
    fn refusal(self, app: &AppState, device_id: &str) -> ApiError {
        match self {
            LiveToolsError::Unavailable => {
                let now = (app.now)();
                LinkRefusal::from_state(app.link_state(device_id, now), now).into_api_error()
            }
            LiveToolsError::Timeout => ApiError::gateway_timeout("device timeout")
                .saying("the device did not answer; it may still be working, so try again"),
            LiveToolsError::Malformed => ApiError::internal_code("malformed_tools").saying(
                "the device sent a tool list this console cannot read; update the device, then try again",
            ),
        }
    }
}

/// Send `tools/list` over the device's channel with the operator's own scope and return the raw
/// tool objects. The same helper answers the token form's plugin-tool check, so both read the one
/// list the device actually advertises.
async fn read_live_tools(app: &AppState, device_id: &str) -> Result<Vec<Value>, LiveToolsError> {
    // A registered but disconnected device is offline now; asking the channel would wait out the
    // reconnect bound before saying the same thing.
    if !app
        .channels
        .online_for(&app.principal().workspace, device_id)
    {
        return Err(LiveToolsError::Unavailable);
    }

    let scope = operator_scope(device_id);
    let request = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    // `tools/list` is not a call: no capability runs, and no journal pair is written for it. The
    // frame still carries a trace, so every frame this console sends has one shape.
    let trace = app.channels.mint_trace();
    let answer = tokio::time::timeout(
        app.mcp_timeout,
        app.channels
            .request(device_id, request, &RequestAuth::Token(&scope), &trace),
    )
    .await;

    let reply = match answer {
        Err(_) => return Err(LiveToolsError::Timeout),
        Ok(Err(RequestError::Offline | RequestError::Busy | RequestError::Disconnected)) => {
            return Err(LiveToolsError::Unavailable)
        }
        Ok(Err(RequestError::SendTimeout | RequestError::ReplyTimeout)) => {
            return Err(LiveToolsError::Timeout)
        }
        Ok(Ok(reply)) => reply,
    };

    let Reply::Result(response) = reply else {
        // A JSON-RPC error envelope for `tools/list` is not a list. It is the device's answer, so
        // it is malformed upstream rather than a transport failure.
        return Err(LiveToolsError::Malformed);
    };
    response
        .get("result")
        .and_then(|result| result.get("tools"))
        .and_then(Value::as_array)
        .cloned()
        .ok_or(LiveToolsError::Malformed)
}

/// Map the device's advertised tools onto the catalogue contract, or `Err(())` when one entry is
/// not a tool object with a non-empty name.
fn catalogue_from_tools(tools: &[Value]) -> Result<Vec<LiveToolView>, ()> {
    tools
        .iter()
        .map(|tool| live_tool_view(tool).ok_or(()))
        .collect()
}

/// One advertised tool, classified. `None` when the entry cannot be a tool.
fn live_tool_view(tool: &Value) -> Option<LiveToolView> {
    let name = tool.get("name")?.as_str()?;
    if name.is_empty() {
        return None;
    }
    let description = tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    // MCP requires `inputSchema`; a device that omits it still advertises a callable object, so
    // the contract's field gets the empty object schema rather than disappearing.
    let input_schema = tool
        .get("inputSchema")
        .cloned()
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    let (source, capability, destructive) = match summrise_core::registry::tool(name) {
        Some(definition) => (
            "builtin".to_owned(),
            registry_capability(name).unwrap_or_default().to_owned(),
            definition.destructive,
        ),
        None => {
            // A plugin tool is `<namespace>.<X>` (spec §8.2). The first segment is the capability
            // the page groups it under and the source the row carries.
            let namespace = name.split('.').next().unwrap_or(name);
            (
                format!("plugin:{namespace}"),
                namespace.to_owned(),
                plugin_tool_destructive(tool),
            )
        }
    };
    Some(LiveToolView {
        name: name.to_owned(),
        description,
        input_schema,
        source,
        capability,
        destructive,
    })
}

/// The capability whose registry entry declares `name`.
fn registry_capability(name: &str) -> Option<&'static str> {
    summrise_core::registry::CAPABILITIES
        .iter()
        .find(|capability| capability.tools.iter().any(|tool| tool.name == name))
        .map(|capability| capability.name)
}

/// A plugin tool's destructive flag: the plugin's `destructiveHint`, and MCP's destructive default
/// when the plugin says nothing. A self-reported `readOnlyHint` never downgrades it — a plugin that
/// claims both hints is asking for the destructive path, not avoiding it. This is the device's rule,
/// restated here because the console classifies the row the device advertises.
fn plugin_tool_destructive(tool: &Value) -> bool {
    tool.get("annotations")
        .and_then(|annotations| annotations.get("destructiveHint"))
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

/// How long one broker gets to answer the console's `/health` probe on `GET /mesh`.
///
/// The view is an operator read, not a call path: a slow broker is reported unreachable rather
/// than holding the answer for a rendezvous timeout.
const MESH_HEALTH_TIMEOUT: Duration = Duration::from_millis(1500);

/// How long one broker gets to answer a readiness lookup.
const MESH_READINESS_TIMEOUT: Duration = Duration::from_secs(3);

/// The broker endpoints this console would ask, in configured order.
///
/// The stored value is one origin today; it is read through the set grammar the mesh already
/// defines, so the view and its fan-out do not change when the configuration carries a list.
///
/// An unparseable stored value is a configuration error, not an empty set: the parse error is
/// propagated untouched so both mesh routes can name it instead of silently reporting no endpoints.
fn mesh_endpoints(
    broker: &str,
    trust: &summrise_mesh::BrokerTrust,
) -> Result<Vec<summrise_mesh::BrokerEndpoint>, summrise_mesh::RendezvousError> {
    summrise_mesh::parse_broker_list_trusted(broker, trust)
}

/// One endpoint as the view spells it: the origin without a trailing slash, exactly as the
/// configuration stores a single broker.
fn endpoint_url(endpoint: &summrise_mesh::BrokerEndpoint) -> String {
    endpoint.origin.to_string().trim_end_matches('/').to_owned()
}

/// Join indexed probe tasks back into configured order, one slot per url.
///
/// A lost task (panicked or aborted) leaves its slot empty and is filled by `missing` at its
/// own index: the result always has `urls.len()` members, in order, so a lost probe is named
/// in place rather than silently shortening the list.
async fn join_in_order<V: 'static>(
    urls: &[String],
    mut probes: tokio::task::JoinSet<(usize, V)>,
    missing: impl Fn(&str) -> V,
) -> Vec<V> {
    let mut slots: Vec<Option<V>> = urls.iter().map(|_| None).collect();
    while let Some(joined) = probes.join_next().await {
        if let Ok((index, value)) = joined {
            slots[index] = Some(value);
        }
    }
    slots
        .into_iter()
        .zip(urls)
        .map(|(slot, url)| slot.unwrap_or_else(|| missing(url)))
        .collect()
}

/// One health probe per endpoint, concurrently, answered in configured order.
///
/// Each member is exactly `{url, reachable}`: an address and a boolean, never a peer id or a
/// count from the broker's table.
async fn broker_health_view(
    endpoints: &[summrise_mesh::BrokerEndpoint],
    trust: &summrise_mesh::BrokerTrust,
) -> Vec<serde_json::Value> {
    let urls: Vec<String> = endpoints.iter().map(endpoint_url).collect();
    let mut probes = tokio::task::JoinSet::new();
    for (index, url) in urls.iter().enumerate() {
        let url = url.clone();
        let trust = trust.clone();
        probes.spawn(async move {
            let reachable = summrise_mesh::broker_health(&url, MESH_HEALTH_TIMEOUT, &trust)
                .await
                .is_ok();
            (index, json!({ "url": url, "reachable": reachable }))
        });
    }
    join_in_order(
        &urls,
        probes,
        |url| json!({ "url": url, "reachable": false }),
    )
    .await
}

/// `GET /mesh`: whether this console has a mesh view at all, and which endpoints it would ask.
///
/// It answers 200 in both cases: "the operator did not configure it" is a fact about this console, not
/// a failure of the request. `broker` is the legacy primary origin; `brokers` is one
/// `{url, reachable}` per configured endpoint, in order, and carries nothing else.
/// A stored value that does not parse is refused whole (502 `invalid_broker_configuration`):
/// the trust half of the view still answers truthfully, but no endpoint is probed from a list
/// the parser rejected.
async fn mesh_status(State(app): State<AppState>, _: OperatorSession) -> Response {
    let Some((broker, trust)) = app.effective_mesh() else {
        return Json(json!({
            "configured": false,
            "broker": null,
            "brokers": [],
            "pinned": false,
            "pins": [],
        }))
        .into_response();
    };
    let pins: Vec<String> = trust
        .pins()
        .iter()
        .map(|pin| crate::hex::encode(pin))
        .collect();
    let endpoints = match mesh_endpoints(&broker, &trust) {
        Ok(endpoints) => endpoints,
        Err(error) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "configured": true,
                    "broker": null,
                    "brokers": [],
                    "pinned": !pins.is_empty(),
                    "pins": pins,
                    "error": "invalid_broker_configuration",
                    "detail": error.to_string(),
                })),
            )
                .into_response();
        }
    };
    let brokers = broker_health_view(&endpoints, &trust).await;
    Json(json!({
        "configured": true,
        "broker": endpoints.first().map(endpoint_url).unwrap_or(broker),
        "brokers": brokers,
        "pinned": !pins.is_empty(),
        "pins": pins,
    }))
    .into_response()
}

/// One broker's answer to the readiness lookup.
enum Readiness {
    /// The broker answered with this peer's candidates (possibly an empty list).
    Registered(Vec<summrise_mesh::Candidate>),
    /// The broker answered that it holds no fresh registration for the peer.
    Unknown,
    /// The broker did not answer; `kind` is the member name and `detail` the sentence.
    Failed { kind: &'static str, detail: String },
}

/// Ask every endpoint whether `device_id` is registered, concurrently.
///
/// The answers come back as `(url, readiness)` in configured order.
async fn readiness_answers(
    endpoints: &[summrise_mesh::BrokerEndpoint],
    trust: &summrise_mesh::BrokerTrust,
    device_id: &str,
    now_ms: u64,
) -> Vec<(String, Readiness)> {
    let urls: Vec<String> = endpoints.iter().map(endpoint_url).collect();
    let mut probes = tokio::task::JoinSet::new();
    for (index, endpoint) in endpoints.iter().enumerate() {
        let url = endpoint_url(endpoint);
        let trust = trust.clone();
        let device_id = device_id.to_owned();
        probes.spawn(async move {
            let answer = summrise_mesh::lookup_candidates(
                &url,
                &device_id,
                now_ms,
                MESH_READINESS_TIMEOUT,
                &trust,
            )
            .await;
            let readiness = match answer {
                Ok(candidates) => Readiness::Registered(candidates),
                Err(summrise_mesh::RendezvousError::UnknownPeer(_)) => Readiness::Unknown,
                Err(summrise_mesh::RendezvousError::Timeout) => Readiness::Failed {
                    kind: "broker_timeout",
                    detail: "the mesh broker did not answer in time".to_owned(),
                },
                Err(error) => Readiness::Failed {
                    kind: "broker_unreachable",
                    detail: error.to_string(),
                },
            };
            (index, (url, readiness))
        });
    }
    join_in_order(&urls, probes, |url| {
        (
            url.to_owned(),
            Readiness::Failed {
                kind: "broker_unreachable",
                detail: "the mesh broker probe did not complete".to_owned(),
            },
        )
    })
    .await
}

/// The readiness route's answer: one member per endpoint, and yes if any broker knows the peer.
///
/// `reachable` is candidate liveness, never presence: a registration says a dial could reach the
/// peer, not that the machine is present. A broker that answered "no such peer" is not an error;
/// only a broker that did not answer names `broker_unreachable`/`broker_timeout`.
fn readiness_body(answers: &[(String, Readiness)]) -> (StatusCode, serde_json::Value) {
    let mut brokers = Vec::with_capacity(answers.len());
    let mut seen = std::collections::HashSet::new();
    let mut candidates = 0usize;
    let mut reachable = false;
    let mut answered = false;
    let mut all_timeout = true;
    let mut first_failure: Option<String> = None;
    // Invariant: `answers` is never empty here. The parser guarantees `Ok` yields at least one
    // endpoint (an unparseable stored value is refused by the handler before any fan-out), and
    // `join_in_order` guarantees one answer per endpoint, including for a lost probe task.
    for (url, readiness) in answers {
        match readiness {
            Readiness::Registered(list) => {
                reachable = true;
                answered = true;
                all_timeout = false;
                for candidate in list {
                    if seen.insert((candidate.kind.as_str(), candidate.addr.clone())) {
                        candidates += 1;
                    }
                }
                brokers.push(json!({ "url": url, "reachable": true }));
            }
            Readiness::Unknown => {
                answered = true;
                all_timeout = false;
                brokers.push(json!({ "url": url, "reachable": false }));
            }
            Readiness::Failed { kind, detail } => {
                if *kind != "broker_timeout" {
                    all_timeout = false;
                }
                if first_failure.is_none() && *kind == "broker_unreachable" {
                    first_failure = Some(detail.clone());
                }
                brokers.push(json!({ "url": url, "reachable": false, "error": kind }));
            }
        }
    }
    if reachable {
        return (
            StatusCode::OK,
            json!({
                "configured": true,
                "reachable": true,
                "candidates": candidates.min(summrise_mesh::MAX_CANDIDATES),
                "brokers": brokers,
            }),
        );
    }
    if answered {
        return (
            StatusCode::OK,
            json!({
                "configured": true,
                "reachable": false,
                "candidates": 0,
                "brokers": brokers,
            }),
        );
    }
    if all_timeout {
        (
            StatusCode::GATEWAY_TIMEOUT,
            json!({ "configured": true, "error": "broker_timeout", "brokers": brokers }),
        )
    } else {
        (
            StatusCode::BAD_GATEWAY,
            json!({
                "configured": true,
                "error": "broker_unreachable",
                "detail": first_failure.unwrap_or_default(),
                "brokers": brokers,
            }),
        )
    }
}

/// `GET /fleet/:id/mesh`: ask every broker whether this device is registered **right now**.
///
/// This contacts the brokers, never the device: no operator frame and no tool call moves on this route.
/// A device no broker knows is `reachable: false` (200); brokers that do not answer in time or at all
/// are named per endpoint (`broker_timeout`/`broker_unreachable`) and decide the status only when none
/// answered.
async fn device_mesh_readiness(
    State(app): State<AppState>,
    _: OperatorSession,
    Path(device_id): Path<String>,
) -> Response {
    let Some((broker, trust)) = app.effective_mesh() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "configured": false, "error": "no_mesh_broker" })),
        )
            .into_response();
    };
    // The registry is the authority on whether this id exists: a broker answer for an id the console
    // never registered is not this console's business to report.
    if let Err(error) = app.device_for(&app.principal(), &device_id, WS_DEVICE_DENIED) {
        return error.into_response();
    }
    let endpoints = match mesh_endpoints(&broker, &trust) {
        Ok(endpoints) => endpoints,
        Err(error) => {
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "configured": true,
                    "error": "invalid_broker_configuration",
                    "detail": error.to_string(),
                    "brokers": [],
                })),
            )
                .into_response();
        }
    };
    let answers = readiness_answers(&endpoints, &trust, &device_id, (app.now)()).await;
    let (status, body) = readiness_body(&answers);
    (status, Json(body)).into_response()
}

/// One pass over the audit's newest lines, shared by every row: the file is read once per fleet
/// call, and the boundary maps and day counts are built after the read returns, so the writer is not
/// held while the answer is serialised.
async fn device_views(app: &AppState) -> Vec<DeviceView> {
    let window = app.audit.fleet_window().await;
    let last_outages = last_outages_with_claims(&window.boundaries.last_outages, app);
    // `today` is the day read, not the window read: the newest 2,000 lines are still the absence
    // read and the timeline's window, but a count that shrinks while the day runs is not a day.
    let day = app.audit.day((app.now)()).await;
    let workspace = app.principal().workspace;
    let workspace_epoch = app.workspace().grant_epoch;
    // One presence read for the whole answer: a row's online state, services and moments come
    // from the authority's view, never from a second walk of the live channel map.
    let presence = app
        .channels
        .presence_view(&workspace)
        .with_last_lefts(&window.boundaries.last_lefts);
    if presence.truncated {
        eprintln!(
            "summrise-console: presence view truncated at {MAX_PRESENCE_ROWS} rows; the fleet answer is incomplete"
        );
    }
    lock(&app.devices)
        .list_for(&workspace)
        .into_iter()
        .map(|device| {
            // One row read per device: every presence-derived member below is that row's, never a
            // second walk of the authority.
            let row = presence.row(&device.id);
            // The applied epoch is the delivery ledger's, not the presence row's: the row's copy
            // is rebuilt on reconnect while the ledger remembers the last ack.
            let epoch = app.channels.applied_epoch(&device.id);
            let epoch_confirmed_at_ms = row.and_then(|row| row.epoch_confirmed_at_ms);
            // The ledger owes a capable device the workspace's epoch until it reports applying
            // it (or a newer one); a device that never advertised control state is never sent one.
            let control_pending = app.channels.supports_control(&device.id)
                && epoch.is_none_or(|applied| applied < workspace_epoch);
            DeviceView {
                online: row.is_some_and(|row| row.online),
                services: row
                    .map(|row| {
                        row.services
                            .iter()
                            .map(|name| name.as_str().to_owned())
                            .collect()
                    })
                    .unwrap_or_default(),
                // The live channel wins; the registry's last announced version is the offline answer.
                version: app
                    .channels
                    .version(&device.id)
                    .or_else(|| device.last_version.clone()),
                host: app.channels.host(&device.id),
                update: app.channels.update(&device.id),
                last_attempt: app.channels.retry(&device.id).map(|note| RetryView {
                    attempts: note.attempts,
                    reason: note.reason,
                }),
                today: day_view(day.devices.get(&device.id), day.since_ms, day.bounded),
                last_outage: outage_view(last_outages.get(&device.id).copied()),
                // The view owns a known device's silence start; for one it does not know (a registry
                // restarted since the channel last left) the audit's durable pair is the only evidence.
                last_left_ms: row
                    .and_then(|row| row.last_left_ms)
                    .or_else(|| window.boundaries.last_lefts.get(&device.id).copied()),
                channel_activity: channel_activity_view(
                    window.boundaries.activity.get(&device.id).copied(),
                    window.read,
                ),
                last_frame_ms: row.and_then(|row| row.last_frame_ms),
                // The applied epoch is the ledger's; the confirmation moment is the presence
                // row's, and stays absent until something records one.
                epoch,
                epoch_confirmed_at_ms,
                control_pending,
                // A name given at registration wins; the machine's own name is a fallback for the
                // devices that never gave one, which is all of them so far.
                name: device.name.or_else(|| app.channels.name(&device.id)),
                id: device.id,
                public_key: device.public_key,
                registered_at_ms: device.registered_at_ms,
                last_seen_ms: device.last_seen_ms,
            }
        })
        .collect()
}

async fn list_devices(State(app): State<AppState>, _: OperatorSession) -> Json<Vec<DeviceView>> {
    Json(device_views(&app).await)
}

/// A registered device as the operator's list sees it: the registry's facts plus the channel's.
#[derive(serde::Serialize)]
struct RetryView {
    attempts: u8,
    reason: String,
}

/// One machine's day as `/fleet` serves it: the AI's calls in the local calendar day, how many of
/// them failed, and where the day's coverage starts when the file cannot prove all of it.
#[derive(serde::Serialize)]
struct DayView {
    client_calls: u64,
    failed: u64,
    /// The local time the read's coverage starts at, when a rotation (or the scan bound) means the
    /// file does not hold the whole day. Omitted for a whole day.
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    /// The scan hit its line bound before midnight: the numbers are the newest lines only.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    /// The line bound, when it was hit. The page states how many lines the count covers.
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
}

/// The day of one machine, or `None` when today's read names it nowhere.
fn day_view(
    day: Option<&crate::audit::DayBuckets>,
    since_ms: Option<u64>,
    bounded: bool,
) -> Option<DayView> {
    day.map(|day| DayView {
        client_calls: day.client_calls,
        failed: day.failed,
        since_ms,
        bounded,
        scan_limit: bounded.then_some(crate::audit::DAY_SCAN_LIMIT),
    })
}

/// `GET /audit/day`: the local calendar day's counts, by the page's four buckets.
#[derive(serde::Deserialize)]
struct AuditDayQuery {
    /// One machine's day; absent is the fleet's, including lines that name no device.
    device: Option<String>,
}

/// One day as the route serves it: the same numbers the hub's sentence and Activity's header read,
/// so two surfaces of one day cannot count two different sets of lines.
#[derive(serde::Serialize)]
struct DaySummary {
    client_calls: u64,
    failed: u64,
    console: u64,
    console_failed: u64,
    poll: u64,
    poll_failed: u64,
    unattributed: u64,
    unattributed_failed: u64,
    /// **THE MIDNIGHT THIS ANSWER CUT AT (the forty-fourth list).** The page's timeline grouped its
    /// rows into days at the BROWSER's midnight while this read cut at the CONSOLE HOST's; they
    /// agree only when both are the same zone. Publishing the moment lets the timeline label the
    /// interval the count is of, on any browser.
    day_start_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
    /// How many lines the backwards scan examined. The day is bounded by lines, and this is the
    /// cost the bound paid: a live day is the number of lines after midnight, not the whole file.
    lines_read: usize,
}

/// `GET /audit/day?device=`: the local calendar day, counted from the file rather than from the
/// newest window.
///
/// A line at local midnight or later is today; the scan stops at the first older line. A file that
/// starts after midnight (one rotation keeps the older generation) is partial, and the answer says
/// `since_ms` instead of presenting it as the whole day. A scan that hits its line bound says so.
async fn audit_day(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<AuditDayQuery>,
) -> Json<DaySummary> {
    let read = app.audit.day((app.now)()).await;
    let day = match query.device.as_deref() {
        Some(device) => read.devices.get(device).copied().unwrap_or_default(),
        None => read.all,
    };
    Json(DaySummary {
        client_calls: day.client_calls,
        failed: day.failed,
        console: day.console,
        console_failed: day.console_failed,
        poll: day.poll,
        poll_failed: day.poll_failed,
        unattributed: day.unattributed,
        unattributed_failed: day.unattributed_failed,
        day_start_ms: read.day_start_ms,
        since_ms: read.since_ms,
        bounded: read.bounded,
        scan_limit: read.bounded.then_some(crate::audit::DAY_SCAN_LIMIT),
        lines_read: read.lines_read,
    })
}

#[derive(serde::Serialize)]
struct DeviceView {
    id: String,
    public_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    registered_at_ms: u64,
    last_seen_ms: u64,
    /// The AI's calls this machine made in the local calendar day, and how many of them failed:
    /// the fleet's comparison line. Omitted when the day holds no line naming the machine, so a
    /// page draws nothing rather than a zero the read cannot prove. A partial day says `since_ms`.
    #[serde(skip_serializing_if = "Option::is_none")]
    today: Option<DayView>,
    /// When the console last saw any frame from this device, in Unix milliseconds. `online` is this
    /// moment inside the presence window; a channel that exists but has been silent past it is
    /// offline. Omitted when the console has seen no frame since it started: a device it never heard
    /// has no moment to serve, and a zero or a socket's open time would be an invented one.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_frame_ms: Option<u64>,
    /// When the current silence started: the newest `device.left` that no `device.joined` closed.
    ///
    /// The measured DESKTOP-14RJCR8 case: a console restarted mid-outage has no `last_frame_ms`, and
    /// the registry's `last_seen_ms` is the previous channel's open (08:06:04), older than the close
    /// the dead process wrote (08:18:06). This is the newest evidence the console has, so an offline
    /// row can be aged from it. Omitted when the newest boundary for this device is a join (the
    /// silence ended) or when the window holds no boundary at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_left_ms: Option<u64>,
    /// Whether a frame arrived on a live channel inside the presence window.
    online: bool,
    /// The service names this device's live channel registered, sorted. Omitted when it registered
    /// none — an older device sends no registration — or when its channel is not online.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    services: Vec<String>,
    /// The version the device announced on its channel, when it announced one.
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    /// How the attempt before the last one ended, when the device has said since.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_attempt: Option<RetryView>,
    /// The last time this device's channel went away and came back, when the audit proves both ends.
    /// `online` answers "is it up now"; this answers "was it away, and for how long" — the question
    /// an operator asks when they come back to a fleet where nothing looks wrong any more. It is
    /// derived from the audit, so a console restarted mid-outage still has the pair.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_outage: Option<OutageView>,
    /// The joins and leaves the audit's newest window holds for this machine, with the lines it
    /// read and the span those lines cover. `last_attempt` is the device's own retry note, and only
    /// this console process has it — a console restarted since the device last connected has
    /// forgotten it. The audit file has not, so this is the durable half of the same link-health
    /// story, read from the window the absence pair above comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    channel_activity: Option<ChannelActivityView>,
    /// The machine facts the device last sent over its channel: the operator reads what the device is,
    /// including which sessions are disconnected, without minting a grant to ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<serde_json::Value>,
    /// The epoch the device reported applying, once it reports one. Omitted when it never said: a
    /// device that sent nothing has no epoch, and zero would be an invented one.
    #[serde(skip_serializing_if = "Option::is_none")]
    epoch: Option<u64>,
    /// When that epoch was confirmed, when the console knows it. Omitted for the same reason.
    #[serde(skip_serializing_if = "Option::is_none")]
    epoch_confirmed_at_ms: Option<u64>,
    /// Whether the console still owes this device an epoch fact: it advertised control state and
    /// has not reported applying the workspace's current epoch. `/health` carries the aggregate
    /// counts; this is the per-device answer, and it is always a boolean, never a name.
    control_pending: bool,
    /// The device's own update story, as the last frame carried it: the version it runs, the verdict
    /// of its last start and the updater's last answer. Opaque here — the page reads the device's
    /// fields and words — and omitted for a device that never sent one, so "never said" is not an
    /// empty section the page would render as a fact.
    #[serde(skip_serializing_if = "Option::is_none")]
    update: Option<serde_json::Value>,
}

/// One finished outage, as a page reads it.
///
/// Only a pair the audit proves is a view: a device that has dropped and not come back has no
/// `back_at_ms`, and a window with no join is no absence at all. The two names are the two a menu
/// line compares: how long it was gone, and when it came back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct OutageView {
    pub(crate) away_ms: u64,
    pub(crate) back_at_ms: u64,
    /// Which proof supplied the absence: `console` for a frame-to-frame pair, `device` for the
    /// device's own measurement of a gap this console never paired.
    pub(crate) source: &'static str,
}

/// The audit's paired absences with this process's device claims merged in.
///
/// The merge happens once per fleet read, not once per row: every device in one answer sees the same
/// claims, and a console pair still outranks a device gap for the same machine.
fn last_outages_with_claims(
    paired: &HashMap<String, Absence>,
    app: &AppState,
) -> HashMap<String, Absence> {
    let mut absences = paired.clone();
    audit::merge_device_gaps(&mut absences, &app.channels.device_gaps());
    absences
}

/// The fleet's view of an audit absence: `None` when the newest lines hold no join with a left
/// before it, so the page never renders a duration that is still running (or a zero standing in for
/// "never dropped").
fn outage_view(absence: Option<Absence>) -> Option<OutageView> {
    absence.map(|absence| OutageView {
        away_ms: absence.away_ms,
        back_at_ms: absence.back_at_ms,
        source: absence.source,
    })
}

/// One machine's join/leave tally, and the window of lines it covers.
///
/// The window is served with the counts because a number without its window would read as all
/// time: 24 joins is a different link on a 1,000-line window than on a 2,000,000-line file, and the
/// page must be able to say which one it drew. `window` is the read's own length — never the cap it
/// asked for — and `span_ms` is the distance between the window's newest and oldest moments, so the
/// tally can be read as a rate. A window whose ends carry no moment carries no `span_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct ChannelActivityView {
    pub(crate) joined: u64,
    pub(crate) left: u64,
    pub(crate) window: usize,
    /// The window's newest-to-oldest span in milliseconds. Omitted when an end carries no `ts_ms`,
    /// so the page states the lines it read and invents no duration.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) span_ms: Option<u64>,
}

/// The wire view of [`crate::audit::ChannelActivity`]: `None` for a device the window holds no
/// boundary for, so a page draws no count rather than a zero. `read` is the window the counts came
/// from, and both its facts travel with them so the sentence cannot pair a count with another read.
fn channel_activity_view(
    activity: Option<crate::audit::ChannelActivity>,
    read: crate::audit::WindowFacts,
) -> Option<ChannelActivityView> {
    activity.map(|activity| ChannelActivityView {
        joined: activity.joined,
        left: activity.left,
        window: read.lines,
        span_ms: read.span_ms,
    })
}

/// How a transport failure is answered, and whether the operator may retry.
struct TransportFailure {
    error: ApiError,
    /// The audit detail: the same fact the wire error names.
    detail: &'static str,
}

/// What the console can prove about a device it could not reach, from the device's last frame.
///
/// This is the ONE derivation both the operator's tool read and the MCP door use, so the two
/// never tell different stories about the same silence.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LinkState {
    /// The device was heard inside [`crate::channels::PRESENCE_WINDOW`]: its channel is between
    /// connections, and the next reconnect attempt is still recent. Nothing is known to be lost.
    Reconnecting,
    /// The last frame (or, after a console restart, the last accepted channel) is older than that
    /// window. The silence is the fact, and an age can be stated. `None` is a device the console
    /// has never heard: there is no moment to age.
    NotConnected { since_ms: Option<u64> },
}

/// How long after its last frame the console still calls a missing device "reconnecting".
///
/// It is the presence window itself: that is the moment the fleet stops counting the device as
/// online, so it is also the longest the console can say "it was just here" without inventing a
/// recovery it cannot observe. Past it, the sentence is the age of the silence.
const RECONNECT_GRACE_MS: u64 = crate::channels::PRESENCE_WINDOW.as_millis() as u64;

impl Inner {
    /// What the console can say about this device's link now, from its last frame.
    ///
    /// The frame is the evidence. A console restarted mid-outage has none, so the registry's last
    /// accepted channel is the fallback: the device's first frame arrives on the channel it opened,
    /// and the open is a known moment. A device the console has never seen has no moment; it reads
    /// as not connected since the console started rather than inventing a frame time.
    fn link_state(&self, device_id: &str, now_ms: u64) -> LinkState {
        let since_ms = self.channels.last_frame(device_id).or_else(|| {
            lock(&self.devices)
                .get(device_id)
                .map(|device| device.last_seen_ms)
        });
        match since_ms {
            Some(since_ms) if now_ms.saturating_sub(since_ms) <= RECONNECT_GRACE_MS => {
                LinkState::Reconnecting
            }
            since_ms => LinkState::NotConnected { since_ms },
        }
    }
}

/// One refusal for a missing device, as both doors render it.
struct LinkRefusal {
    error: &'static str,
    message: String,
    retry_after_ms: Option<u64>,
    /// The audit detail: the same fact the wire error names.
    detail: &'static str,
}

impl LinkRefusal {
    fn from_state(state: LinkState, now_ms: u64) -> Self {
        match state {
            LinkState::Reconnecting => LinkRefusal {
                error: "device reconnecting",
                message: "this machine is reconnecting; try again in a moment".to_owned(),
                retry_after_ms: Some(RETRY_AFTER_MS),
                detail: "device reconnecting",
            },
            LinkState::NotConnected { since_ms: None } => LinkRefusal {
                error: "device not connected",
                message: "this machine is not connected; the console has not heard from it since \
                          it started. Connect it, then try again"
                    .to_owned(),
                retry_after_ms: None,
                detail: "device not connected",
            },
            LinkState::NotConnected {
                since_ms: Some(since_ms),
            } => LinkRefusal {
                error: "device not connected",
                message: format!(
                    "this machine is not connected since {} ago; connect it, then try again",
                    age_sentence(now_ms.saturating_sub(since_ms))
                ),
                retry_after_ms: None,
                detail: "device not connected",
            },
        }
    }

    fn into_api_error(self) -> ApiError {
        let error = ApiError::unavailable(self.error).saying(self.message);
        match self.retry_after_ms {
            Some(retry_after_ms) => error.retrying(retry_after_ms),
            None => error,
        }
    }
}

/// A silence in the fleet's own units: seconds, minutes, then hours and minutes, then days.
///
/// The page's `seenAgo` uses the same units; a console sentence and the row above it must not
/// disagree about how long five hours is.
fn age_sentence(elapsed_ms: u64) -> String {
    let seconds = (elapsed_ms + 500) / 1_000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = (elapsed_ms + 30_000) / 60_000;
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if hours < 24 {
        return if rest == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {rest:02}m")
        };
    }
    let days = hours / 24;
    let rest = hours % 24;
    if rest == 0 {
        format!("{days}d")
    } else {
        format!("{days}d {rest}h")
    }
}

/// Map the channel's failure onto the proxy's status contract.
///
/// `503` is reserved for "nothing was written": a device between channels, or a full queue. A
/// disconnect after send is `502`; a send or reply timeout is `504`. These unknown outcomes carry
/// no retry hint, because the device may have executed the request.
///
/// `link` is read only for [`RequestError::Offline`]; every other failure has its own state.
fn failure_for(error: RequestError, link: LinkState, now_ms: u64) -> TransportFailure {
    let (error, detail) = match error {
        RequestError::Offline => {
            let refusal = LinkRefusal::from_state(link, now_ms);
            let detail = refusal.detail;
            (refusal.into_api_error().not_sent(), detail)
        }
        RequestError::Disconnected => (
            ApiError::bad_gateway("device disconnected"),
            "device disconnected",
        ),
        RequestError::Busy => (
            ApiError::unavailable("device busy")
                .retrying(BUSY_RETRY_AFTER_MS)
                .not_sent(),
            "device busy",
        ),
        RequestError::SendTimeout => (
            ApiError::gateway_timeout("device timeout"),
            "device timeout",
        ),
        RequestError::ReplyTimeout => (
            ApiError::gateway_timeout("device did not answer"),
            "the device accepted the request and did not answer inside the console's bound; \
             it may still be working on it",
        ),
    };
    TransportFailure { error, detail }
}

impl TransportFailure {
    fn status(&self) -> StatusCode {
        self.error.status
    }

    fn into_response(self) -> Response {
        self.error.into_response()
    }
}

/// The `?limit=` shape shared by the two log routes.
///
/// `limit` is a string here so a malformed value is this service's JSON refusal rather than axum's
/// plain-text query rejection.
#[derive(Deserialize)]
struct LogQuery {
    limit: Option<String>,
}

/// The `?limit=&device=` shape `/audit` reads, and the optional `?from=&to=` range.
///
/// `device` is optional on purpose: without it the route is the fleet-wide window it has always
/// been, and a page that names one machine reads that machine's own newest lines instead. `from`
/// and `to` arrive together or not at all: one endpoint is not a range.
#[derive(Deserialize)]
struct AuditQuery {
    limit: Option<String>,
    device: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

/// What `/audit` was asked to answer: the newest window, or a chosen range.
enum AuditWindow {
    Newest,
    /// `[from_ms, to_ms)`.
    Range {
        from_ms: u64,
        to_ms: u64,
    },
}

/// Parse the range pair. Both absent is the window this route has always served; anything else
/// must name a moment twice and the second must be later than the first.
fn audit_window(from: Option<&str>, to: Option<&str>) -> Result<AuditWindow, ApiError> {
    let invalid = || ApiError::bad_request("invalid_range");
    match (from, to) {
        (None, None) => Ok(AuditWindow::Newest),
        (Some(from), Some(to)) => {
            let from_ms = from.parse::<u64>().map_err(|_| invalid())?;
            let to_ms = to.parse::<u64>().map_err(|_| invalid())?;
            // `[from, to)` is empty at equality and reversed after it; neither is a range a caller
            // can mean, and a page that asks for one has a bug worth naming.
            if from_ms >= to_ms {
                return Err(invalid());
            }
            Ok(AuditWindow::Range { from_ms, to_ms })
        }
        _ => Err(invalid()),
    }
}

/// A range's answer: the lines, and the facts the page needs to state the bounds it drew.
///
/// An object rather than the bare array `/audit` has always served: a range's answer has to say
/// whether the scan bound cut it and where the file's coverage starts, and an array cannot carry
/// either without making every line the envelope. A request with no `from`/`to` keeps the array.
#[derive(serde::Serialize)]
struct AuditRangeView {
    lines: Vec<Value>,
    /// How many lines the backwards scan examined. The cost, not a count of matches.
    lines_read: usize,
    /// The moment coverage starts at, when the current file starts after `from`.
    #[serde(skip_serializing_if = "Option::is_none")]
    since_ms: Option<u64>,
    /// The scan stopped at its line bound before reaching `from`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    bounded: bool,
    /// The bound's size, named when it was hit.
    #[serde(skip_serializing_if = "Option::is_none")]
    scan_limit: Option<usize>,
    /// The range held more matching lines than `limit`; `lines` is its newest prefix.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    at_limit: bool,
}

/// The clamped limit both log routes read.
///
/// Missing means [`DEFAULT_LOG_LIMIT`]; a value above [`MAX_LOG_LIMIT`] is clamped, because neither
/// index is an unbounded read.
fn log_limit(limit: Option<String>) -> Result<usize, ApiError> {
    let limit = match limit {
        None => DEFAULT_LOG_LIMIT,
        Some(text) => text
            .parse::<usize>()
            .map_err(|_| ApiError::bad_request("invalid_limit"))?,
    };

    Ok(limit.min(MAX_LOG_LIMIT))
}

/// `GET /audit/source`: the file the audit reads, its size and the moments its lines span.
///
/// A separate route rather than fields on `/audit`: that answer is a bare array of lines and the
/// page reads it as one. This fact is about the reader, not about a window or a day, so neither
/// route's answer has to become about both. Every figure comes from the file or from the writer's
/// configuration; what could not be read is omitted rather than served as zero.
async fn audit_source(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<crate::jsonl::SourceFacts> {
    Json(app.audit.source().await)
}

/// `GET /audit`: the operator's own actions, newest first, one JSON line each.
///
/// `?device=` narrows the read to one machine's lines. The filter runs during the scan, not over a
/// pre-cut fleet window, so another machine's traffic cannot push this machine's lines out.
///
/// `?from=&to=` answers a time range instead of the newest window: the lines whose `ts_ms` is in
/// `[from, to)`, newest first, from the current file's backwards scan. The answer is an object that
/// states the scan's bound and where coverage starts; no `from`/`to` keeps the bare array this route
/// has always served.
async fn list_audit(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<AuditQuery>,
) -> Result<Response, ApiError> {
    let limit = log_limit(query.limit)?;
    let window = audit_window(query.from.as_deref(), query.to.as_deref())?;
    match window {
        AuditWindow::Newest => {
            let lines = match query.device.as_deref() {
                Some(device) => app.audit.newest_for(device, limit).await,
                None => app.audit.newest(limit).await,
            };
            Ok(Json(with_sentences(lines)).into_response())
        }
        AuditWindow::Range { from_ms, to_ms } => {
            let read = app.audit.range(from_ms, to_ms).await;
            // The device is a selection over the range the scan read, not part of the scan's cut:
            // `/audit/day?device=` selects the same way from the day it read.
            let mut lines: Vec<Value> = read
                .lines
                .into_iter()
                .filter(|line| match query.device.as_deref() {
                    Some(device) => line.get("device_id").and_then(Value::as_str) == Some(device),
                    None => true,
                })
                .collect();
            // The window's limit is the page's draw size, not the range's definition: say when it
            // cut the answer rather than serving the newest prefix as the whole range.
            let at_limit = lines.len() > limit;
            lines.truncate(limit);
            Ok(Json(AuditRangeView {
                lines: with_sentences(lines),
                lines_read: read.lines_read,
                since_ms: read.since_ms,
                bounded: read.bounded,
                scan_limit: read.bounded.then_some(crate::audit::DAY_SCAN_LIMIT),
                at_limit,
            })
            .into_response())
        }
    }
}

/// `GET /audit/export?from=&to=&device=`: one answered range as a JSON Lines download.
///
/// The body is the range query's own lines — the same selection, the same `sentence` field — in
/// chronological order: the table draws newest first because a person reads the present at the top,
/// and a file is read oldest first because it is a history. The filename names the two requested
/// bounds and, when one machine was asked for, its short id. `X-Audit-Range` states the bounds, and
/// `X-Audit-Since` states the moment the current file's coverage begins when the range starts older
/// than the file. A range the 50,000-line scan bound cannot prove is `413` with `X-Audit-Bounded`
/// naming the bound: a file that begins in the middle of its own range would be a partial history
/// wearing the range's name, so it is refused rather than shortened without a word.
async fn export_audit(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<AuditQuery>,
) -> Response {
    let window = match audit_window(query.from.as_deref(), query.to.as_deref()) {
        Ok(AuditWindow::Range { from_ms, to_ms }) => (from_ms, to_ms),
        // An export is a file with a name and two bounds; the newest window has neither. A caller
        // that asks for one is told that a range is two moments, exactly as `/audit` answers it.
        Ok(AuditWindow::Newest) => {
            return ApiError::bad_request("invalid_range").into_response();
        }
        Err(error) => return error.into_response(),
    };
    let (from_ms, to_ms) = window;
    let from = match export_instant(from_ms) {
        Ok(from) => from,
        Err(error) => return error.into_response(),
    };
    let to = match export_instant(to_ms) {
        Ok(to) => to,
        Err(error) => return error.into_response(),
    };

    let read = app.audit.range(from_ms, to_ms).await;
    let range_header = format!("from={from_ms}; to={to_ms}");
    if read.bounded {
        let message = format!(
            "the range needs more than the {}-line scan bound; ask for a narrower range",
            thousands(crate::audit::DAY_SCAN_LIMIT)
        );
        let mut response = (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(json!({ "error": "range_too_large", "message": message })),
        )
            .into_response();
        insert_audit_header(response.headers_mut(), "x-audit-range", &range_header);
        insert_audit_header(
            response.headers_mut(),
            "x-audit-bounded",
            &crate::audit::DAY_SCAN_LIMIT.to_string(),
        );
        return response;
    }
    let since_ms = read.since_ms;
    let mut lines: Vec<Value> = read
        .lines
        .into_iter()
        .filter(|line| match query.device.as_deref() {
            Some(device) => line.get("device_id").and_then(Value::as_str) == Some(device),
            None => true,
        })
        .collect();
    // The scan reads backwards, so the vector is newest first; reversing puts the file in the order
    // a history is read without re-sorting equal moments, which keeps the file's own order.
    lines.reverse();
    let lines = with_sentences(lines);
    let mut body = String::new();
    for line in &lines {
        body.push_str(&line.to_string());
        body.push('\n');
    }

    let mut response = (StatusCode::OK, body).into_response();
    let filename = export_filename(from, to, query.device.as_deref());
    insert_audit_header(
        response.headers_mut(),
        header::CONTENT_TYPE.as_str(),
        "application/x-ndjson",
    );
    insert_audit_header(
        response.headers_mut(),
        header::CONTENT_DISPOSITION.as_str(),
        &format!("attachment; filename=\"{filename}\""),
    );
    insert_audit_header(response.headers_mut(), "x-audit-range", &range_header);
    if let Some(since_ms) = since_ms {
        insert_audit_header(
            response.headers_mut(),
            "x-audit-since",
            &since_ms.to_string(),
        );
    }
    response
}

/// A moment the export can name, or the range refusal when the number is not one.
///
/// The query parses `u64`; chrono names an instant as `i64` milliseconds, and a number outside that
/// range is not a date any filename could state. Refusing it keeps the filename from inventing one.
fn export_instant(ms: u64) -> Result<chrono::DateTime<chrono::Utc>, ApiError> {
    use chrono::{TimeZone, Utc};

    let ms = i64::try_from(ms).map_err(|_| ApiError::bad_request("invalid_range"))?;
    Utc.timestamp_millis_opt(ms)
        .single()
        .ok_or_else(|| ApiError::bad_request("invalid_range"))
}

/// The download's filename: `summrise-audit-<from>_to_<to>[_<device short>].ndjson`.
///
/// The moments are basic ISO 8601 in UTC, milliseconds kept, so two ranges inside one second do not
/// share a name. Colons are not legal in a Windows filename; the basic form has none.
fn export_filename(
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
    device: Option<&str>,
) -> String {
    let compact = |at: chrono::DateTime<chrono::Utc>| {
        format!(
            "{}.{:03}Z",
            at.format("%Y%m%dT%H%M%S"),
            at.timestamp_subsec_millis()
        )
    };
    let suffix = device
        .and_then(export_device_short)
        .map(|short| format!("_{short}"))
        .unwrap_or_default();
    format!(
        "summrise-audit-{}_to_{}{suffix}.ndjson",
        compact(from),
        compact(to)
    )
}

/// The device's short id as a filename part: its first twelve characters while they are the
/// canonical id's alphabet. A caller-supplied string outside that alphabet is not put in a name the
/// browser writes to disk.
fn export_device_short(device: &str) -> Option<String> {
    let short: String = device.chars().take(12).collect();
    (!short.is_empty()
        && short
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-'))
    .then_some(short)
}

/// Put one ASCII header on a response. Every value here is built from numbers or a sanitised device
/// id, so a value the type rejects is a bug in this file, not a caller's input.
fn insert_audit_header(headers: &mut HeaderMap, name: &'static str, value: &str) {
    let value = HeaderValue::from_str(value).expect("an audit export header is ASCII");
    headers.insert(name, value);
}

/// `50000` as `50,000`: the number a person reads in a refusal.
fn thousands(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    grouped
}

/// The same sentence the live stream carries, so a fetched window and a streamed line read the
/// same way. A stored line never had the call's arguments, so this is the general sentence for its
/// kind rather than the call's own.
fn with_sentences(lines: Vec<Value>) -> Vec<Value> {
    lines
        .into_iter()
        .map(|mut line| {
            let sentence = crate::activity::line_sentence(&line);
            line["sentence"] = json!(sentence);
            line
        })
        .collect()
}

/// The most traces one join may ask about.
///
/// The page marks one Activity window and asks about the traces it drew, at most this many. The
/// device accepts a larger list than this, but nothing the console draws ever needs one: the bound
/// keeps a single read from asking a machine to scan for an unbounded set of names, and the refusal
/// is the console's own sentence rather than a device's.
const MAX_JOIN_TRACES: usize = 128;

/// The longest one trace may be. The console mints every trace on a proxied call, so a caller
/// asking about a longer string is not asking about a call this console recorded.
const MAX_JOIN_TRACE_CHARS: usize = 128;

/// The `?device=&traces=` shape `/audit/join` reads.
///
/// `traces` arrives as one comma-separated string because it is a GET whose answer is a read, and
/// repeated parameters would need a decoder this route does not have. The order is the caller's
/// and is kept: the device answers in it, and a page that renders the mark keeps its own order
/// too — the arrays are its own traces back, not a set.
#[derive(Deserialize)]
struct JoinQuery {
    device: Option<String>,
    traces: Option<String>,
}

/// `GET /audit/join?device=&traces=`: which of these calls the machine's journal still holds.
///
/// One proxied call is two records that share `trace.call`: the console's audit line and the
/// machine's `call.started`/`call.finished|denied` pair. Only the machine can say which pairs its
/// journal still retains — an interval would be a guess, because a rotated journal is not
/// contiguous with a rotated audit file. So this route asks the device's own `journal.get` over
/// the channel, once per window, and relays the answer unchanged.
///
/// **IT WRITES NO AUDIT LINE AND NO LIVE EVENT.** A join is not an operator action; it is the page
/// asking a question about the window it is already drawing. A read that audited itself would grow
/// the very window it describes, and one Activity row per window would be the console narrating
/// its own reading. The frame still carries a trace the console minted, so the console's relay
/// drops the `call.*` pair the machine writes for the read — the machine's journal records that it
/// was read, and Activity does not grow a row for it.
async fn audit_join(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<JoinQuery>,
) -> Response {
    let Some(presented) = query.device else {
        return ApiError::bad_request("device_required")
            .saying("name the machine whose journal to read; ?device= takes its id")
            .into_response();
    };
    let Some(device_id) = audit_device_id(&presented) else {
        return unknown_device(&presented).into_response();
    };
    // A journal cursor is address-shaped: an id this workspace does not hold - another
    // workspace's row or none at all - gets the same 404 and no rows; the registry is keyed by
    // (owner, id), so there is nothing here to tell the two apart.
    if let Err(error) = owned_address(&app, &device_id, WS_AUDIT_DENIED) {
        return error.into_response();
    }
    let traces = match join_traces(query.traces.as_deref().unwrap_or_default()) {
        Ok(traces) => traces,
        Err(error) => return error.into_response(),
    };
    let asked = traces.len();
    let outcome = read_journal_join(&app, &device_id, &traces).await;
    let mut view = JoinView {
        device: device_id.clone(),
        asked,
        joined: Vec::new(),
        missing: Vec::new(),
        unknown: false,
        journal: false,
        bounded: false,
        oldest_seq: 0,
        last_seq: 0,
        // The moment the answer was built, on the console's clock: it dates the read, not the
        // machine's journal, whose two ends are the seq bounds below.
        read_at_ms: (app.now)(),
        reason: None,
    };
    match outcome {
        Ok(facts) => {
            view.joined = facts.joined;
            view.missing = facts.missing;
            view.journal = facts.journal;
            view.bounded = facts.bounded;
            view.oldest_seq = facts.oldest_seq;
            view.last_seq = facts.last_seq;
        }
        Err(JoinUnreadable::Transport(error)) => {
            return error.refusal(&app, &device_id).into_response();
        }
        Err(JoinUnreadable::Refused(response)) => return *response,
        // A device that answered but could not answer THIS question leaves every row unanswered.
        // The page draws no claim about a machine it could not ask, and `reason` is for the operator
        // and the tests: the page ignores it and reads `unknown` alone.
        Err(JoinUnreadable::Unanswered(reason)) => {
            view.unknown = true;
            view.reason = Some(reason);
        }
    }
    Json(view).into_response()
}

/// One join as `/audit/join` serves it: the fixed wire contract the page reads.
///
/// `device` is the canonical id, not the one the caller presented, so the page's own key matches
/// the audit lines' `device_id`. `read_at_ms` is the console's clock when the answer was built;
/// it dates the read, not the machine's journal, whose bounds are `oldest_seq`/`last_seq`.
#[derive(serde::Serialize)]
struct JoinView {
    device: String,
    asked: usize,
    joined: Vec<String>,
    missing: Vec<String>,
    unknown: bool,
    journal: bool,
    bounded: bool,
    oldest_seq: u64,
    last_seq: u64,
    read_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// The device's own facts about a join, already relayed unchanged.
struct JoinFacts {
    joined: Vec<String>,
    missing: Vec<String>,
    journal: bool,
    bounded: bool,
    oldest_seq: u64,
    last_seq: u64,
}

/// Why a join has no facts: the device could not be reached, or answered something else.
enum JoinUnreadable {
    /// The machine could not be asked. This is a link failure, not an answer: it is refused with the
    /// same 503/504 sentence every other per-device read uses, so one silence reads one way.
    Transport(LiveToolsError),
    /// The console could not obtain the transaction the read needs; the device's own refusal is
    /// already rendered and crosses unchanged.
    Refused(Box<Response>),
    /// The device answered, and its answer is not a join: an older build that does not offer the
    /// tool, or a result this console cannot read. The route answers 200 with `unknown`.
    Unanswered(&'static str),
}

/// Parse the comma-separated trace list, or the 400 that names the rule it broke.
///
/// The order is the caller's and duplicates are kept: the device answers in that order, and the page
/// deduplicates its own side because it is the page's window that repeats a trace. Every rule here
/// is a bound the device also enforces; the console states it first so the operator reads one
/// sentence about one request, not a device refusal relayed through two layers.
fn join_traces(text: &str) -> Result<Vec<String>, ApiError> {
    let traces: Vec<&str> = text.split(',').map(str::trim).collect();
    if traces.len() > MAX_JOIN_TRACES {
        return Err(ApiError::bad_request("invalid_traces").saying(format!(
            "one join may ask about at most {MAX_JOIN_TRACES} traces; ask about a shorter window"
        )));
    }
    if let Some(long) = traces
        .iter()
        .find(|trace| trace.chars().count() > MAX_JOIN_TRACE_CHARS)
    {
        return Err(ApiError::bad_request("invalid_traces").saying(format!(
            "each trace is at most {MAX_JOIN_TRACE_CHARS} characters, and one of these is {}",
            long.chars().count()
        )));
    }
    if traces.iter().all(|trace| trace.is_empty()) {
        return Err(ApiError::bad_request("invalid_traces").saying(
            "name at least one trace to join; ?traces= is a comma-separated list of the calls the \
             window drew",
        ));
    }
    if traces.iter().any(|trace| trace.is_empty()) {
        return Err(ApiError::bad_request("invalid_traces")
            .saying("every trace must be a non-empty string, and this list has an empty entry"));
    }
    Ok(traces.into_iter().map(str::to_owned).collect())
}

/// One console-owned journal read: untagged first on new devices, with the existing device-scope
/// tagged fallback only when an older device answers `txn_required`. Like the reads themselves, it
/// writes no audit line and no live row.
async fn journal_exchange(
    app: &AppState,
    device_id: &str,
    mut request: Value,
) -> Result<Reply, TxnUnavailable> {
    let scope = operator_scope(device_id);
    let auth = RequestAuth::Token(&scope);
    let mut trace = app.channels.mint_trace();
    let mut answer = journal_send(app, device_id, &request, &auth, &trace).await;
    if let Ok(reply) = &answer {
        let required = begin_refusal(reply).is_some_and(|message| message.contains("txn_required"));
        if required {
            let txn = tag_journal_request(app, device_id, &mut request).await?;
            trace = app.channels.mint_trace();
            answer = journal_send(app, device_id, &request, &auth, &trace).await;
            if let Ok(reply) = &answer {
                if let Some(stale) = txn.as_deref().filter(|_| transaction_gone(reply)) {
                    forget_console_txn(app, device_id, stale).await;
                    if let Some(arguments) = request_arguments_mut(&mut request) {
                        arguments.remove(WORKING_TXN_ARG);
                    }
                    trace = app.channels.mint_trace();
                    tag_journal_request(app, device_id, &mut request).await?;
                    answer = journal_send(app, device_id, &request, &auth, &trace).await;
                }
            }
        }
    }
    answer
}

/// Attach the console's device-scope transaction for an old device's journal fallback.
///
/// Journal reads are exempt in the current policy table, so [`tag_request`] deliberately leaves them
/// alone. This compatibility path asks for the same cached transaction directly and keeps the stale
/// transaction retry that the normal tagged exchange uses.
async fn tag_journal_request(
    app: &AppState,
    device_id: &str,
    request: &mut Value,
) -> Result<Option<String>, TxnUnavailable> {
    let Some(arguments) = request_arguments_mut(request) else {
        return Ok(None);
    };
    let txn = device_txn(app, device_id).await?;
    if let Some(txn) = &txn {
        arguments.insert(WORKING_TXN_ARG.to_owned(), json!(txn));
    }
    Ok(txn)
}

/// Send one journal read and bound the answer like every other console call.
async fn journal_send(
    app: &AppState,
    device_id: &str,
    request: &Value,
    auth: &RequestAuth<'_>,
    trace: &str,
) -> Result<Reply, TxnUnavailable> {
    match tokio::time::timeout(
        app.mcp_timeout,
        app.channels
            .request(device_id, request.clone(), auth, trace),
    )
    .await
    {
        Err(_) => Err(TxnUnavailable::Timeout),
        Ok(Err(error)) => Err(TxnUnavailable::Link(error)),
        Ok(Ok(reply)) => Ok(reply),
    }
}

/// Map a transaction-layer failure onto the journal reads' answer.
fn journal_txn_failure(error: TxnUnavailable) -> JournalUnreadable {
    match error {
        TxnUnavailable::Refused(response) => JournalUnreadable::Refused(response),
        TxnUnavailable::Timeout => JournalUnreadable::Transport(LiveToolsError::Timeout),
        TxnUnavailable::Link(RequestError::SendTimeout | RequestError::ReplyTimeout) => {
            JournalUnreadable::Transport(LiveToolsError::Timeout)
        }
        TxnUnavailable::Link(_) => JournalUnreadable::Transport(LiveToolsError::Unavailable),
    }
}

/// [`journal_txn_failure`] for the join's own error type.
fn join_txn_failure(error: TxnUnavailable) -> JoinUnreadable {
    match error {
        TxnUnavailable::Refused(response) => JoinUnreadable::Refused(response),
        TxnUnavailable::Timeout => JoinUnreadable::Transport(LiveToolsError::Timeout),
        TxnUnavailable::Link(RequestError::SendTimeout | RequestError::ReplyTimeout) => {
            JoinUnreadable::Transport(LiveToolsError::Timeout)
        }
        TxnUnavailable::Link(_) => JoinUnreadable::Transport(LiveToolsError::Unavailable),
    }
}

/// Ask the device's `journal.get` over its channel, under the operator's own scope.
///
/// Not through [`proxy_reply`]: that path is the operator's proxied call, and it writes the audit
/// line and the live event this read must not write. The frame is built here, with a minted trace so
/// the device's journal pair for it is recognised by the relay and not drawn twice.
async fn read_journal_join(
    app: &AppState,
    device_id: &str,
    traces: &[String],
) -> Result<JoinFacts, JoinUnreadable> {
    // A registered but disconnected device is offline now; asking the channel would wait out the
    // reconnect bound before saying the same thing.
    if !app
        .channels
        .online_for(&app.principal().workspace, device_id)
    {
        return Err(JoinUnreadable::Transport(LiveToolsError::Unavailable));
    }

    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "journal.get", "arguments": { "traces": traces } },
    });
    let reply = match journal_exchange(app, device_id, request).await {
        Ok(reply) => reply,
        Err(error) => return Err(join_txn_failure(error)),
    };

    let Reply::Result(_) = reply else {
        // A JSON-RPC error is the device's answer. It is how a build that predates `journal.get`
        // says so, and the page must read that as unknown rather than as every row missing.
        return Err(JoinUnreadable::Unanswered(join_refusal(&reply)));
    };
    // MCP carries a tool-level failure inside a successful exchange: a result with `isError: true`
    // and the reason in its text. That is a refusal, not a body this console failed to parse, and
    // the text is a sentence rather than the join object.
    if tool_result(&reply)
        .and_then(|result| result.get("isError"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Err(JoinUnreadable::Unanswered("refused"));
    }
    join_facts(&reply).ok_or(JoinUnreadable::Unanswered("malformed"))
}

/// Which of the two refusals a device's JSON-RPC error is: the tool is absent, or it said no.
///
/// A build older than `journal.get` answers one of two ways: `-32601` when it does not dispatch
/// `tools/call` at all, or `-32602` with "unknown tool: journal.get" when it dispatches calls but
/// does not list this one. Both mean the machine was never able to answer; everything else — a
/// grant that does not cover the tool, a device that declined the read — is an answer that leaves
/// the question open. Both are `unknown`; only their `reason` differs.
fn join_refusal(reply: &Reply) -> &'static str {
    let names_a_missing_tool = error_message(reply).is_some_and(|message| {
        let message = message.to_ascii_lowercase();
        message.contains("unknown tool") || message.contains("no such tool")
    });
    if error_code(reply) == Some(-32601) || names_a_missing_tool {
        "unknown_tool"
    } else {
        "refused"
    }
}

/// The join object inside a `tools/call` answer's first text item, when it is one.
///
/// The device's text is a JSON object with the six facts below; every field is required, because a
/// missing `traces` or `missing` would otherwise become an empty array and the page would mark every
/// row as gone on a device that simply did not say.
fn join_facts(reply: &Reply) -> Option<JoinFacts> {
    let body: Value = serde_json::from_str(tool_text(reply)?).ok()?;
    Some(JoinFacts {
        joined: string_array(body.get("traces")?)?,
        missing: string_array(body.get("missing")?)?,
        journal: body.get("journal")?.as_bool()?,
        bounded: body.get("bounded")?.as_bool()?,
        oldest_seq: body.get("oldest_seq")?.as_u64()?,
        last_seq: body.get("last_seq")?.as_u64()?,
    })
}

/// A JSON array of strings as a `Vec<String>`, or `None` when one entry is not a string.
fn string_array(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned))
        .collect()
}

/// The most rows one read may ask a machine to summarise.
///
/// The page draws one window of the machine's record, and this is the window: the device accepts
/// exactly this many, so the console states the bound itself rather than relaying a device's refusal.
/// A larger read would make the console hold an unbounded slice of another machine's journal.
const MAX_JOURNAL_ROWS: usize = 200;

/// The longest range `/journal/day` will ask a machine to count.
///
/// A local day is 23–25 hours and the page's cut-based block is 24; the bound is the device's own,
/// stated here first so the operator reads one sentence about one request.
const MAX_DAY_SPAN_MS: u64 = 26 * 60 * 60 * 1000;

/// The `?device=&before=&limit=` shape `/journal/read` reads.
///
/// `before` and `limit` are strings so a malformed value is this service's JSON refusal with a
/// sentence, not axum's plain-text query rejection. `before` is the `seq` of the last row the page
/// already drew; absent means the page asks for the newest rows.
#[derive(Deserialize)]
struct JournalReadQuery {
    device: Option<String>,
    before: Option<String>,
    limit: Option<String>,
}

/// The `?device=&from=&to=` shape `/journal/day` reads.
///
/// Both moments are strings so a malformed value is this service's JSON refusal with a sentence,
/// not axum's plain-text query rejection. The device keeps no timezone: the console names the two
/// instants of the day it counts.
#[derive(Deserialize)]
struct JournalDayQuery {
    device: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

/// `GET /journal/read?device=&before=&limit=`: the window the machine's own journal holds.
///
/// Activity is drawn from two records. The console's audit is what came through the proxy; the
/// machine's journal is everything the machine ran, including the calls that never reached the
/// console at all. Only the machine can summarise the second, so this route asks its own
/// `journal.read` over the channel and relays the window, one bounded page at a time.
///
/// **IT WRITES NO AUDIT LINE AND NO LIVE EVENT**, for the join's reason: a read about the window the
/// page draws must not grow that window. The frame still carries a trace the console minted, so the
/// relay drops the `call.*` pair the machine writes for the read.
async fn journal_read(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<JournalReadQuery>,
) -> Response {
    let Some(presented) = query.device else {
        return ApiError::bad_request("device_required")
            .saying("name the machine whose journal to read; ?device= takes its id")
            .into_response();
    };
    let Some(device_id) = audit_device_id(&presented) else {
        return unknown_device(&presented).into_response();
    };
    // A journal cursor is address-shaped: an id this workspace does not hold - another
    // workspace's row or none at all - gets the same 404 and no rows; the registry is keyed by
    // (owner, id), so there is nothing here to tell the two apart.
    if let Err(error) = owned_address(&app, &device_id, WS_AUDIT_DENIED) {
        return error.into_response();
    }
    let limit = match journal_limit(query.limit.as_deref()) {
        Ok(limit) => limit,
        Err(error) => return error.into_response(),
    };
    let before = match journal_before(query.before.as_deref()) {
        Ok(before) => before,
        Err(error) => return error.into_response(),
    };

    let outcome = read_journal_rows(&app, &device_id, before, limit).await;
    let mut view = JournalReadView {
        device: device_id.clone(),
        journal: false,
        oldest_seq: 0,
        last_seq: 0,
        rows: Vec::new(),
        more: false,
        // The moment the answer was built, on the console's clock: it dates the read, not the rows
        // the machine recorded, whose own times are in each row's `ts`.
        read_at_ms: (app.now)(),
        unknown: false,
        reason: None,
    };
    match outcome {
        Ok(window) => {
            view.journal = window.journal;
            view.oldest_seq = window.oldest_seq;
            view.last_seq = window.last_seq;
            view.rows = window.rows;
            view.more = window.more;
        }
        Err(JournalUnreadable::Transport(error)) => {
            return error.refusal(&app, &device_id).into_response();
        }
        Err(JournalUnreadable::Refused(response)) => return *response,
        // A machine that answered but could not answer THIS question leaves the window unanswered.
        // The page draws no claim about a record it could not read, and `reason` is for the operator
        // and the tests; the page reads `unknown` alone. **AN EMPTY WINDOW HERE WOULD BE DRAWN AS
        // "THE MACHINE RECORDED NOTHING"**, which is the one thing this route must not say.
        Err(JournalUnreadable::Unanswered(reason)) => {
            view.unknown = true;
            view.reason = Some(reason);
        }
    }
    Json(view).into_response()
}

/// `GET /journal/day?device=&from=&to=`: the machine's own count of a day.
///
/// The console's day sentence counts its audit; a client may call the machine directly, and those
/// calls exist only in its journal. A page of rows cannot answer for a day, so this route asks for
/// the aggregate — per-door call and failure counts inside the range — and merges it into the
/// sentence. **IT WRITES NO AUDIT LINE AND NO LIVE EVENT**, and its frame carries a minted trace so
/// the relay drops the pair the read provokes.
async fn journal_day(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<JournalDayQuery>,
) -> Response {
    let Some(presented) = query.device else {
        return ApiError::bad_request("device_required")
            .saying("name the machine whose day to count; ?device= takes its id")
            .into_response();
    };
    let Some(device_id) = audit_device_id(&presented) else {
        return unknown_device(&presented).into_response();
    };
    // A journal cursor is address-shaped: an id this workspace does not hold - another
    // workspace's row or none at all - gets the same 404 and no rows; the registry is keyed by
    // (owner, id), so there is nothing here to tell the two apart.
    if let Err(error) = owned_address(&app, &device_id, WS_AUDIT_DENIED) {
        return error.into_response();
    }
    let from = match journal_day_moment(
        query.from.as_deref(),
        "from",
        "invalid_day_from",
        "?from= is the day's first moment, in Unix milliseconds",
    ) {
        Ok(from) => from,
        Err(error) => return error.into_response(),
    };
    let to = match journal_day_moment(
        query.to.as_deref(),
        "to",
        "invalid_day_to",
        "?to= is the moment after the day, in Unix milliseconds",
    ) {
        Ok(to) => to,
        Err(error) => return error.into_response(),
    };
    if to <= from {
        return ApiError::bad_request("invalid_day_range")
            .saying("to must be after from: the range is half-open, [from, to)")
            .into_response();
    }
    if to - from > MAX_DAY_SPAN_MS {
        return ApiError::bad_request("invalid_day_span")
            .saying(format!(
                "the range must be no more than {} hours apart",
                MAX_DAY_SPAN_MS / 3_600_000
            ))
            .into_response();
    }

    let outcome = read_journal_day(&app, &device_id, from, to).await;
    let mut view = JournalDayView {
        device: device_id.clone(),
        journal: false,
        day_start_ms: from,
        day_end_ms: to,
        oldest_seq: 0,
        oldest_ts: None,
        last_seq: 0,
        scanned: 0,
        more: false,
        calls: DayCalls::zero(),
        // The moment the answer was built, on the console's clock: it dates the read, not the calls
        // the machine counted.
        read_at_ms: (app.now)(),
        unknown: false,
        reason: None,
    };
    match outcome {
        Ok(day) => {
            view.journal = day.journal;
            view.day_start_ms = day.day_start_ms;
            view.day_end_ms = day.day_end_ms;
            view.oldest_seq = day.oldest_seq;
            view.oldest_ts = day.oldest_ts;
            view.last_seq = day.last_seq;
            view.scanned = day.scanned;
            view.more = day.more;
            view.calls = day.calls;
        }
        Err(JournalUnreadable::Transport(error)) => {
            return error.refusal(&app, &device_id).into_response();
        }
        Err(JournalUnreadable::Refused(response)) => return *response,
        // A machine that answered but could not answer THIS question leaves the day unanswered. The
        // page draws no claim about a day it could not read, and never a zero it did not measure.
        Err(JournalUnreadable::Unanswered(reason)) => {
            view.unknown = true;
            view.reason = Some(reason);
        }
    }
    Json(view).into_response()
}

/// One day as `/journal/day` serves it: the fixed wire contract the page reads.
///
/// `device` is the canonical id, and `read_at_ms` is the console's clock when the answer was built.
/// `scanned` and `more` are the read's bounds, so a page can say "at least" when the machine's scan
/// was cut rather than print a precise number the machine did not prove.
#[derive(serde::Serialize)]
struct JournalDayView {
    device: String,
    journal: bool,
    day_start_ms: u64,
    day_end_ms: u64,
    oldest_seq: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    oldest_ts: Option<String>,
    last_seq: u64,
    scanned: u64,
    more: bool,
    calls: DayCalls,
    read_at_ms: u64,
    unknown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// One door's count inside a day: the calls that finished and how many of them failed.
#[derive(serde::Serialize, Clone, Copy)]
struct DayCallCount {
    calls: u64,
    failed: u64,
}

/// The five doors a journal row can name; an unrecognized door is `unknown`.
#[derive(serde::Serialize)]
struct DayCalls {
    console: DayCallCount,
    panel: DayCallCount,
    mesh: DayCallCount,
    loopback: DayCallCount,
    unknown: DayCallCount,
}

impl DayCalls {
    fn zero() -> Self {
        let zero = DayCallCount {
            calls: 0,
            failed: 0,
        };
        Self {
            console: zero,
            panel: zero,
            mesh: zero,
            loopback: zero,
            unknown: zero,
        }
    }
}

/// The device's own day, already relayed field by field.
struct JournalDayFacts {
    journal: bool,
    day_start_ms: u64,
    day_end_ms: u64,
    oldest_seq: u64,
    oldest_ts: Option<String>,
    last_seq: u64,
    scanned: u64,
    more: bool,
    calls: DayCalls,
}

/// One window as `/journal/read` serves it: the fixed wire contract the page reads.
///
/// `device` is the canonical id, not the one the caller presented, so the page's own key matches the
/// audit lines' `device_id`. `read_at_ms` is the console's clock when the answer was built.
#[derive(serde::Serialize)]
struct JournalReadView {
    device: String,
    journal: bool,
    oldest_seq: u64,
    last_seq: u64,
    rows: Vec<MachineRow>,
    more: bool,
    read_at_ms: u64,
    unknown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

/// One row of the machine's record, as the page draws it: a summary, never a payload.
///
/// Every optional field is omitted rather than defaulted when the device did not send the type the
/// contract names, because a page reading `ok` as a boolean or `seq` as a number must never be handed
/// a string or a blank. `payload_bytes` says how much the row's payload held — the only fact about a
/// payload this route relays.
#[derive(serde::Serialize)]
struct MachineRow {
    seq: u64,
    #[serde(rename = "type")]
    kind: String,
    ts: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    trace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    door: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload_bytes: Option<u64>,
}

/// The device's own window, already relayed field by field.
struct JournalFacts {
    journal: bool,
    oldest_seq: u64,
    last_seq: u64,
    rows: Vec<MachineRow>,
    more: bool,
}

/// Why a window has no facts: the machine could not be reached, or answered something else.
enum JournalUnreadable {
    /// The machine could not be asked. This is a link failure, not an answer: it is refused with the
    /// same 503/504 sentence every other per-device read uses, so one silence reads one way.
    Transport(LiveToolsError),
    /// The console could not obtain the transaction the read needs; the device's own refusal is
    /// already rendered and crosses unchanged.
    Refused(Box<Response>),
    /// The device answered, and its answer is not a window: an older build that does not offer the
    /// tool, a refusal, or a result this console cannot read. The route answers 200 with `unknown`.
    Unanswered(&'static str),
}

/// Parse `?limit=`, or the 400 that names the rule it broke.
///
/// Missing means [`MAX_JOURNAL_ROWS`]: the page draws one window, and the newest page is what it
/// draws. The bound is the device's own, stated here first so the operator reads one sentence about
/// one request rather than a device refusal relayed through two layers.
fn journal_limit(text: Option<&str>) -> Result<usize, ApiError> {
    let Some(text) = text else {
        return Ok(MAX_JOURNAL_ROWS);
    };
    let invalid = || {
        ApiError::bad_request("invalid_limit").saying(format!(
            "limit must be a whole number from 1 to {MAX_JOURNAL_ROWS}; ?limit= is how many rows of \
             the machine's journal to read"
        ))
    };
    match text.parse::<usize>() {
        Ok(limit) if (1..=MAX_JOURNAL_ROWS).contains(&limit) => Ok(limit),
        _ => Err(invalid()),
    }
}

/// Parse `?before=`: the sequence of the last row the page already drew, or `None` for the newest.
///
/// A sequence number starts at one, so zero names no row; a page that asks for rows before it would
/// otherwise get an empty window that reads as "the machine recorded nothing".
fn journal_before(text: Option<&str>) -> Result<Option<u64>, ApiError> {
    let Some(text) = text else {
        return Ok(None);
    };
    match text.parse::<u64>() {
        Ok(before) if before > 0 => Ok(Some(before)),
        _ => Err(ApiError::bad_request("invalid_before").saying(
            "before must be a positive sequence number: ?before= is the seq of the last row already \
             drawn, and the answer is the older rows",
        )),
    }
}

/// Parse `?from=` or `?to=`: a whole Unix-millisecond moment, or the 400 that names the rule.
///
/// The two fields have their own error codes because a page that asked badly should learn which end
/// of the range it asked badly about. The moment is required: a day without a start is not a range.
fn journal_day_moment(
    text: Option<&str>,
    field: &str,
    code: &'static str,
    saying: &'static str,
) -> Result<u64, ApiError> {
    let sentence = format!("{field} is required: {saying}, a whole number of Unix milliseconds");
    let Some(text) = text else {
        return Err(ApiError::bad_request(code).saying(sentence));
    };
    text.parse::<u64>()
        .map_err(|_| ApiError::bad_request(code).saying(sentence))
}

/// Ask the machine's `journal.read` for one window: the row count, and the exclusive cursor when the
/// page is paging older than a row it already drew.
async fn read_journal_rows(
    app: &AppState,
    device_id: &str,
    before: Option<u64>,
    limit: usize,
) -> Result<JournalFacts, JournalUnreadable> {
    let mut arguments = json!({ "limit": limit });
    if let Some(before) = before {
        arguments["before_seq"] = json!(before);
    }
    let body = ask_journal(app, device_id, "journal.read", arguments).await?;
    journal_facts(&body).ok_or(JournalUnreadable::Unanswered("malformed"))
}

/// Ask the machine's `journal.day` for the day's per-door counts.
async fn read_journal_day(
    app: &AppState,
    device_id: &str,
    from: u64,
    to: u64,
) -> Result<JournalDayFacts, JournalUnreadable> {
    let body = ask_journal(
        app,
        device_id,
        "journal.day",
        json!({ "day_start_ms": from, "day_end_ms": to }),
    )
    .await?;
    journal_day_facts(&body).ok_or(JournalUnreadable::Unanswered("malformed"))
}

/// Ask one of the journal's read tools over the machine's channel, under the operator's own scope.
///
/// Not through [`proxy_reply`]: that path is the operator's proxied call, and it writes the audit
/// line and the live event these reads must not write. The frame is built here, with a minted trace
/// so the machine's journal pair for it is recognised by the relay and not drawn twice.
async fn ask_journal(
    app: &AppState,
    device_id: &str,
    tool: &'static str,
    arguments: Value,
) -> Result<Value, JournalUnreadable> {
    // A registered but disconnected device is offline now; asking the channel would wait out the
    // reconnect bound before saying the same thing.
    if !app
        .channels
        .online_for(&app.principal().workspace, device_id)
    {
        return Err(JournalUnreadable::Transport(LiveToolsError::Unavailable));
    }

    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": tool, "arguments": arguments },
    });
    let reply = match journal_exchange(app, device_id, request).await {
        Ok(reply) => reply,
        Err(error) => return Err(journal_txn_failure(error)),
    };

    let Reply::Result(_) = reply else {
        // A JSON-RPC error is the device's answer. It is how a build that predates the tool says so,
        // and the page must read that as unknown rather than as a machine that recorded nothing.
        return Err(JournalUnreadable::Unanswered(journal_refusal(&reply, tool)));
    };
    // MCP carries a tool-level failure inside a successful exchange: a result with `isError: true`
    // and the reason in its text. That is a refusal, not a body this console failed to parse, and
    // the text is a sentence rather than the document.
    if tool_result(&reply)
        .and_then(|result| result.get("isError"))
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Err(JournalUnreadable::Unanswered("refused"));
    }
    let text = tool_text(&reply).ok_or(JournalUnreadable::Unanswered("malformed"))?;
    serde_json::from_str(text).map_err(|_| JournalUnreadable::Unanswered("malformed"))
}

fn journal_refusal(reply: &Reply, tool: &str) -> &'static str {
    let names_a_missing_tool = error_message(reply).is_some_and(|message| {
        let message = message.to_ascii_lowercase();
        message.contains(&tool.to_ascii_lowercase())
            && (message.contains("unknown tool") || message.contains("no such tool"))
    });
    if error_code(reply) == Some(-32601) || names_a_missing_tool {
        "unknown_tool"
    } else {
        "refused"
    }
}

/// The device's day, field by field, or `None` when the answer is not the shape the route serves.
///
/// Every field is required: a missing `calls` would otherwise become five zeros and the page would
/// print a precise day the machine never measured. `oldest_ts` is optional because a journal that
/// retained nothing has no oldest moment to name.
fn journal_day_facts(body: &Value) -> Option<JournalDayFacts> {
    Some(JournalDayFacts {
        journal: body.get("journal")?.as_bool()?,
        day_start_ms: body.get("day_start_ms")?.as_u64()?,
        day_end_ms: body.get("day_end_ms")?.as_u64()?,
        oldest_seq: body.get("oldest_seq")?.as_u64()?,
        oldest_ts: body
            .get("oldest_ts")
            .and_then(Value::as_str)
            .map(str::to_owned),
        last_seq: body.get("last_seq")?.as_u64()?,
        scanned: body.get("scanned")?.as_u64()?,
        more: body.get("more")?.as_bool()?,
        calls: day_calls(body.get("calls")?)?,
    })
}

/// The five doors' counts, each one a pair of whole numbers.
fn day_calls(value: &Value) -> Option<DayCalls> {
    let count = |door: &str| -> Option<DayCallCount> {
        let entry = value.get(door)?;
        Some(DayCallCount {
            calls: entry.get("calls")?.as_u64()?,
            failed: entry.get("failed")?.as_u64()?,
        })
    };
    Some(DayCalls {
        console: count("console")?,
        panel: count("panel")?,
        mesh: count("mesh")?,
        loopback: count("loopback")?,
        unknown: count("unknown")?,
    })
}

/// The window object inside a `tools/call` answer's first text item, when it is one.
///
/// The four envelope facts are required, because a missing `rows` would otherwise become an empty
/// window and the page would draw that answer as a machine with nothing retained. The rows inside it
/// are read one field at a time: each field is copied only when it has the type the contract names,
/// and a row with no `seq`, `ts` or `type` is dropped rather than drawn as blanks.
fn journal_facts(body: &Value) -> Option<JournalFacts> {
    let rows = body
        .get("rows")?
        .as_array()?
        .iter()
        .filter_map(machine_row)
        .collect();
    Some(JournalFacts {
        journal: body.get("journal")?.as_bool()?,
        oldest_seq: body.get("oldest_seq")?.as_u64()?,
        last_seq: body.get("last_seq")?.as_u64()?,
        rows,
        more: body.get("more")?.as_bool()?,
    })
}

/// One row of the machine's record, field by field, or `None` when it lacks its own identity.
fn machine_row(row: &Value) -> Option<MachineRow> {
    Some(MachineRow {
        seq: row.get("seq")?.as_u64()?,
        ts: row.get("ts")?.as_str()?.to_owned(),
        kind: row.get("type")?.as_str()?.to_owned(),
        trace: row.get("trace").and_then(Value::as_str).map(str::to_owned),
        tool: row.get("tool").and_then(Value::as_str).map(str::to_owned),
        ok: row.get("ok").and_then(Value::as_bool),
        reason: row.get("reason").and_then(Value::as_str).map(str::to_owned),
        door: row.get("door").and_then(Value::as_str).map(str::to_owned),
        payload_bytes: row.get("payload_bytes").and_then(Value::as_u64),
    })
}

/// `GET /activity/shot/:device/:id`: one remembered screen capture, exactly as the device sent it.
///
/// The event's `evidence.shot` names this path, and the operator's session is the gate: the image is
/// their own screen, so an unauthenticated read gets no bytes. An id that was never stored, has been
/// evicted, or belongs to another device is a JSON 404 — a page can say "this frame is gone" instead
/// of drawing a broken image.
async fn activity_shot(
    State(app): State<AppState>,
    _: OperatorSession,
    Path((device_id, image_id)): Path<(String, String)>,
) -> Response {
    // The id in the path is a guess, not a credential: only the owning workspace may resolve it.
    if let Err(error) = app.device_for(&app.principal(), &device_id, WS_CAPTURE_DENIED) {
        return error.into_response();
    }
    match app
        .captures
        .get_for(&device_id, &image_id, &app.principal().workspace)
    {
        Some(png) => (
            [
                (
                    header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("image/png"),
                ),
                (
                    header::CACHE_CONTROL,
                    axum::http::HeaderValue::from_static("private, max-age=60"),
                ),
            ],
            axum::body::Bytes::copy_from_slice(&png),
        )
            .into_response(),
        None => ApiError::not_found("shot_not_found").into_response(),
    }
}

/// `GET /denials`: unauthenticated refusals, newest first, one JSON line each.
///
/// Operator-only and read-only. The log's write path keeps its rate limit, cap and rotation; this
/// reads it under the same append lock, so a concurrent write is not torn.
async fn list_denials(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<LogQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(app.denials.newest(log_limit(query.limit)?).await))
}

/// Lock a mutex, ignoring poisoning: a panic in one handler must not stop the process from serving
/// the rest, and every value guarded here is replaced rather than repaired.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn system_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The workspace write guard is a role AND a workspace check, driven through the real guard
    /// and the real audit: a member or operator of this workspace and an admin of another are all
    /// refused `workspace_policy_denied`, and each refusal is a `denied` audit row.
    #[tokio::test]
    async fn a_non_admin_workspace_write_is_refused_and_audited() {
        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        assert!(
            require_admin(&app, &Principal::admin(here)).await.is_ok(),
            "this workspace's admin may write"
        );

        for principal in [
            Principal::member(here),
            Principal::operator(here),
            Principal::admin(Workspace::fixture(0x22).id),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = require_admin(&app, &principal)
                .await
                .expect_err("only this workspace's admin may write");
            assert_eq!(refusal.code, "workspace_policy_denied");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(4).await;
        assert_eq!(rows.len(), 4, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "workspace_policy_denied");
        }
    }

    /// The service guard is the lower rung: an operator may call, a member may not, and a foreign
    /// operator is refused by workspace first. Its refusal is audited like the admin guard's.
    #[tokio::test]
    async fn an_operator_calls_services_but_a_member_is_refused_and_audited() {
        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();

        for principal in [Principal::operator(here), Principal::admin(here)] {
            assert!(
                require_operator(&app, &principal).await.is_ok(),
                "{principal:?} may call"
            );
        }
        for principal in [
            Principal::member(here),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = require_operator(&app, &principal)
                .await
                .expect_err("a member and a foreign operator may not call");
            assert_eq!(refusal.code, "operator_required");
            assert_eq!(refusal.status, StatusCode::FORBIDDEN);
        }

        let rows = app.audit.newest(2).await;
        assert_eq!(rows.len(), 2, "one denied row per refusal: {rows:?}");
        for row in rows {
            assert_eq!(row["kind"], "denied");
            assert_eq!(row["detail"], "operator_required");
        }
    }

    /// A token's role claim is its ceiling at the MCP door: a member token is refused with its own
    /// detail, while operator, admin and legacy (no claim) tokens are admitted as before.
    #[tokio::test]
    async fn a_member_token_cannot_call_a_service_but_operator_and_legacy_tokens_can() {
        use crate::tokens::{Draft, TokenScope};

        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let mint = |role: Option<Role>| {
            let draft = Draft {
                name: "door".to_owned(),
                scope: TokenScope::Device("ab".repeat(32)),
                tools: vec!["files.read".to_owned()],
                advertised_tools: std::collections::BTreeSet::new(),
                allow_destructive: false,
                expires_in_s: None,
                grant_epoch: None,
                role,
            };
            lock(&app.tokens)
                .create_for(draft, |_| true, 1_000, &here)
                .expect("a token is minted")
                .1
        };

        let member = mint(Some(Role::Member));
        assert!(
            matches!(
                live_token(&app, &member),
                Err(TokenRefusal::Unauthenticated("member_api_token"))
            ),
            "a member token may not call a service"
        );

        for secret in [
            mint(Some(Role::Operator)),
            mint(Some(Role::Admin)),
            mint(None),
        ] {
            assert!(
                live_token(&app, &secret).is_ok(),
                "an operator, admin or legacy token calls"
            );
        }
    }

    /// A session's stored role is what its verified principal carries: no route can widen it.
    #[tokio::test]
    async fn a_session_role_reaches_the_principal() {
        let console = super::ops_http_tests::real_console();
        let app = console.inner.clone();
        let here = app.workspace_id();
        let secret = [0x5a; 32];
        let headers: HeaderMap = [(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {}", hex::encode(&secret)))
                .expect("a header value"),
        )]
        .into_iter()
        .collect();

        for role in [Role::Member, Role::Operator, Role::Admin] {
            {
                let mut sessions = lock(&app.sessions);
                sessions.clear();
                sessions.push(Session {
                    token_hash: hash_of(&secret),
                    expires_at_ms: 2_000,
                    csrf: [0; 32],
                    workspace: here,
                    role,
                    principal: PrincipalId::OWNER,
                });
            }
            assert_eq!(
                app.operator_from(&headers, None, None)
                    .expect("a session")
                    .role,
                role,
                "the session's role is the principal's role"
            );
        }
    }

    /// **A TYPED PATH LANDS ON THE PAGE IT NAMES; AN API PATH STAYS A 404** (the hundred-and-forty-fourth list). Measured
    /// live 2026-11-12: `GET /activity` answered 404 with an empty body, because this console routes in the hash.
    #[tokio::test]
    async fn a_typed_path_lands_on_its_page_and_an_api_path_stays_a_404() {
        use axum::http::{StatusCode, Uri};

        let typed = not_found(Uri::from_static("/activity")).await;
        assert_eq!(typed.status(), StatusCode::SEE_OTHER);
        assert_eq!(typed.headers().get("location").unwrap(), "/#activity");

        // A nested destination keeps its whole path; nothing is guessed away.
        let nested = not_found(Uri::from_static("/device/abc")).await;
        assert_eq!(nested.headers().get("location").unwrap(), "/#device/abc");

        // The API, the transport and files keep the honest answer.
        for path in [
            "/api/nope",
            "/mcp",
            "/fleet/x/y",
            "/files/a.png",
            "/activity/shot/d/1",
        ] {
            let answer = not_found(Uri::from_static(path)).await;
            assert_eq!(answer.status(), StatusCode::NOT_FOUND, "{path}");
        }
    }

    /// A parked call's wait follows the argument the client sent; everything else leaves the
    /// general bound in charge.
    #[test]
    fn a_parked_call_waits_for_its_own_bound_and_other_tools_do_not() {
        let call = |name: &str, arguments: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": { "name": name, "arguments": arguments }
            })
        };

        // Absent timeout_ms: the device's default 60 s plus the grace.
        assert_eq!(
            call_wait(&call("runs.exec", json!({"command": "ver"}))),
            Some(Duration::from_secs(65))
        );
        // A requested timeout is honoured, so a 45 s run is not cut at 30 s.
        assert_eq!(
            call_wait(&call(
                "runs.exec",
                json!({"command": "ver", "timeout_ms": 45_000})
            )),
            Some(Duration::from_secs(50))
        );
        // A ten-minute run is NOT waited for end to end: the proxy in front of the console gives up
        // at about a hundred seconds, so the console answers first and the run is collected later.
        assert_eq!(
            call_wait(&call(
                "runs.exec",
                json!({"command": "ver", "timeout_ms": 86_400_000})
            )),
            Some(RUNS_MAX_PROXY_WAIT)
        );
        assert!(
            RUNS_MAX_PROXY_WAIT < Duration::from_secs(100),
            "the bound must sit under the proxy's ceiling"
        );
        // **A READ'S WAIT IS THE DEVICE'S WAIT.** A 1.5 s long poll is not cut at the console's
        // general 30 s bound, and a 30 s one (the device's cap) gets the grace that keeps the
        // console from racing the device's own deadline.
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 1_500})
            )),
            Some(Duration::from_millis(11_500))
        );
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 30_000})
            )),
            Some(Duration::from_secs(40))
        );
        // The device clamps a larger wait to 30 s, so the console's bound must not grow past it.
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 86_400_000})
            )),
            Some(Duration::from_secs(40))
        );
        // No wait (or a malformed one) is not a long poll: the general bound stays in charge.
        assert_eq!(
            call_wait(&call("terminal.read", json!({"id": "session-1"}))),
            None
        );
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": 0})
            )),
            None
        );
        assert_eq!(
            call_wait(&call(
                "terminal.read",
                json!({"id": "session-1", "wait_ms": "1000"})
            )),
            None
        );
        // Anything that is not a run or a read, or is malformed, leaves the general bound alone.
        assert_eq!(call_wait(&call("memory.list", json!({}))), None);
        assert_eq!(
            call_wait(&json!({"method": "initialize", "params": {}})),
            None
        );
        assert_eq!(
            call_wait(&json!({"method": "tools/call", "params": {"name": "runs.exec"}})),
            Some(Duration::from_secs(65))
        );
    }

    #[test]
    fn a_tool_call_is_recognized_only_for_tools_call() {
        let call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "files.read", "arguments": {} },
        });
        assert_eq!(requested_tool(&call), Ok(Some("files.read")));

        let other = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        assert_eq!(requested_tool(&other), Ok(None));

        let missing = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "arguments": {} },
        });
        assert_eq!(requested_tool(&missing), Err(()));

        let empty = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "" },
        });
        assert_eq!(requested_tool(&empty), Err(()));
    }

    #[test]
    fn a_screen_capture_is_read_from_a_text_item_or_an_image_item() {
        // The device's own tool answers a text item holding JSON; an MCP image item is the protocol's
        // other shape. Both carry the same base64, and neither is decoded until the capture store
        // checks the PNG signature.
        let text = Reply::Result(json!({
            "content": [{
                "type": "text",
                "text": json!({ "format": "png", "data": "QUJD", "width": 1, "height": 1 })
                    .to_string(),
            }],
            "isError": false,
        }));
        assert_eq!(screen_png(&text).as_deref(), Some("QUJD"));

        let image = Reply::Result(json!({
            "content": [{ "type": "image", "data": "QUJD", "mimeType": "image/png" }],
        }));
        assert_eq!(screen_png(&image).as_deref(), Some("QUJD"));

        let nested = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "content": [{ "type": "image", "data": "QUJD" }] },
        }));
        assert_eq!(screen_png(&nested).as_deref(), Some("QUJD"));

        assert_eq!(screen_png(&Reply::Error(json!({ "error": {} }))), None);
        let failed = Reply::Result(json!({
            "content": [{ "type": "image", "data": "QUJD" }],
            "isError": true,
        }));
        assert_eq!(screen_png(&failed), None);
    }

    #[tokio::test]
    async fn tool_outcomes_pre_send_proof_is_explicit_and_unknown_outcomes_have_none() {
        for (error, expected) in [
            (RequestError::Offline, Some("not_sent")),
            (RequestError::Busy, Some("not_sent")),
            (RequestError::Disconnected, None),
            (RequestError::SendTimeout, None),
            (RequestError::ReplyTimeout, None),
        ] {
            let response = failure_for(error, LinkState::Reconnecting, 1_000).into_response();
            let bytes = axum::body::to_bytes(response.into_body(), 4096)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                body.get("delivery").and_then(Value::as_str),
                expected,
                "{body}"
            );
        }
    }

    #[test]
    fn tool_outcomes_structured_failed_run_keeps_detail_and_bounded_evidence() {
        let run = json!({
            "id": "run-failed", "exit_code": 7, "timed_out": false, "duration_ms": 19,
            "stdout": "current partial output", "stderr": "current failure details",
            "truncated": false, "history_recorded": true
        });
        let reply = Reply::Result(json!({ "jsonrpc": "2.0", "id": 1, "result": {
            "isError": true,
            "content": [{ "type": "text", "text": "runs.exec: run run-failed exited 7" }],
            "structuredContent": run
        }}));
        assert_eq!(run_body(&reply), Some(run.clone()));
        assert_eq!(
            run_detail(&reply).as_deref(),
            Some("run run-failed exited 7 in 19 ms")
        );
        assert!(tool_failure(&reply, Some("runs.exec")).is_some());
        let evidence = run_evidence(&reply).expect("a completed failure still has output evidence");
        assert_eq!(evidence.exit_code, Some(7));
        assert_eq!(evidence.timed_out, Some(false));
        assert_eq!(
            evidence.tail.as_deref(),
            Some("current partial output\ncurrent failure details")
        );

        let tail = format!("{}last", "界".repeat(1700));
        let reply = Reply::Result(json!({ "result": {
            "isError": true, "content": [{ "type": "text", "text": "the command timed out" }],
            "structuredContent": { "stdout": tail, "stderr": "", "exit_code": null, "timed_out": true }
        }}));
        let evidence = run_evidence(&reply).unwrap();
        let output = evidence.tail.unwrap();
        assert_eq!(
            output.chars().count(),
            1601,
            "ellipsis plus 1600 retained characters"
        );
        assert!(output.ends_with("last"));
        assert_eq!(evidence.timed_out, Some(true));
    }

    #[test]
    fn tool_outcomes_structured_run_wins_and_invalid_shapes_keep_legacy_compatibility() {
        let legacy =
            r#"{"id":"legacy","exit_code":0,"timed_out":false,"stdout":"old","stderr":""}"#;
        let current = json!({ "id": "current", "exit_code": 9, "timed_out": false, "stdout": "new", "stderr": "" });
        let result = |data: Value| {
            Reply::Result(
                json!({ "content": [{ "type": "text", "text": legacy }], "structuredContent": data }),
            )
        };
        assert_eq!(run_body(&result(current.clone())), Some(current));
        assert_eq!(
            run_evidence(&result(json!([]))).unwrap().tail.as_deref(),
            Some("old")
        );
        assert_eq!(run_body(&result(Value::Null)).unwrap()["id"], "legacy");
        let refusal = Reply::Result(json!({ "result": { "isError": true,
            "content": [{ "type": "text", "text": "run not started" }], "structuredContent": [1, 2] } }));
        assert!(run_body(&refusal).is_none());
        assert!(run_evidence(&refusal).is_none());
    }

    #[test]
    fn transport_failures_map_to_the_status_contract() {
        let now = 1_000_000_000_000;
        let offline = failure_for(
            RequestError::Offline,
            LinkState::NotConnected {
                since_ms: Some(now - 5 * 3_600_000),
            },
            now,
        );
        assert_eq!(offline.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(offline.error.code, "device not connected");
        assert_eq!(offline.error.retry_after_ms, None);

        let reconnecting = failure_for(RequestError::Offline, LinkState::Reconnecting, now);
        assert_eq!(reconnecting.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(reconnecting.error.code, "device reconnecting");
        assert_eq!(reconnecting.error.retry_after_ms, Some(1_000));

        let disconnected = failure_for(RequestError::Disconnected, LinkState::Reconnecting, now);
        assert_eq!(disconnected.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(disconnected.error.retry_after_ms, None);

        let busy = failure_for(RequestError::Busy, LinkState::Reconnecting, now);
        assert_eq!(busy.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(busy.error.code, "device busy");
        assert_eq!(busy.error.retry_after_ms, Some(250));

        let send_timeout = failure_for(RequestError::SendTimeout, LinkState::Reconnecting, now);
        assert_eq!(send_timeout.status(), StatusCode::GATEWAY_TIMEOUT);
        assert_eq!(send_timeout.error.retry_after_ms, None);
    }

    #[test]
    fn only_retryable_failures_carry_a_retry_after_header() {
        let now = 1_000_000_000_000;
        for error in [RequestError::Offline, RequestError::Busy] {
            let response = failure_for(error, LinkState::Reconnecting, now).into_response();
            assert!(
                response.headers().contains_key(header::RETRY_AFTER),
                "a safe retry names its delay"
            );
        }
        for error in [
            RequestError::Disconnected,
            RequestError::SendTimeout,
            RequestError::ReplyTimeout,
        ] {
            let response = failure_for(error, LinkState::Reconnecting, now).into_response();
            assert!(
                !response.headers().contains_key(header::RETRY_AFTER),
                "an unknown or timed-out outcome must not invite a blind retry"
            );
        }
        // A long silence has no retry promise: the age is the answer, not a delay.
        let offline = failure_for(
            RequestError::Offline,
            LinkState::NotConnected {
                since_ms: Some(now - 5 * 3_600_000),
            },
            now,
        );
        assert!(!offline
            .into_response()
            .headers()
            .contains_key(header::RETRY_AFTER));
    }

    #[test]
    fn the_link_sentence_has_one_state_and_the_age_of_the_last_frame() {
        let now = 1_000_000_000_000;
        let reconnecting = LinkRefusal::from_state(LinkState::Reconnecting, now);
        assert_eq!(
            reconnecting.message,
            "this machine is reconnecting; try again in a moment"
        );
        assert_eq!(reconnecting.detail, "device reconnecting");

        let away = LinkRefusal::from_state(
            LinkState::NotConnected {
                since_ms: Some(now - ((5 * 60 + 21) * 60_000)),
            },
            now,
        );
        assert_eq!(
            away.message,
            "this machine is not connected since 5h 21m ago; connect it, then try again"
        );
        assert_eq!(away.detail, "device not connected");
        assert_eq!(away.retry_after_ms, None);

        let never = LinkRefusal::from_state(LinkState::NotConnected { since_ms: None }, now);
        assert_eq!(
            never.message,
            "this machine is not connected; the console has not heard from it since it started. \
             Connect it, then try again"
        );
    }

    #[test]
    fn an_age_is_written_in_the_fleet_units() {
        assert_eq!(age_sentence(15_000), "15s");
        assert_eq!(age_sentence(7 * 60_000), "7m");
        assert_eq!(age_sentence((60 + 49) * 60_000), "1h 49m");
        assert_eq!(age_sentence(2 * 3_600_000), "2h");
        assert_eq!(age_sentence((24 + 5) * 3_600_000), "1d 5h");
    }

    fn device(id: &str, name: Option<&str>) -> DeviceRef {
        DeviceRef {
            id: id.to_owned(),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn a_device_name_resolves_only_within_the_scope() {
        let fleet = vec![
            device("a", Some("ALPHA")),
            device("b", Some("BETA")),
            device("c", Some("GAMMA")),
        ];
        let allowed = vec!["a".to_string(), "b".to_string()];
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "b", &[]),
            DeviceResolution::Resolved("b".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "BETA", &[]),
            DeviceResolution::Resolved("b".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "GAMMA", &[]),
            DeviceResolution::OutOfScope
        );
        assert_eq!(
            resolve_aggregate_device(&allowed, &fleet[..2], &fleet, "nope", &[]),
            DeviceResolution::Unknown
        );
    }

    #[test]
    fn an_unknown_machine_is_not_a_scope_refusal() {
        let fleet = vec![device("a", Some("ALPHA"))];
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet, &fleet, "deadbeef", &[]),
            DeviceResolution::Unknown
        );
        // A machine that exists outside the token is the scope's refusal, not a typo.
        let fleet = vec![device("a", Some("ALPHA")), device("b", Some("BETA"))];
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet[..1], &fleet, "BETA", &[]),
            DeviceResolution::OutOfScope
        );
    }

    #[test]
    fn a_shared_device_name_is_ambiguous() {
        let fleet = vec![device("a", Some("SAME")), device("b", Some("SAME"))];
        assert_eq!(
            resolve_aggregate_device(&["a".into(), "b".into()], &fleet, &fleet, "SAME", &[]),
            DeviceResolution::Ambiguous
        );
        // The same name outside the scope is not a match at all.
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet[..1], &fleet, "SAME", &[]),
            DeviceResolution::Resolved("a".to_owned())
        );
    }

    /// A service name is a routing hint only after ids and device names: one in-scope device that
    /// registered it is the answer, and none stays the unknown-device refusal.
    #[test]
    fn a_service_name_routes_to_the_one_machine_offering_it() {
        let fleet = vec![device("a", Some("ALPHA")), device("b", None)];
        let offering = vec![fleet[1].clone()];

        assert_eq!(
            resolve_aggregate_device(
                &["a".into(), "b".into()],
                &fleet,
                &fleet,
                "files",
                &offering
            ),
            DeviceResolution::Resolved("b".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&["a".into(), "b".into()], &fleet, &fleet, "files", &[]),
            DeviceResolution::Unknown,
            "no machine registered it, so it is the unknown-device refusal"
        );
        // An explicit id or device name wins over a service with the same spelling.
        assert_eq!(
            resolve_aggregate_device(&["a".into(), "b".into()], &fleet, &fleet, "a", &offering),
            DeviceResolution::Resolved("a".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(
                &["a".into(), "b".into()],
                &fleet,
                &fleet,
                "ALPHA",
                &offering
            ),
            DeviceResolution::Resolved("a".to_owned())
        );
    }

    /// Several machines offering one service are never resolved by order: the candidates are
    /// carried back so the refusal can name them, and the sentence stays bounded.
    #[test]
    fn a_service_offered_by_several_machines_is_ambiguous_and_bounded() {
        let fleet: Vec<DeviceRef> = (0..12)
            .map(|index| device(&format!("d{index:02}"), None))
            .collect();
        let offering = fleet.clone();

        let DeviceResolution::AmbiguousService(candidates) =
            resolve_aggregate_device(&[], &fleet, &fleet, "files", &offering)
        else {
            panic!("twelve machines offering one name is ambiguous");
        };
        assert_eq!(candidates.len(), 12);
        let listed = crate::mcp::device_list_bounded(&candidates);
        assert!(listed.contains("d00") && listed.contains("d09"), "{listed}");
        assert!(
            !listed.contains("d10") && listed.contains("and 2 more"),
            "the list is capped and the rest counted: {listed}"
        );
    }

    #[test]
    fn a_device_argument_without_the_marker_stays_the_legacy_path() {
        assert_eq!(aggregate_service_uri("files"), Ok(None));
        assert_eq!(aggregate_service_uri("ALPHA"), Ok(None));
        assert_eq!(aggregate_service_uri(&"ab".repeat(32)), Ok(None));
    }

    #[test]
    fn a_device_argument_with_the_marker_is_a_uri_or_a_refusal() {
        let mcp = aggregate_service_uri("mcp://files")
            .expect("parses")
            .expect("a URI");
        assert_eq!(mcp.scheme(), UriScheme::Mcp);
        assert_eq!(mcp.authority().as_str(), "files");
        let panel = aggregate_service_uri("panel://deadbeef")
            .expect("parses")
            .expect("a URI");
        assert_eq!(panel.scheme(), UriScheme::Panel);

        assert_eq!(
            aggregate_service_uri("http://files"),
            Err(ServiceUriError::UnknownScheme {
                scheme: "http".to_owned()
            })
        );
        assert_eq!(
            aggregate_service_uri("mcp://"),
            Err(ServiceUriError::MissingAuthority)
        );
        assert_eq!(
            aggregate_service_uri("mcp://files/read"),
            Err(ServiceUriError::ReservedPart { part: '/' })
        );
    }

    #[test]
    fn a_service_uri_resolves_only_the_holders() {
        assert_eq!(resolve_service_uri(&[]), DeviceResolution::Unknown);
        let one = vec![device("a", None)];
        assert_eq!(
            resolve_service_uri(&one),
            DeviceResolution::Resolved("a".to_owned())
        );
        let two = vec![device("a", None), device("b", None)];
        assert_eq!(
            resolve_service_uri(&two),
            DeviceResolution::AmbiguousService(two.clone())
        );
    }

    #[test]
    fn a_uri_refusal_carries_the_versioned_service_ref() {
        let uri = ServiceUri::parse("mcp://files").expect("parses");
        assert_eq!(
            with_service_ref(json!({ "device": "mcp://files" }), Some(&uri)),
            json!({
                "device": "mcp://files",
                "service": { "v": 1, "scheme": "mcp", "name": "files" }
            })
        );
        // A bare argument's data is unchanged: no member is invented for it.
        assert_eq!(
            with_service_ref(json!({ "device": "files" }), None),
            json!({ "device": "files" })
        );
    }

    #[test]
    fn the_aggregate_strips_the_device_before_forwarding() {
        let mut request = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "files.read", "arguments": {"path": "C:\\x", "device": "a"}}});
        assert_eq!(
            take_aggregate_device(&mut request),
            AggregateDeviceArgument::Named("a".to_owned())
        );
        assert!(request["params"]["arguments"].get("device").is_none());
        assert_eq!(request["params"]["arguments"]["path"], json!("C:\\x"));
    }

    #[test]
    fn a_malformed_device_is_refused_and_an_absent_one_is_told_apart() {
        let mut request = json!({"method": "tools/call", "params": {"name": "x"}});
        assert_eq!(
            take_aggregate_device(&mut request),
            AggregateDeviceArgument::Absent
        );
        let mut request = json!({"method": "tools/call", "params": {"name": "x", "arguments": {}}});
        assert_eq!(
            take_aggregate_device(&mut request),
            AggregateDeviceArgument::Absent
        );
        for arguments in [json!({"device": ""}), json!({"device": 7})] {
            let mut request =
                json!({"method": "tools/call", "params": {"name": "x", "arguments": arguments}});
            assert_eq!(
                take_aggregate_device(&mut request),
                AggregateDeviceArgument::Invalid
            );
        }
    }

    #[test]
    fn an_omitted_device_defaults_only_when_one_is_in_scope() {
        let fleet = vec![device("a", Some("ALPHA")), device("b", Some("BETA"))];
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Absent, &fleet[..1]),
            Ok("a".to_owned())
        );
        let none = aggregate_call_device(AggregateDeviceArgument::Absent, &[])
            .expect_err("no device is not a default");
        assert!(none.contains("no device"), "{none}");
        assert!(none.contains("params.arguments.device"), "{none}");
        let several = aggregate_call_device(AggregateDeviceArgument::Absent, &fleet)
            .expect_err("several devices are not a default");
        assert!(several.contains("a (ALPHA)"), "{several}");
        assert!(several.contains("b (BETA)"), "{several}");
        assert!(several.contains("2 devices"), "{several}");
        // An explicit value is used exactly as sent, known or not: the existing resolution owns
        // the rest of the story.
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Named("b".to_owned()), &fleet),
            Ok("b".to_owned())
        );
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Named("nope".to_owned()), &fleet),
            Ok("nope".to_owned())
        );
        assert_eq!(
            resolve_aggregate_device(&["a".into()], &fleet[..1], &fleet, "nope", &[]),
            DeviceResolution::Unknown
        );
        // A malformed argument is still the old refusal even when a default exists.
        assert_eq!(
            aggregate_call_device(AggregateDeviceArgument::Invalid, &fleet[..1]),
            Err("invalid params: tools/call requires params.arguments.device".to_owned())
        );
    }

    #[test]
    fn a_run_records_its_outcome_in_the_audit_detail() {
        // The wire shape: the tool result is inside the device's JSON-RPC response.
        let result = |text: &str| {
            Reply::Result(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"content": [{"type": "text", "text": text}]},
            }))
        };
        assert_eq!(
            run_detail(&result(
                r#"{"id":"r-1","exit_code":0,"timed_out":false,"duration_ms":42}"#
            ))
            .as_deref(),
            Some("run r-1 exited 0 in 42 ms")
        );
        assert_eq!(
            run_detail(&result(
                r#"{"id":"r-2","exit_code":null,"timed_out":true,"duration_ms":60000}"#
            ))
            .as_deref(),
            Some("run r-2 timed out after 60000 ms")
        );
        assert_eq!(
            run_detail(&result(
                r#"{"id":"r-3","exit_code":null,"timed_out":false,"duration_ms":7}"#
            ))
            .as_deref(),
            Some("run r-3 ended without an exit code")
        );
        // The bare result is still read, for a forwarding path that does not wrap it.
        assert_eq!(
            run_detail(&Reply::Result(json!({
                "content": [{"type": "text", "text": r#"{"id":"r-4","exit_code":0}"#}],
            })))
            .as_deref(),
            Some("run r-4 exited 0")
        );
        // An error keeps the existing sentence; a reply that is not a run stays detail-less.
        assert_eq!(
            run_detail(&Reply::Error(json!({"error": {"code": -32603}}))).as_deref(),
            Some("jsonrpc error -32603")
        );
        assert_eq!(run_detail(&result("not json")), None);
    }

    /// A restart replay answers `unknown` with no exit fact. The transport still answered, so `ok`
    /// stays the transport fact; the device's verdict is the separate `unknown_result` pair.
    #[test]
    fn an_unknown_run_answer_yields_the_unknown_result_verdict() {
        let replay = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{ "type": "text", "text": r#"{"id":"r","state":"unknown","replayed":true}"# }],
                "structuredContent": { "id": "r", "state": "unknown", "replayed": true },
                "isError": false,
            },
        }));
        assert_eq!(
            run_verdict(&replay),
            Some(("unknown_result", "not confirmed"))
        );
        // An error envelope names no run body and so names no verdict either.
        assert_eq!(
            run_verdict(&Reply::Error(json!({"error": {"code": -32603}}))),
            None
        );
    }

    /// Malformed text and a string shaped like an exit are not observed facts: neither may borrow
    /// a success word from the answer. The transport's `ok` is untouched by the verdict.
    #[test]
    fn a_malformed_run_answer_is_unknown_not_success() {
        let malformed_text = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": "the command may have run" }],
                "structuredContent": { "id": "r", "state": "unknown", "replayed": true },
            },
        }));
        assert_eq!(
            run_verdict(&malformed_text),
            Some(("unknown_result", "not confirmed"))
        );
        // The device did not mark this a tool failure, so the transport's `ok` is still true while
        // the verdict says the result is unconfirmed: the two facts are deliberately independent.
        assert!(tool_failure(&malformed_text, Some("runs.exec")).is_none());

        let string_exit = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": r#"{"id":"r","exit_code":"0"}"# }],
            },
        }));
        assert_eq!(
            run_verdict(&string_exit),
            Some(("unknown_result", "not confirmed"))
        );
    }

    /// Another tool's answer never carries the run pair, not even when its text parses as JSON.
    #[test]
    fn a_non_runs_tool_answer_has_no_verdict_fields() {
        let files_read = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{ "type": "text", "text": "line one\nline two" }],
                "isError": false,
            },
        }));
        assert_eq!(run_verdict(&files_read), None);

        let structured_other = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": "ignored" }],
                "structuredContent": { "path": "/tmp/f", "lines": 2 },
            },
        }));
        assert_eq!(run_verdict(&structured_other), None);
    }

    /// An observed exit is the only success fact; its phrase is closed and bounded, never answer
    /// text. `NO_ERROR_KIND` is the sentinel the live frame turns into an absent key.
    #[test]
    fn run_verdict_maps_an_observed_exit_to_a_bounded_outcome_phrase() {
        let run = |exit: Value| {
            Reply::Result(json!({
                "result": {
                    "content": [{ "type": "text", "text": "ignored" }],
                    "structuredContent": { "id": "r", "exit_code": exit },
                },
            }))
        };
        assert_eq!(run_verdict(&run(json!(0))), Some((NO_ERROR_KIND, "exit 0")));
        assert_eq!(
            run_verdict(&run(json!(7))),
            Some(("executed_failure", "exit 7"))
        );
        // Outside the bounded phrase family the fixed spelling still names the observed fact.
        assert_eq!(
            run_verdict(&run(json!(70_000))),
            Some(("executed_failure", "exit non-zero"))
        );
        // A named state without an exit fact is never upgraded to success by its own spelling.
        let no_exit = Reply::Result(json!({
            "result": {
                "content": [{ "type": "text", "text": r#"{"id":"r","state":"succeeded"}"# }],
            },
        }));
        assert_eq!(
            run_verdict(&no_exit),
            Some(("unknown_result", "not confirmed"))
        );
    }

    #[test]
    fn a_tool_result_that_failed_is_read_from_iserror_or_the_run_exit() {
        let tool = |text: &str, is_error: bool| {
            Reply::Result(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_error,
                },
            }))
        };
        // MCP's own marker: the device says the tool refused, and its text is the reason.
        assert_eq!(
            tool_failure(
                &tool("runs.exec: program not found", true),
                Some("runs.exec")
            )
            .as_deref(),
            Some("runs.exec: program not found")
        );
        assert_eq!(
            tool_failure(&tool("files: no such file", true), Some("files.read")).as_deref(),
            Some("files: no such file")
        );
        // A run's exit code is the fact an older device still answers with.
        assert_eq!(
            tool_failure(
                &tool(
                    r#"{"id":"r-2","exit_code":2,"timed_out":false,"duration_ms":7}"#,
                    false
                ),
                Some("runs.exec")
            )
            .as_deref(),
            Some("run r-2 exited 2 in 7 ms")
        );
        assert_eq!(
            tool_failure(
                &tool(
                    r#"{"id":"r-3","exit_code":null,"timed_out":true,"duration_ms":10}"#,
                    false
                ),
                Some("runs.exec")
            )
            .as_deref(),
            Some("run r-3 timed out after 10 ms")
        );
        // Zero is the only success, and a result that is not a tool failure stays detail-less.
        assert_eq!(
            tool_failure(
                &tool(r#"{"id":"r-1","exit_code":0,"timed_out":false}"#, false),
                Some("runs.exec")
            ),
            None
        );
        assert_eq!(
            tool_failure(&tool(r#"{"content":"hi"}"#, false), Some("files.read")),
            None
        );
        // A reason is bounded like every other detail: the audit never carries a body.
        let long = "x".repeat(200);
        assert_eq!(
            tool_failure(&tool(&long, true), Some("files.read"))
                .expect("a failure")
                .chars()
                .count(),
            64
        );
    }

    /// **THE FALLBACK THE FLEET NEEDS.** A device that predates `isError` refuses a `tools/call`
    /// with a JSON-RPC error envelope. That is a refusal, not a green answer; its message is the
    /// reason and its `data` is not the audit's. A protocol error on ping/initialize/tools/list is
    /// not a tool call at all, so it is not a tool refusal.
    #[test]
    fn a_tool_call_error_envelope_is_a_refusal_with_its_bounded_message() {
        let envelope = |message: &str| {
            Reply::Error(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "error": { "code": -32603, "message": message, "data": {"detail": "SECRET DATA"} },
            }))
        };
        assert_eq!(
            tool_failure(&envelope("runs.exec: program not found"), Some("runs.exec")).as_deref(),
            Some("runs.exec: program not found")
        );
        assert_eq!(
            tool_failure(&envelope("files: no such file"), Some("files.read")).as_deref(),
            Some("files: no such file")
        );
        // Not a tool call: ping, initialize and tools/list keep their own 200 answer.
        assert_eq!(
            tool_failure(&envelope("runs.exec: program not found"), None),
            None
        );
        // The message is bounded exactly like a tool result's text.
        assert_eq!(
            tool_failure(&envelope(&"y".repeat(200)), Some("files.read"))
                .expect("a refusal")
                .chars()
                .count(),
            64
        );
        // A message-less envelope still names a refusal rather than returning None.
        assert_eq!(
            tool_failure(
                &Reply::Error(json!({"error": {"code": -32603}})),
                Some("files.read")
            )
            .as_deref(),
            Some("jsonrpc error -32603")
        );
    }

    #[test]
    fn a_run_carries_its_exit_facts_and_output_tail_as_evidence() {
        let result = |text: &str| {
            Reply::Result(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "result": {"content": [{"type": "text", "text": text}]},
            }))
        };
        let evidence = run_evidence(&result(
            r#"{"id":"r-1","exit_code":3,"timed_out":false,"stdout":"boom\n","stderr":""}"#,
        ))
        .expect("a run answer parses");
        assert_eq!(evidence.exit_code, Some(3));
        assert_eq!(evidence.timed_out, Some(false));
        assert_eq!(evidence.tail.as_deref(), Some("boom\n"));

        // A run that printed nothing is still a fact: its exit code is what the panel says.
        let quiet = run_evidence(&result(
            r#"{"id":"r-2","exit_code":null,"timed_out":true,"stdout":"","stderr":""}"#,
        ))
        .expect("a run answer parses");
        assert_eq!(quiet.exit_code, None);
        assert_eq!(quiet.timed_out, Some(true));
        assert_eq!(quiet.tail, None);

        // A device error carries no run body, and a message is bounded for one row.
        assert!(run_evidence(&Reply::Error(json!({"error": {"code": -32001}}))).is_none());
        assert_eq!(bounded_detail(&"x".repeat(100)), "x".repeat(64));
    }

    /// The live catalogue's classification: the device's advertisement plus the console's source,
    /// capability and destructive rule. Built-ins come from the registry; a plugin tool's
    /// destructive flag follows `destructiveHint` (MCP's default is destructive), and a
    /// self-reported `readOnlyHint` never downgrades it. Its namespace is the first name segment.
    #[test]
    fn the_live_catalogue_classifies_builtins_and_plugin_tools() {
        let tools = vec![
            json!({
                "name": "terminal.create",
                "description": "Start a session.",
                "inputSchema": { "type": "object", "properties": {} },
            }),
            json!({
                "name": "hello.greet",
                "description": "Greet someone.",
                "inputSchema": {
                    "type": "object",
                    "properties": { "who": { "type": "string" } },
                    "required": ["who"],
                },
                "annotations": { "destructiveHint": false },
            }),
            json!({
                "name": "hello.peek",
                "annotations": { "readOnlyHint": true, "destructiveHint": true },
            }),
            json!({ "name": "hello.boom" }),
        ];

        let views = catalogue_from_tools(&tools).expect("every entry is a tool");
        let served = serde_json::to_value(&views).expect("the views serialize");
        assert_eq!(
            served,
            json!([
                {
                    "name": "terminal.create",
                    "description": "Start a session.",
                    "inputSchema": { "type": "object", "properties": {} },
                    "source": "builtin",
                    "capability": "terminal",
                    "destructive": true,
                },
                {
                    "name": "hello.greet",
                    "description": "Greet someone.",
                    "inputSchema": {
                        "type": "object",
                        "properties": { "who": { "type": "string" } },
                        "required": ["who"],
                    },
                    "source": "plugin:hello",
                    "capability": "hello",
                    "destructive": false,
                },
                {
                    // A plugin's self-reported read-only hint never downgrades an explicit
                    // destructive hint: both hints together still require destructive consent.
                    "name": "hello.peek",
                    "description": "",
                    "inputSchema": { "type": "object", "properties": {} },
                    "source": "plugin:hello",
                    "capability": "hello",
                    "destructive": true,
                },
                {
                    // MCP's default for a plugin that says nothing: destructive.
                    "name": "hello.boom",
                    "description": "",
                    "inputSchema": { "type": "object", "properties": {} },
                    "source": "plugin:hello",
                    "capability": "hello",
                    "destructive": true,
                },
            ]),
            "the wire contract is six fields, exactly"
        );
    }

    /// A tool list the page cannot render is a 500 upstream fault, not a partial list: a tool with
    /// no name would otherwise reach the page as a nameless row.
    #[test]
    fn a_tool_without_a_name_makes_the_whole_list_malformed() {
        assert!(catalogue_from_tools(&[json!({ "name": "" })]).is_err());
        assert!(catalogue_from_tools(&[json!({ "description": "no name" })]).is_err());
        assert!(catalogue_from_tools(&[json!({ "name": 7 })]).is_err());
        assert_eq!(
            catalogue_from_tools(&[]).expect("an empty list is valid"),
            Vec::new()
        );
    }

    // ---- the release installer -----------------------------------------------------------------

    /// A uniquely named directory under the system temp directory, removed when the test ends.
    struct InstallerDir(PathBuf);

    impl InstallerDir {
        fn new(label: &str) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "summrise-console-installer-{}-{}-{label}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("the installer fixture directory is creatable");
            Self(path)
        }

        /// One file in `<data>/installer` with an explicit modification time, so "newest" is the
        /// test's fact and not the filesystem's clock.
        fn put(&self, name: &str, bytes: &[u8], modified_s: u64) {
            let directory = self.0.join(INSTALLER_DIR);
            std::fs::create_dir_all(&directory).expect("the installer directory is creatable");
            let path = directory.join(name);
            std::fs::write(&path, bytes).expect("the installer fixture is written");
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .expect("the installer fixture opens");
            file.set_times(
                std::fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + Duration::from_secs(modified_s)),
            )
            .expect("the fixture's mtime is settable");
        }

        /// A sparse fixture of an exact logical size: `set_len` states the length in metadata
        /// without allocating the bytes, so a test can exercise a pack-carrying setup's size
        /// without writing 186 MB to a disk nobody wants to fill.
        fn put_sparse(&self, name: &str, len: u64, modified_s: u64) {
            let directory = self.0.join(INSTALLER_DIR);
            std::fs::create_dir_all(&directory).expect("the installer directory is creatable");
            let path = directory.join(name);
            let file =
                std::fs::File::create(&path).expect("the sparse installer fixture is created");
            file.set_len(len)
                .expect("the sparse installer fixture length is set");
            file.set_times(
                std::fs::FileTimes::new()
                    .set_modified(UNIX_EPOCH + Duration::from_secs(modified_s)),
            )
            .expect("the fixture's mtime is settable");
        }
    }

    impl Drop for InstallerDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The version is the filename's middle: the prefix and suffix are the convention, the middle
    /// is the release, and a name that is not the convention carries no version to report.
    #[test]
    fn an_installer_name_carries_its_version_and_nothing_else() {
        assert_eq!(
            installer_version("SummriseSetup-0.3.280.exe"),
            Some("0.3.280")
        );
        assert_eq!(
            installer_version("SummriseSetup-0.3.273-ux43.exe"),
            Some("0.3.273-ux43")
        );
        assert_eq!(
            installer_version("SummriseSetup-2.0.0-canary.exe"),
            Some("2.0.0"),
            "a channel-qualified publish names the release, not the channel"
        );
        assert_eq!(
            installer_version("SummriseSetup-2.0.0-stable.exe"),
            Some("2.0.0")
        );
        assert_eq!(installer_version("SummriseSetup-.exe"), None);
        assert_eq!(installer_version("summrisesetup-0.3.280.exe"), None);
        assert_eq!(installer_version("SummriseSetup-0.3.280.exe.tmp"), None);
        assert_eq!(installer_version("other-0.3.280.exe"), None);
    }

    /// The selection is one rule both routes share: the newest mtime wins, a tie is broken by the
    /// filename so two reads cannot disagree, and only a regular file whose name is the convention
    /// is a candidate.
    #[test]
    fn the_selection_is_the_newest_installer_by_mtime() {
        let dir = InstallerDir::new("selection");
        assert!(newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES).is_none());

        dir.put("notes.txt", b"not an installer", 5_000);
        assert!(
            newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES).is_none(),
            "an unrelated file is not the release's installer"
        );

        dir.put("SummriseSetup-9.9.9.exe", b"the older release", 1_000);
        dir.put("SummriseSetup-0.0.1.exe", b"the newer release", 2_000);
        let chosen =
            newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES).expect("one installer is staged");
        assert_eq!(chosen.filename, "SummriseSetup-0.0.1.exe");
        assert_eq!(chosen.version, "0.0.1");
        assert_eq!(chosen.size_bytes, b"the newer release".len() as u64);

        // The same moment: the greater filename wins, deterministically.
        dir.put("SummriseSetup-0.0.2.exe", b"the tie", 2_000);
        let tied = newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES).expect("one installer");
        assert_eq!(tied.filename, "SummriseSetup-0.0.2.exe");
    }

    /// A directory named like an installer is not one: the rule serves a release file, not whatever
    /// the data directory happens to hold under the right name.
    #[test]
    fn a_directory_named_like_an_installer_is_not_one() {
        let dir = InstallerDir::new("directory");
        let installers = dir.0.join(INSTALLER_DIR);
        std::fs::create_dir_all(&installers).expect("the installer directory is creatable");
        std::fs::create_dir(installers.join("SummriseSetup-9.9.9.exe"))
            .expect("the fixture directory is creatable");
        assert!(newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES).is_none());
    }

    /// The cap is a parameter so a test can reach it with six bytes rather than a 512 MiB fixture;
    /// the newest file over it is not served, the older file under it is, and with nothing under it
    /// there is no installer. The production cap is 512 MiB, which admits a pack-carrying setup.
    #[test]
    fn a_candidate_over_the_cap_is_not_served() {
        let dir = InstallerDir::new("cap");
        dir.put("SummriseSetup-9.9.9.exe", b"sixteen bytes...", 2_000);
        dir.put("SummriseSetup-0.0.1.exe", b"older", 1_000);

        let chosen =
            newest_installer_up_to(&dir.0, 5).expect("the older file is under the five-byte cap");
        assert_eq!(chosen.filename, "SummriseSetup-0.0.1.exe");
        assert!(
            newest_installer_up_to(&dir.0, 4).is_none(),
            "with every candidate over the cap there is no installer"
        );
        assert_eq!(MAX_INSTALLER_BYTES, 512 * 1024 * 1024);
    }

    /// A setup that carries the browser pack is 186,867,464 bytes: under the production ceiling it
    /// is an installer, not an over-cap file. The fixture is sparse, so no 187 MB is ever written.
    #[test]
    fn a_pack_carrying_installer_is_under_the_production_cap() {
        let dir = InstallerDir::new("pack-carrying");
        const PACK_SETUP_BYTES: u64 = 186_867_464;
        dir.put_sparse("SummriseSetup-2.0.38.exe", PACK_SETUP_BYTES, 3_000);
        let chosen = newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES)
            .expect("the pack-carrying setup is under 512 MiB");
        assert_eq!(chosen.filename, "SummriseSetup-2.0.38.exe");
        assert_eq!(chosen.version, "2.0.38");
        assert_eq!(chosen.size_bytes, PACK_SETUP_BYTES);
    }

    /// The production boundary: exactly 512 MiB is served, one byte more is no installer at all.
    /// Both fixtures are sparse, so neither allocates half a gigabyte.
    #[test]
    fn the_production_cap_accepts_512_mib_and_rejects_one_byte_more() {
        let dir = InstallerDir::new("production-cap-boundary");
        dir.put_sparse("SummriseSetup-9.9.9.exe", MAX_INSTALLER_BYTES, 3_000);
        let exact = newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES)
            .expect("exactly 512 MiB is within the cap");
        assert_eq!(exact.size_bytes, MAX_INSTALLER_BYTES);

        dir.put_sparse("SummriseSetup-0.0.1.exe", MAX_INSTALLER_BYTES + 1, 4_000);
        let still_exact = newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES)
            .expect("an over-cap file is skipped, not chosen");
        assert_eq!(still_exact.filename, "SummriseSetup-9.9.9.exe");
        std::fs::remove_file(dir.0.join(INSTALLER_DIR).join("SummriseSetup-9.9.9.exe"))
            .expect("the exact-cap fixture is removable");
        assert!(
            newest_installer_up_to(&dir.0, MAX_INSTALLER_BYTES).is_none(),
            "one byte over the cap is no installer"
        );
    }

    // ---- C1-4b: the principal credential at the real doors (RED first) ----

    use crate::mcp::test_support::credential as principal_credential;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    /// A console with the C1 flag set as a deployment sets it, one registered device, and the
    /// console side of that device's channel: no socket, but the frames are the real ones.
    async fn c1_console(flag: bool) -> (Console, String, crate::channels::TestChannel) {
        let mut console = super::ops_http_tests::real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the console")
            .c1_assertions = flag;
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let device_id = hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        let channel = console.inner.channels.open_for_test(&device_id).await;
        (console, device_id, channel)
    }

    fn standard_mcp_request(
        device_id: &str,
        body: &Value,
        credential: Option<&summrise_protocol::PrincipalCredential>,
    ) -> Request<Body> {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/mcp/{device_id}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json");
        if let Some(credential) = credential {
            request = request.header(
                crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
                credential.to_value().to_string(),
            );
        }
        request
            .body(Body::from(body.to_string()))
            .expect("a request")
    }

    async fn body_json(response: Response) -> Value {
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .expect("a body");
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }

    async fn frame_within(channel: &mut crate::channels::TestChannel) -> Value {
        tokio::time::timeout(Duration::from_secs(2), channel.next_frame())
            .await
            .expect("the console writes a frame")
    }

    async fn no_frame_within(channel: &mut crate::channels::TestChannel) -> bool {
        tokio::time::timeout(Duration::from_millis(50), channel.next_frame())
            .await
            .is_err()
    }

    /// The standard MCP door forwards the credential whole: one authority on the frame, the
    /// holder key and proof exactly as presented, and the call's trace beside them.
    #[tokio::test]
    async fn a_principal_credential_is_forwarded_on_the_standard_mcp_frame() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let router = console.router();
        let credential = principal_credential(&"ab".repeat(32));
        let request = standard_mcp_request(
            &device_id,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Some(&credential),
        );
        let call = tokio::spawn(async move { router.oneshot(request).await });

        let frame = frame_within(&mut channel).await;
        assert_eq!(frame["principal"], credential.to_value(), "{frame}");
        assert!(frame.get("grant").is_none(), "one authority: {frame}");
        assert!(frame.get("token").is_none(), "one authority: {frame}");
        assert!(
            frame["trace"]
                .as_str()
                .is_some_and(|trace| trace.starts_with("console-")),
            "the call's trace rides the frame: {frame}"
        );
        assert_eq!(
            frame["principal"]["assertion"]["assertion"]["holder"],
            json!(credential.assertion.assertion.holder),
            "the holder binding is carried, not re-made"
        );
        assert_eq!(
            frame["principal"]["proof"],
            credential.proof.to_value(),
            "the proof is the presented one"
        );

        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": { "tools": [] } })),
        );
        let response = call
            .await
            .expect("the route task")
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
    }

    /// Flag off: the header is not read at all, so the answer is byte-for-byte the one the same
    /// request gets without it, and nothing is written to the device.
    #[tokio::test]
    async fn the_flag_off_ignores_the_principal_header_and_answers_exactly_as_today() {
        let (console_a, device_a, mut channel_a) = c1_console(false).await;
        let (console_b, device_b, _channel_b) = c1_console(false).await;
        let credential = principal_credential(&"ab".repeat(32));
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });

        let with_header = console_a
            .router()
            .oneshot(standard_mcp_request(&device_a, &body, Some(&credential)))
            .await
            .expect("the router answers");
        let without_header = console_b
            .router()
            .oneshot(standard_mcp_request(&device_b, &body, None))
            .await
            .expect("the router answers");

        assert_eq!(with_header.status(), without_header.status());
        assert_eq!(with_header.status(), StatusCode::UNAUTHORIZED);
        let with_bytes = axum::body::to_bytes(with_header.into_body(), 1 << 20)
            .await
            .expect("a body");
        let without_bytes = axum::body::to_bytes(without_header.into_body(), 1 << 20)
            .await
            .expect("a body");
        assert_eq!(
            with_bytes, without_bytes,
            "flag off: the ignored header changes no byte of the answer"
        );
        assert!(
            no_frame_within(&mut channel_a).await,
            "an ignored header writes no frame"
        );
    }

    /// One authority per request, and a value that is not one credential is refused before a frame.
    #[tokio::test]
    async fn a_malformed_or_doubled_authority_is_refused_before_any_frame() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let credential = principal_credential(&"ab".repeat(32));
        let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" });

        let mut request = standard_mcp_request(&device_id, &body, None);
        request.headers_mut().insert(
            crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
            HeaderValue::from_static("not json"),
        );
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_json(response).await["error"], json!("malformed"));

        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let mut request = standard_mcp_request(&device_id, &body, Some(&credential));
        request.headers_mut().insert(
            header::AUTHORIZATION,
            format!("Bearer {}", hex::encode(&token))
                .parse()
                .expect("a header value"),
        );
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            body_json(response).await["error"],
            json!("multiple_authorities")
        );

        assert!(
            no_frame_within(&mut channel).await,
            "a refused authority writes no frame"
        );
    }

    /// The device's closed refusal crosses unchanged and the console adds no second authorize:
    /// the local pre-check permitted the call, so there is no `tool_not_permitted` denial, only
    /// the one call record the proxy always writes.
    #[tokio::test]
    async fn the_device_refusal_is_surfaced_unchanged_and_the_console_decides_nothing_else() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let router = console.router();
        let credential = principal_credential(&"ab".repeat(32));
        let request = standard_mcp_request(
            &device_id,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                     "params": { "name": "files.read", "arguments": { "path": "notes.txt" } } }),
            Some(&credential),
        );
        let call = tokio::spawn(async move { router.oneshot(request).await });

        let frame = frame_within(&mut channel).await;
        let refusal = json!({ "jsonrpc": "2.0", "id": 1,
                              "error": { "code": -32001, "message": "not authorized" } });
        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Err(refusal.clone()),
        );
        let response = call
            .await
            .expect("the route task")
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            body_json(response).await,
            refusal,
            "the device's answer is the caller's answer"
        );

        let rows = console.inner.audit.newest(20).await;
        assert!(
            !rows
                .iter()
                .any(|row| row["detail"] == json!("tool_not_permitted")),
            "no console-side authorize refused it: {rows:?}"
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row["kind"] == json!("mcp"))
                .count(),
            1,
            "one call record: {rows:?}"
        );
    }

    /// The credential is authority material, not a loggable fact: neither the audit nor the
    /// denial log may contain any part of it.
    #[tokio::test]
    async fn the_principal_credential_is_never_written_to_the_audit_or_the_denial_log() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let credential = principal_credential(&"ab".repeat(32));
        let router = console.router();
        let request = standard_mcp_request(
            &device_id,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
            Some(&credential),
        );
        let call = tokio::spawn(async move { router.oneshot(request).await });
        let frame = frame_within(&mut channel).await;
        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
        );
        let _ = call
            .await
            .expect("the route task")
            .expect("the router answers");

        // A refused header is the path that writes the denial log, so it is the one that could leak.
        let mut refused = standard_mcp_request(&device_id, &json!({}), None);
        refused.headers_mut().insert(
            crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
            HeaderValue::from_static("not json"),
        );
        let _ = console
            .router()
            .oneshot(refused)
            .await
            .expect("the router answers");

        let audit = serde_json::to_string(&console.inner.audit.newest(50).await)
            .expect("the audit rows are JSON");
        let denials = serde_json::to_string(&console.inner.denials.newest(50).await)
            .expect("the denial rows are JSON");
        for secret in [
            credential.assertion.signature.clone(),
            credential.proof.signature.clone(),
            credential.assertion.assertion.holder.clone(),
            credential.assertion.assertion.nonce.clone(),
            credential.proof.proof.nonce.clone(),
        ] {
            assert!(
                !audit.contains(&secret),
                "the audit names no credential material"
            );
            assert!(
                !denials.contains(&secret),
                "the denial log names no credential material"
            );
        }
    }

    /// The page door forwards the credential as the frame's whole authority, and a grant beside it
    /// is refused rather than ranked.
    #[tokio::test]
    async fn the_page_door_forwards_the_principal_and_refuses_a_grant_beside_it() {
        let (console, device_id, mut channel) = c1_console(true).await;
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let cookie = format!("summrise_session={}", hex::encode(&token));
        let credential = principal_credential(&"ab".repeat(32));
        let page_request = |body: &Value| {
            Request::builder()
                .method("POST")
                .uri("/mcp")
                .header(header::COOKIE, &cookie)
                // CSRF-1: a cookie-ambient write names its (derived) origin.
                .header(header::HOST, "console.test")
                .header(header::ORIGIN, "http://console.test")
                .header(header::CONTENT_TYPE, "application/json")
                .header(
                    crate::mcp::PRINCIPAL_CREDENTIAL_HEADER,
                    credential.to_value().to_string(),
                )
                .body(Body::from(body.to_string()))
                .expect("a request")
        };
        let body = json!({
            "device_id": device_id,
            "request": { "jsonrpc": "2.0", "id": 1, "method": "ping" },
        });
        let router = console.router();
        let request = page_request(&body);
        let call = tokio::spawn(async move { router.oneshot(request).await });
        let frame = frame_within(&mut channel).await;
        assert_eq!(frame["principal"], credential.to_value(), "{frame}");
        assert!(frame.get("token").is_none(), "one authority: {frame}");
        assert!(frame.get("grant").is_none(), "one authority: {frame}");
        channel.answer(
            frame["id"].as_u64().expect("a frame id"),
            Ok(json!({ "jsonrpc": "2.0", "id": 1, "result": {} })),
        );
        let response = call
            .await
            .expect("the route task")
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK);

        let grant: GrantEnvelope = serde_json::from_value(json!({
            "grant": {
                "device_id": device_id,
                "tools": ["*"],
                "expires_at_ms": u64::MAX,
                "allow_destructive": true,
            },
            "signature": "00".repeat(64),
        }))
        .expect("a grant envelope shape");
        let response = console
            .router()
            .oneshot(page_request(&json!({
                "device_id": device_id,
                "grant": grant,
                "request": { "jsonrpc": "2.0", "id": 1, "method": "ping" },
            })))
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            body_json(response).await["error"],
            json!("multiple_authorities")
        );
    }

    // ---- CSRF-1 (L34 pack): origin gate, Secure cookie mode, sign-in origin check ----
    //
    // RED-first per the task pack: these tests name the production functions
    // (`csrf_origin_ok`, `parse_allowed_origins`, `parse_secure_cookie`,
    // `secure_cookie`) that the fix must provide. Env parsing is tested only
    // through the pure parsers; integration fixtures inject `allowed_origins`
    // / `secure_cookie` into `Inner` instead of mutating process env.

    fn csrf_verb(verb: &str) -> axum::http::Method {
        verb.parse().expect("a method")
    }

    fn csrf_map(entries: &[(&'static str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in entries {
            headers.insert(
                name.parse::<axum::http::HeaderName>()
                    .expect("a header name"),
                value.parse().expect("a header value"),
            );
        }
        headers
    }

    const CSRF_COOKIE: &str = "summrise_session=00";
    const CSRF_EVIL_ORIGIN: &str = "https://evil.example";
    const CSRF_GOOD_ORIGIN: &str = "https://console.test";

    /// G-U1/G-U2: safe methods always pass; the state-changing set is exactly
    /// POST/PUT/PATCH/DELETE even though PUT/PATCH have no route today.
    #[test]
    fn csrf_pure_safe_methods_pass_and_state_changing_set_is_closed() {
        for verb in ["GET", "HEAD", "OPTIONS", "TRACE"] {
            let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
            assert!(
                csrf_origin_ok(&csrf_verb(verb), &headers, false, None, false, false),
                "G-U1: {verb} is a safe method and must pass"
            );
        }
        for verb in ["PUT", "PATCH", "DELETE", "POST"] {
            let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
            assert!(
                !csrf_origin_ok(&csrf_verb(verb), &headers, false, None, false, false),
                "G-U2: {verb} with a foreign origin and a session cookie is refused"
            );
        }
    }

    /// G-U3/G-U4/G-U15/G-U18: no usable Origin for an ambient-credential write
    /// is a refusal, including the device-paradigm deviation D1 (a
    /// `Sec-Fetch-Site: same-origin` header does not rescue it) and the
    /// literal `null` origin.
    #[test]
    fn csrf_pure_missing_or_unusable_origin_is_refused() {
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("sec-fetch-site", "same-origin")]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U3/D1: cookie POST without Origin is refused even with Sec-Fetch-Site: same-origin"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "null")]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U4: the literal null origin never matches"
        );
        let mut headers = csrf_map(&[("cookie", CSRF_COOKIE)]);
        headers.insert(
            header::ORIGIN,
            HeaderValue::from_bytes(&[0xff, 0xfe]).expect("raw bytes"),
        );
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U15: a non-UTF-8 Origin is refused"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE)]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U18: derivation without a Host header cannot match, so it refuses"
        );
    }

    /// G-U5/G-U6/G-U7/G-U16: comparison is whole-string, ASCII case-insensitive,
    /// trailing-slash tolerant, port-literal, and an env list replaces (never
    /// augments) host derivation.
    #[test]
    fn csrf_pure_origin_comparison_rules() {
        let allowed = [CSRF_GOOD_ORIGIN.to_owned()];
        let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "https://console.test/")]);
        assert!(
            csrf_origin_ok(
                &csrf_verb("POST"),
                &pass,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U5: a trailing slash on Origin is ignored"
        );
        let pass = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", "HTTPS://CONSOLE.TEST")]);
        assert!(
            csrf_origin_ok(
                &csrf_verb("POST"),
                &pass,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U6: comparison ignores ASCII case"
        );
        let ported = ["https://console.test:7738".to_owned()];
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_GOOD_ORIGIN)]);
        assert!(
            !csrf_origin_ok(
                &csrf_verb("POST"),
                &headers,
                false,
                Some(&ported),
                false,
                false
            ),
            "G-U7: ports compare literally; no default-port normalisation"
        );
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "console.test"),
            ("origin", "http://console.test"),
        ]);
        assert!(
            !csrf_origin_ok(
                &csrf_verb("POST"),
                &headers,
                false,
                Some(&allowed),
                false,
                false
            ),
            "G-U16: the derived origin is not consulted when an env list is set"
        );
    }

    /// G-U8/G-U9/G-U10/G-U11: no ambient credential passes; a Bearer scheme
    /// (any case) exempts; a non-Bearer Authorization does not; a verified
    /// entry principal exempts (L2 Q5).
    #[test]
    fn csrf_pure_exemptions_and_no_ambient_pass() {
        let headers = csrf_map(&[]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U8: no cookie, no Access header, no proxy header: nothing to ride, gate passes"
        );
        for scheme in ["Bearer x", "bearer x", "BEARER x"] {
            let headers = csrf_map(&[
                ("cookie", CSRF_COOKIE),
                ("authorization", scheme),
                ("origin", CSRF_EVIL_ORIGIN),
            ]);
            assert!(
                csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
                "G-U9: {scheme} exempts even beside a cookie"
            );
        }
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("authorization", "Basic x"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U10: a non-Bearer Authorization does not exempt"
        );
        let headers = csrf_map(&[("cookie", CSRF_COOKIE), ("origin", CSRF_EVIL_ORIGIN)]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, true, None, false, false),
            "G-U11: a verified entry principal exempts (extension present)"
        );
    }

    /// G-U12/G-U13/G-U14 plus the trusted-proxy trigger: ambient detection is
    /// existence-only across every Cookie header and the Access/proxy headers,
    /// and only when the corresponding feature is configured.
    #[test]
    fn csrf_pure_ambient_triggers() {
        let headers = csrf_map(&[
            ("cf-access-jwt-assertion", "x"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, true, false),
            "G-U12: configured Access plus its header triggers the gate before any session exists"
        );
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U13: the same header with Access unconfigured is not ambient"
        );
        let headers = csrf_map(&[
            ("x-forwarded-user", "operator"),
            ("origin", CSRF_EVIL_ORIGIN),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, true),
            "the proxy identity header triggers only when a trusted proxy is configured"
        );
        let mut headers = csrf_map(&[("origin", CSRF_EVIL_ORIGIN)]);
        headers.append("cookie", "unrelated=1".parse().expect("a header value"));
        headers.append(
            "cookie",
            "other=2; summrise_session=00"
                .parse()
                .expect("a header value"),
        );
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U14: the session cookie in a second Cookie header still triggers"
        );
    }

    /// G-U17: host derivation carries the port and the forwarded-proto signal.
    #[test]
    fn csrf_pure_host_derivation() {
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "h:8443"),
            ("x-forwarded-proto", "https"),
            ("origin", "https://h:8443"),
        ]);
        assert!(
            csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "G-U17: derived https://h:8443 matches the Origin"
        );
        let headers = csrf_map(&[
            ("cookie", CSRF_COOKIE),
            ("host", "h:8443"),
            ("origin", "https://h:8443"),
        ]);
        assert!(
            !csrf_origin_ok(&csrf_verb("POST"), &headers, false, None, false, false),
            "without the https signal the derived scheme is http, so https Origin refuses"
        );
    }

    /// G-E1..G-E5: the allowed-origins env parser.
    #[test]
    fn csrf_allowed_origins_env_parsing() {
        assert_eq!(parse_allowed_origins(None).unwrap(), None, "G-E1");
        assert_eq!(
            parse_allowed_origins(Some(
                "  https://a.example , https://b.example:8443/ ".to_owned()
            ))
            .unwrap(),
            Some(vec![
                "https://a.example".to_owned(),
                "https://b.example:8443".to_owned()
            ]),
            "G-E2: trim each entry and strip the trailing slash"
        );
        for raw in ["", " , ", "   "] {
            assert_eq!(
                parse_allowed_origins(Some(raw.to_owned())).unwrap(),
                None,
                "G-E3: {raw:?} is unset semantics"
            );
        }
        let bare_host = parse_allowed_origins(Some("a.example".to_owned()));
        assert!(
            matches!(
                bare_host,
                Err(StartupError::EnvValue {
                    name: ALLOWED_ORIGINS_ENV,
                    ..
                })
            ),
            "G-E4: a bare host without scheme fails startup naming the env var: {bare_host:?}"
        );
        for raw in [
            "https://a.example/path",
            "https://a.example?x=1",
            "ftp://a.example",
            "https://",
        ] {
            assert!(
                matches!(
                    parse_allowed_origins(Some(raw.to_owned())),
                    Err(StartupError::EnvValue { .. })
                ),
                "G-E5: {raw} is not a bare scheme://authority origin"
            );
        }
    }

    /// G-SEC1: the Secure-cookie env parser is a closed three-state domain.
    #[test]
    fn csrf_secure_cookie_env_parsing() {
        assert_eq!(
            parse_secure_cookie(None).unwrap(),
            SecureCookieMode::Auto,
            "G-SEC1: unset is automatic"
        );
        assert_eq!(
            parse_secure_cookie(Some("1".to_owned())).unwrap(),
            SecureCookieMode::Always,
            "G-SEC1: 1 is always Secure"
        );
        assert_eq!(
            parse_secure_cookie(Some("0".to_owned())).unwrap(),
            SecureCookieMode::Never,
            "G-SEC1: 0 is the plaintext escape hatch"
        );
        assert!(
            matches!(
                parse_secure_cookie(Some("yes".to_owned())),
                Err(StartupError::EnvValue {
                    name: SECURE_COOKIE_ENV,
                    ..
                })
            ),
            "G-SEC1: any other value fails startup naming the env var"
        );
    }

    /// A console for the gate matrix: env-equivalent fields injected into
    /// `Inner` (never process env), both feature flags on, one live session.
    async fn csrf_console(
        allowed: Option<Vec<String>>,
        secure: SecureCookieMode,
    ) -> (Console, String) {
        let mut console = super::ops_http_tests::real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.allowed_origins = allowed;
            inner.secure_cookie = secure;
            inner.c1_assertions = true;
            inner.p3_principals = true;
        }
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        (console, format!("summrise_session={}", hex::encode(&token)))
    }

    #[derive(Clone, Copy, PartialEq)]
    enum CsrfCred {
        Cookie,
        None,
        Bearer,
    }

    /// The 32 write endpoints of the pack's D-COUNT enumeration (15 A + 8 B +
    /// 6 C + 3 D), as (method, path, credential shape).
    fn csrf_endpoints() -> Vec<(&'static str, String, CsrfCred)> {
        let id = "ab".repeat(32);
        let mid = "cd".repeat(32);
        let cookie = CsrfCred::Cookie;
        let mut table: Vec<(&'static str, String, CsrfCred)> = vec![
            // A: cookie-ambient with a JSON body (15)
            ("POST", format!("/fleet/{id}/name"), cookie),
            ("POST", format!("/fleet/{id}/connections"), cookie),
            ("POST", "/grants".to_owned(), cookie),
            ("POST", "/tokens".to_owned(), cookie),
            ("POST", "/workspace/policy".to_owned(), cookie),
            ("POST", "/workspace/grants".to_owned(), cookie),
            ("POST", "/workspace/services".to_owned(), cookie),
            ("POST", "/workspace/services/revoke".to_owned(), cookie),
            ("POST", "/workspace/shares".to_owned(), cookie),
            ("POST", "/workspace/shares/revoke".to_owned(), cookie),
            ("POST", "/workspace/mesh".to_owned(), cookie),
            ("POST", "/members/join-codes".to_owned(), cookie),
            ("POST", format!("/members/{mid}/role"), cookie),
            ("POST", "/mcp".to_owned(), cookie),
            ("POST", assertion::MINT_PATH.to_owned(), cookie),
            // B: cookie-ambient without a body (8)
            ("POST", "/logout".to_owned(), cookie),
            ("POST", "/enroll".to_owned(), cookie),
            ("POST", format!("/tokens/{id}/rotate"), cookie),
            ("POST", format!("/members/{mid}/remove"), cookie),
            ("DELETE", format!("/fleet/{id}"), cookie),
            ("DELETE", format!("/fleet/{id}/connections/conn1"), cookie),
            ("DELETE", format!("/tokens/{id}"), cookie),
            ("DELETE", "/workspace/mesh".to_owned(), cookie),
            // C: credential-shaped (6)
            ("POST", "/auth".to_owned(), cookie),
            ("POST", "/join".to_owned(), cookie),
            ("POST", "/devices".to_owned(), CsrfCred::None),
            ("POST", "/peer/resolve".to_owned(), cookie),
            ("POST", "/mcp/all".to_owned(), CsrfCred::Bearer),
            ("POST", format!("/mcp/{id}"), CsrfCred::Bearer),
            // D: ops (3)
            ("POST", "/ops/takeover".to_owned(), cookie),
            ("POST", "/ops/heartbeat".to_owned(), cookie),
            ("POST", "/ops/capability".to_owned(), cookie),
        ];
        table.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1);
        table
    }

    fn csrf_request(
        method: &str,
        path: &str,
        cred: CsrfCred,
        cookie: &str,
        origin: Option<&str>,
        body: &str,
    ) -> Request<Body> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        request = match cred {
            CsrfCred::Cookie => request.header(header::COOKIE, cookie),
            CsrfCred::Bearer => request.header(header::AUTHORIZATION, "Bearer invalid-token"),
            CsrfCred::None => request,
        };
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        request
            .body(Body::from(body.to_owned()))
            .expect("a request")
    }

    async fn csrf_status_error(response: Response) -> (StatusCode, Value) {
        let status = response.status();
        let body = body_json(response).await;
        (status, body)
    }

    /// G-A1: a foreign Origin on an ambient-credential write is refused by the
    /// gate on every one of the 32 endpoints (the no-cookie and Bearer rows
    /// reach their handlers instead, proving the refusal is the gate's).
    #[tokio::test]
    async fn csrf_gate_refuses_foreign_origin_on_every_write_endpoint() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let endpoints = csrf_endpoints();
        assert_eq!(endpoints.len(), 32, "D-COUNT: the route enumeration is 32");
        for (method, path, cred) in &endpoints {
            let request = csrf_request(method, path, *cred, &cookie, Some(CSRF_EVIL_ORIGIN), "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let (status, body) = csrf_status_error(response).await;
            if *cred == CsrfCred::Cookie {
                assert_eq!(
                    status,
                    StatusCode::FORBIDDEN,
                    "G-A1 {method} {path}: {body}"
                );
                assert_eq!(
                    body["error"],
                    json!("csrf_origin_refused"),
                    "G-A1 {method} {path}"
                );
            } else {
                assert_ne!(
                    body["error"],
                    json!("csrf_origin_refused"),
                    "G-A1 {method} {path} carries no ambient credential, so the gate must not refuse it: {body}"
                );
            }
        }
    }

    /// G-A2: the matching Origin reaches the handler on every endpoint; the
    /// answer is whatever the handler says, never the gate's code.
    #[tokio::test]
    async fn csrf_gate_passes_matching_origin_on_every_write_endpoint() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        for (method, path, cred) in csrf_endpoints() {
            let request = csrf_request(method, &path, cred, &cookie, Some(CSRF_GOOD_ORIGIN), "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let (_status, body) = csrf_status_error(response).await;
            assert_ne!(
                body["error"],
                json!("csrf_origin_refused"),
                "G-A2 {method} {path} must reach its handler: {body}"
            );
        }
    }

    /// G-A3: no Origin at all refuses every cookie-bearing write (D1), with
    /// the refusal carrying `Cache-Control: no-store` and no CORS grant.
    #[tokio::test]
    async fn csrf_gate_refuses_missing_origin_on_cookie_writes() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let mut checked = 0usize;
        for (method, path, cred) in csrf_endpoints() {
            if cred != CsrfCred::Cookie {
                continue;
            }
            checked += 1;
            let request = csrf_request(method, &path, cred, &cookie, None, "{}");
            let response = console
                .router()
                .oneshot(request)
                .await
                .expect("the router answers");
            let cache_control_missing_origin = response
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let cors = response
                .headers()
                .contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN);
            let (status, body) = csrf_status_error(response).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "G-A3 {method} {path}");
            assert_eq!(
                body["error"],
                json!("csrf_origin_refused"),
                "G-A3 {method} {path}"
            );
            assert_eq!(
                cache_control_missing_origin.as_deref(),
                Some("no-store"),
                "the gate refusal is no-store (it sits outside the no_store layer)"
            );
            assert!(!cors, "the gate never writes a CORS grant");
        }
        assert_eq!(checked, 29, "every cookie-cred row of the 32 was exercised");
    }

    /// The four side-effect proofs: a refused write executes no handler.
    #[tokio::test]
    async fn csrf_refused_writes_execute_no_handler() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let router = console.router();

        // POST /logout refused -> the session is still authenticated.
        let request = csrf_request(
            "POST",
            "/logout",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let request = Request::builder()
            .method("GET")
            .uri("/session")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .expect("a request");
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            body_json(response).await["authenticated"],
            json!(true),
            "a refused cross-origin logout must not clear the session"
        );

        // Seed one token directly; refused rotate and delete leave it listed.
        let workspace_id = console.inner.workspace_id();
        let (meta, _secret) = lock(&console.inner.tokens)
            .create_for(
                crate::tokens::Draft {
                    name: "csrf-probe".to_owned(),
                    scope: crate::tokens::TokenScope::Device("ab".repeat(32)),
                    tools: vec!["files.read".to_owned()],
                    advertised_tools: std::collections::BTreeSet::new(),
                    allow_destructive: false,
                    expires_in_s: None,
                    grant_epoch: None,
                    role: None,
                },
                |_| true,
                1_000,
                &workspace_id,
            )
            .expect("the seed token mints");
        for (method, path) in [
            ("POST", format!("/tokens/{}/rotate", meta.id)),
            ("DELETE", format!("/tokens/{}", meta.id)),
        ] {
            let request = csrf_request(
                method,
                &path,
                CsrfCred::Cookie,
                &cookie,
                Some(CSRF_EVIL_ORIGIN),
                "",
            );
            let response = router.clone().oneshot(request).await.expect("answers");
            assert_eq!(
                response.status(),
                StatusCode::FORBIDDEN,
                "G-A side-effect {method} {path}"
            );
            let listed = lock(&console.inner.tokens).list_for(&workspace_id);
            assert!(
                listed.iter().any(|token| token.id == meta.id),
                "the refused {method} {path} left the seed token in place"
            );
        }

        // POST /enroll refused -> no new outstanding code.
        let before = lock(&console.inner.codes).status(1_000).outstanding_codes;
        let request = csrf_request(
            "POST",
            "/enroll",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = router.clone().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let after = lock(&console.inner.codes).status(1_000).outstanding_codes;
        assert_eq!(
            after, before,
            "a refused cross-origin enroll issues no code (state-count observable)"
        );
    }

    /// §5 observable change + the flag note: the gate precedes 405/404, so an
    /// unregistered method with a bad origin is the gate's 403, and the
    /// flag-off assertion route refuses by the gate before its absence shows.
    #[tokio::test]
    async fn csrf_gate_precedes_405_and_flag_off_404() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let request = csrf_request(
            "PUT",
            "/tokens",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "{}",
        );
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "PUT is in the gated set: {body}"
        );
        assert_eq!(body["error"], json!("csrf_origin_refused"));

        // Flag off is the real-console default; csrf_console turned it on, so
        // build the off case from a fresh console with only the session added.
        let mut off = super::ops_http_tests::real_console();
        {
            let inner = Arc::get_mut(&mut off.inner).expect("the test owns the console");
            inner.allowed_origins = Some(vec![CSRF_GOOD_ORIGIN.to_owned()]);
        }
        let (_session, token) = new_session(
            &off.inner,
            "token",
            &off.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let off_cookie = format!("summrise_session={}", hex::encode(&token));
        let request = csrf_request(
            "POST",
            assertion::MINT_PATH,
            CsrfCred::Cookie,
            &off_cookie,
            Some(CSRF_EVIL_ORIGIN),
            "{}",
        );
        let response = off.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "flag off + foreign origin: the gate refuses before the missing route: {body}"
        );
        assert_eq!(body["error"], json!("csrf_origin_refused"));
        let request = csrf_request(
            "POST",
            assertion::MINT_PATH,
            CsrfCred::Cookie,
            &off_cookie,
            Some(CSRF_GOOD_ORIGIN),
            "{}",
        );
        let response = off.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        // Measured, not assumed: with the flag off the path is unregistered, and
        // the merged page fallback answers its destination redirect (303 to
        // /#principal/assertion), not a JSON 404. The gate's part is only that
        // the request reached the router at all.
        assert_eq!(
            status,
            StatusCode::SEE_OTHER,
            "flag off + good origin reaches the router (page fallback redirect): {body}"
        );
        assert_ne!(body["error"], json!("csrf_origin_refused"));
    }

    /// G-B2/G-B4 (+ invalid-bearer shapes of G-B1/G-B3): Bearer API clients
    /// are never the gate's business. Valid-grant Bearer flows are covered by
    /// the pre-existing MCP/entry suites (G-SIGN7 / full-package run).
    #[tokio::test]
    async fn csrf_bearer_clients_pass_the_gate() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        let bearer = format!("Bearer {}", hex::encode(&token));
        let token_body = json!({ "name": "bearer-probe", "tools": ["files.read"] }).to_string();

        // G-B2: session-token Bearer, no cookie, no Origin.
        let make_token_request = |bearer: &str, body: &str| {
            Request::builder()
                .method("POST")
                .uri("/tokens")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, bearer.to_owned())
                .body(Body::from(body.to_owned()))
                .expect("a request")
        };
        let mut request = make_token_request(&bearer, &token_body);
        let response = console
            .router()
            .oneshot(make_token_request(&bearer, &token_body))
            .await
            .expect("answers");
        let (_status, body) = csrf_status_error(response).await;
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-B2: {body}");

        // G-B4: Bearer and cookie together, foreign Origin: Bearer wins (step 3).
        request
            .headers_mut()
            .insert(header::COOKIE, cookie.parse().unwrap());
        request
            .headers_mut()
            .insert(header::ORIGIN, CSRF_EVIL_ORIGIN.parse().unwrap());
        let response = console.router().oneshot(request).await.expect("answers");
        let (_status, body) = csrf_status_error(response).await;
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-B4: {body}");

        // G-B1/G-B3 shapes: the MCP doors with a Bearer and no Origin reach
        // their own authentication, never the gate.
        for path in ["/mcp/all".to_owned(), format!("/mcp/{}", "ab".repeat(32))] {
            let request = Request::builder()
                .method("POST")
                .uri(path.as_str())
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer invalid-token")
                .body(Body::from(
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }).to_string(),
                ))
                .expect("a request");
            let response = console.router().oneshot(request).await.expect("answers");
            let (_status, body) = csrf_status_error(response).await;
            assert_ne!(
                body["error"],
                json!("csrf_origin_refused"),
                "Bearer on {path} must not be gate-refused: {body}"
            );
        }
    }

    /// G-S1/G-S2/G-S3: safe methods are untouched, including the side-effect
    /// GET /next without a code (its source gate is the SIGN phase, below).
    #[tokio::test]
    async fn csrf_safe_methods_keep_todays_answers() {
        let (console, cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        // G-S1
        let request = Request::builder()
            .method("GET")
            .uri("/session")
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK, "G-S1");
        assert_eq!(
            body_json(response).await["authenticated"],
            json!(true),
            "G-S1"
        );
        // G-S2
        let request = Request::builder()
            .method("GET")
            .uri("/fleet")
            .header(header::COOKIE, &cookie)
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(
            response.status(),
            StatusCode::FORBIDDEN,
            "G-S2 reaches its handler"
        );
        // G-S3: /next without a code just redirects home, whatever the Origin.
        let request = Request::builder()
            .method("GET")
            .uri("/next")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(response.status(), StatusCode::FORBIDDEN, "G-S3");
        // OPTIONS is not state-changing: the router's own 405 stands.
        let request = csrf_request(
            "OPTIONS",
            "/tokens",
            CsrfCred::Cookie,
            &cookie,
            Some(CSRF_EVIL_ORIGIN),
            "",
        );
        let response = console.router().oneshot(request).await.expect("answers");
        assert_ne!(
            response.status(),
            StatusCode::FORBIDDEN,
            "OPTIONS passes the gate to the router"
        );
    }

    /// G-SEC2..G-SEC6/G-SEC8 over the real `/auth` Set-Cookie, plus the
    /// G-SEC7 mirror pair (set and clear agree under identical headers).
    #[tokio::test]
    async fn csrf_secure_cookie_modes_over_auth() {
        async fn auth_set_cookie(
            mode: SecureCookieMode,
            host: &str,
            proto: Option<&str>,
        ) -> String {
            let (console, _cookie) = csrf_console(None, mode).await;
            let request = Request::builder()
                .method("POST")
                .uri("/auth")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::HOST, host)
                .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
                .expect("a request");
            let mut request = request;
            if let Some(proto) = proto {
                request
                    .headers_mut()
                    .insert("x-forwarded-proto", proto.parse().unwrap());
            }
            let response = console.router().oneshot(request).await.expect("answers");
            assert_eq!(
                response.status(),
                StatusCode::OK,
                "the auth itself succeeds"
            );
            response
                .headers()
                .get(header::SET_COOKIE)
                .and_then(|value| value.to_str().ok())
                .expect("a session cookie")
                .to_owned()
        }
        let set = auth_set_cookie(SecureCookieMode::Auto, "console.example.com", None).await;
        assert!(set.contains("; Secure"), "G-SEC2 (RED on main): {set}");
        let set = auth_set_cookie(SecureCookieMode::Auto, "localhost:7738", None).await;
        assert!(
            !set.contains("; Secure"),
            "G-SEC3 loopback dev fallback: {set}"
        );
        let set = auth_set_cookie(SecureCookieMode::Auto, "127.0.0.1:7738", Some("https")).await;
        assert!(
            set.contains("; Secure"),
            "G-SEC4 loopback with https signal: {set}"
        );
        let set = auth_set_cookie(SecureCookieMode::Always, "localhost", None).await;
        assert!(set.contains("; Secure"), "G-SEC5: {set}");
        let set = auth_set_cookie(
            SecureCookieMode::Never,
            "console.example.com",
            Some("https"),
        )
        .await;
        assert!(!set.contains("; Secure"), "G-SEC6: {set}");
        let set = auth_set_cookie(SecureCookieMode::Auto, "nas.lan", None).await;
        assert!(
            set.contains("; Secure"),
            "G-SEC8: plaintext LAN hosts fail closed by design (operator sets env=0): {set}"
        );

        // G-SEC7: /auth set and /logout clear under the same headers agree.
        let (console, _unused) = csrf_console(
            Some(vec!["http://console.example.com".to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::HOST, "console.example.com")
            .header(header::ORIGIN, "http://console.example.com")
            .body(Body::from(json!({ "token": "11".repeat(32) }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        let set_cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("set cookie")
            .to_owned();
        let token = body_json(response).await["token"]
            .as_str()
            .expect("the minted token")
            .to_owned();
        let request = Request::builder()
            .method("POST")
            .uri("/logout")
            .header(header::HOST, "console.example.com")
            .header(header::ORIGIN, "http://console.example.com")
            .header(header::COOKIE, format!("summrise_session={token}"))
            .body(Body::empty())
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert_eq!(response.status(), StatusCode::OK);
        let clear_cookie = response
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .expect("clear cookie")
            .to_owned();
        assert_eq!(
            set_cookie.contains("; Secure"),
            clear_cookie.contains("; Secure"),
            "G-SEC7 mirror pair: set={set_cookie} clear={clear_cookie}"
        );
        assert!(
            set_cookie.contains("; Secure"),
            "G-SEC7 pair is Secure here: {set_cookie}"
        );
    }

    /// G-SIGN1..G-SIGN4: credential-bearing sign-ins (no ambient cookie to
    /// trigger the gate) carry their own source check.
    #[tokio::test]
    async fn csrf_sign_in_handlers_refuse_cross_origin() {
        let (console, _cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let good_token = json!({ "token": "11".repeat(32) }).to_string();

        // G-SIGN1: foreign Origin on /auth mints nothing.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::from(good_token.clone()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        assert!(
            !response.headers().contains_key(header::SET_COOKIE),
            "G-SIGN1 mints no session"
        );
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN1");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN1");

        // G-SIGN2: no Origin but a cross-site fetch marker.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .header("sec-fetch-site", "cross-site")
            .body(Body::from(good_token.clone()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN2");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN2");

        // G-SIGN3: neither marker, wrong token: today's shape stands.
        let request = Request::builder()
            .method("POST")
            .uri("/auth")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "token": "00".repeat(32) }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "G-SIGN3");
        assert_ne!(body["error"], json!("csrf_origin_refused"), "G-SIGN3");

        // G-SIGN4: foreign Origin on /join.
        let request = Request::builder()
            .method("POST")
            .uri("/join")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, CSRF_EVIL_ORIGIN)
            .body(Body::from(json!({ "code": "whatever" }).to_string()))
            .expect("a request");
        let response = console.router().oneshot(request).await.expect("answers");
        let (status, body) = csrf_status_error(response).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "G-SIGN4");
        assert_eq!(body["error"], json!("csrf_origin_refused"), "G-SIGN4");
    }

    /// G-SIGN5/G-SIGN6: a cross-site-framed /next refuses before spending the
    /// one-time code; the same code then redeems under a `none` navigation.
    #[tokio::test]
    async fn csrf_login_link_refuses_cross_site_without_spending() {
        let (console, _cookie) = csrf_console(
            Some(vec![CSRF_GOOD_ORIGIN.to_owned()]),
            SecureCookieMode::Auto,
        )
        .await;
        let code = "a".repeat(64);
        crate::store::write_login_code(
            &console.inner.data,
            &crate::store::LoginCode {
                code: code.clone(),
                expires_at_ms: 9_999,
            },
        )
        .expect("the login code is written");
        let next = |site: &str| {
            Request::builder()
                .method("GET")
                .uri(format!("/next?code={code}"))
                .header("sec-fetch-site", site.to_owned())
                .body(Body::empty())
                .expect("a request")
        };
        let response = console
            .router()
            .oneshot(next("cross-site"))
            .await
            .expect("answers");
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "G-SIGN5");
        // G-SIGN6: the code survived the refusal and redeems as a navigation.
        let response = console
            .router()
            .oneshot(next("none"))
            .await
            .expect("answers");
        assert_eq!(response.status(), StatusCode::SEE_OTHER, "G-SIGN6");
        assert!(
            response.headers().contains_key(header::SET_COOKIE),
            "G-SIGN6 sets the session cookie"
        );
    }
}

/// The console-router half of the ops acceptance: the route table is real, dispatch reaches the
/// declared handler, and the capability layer leaves legacy paths alone.
#[cfg(test)]
mod ops_http_tests {
    use super::ops::{self, capability::Refusal};
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use std::os::unix::fs::PermissionsExt;
    use tower::ServiceExt;

    /// N4: the frame relay's device is a door argument. A bare id and `panel://<id>` name the
    /// same machine, resolved in this workspace once with the door's existing 404 / 503 answers.
    /// A plain GET is enough to observe the pre-upgrade decision.
    fn panel_door_console(device: Option<&str>) -> Console {
        let mut console = real_console_with_frames(Some("ws://127.0.0.1:7738/ops/frames"));
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.ops.mode = ops::OpsMode::Relay;
            // A registered test device's `last_seen` is the load moment (1_000 ms); a later clock
            // makes an absent channel honestly offline rather than merely reconnecting.
            inner.now = Arc::new(|| 200_000);
            inner.ops_frames = ops::frames::FeedRegistry::new(ops::frames::FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
                None,
                device.map(str::to_owned),
            ));
        }
        console
    }

    /// The same door, loaded from a data dir whose registry was edited externally: the registry
    /// rows are what a restart reads, so a foreign owner is seen only after this reload.
    fn panel_door_console_from(data: &std::path::Path, device: &str) -> Console {
        let config = Config {
            operator_token_file: data.join("operator.token"),
            grant_key_file: data.join("grant.key"),
            data: data.to_path_buf(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: Some("ws://127.0.0.1:7738/ops/frames".to_owned()),
            ops_device_token_file: None,
            ops_frame_device: Some(device.to_owned()),
            version: "n4-test".to_owned(),
            entry_listener: false,
        };
        let mut console = Console::load_with_clock(&config, || 1_000).unwrap();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the console")
            .ops
            .mode = ops::OpsMode::Relay;
        console
    }

    fn panel_door_get(operator: &axum::http::HeaderValue) -> Request<Body> {
        Request::builder()
            .method("GET")
            .uri("/ops/frames")
            .header("authorization", operator.clone())
            .header("x-summrise-ops-capability", "ops:view:redacted")
            .body(Body::empty())
            .unwrap()
    }

    async fn panel_door_answer(
        router: Router,
        operator: &axum::http::HeaderValue,
    ) -> (StatusCode, Value) {
        let response = router.oneshot(panel_door_get(operator)).await.unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    fn test_device_id() -> String {
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        crate::hex::encode(&key.verifying_key().to_bytes())
    }

    #[tokio::test]
    async fn a_panel_uri_device_resolves_at_the_frames_door() {
        let id = test_device_id();
        let console = panel_door_console(Some(&format!("panel://{id}")));
        lock(&console.inner.devices)
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(
            body["error"], "device not connected",
            "resolution passed authz"
        );
    }

    #[tokio::test]
    async fn an_unknown_panel_device_is_a_404() {
        let console = panel_door_console(Some(&format!("panel://{}", "cd".repeat(32))));
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }

    #[tokio::test]
    async fn an_offline_panel_device_keeps_the_existing_503() {
        let id = test_device_id();
        let console = panel_door_console(Some(&format!("panel://{id}")));
        lock(&console.inner.devices)
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("the registered device has no channel");
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(body["error"], "device not connected");
    }

    #[tokio::test]
    async fn a_foreign_workspace_panel_device_answers_exactly_like_an_unknown_one() {
        let id = test_device_id();
        let foreign = "f0".repeat(16);
        let console = panel_door_console(Some(&format!("panel://{id}")));
        lock(&console.inner.devices)
            .register(&id, &id, None, &[3u8; 32], 1_000)
            .expect("the foreign row is first held here, as an external edit would leave it");
        let path = console.inner.data.join("devices.json");
        let rows: Vec<Value> =
            serde_json::from_slice(&std::fs::read(&path).expect("the registry is readable"))
                .expect("the registry is JSON");
        let rows: Vec<Value> = rows
            .into_iter()
            .map(|mut row| {
                if row["id"] == json!(id) {
                    row["owner"] = json!(foreign);
                }
                row
            })
            .collect();
        std::fs::write(
            &path,
            serde_json::to_vec(&rows).expect("the registry serializes"),
        )
        .expect("the registry is writable");

        let foreign_console =
            panel_door_console_from(&console.inner.data, &format!("panel://{id}"));
        let router = foreign_console.router();
        let operator = session_bearer(&foreign_console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        let unknown = panel_door_console(Some(&format!("panel://{id}")));
        let unknown_router = unknown.router();
        let (unknown_status, unknown_body) =
            panel_door_answer(unknown_router, &session_bearer(&unknown).await).await;
        assert_eq!(unknown_status, StatusCode::NOT_FOUND);
        assert_eq!(body, unknown_body, "the same answer, byte for byte");
        let rendered = body.to_string();
        assert!(
            !rendered.contains(&id),
            "the foreign id is not named: {rendered}"
        );
        assert!(
            !rendered.contains(&foreign),
            "its workspace is not named: {rendered}"
        );
    }

    #[tokio::test]
    async fn an_mcp_uri_at_the_frames_door_is_a_400_with_its_door() {
        let console = panel_door_console(Some("mcp://terminal"));
        let router = console.router();
        let operator = session_bearer(&console).await;
        let (status, body) = panel_door_answer(router, &operator).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(
            body["message"],
            "mcp:// addresses an MCP service; pass panel:// or a device id"
        );
    }

    /// A real console loaded from a throwaway data dir — no network, no edge, no env flag.
    pub(super) fn real_console() -> Console {
        real_console_with_frames(None)
    }

    /// The same console, with a frame upstream (and a grant-mode credential) configured, so the
    /// pre-upgrade frame checks are reachable.
    fn real_console_with_frames(upstream: Option<&str>) -> Console {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("m0-t4-router-{unique}"));
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join("operator.token");
        let key = dir.join("grant.key");
        for (path, secret) in [(&token, "11".repeat(32)), (&key, "22".repeat(32))] {
            std::fs::write(path, secret).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let config = Config {
            operator_token_file: token,
            grant_key_file: key,
            data: dir.clone(),
            bind: "127.0.0.1".parse().unwrap(),
            port: 0,
            access: None,
            trusted_proxy: None,
            ops_policy: OpsPolicy::default(),
            mesh_broker: None,
            mesh_broker_trust: summrise_mesh::BrokerTrust::default(),
            ops_frame_upstream: upstream.map(str::to_owned),
            ops_device_token_file: None,
            ops_frame_device: upstream.map(|_| "ab".repeat(32)),
            version: "m0-t4-test".to_owned(),
            entry_listener: false,
        };
        Console::load_with_clock(&config, || 1_000).unwrap()
    }

    fn route_table_router() -> Router {
        let mut router = Router::new();
        for route in ops::OPS_ROUTES {
            let handler: &'static str = route.handler;
            for method in route.methods {
                let method_router = match *method {
                    "GET" => axum::routing::get(move || async move { handler }),
                    "POST" => axum::routing::post(move || async move { handler }),
                    _ => unreachable!("the table only declares GET and POST"),
                };
                router = router.route(route.path, method_router);
            }
        }
        router
    }

    #[tokio::test]
    async fn every_declared_ops_route_registers_and_dispatches() {
        let router = route_table_router();
        let mut dispatched = Vec::new();
        for route in ops::OPS_ROUTES {
            for method in route.methods {
                let request = Request::builder()
                    .method(*method)
                    .uri(route.path)
                    .body(Body::empty())
                    .expect("a test request is buildable");
                let response = router
                    .clone()
                    .oneshot(request)
                    .await
                    .expect("the route is registered");
                assert_eq!(response.status(), StatusCode::OK, "{}", route.path);
                let bytes = axum::body::to_bytes(response.into_body(), 1024)
                    .await
                    .expect("the dispatch body is readable");
                assert_eq!(std::str::from_utf8(&bytes).unwrap(), route.handler);
                dispatched.push((*method, route.path));
            }
        }
        assert_eq!(dispatched.len(), 9, "one method per declared ops route");
    }

    #[test]
    fn off_flag_does_not_intercept_legacy_routes() {
        let viewer = ops::Viewer::default();
        for path in ["/events", "/audit", "/health", "/mcp", "/"] {
            assert!(
                !ops::is_ops_path(path),
                "{path} is not in the ops namespace"
            );
            assert!(
                ops::capability::authorize(&viewer, path, ops::OpsMode::Off, false).is_ok(),
                "the capability layer passes {path} through untouched"
            );
        }
        assert_eq!(
            ops::capability::authorize(&viewer, "/ops/query", ops::OpsMode::Off, false),
            Err(Refusal::Disabled)
        );
        assert!(
            ops::capability::authorize(&viewer, "/ops/health", ops::OpsMode::Off, false).is_ok()
        );
    }

    #[test]
    fn stubs_keep_route_semantics_without_frame_bytes() {
        for route in ops::OPS_ROUTES {
            if route.status.ends_with("stub") {
                assert!(
                    route.path.starts_with("/ops/frames") || route.path == "/ops/replay",
                    "only frame/replay doors are stubs: {}",
                    route.path
                );
            }
        }
    }

    /// A real, live operator session is the credential. A client-supplied capability header is
    /// never enough to authenticate an ops request.
    async fn session_bearer(console: &Console) -> HeaderValue {
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &console.inner.workspace_id(),
            Role::Admin,
            PrincipalId::OWNER,
        )
        .await;
        HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
    }

    /// The same bearer for a chosen role and workspace: the admin guard is a role AND a
    /// workspace check, so a test must be able to present each half.
    async fn session_bearer_as(
        console: &Console,
        role: Role,
        workspace: WorkspaceId,
    ) -> HeaderValue {
        let (_session, token) = new_session(
            &console.inner,
            "token",
            &workspace,
            role,
            PrincipalId::OWNER,
        )
        .await;
        HeaderValue::from_str(&format!("Bearer {}", crate::hex::encode(&token))).unwrap()
    }

    /// Register one device through the real `/devices` door and return the answer body.
    async fn register_a_device(console: &Console, router: Router, seed: u8) -> Value {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let id = crate::hex::encode(key.verifying_key().as_bytes());
        let now = (console.inner.now)();
        let code = lock(&console.inner.codes)
            .issue_for(now, &console.inner.workspace_id())
            .expect("a code")
            .0;
        let message = format!("register\n{id}\n{code}\n{now}");
        let signature = crate::hex::encode(&key.sign(message.as_bytes()).to_bytes());
        let body = json!({
            "id": id,
            "public_key": id.clone(),
            "code": code,
            "ts_ms": now,
            "signature": signature,
        });
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/devices")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    /// The workspace record is the provisioning source: an admin writes it once, any operator
    /// reads it, a delete clears it, and every refusal is the audited workspace shape.
    #[tokio::test]
    async fn the_workspace_mesh_record_is_admin_written_read_and_cleared() {
        let console = real_console();
        let router = console.router();
        let admin = session_bearer(&console).await;
        let pin = summrise_mesh::Identity::generate().public_hex();
        let call = |method: &str, bearer: HeaderValue, body: Option<Value>| {
            let mut request = Request::builder()
                .method(method)
                .uri("/workspace/mesh")
                .header("authorization", bearer);
            if body.is_some() {
                request = request.header("content-type", "application/json");
            }
            request
                .body(match body {
                    Some(body) => Body::from(body.to_string()),
                    None => Body::empty(),
                })
                .unwrap()
        };
        let answer = |response: Response| async move {
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            (status, body)
        };

        // Anonymous callers are refused with 401, like every `OperatorSession` route.
        for method in ["GET", "POST", "DELETE"] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri("/workspace/mesh")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{method} anonymous: location={:?}",
                response.headers().get("location")
            );
        }

        // RED: without the route this is a 404, not a record.
        let response = router
            .clone()
            .oneshot(call(
                "POST",
                admin.clone(),
                Some(json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone()]})),
            ))
            .await
            .unwrap();
        let (status, body) = answer(response).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["configured"], json!(true));
        assert_eq!(body["broker"], json!("https://broker.example.test:8443"));
        assert_eq!(body["pins"], json!([pin]));

        let (status, body) = answer(
            router
                .clone()
                .oneshot(call("GET", admin.clone(), None))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["pins"], json!([pin]), "the record reads back");

        // The audit names the broker origin and the pin count, never the pin.
        let row = console
            .inner
            .audit
            .newest(1)
            .await
            .into_iter()
            .next()
            .expect("one audit row");
        assert_eq!(row["kind"], "workspace.mesh");
        let detail = row["detail"].as_str().expect("a detail");
        assert!(
            detail.contains("https://broker.example.test:8443"),
            "{detail}"
        );
        assert!(detail.contains("pins=1"), "{detail}");
        assert!(
            !detail.contains(&pin),
            "the pin never enters the audit: {detail}"
        );

        // A member reads but cannot write; an admin of another workspace is refused the same way.
        let member = session_bearer_as(&console, Role::Member, console.inner.workspace_id()).await;
        let (status, body) = answer(
            router
                .clone()
                .oneshot(call("GET", member.clone(), None))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "a member may read: {body}");
        let (status, body) = answer(
            router
                .clone()
                .oneshot(call(
                    "POST",
                    member,
                    Some(json!({"broker": "http://127.0.0.1:8080", "pins": []})),
                ))
                .await
                .unwrap(),
        )
        .await;
        let member_for_delete =
            session_bearer_as(&console, Role::Member, console.inner.workspace_id()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], json!("workspace_policy_denied"));
        // A member's delete is refused by the same guard (the extractor resolves the session to
        // this workspace, so the role is the half a route test can present).
        let (status, body) = answer(
            router
                .clone()
                .oneshot(call("DELETE", member_for_delete, None))
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], json!("workspace_policy_denied"));

        // Validation is the mesh's one broker policy, applied to the record.
        for body in [
            json!({"broker": "https://broker.example.test:8443", "pins": []}),
            json!({"broker": "http://203.0.113.7:8080", "pins": []}),
            json!({"broker": "http://127.0.0.1:8080", "pins": [pin.clone()]}),
            json!({"broker": "https://broker.example.test:8443", "pins": ["zz"]}),
            json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone(), pin.clone()]}),
        ] {
            let (status, refused) = answer(
                router
                    .clone()
                    .oneshot(call("POST", admin.clone(), Some(body.clone())))
                    .await
                    .unwrap(),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body} -> {refused}");
        }

        let (status, body) =
            answer(router.oneshot(call("DELETE", admin, None)).await.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["configured"], json!(false));
        assert_eq!(body["pins"], json!([]));
    }

    /// A registration into a workspace with a record delivers it; without one the member is
    /// absent, never null.
    #[tokio::test]
    async fn the_registration_answer_carries_the_workspace_mesh_record_when_set() {
        let console = real_console();
        let router = console.router();
        let answer = register_a_device(&console, router.clone(), 9).await;
        assert!(
            answer.get("mesh").is_none(),
            "an unset record is absent, not null: {answer}"
        );

        // The admin writes the record through the route under test, then a second device
        // registers: the answer is the workspace's record, not a per-device fact.
        let pin = summrise_mesh::Identity::generate().public_hex();
        let admin = session_bearer(&console).await;
        let response = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/workspace/mesh")
                    .header("authorization", admin)
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({"broker": "https://broker.example.test:8443", "pins": [pin.clone()]})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::OK,
            "the record is written before it can be delivered"
        );
        let answer = register_a_device(&console, router, 10).await;
        assert_eq!(
            answer["mesh"],
            json!({"broker": "https://broker.example.test:8443", "pins": [pin]}),
            "the workspace record is delivered"
        );
    }

    /// The rotation drill: a real TLS broker is restarted on the same origin with its next
    /// identity, and the pin set - not the broker's identity - decides who still connects.
    #[tokio::test]
    async fn a_two_pin_trust_carries_a_client_across_a_broker_identity_swap() {
        use summrise_mesh::{Broker, BrokerTrust, Identity, Rendezvous, RendezvousError};

        let current = Identity::generate();
        let next = Identity::generate();
        let (current_pin, next_pin) = (current.public_bytes(), next.public_bytes());
        let peer = Identity::generate();
        let dial = |trust: BrokerTrust| {
            Rendezvous::new(peer.clone(), Vec::new(), 30_000)
                .with_timeout(std::time::Duration::from_secs(5))
                .with_broker_trust(trust)
        };

        // 1. The broker serves its current identity on a loopback origin.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback listener");
        let address = listener.local_addr().expect("the bound address");
        let broker_url = format!("https://{address}");
        let serving = tokio::spawn(async move {
            Broker::new()
                .serve_tls(listener, current)
                .await
                .expect("the drill broker serves")
        });
        dial(BrokerTrust::pinned(vec![current_pin]))
            .register(&broker_url)
            .await
            .expect("the current identity is trusted");

        // 2. The identity swaps: the same origin now presents the next key.
        serving.abort();
        let _ = serving.await;
        let mut rebound = None;
        for _ in 0..50 {
            match tokio::net::TcpListener::bind(address).await {
                Ok(listener) => {
                    rebound = Some(listener);
                    break;
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(20)).await,
            }
        }
        let listener = rebound.expect("the origin is bindable again after the swap");
        tokio::spawn(async move {
            Broker::new()
                .serve_tls(listener, next)
                .await
                .expect("the drill broker serves")
        });

        // 3. A client that trusted [old, next] still connects; the old pin alone now refuses,
        //    and the new pin alone connects.
        dial(BrokerTrust::pinned(vec![current_pin, next_pin]))
            .register(&broker_url)
            .await
            .expect("the rotation pin carries the client across the swap");
        assert!(
            matches!(
                dial(BrokerTrust::pinned(vec![current_pin]))
                    .register(&broker_url)
                    .await,
                Err(RendezvousError::PinMismatch)
            ),
            "the old pin alone refuses the new identity"
        );
        dial(BrokerTrust::pinned(vec![next_pin]))
            .register(&broker_url)
            .await
            .expect("the new identity is trusted on its own");
    }

    /// `GET /mesh` reports the trust this console would dial with: the pins are public keys, so
    /// naming them is safe, and `pinned` is what tells an operator a TLS broker is configured.
    #[tokio::test]
    async fn the_mesh_status_reports_the_pins_it_trusts() {
        let mut console = real_console();
        let pin = summrise_mesh::Identity::generate().public_hex();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            // A loopback endpoint nothing listens on: the probe fails fast, and the test is about
            // what the view reports, not about a live broker.
            inner.mesh_broker = Some("https://127.0.0.1:1".to_owned());
            inner.mesh_broker_trust = summrise_mesh::BrokerTrust::from_hex(Some(&pin), None, false)
                .expect("the pin is a public key");
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let response = router
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/mesh")
                    .header("authorization", operator)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let answer: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["broker"], json!("https://127.0.0.1:1"));
        assert_eq!(answer["pinned"], json!(true));
        assert_eq!(answer["pins"], json!([pin]));
    }

    /// Start a real broker on an ephemeral loopback port and return its origin.
    async fn start_test_broker() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("an ephemeral port binds");
        let address = listener.local_addr().expect("a bound address");
        tokio::spawn(async move {
            summrise_mesh::Broker::new()
                .serve(listener)
                .await
                .expect("the test broker serves");
        });
        format!("http://{address}")
    }

    /// Register `key`'s peer id at `broker`: registration alone is what readiness asks about.
    async fn register_test_peer(broker: &str, key: &SigningKey) {
        summrise_mesh::Rendezvous::new(
            summrise_mesh::Identity::from_private_bytes(key.to_bytes()),
            Vec::new(),
            30_000,
        )
        .register(broker)
        .await
        .expect("the test peer registers");
    }

    /// One operator GET, answered as `(status, JSON)`.
    async fn operator_get(console: &Console, uri: &str) -> (StatusCode, Value) {
        let router = console.router();
        let operator = session_bearer(console).await;
        let response = router
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri(uri)
                    .header("authorization", operator)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    /// **THE MESH VIEW NAMES EVERY ENDPOINT AND NO PEER.** The console's mesh answer is addresses
    /// and booleans: the configured order is kept, each endpoint says whether it answered, and
    /// nothing from the broker's table (a peer id, a registration count) is copied into it.
    #[tokio::test]
    async fn the_console_mesh_status_shows_each_endpoint_and_no_peer_id() {
        let mut console = real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            // Two loopback ports nothing listens on: the view is about the endpoints, not a live
            // broker.
            inner.mesh_broker = Some("http://127.0.0.1:1,http://127.0.0.1:2".to_owned());
        }

        let (status, answer) = operator_get(&console, "/mesh").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["broker"], json!("http://127.0.0.1:1"));
        let brokers = answer["brokers"]
            .as_array()
            .expect("the endpoints are one array");
        assert_eq!(
            brokers.len(),
            2,
            "one member per configured endpoint: {answer}"
        );
        assert_eq!(brokers[0]["url"], json!("http://127.0.0.1:1"));
        assert_eq!(brokers[1]["url"], json!("http://127.0.0.1:2"));
        for broker in brokers {
            let object = broker.as_object().expect("an endpoint is an object");
            let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                ["reachable", "url"],
                "an address and a boolean: {broker}"
            );
            assert_eq!(
                broker["reachable"],
                json!(false),
                "nothing listens on that port: {broker}"
            );
        }
        assert!(
            !answer.to_string().contains("peer"),
            "the view names no peer: {answer}"
        );
    }

    /// **A LIVE BROKER IS REACHABLE ON THE `/mesh` HEALTH PROBE.** `/health` is liveness
    /// independent of the registration table: no peer is registered at this broker, and the
    /// live endpoint still answers `reachable:true` while the dead one before it does not.
    #[tokio::test]
    async fn the_console_mesh_status_reports_a_live_broker_as_reachable() {
        let broker = start_test_broker().await;
        let mut console = real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some(format!("http://127.0.0.1:1,{broker}"));
        }

        let (status, answer) = operator_get(&console, "/mesh").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["broker"], json!("http://127.0.0.1:1"));
        let brokers = answer["brokers"]
            .as_array()
            .expect("the endpoints are one array");
        assert_eq!(
            brokers.len(),
            2,
            "one member per configured endpoint: {answer}"
        );
        assert_eq!(brokers[0]["url"], json!("http://127.0.0.1:1"));
        assert_eq!(brokers[0]["reachable"], json!(false));
        assert_eq!(brokers[1]["url"], json!(broker));
        assert_eq!(brokers[1]["reachable"], json!(true));
        for broker in brokers {
            let object = broker.as_object().expect("an endpoint is an object");
            let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
            keys.sort_unstable();
            assert_eq!(
                keys,
                ["reachable", "url"],
                "an address and a boolean: {broker}"
            );
        }
        assert!(
            !answer.to_string().contains("peer"),
            "the view names no peer: {answer}"
        );
    }

    /// **AN UNPARSEABLE CONFIGURATION IS NAMED, NOT EMPTIED.** A stored broker value the parser
    /// refuses (here an empty entry, set past startup validation on purpose) is refused whole
    /// on the mesh view: 502 naming the reason, never a silent `brokers:[]` under
    /// `configured:true`.
    #[tokio::test]
    async fn an_unparseable_mesh_broker_configuration_is_named_on_the_mesh_view() {
        let mut console = real_console();
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some("http://127.0.0.1:1,,http://127.0.0.1:2".to_owned());
        }

        let (status, answer) = operator_get(&console, "/mesh").await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["error"], json!("invalid_broker_configuration"));
        let detail = answer["detail"]
            .as_str()
            .expect("the refusal names its reason");
        assert!(
            detail.contains("empty entry"),
            "the parse reason is kept: {answer}"
        );
        assert!(
            answer["broker"].is_null(),
            "no unvalidated broker: {answer}"
        );
        assert_eq!(answer["brokers"], json!([]));
    }

    /// **AN UNPARSEABLE CONFIGURATION IS NAMED ON READINESS TOO.** The same bad stored value
    /// refuses the readiness route with the same error and detail before any fan-out, and the
    /// device's presence answer does not move: a configuration error is not an offline device.
    #[tokio::test]
    async fn an_unparseable_mesh_broker_configuration_is_named_on_the_readiness_route() {
        let mut console = real_console();
        let workspace = console.inner.workspace_id();
        let key = SigningKey::from_bytes(&[0x63; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some("http://127.0.0.1:1,,http://127.0.0.1:2".to_owned());
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
            inner
                .channels
                .test_bring_online(&workspace, &device_id, &[])
                .await;
        }
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a frame just arrived: the device is present"
        );

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
        assert_eq!(answer["configured"], json!(true));
        assert_eq!(answer["error"], json!("invalid_broker_configuration"));
        let detail = answer["detail"]
            .as_str()
            .expect("the refusal names its reason");
        assert!(
            detail.contains("empty entry"),
            "the parse reason is kept: {answer}"
        );
        assert_eq!(answer["brokers"], json!([]));
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a configuration failure changes no presence answer: {answer}"
        );
    }

    /// **A PANICKED PROBE STILL ANSWERS ITS ENDPOINT, IN PLACE.** `join_in_order` fills a lost
    /// task's slot at its own index: the surviving answer keeps its position and the list is
    /// never shortened or renumbered.
    #[tokio::test]
    async fn a_panicked_mesh_probe_still_answers_its_endpoint_in_place() {
        let urls = vec!["a".to_owned(), "b".to_owned()];
        let mut probes: tokio::task::JoinSet<(usize, String)> = tokio::task::JoinSet::new();
        probes.spawn(async move { (1, "b".to_owned()) });
        probes.spawn(async move { panic!("the probe task is lost") });
        let answers = join_in_order(&urls, probes, |url| format!("{url}-missing")).await;
        assert_eq!(
            answers,
            vec!["a-missing".to_owned(), "b".to_owned()],
            "len 2, order kept, the panic filled at its own index"
        );
    }

    /// **A FAILED PROBE DOES NOT SHORTEN THE READINESS BROKERS.** The fill for a probe that did
    /// not complete is a named `broker_unreachable` member in place: beside a live registration
    /// the route still answers 200, and alone it is the 502 with one member per endpoint.
    #[tokio::test]
    async fn a_failed_mesh_probe_does_not_shorten_the_readiness_brokers() {
        let lost = || Readiness::Failed {
            kind: "broker_unreachable",
            detail: "the mesh broker probe did not complete".to_owned(),
        };
        let answers = vec![
            ("http://a".to_owned(), lost()),
            ("http://b".to_owned(), Readiness::Registered(Vec::new())),
        ];
        let (status, answer) = readiness_body(&answers);
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["reachable"], json!(true), "{answer}");
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
        assert_eq!(brokers[0]["error"], json!("broker_unreachable"));
        assert!(
            brokers[1].get("error").is_none(),
            "an answer is not an error: {answer}"
        );

        let answers = vec![
            ("http://a".to_owned(), lost()),
            ("http://b".to_owned(), lost()),
        ];
        let (status, answer) = readiness_body(&answers);
        assert_eq!(status, StatusCode::BAD_GATEWAY, "{answer}");
        assert_eq!(answer["error"], json!("broker_unreachable"));
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
    }

    /// **A BROKER OUTAGE IS NOT A DEVICE OUTAGE.** The readiness route failing is a fact about the
    /// broker hop; presence is the console channel's answer and does not move.
    #[tokio::test]
    async fn a_dead_broker_is_not_an_offline_device() {
        let mut console = real_console();
        let workspace = console.inner.workspace_id();
        let key = SigningKey::from_bytes(&[0x5d; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some("http://127.0.0.1:1".to_owned());
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
            inner
                .channels
                .test_bring_online(&workspace, &device_id, &[])
                .await;
        }
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a frame just arrived: the device is present"
        );

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(
            status,
            StatusCode::BAD_GATEWAY,
            "the broker is dead: {answer}"
        );
        assert_eq!(answer["error"], json!("broker_unreachable"));
        assert!(
            console.inner.channels.online_for(&workspace, &device_id),
            "a broker failure changes no presence answer: {answer}"
        );
    }

    /// **ANY BROKER WITH THE REGISTRATION IS ENOUGH.** The readiness route asks every configured
    /// endpoint: a dead one is reported by name, and a registration at any live one answers yes.
    #[tokio::test]
    async fn the_readiness_route_is_reachable_if_any_broker_has_the_registration() {
        let broker = start_test_broker().await;
        let mut console = real_console();
        let key = SigningKey::from_bytes(&[0x5e; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        register_test_peer(&broker, &key).await;
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some(format!("http://127.0.0.1:1,{broker}"));
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
        }

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["reachable"], json!(true), "{answer}");
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers.len(), 2, "one member per endpoint: {answer}");
        assert_eq!(brokers[0]["reachable"], json!(false));
        assert_eq!(brokers[0]["error"], json!("broker_unreachable"));
        assert_eq!(brokers[1]["reachable"], json!(true));
        assert!(
            brokers[1].get("error").is_none(),
            "an answer is not an error"
        );
    }

    /// **A TIMEOUT IS NAMED PER ENDPOINT.** A broker that accepts the connection and never
    /// answers is a `broker_timeout` for that endpoint only; the other endpoint's registration
    /// still answers the route.
    #[tokio::test]
    async fn a_broker_that_times_out_is_reported_per_endpoint() {
        let hung = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("an ephemeral port binds");
        let hung_address = hung.local_addr().expect("a bound address");
        tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (socket, _) = hung.accept().await.expect("the listener accepts");
                held.push(socket);
            }
        });
        let broker = start_test_broker().await;
        let mut console = real_console();
        let key = SigningKey::from_bytes(&[0x5f; 32]);
        let device_id = crate::hex::encode(key.verifying_key().as_bytes());
        register_test_peer(&broker, &key).await;
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.mesh_broker = Some(format!("http://{hung_address},{broker}"));
            lock(&inner.devices)
                .register(&device_id, &device_id, None, &[9u8; 32], 1_000)
                .expect("the test device registers");
        }

        let (status, answer) = operator_get(&console, &format!("/fleet/{device_id}/mesh")).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["reachable"], json!(true), "{answer}");
        let brokers = answer["brokers"].as_array().expect("one array");
        assert_eq!(brokers[0]["reachable"], json!(false));
        assert_eq!(brokers[0]["error"], json!("broker_timeout"));
        assert_eq!(brokers[1]["reachable"], json!(true));
    }

    /// The real `Console::router`, not a synthetic table: two devices share one ring, the snapshot
    /// for one device hands back that device's cursor, and resuming from it cannot cross streams.
    #[tokio::test]
    async fn real_router_resumes_only_the_requested_device() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            for seq in 1..=4 {
                for device in ["dev-a", "dev-b"] {
                    buffer.push(&json!({
                        "source":"device_journal","boot":"b1","device":device,"seq":seq,
                        "kind":"agent.step","ui_card":"agent_step","run":"r1","device_id":device,
                        "args":"srm_secret"
                    }));
                }
            }
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: String| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let open = router
            .clone()
            .oneshot(get("/ops/events?device=dev-a".to_owned()))
            .await
            .unwrap();
        assert_eq!(open.status(), StatusCode::OK);
        let open = body(open).await;
        assert!(open["snapshot"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["device"] == "dev-a"));
        let cursor = open["snapshot"]["cursor"].as_str().unwrap().to_owned();
        assert_eq!(
            cursor, "ops:device_journal:-:b1:dev-a:4",
            "no cross-device handback"
        );

        let resume = router
            .clone()
            .oneshot(get(format!("/ops/query?device=dev-a&after={cursor}")))
            .await
            .unwrap();
        assert_eq!(resume.status(), StatusCode::OK);
        let resume = body(resume).await;
        assert_eq!(resume["events"].as_array().unwrap().len(), 0);
        assert_eq!(resume["gaps"].as_array().unwrap().len(), 0);
        assert_eq!(resume["next"], cursor);
        assert_eq!(resume["events"].as_array().unwrap().len(), 0);

        // A stub still answers through the real router with 501, not a silent 200.
        let stub = router
            .clone()
            .oneshot(get("/ops/frames".to_owned()))
            .await
            .unwrap();
        assert_eq!(stub.status(), StatusCode::NOT_IMPLEMENTED);

        // The legacy SSE route keeps its own gate: 401 from the operator gate, never a capability
        // refusal from the ops-only layer.
        let legacy = router
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(legacy.status(), StatusCode::UNAUTHORIZED);
        let legacy = body(legacy).await;
        assert!(legacy
            .get("error")
            .is_none_or(|e| e.as_str() != Some("capability_refused")));
    }

    /// `/ops/replay` through the real router sits behind the same ops gate as query/events:
    /// anonymous is 401 before any slice logic runs, an operator session replays exactly the
    /// requested seq slice, and a reversed range is an explicit 400.
    #[tokio::test]
    async fn real_router_replays_a_seq_slice_behind_the_ops_gate() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            for seq in 1..=4 {
                buffer.push(&json!({
                    "source":"device_journal","boot":"b1","device":"dev-a","seq":seq,
                    "kind":"agent.step","args":"srm_secret"
                }));
            }
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: String| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let anonymous = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/replay?device=dev-a&from_seq=2&to_seq=3")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);

        let replay = router
            .clone()
            .oneshot(get(
                "/ops/replay?device=dev-a&from_seq=2&to_seq=3".to_owned()
            ))
            .await
            .unwrap();
        assert_eq!(replay.status(), StatusCode::OK);
        let replay = body(replay).await;
        let seqs: Vec<u64> = replay["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, vec![2, 3]);
        assert_eq!(replay["count"], 2);
        assert_eq!(replay["last_cursor"], "ops:device_journal:-:b1:dev-a:3");
        assert_eq!(
            replay["frames"][0]["cursor"],
            "ops:device_journal:-:b1:dev-a:2"
        );

        let reversed = router
            .oneshot(get("/ops/replay?from_seq=3&to_seq=2".to_owned()))
            .await
            .unwrap();
        assert_eq!(reversed.status(), StatusCode::BAD_REQUEST);
        let reversed = body(reversed).await;
        assert_eq!(reversed["error"], "invalid_range");
    }

    /// The `mode` query is a pre-upgrade decision: an unsupported value is a 400 that echoes it,
    /// and the only supported value falls through to the stub's 501 (this request upgrades
    /// nothing).
    #[tokio::test]
    async fn frames_mode_query_is_validated_before_the_upgrade() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: &str| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        for mode in ["poll", ""] {
            let response = router
                .clone()
                .oneshot(get(&format!("/ops/frames?mode={mode}")))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let value = body(response).await;
            assert_eq!(value["error"], "unsupported_mode");
            assert_eq!(value["mode"], mode);
        }
        let live = router.oneshot(get("/ops/frames?mode=live")).await.unwrap();
        assert_eq!(live.status(), StatusCode::NOT_IMPLEMENTED);
    }

    /// The target query is validated before the upgrade: the alphabet is a 400, a target other
    /// than the fixed one is a 409, and the fixed/absent ones fall through to the stub's 501.
    #[tokio::test]
    async fn frames_target_query_is_validated_before_the_upgrade() {
        let mut console =
            real_console_with_frames(Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1"));
        {
            let inner = Arc::get_mut(&mut console.inner).expect("the test owns the console");
            inner.ops.mode = ops::OpsMode::Relay;
            // Token mode has no configured device, so the target checks stay the only subject.
            inner.ops_frames = ops::frames::FeedRegistry::new(ops::frames::FrameFeedSettings::new(
                Some("ws://127.0.0.1:7738/ops/frames?target=cdp-1".to_owned()),
                Some("server-token".to_owned()),
                None,
            ));
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let get = |uri: &str| {
            Request::builder()
                .method("GET")
                .uri(uri)
                .header("authorization", operator.clone())
                .header("x-summrise-ops-capability", "ops:view:redacted")
                .body(Body::empty())
                .unwrap()
        };
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let invalid = router
            .clone()
            .oneshot(get("/ops/frames?target=a/b"))
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body(invalid).await["error"], "target_invalid");

        let fixed = router
            .clone()
            .oneshot(get("/ops/frames?target=cdp-2"))
            .await
            .unwrap();
        assert_eq!(fixed.status(), StatusCode::CONFLICT);
        assert_eq!(body(fixed).await["error"], "target_fixed");

        for uri in ["/ops/frames?target=cdp-1", "/ops/frames"] {
            let allowed = router.clone().oneshot(get(uri)).await.unwrap();
            assert_eq!(
                allowed.status(),
                StatusCode::NOT_IMPLEMENTED,
                "{uri} passes the target checks"
            );
        }
    }

    /// Flag off: an ops request is refused *after* authentication, and no legacy byte or route
    /// changes. An anonymous request gets 401, not the flag's 503 — auth precedes the flag.
    #[tokio::test]
    async fn flag_off_keeps_legacy_bytes_and_refuses_ops_after_auth() {
        let console = real_console(); // env flag is unset in the test process
        assert_eq!(console.inner.ops.mode, ops::OpsMode::Off);
        let router = console.router();
        let operator = session_bearer(&console).await;
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let anonymous = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/query")
                    .header("x-summrise-ops-capability", "ops:view:redacted")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body(anonymous).await["error"], "unauthorized");

        let authenticated = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/query")
                    .header("authorization", operator.clone())
                    .header("x-summrise-ops-capability", "ops:view:redacted")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authenticated.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body(authenticated).await["error"], "ops_disabled");

        let legacy_health = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(legacy_health.status(), StatusCode::OK);
        let legacy_events = router
            .oneshot(
                Request::builder()
                    .uri("/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(legacy_events.status(), StatusCode::UNAUTHORIZED);
    }

    /// `/health` reports the staged cutover: the requested stage and the plane a call takes. With
    /// no route issuer in this build the plane is always the relay, whatever stage is requested.
    #[tokio::test]
    async fn health_reports_the_cutover_stage_and_the_plane_a_call_takes() {
        let console = real_console();
        let response = console
            .router()
            .oneshot(
                Request::builder()
                    .uri("/health")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        let features = &value["features"];
        let stage = features["cutover"].as_u64().expect("the stage is reported");
        assert!(stage <= 2, "0 legacy, 1 shadow, 2 cutover: {value}");
        assert_eq!(
            features["data_plane"],
            json!(0),
            "no route issuer means the relay: {value}"
        );
    }

    /// Local mounts the ops reads without relay, and the takeover door is authenticated,
    /// confirmed and audited before any receipt is returned.
    #[tokio::test]
    async fn local_mode_serves_ops_and_takeover_needs_auth_and_confirmation() {
        let mut console = real_console();
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            // Takeover is an action the server policy grants, not a header claim.
            inner.ops_policy.takeover = true;
        }
        // A takeover target is a device id, so the registry must know it. A real Ed25519 keypair
        // gives a self-certifying id; the channel token hash is irrelevant to this test.
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-a","seq":1,
                "kind":"agent.step","ui_card":"agent_step","device_id":"dev-a"
            }));
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };
        let query = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/ops/query?limit=5")
                    .header("authorization", operator.clone())
                    .header("x-summrise-ops-capability", "ops:view:redacted")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(query.status(), StatusCode::OK);
        let query = body(query).await;
        assert_eq!(query["events"].as_array().unwrap().len(), 1);
        assert_eq!(query["source_states"]["device"], "live");
        assert_eq!(query["source_states"]["relay"], "down");

        let takeover = |auth: bool, payload: &str| {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/ops/takeover")
                .header("x-summrise-ops-capability", "ops:takeover")
                .header("content-type", "application/json");
            if auth {
                builder = builder.header("authorization", operator.clone());
            }
            builder.body(Body::from(payload.to_owned())).unwrap()
        };
        let confirmed = format!(r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#);
        let unconfirmed_payload = format!(r#"{{"target":"{device_id}","lease_ms":30000}}"#);
        let anonymous = router
            .clone()
            .oneshot(takeover(false, &confirmed))
            .await
            .unwrap();
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body(anonymous).await["error"], "unauthorized");

        let unconfirmed = router
            .clone()
            .oneshot(takeover(true, &unconfirmed_payload))
            .await
            .unwrap();
        assert_eq!(unconfirmed.status(), StatusCode::FORBIDDEN);
        assert_eq!(body(unconfirmed).await["error"], "confirmation_required");

        let granted = router
            .clone()
            .oneshot(takeover(true, &confirmed))
            .await
            .unwrap();
        assert_eq!(granted.status(), StatusCode::OK);
        let granted = body(granted).await;
        assert_eq!(granted["receipt"]["recorded"]["kind"], "ops_takeover");
        assert_eq!(
            granted["receipt"]["recorded"]["device_id"].as_str(),
            Some(device_id.as_str())
        );
        assert_eq!(granted["device_ack"], "pending");

        // D8: a well-formed target that names no registered device is a 4xx refusal, never a 500.
        let unknown = router
            .clone()
            .oneshot(takeover(
                true,
                r#"{"target":"not-a-registered-device","lease_ms":30000,"confirm":true}"#,
            ))
            .await
            .unwrap();
        assert_eq!(
            unknown.status(),
            StatusCode::FORBIDDEN,
            "an unknown target is refused with a 4xx"
        );
        assert_eq!(body(unknown).await["error"], "invalid_takeover");
    }

    /// The header that used to *be* the capability is inert: with the policy off, a valid session
    /// plus `ops:takeover` is refused before the handler runs.
    #[tokio::test]
    async fn takeover_header_without_the_policy_is_refused() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Local;
        let router = console.router();
        let operator = session_bearer(&console).await;
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/ops/takeover")
                    .header("authorization", operator)
                    .header("x-summrise-ops-capability", "ops:takeover")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"target":"dev-a","lease_ms":30000,"confirm":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"], "capability_refused");
        // F-F: a refusal is an audit line too, and it carries the same principal actor.
        let audit = record_lines(&console, "audit");
        let denied = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_denied"))
            .expect("the refusal is audited");
        assert_eq!(denied["actor"], json!("session"));
    }

    /// The legacy headers are believed only from the peer `--trusted-proxy` names; the same header
    /// from anywhere else changes nothing.
    #[tokio::test]
    async fn ops_headers_are_believed_only_from_the_trusted_proxy() {
        let mut console = real_console();
        let trusted: IpAddr = "10.9.8.7".parse().unwrap();
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            inner.trusted_proxy = Some(trusted);
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let capability = |peer: Option<IpAddr>| {
            let mut request = Request::builder()
                .method("POST")
                .uri("/ops/capability")
                .header("authorization", operator.clone())
                .header("x-summrise-ops-viewer", "evil")
                .header("x-summrise-ops-capability", "ops:takeover ops:view")
                .body(Body::empty())
                .unwrap();
            if let Some(peer) = peer {
                request
                    .extensions_mut()
                    .insert(ConnectInfo(SocketAddr::from((peer, 4567))));
            }
            request
        };
        let json_body = |response: Response| async move {
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            serde_json::from_slice::<Value>(&bytes).unwrap()
        };

        let proxied = router
            .clone()
            .oneshot(capability(Some(trusted)))
            .await
            .unwrap();
        assert_eq!(proxied.status(), StatusCode::OK);
        let proxied = json_body(proxied).await;
        assert_eq!(proxied["viewer"], "evil");
        assert!(proxied["grants"]
            .as_array()
            .unwrap()
            .contains(&json!("ops:takeover")));

        let direct = router.oneshot(capability(None)).await.unwrap();
        assert_eq!(direct.status(), StatusCode::OK);
        let direct = json_body(direct).await;
        assert_eq!(direct["viewer"], "session");
        assert!(!direct["grants"]
            .as_array()
            .unwrap()
            .contains(&json!("ops:takeover")));
    }

    /// One of the console's records, oldest first: the read the integration tests make of
    /// `audit.db`, available here because the record crate is a regular dependency.
    fn record_lines(console: &Console, stem: &str) -> Vec<Value> {
        let path = console.inner.data.join(format!("{stem}.db"));
        if !path.exists() {
            return Vec::new();
        }
        let record =
            summrise_record::Record::open_file(&path, u64::MAX).expect("the console record opens");
        record
            .read_from(0)
            .expect("the record is readable")
            .iter()
            .map(|row| serde_json::from_str(&row.json).expect("a row is JSON"))
            .collect()
    }

    /// The heartbeat is a host push, not an anonymous one: its Bearer must verify as a principal,
    /// the audit attributes the row to that principal, and the client's `trace` is not an identity.
    #[tokio::test]
    async fn heartbeat_requires_a_verified_principal_and_audits_the_derived_actor() {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the only console handle")
            .ops
            .mode = ops::OpsMode::Relay;
        let router = console.router();
        let operator = session_bearer(&console).await;
        let payload = r#"{"step":7,"host":"10.0.0.9","phase":"running","trace":"attacker-trace"}"#;

        let post = |auth: Option<HeaderValue>| {
            let mut request = Request::builder()
                .method("POST")
                .uri("/ops/heartbeat")
                .header("content-type", "application/json");
            if let Some(value) = auth {
                request = request.header("authorization", value);
            }
            request.body(Body::from(payload.to_owned())).unwrap()
        };

        let missing = router.clone().oneshot(post(None)).await.unwrap();
        assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
        let invalid = router
            .clone()
            .oneshot(post(Some(HeaderValue::from_static("Bearer not-a-token"))))
            .await
            .unwrap();
        assert_eq!(invalid.status(), StatusCode::UNAUTHORIZED);
        let accepted = router.oneshot(post(Some(operator))).await.unwrap();
        assert_eq!(accepted.status(), StatusCode::OK);

        let audit = record_lines(&console, "audit");
        let heartbeat = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_heartbeat"))
            .expect("the accepted heartbeat is audited");
        assert_eq!(heartbeat["actor"], json!("session"));
        assert!(
            heartbeat.get("trace").is_none(),
            "the client trace is not an identity: {heartbeat}"
        );
        assert!(
            !audit
                .iter()
                .any(|line| line["trace"] == json!("attacker-trace")),
            "an attacker trace never reaches the audit: {audit:?}"
        );
        let denials = record_lines(&console, "denials");
        assert_eq!(
            denials.len(),
            2,
            "each rejected credential is one denial line: {denials:?}"
        );
        assert!(denials.iter().all(|line| line["kind"] == json!("denied")));
    }

    /// F-F: every ops audit line attributes the action to the authenticated principal, in the
    /// bounded `Operator::label` vocabulary, and a header cannot choose that actor.
    #[tokio::test]
    async fn ops_audit_lines_attribute_the_authenticated_principal() {
        let mut console = real_console();
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            inner.ops_policy.takeover = true;
        }
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        let router = console.router();
        let operator = session_bearer(&console).await;

        let view = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/ops/query?limit=5")
                    .header("authorization", operator.clone())
                    // Inert without `--trusted-proxy`: it may not become the audit actor.
                    .header("x-summrise-ops-viewer", "evil")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(view.status(), StatusCode::OK);

        let takeover = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/ops/takeover")
                    .header("authorization", operator)
                    .header("content-type", "application/json")
                    .header("x-summrise-ops-viewer", "evil")
                    .body(Body::from(format!(
                        r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(takeover.status(), StatusCode::OK);

        let audit = record_lines(&console, "audit");
        let view = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_view"))
            .expect("the read is audited");
        assert_eq!(view["actor"], json!("session"));
        let takeover = audit
            .iter()
            .find(|line| line["kind"] == json!("ops_takeover"))
            .expect("the takeover is audited");
        assert_eq!(takeover["actor"], json!("session"));
        assert!(
            audit.iter().all(|line| line["actor"] != json!("evil")),
            "a viewer header never becomes the audit actor: {audit:?}"
        );
    }

    /// F-D: an anonymous flood is refused into the denial log, bounded there, and never touches
    /// the operator's audit history -- including `/ops/health`, the one anonymous route that
    /// answers instead of refusing.
    #[tokio::test]
    async fn anonymous_ops_flood_is_bounded_by_the_denial_log() {
        let console = real_console();
        let router = console.router();
        let before = record_lines(&console, "audit");
        // One round probes every declared route and refuses on all but health; 14 rounds is
        // past the 100-line window without making the test spend a minute under load.
        for _ in 0..14 {
            for route in ops::OPS_ROUTES {
                for method in route.methods {
                    let response = router
                        .clone()
                        .oneshot(
                            Request::builder()
                                .method(*method)
                                .uri(route.path)
                                .body(Body::empty())
                                .unwrap(),
                        )
                        .await
                        .unwrap();
                    if route.path == "/ops/health" {
                        assert_eq!(
                            response.status(),
                            StatusCode::OK,
                            "health is the anonymous diagnostic"
                        );
                    } else {
                        assert_eq!(
                            response.status(),
                            StatusCode::UNAUTHORIZED,
                            "{} is refused without a credential",
                            route.path
                        );
                    }
                }
            }
        }
        assert_eq!(
            record_lines(&console, "audit"),
            before,
            "unauthenticated traffic never rotates the audit history"
        );
        let denials = record_lines(&console, "denials");
        let cap = crate::denials::DENIALS_PER_WINDOW as usize;
        let window = crate::denials::DENIAL_WINDOW_MS;
        assert!(
            denials.len() >= cap,
            "the flood is past the cap, so the cap was exercised: {}",
            denials.len()
        );
        // The bound is per window, not per file: a flood that spans a window boundary may leave
        // two windows' lines. The writer opens each window with a 429 summary line, so the lines
        // after each summary are exactly one window's.
        let mut in_window = 0;
        for line in &denials {
            if line["status"] == json!(429) {
                // The summary of the window that just ended; the next line opens a new window.
                in_window = 0;
                continue;
            }
            in_window += 1;
            assert!(
                in_window <= cap,
                "at most {cap} denial lines per {window} ms window, saw {in_window}: {denials:?}"
            );
        }
        assert!(denials.iter().all(|line| line["kind"] == json!("denied")));
        assert!(
            denials
                .iter()
                .any(|line| line["status"] == json!(401) && line["detail"] == json!("unauthorized")),
            "the refusal is the evidence: {denials:?}"
        );
    }

    /// F-F: the actor is bounded. `Operator::label` truncates any verified identity to 128
    /// characters, and the audit carries that label, never client text.
    #[test]
    fn the_audit_actor_label_is_bounded() {
        let operator = |via, email| Operator {
            email,
            via,
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        };
        for (via, email) in [
            ("access", "a".repeat(500)),
            ("proxy", "p".repeat(500)),
            ("access", "x@example.com".to_owned()),
        ] {
            let label = operator(via, Some(email)).label();
            assert!(label.chars().count() <= 128, "bounded: {label}");
        }
        assert_eq!(operator("session", None).label(), "session");
        assert_eq!(
            operator("access", Some("x@example.com".to_owned())).label(),
            "access:x@example.com"
        );
    }

    /// F-H: `ops:audit:read` was declared but never enforced, so it was removed. Neither viewer
    /// path may mint it again: the trusted-proxy header is canonicalised against a fixed
    /// vocabulary, and the principal path is a function of the policy's two booleans.
    #[test]
    fn the_retired_audit_grant_is_unreachable() {
        let request = Request::builder()
            .header(
                "x-summrise-ops-capability",
                "ops:audit:read,audit:read,ops:view,ops:view:redacted,ops:takeover,agent:heartbeat",
            )
            .body(())
            .unwrap();
        assert_eq!(
            ops::Viewer::from_headers(request.headers()).grants,
            vec![
                ops::Viewer::VIEW.to_owned(),
                ops::Viewer::REDACTED.to_owned(),
                ops::Viewer::TAKEOVER.to_owned(),
                ops::Viewer::HEARTBEAT.to_owned(),
            ],
            "a header asserting every known grant still mints no audit grant"
        );
        let operator = Operator {
            email: None,
            via: "session",
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        };
        for (view, takeover) in [(false, false), (true, false), (false, true), (true, true)] {
            let viewer = ops::Viewer::from_principal(&operator, &OpsPolicy { view, takeover });
            assert!(
                !viewer
                    .grants
                    .iter()
                    .any(|grant| grant.starts_with("ops:audit")),
                "no principal policy mints an audit grant: {:?}",
                viewer.grants
            );
        }
    }

    /// F-F: the sweep. Every route in the declared table goes through the gate, and every audit
    /// line any of them writes names the one bounded principal actor -- never a header.
    #[tokio::test]
    async fn every_ops_route_audits_the_bounded_principal_actor() {
        let mut console = real_console();
        let key = ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]);
        let device_id = crate::hex::encode(&key.verifying_key().to_bytes());
        {
            let inner =
                Arc::get_mut(&mut console.inner).expect("the test owns the only console handle");
            inner.ops.mode = ops::OpsMode::Local;
            inner.ops_policy = OpsPolicy {
                view: true,
                takeover: true,
            };
        }
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        {
            let mut buffer = console.inner.ops.buffer.lock().unwrap();
            buffer.push(&json!({
                "source":"device_journal","boot":"b1","device":"dev-a","seq":1,
                "kind":"agent.step","ui_card":"agent_step","device_id":"dev-a"
            }));
        }
        let router = console.router();
        let operator = session_bearer(&console).await;
        let before = record_lines(&console, "audit").len();

        for route in ops::OPS_ROUTES {
            for method in route.methods {
                // The one POST each door needs to reach its handler; the gate audits first.
                let body = match route.path {
                    "/ops/capability" => "{}".to_owned(),
                    "/ops/heartbeat" => {
                        r#"{"step":7,"host":"10.0.0.9","phase":"running","trace":"attacker-trace"}"#
                            .to_owned()
                    }
                    "/ops/takeover" => {
                        format!(r#"{{"target":"{device_id}","lease_ms":30000,"confirm":true}}"#)
                    }
                    _ => String::new(),
                };
                let mut request = Request::builder()
                    .method(*method)
                    .uri(route.path)
                    .header("authorization", operator.clone())
                    // Inert without `--trusted-proxy`: it may never become the audit actor.
                    .header("x-summrise-ops-viewer", "evil");
                if *method == "POST" {
                    request = request.header("content-type", "application/json");
                }
                let response = router
                    .clone()
                    .oneshot(request.body(Body::from(body)).unwrap())
                    .await
                    .expect("the declared route answers");
                assert_ne!(response.status(), StatusCode::NOT_FOUND, "{}", route.path);
            }
        }

        let audit = record_lines(&console, "audit");
        let written = &audit[before..];
        assert_eq!(
            written
                .iter()
                .filter(|line| line["kind"] == json!("ops_view"))
                .count(),
            ops::OPS_ROUTES.len(),
            "the gate audits every declared route: {written:?}"
        );
        for line in written {
            let actor = line["actor"]
                .as_str()
                .unwrap_or_else(|| panic!("every ops line names an actor: {line}"));
            assert_eq!(actor, "session", "{line}");
            assert!(actor.chars().count() <= 128, "the actor is bounded: {line}");
        }
        for kind in ["ops_capability", "ops_heartbeat", "ops_takeover"] {
            assert!(
                written.iter().any(|line| line["kind"] == json!(kind)),
                "{kind} is audited: {written:?}"
            );
        }
        assert!(written.iter().all(|line| line["actor"] != json!("evil")));
    }

    /// One MCP request, with the peer address axum's connect-info service would insert.
    fn mcp_request(
        uri: &str,
        authorization: Option<&str>,
        peer: Option<SocketAddr>,
    ) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri(uri)
            .header("content-type", "application/json")
            .header("accept", "application/json");
        if let Some(value) = authorization {
            builder = builder.header("authorization", value);
        }
        let mut request = builder
            .body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#))
            .expect("the request builds");
        if let Some(peer) = peer {
            request.extensions_mut().insert(ConnectInfo(peer));
        }
        request
    }

    /// The peer address a test request comes from.
    fn peer() -> SocketAddr {
        SocketAddr::from(([203, 0, 113, 7], 40_000))
    }

    /// **A REFUSED BEARER IS ATTRIBUTABLE AND NEVER STORED.**
    ///
    /// The denial row carries a truncated hash of the presented value, its length class, the
    /// route and the peer, so an operator can match a stale client against the token store. It
    /// carries neither the value nor a prefix of it: the hash is one-way and the length is a
    /// class, so the line cannot be replayed as the credential.
    #[tokio::test]
    async fn a_refused_bearer_is_fingerprinted_without_storing_it() {
        let console = real_console();
        let presented = format!("srm_{}", "11".repeat(32));
        let response = console
            .router()
            .oneshot(mcp_request(
                "/mcp/all",
                Some(&format!("Bearer {presented}")),
                Some(peer()),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["kind"], json!("denied"));
        assert_eq!(line["status"], json!(401));
        assert_eq!(line["detail"], json!("unknown_api_token"));
        let expected = &crate::tokens::hash_token(&presented)[..8];
        assert_eq!(line["credential_fp"], json!(expected));
        assert_eq!(line["credential_len"], json!("64-127"));
        assert_eq!(line["route"], json!("/mcp/all"));
        assert_eq!(line["source"], json!("203.0.113.7"));
        let text = line.to_string();
        assert!(
            !text.contains(&presented),
            "the token is never stored: {line}"
        );
        assert!(
            !text.contains(&presented[4..12]),
            "not even a token prefix beyond the public `srm_` convention: {line}"
        );
        assert!(
            line["detail"].as_str().expect("a detail").len() <= 200,
            "the detail stays bounded: {line}"
        );
    }

    /// The per-device door names its own route template, not the caller's path segment.
    #[tokio::test]
    async fn a_refused_bearer_on_a_device_door_names_that_route() {
        let console = real_console();
        let presented = format!("srm_{}", "22".repeat(32));
        let response = console
            .router()
            .oneshot(mcp_request(
                &format!("/mcp/{}", "ab".repeat(32)),
                Some(&format!("Bearer {presented}")),
                None,
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["route"], json!("/mcp/:id"));
        assert_eq!(
            line["credential_fp"],
            json!(&crate::tokens::hash_token(&presented)[..8])
        );
        assert!(
            line.get("source").is_none(),
            "no peer is recorded when axum gave none: {line}"
        );
    }

    /// A refusal with no credential still names where it came from: the route and the peer are
    /// the only attribution there is, and neither is caller-chosen.
    #[tokio::test]
    async fn a_refusal_without_a_bearer_still_names_the_route_and_source() {
        let console = real_console();
        let response = console
            .router()
            .oneshot(mcp_request("/mcp/all", None, Some(peer())))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let denials = record_lines(&console, "denials");
        let line = denials.last().expect("the refusal is a denial line");
        assert_eq!(line["route"], json!("/mcp/all"));
        assert_eq!(line["source"], json!("203.0.113.7"));
        assert!(
            line.get("credential_fp").is_none() && line.get("credential_len").is_none(),
            "there was no credential to fingerprint: {line}"
        );
    }

    /// The operator gate attributes a refusal on an ordinary route by its matched route, so the
    /// source of the 401s that never carried a credential is not lost either. The ops gate does
    /// the same for an ops path it refuses before dispatch.
    #[tokio::test]
    async fn an_operator_route_refusal_names_its_route_and_source() {
        let console = real_console();
        for uri in ["/tokens", "/ops/query"] {
            let mut request = Request::builder()
                .uri(uri)
                .body(Body::empty())
                .expect("the request builds");
            request.extensions_mut().insert(ConnectInfo(peer()));
            let response = console.router().oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");

            let denials = record_lines(&console, "denials");
            let line = denials.last().expect("the refusal is a denial line");
            assert_eq!(line["route"], json!(uri), "{uri}");
            assert_eq!(line["source"], json!("203.0.113.7"), "{uri}");
        }
    }

    /// A `txn_ended` JSON-RPC error gains a structured next step and keeps its own fields.
    #[test]
    fn a_txn_ended_error_names_the_next_call() {
        let mut reply = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 7,
            "error": {
                "code": -32000,
                "message": "runs.exec: txn_ended: that transaction has ended; begin a new one",
            },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Error(error) = reply else {
            panic!("the reply stays an error");
        };
        assert_eq!(error["id"], json!(7));
        assert_eq!(error["error"]["data"]["next"]["action"], json!("begin_txn"));
        assert_eq!(error["error"]["data"]["next"]["tool"], json!("txn.begin"));
        assert_eq!(error["error"]["data"]["next"]["reason"], json!("txn_ended"));
    }

    /// A tool-level `txn_ended` refusal gets the same data under `structuredContent`, merged.
    #[test]
    fn a_txn_ended_tool_refusal_merges_the_next_hint() {
        let mut reply = Reply::Result(json!({
            "content": [{ "type": "text", "text": "runs.exec: txn_ended: begin a new one" }],
            "isError": true,
            "structuredContent": { "txn": "txn-1" },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Result(result) = reply else {
            panic!("the reply stays a result");
        };
        assert_eq!(result["structuredContent"]["txn"], json!("txn-1"));
        assert_eq!(
            result["structuredContent"]["next"]["action"],
            json!("begin_txn")
        );
    }

    /// A `session_required` JSON-RPC error names the session step, bounded like every hint.
    #[test]
    fn a_session_required_error_names_the_session_step() {
        let mut reply = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "error": {
                "code": -32000,
                "message": "files.write: session_required: this call must ride a session",
            },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Error(error) = reply else {
            panic!("the reply stays an error");
        };
        assert_eq!(error["id"], json!(3));
        let next = &error["error"]["data"]["next"];
        assert_eq!(next["action"], json!("create_session"));
        assert_eq!(next["tool"], json!("terminal.create"));
        assert_eq!(next["reason"], json!("session_required"));
        let hint = next["hint"].as_str().expect("a hint");
        assert!(!hint.is_empty());
        assert!(
            hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
            "the hint stays bounded: {hint}"
        );
    }

    /// A tool-level `session_required` refusal merges its hint into structuredContent.
    #[test]
    fn a_session_required_tool_refusal_merges_the_next_hint() {
        let mut reply = Reply::Result(json!({
            "content": [{ "type": "text", "text": "txn.begin: session_required: create one" }],
            "isError": true,
            "structuredContent": { "hint": "the device's own field" },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Result(result) = reply else {
            panic!("the reply stays a result");
        };
        assert_eq!(
            result["structuredContent"]["hint"],
            json!("the device's own field"),
            "a device field is never overwritten"
        );
        assert_eq!(
            result["structuredContent"]["next"]["action"],
            json!("create_session")
        );
    }

    /// The full machine id the refusal came from: the value a caller passes as `device`.
    const REFUSING_DEVICE: &str =
        "4c718d6e44c83388c7e07bd0d811fa0b7cf22e2fced85d35d0021dd26b11f687";

    /// The top denial must hand the caller the exact recovery call: which tool, on which device,
    /// with which arguments, rather than an English instruction the agent has to reconstruct.
    #[test]
    fn a_session_required_hint_carries_the_exact_next_call_on_the_refusing_device() {
        let mut reply = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 9,
            "error": {
                "code": -32000,
                "message": "files.list: session_required: this call must ride a session",
            },
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Error(error) = reply else {
            panic!("the reply stays an error");
        };
        assert_eq!(
            error["error"]["message"],
            json!("files.list: session_required: this call must ride a session"),
            "the hint is additive; the device's refusal is untouched"
        );
        let next = &error["error"]["data"]["next"];
        assert_eq!(next["action"], json!("create_session"));
        assert_eq!(next["reason"], json!("session_required"));
        assert_eq!(next["call"]["tool"], json!("terminal.create"));
        assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
        assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
        let hint = next["hint"].as_str().expect("a hint");
        assert!(
            hint.contains("terminal.create"),
            "the prose names the next tool: {hint}"
        );
        assert!(
            hint.chars().count() <= crate::mcp::NEXT_HINT_MAX_CHARS,
            "the hint stays bounded: {hint}"
        );
    }

    /// A tool-level `session_required` refusal carries the same exact call under structuredContent.
    #[test]
    fn a_session_required_tool_refusal_carries_the_exact_next_call() {
        let mut reply = Reply::Result(json!({
            "content": [{ "type": "text", "text": "host.facts: session_required: create one" }],
            "isError": true,
        }));
        add_refusal_next_hint(&mut reply, REFUSING_DEVICE);
        let Reply::Result(result) = reply else {
            panic!("the reply stays a result");
        };
        let next = &result["structuredContent"]["next"];
        assert_eq!(next["call"]["tool"], json!("terminal.create"));
        assert_eq!(next["call"]["device"], json!(REFUSING_DEVICE));
        assert_eq!(next["call"]["arguments"]["kind"], json!("pty"));
    }

    /// Every other answer is left exactly as the device sent it.
    #[test]
    fn a_plain_refusal_is_not_given_a_next_hint() {
        let mut error = Reply::Error(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32000, "message": "runs.exec: txn_required: begin a transaction" },
        }));
        add_refusal_next_hint(&mut error, REFUSING_DEVICE);
        let Reply::Error(error) = error else {
            panic!("the reply stays an error");
        };
        assert!(
            error["error"].get("data").is_none(),
            "a refusal with no next step is unchanged: {error}"
        );

        let mut result = Reply::Result(json!({
            "content": [{ "type": "text", "text": "ok" }],
            "isError": false,
        }));
        add_refusal_next_hint(&mut result, REFUSING_DEVICE);
        let Reply::Result(result) = result else {
            panic!("the reply stays a result");
        };
        assert!(
            result.get("structuredContent").is_none(),
            "a success answer is unchanged: {result}"
        );
    }

    /// An ambiguous device argument names the machine id as the next step; a scope refusal does not.
    #[test]
    fn an_ambiguous_device_refusal_carries_the_machine_id_step() {
        let (message, data) = device_resolution_refusal("SAME", &DeviceResolution::Ambiguous);
        assert!(message.contains("ambiguous"), "{message}");
        assert_eq!(data["device"], json!("SAME"));
        assert_eq!(data["next"]["action"], json!("use_machine_id"));
        assert!(
            data["next"]["hint"]
                .as_str()
                .expect("a hint")
                .chars()
                .count()
                <= crate::mcp::NEXT_HINT_MAX_CHARS
        );

        let candidates = vec![
            DeviceRef {
                id: "a".to_owned(),
                name: None,
            },
            DeviceRef {
                id: "b".to_owned(),
                name: None,
            },
        ];
        let (message, data) =
            device_resolution_refusal("files", &DeviceResolution::AmbiguousService(candidates));
        assert!(message.contains("ambiguous"), "{message}");
        assert_eq!(data["next"]["action"], json!("use_machine_id"));

        // The scope refusal keeps its answer: same sentence shape, data with only the device.
        let (message, data) = device_resolution_refusal("elsewhere", &DeviceResolution::OutOfScope);
        assert!(message.contains("not permitted"), "{message}");
        assert_eq!(data, json!({ "device": "elsewhere" }));
    }

    /// A bare `runs.exec` is the one-shot's case; every explicit value keeps the old path.
    #[test]
    fn a_bare_runs_exec_is_the_only_one_shot() {
        let call = |tool: &str, arguments: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": tool, "arguments": arguments },
            })
        };
        assert!(bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname" })
        )));
        assert!(!bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname", "txn": "txn-1" })
        )));
        assert!(!bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname", "session": "session-1" })
        )));
        assert!(!bare_runs_exec(&call(
            "files.write",
            json!({ "path": "x", "content": "y" })
        )));
        // An empty txn is absent, the same rule tag_request applies.
        assert!(bare_runs_exec(&call(
            "runs.exec",
            json!({ "command": "hostname", "txn": "" })
        )));
    }

    /// The one-shot's ids join the run's own facts in the result the caller reads back.
    #[test]
    fn a_one_shot_result_carries_its_ids() {
        let one = OneShot {
            session: "session-1".to_owned(),
            txn: "txn-1".to_owned(),
        };
        let run = json!({ "id": "run-1", "exit_code": 0 });
        let mut reply = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "content": [{ "type": "text", "text": run.to_string() }],
                "isError": false,
                "structuredContent": run,
            }
        }));
        attach_one_shot_ids(&mut reply, &one);
        let Reply::Result(response) = reply else {
            panic!("a result")
        };
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("the run's text");
        let body: Value = serde_json::from_str(text).expect("the run's JSON");
        assert_eq!(body["txn"], json!("txn-1"));
        assert_eq!(body["session"], json!("session-1"));
        assert_eq!(body["auto"], json!(true));
        assert_eq!(body["exit_code"], json!(0), "the run's own facts are kept");
        assert_eq!(
            response["result"]["structuredContent"]["txn"],
            json!("txn-1")
        );
    }

    // ---- C4-4: one bump path, acknowledged delivery ----

    /// One console with a live control-capable device channel, an admin bearer and a member to
    /// revoke. Every bump site starts from a fresh one.
    async fn bump_site_console() -> (
        Console,
        String,
        crate::channels::TestChannel,
        HeaderValue,
        PrincipalId,
    ) {
        let mut console = real_console();
        Arc::get_mut(&mut console.inner)
            .expect("the test owns the console")
            .p3_principals = true;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let device_id = hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the test device registers");
        console
            .inner
            .channels
            .admit_for(&device_id, &console.inner.workspace_id());
        console.inner.channels.announce_control_state(&device_id, 1);
        let channel = console.inner.channels.open_for_test(&device_id).await;
        let bearer = session_bearer(&console).await;
        let target = PrincipalId::from_hex(&"cd".repeat(16)).expect("a principal id");
        assert!(
            lock(&console.inner.workspace)
                .join_member(
                    Member {
                        principal: target,
                        role: Role::Member,
                        joined_at_ms: 1_000,
                        label: None,
                    },
                    &console.inner.data,
                )
                .is_ok(),
            "the member joins"
        );
        (console, device_id, channel, bearer, target)
    }

    /// Every epoch bump reaches the connected device: the bump and the broadcast are one act.
    #[tokio::test]
    async fn every_bump_site_broadcasts_the_new_epoch() {
        #[derive(Clone, Copy, Debug)]
        enum Bump {
            DeviceRemoved,
            MemberRoleChanged,
            MemberRemoved,
        }

        for bump in [
            Bump::DeviceRemoved,
            Bump::MemberRoleChanged,
            Bump::MemberRemoved,
        ] {
            let (console, device_id, mut channel, bearer, target) = bump_site_console().await;
            let router = console.router();
            let before = lock(&console.inner.workspace).grant_epoch;
            let request = match bump {
                Bump::DeviceRemoved => Request::builder()
                    .method("DELETE")
                    .uri(format!("/fleet/{device_id}"))
                    .header(header::AUTHORIZATION, bearer.clone())
                    .body(Body::empty())
                    .expect("a request"),
                Bump::MemberRoleChanged => Request::builder()
                    .method("POST")
                    .uri(format!("/members/{}/role", target.as_hex()))
                    .header(header::AUTHORIZATION, bearer.clone())
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "role": "operator" }).to_string()))
                    .expect("a request"),
                Bump::MemberRemoved => Request::builder()
                    .method("POST")
                    .uri(format!("/members/{}/remove", target.as_hex()))
                    .header(header::AUTHORIZATION, bearer.clone())
                    .body(Body::empty())
                    .expect("a request"),
            };
            let response = router.oneshot(request).await.expect("the router answers");
            assert!(
                response.status().is_success(),
                "{bump:?}: {}",
                response.status()
            );

            let frame = tokio::time::timeout(Duration::from_secs(2), channel.next_control_frame())
                .await
                .unwrap_or_else(|_| panic!("{bump:?} wrote no control frame"));
            assert_eq!(
                frame["control"]["grant_epoch"].as_u64(),
                Some(before + 1),
                "{bump:?}: the frame carries the new epoch"
            );
        }
    }

    // ---- R48: a grant the target device can actually verify ----

    /// One real `POST /grants`; `capability` announces the device's pin before the call.
    async fn grant_for(
        console: &Console,
        device_id: &str,
        bearer: &HeaderValue,
        capability: bool,
    ) -> crate::grants::GrantEnvelope {
        if capability {
            console.inner.channels.announce_control_state(device_id, 1);
        }
        let request = Request::builder()
            .method("POST")
            .uri("/grants")
            .header(header::AUTHORIZATION, bearer.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "device_id": device_id, "tools": ["files.read"], "expires_in_s": 60 })
                    .to_string(),
            ))
            .expect("a request");
        let response = console
            .router()
            .oneshot(request)
            .await
            .expect("the router answers");
        assert_eq!(response.status(), StatusCode::OK, "the grant is issued");
        let bytes = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .expect("the answer is readable");
        serde_json::from_slice(&bytes).expect("a grant envelope")
    }

    /// A device that never advertised the pin gets a legacy grant a 2.0.47 verifier accepts;
    /// one that did advertise it keeps the epoch-bearing form — no downgrade. Neither path
    /// adds an authorization step or writes a second audit row.
    #[tokio::test]
    async fn an_old_device_gets_a_verifiable_legacy_grant_and_a_new_one_keeps_its_epoch() {
        let console = real_console();
        let key = ed25519_dalek::SigningKey::from_bytes(&[0x22; 32]);
        let device_id = hex::encode(&key.verifying_key().to_bytes());
        lock(&console.inner.devices)
            .register(&device_id, &device_id, None, &[3u8; 32], 1_000)
            .expect("the device registers");
        let bearer = session_bearer(&console).await;
        let workspace_epoch = lock(&console.inner.workspace).grant_epoch;
        assert!(workspace_epoch >= 1, "a workspace opens with an epoch");
        let verifying = console.inner.grant_key.verifying_key();

        // No status frame yet: the console has no pin capability for this device.
        let before = console.inner.audit.newest(50).await.len();
        let legacy = grant_for(&console, &device_id, &bearer, false).await;
        assert_eq!(
            legacy.grant.grant_epoch, 0,
            "no advertised pin means no epoch claim"
        );
        let canonical = crate::grants::canonical_2047(&legacy.grant);
        assert_eq!(
            summrise_core::grant::canonical_message(&legacy.grant),
            canonical,
            "the legacy message has no sixth line"
        );
        let bytes = hex::decode_64(&legacy.signature).expect("a 64-byte signature");
        verifying
            .verify_strict(
                canonical.as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&bytes),
            )
            .expect("the 2.0.47 device can verify the legacy grant");
        let rows = console.inner.audit.newest(50).await;
        assert_eq!(
            rows.len(),
            before + 1,
            "one POST writes exactly one audit row"
        );
        assert_eq!(rows[0]["detail"], json!("allow_destructive=false"));

        // The device then advertises the pin: the same handler signs the epoch-bearing form.
        let epoch = grant_for(&console, &device_id, &bearer, true).await;
        assert_eq!(
            epoch.grant.grant_epoch, workspace_epoch,
            "an advertised pin is not downgraded"
        );
        let canonical = summrise_core::grant::canonical_message(&epoch.grant);
        assert_ne!(
            canonical,
            crate::grants::canonical_2047(&epoch.grant),
            "the new device gets the sixth line"
        );
        let bytes = hex::decode_64(&epoch.signature).expect("a 64-byte signature");
        verifying
            .verify_strict(
                canonical.as_bytes(),
                &ed25519_dalek::Signature::from_bytes(&bytes),
            )
            .expect("a new device verifies the epoch grant");
    }
}
