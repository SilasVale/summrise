//! The console's remaining HTTP surface: health, the entry-principal gate, the device channel and
//! the installer.
//!
//! C3b of C5b M3b removed the control-plane routes this module used to serve (enrollment,
//! registration, grants, tokens, fleet, static tools, workspace, members, peer resolution, mesh
//! and the principal-assertion mint): they live in `summrise-control` now. S5 P2/P3 retired the
//! `/ops/*` workspace, the three `/mcp*` doors, the terminal stream, `/activity/shot` and the live
//! tool catalogue; T4b retired the console's eight J rows (`/audit*`, `/journal*`, `/denials`),
//! which the hub entry now serves. C5c-5 retired the console's own browser session: `/auth`,
//! `/session`, `/logout`, `/join`, the legacy session store, the session cookie, the CSRF origin
//! gate and the typed operator token are gone. A browser signs in at the hub entry; the console believes
//! only the entry principal the entry dispatch verified in-process. This module keeps the console
//! rows that later slices still own (C5e installer, C5d channel, `/health`). The console serves no
//! page and no brand asset: the device entry is the page origin since C5c-3.
//!
//! One router, built once from a loaded [`Console`]. The handlers are thin on purpose: the
//! decisions live in the moved domain stores, and the router only turns refusals into status
//! codes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use ed25519_dalek::SigningKey;
use serde_json::Value;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::compression::CompressionLayer;

use crate::audit::{Audit, Caller};
use crate::channels::ChannelRegistry;
use crate::config::{load_grant_key, load_subkey, Config, StartupError};
use crate::denials::Denials;
use crate::devices::DeviceRegistry;
use crate::hex;
use crate::tokens::Tokens;
use crate::workspace::{Principal, Workspace, WorkspaceId};

pub(crate) use calls::{consent_detail, AuditFacts};
use health::health;
use middleware::{no_store, not_found};
use registration::device_channel;
use support::Now;

use self::operator::OperatorSession;
pub(crate) use summrise_control::ApiError;

/// The C4 control fact on the wire (the signed epoch frame and its broadcast): `http/c4.rs`.
mod c4;
/// The call vocabulary the route modules share: `http/calls.rs`.
mod calls;
/// The console's own constructors, device resolution and router: `http/console.rs`.
mod console;
/// The unauthenticated status route (`/health`) and the C4 delivery counts it reports:
/// `http/health.rs`.
mod health;
/// The identity resolution behind every authenticated request: the entry principal:
/// `http/identity.rs`.
mod identity;
/// The release-installer routes (`/installer`, `/installer/download`): `http/installer.rs`.
mod installer;
/// The request layers and fallback: `http/middleware.rs`.
mod middleware;
/// The entry-principal extractor every authenticated route takes: `http/operator.rs`.
mod operator;
/// The device channel route (`/devices/:id/channel`): `http/registration.rs`.
mod registration;
/// The console state and its accessors: `http/state.rs`.
mod state;
/// The shared constants and clock type every submodule names through `super::`: `http/support.rs`.
mod support;
/// The shared wire helpers (audit id, sign-in answer, mutex/clock): `http/wire.rs`.
mod wire;
/// The Inner writers: audit lines and denials: `http/writers.rs`.
mod writers;

pub use state::Console;
pub(crate) use state::{compressible, AppState, Inner};
pub(crate) use wire::*;

/// A real console for the kept-route unit tests.
#[cfg(test)]
mod test_support;
