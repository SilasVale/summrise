//! The console's remaining HTTP surface: operator session, the device channel, audit/journal
//! reads, the denial log, the installer and the device channel.
//!
//! C3b of C5b M3b removed the control-plane routes this module used to serve (enrollment,
//! registration, grants, tokens, fleet, static tools, workspace, members, peer resolution, mesh
//! and the principal-assertion mint): they live in `summrise-control` now. S5 P2/P3 retired the
//! `/ops/*` workspace, the three `/mcp*` doors, the terminal stream, `/activity/shot` and the live
//! tool catalogue. This module keeps the console rows that later slices still own (C5c-5 sessions,
//! S4b audit/journal/denials, C5e installer, C5d channel). The console serves no page and no
//! brand asset: the device entry is the page origin since C5c-3.
//!
//! One router, built once from a loaded [`Console`]. The handlers are thin on purpose: the
//! decisions live in `auth`, the moved domain stores and the audit/journal readers, and the router
//! only turns refusals into status codes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::compression::CompressionLayer;

use crate::audit::{Audit, Caller};
use crate::auth::{
    bearer_secret, constant_time_eq, new_session_token, random_32, Session, SESSION_LIFETIME_MS,
};
use crate::channels::ChannelRegistry;
use crate::config::{load_grant_key, load_operator_token, load_subkey, Config, StartupError};
use crate::denials::Denials;
use crate::devices::{Device, DeviceRegistry};
use crate::hex;
use crate::joins::JoinCodes;
use crate::tokens::Tokens;
use crate::workspace::{owns, Principal, PrincipalId, Role, Workspace, WorkspaceId};

pub(crate) use calls::{consent_detail, AuditFacts};
use health::health;
use join::join_workspace;
use middleware::{no_store, not_found};
use registration::device_channel;
use session::{authenticate, logout, session_probe};
pub(crate) use session::{new_session, SESSION_COOKIE};
use support::{Now, ALLOWED_ORIGINS_ENV, MAX_SESSIONS, RETRY_AFTER_MS, SECURE_COOKIE_ENV};

use self::forwarded::{
    clear_session_cookie, csrf_origin_ok, parse_allowed_origins, parse_secure_cookie,
    secure_cookie, session_cookie, sign_in_origin_refused, SecureCookieMode,
};
use self::mcp_wire::{operator_scope, owned_address, short_device_id, unknown_device};
use self::operator::OperatorSession;
use self::proxy::origin_gate;
pub(crate) use summrise_control::ApiError;

/// The audit/journal read routes (`/audit*`, `/journal*`, `/denials`): `http/audit.rs`.
mod audit;
/// Reading a `txn.begin` answer: an id, no tools, an open record, or a refusal: `http/begin.rs`.
mod begin;
/// The C4 control fact on the wire (the signed epoch frame and its broadcast): `http/c4.rs`.
mod c4;
/// The call vocabulary the route modules share: `http/calls.rs`.
mod calls;
/// The console's own constructors, device resolution and router: `http/console.rs`.
mod console;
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
/// The one surviving workspace-named route (`POST /join`): `http/join.rs`.
mod join;
/// The shared request readers and refusal vocabulary the channel and reads use:
/// `http/mcp_wire.rs`.
mod mcp_wire;
/// The request layers and fallback: `http/middleware.rs`.
mod middleware;
/// The operator identities every authenticated route extracts: `http/operator.rs`.
mod operator;
/// The CSRF-1 origin gate (`origin_gate`): `http/proxy.rs`.
mod proxy;
/// The device channel route (`/devices/:id/channel`): `http/registration.rs`.
mod registration;
/// Reading a device's answer: the tool result, its text and the numeric error code.
mod reply;
/// The operator's own session routes (`/auth`, `/session`, `/logout`): `http/session.rs`.
mod session;
/// The console state and its accessors: `http/state.rs`.
mod state;
/// The shared constants and clock type every submodule names through `super::`: `http/support.rs`.
mod support;
/// The link-state and silence vocabulary (`LinkState`, `LinkRefusal`): `http/transport.rs`.
mod transport;
/// The device-scope transaction the audit/journal exchange rides: `http/txn.rs`.
mod txn;
/// The shared wire helpers (audit id, sign-in answer, mutex/clock): `http/wire.rs`.
mod wire;
/// The Inner writers: audit lines and denials: `http/writers.rs`.
mod writers;

pub use state::Console;
pub(crate) use state::{compressible, AppState, Inner};
pub(crate) use wire::*;

use txn::{
    device_txn, forget_console_txn, request_arguments_mut, transaction_gone, TxnBook,
    TxnUnavailable,
};

/// A real console for the kept-route unit tests.
#[cfg(test)]
mod test_support;
