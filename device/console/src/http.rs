//! The console's remaining HTTP surface: operator session, the device channel, the live tool
//! catalogue, the MCP doors, the terminal stream, audit/journal reads, `/ops/*`, the installer and
//! the page host.
//!
//! C3b of C5b M3b removed the control-plane routes this module used to serve (enrollment,
//! registration, grants, tokens, fleet, static tools, workspace, members, peer resolution, mesh
//! and the principal-assertion mint): they live in `summrise-control` now. This module keeps the
//! console rows that the later slices still own (C5c-5 sessions, S3 terminal, S4/S5 MCP, S4b/S5
//! audit/journal/denials, S5 ops/channel/live-tools, C5e installer) and the page host.
//!
//! One router, built once from a loaded [`Console`]. The handlers are thin on purpose: the
//! decisions live in `auth`, the moved domain stores and the MCP plumbing, and the router only
//! turns refusals into status codes.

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

use crate::audit::{Absence, Audit, Caller};
use crate::auth::{
    bearer_secret, constant_time_eq, new_session_token, random_32, Session, SESSION_LIFETIME_MS,
};
use crate::channels::{
    ChannelRegistry, Reply, RequestAuth, RequestError, StreamDenied, MAX_PRESENCE_ROWS,
};
#[cfg(test)]
use crate::config::AccessConfig;
use crate::config::{
    load_grant_key, load_operator_token, load_ops_device_token, load_subkey, Config, OpsPolicy,
    StartupError,
};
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
use summrise_protocol::{AssertionEnvelope, ServiceUri, UriScheme};

pub(crate) use calls::{consent_detail, AuditFacts, CallIdentity, LiveCall, RunningCall};
use capture::remember_capture;
use guards::require_operator;
use health::health;
use join::join_workspace;
use login_link::login_link;
use mcp::{aggregate_mcp, proxy_mcp, standard_mcp};
use middleware::{no_store, not_found, ops_capability_gate};
use registration::device_channel;
use reply::{error_code, error_message, reply_detail, tool_failure, TOOL_REFUSED_STATUS};
use runs::{merge_run_evidence, run_detail, run_verdict, NO_ERROR_KIND};
use session::{authenticate, logout, session_probe};
pub(crate) use session::{
    cookie_session, end_session, hash_of, local_workspace, new_session, SESSION_COOKIE,
};
use support::{
    Now, ALLOWED_ORIGINS_ENV, BUSY_RETRY_AFTER_MS, MAX_SESSIONS, MAX_STANDARD_MCP_BODY_BYTES,
    PROXY_IDENTITY_HEADER, REGISTRATION_SKEW_MS, RETRY_AFTER_MS, SECURE_COOKIE_ENV,
};
use tools::live_tool_catalogue;

pub(crate) use summrise_control::ApiError;
use self::forwarded::{
    clear_session_cookie, csrf_origin_ok, login_link_cross_site, parse_allowed_origins,
    parse_secure_cookie, secure_cookie, session_cookie, sign_in_origin_refused, SecureCookieMode,
};
use self::mcp_wire::{
    bearer_unauthorized, bounded_detail, carried_certificate, device_door, ensure_registered,
    invalid_bearer, invalid_protocol_request, jsonrpc_error, live_token, mint_aggregate_scope_from,
    mint_token_scope_from, operator_scope, owned_address, refuse_token, requested_arguments,
    requested_tool, resolve_device, short_device_id, token_door, unknown_device, verify_presented,
    TokenRefusal,
};
use self::operator::{Operator, OperatorSession};
use self::proxy::{access_sign_in, origin_gate, proxy_reply};
use self::transport::{failure_for, LinkRefusal};

/// The aggregate `device` argument's resolution: `http/aggregate_resolution.rs`.
mod aggregate_resolution;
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
/// The release-installer routes (`/installer`, `/installer/download`): `http/installer.rs`.
/// The forwarded-request metadata and CSRF-1 gate (`forwarded_https` .. `clear_session_cookie`):
/// `http/forwarded.rs`.
mod forwarded;
/// The role guards the MCP door and terminal stream still share: `http/guards.rs`.
mod guards;
/// The unauthenticated status route (`/health`) and the C4 delivery counts it reports:
/// `http/health.rs`.
mod health;
/// The identity resolution behind every authenticated request: `http/identity.rs`.
mod identity;
/// The release-installer routes (`/installer`, `/installer/download`): `http/installer.rs`.
mod installer;
/// The one surviving workspace-named route (`POST /join`): `http/join.rs`.
mod join;
/// The one surviving `/next` route (`GET /next`): `http/login_link.rs`.
mod login_link;
/// The MCP transports (`/mcp`, `/mcp/all`, `/mcp/:id`): `http/mcp.rs`.
mod mcp;
/// The MCP request/answer plumbing and the door/token vocabulary it refuses with:
/// `http/mcp_wire.rs`.
mod mcp_wire;
/// The request layers and fallback: `http/middleware.rs`.
mod middleware;
/// The operator identities every authenticated route extracts: `http/operator.rs`.
mod operator;
/// The device channel route (`/devices/:id/channel`): `http/registration.rs`.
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
/// The shared constants and clock type every submodule names through `super::`: `http/support.rs`.
mod support;
/// The terminal stream (`/terminal/:device/:session/stream`): `http/terminal_stream.rs`.
mod terminal_stream;
/// The live tool catalogue route (`/fleet/:id/tools`): `http/tools.rs`.
mod tools;
/// The transport-failure mapping (status, sentence, audit detail): `http/transport.rs`.
mod transport;
/// The console's own transaction book, its begin/commit/forget lifecycle and the terminal close
/// path that ends a session's record: `http/txn.rs`.
mod txn;
/// How long a parked call may take: the wait bounds for `runs.exec` and `terminal.read`:
/// `http/wait.rs`.
mod wait;
/// The shared wire helpers (audit id, sign-in answer, mutex/clock): `http/wire.rs`.
mod wire;
/// The Inner writers: audit lines, denials and live call events: `http/writers.rs`.
mod writers;

pub use state::Console;
pub(crate) use state::{compressible, AppState, Inner};
pub(crate) use wire::*;

use txn::{
    add_refusal_next_hint, attach_one_shot_ids, copy_transaction_answer, device_txn,
    exchange_tagged, finish_closed_session, forget_console_txn, request_arguments_mut, tag_request,
    transaction_gone, TaggedExchange, TaggedFailure, TxnBook, TxnUnavailable,
};
#[cfg(test)]
use txn::{bare_runs_exec, OneShot};
use wait::{call_wait, poll_is_silent, RUNS_MAX_PROXY_WAIT};

/// The console-router half of the ops acceptance: the route table is real, dispatch reaches the
/// declared handler, and the capability layer leaves legacy paths alone.
#[cfg(test)]
mod ops_http_tests;
