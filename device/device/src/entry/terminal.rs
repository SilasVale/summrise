//! C3_6 N8: `GET /terminal/:device/:session/stream` as server-sent events.
//!
//! The handler is the cookie gate, then one feed per `(device, session)` instance key, then one
//! viewer writing the upstream's frames as they arrive. The first viewer of a feed opens the one
//! upstream stream and drives it with [`fanout`], every later viewer only subscribes; the registry
//! replaces a terminal feed at most once, and the opener owns that row's cleanup after its relay
//! returns.
//!
//! S2: the only upstream opener is [`ProductionTerminalStreams`] — the hub's device-addressed
//! mesh grant stream door (or the same target admission/producer in-process for the hub's own
//! device). The retired console stream opener fallback is gone: a door with no opener answers the
//! closed `503 entry_upstream_unavailable`.
//!
//! Frames are relayed verbatim: the entry does not parse or rewrite the console's
//! `output`/`end`/`fault` event blocks (U-C36-6, default branch A, same as N6). The entry only
//! writes terminal frames of its own for the endings the upstream did not describe: a viewer that
//! fell behind gets one `fault` and its stream closes (U-C36-11 A for this route), and an upstream
//! failure/idle/budget end gets one synthesized `fault` carrying the closed [`StreamEnd::code`].
//! A clean upstream end writes nothing: the upstream's own terminal block was already relayed,
//! and without parsing shapes the entry cannot know whether one was.
//!
//! Cursor: the page always reconnects with `?from=N` (U-C36-5 B), which is forwarded in the query
//! verbatim; the `cursor` member of the stream call is that same value, or a `Last-Event-ID` that
//! is a `u64`, via [`upstream_cursor`] - text that is not a number is never smuggled into it.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, Request, StatusCode};
use axum::response::Response;
use serde_json::{json, Map, Value};
use summrise_protocol::{EntryCall, ENTRY_OP_STREAM_REQUEST};

use super::auth::{assertion_text, random_hex, AuthError, CookieJar};
use super::door::{c36_route_id, entry_error, DoorState, FeedKey};
use super::routes::RouteId;
use super::stream::{fanout, upstream_cursor, FeedEvent, RelayLimits, StreamEnd, Viewer};
use super::upstream::UpstreamError;

mod control;
mod handler;
mod opener;
mod refusal;
mod request;
mod sse;

pub(crate) use handler::terminal_stream_handler;
pub(crate) use opener::ProductionTerminalStreams;
use refusal::{auth_refusal, capacity_refusal, upstream_refusal};
use request::{cursor_from, stream_request_body};
use sse::sse_response;

/// A comment frame written when the upstream is quiet, so a proxy does not drop a live stream.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

#[cfg(test)]
mod tests;
