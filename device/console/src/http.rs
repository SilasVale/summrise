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
#[cfg(test)]
use ed25519_dalek::Signer;
use ed25519_dalek::{Signature, SigningKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::compression::CompressionLayer;

use crate::assertion::{self, DeviceScope, MintRequest};
use crate::audit::{Absence, Audit, Caller};
use crate::auth::{
    bearer_secret, constant_time_eq, new_session_token, random_32, Session, SESSION_LIFETIME_MS,
};
use crate::channels::{
    ChannelRegistry, Reply, RequestAuth, RequestError, StreamDenied, MAX_PRESENCE_ROWS,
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
use crate::grants::{self, GrantEnvelope, GrantError, VerifyError};
use crate::hex;
use crate::joins::JoinCodes;
use crate::mcp::{DeviceRef, McpWorkspaceDenied};
use crate::tokens::{Token, TokenError, TokenKind, TokenMeta, Tokens};
use crate::workspace::{
    owns, MeshTrust, Principal, PrincipalId, Role, StoredMesh, Workspace, WorkspaceId,
    WS_DEVICE_DENIED, WS_STREAM_DENIED,
};
use summrise_console_page::Page;
use summrise_core::session_arg;
use summrise_protocol::enrollment::EnrollmentEnvelope;
use summrise_protocol::{
    AssertionEnvelope, ServiceUri, UriScheme,
};

use access::{create_grant, create_token, list_tokens, revoke_token, rotate_token};
use c4::broadcast_epoch;
use capture::remember_capture;
use enrollment::{enroll, enroll_status};
use fleet::{list_connections, remove_connection, remove_device, rename_device, save_connection};
use fleet_views::list_devices;
use health::health;
use login_link::login_link;
use middleware::{no_store, not_found, ops_capability_gate};
use mcp::{aggregate_mcp, proxy_mcp, standard_mcp};
use mesh::{device_mesh_readiness, mesh_status};
use registration::{device_channel, register_device};
use reply::{
    error_code, error_message, reply_detail, tool_failure,
    TOOL_REFUSED_STATUS,
};
use runs::{merge_run_evidence, run_detail, run_verdict, NO_ERROR_KIND};
use session::{authenticate, logout, session_probe};
pub(crate) use session::{
    cookie_session, end_session, hash_of, local_workspace, new_session, AccessReport, SESSION_COOKIE,
};
use tools::{live_tool_catalogue, tool_catalogue};

use self::forwarded::{
    clear_session_cookie, csrf_origin_ok, login_link_cross_site, parse_allowed_origins,
    parse_secure_cookie, secure_cookie, session_cookie, sign_in_origin_refused, SecureCookieMode,
};
use self::mcp_wire::{
    bearer_unauthorized, bounded_detail, device_door, ensure_registered, invalid_bearer,
    invalid_protocol_request, jsonrpc_error, live_token, mint_aggregate_scope_from,
    mint_token_scope_from, operator_scope, owned_address, refuse_token, requested_arguments,
    requested_tool, resolve_device, short_device_id, token_door, unknown_device, verify_presented,
    TokenRefusal,
};
use self::proxy::{access_sign_in, origin_gate, proxy_reply};
use self::transport::{failure_for, LinkRefusal};

/// The access credential routes (`/grants`, `/tokens*`): `http/access.rs`.
mod access;
/// The aggregate `device` argument's resolution: `http/aggregate_resolution.rs`.
mod aggregate_resolution;
/// The audit/journal read routes (`/audit*`, `/journal*`, `/denials`, `/activity/shot`):
/// `http/audit.rs`.
mod audit;
/// Reading a `txn.begin` answer: an id, no tools, an open record, or a refusal: `http/begin.rs`.
mod begin;
/// The C4 control fact on the wire (the signed epoch frame and its broadcast): `http/c4.rs`.
mod c4;
/// The screen-capture evidence: reading a `screen.capture` answer and remembering it for
/// `/activity/shot`: `http/capture.rs`.
mod capture;
/// The operator's device pairing routes (`/enroll`, `/enroll/status`): `http/enrollment.rs`.
mod enrollment;
/// The fleet device administration routes (`/fleet/:id/connections*`, `/fleet/:id/name`):
/// `http/fleet.rs`.
mod fleet;
/// The fleet listing views (`GET /fleet`): `http/fleet_views.rs`.
mod fleet_views;
/// The release-installer routes (`/installer`, `/installer/download`): `http/installer.rs`.
/// The forwarded-request metadata and CSRF-1 gate (`forwarded_https` .. `clear_session_cookie`):
/// `http/forwarded.rs`.
mod forwarded;
/// The unauthenticated status route (`/health`) and the C4 delivery counts it reports:
/// `http/health.rs`.
mod health;
/// The release-installer routes (`/installer`, `/installer/download`): `http/installer.rs`.
mod installer;
/// The one surviving `/next` route (`GET /next`): `http/login_link.rs`.
mod login_link;
/// The request layers and fallback: `http/middleware.rs`.
mod middleware;
/// The MCP transports (`/mcp`, `/mcp/all`, `/mcp/:id`): `http/mcp.rs`.
mod mcp;
/// The MCP request/answer plumbing and the door/token vocabulary it refuses with:
/// `http/mcp_wire.rs`.
mod mcp_wire;
/// The mesh routes (`/mesh`, `/fleet/:id/mesh`): `http/mesh.rs`.
mod mesh;
/// The device-facing routes (`/devices`, `/devices/:id/channel`): `http/registration.rs`.
mod registration;
// The whole `/ops/*` surface lives in namespaced modules. The path attribute keeps the console
// router the single registration owner without adding a crate-root module another task might edit.
#[path = "ops/mod.rs"]
mod ops;
/// The page-host role's glue: the reads, the stamp and the `/events` gate.
mod page_host;
/// The proxy path (`proxy_operator` .. `proxy_reply`): `http/proxy.rs`.
mod proxy;
/// Reading a device's answer: the tool result, its text, the error detail and the refusal status.
mod reply;
/// The run answer's interpretation: its structured body, failure facts, audit detail, output
/// evidence and live-frame verdict.
mod runs;
/// The operator's own session routes (`/auth`, `/session`, `/logout`): `http/session.rs`.
mod session;
/// The terminal stream (`/terminal/:device/:session/stream`): `http/terminal_stream.rs`.
mod terminal_stream;
/// The tool catalogue routes (`/tools`, `/fleet/:id/tools`): `http/tools.rs`.
mod tools;
/// The transport-failure mapping (status, sentence, audit detail): `http/transport.rs`.
mod transport;
/// The console's own transaction book, its begin/commit/forget lifecycle and the terminal close
/// path that ends a session's record: `http/txn.rs`.
mod txn;
/// How long a parked call may take: the wait bounds for `runs.exec` and `terminal.read`:
/// `http/wait.rs`.
mod wait;
/// The workspace routes (`/workspace*`, `/peer/resolve`, `/members*`, `/join`): `http/workspace.rs`.
mod workspace;

use txn::{
    add_refusal_next_hint, attach_one_shot_ids, copy_transaction_answer, device_txn,
    exchange_tagged, finish_closed_session, forget_console_txn, request_arguments_mut, tag_request,
    transaction_gone, TaggedExchange, TaggedFailure, TxnBook, TxnUnavailable,
};
#[cfg(test)]
use txn::{bare_runs_exec, OneShot};
use wait::{call_wait, poll_is_silent, RUNS_MAX_PROXY_WAIT};

/// How far a device's clock may be from the console's when it registers: five minutes.
const REGISTRATION_SKEW_MS: u64 = 5 * 60 * 1000;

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
            crate::audit::AUDIT_MAX_BYTES,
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
            .route("/workspace", get(workspace::read_workspace))
            .route("/workspace/policy", post(workspace::set_workspace_policy))
            .route("/workspace/grants", post(workspace::grant_workspace_device))
            // The service ACL narrows the same-workspace default, and a share is the only
            // cross-workspace path: four admin writes, each one audit row.
            .route(
                "/workspace/services",
                post(workspace::grant_workspace_service),
            )
            .route(
                "/workspace/services/revoke",
                post(workspace::revoke_workspace_service),
            )
            .route(
                "/workspace/shares",
                post(workspace::share_workspace_service),
            )
            .route(
                "/workspace/shares/revoke",
                post(workspace::revoke_workspace_share),
            )
            // The peer door: one node asks to reach a service another node registered. One
            // authentication, one tenancy decision, one audit row.
            .route("/peer/resolve", post(workspace::resolve_peer))
            // T4: the one mesh broker record a workspace provisions to its devices. Any operator
            // reads it; an admin sets or clears it (the audited `workspace_policy_denied` shape).
            .route(
                "/workspace/mesh",
                get(workspace::read_workspace_mesh)
                    .post(workspace::set_workspace_mesh)
                    .delete(workspace::clear_workspace_mesh),
            )
            // P3-5 principals: one read for any member, admin-only member writes, and a join code
            // that needs no prior session. The flag off answers 404, as if none were registered.
            .route("/members", get(workspace::list_members))
            .route(
                "/members/join-codes",
                post(workspace::issue_member_join_code),
            )
            .route("/join", post(workspace::join_workspace))
            .route("/members/:id/role", post(workspace::set_member_role))
            .route("/members/:id/remove", post(workspace::remove_member))
            .route("/mcp", post(proxy_mcp))
            .route("/mcp/all", post(aggregate_mcp))
            .route("/mcp/:id", post(standard_mcp))
            // **THE TERMINAL'S OUTPUT AS ONE OPEN STREAM.** The page asked for each chunk with a
            // `terminal.read` long-poll, so every answer cost a request and the device had no reader
            // parked between them; a stream keeps the read parked and writes each answer down the
            // connection the moment it lands, which is the shape the device's own panel always had.
            .route(
                "/terminal/:device/:session/stream",
                get(terminal_stream::terminal_stream),
            )
            .route("/audit", get(audit::list_audit))
            // **THE INSTALLER THE CONSOLE WAS GIVEN.** The deployment stages
            // `SummriseSetup-<version>.exe` in `<data>/installer/`, and these two routes turn that
            // file into the Add-a-machine flow's download: the facts a person checks first, then
            // the bytes. The page is the operator's own, so the session `/audit` needs is the gate
            // here too. A console whose deployment staged nothing says so; it does not fail.
            .route("/installer", get(installer::installer_facts))
            .route("/installer/download", get(installer::installer_download))
            // **A RANGE LEAVES AS A FILE.** `/audit?from=&to=` draws a range; this answers the same
            // lines as JSON Lines, oldest first, with the filename and headers that make the file a
            // portable fact instead of a screenshot of a page. Bounded by the same scan rule as the
            // query, and a range the bound cannot prove is refused rather than silently shortened.
            .route("/audit/export", get(audit::export_audit))
            // **WHAT THE WINDOW READS.** `/audit` answers lines; this answers the file those lines
            // came from — its name, size, both ends, the one older generation, and the retention
            // rule as configured. The page states it once beside the cap sentence: that sentence
            // says what is drawn, this fact says what is read.
            .route("/audit/source", get(audit::audit_source))
            // **THE DAY, NOT THE WINDOW.** `/audit` is a bounded window; this is the local calendar
            // day, scanned backwards from the newest line to the same midnight the page's timeline
            // cuts at. The hub's day line and Activity's header read it; the window sentence keeps
            // describing the fetched window.
            .route("/audit/day", get(audit::audit_day))
            // **THE JOIN ACROSS THE TWO RECORDS.** One proxied call is a console line and a machine
            // journal pair that share `trace.call`. Only the machine can say which pairs it still
            // holds, so this route asks its own `journal.get` over the channel, once per Activity
            // window, and relays the answer. It is a read about the window, not an operator action:
            // it writes no audit line and no live event.
            .route("/audit/join", get(audit::audit_join))
            // **WHAT THE MACHINE ITSELF RECORDED.** Activity draws what the console proxied, but a
            // call that never came through here — the device's own panel, a mesh peer, a direct
            // loopback client — lives only in the machine's journal, and after a reload it exists
            // nowhere the page can reach. The machine summarises the window; this route asks for it
            // and relays the rows field by field. It is a read about the window the page draws, not
            // an operator action: it writes no audit line and no live event, and the trace it mints
            // is what keeps the machine's own `call.*` pair for the read out of Activity.
            .route("/journal/read", get(audit::journal_read))
            .route("/journal/day", get(audit::journal_day))
            // **THE FRAME ITSELF, NOT A DATA URL.** A screenshot can be megabytes; the event carries
            // a same-origin path and this route answers the bytes, behind the same operator gate the
            // page and `/audit` already use. The store is memory only, so an id that a restart or an
            // older capture forgot is a JSON 404, never a broken image.
            .route("/activity/shot/:device/:id", get(audit::activity_shot))
            // The same read as `/audit`, over the unauthenticated-refusal log. Operator-only: the
            // log holds what probing looks like, and it is surfaced read-only.
            .route("/denials", get(audit::list_denials))
            // **THE AI OPS SURFACE — REGISTERED ONCE, OWNED HERE.** The whole table is in
            // `ops::OPS_ROUTES`; M0 gave real query/events/capability/heartbeat/health handlers, and
            // the replay and indexed frame-pack doors are implemented in their own modules. The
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
            .append(&crate::audit::Entry {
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
                &crate::audit::Entry {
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
        .append(&crate::audit::Entry {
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
    use super::runs::{run_body, run_evidence};
    use super::middleware::not_found;
    use super::tools::catalogue_from_tools;
    use super::transport::{age_sentence, LinkState};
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
            workspace::require_admin(&app, &Principal::admin(here))
                .await
                .is_ok(),
            "this workspace's admin may write"
        );

        for principal in [
            Principal::member(here),
            Principal::operator(here),
            Principal::admin(Workspace::fixture(0x22).id),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_admin(&app, &principal)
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
                workspace::require_operator(&app, &principal).await.is_ok(),
                "{principal:?} may call"
            );
        }
        for principal in [
            Principal::member(here),
            Principal::operator(Workspace::fixture(0x22).id),
        ] {
            let refusal = workspace::require_operator(&app, &principal)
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
        assert_eq!(capture::screen_png(&text).as_deref(), Some("QUJD"));

        let image = Reply::Result(json!({
            "content": [{ "type": "image", "data": "QUJD", "mimeType": "image/png" }],
        }));
        assert_eq!(capture::screen_png(&image).as_deref(), Some("QUJD"));

        let nested = Reply::Result(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "content": [{ "type": "image", "data": "QUJD" }] },
        }));
        assert_eq!(capture::screen_png(&nested).as_deref(), Some("QUJD"));

        assert_eq!(
            capture::screen_png(&Reply::Error(json!({ "error": {} }))),
            None
        );
        let failed = Reply::Result(json!({
            "content": [{ "type": "image", "data": "QUJD" }],
            "isError": true,
        }));
        assert_eq!(capture::screen_png(&failed), None);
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

    /// A service name is a routing hint only after ids and device names: one in-scope device that
    /// registered it is the answer, and none stays the unknown-device refusal.
    /// Several machines offering one service are never resolved by order: the candidates are
    /// carried back so the refusal can name them, and the sentence stays bounded.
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
mod ops_http_tests;
