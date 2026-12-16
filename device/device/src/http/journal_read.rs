//! The device-local journal read: one bounded window of this boot's retained journal rows.
//!
//! [`journal_read_api`] answers `GET /journal/read`; the capability itself is
//! [`crate::capabilities::journal`], and the router in [`crate::http`] mounts the handler beside
//! the other panel reads. The query struct is here because no other door reads it.

use super::*;

/// The device-local journal window's query: a positive `before` sequence and a bounded `limit`.
///
/// Both are strings so a malformed value is this API's JSON refusal, not axum's plain-text query
/// rejection. The MCP `journal.read` the console relays takes the same two numbers; no new
/// transport is introduced here, and the console's `/journal/read` remains M0-T4's file.
#[derive(Deserialize)]
pub(super) struct JournalReadQuery {
    before: Option<String>,
    limit: Option<String>,
}

/// `GET /journal/read?before=<seq>&limit=<n>`: this boot's bounded journal rows.
///
/// Loopback plus this boot's panel token, like `/api/activity`. The cap is 200 rows, a missing
/// limit asks for 50, and `before` is the exclusive cursor of a row already drawn. The answer is
/// the capability's own window document (`journal`, `oldest_seq`, `last_seq`, `rows`, `more`),
/// relayed unchanged: the row shapes are the capability's own.
pub(super) async fn journal_read_api(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Query(query): Query<JournalReadQuery>,
) -> Response {
    if !peer.ip().is_loopback() {
        return error_response(StatusCode::FORBIDDEN, "loopback_only", None);
    }
    let limit = match query.limit.as_deref() {
        None => 50,
        Some(text) => match text.parse::<usize>() {
            Ok(limit) if (1..=200).contains(&limit) => limit,
            _ => return error_response(StatusCode::BAD_REQUEST, "invalid_limit", None),
        },
    };
    let before = match query.before.as_deref() {
        None => None,
        Some(text) => match text.parse::<u64>() {
            Ok(seq) if seq > 0 => Some(seq),
            _ => return error_response(StatusCode::BAD_REQUEST, "invalid_before", None),
        },
    };
    let mut arguments = serde_json::Map::new();
    arguments.insert("limit".to_owned(), serde_json::json!(limit));
    if let Some(before) = before {
        arguments.insert("before_seq".to_owned(), serde_json::json!(before));
    }
    let text =
        match crate::capabilities::journal::call("journal.read", arguments, app.bus.as_deref()) {
            Ok(text) => text,
            Err(_) => {
                // The capability's refusals never echo caller bytes; neither does this one.
                return error_response(StatusCode::BAD_REQUEST, "journal_read_refused", None);
            }
        };
    let window: serde_json::Value = match serde_json::from_str(&text) {
        Ok(window) => window,
        Err(_) => return error_response(StatusCode::BAD_REQUEST, "journal_read_refused", None),
    };
    Json(window).into_response()
}
