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
use summrise_protocol::{AssertionEnvelope, ServiceUri, UriScheme};

use access::{create_grant, create_token, list_tokens, revoke_token, rotate_token};
use c4::broadcast_epoch;
use capture::remember_capture;
use enrollment::{enroll, enroll_status};
use fleet::{list_connections, remove_connection, remove_device, rename_device, save_connection};
use fleet_views::list_devices;
use health::health;
use login_link::login_link;
use mcp::{aggregate_mcp, proxy_mcp, standard_mcp};
use mesh::{device_mesh_readiness, mesh_status};
use middleware::{no_store, not_found, ops_capability_gate};
use registration::{device_channel, register_device};
use reply::{error_code, error_message, reply_detail, tool_failure, TOOL_REFUSED_STATUS};
use runs::{merge_run_evidence, run_detail, run_verdict, NO_ERROR_KIND};
use session::{authenticate, logout, session_probe};
pub(crate) use session::{
    cookie_session, end_session, hash_of, local_workspace, new_session, AccessReport,
    SESSION_COOKIE,
};
use tools::{live_tool_catalogue, tool_catalogue};

use self::api_error::ApiError;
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
/// The console's refusal shape and its HTTP rendering: `http/api_error.rs`.
mod api_error;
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
/// The console's own constructors, device resolution and router: `http/console.rs`.
mod console;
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
/// The MCP transports (`/mcp`, `/mcp/all`, `/mcp/:id`): `http/mcp.rs`.
mod mcp;
/// The MCP request/answer plumbing and the door/token vocabulary it refuses with:
/// `http/mcp_wire.rs`.
mod mcp_wire;
/// The mesh routes (`/mesh`, `/fleet/:id/mesh`): `http/mesh.rs`.
mod mesh;
/// The request layers and fallback: `http/middleware.rs`.
mod middleware;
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
mod tests;


/// The console-router half of the ops acceptance: the route table is real, dispatch reaches the
/// declared handler, and the capability layer leaves legacy paths alone.
#[cfg(test)]
mod ops_http_tests;
