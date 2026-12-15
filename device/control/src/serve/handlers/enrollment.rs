//! The operator's device pairing routes (`/enroll`, `/enroll/status`): minting one one-time
//! code and reading the live capacity facts, with the too-many-codes refusal they share.
//!
//! Ported from the console's `http/enrollment.rs`: the caller is the entry-verified principal
//! (`ControlCaller`), the codes live in the control role's `codes` store, and the code carries
//! the verified principal's issuer workspace, never anything from the request.

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;

use crate::codes::{EnrollmentStatus, IssueError, ENROLLMENT_TTL_MS};

use super::super::error::ApiError;
use super::super::state::{ControlCaller, ControlState};
use super::super::wire::EnrollResponse;
use super::{deny, record};

/// The refusal for a hub that already holds [`crate::codes::MAX_OUTSTANDING_CODES`] pairing
/// codes. The machine code stays `too_many_codes`; the sentence says when a slot frees, and
/// `retry_after_ms` / `Retry-After` carry the exact wait.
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
pub async fn enroll(
    State(state): State<ControlState>,
    caller: ControlCaller,
) -> Result<Json<EnrollResponse>, ApiError> {
    // The code carries the verified principal's issuer workspace, never anything from the request.
    let principal = caller.principal();
    let now = state.now_ms();
    let (issued, status) = {
        let mut codes = state
            .role()
            .codes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let issued = codes.issue_for(now, &principal.workspace);
        let status = codes.status(now);
        (issued, status)
    };
    let (code, expires_at_ms) = match issued {
        Ok(issued) => issued,
        Err(IssueError::TooMany) => {
            // The cap is not a fault the operator can fix by pressing again; the sentence says
            // when a slot frees, so the page can offer a wait instead of a dead end.
            return Err(deny(&state, None, too_many_codes(now, status)).await);
        }
        Err(IssueError::Storage) => return Err(deny(&state, None, ApiError::internal()).await),
    };

    record(&state, "enroll", None, StatusCode::OK, None).await;

    Ok(Json(EnrollResponse {
        code,
        expires_at_ms,
        status,
    }))
}

/// `GET /enroll/status`: the live, non-secret capacity facts for an authenticated member.
pub async fn enroll_status(
    State(state): State<ControlState>,
    _caller: ControlCaller,
) -> Json<EnrollmentStatus> {
    let now = state.now_ms();
    let status = state
        .role()
        .codes
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .status(now);
    Json(status)
}
