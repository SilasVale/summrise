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

use crate::assertion::{self, MintRequest};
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
use crate::denials::Denials;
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
pub(crate) use calls::{consent_detail, AuditFacts, CallIdentity, LiveCall, RunningCall};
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
    cookie_session, end_session, hash_of, local_workspace, new_session, SESSION_COOKIE,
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
use self::operator::{MintCaller, Operator, OperatorSession};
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
/// The call vocabulary the route modules share: `http/calls.rs`.
mod calls;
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
/// The identity resolution behind every authenticated request: `http/identity.rs`.
mod identity;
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
/// The operator identities every authenticated route extracts: `http/operator.rs`.
mod operator;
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
/// The console state and its accessors: `http/state.rs`.
mod state;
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
/// The Inner writers: audit lines, denials and live call events: `http/writers.rs`.
mod writers;

pub use state::Console;
pub(crate) use state::{compressible, AppState, Inner};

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

/// A device id as the audit records it: canonical lowercase hex, or absent when the caller named
/// something that is not a 32-byte id at all. The audit is not a place for an arbitrary string.
fn audit_device_id(presented: &str) -> Option<String> {
    hex::decode_32(presented).map(|bytes| hex::encode(&bytes))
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
