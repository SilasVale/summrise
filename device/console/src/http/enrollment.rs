//! The operator's device pairing routes (`/enroll`, `/enroll/status`): minting one one-time code
//! and reading the live capacity facts, with the too-many-codes refusal they share.
//!
//! Split from `http.rs` as one contiguous section. The router in `http.rs` still owns the path
//! registration; this module owns the handler bodies and the shapes on their wire. Its reach into
//! the parent is the shared seams every operator route uses: `AppState`, the `OperatorSession`
//! gate and the enrollment codes' own vocabulary.

use super::*;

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
pub(super) async fn enroll(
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
pub(super) async fn enroll_status(
    State(app): State<AppState>,
    _: OperatorSession,
) -> Json<EnrollmentStatus> {
    let now = (app.now)();
    Json(lock(&app.codes).status(now))
}
