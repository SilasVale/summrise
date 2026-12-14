//! The audit and journal read routes: the operator's own log window and range export
//! (`/audit`, `/audit/export`, `/audit/source`, `/audit/day`), the join across the two records
//! (`/audit/join`), the machine journal's own read and day count (`/journal/read`,
//! `/journal/day`), the remembered screen capture (`/activity/shot/:device/:id`), and the
//! unauthenticated-refusal log (`/denials`).
//!
//! Split from `http.rs` (R1 third cut) as the seam map's audit/journal cluster. The router in
//! `http.rs` still owns every path registration; this module owns the handler bodies and their
//! wire shapes, split by family into submodules, and what remains here is the remembered capture
//! and the denial log. Its reach into the parent is read-only plus the shared seams every operator
//! route uses: `AppState`, the `OperatorSession` gate and `ApiError`.
//!
//! The families: the log window, day, source and export routes (`audit/log.rs`), the journal
//! exchange every journal-reading route asks through (`audit/exchange.rs`), the join
//! (`audit/join.rs`), and the machine journal's read and day count (`audit/journal.rs`). Their
//! handlers are re-exported here at `pub(super)`, so the router keeps reading `audit::<handler>`.

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

use crate::workspace::WS_CAPTURE_DENIED;

use super::{ApiError, AppState, OperatorSession};

pub(super) use self::join::audit_join;
pub(super) use self::journal::{journal_day, journal_read};
use self::log::log_limit;
pub(super) use self::log::{audit_day, audit_source, export_audit, list_audit, LogQuery};

/// The console-owned journal exchange both journal-reading routes ask through:
/// `http/audit/exchange.rs`.
mod exchange;
/// The audit/journal join (`/audit/join`) and its wire shapes: `http/audit/join.rs`.
mod join;
/// The machine journal's read and day count (`/journal/*`) and their wire shapes:
/// `http/audit/journal.rs`.
mod journal;
/// The audit log's read routes (`/audit*`) and their query shapes: `http/audit/log.rs`.
mod log;

/// `GET /activity/shot/:device/:id`: one remembered screen capture, exactly as the device sent it.
///
/// The event's `evidence.shot` names this path, and the operator's session is the gate: the image is
/// their own screen, so an unauthenticated read gets no bytes. An id that was never stored, has been
/// evicted, or belongs to another device is a JSON 404 — a page can say "this frame is gone" instead
/// of drawing a broken image.
pub(super) async fn activity_shot(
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
pub(super) async fn list_denials(
    State(app): State<AppState>,
    _: OperatorSession,
    Query(query): Query<LogQuery>,
) -> Result<Json<Vec<Value>>, ApiError> {
    Ok(Json(app.denials.newest(log_limit(query.limit)?).await))
}
