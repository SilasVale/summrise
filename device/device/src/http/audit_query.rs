//! Query parsing for `GET /api/group/audit`: a bounded newest-page limit and an optional strict
//! `before_ms` cursor for loading older Activity pages.

use serde::Deserialize;

/// Raw query values before validation.
#[derive(Deserialize)]
pub(super) struct AuditQuery {
    pub(super) limit: Option<String>,
    pub(super) before_ms: Option<String>,
}

/// Validate `limit` (default 50, clamp 1..=1000) and `before_ms` (optional positive millisecond
/// timestamp). Errors are `(code, message)` pairs for the handler's 400 answer.
pub(super) fn parse(
    query: &AuditQuery,
) -> Result<(u64, Option<u64>), (&'static str, &'static str)> {
    let limit = match query.limit.as_deref().map(str::trim) {
        None | Some("") => 50u64,
        Some(raw) => raw
            .parse::<u64>()
            .map(|value| value.clamp(1, 1_000))
            .map_err(|_| {
                (
                    "invalid_limit",
                    "limit must be a whole number from 1 to 1000",
                )
            })?,
    };
    let before_ms = match query.before_ms.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(raw) => Some(raw.parse::<u64>().ok().filter(|value| *value > 0).ok_or((
            "invalid_before_ms",
            "before_ms must be a positive whole millisecond timestamp",
        ))?),
    };
    Ok((limit, before_ms))
}
