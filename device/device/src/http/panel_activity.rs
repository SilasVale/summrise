//! The device panel's pages: the loopback panel documents (`/` and `/panel`) and the
//! Activity preset page (`/activity`).
//!
//! Split from `http.rs`. The transcript's data door (`/api/activity`), the journal read
//! and the Ops frame seams already live in their own slices (`activity_api`,
//! `journal_read`, `ops`, `ops_api`, `ops_stream`); these page handlers share the panel
//! facts the parent module keeps. They are `pub(super)` for the router assembly in the
//! parent module.

use super::*;

/// `GET /`: the device-local panel, with this boot's panel token in its meta tag.
///
/// Loopback-only by peer address, like `/api/panel`. The page now carries a credential, so a request
/// that reached the listener through something else gets no page rather than the token.
pub(super) async fn local_panel(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }

    // The same page `/panel` renders, from the same facts: the HTML file is gone, and there is one
    // place a panel section is written.
    Html(panel::page(&panel_facts(&app), None, &app.boot.to_string()).into_string()).into_response()
}

/// The rendered panel's query: the enrollment form's redirect says whether it worked.
#[derive(Deserialize)]
pub(super) struct PanelQuery {
    enrolled: Option<String>,
    error: Option<String>,
    session: Option<String>,
    /// The first-class view selected by the flat sidebar. Everything else keeps working without it.
    view: Option<String>,
}

/// `GET /panel`: the panel rendered from [`panel::PanelFacts`] instead of `panel.html`.
///
/// The gate is the same one `GET /` uses — a loopback peer, refused with `loopback_only` — because
/// the page carries this boot's token. A failed enrollment comes back here as `?error=<code>` and a
/// successful one as `?enrolled=1`, so the page is always one server-rendered read.
pub(super) async fn panel_page(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<PanelQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }

    let facts = panel_facts(&app);
    let source_boot = app.boot.to_string();
    let view = query.view.as_deref();
    let markup = if let Some(error) = query.error {
        panel::enroll_result_with_view(
            &facts,
            panel::EnrollOutcome::Failed(error),
            query.session.as_deref(),
            view,
            &source_boot,
        )
    } else if query.enrolled.as_deref() == Some("1") {
        panel::enroll_result_with_view(
            &facts,
            panel::EnrollOutcome::Enrolled,
            query.session.as_deref(),
            view,
            &source_boot,
        )
    } else {
        panel::page_with_view(&facts, query.session.as_deref(), view, &source_boot)
    };

    Html(markup.into_string()).into_response()
}

/// The transcript's query string: the stream's cursor and page size, and the session the document
/// is about. An unknown `txn` parameter is ignored here; transaction expansion is owned by the
/// ledger renderer, not by these two read handlers.
#[derive(Deserialize)]
pub(super) struct ActivityQuery {
    /// The cursor a poll asks after, `boot.seq`, as the row contract spells it.
    pub(super) after: Option<String>,
    /// The new-begin page size, clamped to `1..=200`. Late-end updates are outside it.
    pub(super) limit: Option<u64>,
    /// The session the page is the document of. The selection rule accepts it only when
    /// the record knows it; an id the record does not know names nothing and is said as missing.
    pub(super) session: Option<String>,
}

/// `GET /activity`: the panel's Activity preset, not a second legacy document.
///
/// Loopback-only by peer address, like the panel: the page carries this boot's panel token, so a
/// request that arrived through something else gets no page and no token. The token is in the page's
/// meta tag only; the view reads it from there. Old bookmarks keep working: a Session named in the
/// query is still honoured as the feed's filter, while the route itself paints the all-cards preset.
/// `/api/activity` is untouched — it still serves the legacy stream contract.
pub(super) async fn activity_page(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<ActivityQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }

    let facts = panel_facts(&app);
    let source_boot = app.boot.to_string();
    let markup = panel::page_with_view(
        &facts,
        query.session.as_deref(),
        Some("activity"),
        &source_boot,
    );
    Html(markup.into_string()).into_response()
}
