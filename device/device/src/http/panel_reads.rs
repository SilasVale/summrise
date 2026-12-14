//! The panel's workspace and Operations reads: the AI workspace projection and its narrowed view.
//!
//! [`panel_workspace_api`] answers `GET /api/panel/workspace` and [`panel_ops_api`] the Task 4
//! operation families at `GET /api/panel/ops`; [`panel_ops_query`] is the strict query reader both
//! share. Loopback plus this boot's panel token, like the other panel reads; the router in
//! [`crate::http`] mounts them.

use super::*;

/// `GET /api/panel/workspace?session=<id|machine>&limit=<n>`: the AI workspace's JSON projection.
///
/// Loopback and this boot's panel token, like the other panel reads. The event page defaults to
/// fifty calls and clamps to `1..=50`; the projection keeps whole-window counts and says when the
/// audit or the requested page is truncated.
pub(super) async fn panel_workspace_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    Query(query): Query<WorkspaceQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let limit = query
        .limit
        .unwrap_or(panel_workspace::WORKSPACE_EVENTS as u64)
        .clamp(1, panel_workspace::WORKSPACE_EVENTS as u64) as usize;
    let facts = panel_facts(&app);
    Json(panel_workspace::project(
        &facts,
        query.session.as_deref(),
        limit,
        &app.boot.to_string(),
    ))
    .into_response()
}

/// `GET /api/panel/ops?session=<id|machine>&limit=<n>`: the bounded Operations view.
///
/// Same gates as `/api/panel/workspace`: a loopback peer and this boot's panel token. The view is a
/// filtered slice of that already session-isolated projection; this handler never re-attributes a
/// row. Only `session` and `limit` are accepted, at most once each, and the page clamps to `1..=50`.
pub(super) async fn panel_ops_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    method: Method,
    uri: Uri,
    RawQuery(raw): RawQuery,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let binding = page_api_binding(&method, &uri);
    if !app.panel_authorized_or_principal(&headers, &binding) {
        return error_response(StatusCode::FORBIDDEN, "unauthorized", None);
    }

    let (session, limit) = match panel_ops_query(raw.as_deref()) {
        Ok(query) => query,
        Err(()) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "bad_query",
                Some("the request named an unknown or malformed parameter".to_owned()),
            )
        }
    };
    let limit = limit
        .unwrap_or(crate::panel_ops::OPS_MAX_ROWS as u64)
        .clamp(1, crate::panel_ops::OPS_MAX_ROWS as u64) as usize;
    let facts = panel_facts(&app);
    Json(crate::panel_ops::project(
        &facts,
        session.as_deref(),
        limit,
        &app.boot.to_string(),
    ))
    .into_response()
}

/// The Operations query: `session` and `limit` only, each at most once, both strictly decoded.
/// A duplicate, an unknown key, a malformed escape or a non-numeric limit is refused, not ignored.
pub(crate) fn panel_ops_query(raw: Option<&str>) -> Result<(Option<String>, Option<u64>), ()> {
    let Some(raw) = raw else {
        return Ok((None, None));
    };
    let mut session = None;
    let mut limit = None;
    for pair in raw.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let key = panel_files::panel_files_decode(key)?;
        let value = panel_files::panel_files_decode(value)?;
        match key.as_str() {
            "session" if session.is_none() => session = Some(value),
            "limit" if limit.is_none() => limit = Some(value.parse::<u64>().map_err(|_| ())?),
            _ => return Err(()),
        }
    }
    Ok((session, limit))
}
