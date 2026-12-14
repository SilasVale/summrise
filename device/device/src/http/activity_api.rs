//! The `/activity` page's data: the bounded audit tail projected into rows and one page.
//!
//! [`activity_api`] answers the JSON the transcript page reads; the crate's
//! [`crate::activity`] module owns the row/page vocabulary, and the router in [`crate::http`]
//! mounts the handler beside the other panel routes.

use super::*;

/// `GET /api/activity?after=<boot>.<seq>&limit=<n>`: the transcript's rows for the page's poll.
///
/// Loopback and this boot's panel token, like the other panel reads. Without a cursor the answer is
/// the newest `limit` rows, oldest first, with `more` saying older rows exist. With a cursor,
/// `next` is the greatest begin-`seq` among the new rows (the caller's cursor when none arrived),
/// `limit` bounds the new begins only, and every row whose `end` landed after the cursor is
/// included outside that cap as an update for a running call. A cursor naming another boot is
/// treated as no cursor, so a page open across a restart starts from the newest window instead of
/// answering nothing. `counts` is always the whole window's counts, so the header does not go
/// stale.
pub(super) async fn activity_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    Query(query): Query<ActivityQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    // The same dual-read as the panel routes: this boot's panel token first, so a request that
    // carries it never verifies (and so never burns) a principal proof; otherwise only a
    // verified C1 principal, bound to exactly this request, is an authority. A proof admitted
    // here cannot be replayed at another door because the replay log is shared across the
    // process. The legacy frames-only console grant is not a panel credential: it belongs to
    // the ops frames door, and no `/api/activity` client presents it. The answer stays the
    // generic `unauthorized` so a caller learns nothing about which check refused it.
    if !app.panel_authorized(&headers) {
        let Some(device_id) = app.console_auth.device_id.as_deref() else {
            return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
        };
        let target = format!("panel:{device_id}");
        let principal = app.principal_door(&target);
        let request = page_api_binding(&method, &uri);
        let admitted = authorize_page_api(
            app.console_auth.c1_verify.then_some(&principal),
            &app.console_auth,
            &headers,
            &request,
            now_ms().max(0) as u64,
        );
        if !matches!(admitted, Ok(crate::ops_console::Admission::Principal(_))) {
            return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
        }
    }

    let facts = activity_facts(&app, None, None);
    let rows = facts
        .audit
        .as_deref()
        .map(|audit| activity::rows(audit, facts.now_ms, facts.boot))
        .unwrap_or_default();
    let after = query.after.as_deref().and_then(|text| {
        activity::parse_cursor(text)
            .filter(|(boot, _)| *boot == facts.boot)
            .map(|(_, seq)| seq)
    });
    let limit = query
        .limit
        .unwrap_or(activity::DEFAULT_LIMIT as u64)
        .clamp(1, activity::MAX_ROWS as u64) as usize;

    let page = activity::page_of(&rows, after, limit, facts.boot, facts.truncated);
    (
        [(header::CONTENT_TYPE, "application/json")],
        ops_wire_json(&page, ops_stream_enabled()),
    )
        .into_response()
}
